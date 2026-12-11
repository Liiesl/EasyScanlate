#!/usr/bin/env bun
/**
 * Refresh the vendored GPUI Kit documentation in ./gpui-guide.
 *
 * Usage:
 *   bun update-docs.ts              # latest main
 *   bun update-docs.ts --ref v0.12.0
 *   bun update-docs.ts --ref <sha>
 *
 * Set GITHUB_TOKEN to avoid the unauthenticated GitHub API rate limit.
 */

import { mkdir, readdir, rmdir, unlink } from "node:fs/promises";
import { dirname, join } from "node:path";

const REPO = "longbridge/gpui-kit";
const OUT_DIR = "gpui-guide";
const API = `https://api.github.com/repos/${REPO}`;
const CONCURRENCY = 12;

const args = Bun.argv.slice(2);
const refIndex = args.indexOf("--ref");
const ref = refIndex >= 0 && args[refIndex + 1] ? args[refIndex + 1] : "main";

const headers: Record<string, string> = {
  "User-Agent": "ultdev-update-docs",
  Accept: "application/vnd.github+json",
};
if (process.env.GITHUB_TOKEN) {
  headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
}

type TreeEntry = { path: string; type: string };
type TreeResponse = { sha: string; truncated: boolean; tree: TreeEntry[] };

async function ghJson<T>(url: string): Promise<T> {
  const response = await fetch(url, { headers });
  if (!response.ok) {
    throw new Error(`GitHub API ${response.status}: ${url}`);
  }
  return response.json() as Promise<T>;
}

async function fetchText(url: string, attempts = 4): Promise<string> {
  let lastError: unknown;
  for (let attempt = 1; attempt <= attempts; attempt++) {
    try {
      const response = await fetch(url, { headers });
      if (response.ok) return response.text();
      lastError = new Error(`HTTP ${response.status}: ${url}`);
    } catch (error) {
      lastError = error;
    }
    if (attempt < attempts) await Bun.sleep(attempt * 500);
  }
  throw lastError;
}

function normalise(path: string): string {
  return path.replaceAll("\\", "/");
}

function isDocPath(path: string): boolean {
  if (!path.startsWith("website/") || !path.endsWith(".md")) return false;
  if (path === "website/README.md" || path === "website/DESIGN.md") return false;
  if (path.startsWith("website/zh-CN/")) return false;
  if (path.startsWith("website/src/")) return false;
  return true;
}

function toLocalPath(repoPath: string): string {
  return repoPath.slice("website/".length);
}

async function listExistingDocs(): Promise<string[]> {
  const glob = new Bun.Glob("**/*.md");
  const found: string[] = [];
  for await (const path of glob.scan({ cwd: OUT_DIR })) {
    const normalized = normalise(path);
    if (normalized !== "README.md") found.push(normalized);
  }
  return found;
}

async function pruneEmptyDirectories(dir: string): Promise<void> {
  const entries = await readdir(dir, { withFileTypes: true });
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    const child = join(dir, entry.name);
    await pruneEmptyDirectories(child);
    const remaining = await readdir(child);
    if (remaining.length === 0) await rmdir(child);
  }
}

function groupDocs(paths: string[]): Map<string, string[]> {
  const groups = new Map<string, string[]>([
    ["docs", []],
    ["base", []],
    ["component", []],
    ["shell", []],
  ]);

  for (const path of paths) {
    let group = "docs";
    if (path.startsWith("base/")) group = "base";
    else if (path.startsWith("component/")) group = "component";
    else if (path.startsWith("shell/")) group = "shell";
    groups.get(group)!.push(path);
  }

  return groups;
}

async function writeReadme(sha: string, date: string, docs: string[]): Promise<void> {
  const groups = groupDocs(docs);
  const lines = [
    "# GPUI Kit docs (GitHub source)",
    "",
    "Complete Markdown documentation fetched directly from the",
    `[longbridge/gpui-kit](https://github.com/${REPO}) repository.`,
    "",
    `- Commit: [\`${sha.slice(0, 7)}\`](https://github.com/${REPO}/commit/${sha}) (${date})`,
    "- Source: `website/**/*.md` (the `website/` prefix is stripped)",
    `- Documents: ${docs.length}`,
    "- Regenerate with: `bun update-docs.ts`",
    "",
    "The upstream section layout is preserved. Start with `docs/index.md`.",
    "",
    "## Sections",
    "",
    ...[...groups.entries()]
      .filter(([, files]) => files.length > 0)
      .map(([name, files]) => `- \`${name}/\` — ${files.length} files`),
    "",
    "## Index",
    "",
  ];

  for (const [name, files] of groups) {
    if (files.length === 0) continue;
    lines.push(`### ${name}/`, "");
    for (const path of files) {
      lines.push(`- [${path}](${encodeURI(path)})`);
    }
    lines.push("");
  }

  await Bun.write(join(OUT_DIR, "README.md"), lines.join("\n"));
}

async function main(): Promise<void> {
  console.log(`Fetching ${REPO}@${ref}`);
  const commit = await ghJson<{ sha: string; commit: { committer: { date: string } } }>(
    `${API}/commits/${encodeURIComponent(ref)}`,
  );
  const sha = commit.sha;
  const date = commit.commit.committer.date.slice(0, 10);

  const tree = await ghJson<TreeResponse>(`${API}/git/trees/${sha}?recursive=1`);
  if (tree.truncated) {
    throw new Error("GitHub tree response was truncated; use a narrower ref");
  }

  const docs = tree.tree
    .filter((entry) => entry.type === "blob" && isDocPath(entry.path))
    .map((entry) => toLocalPath(entry.path))
    .sort();

  if (docs.length === 0) throw new Error("No documentation files found");

  await mkdir(OUT_DIR, { recursive: true });

  let next = 0;
  let completed = 0;
  const failures: string[] = [];

  async function worker(): Promise<void> {
    while (true) {
      const index = next++;
      if (index >= docs.length) return;
      const path = docs[index];
      const url = `https://raw.githubusercontent.com/${REPO}/${sha}/website/${path}`;
      try {
        const text = await fetchText(url);
        const target = join(OUT_DIR, ...path.split("/"));
        await mkdir(dirname(target), { recursive: true });
        await Bun.write(target, text);
      } catch (error) {
        failures.push(path);
        console.error(`  failed ${path}: ${String(error)}`);
      }
      completed++;
      if (completed % 25 === 0 || completed === docs.length) {
        console.log(`  ${completed}/${docs.length}`);
      }
    }
  }

  await Promise.all(Array.from({ length: CONCURRENCY }, worker));

  const remote = new Set(docs);
  for (const path of await listExistingDocs()) {
    if (!remote.has(path)) {
      await unlink(join(OUT_DIR, ...path.split("/")));
      console.log(`Removed stale ${path}`);
    }
  }
  await pruneEmptyDirectories(OUT_DIR);

  await writeReadme(sha, date, docs);

  console.log(`Updated ${docs.length} files at ${sha.slice(0, 7)} (${date})`);
  if (failures.length > 0) {
    console.error(`${failures.length} file(s) failed; rerun to retry`);
    process.exitCode = 1;
  }
}

await main();
