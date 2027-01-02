# AGENTS.md -- Freminal Workspace

This document is the always-on orientation for AI coding agents working
in the Freminal workspace. **Operational procedures are no longer
inlined here** -- they live as opencode skills (the shared ones are
installed at `~/.config/opencode/skills/` from fred's nixos config
repo; freminal-specific ones live in this repo's `.opencode/skills/`)
and are loaded on demand. This document gives you the map; the skills
give you the moves.

---

## Execution model

This repo uses the shared orchestration model. `autonomy-boundaries`
governs when to continue versus stop: the assigned scope is the
boundary, not a step count, and irreversible operations still need
explicit approval. `agent-orchestration-protocol` governs sub-agent
scoping, `plan-decomposition` governs turning plans into subtasks,
`plan-sequencing-discipline` governs the numbered plan set (ordering,
cross-plan dependencies, status at merge), and
`parallel-work-isolation` governs concurrent work.

**"Do version X" means all of version X, front to back, and nothing
else.** Do not stop between subtasks to ask permission for work that is
already in the plan. Do stop the moment a hard trigger fires -- see
`autonomy-boundaries` for the full list, and "When to Stop" below for
the freminal-specific ones.

Note what that declaration does. opencode discovers the shared skills
globally and loads them by description match, so their presence is not
opt-in. What this section opts into is **authority**: `agents.md` is
always-on core context and therefore outranks an on-demand skill, so
without this declaration this file would win any conflict.

If you want the older one-step-at-a-time cadence for a particular
session, say so in the prompt (`Step-by-step mode: ...`) and it takes
precedence for that session.

---

## Project Overview

Freminal is a modern terminal emulator written in Rust (Edition 2024,
MSRV 1.96.0). It targets deep ANSI/DEC/xterm escape-sequence
compatibility, sub-millisecond frame times, and pixel-perfect
rendering via egui/glow.

### Workspace layout

```text
freminal (binary -- GUI application)
  ├── freminal-terminal-emulator (terminal emulation logic)
  │   ├── freminal-buffer (cell-based terminal buffer model)
  │   │   └── freminal-common (shared types and utilities)
  │   ├── portable-pty (vendored: PTY spawning, ConPTY on Windows)
  │   │   └── filedescriptor (vendored: fd/handle ownership and I/O)
  │   └── freminal-common
  ├── freminal-notify (OS desktop-notification backends)
  │   └── freminal-common
  ├── freminal-windowing (winit + glutin + egui integration layer)
  │   └── freminal-clipboard (platform clipboard and PRIMARY backends)
  └── freminal-common

xtask (build/CI orchestration -- not production code)
```

### Architecture, in one paragraph

The `FairMutex` has been eliminated. The PTY-processing thread owns
`TerminalEmulator` exclusively and publishes `Arc<TerminalSnapshot>` via
`ArcSwap`. The GUI thread is a pure read of that snapshot and sends
input via a `crossbeam` channel. `ViewState` (scroll, mouse, focus)
lives entirely on the GUI side and is never shared. Crate dependencies
point one direction: `freminal` -> `freminal-terminal-emulator` ->
`freminal-buffer` -> `freminal-common`. **Full invariants and the
"don't accidentally regress this" rules are in the
`freminal-architecture` skill.** See also `Documents/DESIGN_DECISIONS.md`
("Multi-Window Architecture", "Render Loop Optimization", "Built-in
Multiplexer / PaneTree") for the durable rationale.

---

## Non-Negotiable Rules

These are always-on. The expanded forms live in skills, but the
headlines:

- No unsafe code unless explicitly requested.
- Prefer clarity over cleverness.
- No public APIs without tests.
- No breaking changes without explanation.
- All observable behavior must be testable.
- Correctness > performance.
- AGENTS.md and skills are authoritative -- agents must not
  reinterpret, weaken, or "improve" rules.
- If a rule appears inconsistent with the codebase, stop and ask.
- Changes must not break the lock-free architecture.
- Respect crate dependency boundaries.
- **Panic-free production code**: `unwrap()` / `expect()` forbidden
  outside `#[cfg(test)]` / `tests/`. Enforced by the workspace lints in
  the root `Cargo.toml` (`[workspace.lints.clippy]`), which every
  first-party crate inherits.
- **Errors must be explicit, typed, and structured.** No `anyhow` in
  library crates (`freminal-common`, `freminal-buffer`,
  `freminal-terminal-emulator`, `freminal-notify`); `anyhow` /
  `color-eyre` OK in `xtask`. Error variants encode what went wrong,
  not what to do.
- **No `#[allow(dead_code)]` in production modules.** Acceptable only
  for test-only helpers and temporary refactors with an explicit
  TODO.

The `rust-best-practices` skill expands the panic/dead-code/cast rules.
The `freminal-numeric-conversions` skill expands the `as`-casts /
`conv2` policy.

---

## Skills you will need in this repo

| Skill                              | When it fires                                                                                                                                                                                                                                                                                                                                                         |
| ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `freminal-architecture`            | Architecture-affecting changes (GUI/PTY split, snapshot transport, crate boundaries).                                                                                                                                                                                                                                                                                 |
| `freminal-bench-table`             | Touching render / PTY / buffer / parser / `build_snapshot`. Names which bench file covers what (procedure lives in `performance-benchmarks`).                                                                                                                                                                                                                         |
| `freminal-changelog`               | Any user-visible change, writing or reviewing a `changelog.d/` fragment, or a failing "Changelog fragment" check. When an entry is needed and how to write one; never hand-edit `CHANGELOG.md`.                                                                                                                                                                       |
| `freminal-config-options`          | Adding / renaming / removing a config option (`Config` field in `config.rs`). Mandatory `ConfigPartial` / `apply_partial` wiring checklist.                                                                                                                                                                                                                           |
| `freminal-damage-model`            | Deriving damage: `*_changed` signals feeding `PaneFrameDamage` (per-pane) -> `FrameDamage` (terminal-wide) -> `ChromeDamage` composition -> windowing's `PresentRegion` / `DamageHistory`; or clear/clip/present-region/full-repaint logic. Classify before using `Full`.                                                                                             |
| `freminal-escape-sequence-docs`    | Adding, removing, or changing escape sequence / mode / SGR support, adding a source, or a `cargo xtask vt check` failure. Entries live under `docs/vt/sequences/`; COVERAGE and GAPS are generated.                                                                                                                                                                   |
| `freminal-extend-or-extract`       | About to make something bigger rather than give it a home: a field only an outside reader needs, a branch on an already-long function, an extra parameter, a copied computation, a helper extracted only to make a test possible, a test re-implementing production logic, a `too_many_lines` / `too_many_arguments` allow. Also "should this be a new module/crate". |
| `freminal-frec-decoder`            | Analyzing `.frec` / `.bin` recording files. Use `sequence_decoder.py`, not ad-hoc parsers.                                                                                                                                                                                                                                                                            |
| `freminal-fuzz-coverage`           | Changing parsers, protocol handlers, stateful or paced machines, caps, filesystem/clipboard effects or buffer invariants. Does fuzzing reach it: closed policy gates, a fake GUI, an oracle beyond panics, work counters, seeds, nightly minutes; record the decision.                                                                                                |
| `freminal-kitty-protocol-work`     | Any kitty protocol task (v0.13.x). Spec first, kitty code only as tie-breaker, clean room (GPLv3), truthful ordered capability answers, payload-free warn logs, reuse the v0.13.0 foundations.                                                                                                                                                                        |
| `freminal-modal-input-suppression` | Adding / debugging a GUI modal, dialog, or overlay with a text field. Register in `ui_overlay_open` + `lock_focus(true)` or it can't be typed in.                                                                                                                                                                                                                     |
| `freminal-module-cohesion`         | About to add a type to an existing file whose name describes a different concept, add a second unrelated test module, or add to a file you had to scroll to the end of. One *concept* per module; path should name the concept; decline splits that widen visibility.                                                                                                 |
| `freminal-numeric-conversions`     | Numeric type conversions. `conv2` crate; no raw `as` in production.                                                                                                                                                                                                                                                                                                   |
| `freminal-pending-visual-preview`  | Adding a `Config` field that changes on-screen appearance, or debugging "Cancel left the old value applied". Add a field to `VisualPreview`, never a new `Preview*`/`Revert*` action pair; revert is previewing the committed config.                                                                                                                                 |
| `freminal-plan-status-lifecycle`   | Changing task / version status in `MASTER_PLAN.md` (esp. when a PR merges). Two-tables-agree invariant; merge is the `Complete` trigger.                                                                                                                                                                                                                              |
| `freminal-reply-path`              | Writing bytes back to the child: query replies, GUI reports, generated key/mouse/focus/paste sequences. Handler framing (S8C1T), never tmux-wrapped, `GuiReply`, bounded reply queue.                                                                                                                                                                                 |
| `freminal-release`                 | Bumping a beta, cutting or tagging a release, or checking one published. The ordered procedure: changelog fold, bump, `release/vX.Y.Z` PR, maintainer-only annotated tag, next beta bump.                                                                                                                                                                             |
| `freminal-retire-plan`             | A plan's tasks are all `Complete` and its release is tagged, or auditing old plans. Move the durable "why" to `DESIGN_DECISIONS.md`, move open items, repoint references, delete.                                                                                                                                                                                     |
| `freminal-row-addressing`          | Storing or translating a row/cell reference across time (marks, anchors, placements, saved cursor, caches). Logical `RowNumber` vs physical screen position; `ReflowRemap`.                                                                                                                                                                                           |
| `freminal-shell-integration`       | Editing `shell-integration/`, `shell_integration.rs` or spawn-time injection. Bump the version marker, all three shells, the `aid=freminal-<pid>` identity and per-pane latch, clean room for GPL scripts.                                                                                                                                                            |
| `freminal-site-data`               | Changing anything `cargo xtask site-data` exports (config docs, CLI help, themes, keybindings, changelog, `docs/vt/`, `docs/`) or `xtask/src/site_data/`. It must still generate; output types stay separate; no internal fields.                                                                                                                                     |
| `freminal-source-comments`         | Writing any comment, doc comment, test name or log string. No plan, task, freminal issue/PR or GHSA references in source; state the reason, cite the spec, or point at a durable doc.                                                                                                                                                                                 |
| `freminal-state-representation`    | About to add a `bool` field or `bool` parameter, pass a bare `true` / `false`, add a bool pair that can't both be true, transport a bool across a crate/thread/frame boundary, or lean on an `excessive_bools` allow. Named domain enums (`BlinkState::Enabled`); and the three cases where a bool is correct.                                                        |
| `freminal-terminfo`                | Editing `res/freminal.ti`, an XTGETTCAP arm, a capability-backed sequence or key, TERM resolution, or terminfo packaging. Declare only what freminal implements; `cargo xtask terminfo` regenerates.                                                                                                                                                                  |
| `freminal-trust-boundary`          | Code acting on terminal output: caps on stream sizes/counts, off-by-default `[security]` policies, uniform failure replies, path/URL rules, reproducer committed with each fuzz fix.                                                                                                                                                                                  |
| `freminal-unicode-tables`          | Changing the Unicode version freminal follows: vendored UCD data, `cargo xtask unicode-tables`, a `unicode-segmentation` bump, or a unicode-version-watch issue. Pinned to kitty's spec, never "latest"; tables and segmentation must agree.                                                                                                                          |
| `freminal-user-docs`               | Writing a page under `docs/`, or changing something a page describes (install, config location, layouts, shell integration, recording, terminfo, kitty support). Users' voice, facts from the code, link to generated references, no internal references.                                                                                                             |
| `freminal-vendored-crates`         | Vendoring a crate, changing or porting upstream fixes into `portable-pty` / `filedescriptor`, or refreshing their dependencies. Every dependency at latest, workspace lints with no `#[allow]`, a version bump and a `vendored.md` entry with every logic change, register new members everywhere (flake fileset, `ATTRIBUTIONS.md`).                                 |
| `freminal-version-cadence`         | Deciding which release work belongs to: scoping a version, placing a defect found mid-task, or choosing a branch to base on or merge into. A minor fixes only what it broke; a patch takes the rest.                                                                                                                                                                  |
| `freminal-windows-crosscheck`      | Before any PR, esp. `#[cfg(windows)]` / `portable-pty` / path / thread changes. Run `cargo xtask check-windows` (clippy for windows-gnu) locally.                                                                                                                                                                                                                     |
| `agent-orchestration-protocol`     | About to spawn sub-agents. Action classes, scope, prohibitions, stop conditions. Mandatory.                                                                                                                                                                                                                                                                           |
| `autonomy-boundaries`              | Executing a multi-step plan. Scope is the boundary, not a step count; irreversible operations need approval.                                                                                                                                                                                                                                                          |
| `plan-decomposition`               | Turning a version or epic into implementable subtasks.                                                                                                                                                                                                                                                                                                                |
| `plan-sequencing-discipline`       | Maintaining the numbered plan set: ordering, cross-plan deps, merge barrier, status at merge, index drift.                                                                                                                                                                                                                                                            |
| `parallel-work-isolation`          | Running more than one implementation agent at once. Worktrees, foundation-first, merge-back.                                                                                                                                                                                                                                                                          |
| `module-cohesion`                  | Generic one-concept-per-module rule (freminal specifics in `freminal-module-cohesion`).                                                                                                                                                                                                                                                                               |
| `state-representation`             | Generic bool-to-enum rule (freminal high-risk sites in `freminal-state-representation`).                                                                                                                                                                                                                                                                              |
| `rust-best-practices`              | Any Rust edit. Panic-free production, clippy maxed, no bypass.                                                                                                                                                                                                                                                                                                        |
| `performance-benchmarks`           | Generic before/after capture procedure and 15% regression threshold (used together with `freminal-bench-table`).                                                                                                                                                                                                                                                      |
| `flake-dev-shell-discipline`       | About to need a system tool not in the dev shell. Add to `flake.nix`, stop, wait for `nix develop`.                                                                                                                                                                                                                                                                   |
| `precommit-fix-loop`               | When a commit is rejected by pre-commit hooks.                                                                                                                                                                                                                                                                                                                        |
| `commit-discipline`                | Before any commit / PR. Plan-subtask numbering convention is freminal-specific.                                                                                                                                                                                                                                                                                       |
| `testing-mandate`                  | Before declaring any task done.                                                                                                                                                                                                                                                                                                                                       |
| `no-summary-documents`             | Before creating any new markdown file (no PHASE_X_SUMMARY.md, no IMPLEMENTATION_PROGRESS.md, etc.).                                                                                                                                                                                                                                                                   |
| `markdown-lint-discipline`         | Before writing or editing any `.md` file. Common markdownlint pitfalls (MD031, MD040, table widths).                                                                                                                                                                                                                                                                  |
| `flaky-tests-are-bugs`             | A test fails sporadically. Root-cause it; no retries / `#[ignore]` / longer timeouts.                                                                                                                                                                                                                                                                                 |

---

## Crate-specific guidance (one-paragraph each)

The full architecture invariants and what-not-to-leak rules live in the
`freminal-architecture` skill. Quick reference:

- **`freminal-common`** -- shared types and utilities only. No business
  logic. Changes here affect every downstream crate.
- **`freminal-buffer`** -- pure data model. No escape parsing, no
  rendering, no UI, no OS APIs. Mutations whose effects other layers
  must react to (damage, scrolling, reflow, eviction) produce a
  structured description of what changed: per-row content epochs
  (`visible_row_epochs`), a `ReflowRemap` (`take_reflow_remap`), or an
  outcome type such as `ReclaimOutcome` or `RestoreOutcome`. Plain state
  setters (cursor position, tab stops and the like) may return `()`.
- **`freminal-terminal-emulator`** -- ANSI parser and terminal state
  machine. Owns `TerminalState` / `TerminalHandler` / `FreminalAnsiParser`.
  Produces `TerminalSnapshot` via `build_snapshot()`. No rendering, no
  egui, no GUI state.
- **`freminal` (binary)** -- the GUI. `update()` is a pure read of the
  snapshot. All input flows through `Sender<InputEvent>`. `ViewState`
  is owned here, never shared.
- **`freminal-notify`** -- OS desktop-notification backends (the
  Linux/BSD D-Bus service, the macOS and Windows workers, the icon
  pipeline). May depend only on `freminal-common` and external crates;
  only the `freminal` binary depends on it. Platform `cfg` for
  notifications lives here, not in the GUI. No egui, no windowing, no
  emulator types. Test doubles exist only behind `cfg(test)` or the
  `test-utils` feature.
- **`freminal-windowing`** -- the winit + glutin + egui integration
  layer. Owns the event loop, GL context management and egui rendering;
  the `freminal` binary implements its `App` trait to receive per-window
  update callbacks. It also owns the clipboard's place in the event loop
  (creating it, dispatching it, routing copy and paste through it), and
  the `freminal` binary reaches the clipboard only through its API.
- **`freminal-clipboard`** -- the platform clipboard and PRIMARY-selection
  backends behind one `Clipboard` type: a Wayland guest on winit's own
  connection, and arboard on X11, macOS, Windows and as the Wayland
  fallback. Depends only on external crates (it may depend on
  `freminal-common`); only `freminal-windowing` depends on it (`freminal` ->
  `freminal-windowing` -> `freminal-clipboard`). No egui, no winit, no
  emulator types. Reads are asynchronous (a caller-chosen token, answered
  through a completion queue and a waker). Its one `unsafe` contract is
  approved and documented (see "Why `unsafe`" in
  `Documents/DESIGN_DECISIONS.md`, "Freminal-Owned Clipboard"): the
  Wayland display handed to `unsafe fn Clipboard::wayland_guest` must be
  live and must outlive the clipboard. It appears in exactly two places:
  the `from_foreign_display` call inside the crate, and the `unsafe`
  call in `freminal-windowing` that discharges it. Neither is a model
  for other `unsafe`.
- **`xtask`** -- build/CI orchestration. Subcommands: `ci`, `build`,
  `check`, `check-windows`, `check-macos`, `check-gl-pixel`, `check-docs`, `lint`,
  `lint-markdown`, `test`, `test-wayland` (the live Wayland clipboard
  and keypad tests under headless sway; need `nix develop .#wayland-test`),
  `test-x11` (the live X11 clipboard test under `xvfb-run`; needs
  `nix develop .#gl-pixel` or `.#wayland-test`), `coverage`, `deny`, `machete`, `terminfo`,
  `prune-target`, `fuzz`, `fuzz-smoke`,
  `fuzz-replay`, `fuzz-cmin`, `fuzz-list`.

### Terminal mode representation

If a mode has an enum in `freminal-common/src/buffer_states/modes/`,
that enum is the type used everywhere -- never a raw `bool`. See
`freminal-architecture` for the full surface.

`freminal-architecture` adds that raw `bool` is OK "only when no enum
exists". **That hatch is narrower than it reads**, and
`freminal-state-representation` takes precedence: if the value is
transported -- through `TerminalSnapshot`, a channel, or any public
signature -- create the enum rather than taking the hatch. Every mode
reaching the GUI crosses the snapshot boundary, so that is nearly all
of them. A raw `bool` is fine only for a value that never leaves the
function computing it.

That rule generalises beyond modes: state is a **named domain enum**
(`BlinkState::Enabled`), never a bare `bool` and never a shared generic
`Enabled` / `Disabled`. Bool *parameters* are forbidden outright. The
three cases where a `bool` is still correct -- independent simultaneous
signals, modifier sets, and TOML config toggles -- are enumerated in
`freminal-state-representation`, which also records that the runtime
cost of the fix is measured at zero.

### Keybindings

Every keyboard shortcut goes through the `BindingMap` system. The
four-step ritual (KeyAction variant, default binding, dispatch,
documentation in `config_example.toml`) is in `freminal-architecture`.
Hardcoded shortcuts outside `BindingMap` are forbidden.

---

## Development Environment & Verification

### Build & test commands

| Command                                                                | Purpose                                                                                |
| ---------------------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| `cargo xtask ci`                                                       | Full CI: lint + rustdoc (`check-docs`) + deny + machete + build + test + bench compile |
| `cargo xtask test`                                                     | Full test suite: nextest (lib/bin/integration) + doctests                              |
| `cargo nextest run --all`                                              | Quick test run while iterating (does NOT run doctests)                                 |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Lint with strict warnings                                                              |
| `cargo machete`                                                        | Detect unused dependencies                                                             |
| `cargo xtask lint-typos`                                               | Spelling, including inside `snake_case` names (the `typos` commit hook runs the same)  |
| `cargo bench --all`                                                    | Run all benchmarks (Criterion)                                                         |
| `cargo bench --no-run --all`                                           | Compile benchmarks without running                                                     |
| `cargo xtask coverage`                                                 | Generate coverage report (lcov)                                                        |
| `cargo fmt --all -- --check`                                           | Check formatting                                                                       |
| `cargo xtask check-windows`                                            | Clippy for windows-gnu: all targets, then lib/bin-only (`default` shell)               |
| `cargo xtask check-macos`                                              | Clippy for aarch64-apple-darwin, minus `freminal`/`freminal-notify` (`default` shell)  |
| `cargo xtask check-gl-pixel`                                           | Clippy on `freminal` with only the `gl-pixel` feature                                  |
| `cargo xtask check-docs`                                               | Rustdoc for the workspace with `-D warnings`                                           |
| `cargo xtask terminfo`                                                 | Regenerate `res/terminfo/` + `.tar` from `res/freminal.ti`                             |
| `cargo xtask prune-target`                                             | Report superseded units in `target/debug`; `--delete` removes them (Linux)             |
| `cargo xtask changelog check`                                          | Validate `changelog/` + `changelog.d/`; fail if `CHANGELOG.md` is stale                |
| `cargo deny check`                                                     | Advisories, licences, bans, sources (also a required CI job)                           |
| `nix develop .#fuzz --command cargo xtask fuzz-replay`                 | Replay fuzz seeds + regressions (required CI gate)                                     |
| `nix develop .#fuzz --command cargo xtask fuzz <t> --time 300`         | Fuzz one target for 5 minutes (see `fuzz-list`)                                        |
| `nix develop .#fuzz --command cargo xtask fuzz-corpus pull`            | Fetch the persistent fuzz corpus (`push` publishes it)                                 |

Fuzzing procedures (targets, corpus policy, sandbox, triage) are in
`fuzz/README.md`.

One markdownlint config applies here: `.markdownlint-cli2.yaml`, used by the
pre-commit hook, `cargo xtask lint-markdown` and CI alike. It is stricter than
the shared `precommit-base` config, which `flake.nix` overrides: MD033 (inline
HTML) and MD060 (table column alignment) are enabled, so a table row one
character too wide is rejected at commit.

### Verification suite (mandatory before "done")

1. `cargo xtask test`
2. `cargo clippy --workspace --all-targets --all-features -- -D warnings`
3. `cargo machete`
4. `cargo xtask lint-typos`
5. `cargo xtask check-docs`

Steps 4 and 5 are gates CI enforces that **steps 1–3 do not reach**.
Neither clippy nor the tests run rustdoc, so a broken or private doc
link passes steps 1–3 and fails CI. `cargo xtask ci` and `lint` run
both; the list above does not, which is the whole reason they are
named.

Step 4 is there because **`codespell` misses a misspelling inside a
`snake_case` name**: it reads a long `snake_case` identifier as one
unknown token and passes it, though it catches the same word on its
own. `typos` splits the identifier and catches the misspelling inside.
It is a commit hook beside `codespell` and a CI step, and all three
(the hook, the CI step and `cargo xtask lint-typos`) make the same run
over the whole tree, with `typos.toml` as the only exclusion list. (That
includes your untracked files unless git ignores them, so a stray local
file can stop a commit.) The
step stays in this list because a checkout whose dev shell was last
entered before the hook existed does not have it. Without step 4 a
change could satisfy every mandatory check here and still fail CI,
as has happened: a misspelled word inside a long test name (see
`DESIGN_DECISIONS.md`, "Typos gate in CI").

Additionally, **before opening a PR** — especially for changes touching
`#[cfg(windows)]` code, `portable-pty`, cross-platform paths, or
threads/closures — run `cargo xtask check-windows` from the `default`
dev shell to catch Windows-only compile errors and lints locally. See
the `freminal-windows-crosscheck` skill.

**`fuzz/` is excluded from the workspace**, so `--workspace` and `--all`
never see it: its formatting, clippy, unit tests, scaling tests and seed
replays are reached only by `cargo xtask fuzz-replay`, which is not in
the list above because a cold run costs about an hour of processor time.
Run it before opening a PR that changes anything under `fuzz/`, or that
changes an API or a behaviour its targets exercise.

If any step fails, fix it. Don't ship around it. The `testing-mandate`
skill expands the "what done means" definition.

### Tooling

- Nix devshell is the preferred environment (`nix develop` or
  `direnv allow`).
- Missing tools indicate an incomplete environment, not broken code.
  Don't work around missing tools by modifying logic. Full rule in
  the `flake-dev-shell-discipline` skill: add to `flake.nix`, then
  stop and wait for the user to run `nix develop`.

### Performance parity harness (desktop)

`assets/profiling/parity/` drives real `freminal`, WezTerm and Ghostty windows
with synthetic input (`wtype`) to measure matched workloads -- see
`Documents/PROFILING.md`. Because it opens real windows and drives real input
on the maintainer's desktop, running it needs the maintainer's explicit
go-ahead; it is not something an agent starts unattended the way a benchmark
or test run is. Before that run: stop input-sharing tools (`lan-mouse` and
similar) and quit, or otherwise make reading again, any client that has
stopped reading its socket (an idle 1Password has done this). The harness's
own desktop guards (in-flight fd headroom, stuck display-server readers,
input-sharing detection) refuse the run otherwise, and that refusal is
correct: it is protecting the user's own desktop processes from the load the
harness generates. Never work around a refusal by raising its limits or
disabling a check -- fix the condition it is reporting.

---

## Branch & Commit Workflow

- All implementation work happens on feature branches, never directly
  on `main`.
- Branch naming: `task-NN/short-description` (e.g. `task-02/cli-config`,
  `task-06/test-gaps`). One branch per major plan task.
- Commits follow conventional-commits format. Plan-subtask commits
  reference the subtask number: `refactor: 30.3 -- replace casting
suppressions in freminal-common`. Combining multiple subtasks into
  one commit is acceptable under specific conditions; see
  `commit-discipline`.
- A change users can notice adds a changelog fragment in `changelog.d/`,
  or edits the one its unreleased feature already has
  (`freminal-changelog`); a PR that does neither fails the "Changelog
  fragment" check unless it carries the `no-changelog` label.
- Each commit must leave the test suite (`cargo xtask test`) passing. No broken
  intermediate states.
- `--no-verify` is forbidden on commits. See `precommit-fix-loop` if a
  hook rejects.

### Worktrees

- Create one with
  `git worktree add -b <branch> /home/fred/GitHub/freminal-<n> <base>`.
- Once per clone, enable per-worktree config (the next command fails
  without it): `git config extensions.worktreeConfig true`.
- Point its hooks at the main checkout with an **absolute** path:
  `git -C <worktree> config --worktree core.hooksPath /home/fred/GitHub/freminal/.git/hooks`.
  The absolute path is mandatory -- the shared relative `.git/hooks`
  resolves from the worktree's own `.git` file, not the main checkout,
  and silently breaks there. Also link `.pre-commit-config.yaml` from
  the main checkout.
- Run cargo from inside the worktree, through its dev shell:
  `cd <worktree> && nix develop . --command …`. `nix develop`
  keeps the caller's working directory, so run from the main checkout
  it builds and tests the main checkout's code. An agent shell's
  ambient `cargo` can be stale relative to the worktree's own
  `flake.lock`.
- Never run prettier (or any formatter) over a whole plan document.
  The pre-commit hook excludes `.md` from prettier, so a whole-file
  run reformats sections the task never touched. `cargo xtask
  lint-markdown` is the check to run instead.

---

## Working Modes

Agents may be instructed to operate in one of:

- **READ_ONLY_AUDIT** -- no code changes; find broken invariants, dead
  code, inconsistencies.
- **DESIGN_CRITIQUE** -- compare implementation to intended
  architecture; identify drift.
- **TEST_GAP_ANALYSIS** -- find missing test coverage; describe
  untested scenarios.
- **PATCH_PROPOSAL** -- describe intended changes; explain why
  correct; identify risks.
- **PATCH_IMPLEMENTATION** -- implement only the approved proposal;
  minimal diffs; update tests.

The orchestrator spawning sub-agents uses the more granular
**READ-ONLY / CODE-REVIEW / IMPLEMENTATION / COMMIT** action classes
documented in `agent-orchestration-protocol`. Use that when
decomposing.

---

## Multi-Step Task Protocol

For tasks with ordered dependencies (e.g. multi-phase refactors):

1. Read the entire task document before doing anything.
2. Reconcile the document against git before trusting it: check the
   current branch, whether it is pushed, and whether it is ahead of
   or behind the target branch -- recent commits may already
   implement steps the document still shows as open. A plan document
   records intent; only git records what actually landed. Where they
   disagree on *bookkeeping* -- a step done but still shown open --
   git wins and the document gets corrected in passing (for
   `MASTER_PLAN.md` specifically, `freminal-plan-status-lifecycle`
   governs the status values). Where they disagree on *substance* --
   the plan's technical premise no longer matches the code -- that is
   an `autonomy-boundaries` hard stop, not a correction.
3. Find the first incomplete step.
4. Execute it. Keep its scope exactly as written.
5. Run the verification suite -- confirm it passes.
6. Update the tracking document: mark the step complete, add a brief
   note.
7. Continue to the next step.

Each step must leave the test suite (`cargo xtask test`) passing before the next one
starts -- a red suite is a full stop, not something to fix on the way
past. `autonomy-boundaries` governs when to continue and when to stop;
the assigned scope is the boundary, not a step count. Finish the
version, then report.

Pre-existing bugs surfaced mid-task become numbered cleanup entries in
the host task's plan section, numbered `NN.CM` in the task's own
numbering space (`145.C1`, `145.C2`, ...). Each entry records where it
was found, its impact, the scope of the fix, the approach, how it is
verified, and a status with a home: fixed in this task (and in which
commit), or scheduled to a named later task or a `FUTURE_PLANS.md`
entry. Nothing is left unscheduled. An entry keeps its number when it
moves: Task 212's stub in `FUTURE_PLANS.md` C.8 carries `152.C2` and
`137.C17` from earlier tasks. This is the freminal form of
the generic procedure in `agent-orchestration-protocol`.

---

## Testing Philosophy (headlines)

Testing is first-class code. Tests must be hermetic, order-independent,
focused on observable behavior, written for humans first. Coverage
target: 100% across crates. Duplication in tests is acceptable if it
improves clarity. Full mandate in `testing-mandate`; benchmark
procedure in `performance-benchmarks` + freminal-specific catalog in
`freminal-bench-table`; flake rules in `flaky-tests-are-bugs`.

---

## Documentation Rules

- Do NOT create new markdown files by default. (See
  `no-summary-documents` for the full prohibition list.)
- Documentation must serve a clear, durable purpose.
- Propose documentation changes before creating files.
- Avoid duplicating information already present.
- **Escape-sequence changes have a mandatory reference-data update** --
  see `freminal-escape-sequence-docs`.

---

## AI-Specific Rules

- Do NOT invent APIs.
- Do NOT guess terminal semantics.
- Do NOT silently change behavior.
- Do NOT refactor unrelated code.
- Do NOT create new markdown files unless explicitly requested.
- If intent is unclear, stop and ask.

---

## When to Stop

`autonomy-boundaries` carries the generic trigger list, including the
rule that irreversible operations need approval even when they are in
scope. These are the freminal-specific additions:

- Requirements are ambiguous, or behavior is unclear / under-specified.
- A change would weaken a stated invariant -- particularly the
  lock-free architecture or the crate dependency direction.
- You're tempted to "fill in" missing terminal semantics. Look it up in
  the spec or stop; do not infer what an escape sequence "probably"
  does.
- A sub-task requires modifying files outside its assigned scope.
- A plan document marks the task `TENTATIVE` or "needs maintainer
  approval".
- A test needs its tolerance loosened to pass. That is a red flag, not
  a fix.

Note what is deliberately **not** on this list any more: "you feel
unsure but think you can guess". It was unfalsifiable -- an agent can
always claim it, so it licensed stopping anywhere. Uncertainty about
*terminal semantics* is a real stop (above); a general feeling of
unease about correct in-scope work is not.

Correctness > completeness > speed.
