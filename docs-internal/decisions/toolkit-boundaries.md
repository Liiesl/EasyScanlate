# Toolkit boundaries: kept crates carry no `iced`

- **Status:** Accepted (issue #103, P2-08)
- **Epic:** #77 (GPUI rewrite)
- **Plan:** `gpui-rewrite-plan.md` section 12 and the Phase 2 exit gate
  ("the CI guard verifies kept crates compile with zero `iced`
  references")

## Rule

Dependencies point downward (see `gpui-guide/docs/coding-guides.md`):
domain crates sit below the toolkit and are shared by both binaries
during the transition, so they must never reference the legacy Iced
toolkit. A kept crate that needs a toolkit type is a boundary
violation, even if it compiles today: the GPUI binary would silently
inherit a legacy-UI dependency that Phase 8 deletes.

## Guarded crates

The guard scans the `.rs` and `.toml` files under:

- `model/`
- `settings/`
- `mmtl/`
- `translation/`
- `engine-pool/` (including its nested crates)
- `crates/page-decode/`
- `crates/translation-session/`

`crates/translation-session/` is the GPUI session entity and may use
GPUI types; it is still guarded because it must not reference the
legacy `iced` toolkit either.

Not guarded, because they are the legacy UI side until Phase 8
parity: the root package, `src/`, `ui/`, `NeverLiieIcedWidgets/`,
and the vendored `iced/` tree. Those keep using `iced` legitimately
while the legacy binary compiles.

## What counts as a leak

After stripping comments (and, in Rust, string/char literals):

- any `iced` word in Rust code: an import (`use iced::...`), a path
  (`iced::Task<Message>`, `iced::Element`), or `extern crate iced`;
- any `iced` word in a kept crate's `Cargo.toml` outside a `#`
  comment: a dependency entry (`iced = { workspace = true }`,
  `[dependencies.iced]`) or a feature named `"iced"`.

Doc comments that merely state the boundary ("never depends on
`iced`", "Iced-free: ...") are not references and do not fail the
guard; stripping them is what lets this codebase document its own
toolkit freedom without tripping the check it asks for.

## Enforcement

- Script: `.github/scripts/check_no_iced.ps1` (Windows PowerShell
  5.1+ and PowerShell 7; no Cargo needed). Run it from anywhere:

  ```powershell
  pwsh -File .github/scripts/check_no_iced.ps1
  # Windows PowerShell:
  powershell -File .github/scripts/check_no_iced.ps1
  ```

  Exit code 0 means clean; 1 means a leak (each hit is printed as
  `path:line: ...`) or a missing guarded directory.

- CI: the `CI - check` job (`.github/workflows/ci.yml`) runs the
  script as its first step after checkout, before the system and
  toolchain installs, so a leak fails fast in seconds. (Issue #103
  names `.github/workflows/gpui.yml`; that file does not exist ---
  the existing `CI - check` job in `ci.yml` is the same job, per
  issue #95's single-workflow hardening.)

## Exceptions

The exception list in the script (`$Exceptions`) is **empty**, which
is the target. An exception is only for a reference that is provably
not a leak. To add one: record the exact file path, the narrowest
matching pattern, why it is not a leak, and the issue that approved
it, and say so in the PR. Blanket directory or crate-wide exceptions
defeat the guard and are not accepted.

## Related

- ADR-0001 (`docs-internal/decisions/ADR-0001-gpui-rewrite.md`),
  decision D7 for the settings entity/snapshot split.
- `gpui-guide/docs/coding-guides.md`, architecture section:
  dependencies point downward; do not make a lower layer depend on
  a higher layer's toolkit types.