---
name: freminal-vendored-crates
description: Use ONLY when working in the freminal repository AND vendoring a third-party crate into the workspace, changing anything inside a vendored crate (`portable-pty/`, `filedescriptor/`, or a future one), porting an upstream fix or commit into one, refreshing dependencies (vendored crates are included), or reviewing a diff that touches a vendored crate. Codifies when a crate is vendored and how it is imported, the vendoring rule (every dependency at latest, workspace lints with no `#[allow]`, `conv2` casts, real `SAFETY:` comments, no `unwrap`/`expect`), the version bump that goes with every logic change, the numbered `vendored.md` entry, the places a new member must be registered, and the reviewer checks.
---

# Freminal: vendored crates are our code

freminal vendors a crate when upstream is unmaintained or unreleased and freminal needs a
change or a dependency upgrade upstream will not ship (`portable-pty` from WezTerm in
2026-04, `filedescriptor` from WezTerm `main` in 2026-12 to drop `winapi`). Once it is in the
tree, it is held to the same rules as every first-party crate. "It came from upstream" is
never a reason to leave a lint, a panic or a stale dependency in place.

The vendored crates today:

| Crate            | Upstream                  | Log                          | User           |
| ---------------- | ------------------------- | ---------------------------- | -------------- |
| `portable-pty`   | WezTerm `pty/`            | `portable-pty/vendored.md`   | the emulator   |
| `filedescriptor` | WezTerm `filedescriptor/` | `filedescriptor/vendored.md` | `portable-pty` |

## When to vendor

Vendor only when depending on the crates.io release is worse: the release is abandoned
(an `unmaintained` advisory, an archived repository, years without a release) **and** freminal
needs something from it (a fix, a dependency upgrade, removal of an abandoned transitive
dependency such as `winapi`). A crate that is merely old but correct, with no advisory and no
change freminal needs, stays a normal dependency; record a contingency in
`Documents/FUTURE_PLANS.md` instead (the `conv2` entry is the example). Vendoring is a
maintainer decision: propose it, do not do it on the side.

## Importing a crate

1. **Verbatim import commit first.** Copy the upstream crate unchanged from a named commit,
   so the next commit's diff shows exactly what freminal changed. Files the repository's hooks
   cannot accept (a licence named `LICENSE.md` that markdownlint rejects, a generated
   `README.md`, a manifest line tombi rejects) are the only exceptions; keep the licence text
   byte for byte under another name, and record every exception in `vendored.md`. If the crate
   cannot build yet, add it to the workspace `exclude` list in this commit, with a comment.
2. **`vendored.md`** at the crate root: source URL and crate path, the upstream commit (full
   hash) and its date, the upstream version, the date vendored, and why. Then a "Changes from
   upstream" numbered list.
3. **Register the crate everywhere a workspace member must appear.** Missing one of these
   breaks a build or a gate that the local suite does not run:
   - root `Cargo.toml` `members` (and a workspace dependency entry if other members use it);
   - the crate's `Cargo.toml`: `[lints] workspace = true` and `rust-version.workspace = true`
     (the MSRV and clippy's `msrv` setting apply to it like any member);
   - `PRODUCT_PREFIXES` in `xtask/src/changelog/require.rs` and the product-path list in the
     `freminal-changelog` skill, if the crate is on a shipped path (a user-visible fix inside
     it must need a changelog fragment);
   - the workspace-layout tree in `agents.md`;
   - `flake.nix` `packageSrc` fileset, or `nix build .#freminal` cannot load the workspace;
   - `ATTRIBUTIONS.md` "Vendored source code" (MIT and similar licences require it);
   - `codecov.yml` `ignore`, matching the existing vendored entries;
   - `renovate.json`, if its dependencies belong in an existing group.
   `LINT_PACKAGE_SCOPE` in `xtask/src/main.rs` is `--workspace`, so a member is linted, tested
   and Windows/macOS-checked by the existing gates without further wiring. Do not narrow it.
4. **Apply the vendoring rule** (next section) in the commits that follow, and bump the
   crate's version in the first one that changes logic.

## The vendoring rule

Every vendored crate, at import and at every later change:

- **Every dependency at its latest release**, through the workspace where the workspace
  already has the dependency (one `windows-sys`, one `libc`, and so on). Check crates.io, not
  the lockfile's idea of "compatible".
- **`[lints] workspace = true`, with every finding fixed. No `#[allow]` or `#[expect]`.** If a
  finding genuinely cannot be fixed, stop and bring the exact case (lint, file and line,
  target, what was tried) to the maintainer.
- **Casts through `conv2`** (`freminal-numeric-conversions`), not std `try_from` and never
  `as`. Where the upstream code relied
  on a wrapping or truncating cast at an OS boundary, choose the behaviour deliberately
  (saturate, clamp to a valid short read or write, or return an error) and record it in
  `vendored.md`.
- **A real `// SAFETY:` comment on every `unsafe` block and `unsafe impl`**: the invariant the
  call requires and why it holds here. A comment that restates the call ("calls `close` on
  the fd") is not a safety comment.
- **No `unwrap` / `expect` / panics in production code.** They become typed errors that the
  caller handles. A panic turned into an `Err` that every caller ignores is not a fix.
- Lint all three targets: `cargo clippy --workspace --all-targets --all-features -- -D
  warnings`, `cargo xtask check-windows` and `cargo xtask check-macos`. Most vendored code is
  platform code; Linux clippy alone sees a third of it.

## Changing a vendored crate

- **A logic change bumps the crate's version in the same commit**, and `Cargo.lock` with it.
  On 0.x: a patch bump for fixes and internal changes, a minor bump for a public API change or
  behaviour a caller can see. Comment-, test- and format-only changes are exempt. On a task
  branch that has not merged yet, the first logic-changing commit takes the bump and later
  commits on the same branch ride on it; do not bump again per commit.
- **Add a numbered `vendored.md` entry** for every change: which file, what changed, and any
  behaviour a caller can now observe. Credit the upstream PR, issue or commit when the change
  comes from upstream.
- **Porting from upstream:** read the upstream change, then write freminal's own version
  against our diverged copy (our copy has lint fixes and error changes upstream does not), and
  credit it in `vendored.md`. Do not paste an upstream diff over the vendored file, and do not
  re-import the crate wholesale to pick up a fix.
- Source comments follow `freminal-source-comments`: state the reason, not the upstream issue
  number or freminal task. Upstream references belong in `vendored.md`.
- User-visible effects (a program start failure now reported, `PATH` handling) get a
  `changelog.d/` fragment (`freminal-changelog`). Pure dependency or vendoring changes do not.

## Ongoing

Dependency refreshes include the vendored crates' own dependencies. When upstream ships a fix
for a bug freminal also has, port it under "Changing a vendored crate". A new `unmaintained`
advisory on a vendored crate's dependency is handled like one on a first-party crate's.

## Reviewer checks

Flag, as a defect:

- a logic change inside a vendored crate with no version bump (or a second bump on the same
  unmerged branch);
- a change with no `vendored.md` entry, or an upstream-derived change with no credit;
- any `#[allow]` / `#[expect]` added inside a vendored crate;
- a raw numeric `as` cast, an `unwrap`/`expect`, or an `unsafe` block without a real
  `SAFETY:` comment;
- a cast replacement that silently changes behaviour at an OS boundary without a
  `vendored.md` entry saying so;
- a dependency below its latest release;
- a new vendored crate missing from any registration point listed under "Importing a crate".
