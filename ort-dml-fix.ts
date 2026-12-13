#!/usr/bin/env bun
/**
 * ort-dml-fix.ts
 *
 * Workaround for ort-sys 2.0.0-rc.15: its build script copies DirectML.dll
 * into target/<profile>, target/<profile>/examples and target/<profile>/deps,
 * then emits cargo:rerun-if-changed for those paths even when they do not
 * exist. Cargo reruns the build script every time a watched path is missing,
 * which recompiles ort-sys and everything downstream on every cargo command.
 *
 * Run this after `cargo clean` (or when cargo says
 * "Dirty ort-sys ... DirectML.dll is missing"):
 *
 *   bun ort-dml-fix.ts
 *   bun ort-dml-fix.ts --release
 *
 * It locates the ORT prebuilt cache, then symlinks every cached DLL into the
 * target directories. Symlinks are preferred; a copy is used if Windows
 * refuses symlink creation. Delete this once ort-sys >= rc.16 ships, or once
 * you patch ort-sys build/dynamic_link.rs to only watch paths that exist.
 */
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  statSync,
  symlinkSync,
  unlinkSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

const repoRoot = import.meta.dir;
const release = process.argv.includes("--release");
const profile = release ? "release" : "debug";
const targetRoot = join(repoRoot, "target", profile);
const targetDirs = [targetRoot, join(targetRoot, "examples"), join(targetRoot, "deps")];

type DllCache = { dir: string; dlls: string[]; mtime: number };

function lstatOrNull(path: string) {
  try {
    return lstatSync(path);
  } catch {
    return null;
  }
}

function samePath(a: string, b: string) {
  return resolve(a).toLowerCase() === resolve(b).toLowerCase();
}

function cacheDirsFromBuildOutput(): string[] {
  const found: string[] = [];
  const buildRoot = join(targetRoot, "build");
  if (!existsSync(buildRoot)) return found;

  for (const entry of readdirSync(buildRoot, { withFileTypes: true })) {
    if (!entry.isDirectory() || !entry.name.startsWith("ort-sys")) continue;
    const packageDir = join(buildRoot, entry.name);
    const stdoutCandidates = [join(packageDir, "run", "stdout")];
    for (const sub of readdirSync(packageDir, { withFileTypes: true })) {
      if (sub.isDirectory()) stdoutCandidates.push(join(packageDir, sub.name, "run", "stdout"));
    }
    for (const stdout of stdoutCandidates) {
      if (!existsSync(stdout)) continue;
      const text = readFileSync(stdout, "utf8");
      for (const line of text.split(/\r?\n/)) {
        const match = line.match(/^cargo:rustc-link-search=native=(.+)$/);
        if (match && existsSync(match[1])) found.push(match[1]);
      }
    }
  }
  return found;
}

function findCache(): DllCache {
  const localAppData = process.env.LOCALAPPDATA ?? join(homedir(), "AppData", "Local");
  const cacheRoot = join(localAppData, "ort.pyke.io", "dfbin");
  const candidates: DllCache[] = [];

  const addCandidate = (dir: string) => {
    if (!existsSync(dir)) return;
    const dlls = readdirSync(dir).filter((name) => name.toLowerCase().endsWith(".dll"));
    if (dlls.length > 0) candidates.push({ dir, dlls, mtime: statSync(dir).mtimeMs });
  };

  // Prefer the exact cache dir the last ort-sys build used, when available.
  for (const dir of cacheDirsFromBuildOutput()) addCandidate(dir);

  // After cargo clean the build dirs are gone; scan the persistent ORT cache.
  if (candidates.length === 0) {
    if (!existsSync(cacheRoot)) {
      throw new Error(
        `No ORT cache at ${cacheRoot}. Build the app once with ort-sys so the prebuilt ONNX Runtime is downloaded.`,
      );
    }
    for (const triple of readdirSync(cacheRoot, { withFileTypes: true })) {
      if (!triple.isDirectory()) continue;
      const tripleDir = join(cacheRoot, triple.name);
      for (const hash of readdirSync(tripleDir, { withFileTypes: true })) {
        if (hash.isDirectory()) addCandidate(join(tripleDir, hash.name));
      }
    }
  }

  if (candidates.length === 0) {
    throw new Error(`No prebuilt ORT directory containing DLLs found under ${cacheRoot}.`);
  }

  // Newest cache wins; all entries are the same ORT distribution in practice.
  candidates.sort((a, b) => b.mtime - a.mtime);
  return candidates[0];
}

function ensureLink(source: string, destination: string): "ok" | "linked" | "copied" {
  mkdirSync(dirname(destination), { recursive: true });
  const existing = lstatOrNull(destination);

  if (existing?.isSymbolicLink()) {
    try {
      if (samePath(readlinkSync(destination), source)) return "ok";
    } catch {
      // Broken or unreadable link: replace it below.
    }
    unlinkSync(destination);
  } else if (existing) {
    if (existing.isFile() && existing.size === statSync(source).size) return "ok";
    unlinkSync(destination);
  }

  try {
    symlinkSync(source, destination, "file");
    return "linked";
  } catch {
    copyFileSync(source, destination);
    return "copied";
  }
}

const cache = findCache();
console.log(`ORT cache: ${cache.dir}`);
console.log(`Target:    ${targetRoot}`);

let changed = 0;
for (const dll of cache.dlls) {
  const source = join(cache.dir, dll);
  for (const dir of targetDirs) {
    const destination = join(dir, dll);
    const result = ensureLink(source, destination);
    if (result !== "ok") changed++;
    console.log(`  ${result.padEnd(6)} ${destination}`);
  }
}

console.log(
  changed === 0
    ? "All DLL links already present; Cargo should keep ort-sys Fresh."
    : `Done. ${changed} link(s) created. Cargo should now keep ort-sys Fresh.`,
);
