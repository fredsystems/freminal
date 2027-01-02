# FUTURE_PLANS.md — Freminal Deferred & Unscoped Work

## Overview

This document holds work that is **not in a version**. What is in a version is in `MASTER_PLAN.md` and that version's plan
document. Completed versions' plans are retired; their durable decisions are in `DESIGN_DECISIONS.md`.

- **Every entry says what would bring it back:** its trigger, or one of the patch slots below.
- **An entry that is finished is deleted** in the pull request that finishes it (maintainer, 2027-01-02). Git keeps the text.
- **An entry that moves into a version is removed from here.** "Entries That Left" below says where it went.
- **Numbers are never used again,** so an old reference cannot point at a different entry.

### Severity Ratings

| Rating       | Meaning                                                            |
| ------------ | ------------------------------------------------------------------ |
| **Critical** | Users will abandon the terminal immediately without this           |
| **High**     | Serious daily-use friction; power users will notice within minutes |
| **Medium**   | Noticeable gap but workarounds exist; affects specific workflows   |
| **Low**      | Polish item; absence is tolerable but presence signals maturity    |

### Patch Slots

Older defects, grouped by the code they touch. After each minor version, and after the patches that clear the defects it caused,
**one slot is worked through, until none is left.** A patch runs by itself only when a defect of Medium severity or higher is
waiting. Slot 4 holds none, so its entries fill spare room in other patches.

| Slot | Theme                     | Entries                                        | Highest severity    |
| ---- | ------------------------- | ---------------------------------------------- | ------------------- |
| 1    | Prompts                   | B.115, B.135, B.109, B.114, B.119              | Medium              |
| 2    | Keyboard, focus and paste | B.108, B.116, B.110, B.132, B.133              | Medium              |
| 3    | Settings                  | B.102, B.75, B.86, B.94, B.155                 | Medium              |
| 4    | Layouts and windows       | B.120, B.91, B.101, B.112, B.148, B.154, B.187 | Low                 |
| 5    | Output and the rest       | B.96, B.62, B.118, B.121, B.130, B.151         | Medium if confirmed |

B.96 has to be reproduced before anything is changed. B.118 is due by its own count, in about the middle of January 2027, and
does not wait for its slot.

### Entries That Left

On 2027-01-02 the whole backlog was gone through. These entries are in a version now:

| Entry                                                         | Now        | Version |
| ------------------------------------------------------------- | ---------- | ------- |
| B.107, B.111, B.139, B.157, B.158, B.167, B.168, B.169, B.175 | themselves | v0.14.1 |
| B.159 to B.166, B.171                                         | themselves | v0.14.2 |
| B.126                                                         | Task 306   | v0.18.0 |
| B.48                                                          | Task 310   | v0.19.0 |
| B.49                                                          | Task 311   | v0.19.0 |
| B.131                                                         | Task 314   | v0.20.0 |
| B.28, B.78                                                    | Task 88c   | v0.23.0 |
| B.106                                                         | Task 316   | v0.24.0 |
| B.100                                                         | Task 317   | v0.25.0 |
| B.67                                                          | Task 318   | v0.25.0 |
| B.55                                                          | Task 319   | v0.25.0 |
| B.65, B.90                                                    | Task 320   | v0.25.0 |
| B.46, B.87                                                    | Task 322   | v0.29.0 |
| B.19                                                          | Task 323   | v0.29.0 |
| B.29                                                          | Task 324   | v0.29.0 |
| B.11, B.152                                                   | Task 325   | v0.29.0 |
| B.123, B.125, B.138                                           | Task 326   | v0.30.0 |
| B.142                                                         | Task 327   | v0.30.0 |
| B.63                                                          | Task 328   | v0.30.0 |
| B.98, B.99, B.129, B.143, B.144, B.156                        | Task 330   | v0.32.0 |
| B.84                                                          | Task 290   | v0.32.0 |
| B.54                                                          | Task 331   | v0.33.0 |
| B.76                                                          | Task 332   | v0.33.0 |
| B.68, B.77                                                    | Task 333   | v0.33.0 |

v0.14.1 was activated on 2027-01-02 and its nine entries took task numbers there: B.111 is Task 335, B.107 is 336, B.139 is 337,
B.157 is 338, B.158 is 339, B.168 is 340, B.167 is 341, B.169 is 342 and B.175 is 343. **All ten of that version's items were
kept**, so B.167 and B.169 did not move to v0.14.2; they stand as its named relief if it runs long. Two entries went the other
way on the same day: **B.190 and B.191 were created directly in v0.14.2**, by the restructuring audits, and were never in this
file.

These were deleted. Their text is in `git show 1c066f40:Documents/FUTURE_PLANS.md`.

- **Finished, or the work of a numbered task:** A.2, B.1, B.2, B.3, B.7, B.8, B.13, B.21, B.34, B.35, B.36, B.37, B.39, B.40, B.45, B.56, B.59, B.60, B.69, B.74, B.79, B.82, B.85, B.124, B.147, C.2, C.3.
  B.34 was solved differently: it asked for the Home Manager module to be generated. The module is still written by hand, and a test
  finds what it leaves out (B.188).
- **Open points moved to `DESIGN_DECISIONS.md`:** B.14 ("What the harnesses still leave open", Task 123), B.32 ("The flood gap was
  saturation", Task 174) and B.44 ("Unscroll and Saving From Top-Anchored Regions", Task 142).
- **Too vague to act on:** B.12, C.1.
- **Real, but not worth an entry:** small costs, accepted limits, and ideas that nothing has called for. Not every cost was
  measured. B.10, B.15, B.17, B.20, B.25, B.26, B.30, B.57, B.92, B.103, B.122, B.134, B.137, B.140, B.153.

**A measurement that is owed is not an accepted cost.** An entry for one stays until the result is recorded. So does the record of a
fault seen once whose cause is not known.

---

## Category B — Deferred Features and Defects

**Next free entry number: B.195.** This line is the only source for it. **Do not work it out from the headings below:** an entry
that has moved into a version keeps its number and its text lives in that version's plan document, not here, so the highest
heading in this file is lower than the highest number allocated. B.190 and B.191 were allocated on 2027-01-02 straight into
v0.14.2 and have no heading here at all. Raise this line in the same change that allocates.

### B.9 — Logging Hygiene & Targeted Filters

**Severity: Low** | **Reference: internal audit (2026-05-17 from `bugs.txt`)**

The codebase has accumulated a large volume of `debug!` and a smaller volume of `trace!`
calls. Two related problems make the current state useless for actual debugging:

1. **Wrong levels.** Many sites that fire on every PTY batch, every render frame, or every
   parsed escape sequence are emitted at `debug!`. Running with `RUST_LOG=debug` produces
   firehose output dominated by routine activity, which drowns out the rare interesting
   message a developer is actually trying to find. Most of these calls should be `trace!`.
2. **No grouping / no targeted filtering.** `tracing` supports per-target filters
   (`RUST_LOG=freminal::gui::renderer=debug,freminal::pty=trace`), but Freminal does not
   organize its instrumentation around stable target names. There are no documented "log
   groups" (e.g. `parser`, `render`, `pty`, `mux`, `recording`) that a contributor can
   enable in isolation while debugging one subsystem.

**Proposed scope:**

- Audit every `debug!` / `trace!` call in the workspace and reclassify against an explicit
  rubric: `debug!` = one-shot lifecycle / configuration / per-user-action events; `trace!`
  = per-frame, per-batch, per-byte, per-sequence events.
- Establish stable `target = "..."` names per subsystem and apply them via tracing spans
  or explicit `target:` parameters. Suggested groups: `freminal::parser`, `freminal::render`,
  `freminal::pty`, `freminal::mux`, `freminal::recording`, `freminal::config`,
  `freminal::input`, `freminal::layout`.
- Document the group names in a new `Documents/LOGGING.md` (or in `agents.md`) so users
  and developers know which filters to use.
- Optional: add a `[logging.targets]` config section so users can persist their preferred
  filter set without exporting `RUST_LOG`.

**Out of scope for the initial pass:**

- Structured logging (JSON output) — possibly worth a later task but orthogonal.
- Sampling / rate-limiting of high-frequency events — keep as a follow-up if firehose
  output is still a problem after reclassification.
- Replacing `tracing` with another framework.

**Primary files:** workspace-wide audit; concentrated in
`freminal-terminal-emulator/src/`, `freminal-buffer/src/buffer/`, `freminal/src/gui/`,
and `freminal/src/io/`.

**Trigger:** a bug report whose debug log is unusable. **Scope:** Medium (mostly mechanical reclassification but spans every crate).

---

### B.18 — Notice an Echo Change That No Output Follows

**Severity: Low** | **Reference: Task 155 (`DESIGN_DECISIONS.md`, "Every Display Change Gets a Frame")**

The PTY reader refreshes the `echo_off` flag (lock icon, hidden cursor) only after a read. A
program that restores echo and then prints nothing (`sudo` or `ssh` before a silent command)
leaves the stale state until the next output. Noticing it needs a timed poll in the reader while
echo is off (`freminal-terminal-emulator/src/io/pty.rs`, a readiness method in the vendored
`portable-pty`, and a wake in `freminal/src/gui/pty.rs`); Unix only, since ConPTY reports no echo
state. **Trigger:** a user report of a wrong echo state that persists until the next output.
**Scope:** Medium.

---

### B.22 — Escape-Sequence Examples Rendered by the Emulator

Deferred from Task 19. Feed each escape-sequence entry's example to a headless
`TerminalEmulator`, turn the resulting snapshot into HTML, and export it in the `site-data`
bundle, so each example on freminal.com shows exactly what freminal draws. **Trigger:** Task 313
(export a block), which supplies the HTML renderer. **Scope:** Medium (a snapshot-to-HTML
renderer in xtask, colours from the theme data, one new bundle file).

---

### B.23 — Test the Settings-Discard Teardown

**Severity: Low** | **Reference: Task 133.C1**

Confirming the close of a window that owns a Settings modal with unsaved edits ends the settings
session and closes the Settings OS window (`finish_settings_discard` in `gui/consent/outcome.rs`).
That half has no test, and had none before it moved: it needs a `freminal_windowing::WindowHandle`,
which borrows a winit `EventLoopProxy` that cannot be built without an event loop, and
`end_settings_session` needs the handle too. A seam means a handle trait across windowing's API,
which would also reach `apply_visual_preview`. **Trigger:** a windowing API change that adds a
handle abstraction for other reasons, or a regression in this path. **Scope:** Medium.

---

### B.24 — Vendor `conv2` If It Is Abandoned

**Severity: Low** | **Reference: Task 198 (R198.10)**

Every production numeric conversion in freminal goes through `conv2`
(`freminal-numeric-conversions`). The crate is old and gets few releases. It also keeps
`thiserror` 1 in the dependency graph next to `thiserror` 2. Neither of those is a reason to
replace it: it is correct, small and has no advisory. Task 198 reviewed it with the other
long-unreleased dependencies and left it alone. If it is ever abandoned, vendoring it is
cheap: about 1,600 lines with little lint debt. It would follow the
`freminal-vendored-crates` procedure, which also moves it to `thiserror` 2 under the
vendoring rule. **Trigger:** a RustSec `unmaintained` advisory for `conv2`, or its repository
being archived. **Scope:** Small (import, lint fixes, `vendored.md`, one workspace path
dependency).

---

### B.27 — `config.json` Embeds Website URL Paths

**Severity: Low** | **Reference: Task 19 (`DESIGN_DECISIONS.md`, "Website and the Site-Data Bundle")**

Three descriptions in the published `config.json` hold a path on the website: `/docs/keybindings/`,
`/docs/configuration/#presets` and `/docs/configuration/#custom-themes` (`SECTION_POINTERS` in `xtask/src/site_data/config.rs`).
If the website moves a page or renames a heading, the link breaks and nothing in this repository notices. The website's repository
cannot see that freminal depends on its paths.

**Approach:** export a structured cross-reference (for example `reference: "keybindings"`) in place of a URL in the text, and let
the website make the link. It needs a new `schema_version` in `manifest.json` and the website's schema changed with it
(`freminal-site-data`). **Trigger:** the website's URL layout changes, or the next change to the shape of `config.json`.
**Scope:** Small, in both repositories.

---

### B.31 — `fuzz-replay` Once Failed to Find `target/debug/xtask`

**Severity: Low** | **Reference: Task 159. Seen once, on 2026-12-08**

**This entry is the record of the first time.** One run of `nix develop .#fuzz --command cargo xtask fuzz-replay` failed with
ENOENT on `target/debug/xtask`, and passed when it was run again.

**Suspected, not confirmed:** the `default` and `fuzz` dev shells build the same xtask binary with different toolchains into one
target directory, so one shell's build replaces the binary while the other runs it. ENOENT on exec also fits a binary whose ELF
interpreter is missing in the other shell.

**Trigger:** a second time. It is then root-caused and not retried (`flaky-tests-are-bugs`). **Approach:** reproduce it by running
`cargo xtask` from the two shells in turn in one checkout. If that confirms it, give the `fuzz` shell its own `CARGO_TARGET_DIR`
for xtask (`flake-dev-shell-discipline`). **Scope:** Small.

---

### B.33 — Fuzz Targets Deferred by the Coverage Review

**Severity: Low** | **Reference: Task 165 (`DESIGN_DECISIONS.md`, "Security Tooling", "Nightly time,
reach and heat")**

- an icon-decode target for `freminal-notify` (needs a visibility seam in that crate and pulls
  `zbus` into the fuzz build): with the next `freminal-notify` change;
- colour-spec and Unicode differential targets: with the next change to that code;
- a variant with a bounded reply-queue byte budget: at the next nightly retune.

**Trigger:** as listed per item. **Scope:** Small per target (`freminal-fuzz-coverage`).

---

### B.38 — Manual Checks Never Recorded

**Severity: Low** | **Reference: Tasks 160, 161, 178, 179**

- The Settings font picker lists `Caskaydia Cove Nerd Font` (the non-Mono variant) on Linux.
- The first `wayland`-flagged coverage upload: dispatch `wayland-test.yml` with `--coverage` and
  confirm Codecov shows the Wayland guest covered.
- On macOS and Windows, a middle click does nothing and logs no error (PRIMARY is inert there); run
  with Task 88c's Windows session and Task 212's macOS session.
- GNOME and KDE rows of the clipboard and PRIMARY checklists in `PROFILING.md`, including that a copy
  the compositor rejects is not kept.

**Trigger:** the next session on each platform. **Scope:** Small (manual runs).

---

### B.41 — Take Runs of Plain Body Bytes in APC and DCS Strings

**Severity: Low** | **Reference: Task 196 (cleanup entry 196.C1)**

Task 196 made the OSC string state take runs of plain body bytes in one step (about 40
instructions per byte of a long OSC body, down from about 220). The APC parser (kitty graphics)
and the DCS parser (sixel, DECRQSS, XTGETTCAP, `DCS tmux;`) still handle every body byte through
the whole per-byte machine. Measured on `e9b13402` / Task 196's branch: `bench_parse_kitty_apc_chunks`
(16 chunks of 4096 bytes) is about 105 instructions per byte (callgrind 6.6 M for 65,904 bytes)
and about 318 µs per run, about 200 MiB/s.

**Approach:** the same as Task 196's: a run-length query on each string parser (stopping at every
byte that ends, cancels or is ignored in that string, and at the cap), a bulk append, the trace
advanced with `SequenceTracer::push_slice`, the UTF-8 tracker cleared under S8C1T, and the
`StringScan::PerByte` reference extended to them so `ansi_parser`'s differential oracle covers
them. DCS needs its own rule for `DCS tmux;`, where `ESC ESC` is data, and the sixel decoder may
want the body in one piece anyway. **Trigger:** a profile of kitty graphics or sixel output with
parsing in it, or the next pass over the string parsers. **Scope:** Medium (`apc.rs`, `dcs.rs`,
`ansi.rs`; no behaviour change, verified by differential tests and the fuzz oracle; benches
`bench_parse_kitty_apc_chunks`, `bench_parse_sixel`).

---

### B.42 — Base64 Decoding in the File-Transfer Path

**Severity: Low** | **Reference: Task 196 (cleanup entry 196.C3)**

After Task 196 the OSC parser is no longer the main cost of receiving a kitty file transfer:
`freminal_common::base64::decode` is. Callgrind of `bench_file_transfer` on Task 196's branch:
for `send_plain/4MiB`, `base64::decode` is 862 M of the 1,332 M instructions in
`TerminalState::handle_incoming_data` (65%), against about 344 M (26%) for the parser outside
dispatch; for `chunk_parse/4096`, 523 M of 792 M (66%). Before Task 196 it was about 7% of the
send benchmark, behind about 60% in the OSC per-byte path (Task 102's measurement, recorded with
cleanup entry 102.C35 in Task 196's stub).

**Approach:** measure first which part of `decode_symbols` costs (the per-symbol table lookup
and quantum bookkeeping, or the output pushes), then decode whole quanta four symbols at a time
into a pre-sized buffer, keeping the error offsets and the lenient/strict padding rules exactly.
The `base64` fuzz target and the existing tests pin the behaviour. **Trigger:** file-transfer or
clipboard throughput becoming a user-visible limit, or the next pass over `base64.rs`.
**Scope:** Small (`freminal-common/src/base64.rs`; benches `bench_file_transfer`
`send_plain/4MiB` and `chunk_parse/4096`).

---

### B.66 — Searches Dropped by Output That Scrolls Both Ways

**Severity: Low** | **Reference: Task 142 (cleanup entry 142.C8), narrowed by Task 81 (81.C14)**

**What is left.** Results can still be dropped, or a search abandoned, while a program keeps
renumbering rows in steps that do not merge: scrolling above a pinned line and unscrolling in turn, or
scrolling regions with different bottom lines. (The second is read from the code, not reproduced.)
It takes one of:

- between two frames, steps times the matches in the rows they renumber passing 250,000
  (`SEARCH_TRANSLATION_BUDGET`): 43 steps when a 124 by 50 window is full of pinned matches;
- more than 2,048 unmerged steps during one search (`SEARCH_CHAIN_STAGE_LIMIT`).

**What a user would see:** results that appear and vanish, or "Searching…", until the output stops.
Then the search comes back by itself.

**History.** This entry was once broader: any output that renumbered rows on every batch, such as an
application streaming under a status line, could overtake each corpus, and search refreshed only when
the output paused. The method first proposed, translating a late corpus through
`reflow_since(reply.reflow)`, could not work: the GUI acknowledges a reflow in the frame it applies it
and the log then drops those entries, so by the time a late reply arrives the log no longer reaches back
to it. Task 81 did what the entry named as the alternative. The pane keeps the splices it has followed
since its last request and brings late corpora and results up to date through them, and an ordinary
one-way stream merges into one step however long it runs.

**Approach (design open):** merge a scroll with the unscroll that undoes it, or carry matches in more
than one frame. **Trigger:** a report of search results flickering or not arriving during output.
**Scope:** Small to medium.

---

### B.70 — Shell Integration for macOS's Built-in Bash as a Login Shell

**Severity: Low** | **Reference: Task 219 (cleanup entry 219.C21, ruling R219.5)**

Apple's `/bin/bash` (bash 3.2, `bash-144`) never reads `$ENV` when started as `bash --posix`:
Apple's `run_startup_files` shadows `posixly_correct` with a local `0` around the interactive
branch, so `$ENV` is read only when the shell is invoked as `sh`. freminal's login launch
therefore cannot load the integration into it, and since Task 219 freminal starts that bash
exactly as without integration. A user gets integration there only by naming `/bin/bash`
explicitly (the non-login `--rcfile` launch).

**Approach:** give Apple's bash the `--rcfile` launch with the script reading the login files
itself (`/etc/profile`, then the first personal login file). It was declined for Task 219
because the shell would not be a login shell (`shopt login_shell` off, `logout` refused,
`~/.bash_logout` not run), breaking the "same kind of shell as without integration"
principle. **Trigger:** user demand for integration in macOS's built-in bash, or a launch that
makes Apple's bash a login shell while still loading the script. **Scope:** Small to medium
(the launch choice, the script's login-file step for a non-login shell, macOS-only tests).

---

### B.71 — Click to Move the Cursor: Right Prompts Defeat the End Clamp

**Severity: Low** | **Reference: Task 211 (cleanup entry 211.C1)**

A click in a prompt asks for cursor keys (`cl=line`) and freminal clamps the click to the end of
the input, because it does not mute the shell's bell the way kitty does. The clamp cannot see a
right prompt: with zsh `RPROMPT` (or fish's right prompt under `cl=line`), a click between the
input and the right prompt sends extra Right keys. The shell stops at the end of the input and
may beep.

**Approach:** freminal's zsh script marks the right prompt (`OSC 133 ; P ; k=r`), the click
target records where it starts, and the clamp stops before it. Verified by a zsh test with
`RPROMPT` and a GUI test whose click in the gap sends exactly the keys to the end of the input.
It was not done in Task 211 because wrapping `RPROMPT` interacts with prompt themes that set it
after freminal's script runs, which wants its own design pass. **Trigger:** a report of beeps
from clicking beside a right prompt, or the next change to the zsh script's prompt wrapping.
**Scope:** Small to medium (the zsh script, the prompt target and its remap, the clamp, a zsh
test and a GUI test).

---

### B.73 — Right-to-Left Runs: Glyph Cells in the Ordinary Paths

**Severity: Low** | **Reference: Task 200 (cleanup entry 200.C12, PR #718 review)**

A run whose first strong character is right to left is shaped right to left, so its glyphs
arrive in visual order. Placement puts each glyph's `x_px` at its own source cell, so text is
drawn where it belongs, but three things still assume increasing column order:

- The ordinary foreground loop (`build_foreground_instances` in `renderer/vertex.rs`) gives each
  glyph a column by adding `cell_width` from the run's start, so the selection, extra-cursor and
  per-cell colour lookups read the wrong cell (a selected Hebrew letter can show another's
  colour).
- Placement measures the last glyph in output order to the end of the run's text
  (`place_single_code_point_cells` and `place_glyphs_by_cell` in `shaping/placement.rs`), so in a
  right-to-left run that glyph's `cell_width` is the whole run's and the sum of a run's widths is
  too large. The renderer's `glyph_cells` (`renderer/vertex/glyph_cells.rs`) works around it.
- A text-sizing block's per-character marks (`BlockDecorationGeometry::character_spans`) walk a
  ligature's characters left to right, so a right-to-left ligature in a block gets its marks in
  mirrored order.

**Approach:** route the foreground loop through `glyph_cells`, give placement a glyph's width up
to the next cell in source order, and walk `character_spans` in the run's order; then drop the
workaround in `glyph_cells`. Callgrind `instanced_fg` and `shaping_*` before and after.
**Trigger:** any right-to-left text work, or a report of wrong selection colour in Hebrew or
Arabic. **Scope:** Small (three call sites, tests with the Hebrew test face).

---

### B.75 — Length Caps for Tab Custom Names and Group Names

**Severity: Low** | **Reference: Task 180 (cleanup entry 180.C3, final review R19)**

Two names a user types are not capped:

- a tab's custom name, entered in the rename field and saved as `custom_name` in layouts;
- a tab group's name, entered in the group editor and saved as `name` in `[[tab_groups]]`.

Neither text field sets a `char_limit`, and layout loading accepts either name at any length.

**Impact:**

- **UI.** The tab bar and the overflow menu cut a name at the tab's width, so a long name looks
  the same as a medium one. But the whole string is laid out and measured on every drawn
  frame, so a very long name costs frame time. The same applies to a group chip and the
  overflow menu's group header.
- **Layout files.** A layout can carry an arbitrarily long name, which is kept and saved back
  unchanged.
- **Trust boundary.** None new. Both names come only from the user: the UI fields, or layout
  files the user writes or saves. A title set by a program through OSC 0/1/2 is already capped
  at `MAX_TITLE_BYTES` (4096 bytes, cut at a UTF-8 boundary) in
  `freminal-terminal-emulator/src/ansi_components/osc.rs`, so the shell-set title shown in a tab,
  and saved as a layout `title`, is bounded today.

**Approach:** one shared cap for both names, so they behave alike.

- **Suggested value:** 256 characters. That is well above what a tab (about 32 average
  characters at `TAB_MAX_WIDTH`) or the overflow menu (about 64) can show, and it bounds the
  per-frame layout cost.
- **Fields:** the rename and group-editor fields stop accepting input at the cap
  (`char_limit`).
- **Layout files:** decide whether a longer name is a validation error, like other broken
  layout files, or is truncated on load at a character boundary. Truncation is kinder to a
  hand-edited file; rejection matches `validate()`'s "reject rather than guess". The choice
  needs a ruling.

**Trigger:** a report of a slow tab bar with a long name, or the next change to either rename
field. **Scope:** Small (one constant, the two fields, the layout load path, and tests at the
cap for both fields and both layout keys).

---

### B.80 — Desktop Flood Parity Run Across the Wakeable PTY Reader

**Severity: Low** | **Reference: Task 199 (ruling R199.5, as amended 2026-12-21)**

**A measurement that is owed.** Task 199 merged on instruction counts and on timed runs on a quiet machine: the wait costs about
0.5 µs per read (`pipe_io/poll_read_4x4k`). The maintainer allowed the desktop parity `flood` run to come after the merge. No
record shows that it was ever run.

**Only the maintainer can run it:** the harness in `assets/profiling/parity/` drives real windows on the maintainer's desktop.

**Approach:** the `flood` workload on the commit before Task 199's merge and on the one after, by the quiet-machine rules of
`PROFILING.md`. Compare CPU per line and record it in the Task 199 section of `DESIGN_DECISIONS.md`. A regression past 15% becomes
a task. **Trigger:** the maintainer's next parity session. **Scope:** Small.

---

### B.81 — `sweep_clusters/10000` Has No Baseline

**Severity: Low** | **Reference: Task 193 (cleanup entry 193.C8)**

193.C8 corrected a fixture in `buffer_row_bench.rs` that had built about 3,100 scrollback rows instead of 10,000. So
`sweep_clusters/10000` now sweeps about three times the rows, and compact rows are among them for the first time. No time has been
recorded since, because the machine was loaded then. `freminal-bench-table` lists the benchmark, but **the 15% gate has nothing
recorded to compare it with**, so a regression there would not be noticed.

**Approach:** one run of `bench_cluster_reclaim` on a quiet machine, in interleaved passes (`performance-benchmarks`), recorded in
the Task 193 section of `DESIGN_DECISIONS.md`. **Trigger:** the same as B.186, before new baselines are next taken for
`buffer_row_bench.rs`; one session settles both. A change to cluster reclamation needs it sooner. **Scope:** Small.

---

### B.86 — Paste-Guard Patterns: Unnamed Limits and Per-Frame Compilation

**Severity: Low** | **Reference: Task 81 (cleanup entry 81.C6)**

The Settings window compiles every paste-guard pattern on every frame its list is shown, only to
colour the invalid ones (`freminal/src/gui/settings.rs`). Both that check and the guard itself
(`PasteGuard::rebuild`, `freminal/src/gui/paste_guard.rs`) call `Regex::new`, so their size limits
are the `regex` crate's defaults rather than named, tested constants. The patterns are the user's own
configuration, so this is wasted work and not a hole.

**Approach:** one compile function with named limits, used by both. Settings keeps each pattern's
verdict and recomputes it only when the text changes. Choose the limit against real patterns: 1 MiB,
which the OSC 99 filter uses, already refuses `(?i)\w{0,60}zq`. **Trigger:** the next change to the
paste guard or its Settings section. **Scope:** Small.

---

### B.89 — Full Rows Overwritten Without an Erase Stay Joined

**Severity: Low** | **Reference: Task 263 (ruling R263.4)**

An erase ends a soft wrap; writing over the row does not. A program that goes back to a wrapped line and
prints full-width rows over it, each ended by a newline and with no erase first, leaves the second row
marked as a continuation of the first, and widening the window joins them. xterm and Ghostty keep the
wrap here too. kitty does not: its flag lives in the last cell, so writing that cell clears it.

**Why it is deferred:** the fix is a check on the text write path, whenever a write covers the row's last
column without wrapping. That is the hottest path in the buffer, and the change would affect
every program that repaints a wrapped line in place, not only those that erase.

**Approach:** end the wrap when a line feed or cursor move leaves a row whose last column was rewritten
since the row last wrapped, which keeps the check off the per-cell path. Measure the parser and insert
benchmarks before and after. Tests: rewritten full rows stay apart on widening, and a line repainted in
place keeps its wrap.
**Trigger:** a report of lines joined on widening where the recording shows no erase, or other work that
already tracks writes to the last column.
**Scope:** Medium.

---

### B.91 — A Pane That Cannot Start Takes Its Layout Neighbors With It

**Severity: Low** | **Reference: `265.C4`**

When a layout or a restored session is loaded, each side of a split is grown from that side's first
pane. If the first pane of a second side cannot be spawned, for example because its `shell` does not
exist, the whole side is left out, including panes that would have started. If a tab's first pane
cannot be spawned, the tab is left out. The error toast names only the pane that failed, so to the
user the layout "came back wrong" (`add_second_sides` and `build_tab_from_resolved` in
`freminal/src/gui/layout_ops.rs`).

**Approach:** build each side as an optional tree. A split with one side built becomes that side, as
closing a pane does, and only a tab with no pane at all is left out. A tab then has to be made from a
tree, not from one pane. Decide what `--hold` holds when the startup tab's first pane fails: today
nothing is held. Tests: a failing first pane on each side of a nested split, and as a tab's first
pane. That the incomplete session is then saved over the complete one is not part of this entry: see
`265.C5`.
**Trigger:** a report of a layout or session that loads with panes missing, or the next change to how
layouts spawn panes.
**Scope:** Small.

---

### B.93 — The ED 0 Benchmarks Do Not Give Stable Times

**Severity: Low** | **Reference: Task 263 (cleanup entry 263.C8)**

Found by Task 263's Criterion run. `bench_erase_display/erase_to_end_of_display_80x24` and
`erase_to_end_of_display_from_home_80x24` moved between -33% and +61% from round to round, before against after, on
a machine at least 97% idle at each sample. Most other benchmarks in the same rounds stayed within a few percent.

- **Impact:** a time from either is not evidence for or against a small change until this is diagnosed. Nothing in the
  output says so. Their Callgrind counts repeat exactly and can be used.
- **Measured since:** both cases on one unchanged build, five rounds, with the buffer dropped inside the timed part and
  with it returned:

  | Case          | Dropped               | Returned              |
  | ------------- | --------------------- | --------------------- |
  | Cursor at end | 8.9 us, -43% to +6%   | 0.6 us, -28% to +9%   |
  | From home     | 9.1 us, -9% to +10%   | 5.8 us, -5% to +8%    |

- **Known:** freeing the buffer is about 93% of what the cursor-at-end case measures.
- **Not known:** why the times move. Returning the buffer narrows the spread and does not end it, so there is another
  cause. `erase_display_200x50` also drops its buffer inside the timed part and stayed within 5%.
- **State:** the from-home case now returns its buffer. It is much steadier and **still not fit to judge a small
  change**. The cursor-at-end case is unchanged.
- **Approach:** find the other cause first, then correct the cursor-at-end case. That changes what it times, so earlier
  times stop being comparable. The full clears, the scrollback erases and most existing snapshot benchmarks also time a
  drop. Do not delete any of them.
- **Verification:** five rounds of one unchanged build agree within 2%.

**Trigger:** the next change to ED 0, or to a benchmark shaped like these, that needs a time. **Scope:** Small.

---

### B.94 — Settings Apply Makes Command-Line Overrides Permanent

**Severity: Low** | **Reference: `78.C2`**

`--shell` and `--hide-menu-bar` are meant for one run. `main.rs` writes them into the loaded config
(`Config::apply_cli_overrides`), the Settings draft is a copy of that config, and Apply saves the whole
draft. So applying any unrelated change writes both flags to `config.toml`.

**To reproduce (not yet run in the program):** start `freminal --shell /bin/sh --hide-menu-bar` with a
config that sets neither, open Settings, change the font size and click Apply. `config.toml` should
gain `path = "/bin/sh"` and `hide_menu_bar = true`. The save step alone is confirmed: a config given
both overrides and then saved holds both values. That the draft copies them was found by reading.

**Approach:** keep the overrides out of the config that is saved, and apply them where the values are
used. Decide first how Settings shows a value that a flag overrides, and what editing it does. Tests:
start with each flag, apply an unrelated change, and the file has neither.
**Trigger:** a report of a flag that stuck, or the next new flag that overrides a config option.
**Scope:** Small.

---

### B.95 — Font and Opacity in a Preset

**Severity: Low** | **Reference: `R78.5`**

A preset can set the theme, shell, startup command, environment and bell. Font family, font size and
opacity were left out because they belong to the window, not the pane. A window has one `FontManager`,
and its cell size sets the grid of every pane in it. The opacity of a pane's own background is already
passed per pane, but the panel fill behind it and the window's clear colour use the global value, so a
pane could not be more transparent than its window.

**Approach:** decide first what a font means in a window with several panes: one font for each pane
(several cell sizes in one window, so split sizing, atlases and reflow all change), or a preset's font
applied to the whole window. For opacity, make the panel fill and clear colour follow the most
transparent pane, and let each pane paint its own background.
**Trigger:** a request for a per-preset font size or opacity, or work that gives panes their own cell
size. **Scope:** Large for fonts, Medium for opacity.

---

### B.97 — Warn When Others Can Read the File-Transfer Password

**Severity: Low** | **Reference: `R78.11`**

`[security] kitty_file_transfer_password` lets a file transfer skip its confirmation prompt. freminal
makes the config readable by its owner alone when it saves one, and warns then if it cannot. Nothing
checks a file freminal did not write: one written by hand, copied from another machine, or generated
by Home Manager into the Nix store, which every user can read.

**Approach:** when a config file that sets the password is loaded, read its mode, following links, and
add a warning to the ones `load_config_layers` already collects. Name the remedy the Home Manager
option already gives: a `FREMINAL_CONFIG` file outside the store. Three things to settle:

- A `0644` file inside a `0700` home directory is private, so the file's mode alone gives false
  warnings. Check the parent directories too.
- At startup these warnings reach only the log, and on Reload Config they are a toast titled "Config
  deprecation". The title has to change, and startup may need a toast.
- Unix only, as the check on saving is. Windows has no mode to read, and reading its access lists is a
  much larger job.

**Considered and rejected: the same warning for a preset's `env`.** freminal cannot tell a secret from
an ordinary variable, so it would fire at every launch on the documented example,
`AWS_PROFILE = "work"`, and teach people to ignore it.

**Not patch work (maintainer, 2027-01-02).** Taken out of patch slot 3. It fails the patch rule twice: it
adds a warning users have never seen, which is a new user-facing surface, and all three points above are
unsettled design. Neither half is urgent -- it is Small and Low -- so it waits for a version slot rather
than being forced into a patch.

**The exposure that matters in practice is the Nix store one**, because a config generated by Home Manager
lands in a world-readable path while holding what amounts to a credential, and that is the documented
route. A `FREMINAL_CONFIG` file outside the store avoids it entirely, which is a documentation sentence
rather than code and does not wait for this entry.

**Trigger:** a report of an exposed password, or the next change to how config warnings are shown.
**Scope:** Small.

---

### B.102 — Keyboard Focus Can Move to an Invisible Settings Control

**Severity: Medium** | **Reference: `78.C7`**

**In ordinary Settings, focus can move to a control that is off screen.** A tab taller than the window
sits in a scroll area. When Tab reaches a control outside the visible part, the area does not scroll, so
the user cannot see what they are about to change. egui does not scroll a control into view when it takes
the focus, text boxes included: buttons, checkboxes, lists and boxes all stay out of sight. This needs no
special configuration, and every feature must work without a mouse.

**Second, a read-only tab cannot be scrolled by keyboard at all.** With a managed or unwritable config,
`show_standalone` (`settings.rs`) disables everything inside the scroll area. Nothing there can
take the focus, and nothing handles Page Up or Page Down, so the lower part of a tall tab needs a mouse.

**How far it reaches:** all 14 tabs other than Presets share that scroll area, and 6 of them are taller
than the default 600 by 500 window. The other 8 fit. A larger window meets fewer, a smaller one more.
Measured on 2026-12-28 by drawing the real Settings window with a default config and pressing Tab
through every control (egui 0.38.1), not yet seen on screen:

| Tab               | Controls that take focus out of sight |
| ----------------- | ------------------------------------- |
| Keybindings       | 130                                   |
| Security          | 27                                    |
| Notifications     | 19                                    |
| UI                | 11                                    |
| Shell Integration | 6                                     |
| Tabs              | 2                                     |

The same 6 tabs overflow with a managed config, where no control in them takes the focus. The Startup tab
fits only while there are few saved layouts. The Presets tab handles both faults itself, and since
Task 79 so does the Theme tab, whose lists made it taller than the window. Both use `settings_scroll.rs`.

**Approach:** fix both once, around the shared scroll area, not control by control. When focus moves to a
widget inside it, scroll that widget into view; let Page Up and Page Down scroll it when no control is
using those keys. Then remove `settings_scroll.rs` and its uses in those two tabs. The keybindings recorder and the scrolling
list inside the Startup tab need a check of their own. Tests, by key events in a short window: Tab
through each tab and the focused control is always visible; in a read-only config the last line of each
tab can be reached.
**Trigger:** the next change to the Settings window's frame, or a report of lost focus in Settings.
**Scope:** Medium.

---

### B.104 — Refuse a Value That Is Not a Table Where a Table Belongs

**Severity: Low** | **Reference: `R78.23`**

The fault is one of shape, in every config and layout section. Two cases are known, a list and a date.

**A list:** serde reads a derived struct from a list as well as from a table, field by field. So `theme =
["SECRET"]` loads, `SECRET` becomes the dark theme's name, and `Config::validate` then refuses it and
quotes it. That is no parse error, so `ParseDetail`, which keeps values out of those, never sees it.
Quoting an unknown theme name is right in itself; the fault is that something else could get there.

**A date:** `toml` hands serde a date as a map with one entry, under an internal key. A section accepts
it and ignores the key, or reports it by that internal name.

**Presets are guarded today**, because an ordinary slip leaked there: `env` holds secrets and sits one
level below the preset's table, and `[presets]` with `env = ["SECRET"]` loaded as a preset named `env`.
`TableOnly` in `preset.rs` refuses it, and the preset, `env` and `[layout.variables]` tables refuse a
date. **The other sections are judged unlikely to leak, not safe:** nothing next to a quoted value there
holds secrets, so someone would have to write a password as a list under `theme`. Until this is done, a
new section that holds secrets beside a value `validate` quotes needs its own check. A comment in
`config.rs` says so.

**Approach:** make every section, and every table inside a layout, refuse anything but a table, in one
place and not type by type. State what is accepted, a TOML table, and not what is refused, so that the
next odd TOML type needs no change. **A check made in serde cannot do that:** `TableOnly` accepts only
what serde calls a map, and a date arrives as one, so spreading it to every section would look finished
and still let dates through. The check has to look at the TOML type of the parsed value before serde
reads it. Keep the message ("must be a table") and the key path. The cost: a config that writes a section
as a list loads today and would stop loading, so it needs a changelog entry. Tests: every section given a
list and a date, found by walking the config's fields so that a new section is covered without a new
test. **Trigger:** a config section that holds a token or password (Task 86a is likely).
**Scope:** Small.

---

### B.108 — Focus Reports Are Wrong for Programs in Another Tab

**Severity: Medium** (wrong information to programs) | **Reference: `78.C15`, `R78.28`**

**This is a defect in the focus-reporting mode (`?1004`).** A program turns it on to be told when it stops
being the one the user is working in, so that it can draw, poll or save differently. freminal reports the
window gaining or losing focus, and focus moving between the panes of a tab, but not a tab switch:
`switch_to_tab_n` and `settle_arrival` in `actions.rs` send nothing. A program in a hidden tab therefore still
believes it has the focus, and the one the user arrives at is not told it gained it. It affects **every**
program that uses focus reporting, in any window with more than one tab. Older than Task 78. Found by reading;
not tried in the application.

**Approach:** on a real change of the active tab, send a loss to the active pane of the tab left and a gain to
that of the tab arrived at, whichever way the switch was made: key, click, menu, new tab, closed tab, moved
tab or group, a notification click (`focus_pane_in_tabs`). The close path already sends the gain
(`notify_active_pane_focused`) and must not send it twice. Then stop telling the new active pane of a
**background** tab that it has the focus, in `close_pane` (`actions.rs`) and `process_dead_panes`
(`frame_drain.rs`): today they must, because nothing tells it later. Decide what a switch made while the
window itself is unfocused sends. Update the `?1004` entry under `docs/vt/`. Tests: each way of switching
sends one loss and one gain, to the right panes, and asking for the tab already in view sends neither.
**Trigger:** the next work on tab switching or focus. It changes what every such program receives, so it is
not a side fix. **Scope:** Small to Medium.

---

### B.109 — The Close Prompt Outlives What It Asks About

**Severity: Low to Medium (a key can answer a prompt before it is visible)** | **Reference: `78.C16`, `R78.27`,
`R78.28`, `R78.40`**

**This is an old fault that a louder one used to hide.** The prompt that asks before closing a tab or pane
with a running command has always stayed open when that tab or pane closed by itself. Confirming then used to
close a different one; since `R78.27` it does nothing, so only the lingering is left: the user is asked about
something that no longer exists, and answering has no effect.

**Two related cases,** found by reading, both older than Task 78, and both when the target has become the last
one in the window while the prompt was open. Confirming the close of a **tab** does nothing, because
`close_tabs_by_id` refuses to close every tab. Confirming the close of a **pane** asks a second time, because
closing the window goes through its own check. Treat both as a window close the user has confirmed.

**A key already on its way can answer a prompt before it has ever been visible,** once for each kind of prompt
in a session. Which key matters: plain Enter confirms only the broadcast prompt, and then what is typed next goes
to every pane of the tab. A close prompt is confirmed by Ctrl+Enter or by the force-close key, and a paste by
Ctrl+Enter (Cmd+Enter on macOS), which are seldom pressed by chance; if one is, a running command ends and the
user never saw the question. Escape cancels any of them unseen, which is harmless.
It is the fault Task 78's work on the close prompt began with, answering something other than what was shown,
narrowed to a single frame and a first appearance. Older than Task 78 (`R78.40`).

- _Cause:_ the first time a window of a given title is shown, egui measures it in a frame that paints nothing,
  and `ConsentQueue::show` counts that frame as the one the prompt was on screen for.
- _Affected:_ paste, broadcast and close prompts. **Not permission requests from programs:** they wait for their
  arming delay, so there is nothing to fix there.
- _Partly closed:_ Task 78 added a second frame when anything else is in the foreground (`owed_a_frame`).
- _Cost:_ **45 existing tests answer a prompt on its second frame,** and always waiting for the extra one
  changes them all. That is what makes this a task and not a fix, and 45 mechanical edits are 45 chances to hide
  a real change: read each, do not replace them in bulk.

**Approach:** the prompt closes itself when its target goes, as `ConsentQueue::drop_closed_pane_prompts` does
for protocol prompts, which leaves close prompts alone today: a pane by its id, a tab by its id, a group when
the last of the tabs it named has gone. The list of running commands it shows can be out of date for the same
reason; decide whether it follows. Tests: each kind of target goes while the prompt is open; another tab or
pane going leaves it open.
**Trigger:** the next work on the consent prompts; B.107 (v0.14.1) uses the same prompt. **Scope:** Small, except the early
key: medium, for its tests.

---

### B.110 — What the One Keyboard Owner Does Not Cover Yet

**Severity: Low to Medium** | **Reference: `78.C17`, `78.C21`, `R78.29`, `R78.32`–`R78.35`**

`FreminalGui::keyboard_owner` (`window_overlay.rs`) names the one surface that has the keyboard in a frame, and
the search bar, the command history list, the layout picker and the preset lists take keys only when it names
them. Task 78 fixed the search bar's own faults that way. These are left, all found by reading and not tried in
the application:

1. **A pane's right-click menu does not keep the keyboard from its pane's open search bar or command history
   list.** It was left because it is a different mechanism from the other menus: each pane holds a
   `context_menu_pos` and draws its own `egui::Area`, so it is not in egui's popup state, which is where the
   menu bar and the tab bar popup are sampled from. It has no Escape handling either, and with focus-follows-mouse moving off it
   onto another pane still moves the focus. It would become a third
   `PaneSurface`, with an Escape that closes it.
2. **The shortcuts for search and command history do nothing in a pane that has either open.** The terminal
   widget skips the pane's key bindings while one is open. So the shortcut cannot bring an open surface back to
   the front, or open the other one; the menu's "Find..." can. The order itself is right
   (`PaneSurface::open`); only the key does not get there.
3. **A click on the part of a list or search bar that hangs over a neighbouring pane also reaches that pane's
   terminal** (selection, mouse report, link). It no longer gives that pane the focus. `terminal/input.rs`
   tests only the pane's rectangle; `pointer_reach` has the answer, and would have to be passed to the widget
   and to the pointer motion hook.
4. **With search and command history both open in the focused pane, a click on the one behind does not bring it
   to the front.** In a pane without focus it does (`focus_pressed_surface`, which returns early for the
   focused pane).

**Trigger:** the next work on pane overlays; the command palette (Task 83) adds a surface here. **Scope:** Small
for each.

---

### B.112 — An Empty `directory` or `title` in a Layout Pane Is Not Treated as Unset

**Severity: Low** | **Reference: `78.C20`, `R78.38`**

In a layout pane, `directory = ""` logs a warning and also stops `--working-directory` from applying to the
pane, and `title = ""` gives a blank title in place of "Terminal". Both are older than Task 78. Task 78 made an
empty `shell`, `TERM` and `preset` count as not set. (`preset` had the same fault, and was fixed there because
Task 78 had introduced it.) An empty `command` is a separate question: B.174.

**Approach:** treat both as not set, and say so in `docs/layouts.md` and `Documents/LAYOUT_FORMAT.md`. Decide it
where the leaf is resolved, so that a variable that turns out empty is covered too.
**Trigger:** the next work on layouts. **Scope:** Small.

---

### B.114 — With Two Dialogs Open, One Key Acts in Both

**Severity: Low to Medium** | **Reference: `78.C21`, `R78.39`**

Dialogs and in-window editors read keys whenever they are open and do not ask
`FreminalGui::keyboard_owner` (`window_overlay.rs`), so two of them cannot settle between themselves whose key it
is. When a program's permission request arrives while the Save Layout prompt is open, Escape cancels both. Older
than Task 78.

**The same happens in the frame in which one loses the keyboard to a prompt.** Checked for every owner: a pane's
surfaces and the pickers no longer act then. Save Layout and the tab group editor still take that frame's text and
keys (tried in a test), and so do the tab name editor, the menus and a tab drag (by reading).

**This is a symptom, not a piece of work of its own:** whoever makes the dialogs ask `keyboard_owner` fixes it as
a consequence. The evidence is written already: `what_the_dialogs_do_with_a_key_agrees_with_the_owner` lists the
seven cases of a pair, a key and the dialog that should not have acted, and its expected list becomes empty.
**Trigger:** the next change to how a dialog reads keys, or a new dialog. **Scope:** Small to medium.

---

### B.115 — A Program Can Keep a Consent Prompt Covered With Toasts

**Severity: Medium** | **Reference: `78.C22`, `R78.39`; older than Task 78, found by reading, not tried**

A program in the terminal can hide the text and the buttons of a consent prompt for as long as it likes, in a
window of any size and with the default settings. Every OSC 52 clipboard write from the active pane, allowed by
default, raises a toast in the middle of the window (`route_osc52_toasts`, `WINDOW_CENTERED`), where the prompts
are. No limit on how often was found, and `notifications.enabled` does not govern it. Up to five toasts stack;
a click closes one while the next arrives. A program's own notifications (OSC 99, off by default) sit at the
top right, reach a prompt only in a narrow window, and can stay until dismissed.

**What is lost is the user's ability to read what they are allowing.** What limits the harm: the keyboard goes
on working, Escape always declines, and a prompt that guards something a program asked for is confirmed by
Ctrl+Enter. **One case is not ruled out:** a toast that goes away just before the click leaves the prompt's
button under the pointer. Toasts are evicted by newer ones, and a program can withdraw its own notification.

**Approach:** hold toasts back in a window while a consent prompt is open there. A toast that is not shown must
neither age nor be lost, and must appear when the prompt is answered. A limit on how often OSC 52 raises a toast
is worth having besides.

**Do not let the prompt win the click while the toast stays painted on top.** A program chooses the text of its
notification, so a click on its "Dismiss" could press a hidden "Allow". That holds for more than toasts: **a
design in which the surface the user sees does not get the click lets whoever controls that surface choose what
the user presses.**

Tests: writes in a loop with a prompt open show no toast over it, and the toasts appear afterwards; a prompt that
arrives under a toast already shown.
**Trigger:** soon. **Scope:** Small to medium.

---

### B.116 — Right-Click Paste Goes to the Focused Pane, Not the One Clicked

**Severity: Medium (text lands silently in another shell)** | **Reference: `78.C22`; older than Task 78, found by
reading, not tried**

A right-click on a pane without focus opens that pane's menu but does not focus the pane. Its Paste sends
`ViewportCommand::RequestPaste` (`terminal/widget.rs`), which names no pane, so the text goes to the focused
one. It is the pointer's version of `78.C17`: the user's own action reaches something other than what they aimed
at.

**Approach:** as a middle-click paste does (`begin_middle_click_paste` in `clipboard_reads.rs`): focus the pane
first, then read the clipboard for that pane, so that a focus change while the read is under way does not
redirect it. Go through the menu's other entries for the same fault (New Terminal, Split). Test: two panes,
Paste from the menu of the one without focus.
**Trigger:** the next work on the pane's right-click menu (B.110 has another fault of it). **Scope:** Small.

---

### B.119 — A Key Bound to Force Close Never Works

**Severity: Low** | **Reference: Task 83; older than Task 83, found by reading, not tried**

`force_close` can be bound (it has no default key) and is meant to confirm the close prompt on screen. While
that prompt is open, `FreminalGui::modal_open` holds back every terminal, and the key bindings are read by the
terminal widget. So the key does nothing in the only situation it exists for. Ctrl+Enter, which the prompt reads
by itself, does work. The command palette leaves the action out for the same reason.

**Approach:** let the close prompt read the binding itself, as it reads Ctrl+Enter, and only once it has been
drawn. Or remove the action, if Ctrl+Enter is enough: say so in the changelog, and keep a configuration file that
binds it loading. Test: with the key bound and the prompt shown, the key closes what the prompt names; with a paste
prompt shown it does nothing.
**Trigger:** the next work on the consent prompts (B.109, or B.107 in v0.14.1). **Scope:** Small.

---

### B.120 — The Save Layout Prompt Belongs to the Application, Not to a Window

**Severity: Low** | **Reference: Task 83; older than Task 83, found by reading, not tried**

Low, because it needs two windows, closing the prompt in one clears both, and the text lost is what is typed within one frame. Raise
it if trying it shows more.

`pending_save_layout` is a field of `FreminalGui`, and every window draws the prompt while it is set. With two windows
open, asking for it in one opens it in both, and each holds its terminals back. It has been so since the prompt was
added (`293f5a8d`, 2026-04-20).

About and Welcome are application state too (`about_window_open`, `welcome`). Closing any of the three in one window
closes it in the others, which then hold their terminals back for the frame that finds it gone, so text typed there in
that frame is lost. Found by reading, not tried. Moving the state into the window fixes both.

**Approach:** move it into `PerWindowState`, as the layout and preset pickers are, so that the prompt opens only in the
window that asked. Test: two windows, the prompt asked for in the second; the first shows
nothing and keeps its keyboard, whichever draws first.
**Trigger:** the next work on layouts. **Scope:** Small.

---

### B.121 — Actions Offered as Available That Do Nothing

**Severity: Low** | **Reference: Task 83, `R83.9`; older than Task 83, found by reading, not tried**

`FreminalGui::action_applicability` promises only that an action it calls `Applies` _may_ do something. The command
palette shows that answer for every action at once, so an available row can do nothing when chosen. All 72 actions
were read against what they do. Task 83 corrected Rename Tab, Previous Command, Next Command and Fold All. **These are
left, and each does nothing the user can see in the state named:**

| Action                                 | Does nothing when                                                                          | To decide it                                                                   |
| -------------------------------------- | ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------ |
| Next Tab, Previous Tab                 | every other tab is in a collapsed group                                                    | `TabManager::is_hidden`                                                        |
| Switch to Tab 1–9                      | that tab is already active                                                                 | the active index                                                               |
| Move Tab Left, Move Tab Right          | the active tab is first, or last                                                           | the active index                                                               |
| Add Tab to New Group                   | the tab bar is hidden: the group is made, but its editor closes unseen                     | as for Rename Tab                                                              |
| Remove Tab from Group                  | the tab bar is hidden: the tab leaves the group unseen                                     | as for Rename Tab                                                              |
| Focus Pane, four directions            | a pane is zoomed, or none lies that way                                                    | the zoomed pane and the published layout                                       |
| Resize Pane, four directions           | a pane is zoomed (the change shows later), no split has that axis, or it is at its limit   | a read-only query on `PaneTree`                                                |
| Force Close                            | the prompt shown is not a close prompt, or has not been drawn (see B.119)                  | a query on the consent queue that takes nothing                                |
| Zoom In, Zoom Out, Zoom Reset          | the font size is at 96 or 4, or is not zoomed                                              | the active tab's effective font size                                           |
| Search Next, Search Previous           | there is one match and it is already centred, or its row has gone                          | the pane's search state                                                        |
| Fold Previous Command, Unfold All      | no fold would be drawn or removed (rows gone, or on the other screen)                      | `compute_fold_ranges`                                                          |
| Clear Scrollback                       | there is no scrollback and no image                                                        | the snapshot                                                                   |
| Copy, the two command-output copies    | the text is blank, or its rows have gone                                                   | **not known to the GUI:** the text is on the PTY thread                        |
| Paste, Paste Unsafe                    | the clipboard has no text                                                                  | **not known to the GUI:** the clipboard is read asynchronously                 |

**And one the other way round, greyed although its key does something.** Fold All is greyed when no finished block
would draw a new fold. If one of those blocks has not been recorded as folded yet, the key records it, folds nothing
the user can see, and **clears the selection** (`ViewState::fold_all`). The answer is right, since there is nothing to
fold; it is the key that should leave the selection alone. Whoever audits this table should check both directions.

**Not in the list, on purpose:** Reload Config with no file, and Reset Terminal in a pane whose program has exited,
change nothing but are **available and explain themselves**. Each raises a message that says why, which a greyed row
could not. The rule (`R83.13`): grey an action when it is inert, silent, and the state is knowable; leave it available
when it acts, when it explains, or when its state cannot be determined.

**Approach:** correct the ones whose state is at hand, each with a test of the state where it does nothing and of the
nearest one where it works. The menus ask the same function, so their entries change with it. **Copy and Paste stay
available, and need a message instead.** They are available only because the GUI cannot tell, and are silent when they
find nothing. A message would move them from "cannot be determined" to "explains", and that is what done looks like.
Greying Paste would need the clipboard read on every frame.
**Trigger:** any work on one of these actions. **Scope:** Small for each.

---

### B.141 — Queued Output Keeps Drawing After Ctrl-C

**Severity: Low** | **Reference: Task 274, `274.C1`**

Ctrl-C reaches a program quickly during a flood of output (Task 274), but output that had already arrived is still
drawn. Up to 256 reads of 4,096 bytes can be queued (`PTY_READ_QUEUE_CAPACITY`,
`freminal-terminal-emulator/src/io/mod.rs`). For line feeds between margins 1 and 150 of a 300x120 screen that is about
23 s of scrolling after the program has stopped, and about 35 s with a text sizing block on each row. **Both are
calculated, not measured:** 256 reads at the measured 90 and 137 ms. By the same arithmetic ordinary output clears in
about 30 ms.

**Why it is low:** the pane keeps updating and keeps taking keys meanwhile, the program did produce that output, and only
output that is very slow to apply shows it.

**Approach:** try a shorter queue and measure what it costs. This is a trade, not a plain fix: the queue is what lets the
reader run ahead of the parser, so a shorter one may lower throughput. First time the real delay from Ctrl-C to the last
change on screen. Then run the gates `flood_seq` and `flood_zeros`, which use a real program and the real reader, at
several queue lengths. Making the line feed itself cheaper would also shorten it.
**Trigger:** a report of output running on after Ctrl-C, or the next change to the read queue. **Scope:** Small.

---

### B.130 — Stopping a Recording Waits Without Limit for a Stuck Disk

**Severity: Low** | **Reference: Task 259 (cleanup entry 259.C12); older than that task; read, not run**

`stop_recording` joins the writer thread on the GUI thread. If the writer is blocked on its file, for example on a
network folder that has gone away, every window freezes until it returns. Quitting has a limit of 2 seconds for the same
wait; stopping has none.

**Approach:** wait on another thread, and raise the "stopped" or "failed" toast when it reports. A recording started
in the meantime must not be confused with the one still finishing. **Trigger:** a report of a freeze on stopping, or the
next change to how a recording is finished. **Scope:** Small to medium.

---

### B.128 — A Recording Does Not Say What the Screen Looked Like

**Severity: Low** | **Reference: Task 259 (`R259.3`)**

Changing the theme, the cursor style or URL detection reaches a running pane's PTY thread
(`InputEvent::ThemeChange`, `CursorConfigChange` and `AutoDetectUrls`) and writes nothing to a recording. So the
**content** of a recorded session can be reconstructed, meaning its text and its layout, but its **appearance**
cannot: a reader does not know which theme or cursor was in use, at the start or after a change.

`ThemeChange` (0x0C) is defined in the format and never written. So are `WindowResize`, `WindowFocus`,
`ClipboardPaste`, `BellEvent` and `WindowMove`. Task 259 removed the unwritten types that a layout replaces; nothing
replaces these six.

The names a user gives to tabs, and tab groups, are missing in the same way: a `WindowLayout` holds the tabs by number
only.

**Approach:** record the appearance when a recording starts and when it changes, as one event holding the
resulting settings, and add tab names and groups to `TabSnapshot`, whose readers ignore fields they do not know.
Then write or remove each of the six types. **Trigger:** opening saved recordings in the application (B.177), a bug report that needs a recording's
colours or cursor, or the next change to the recording format. **Scope:** Small.

---

### B.146 — A Row That Ever Held Sized Text Makes Margin Scrolls Slower

**Severity: Low** | **Reference: Task 269, 2026-12-31. Counted work, not time**

`raised_block_marks` (`freminal-buffer/src/buffer/scroll.rs`) reads every cell between the left and
right margins, at every scroll, on any row that holds sized text (OSC 66) or ever has: the mark on
such a row is not taken away when the text is. A batch of 64 line feeds on a 132x40 screen then
counts about 1,196,000 units of work instead of about 325,000, close to four times.

**It is also why a fuzzing check is weak.** The `consumer_work` target holds line feeds to a limit so
that copying the cells between margins one by one cannot come back unnoticed. Because of this scan,
an input that sent sized text needs a much higher limit, and with margins at half the width of the
screen that copying would be missed. Once the scan is gone, the two limits can be one.

**Blocks that are still there cost more** (Task 82, 2026-12-31, in a release build). Blocks of scale 3 sent between margins
four columns apart wrap at nearly every character and scroll the region each time; most of the time is in
`swap_row_columns`. 64 KB took 0.65 s on a 400x100 screen, against about 0.02 s without margins. It grows in proportion to
the bytes (128 KB: 1.28 s) and nearly to the rows (25 rows: 0.21 s, 400 rows: 2.40 s), and hardly with the columns.
`hint_targets` charges such input more, so that it does not time out; take that charge away again if this gets cheap.

**Why it is low, and not an advisory.** It costs a fixed number of reads for each scroll, in the pane
that sent the output, and Task 274's limit on a batch of output already bounds how long that pane
can stand still.

**Approach, not ruled:** take the mark away once no cell of the row belongs to a block, or keep the
columns the blocks cover beside it. Every path that writes cells has to keep it right.
**Verification:** measure `consumer_work`'s limits again and merge the two; the margin benchmarks in
`buffer_row_bench` with a block on each row.
**Trigger:** the next change to sized text or to scrolling between margins. **Scope:** Small to Medium.

---

### B.148 — A New Tab or a Loaded Layout Starts at the Wrong Size From a Zoomed Tab

**Severity: Low** | **Reference: Task 282, `282.C2`, 2026-12-31. From reading the code, not run**

A tab has its own font zoom and a new one has none. `spawn_tab` (`freminal/src/gui/tab_spawning.rs`) and
`runtime_layout_spawn_size` (`freminal/src/gui/layout_ops.rs`) still start the new programs at the grid and
cell size of the tab in view. From a zoomed tab that is too few or too many columns, corrected by a resize on
the next frames. `spawn_tab` also copies the grid of the focused pane, so a tab opened from a split one starts
at one pane's size.

**Approach, not ruled:** one function for both, which works the grid out from the window's published central
area as `runtime_layout_spawn_size` does, with the cell size of the configured font size
(`FreminalTerminalWidget::cell_size_at`). **Verification:** open a tab, and load a layout, from a zoomed tab and from a
split one: the first grid is the one the next frame would send, and no resize follows.
**Trigger:** the next change to how a new tab is sized. **Scope:** Small.

---

### B.150 — An Old Open Command Block Makes Marks and Clears Visit Every Block

**Severity: Low** | **Reference: Task 276, `276.C2` and `276.C4`, 2027-01-01. Measured, except where stated**

While a command block opened long ago is still open, three things cost more as the command history grows:

- Leaving the alternate screen after a mark for that block was written there visits every block after it. Entering,
  marking and leaving took about 54 µs at 10,000 blocks, the most the default scrollback limit allows.
- `CSI 2 J` visits every block as well: always on the alternate screen, and the first time on the primary one.
- An OSC 133 `A` looks for an open block with its key among all of them (from reading).

The output loop stops a batch after 16 ms and serves a waiting key, so this is a slowdown and not a freeze.

**Approach, not ruled:** the command block log keeps the positions of the open blocks, and of the blocks given an
alternate-screen row, and each of the three visits only those. **Verification:** the scaling check "marks on the alternate
screen" with one old block left open, and the same for `CSI 2 J`, each failing first. What is left must equal what a full
scan leaves. **Trigger:** the next change to the command block log. **Scope:** Small.

---

### B.136 — The Framebuffer Height Is Worked Out in Two Places

**Severity: Low** | **Reference: Task 96, `96.C4`, `R96.19`. From reading the code, not run**

`framebuffer_height` (`freminal/src/gui/app_impl.rs`) and `viewport_framebuffer_geometry`
(`freminal/src/gui/terminal/widget.rs`) hold the same formula. They agree today. If only one of them changed
later, a pane title bar's redraw would land at the wrong height.

**Approach:** the widget calls the shared function. Verify with the existing damage tests of both.
**Trigger:** the next change to either function. **Scope:** Small.

---

### B.135 — A Held Key Can Confirm Two Prompts in a Row

**Severity: Medium, ruled (`R267.2`), not started** | **Reference: Task 267, `267.C3`; also on `main`, by reading**

Hold Ctrl+Enter on a close prompt with a paste prompt queued behind it: the first press confirms the close, and a repeat a
few frames later confirms the paste, which the user may not have read. Reproduced by probe. The close and paste prompts
count repeats on purpose. The permission prompts wait a moment before they can be confirmed.

**Ruled: every prompt needs a press of its own.** Clearing a queue by holding the key is a convenience; confirming a paste
the user has not read is the hazard the paste guard exists to prevent. A prompt then ignores a key that was already down
when it appeared, as the lists and the dialogs of Task 267 do.
**Approach:** in `freminal/src/gui/consent/`, count only first presses. Test: a held key confirms the first of two queued
prompts and not the second; a new press confirms that one.
**With it, a smaller case of a prompt's key acting twice:** with the Close button of About focused, one Ctrl+Enter confirms a
close prompt and also closes About. Reproduced by probe; nothing is lost. Draw About and Welcome disabled under a prompt,
as the dialogs of Task 267 are.
**Trigger:** the next change to the prompts. **Scope:** Small.

---

### B.133 — A Held Paste Key Can Paste Into the Terminal After a Surface Closes

**Severity: Low** | **Reference: Task 266, `266.C2`; read, not run**

Hold the keyboard's Paste key in a text field of a list or dialog, and close that surface with a click while the key is
still down: each further repeat pastes into the terminal. macOS Cmd+V and Windows Shift+Insert take the same path.

**Why Task 266 does not cover it, though the symptom is the same.** Task 266 drops the repeats of a key that went down
while the terminal was held back, by recognising the key in its **key record**. A Paste key has none by the time the
terminal sees it: the windowing layer takes the key whole (`paste_action`, `freminal-windowing/src/paste.rs`), reads the
clipboard asynchronously, and injects the text as an `Event::Paste`. That event does not say which key made it, whether
it was a repeat, or where the press went. So the terminal cannot tell it from a paste the user has just asked for, and
the decision has to be made where the key is still a key.

**Why it is low:** something other than the keyboard has to close the surface, because pressing another key ends the
repeat. The paste guard still applies to what is pasted.

**Approach:** in the windowing layer, remember which widget the first press of a paste key went to, and start no paste
for a repeat once the focus is elsewhere. Task 266's rule holds here too: a repeat whose press was never seen, because
the key was down when the window gained focus, still pastes. First reproduce it. Test: a held Paste key across a surface
closed by a click pastes nothing more; released and pressed again, it pastes.
**Trigger:** the next change to paste shortcuts in `freminal-windowing`. **Scope:** Small.

---

### B.132 — A Program Never Sees a Key Released Under a Surface

**Severity: Low** | **Reference: Task 266, `R266.4`; also on `main`**

A program can ask for key releases (the kitty keyboard protocol's event types). Press a key into it, open a surface
(a list, a dialog, the search bar) while the key is down, and let the key go: the program saw the press and never gets
the release, so for it the key is still down. Reproduced by test with Enter and the command palette.

**The same happens when the chord that switches tabs is let go,** with a second half. Hold Ctrl and Shift, press the key for
Next Tab, and let go a moment later: the old tab's program never gets the releases, and the new tab's program gets both for
keys it never saw pressed. Reproduced by probe; on `main` too, by reading. Task 266 covers a release that falls in the
shortcut's own frame, not one that comes later.

**The tension, which is the reason this is its own entry.** Sending the release means sending input while the terminal
is held back, and stopping exactly that is what Task 266 and the hold itself are for. Any fix has to be narrow enough
that it cannot become a way past the hold: a release only, only for a key whose press that same program was sent, and
never a press, a repeat or text. Task 266 remembers the opposite set, the keys whose press the program did **not** see.

**Approach, not ruled:** remember which keys each program was sent a press for. Either send the release when the key
goes up, or send it as the hold begins, as `release_forgotten_presses` already does for mouse buttons. The second keeps
the held frames silent, but tells the program a key is up that the user still holds, and its repeats would then follow
the release if the surface closes first. A program that did not ask for releases must see no difference.
**Trigger:** a report of a stuck key in a program using event types, or the next change to what is held back.
**Scope:** Small to Medium.

---

### B.61 — Bound the Scrollbar's Hover and Visibility Damage

**Severity: Low** | **Reference: Task 215 (cleanup entries 215.C1, 215.C15)**

A thumb that moves while shown (a scrolled-back view keeping its rows while output grows the
scrollback) is bounded damage since Task 215: `scrollbar_damage_decision`
(`freminal/src/gui/terminal/widget.rs`) returns `ThumbMoved`, and the old and new rects are merged
into the pane's region through `rect_damage_relative_to_terminal`. The thumb appearing, vanishing
or changing its hover alpha still forces a full present. Those are the pointer-exit and
drag-release paths, where the full clear is what keeps a ghosted thumb from being left behind.

**Approach:** bound those cases by the thumb's rect the same way, after a pixel-harness check
(`gl-pixel`) that a scissored clear of only that rect leaves no ghost on pointer exit or drag
release (`freminal-damage-model`: old and new extents, one region for clip, clear, draw and
present). **Trigger:** a profile showing present cost on scrollbar hover, or the next damage-model
task. **Scope:** Small (the decision, two damage tests and the pixel check).

---

### B.62 — Fold Extension While a Held View Is Pinned at the Oldest Row

**Severity: Low** | **Reference: Task 215 (cleanup entry 215.C10)**

A scrolled-back view keeps its rows through output. Once those rows are evicted, the view is held
at the oldest row retained and the history slides under it. The GUI computes the extra rows a
folded command block needs (`extra_flatten_rows`, sent with a scroll request) only on fold and
scroll actions, so while the text slides the extension is not recomputed. The effective count
clamps to 0 at the top, so nothing draws wrong, but a fold that slides into view can leave blank
rows at the bottom of the pane until the next scroll or fold action.

**Approach:** recompute the extension when a published snapshot shows the window's first row
changed while the offset did not (the pinned case), in the same place the GUI resends it after a
fold action. **Trigger:** a report of blank rows below a fold while output streams into a full
scrollback, or the next change to fold rendering. **Scope:** Small (one resend condition and a
test with a fold, a full scrollback and a pinned view).

---

### B.96 — Output Can Stall After a Dropped Consent Request

**Severity: Medium if confirmed** | **Reference: Task 81 (cleanup entry 81.C18)**

**What a user would see:** the terminal appears to hang. Output stops part-way and carries on only when
something unrelated happens, such as a key press or a focus change.

**Read from the code, not reproduced.** A program's image-file request can hold back the output that follows
it until the user answers. When the queue to the GUI is full, the request is refused instead
(`refuse_dropped_command`, `freminal/src/gui/pty.rs`), after the point where that batch resumes held output.
Nothing was found that arms a timer afterwards, so the held output waits for the next event of any kind.

**Approach:** first a test that fills the queue, sends an image-file request with output behind it, and
shows that the output does not arrive with no further event. If it does arrive, close this entry with what
delivers it. If it does not, resume held output after a refusal. **Trigger:** the next change to consent or
to the PTY thread's loop. **Scope:** Small.

---

### B.101 — A New Pane's Noted Size Can Be Under the Minimum Width

**Severity: Low** | **Reference: Task 81 (cleanup entry 81.C27, `R81.49`)**

A terminal is never narrower than two columns (`MIN_COLUMNS`). One place still does not use that value. It
loses no text. Two others are fixed: the width a resize is recorded with (Task 259) and the size shown while
resizing (Task 96, subtask 96.4).

- **The size a new pane is noted as starting at** (`reported_spawn_grid` and `spawn_grid` in
  `freminal/src/gui/pty.rs`) is read before `TerminalEmulator::new` raises it. A pane asked to start at 1
  column is noted as 1 while it has 2, so the next frame sends one resize that changes nothing. The comments
  there say the two sizes are the same.

**Approach:** take the starting size from the emulator after it is built.
**Trigger:** the next change to how a pane is spawned.
Not done in Task 81 because Task 78 was changing both files. **Scope:** Small.

---

### B.105 — Search All the Text, However Long It Is Written Out

**Severity: Low** | **Reference: Task 81 (cleanup entry 81.C30, `R81.52`)**

Search reads at most 256 MiB of text (`SEARCH_TEXT_LIMIT` in `freminal/src/gui/search_engine.rs`), from the
newest rows. Past that the bar says "Older rows not searched". The buffer stores the text of a repeated text sizing
block (OSC 66) or long combining sequence once, up to 4,096 bytes for one column, but a search needs it written
out for each. A full default scrollback of such blocks at 200 columns would be about 8 GB (calculated).

**The limit is cheap to reach.** `CSI b` repeats the last character, so 3,441 bytes of output wrote out to 484 MB
(measured). It does not take a deliberate flood: a legitimate program that prints long grapheme clusters can cost
the user the search of older rows.

**The full fix:** keep such rows as stored, and write each out only while it is scanned. Everything is then
searched and only one long row is held at a time.

**Why it was not done:** the memory had to be bounded at once, because the fault is so cheap to trigger, and the
limit does that whatever is sent. Ordinary text stays under it: 100,000 full rows of 200 columns are 20 MB of
ASCII or 80 MB of four-byte characters, against 256 MiB. The full fix changes what the search thread keeps
between queries, from finished text to the copy of the buffer, and with it the memory of every ordinary search.

**Trigger:** a user who sees "Older rows not searched" with real text, which long grapheme clusters make
plausible, or a second consumer of the search text that needs all of it. **Scope:** Medium.

---

### B.113 — Wrap Marks Stay Put When a Margin Scroll Moves the Text

**Severity: Low** | **Reference: Task 264 (subtask 264.6, `R264.13`, `R264.15`, `R264.19`)**

A scroll inside left and right margins moves the text of some columns, but each row keeps its wrap mark (`RowJoin`), which
says whether it continues the row above. A combining character at the start of a row uses that mark to find its letter on the
row above. Since Task 264 the recorded wrap column moves with the text, so record and mark can disagree. The character is
then dropped.

**What Task 264 changed,** over 300,000 random sessions, each compared with an ordinary screen of the same width. The sessions
are deliberately harsh, so these are not rates for real use:

| Inside margins, the combining character is                 | Before | Now    |
| ---------------------------------------------------------- | ------ | ------ |
| On a wrong letter                                          | 5,038  | 0      |
| On a blank, where the ordinary screen shows none           | 26,757 | 602    |
| **Wrongly placed, total**                                  | 31,795 | 602    |
| Dropped, where the ordinary screen puts it on a letter     | 26,306 | 31,751 |

So **5,445 more are dropped and 31,193 fewer are wrongly placed.** Read the first figure only with the second. The 5,445 have two
causes:

- **5,060: the wrap marks do not move.** The text left the row whose mark described it and later stood by a mark that
  fits again, but the record was given up on the way. Shortest case: `w 中中yd t`, `CSI T`, `CSI S` on six columns; the scroll
  down separates the line and the scroll back does not undo it. In 3,875 of these sessions there was an `SD` or `IL`; in the
  rest the text only moved up.
- **385: text written later on a row whose text had been scrolled away.** That row is marked "nothing to attach to" at the scroll,
  and nothing looks again until the text wraps. Bringing the record back when text is written recovers the 385 but **puts 1,615
  characters on wrong letters**, so do not propose it again on its own.

**The full fix:** move the wrap marks with the text. Both causes follow from the marks staying behind, so they are one piece of work.
The 5,060 are recoverable in principle, because the text is there and only the mark is wrong. Most of the 26,306 dropped
before should have the same cause; that was read from examples, not counted.

**Why it was not done:** a row has one mark for all its columns, and text outside the margins does not move. Reflow, copying and
selection all read the mark. xterm also leaves line flags alone in such a scroll (`scrollInMargins`).

**Trigger:** a program that uses left and right margins with combining characters, or other work on wrap marks inside margins.
**Scope:** Medium.

---

### B.117 — A Character That Widens Later Overwrites Text in Insert Mode

**Severity: Low** | **Reference: Task 264 (`R264.21`)**

Some characters widen the one before them: SARA AM (U+0E33) after a Thai consonant, or an emoji selector (U+FE0F) after `☺`.
If the second arrives in the same read as the first, insert mode opens two columns and nothing is lost. If it arrives in a
later read, as in typing key by key, it takes its second column from the next letter. At the end of a row it takes both columns from the
next row.

**Steps:** 10 columns, `abcdef`, `CSI 1;2H`, `CSI 4h`, U+0E01, then U+0E33 in a separate read. **Actual:** the row is `a`, the
Thai pair, `cdef`. **In one read:** `a`, the pair, `bcdef`.

**This is a recorded decision, not an oversight.** `DESIGN_DECISIONS.md` says: "An attach does not honour IRM: a widening VS16
overwrites the next cell, as kitty does." It was so before Task 264, which left it alone. Changing it reverses that
decision, so it is the maintainer's to make. The case for it: what is on the screen depends on how the bytes were split into reads.

**The fix, if wanted:** in insert mode, open one column before the widened pair is stored, or two on the next row
(`widen_attached` and `place_widened` in `freminal-buffer/src/buffer/attach.rs`), only inside the margins, as for typed text.

**Trigger:** a user who types Thai or emoji in a program that uses insert mode. **Scope:** Small.

---

### B.118 — Return `multicell_ops` to 4 Nightly Fuzz Minutes

**Severity: Low** | **Reference: Task 263 (cleanup entry 263.C6, `R263.11`), Task 264 (`R264.23`)**

This is an action to take once, not a fault.

**Trigger:** 14 completed nightly fuzz runs that ran `multicell_ops` for its 8 minutes. The runs began on 2026-12-28, so expect this
**about 2027-01-10**. The runs are the trigger and the date only an estimate: a night that is skipped, cut short or fails to
start moves it.

**Why the minutes were raised:** Task 263 taught the target to unpack and check the compressed history when an input ends, and to judge
a primary screen left behind the alternate one. The saved corpus was collected while it could not see either, so passing it
says little about them. The four extra minutes were added to the plan, not taken from another target.

**Check before reverting:**

- Coverage (`cov` and `ft`) no longer grows in the last quarter of the target's runs. If it still does, keep the minutes and say so here.
- No open finding of the target is waiting for a longer run.
- Task 264 has since changed the target. Comparing insert-mode writes with the same characters written one at a time costs about 30%
  of its speed, measured by replaying saved inputs, so 4 minutes now do less than they did. It also gained an operation, an
  EL 0 on wrapped lines.

**The change:** in `fuzz/nightly-plan.txt`, set `multicell_ops` to 4, and remove the two notes marked TEMPORARY. The total then returns from 113
to 109 minutes. **Scope:** Small.

---

### B.149 — Clearing a Blank Screen Writes Every Cell Again

**Severity: Low** | **Reference: Task 82, `82.C10`, 2026-12-31**

With a background colour set, each `CSI ? 1049 h` builds every row of the alternate screen anew, also when that screen is
already blank (`clear_alternate_screen`, from `switch_to_alternate_cleared`). One request costs about 65 µs on a 400x100
screen in a release build, so 33 KB of them take 0.27 s, against 0.004 s without the colour. By callgrind about 69% is
building the rows and 30% dropping the old ones. Erasing the display (`CSI 0 J`, `1 J`, `2 J`) has a like cost.

**Why it is low:** a real program clears the screen once for each picture, and Task 274's limit on a batch of output keeps
the pane answering.

**In the fuzz targets:** `hint_targets` charges these sequences by the cells they clear. `terminal_state` does not: 64 KB of
`CSI 2 J` took 10.3 s there. Its inputs end at 32 KB, so it stays under the limit of 25 s.

**Approach, not ruled:** reuse the rows that are there, and skip a row that is already blank in the same colour.
**Verification:** a benchmark of repeated clears with a colour, at 80x24 and 400x100. **Trigger:** a time-out of
`terminal_state`, or the next change to erasing or to the alternate screen. **Scope:** Small.

---

### B.151 — The Reported Shell History Path Has No Limit of Its Own

**Severity: Low** | **Reference: Task 289, `289.C1`, 2027-01-01**

OSC 1338 tells freminal where the shell keeps its history file. The path is stored with no
limit but the 1 MiB cap on the whole sequence, and every snapshot copies it. The cost is small: there is one path per
pane, and it is not kept per command block, so it does not multiply as the working directory did.

**Where:** the OSC 1338 arm of `handle_osc`. **Approach:** a named limit like `MAX_REPORTED_CWD_BYTES`; a longer path is
ignored, never shortened. **Verification:** a test at the limit and one byte over it, and the OSC 1338 entry under
`docs/vt/` updated. **Trigger:** the next change to OSC 1338 or to the command-history seed. **Scope:** Small.

---

### B.155 — The Settings Window Stays Stretched After a Resize While Unfocused

**Severity: Low** | **Reference: Task 294, `294.C2`, 2027-01-01**

In a tiling compositor, resizing the terminal window beside an unfocused Settings window resizes Settings too. It does not
redraw: its last frame is shown scaled to the new size. Seen under a headless sway, where it was still wrong 6 seconds
later. Whether focusing the window repairs it was not checked. Cosmetic.

---

### B.154 — Windows That Do Not Fit a Very Small Terminal Window

**Severity: Low** | **Reference: Task 293, `293.C1` and `293.C3` to `293.C5`, 2027-01-01**

Task 293 made the picker windows follow the terminal window's width. Other surfaces still ask for a least width whatever
room there is: the welcome window (420 pt), the search bar (260 pt) and two of the Settings window's prompts (320 pt and
280 pt). A window, or for the search bar a pane, narrower than that cuts them off. **This was read from the code, not
measured.**

The pickers themselves are still cut at the top and bottom by a short window, since their rows take up to 360 pt
whatever its height. In a window 140 pt wide and 300 tall, Switch Preset hangs 21 pt over each end (measured).

Two smaller faults of the pickers, both measured:

- **`293.C4`:** at a fractional scale the right border can be up to 1.67 pt outside the window, which in the Retro profile
  can hide most of a border 1.5 pt wide. No test checks placement at such a scale. **Fix:** round the room down to whole
  pixels in `room_for`, and run the placement tests at several scales.
- **`293.C5`:** while a window is made wider, the right end of a centred picker is blank for one frame, because egui cuts a
  window's content to the size it had in the last frame. The history list is not an egui window and does not do this.
  **Fix,** if it is worth that: draw the list as an area in `show_list_window`, as the history list is. The resize test
  then passes without its extra frame.

**No window has a least size.** `window_attributes` in `freminal-windowing/src/event_loop.rs` sets none, for terminal
windows or for Settings. So freminal keeps no window out of the range where a picker cannot fit: in a window 40 pt wide
the palette is 52 pt wide in the Modern profile (measured; in Retro it fits). A window that narrow holds no usable terminal either, so no surface gets a compact layout
for it (`R293.5`).

**Where:** `window_attributes`; the `set_min_width` calls in `welcome.rs`, `search.rs` and `settings.rs`; and
`max_height` in `show_rows`. **Approach:** set a least window size first, which is one line, and check which of the faults
above are left. A compositor may ignore it, as a tiling one can. Then measure each remaining surface and cap it by the
room there is, as `set_list_width` does. The search bar also feeds its rect to the damage model, so its change needs
`freminal-damage-model`. **Verification:** a test of the window attributes, tests like those in `picker_width_tests.rs`, and
one drag by hand. **Trigger:** the next change to window creation or to any of these surfaces, or a report.
**Scope:** Small.

---

### B.170 — The Settings Window Has Many Tabs

**Severity: Low (navigation)** | **Reference: raised by the maintainer during v0.14.0. Ideas, not a plan**

Settings has 15 tabs (`SettingsTab::ALL`), each drawn by one method behind `draw_active_tab`. Three ideas, cheapest first:

1. **A filter box over the tabs as they are. Best value for the effort.** `OPTION_REFERENCES`
   (`freminal-common/src/config_reference.rs`) already maps every option to its tab and heading, since the website's reference is
   made from it, and `open_to_tab` exists. Filtering options across all tabs and jumping to one is mostly wiring. Nothing
   moves, and the number of tabs matters much less.
2. **Two levels:** a sidebar of about six groups (Appearance, Terminal, Behaviour, Security, Keys, Startup and Advanced) with the
   tabs beneath. Largely presentation, but it changes `SettingsTab`, which most Settings work touches.
3. **Fewer tabs,** by merging thin ones (Scrollback, Logging) into others. The most disruptive: the `OPTION_REFERENCES` row of
   every moved option is edited by hand, and the website's reference moves with it.

**Constraint on all three:** a tab may not draw a heading from a string literal. A heading is a `SettingsGroup`, and a test
across the tabs checks it.

**Trigger:** the next complaint about finding an option, or the next new tab. **Scope:** Small (1) to Large (3).

---

### B.172 — The `xtask-check` Hook Is Overridden Locally

**Severity: Low** | **Reference: Task 277, `277.C1`**

`flake.nix` replaces the shared `xtask-check` hook with its own copy, only to skip documents that no test reads. It builds the
bundle's Rust hooks a second time and repeats the hook's arguments, so a change to those has to be made twice.
**Approach:** when `pre-commit-checks` can take a list of files to skip for this hook, pass the list there and delete the
override. **Verification:** the generated hook configuration does not change. **Trigger:** the `flake.lock` update that brings
such an option. **Scope:** Small.

---

### B.173 — The Exit-Drain Probe Can Lose a Run

**Severity: Low (measurement tool)** | **Reference: Task 275, `275.C2`**

`probe_exit` (`assets/profiling/exit-drain/`, applied as a diff) panics when a pane closes between its check for the end and its
next question, because it unwraps the failed send. Seen in 1 run of 82. It loses that run and cannot change a figure.
**Approach:** take a failed send as the end of the pane. **Trigger:** the next use of the probe. **Scope:** Small.

---

### B.174 — An Empty `command` in a Layout Pane Presses Enter

**Severity: Low** | **Reference: Task 78, `R78.31`, 2026-12-29** | **Needs a maintainer ruling**

`command = ""` in a layout pane replaces its preset's command and presses Enter once in the shell. That is documented in
`docs/layouts.md`. **Proposed, not ruled:** it types nothing at all and still replaces the preset's command, so that a pane
can use a preset without its command. **Trigger:** the ruling, or the next work on layouts, with B.112.
**Scope:** Small.

---

### B.176 — `DESIGN_DECISIONS.md` Is Too Large

**Severity: Low** | **Reference: the v0.14.0 plan's retirement, 2027-01-02** | **Needs scoping**

The file is about 650 KB, over the 600 KB limit of the `check-added-large-files` hook. The hook looks only at newly added
files, so edits pass and nothing was bypassed. It does mean that the file could not be added again under another name, and
every retired plan makes it larger.

**The risk is in the references.** More than 50 files name it, among them skills, `agents.md`, source comments, shell
scripts and `docs/vt/`, and many quote a section's title. Every one has to point to the right part after a split.
**Approach, to be scoped first:** decide the parts (by subject, not by version), whether the old name stays as an index, and how
a broken reference is caught, for example by a check that each quoted title exists. **Trigger:** the next plan retirement.
**Scope:** Medium.

---

### B.177 — Open Saved Recordings in the Application

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Show a FREC recording in freminal and move through it, as Task 307 does for a running pane. `sequence_decoder.py` and a fuzzed Rust
reader (`parse_recording`) exist; what is missing is showing one. A recording does not hold the user's theme or cursor (B.128), so
that entry comes with it. Left out of v0.18.0 by decision: rewind there is live only. It is the strongest candidate to add next.

**Trigger:** v0.18.0 has shipped.

---

### B.178 — Export as FREC or Asciicast

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Export a block or a session so that it can be played back. It needs the timing of the output, which is kept only while recording: a
block stores when it started, ran and finished, and not when each part was printed.

**Trigger:** a request, or work that keeps the timing of output for another reason.

---

### B.179 — Compare Two Blocks

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Show what changed between the output of two commands, such as two runs of one test.

**Trigger:** Task 312 has shipped.

---

### B.180 — A Command Index Across Sessions

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Find a command and its output from an earlier session. It stores output on disk, so what is kept, for how long and how it is erased
has to be designed first.

**Trigger:** a privacy design the maintainer accepts.

---

### B.181 — Editing Gestures on the Input Line

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Select and edit the line being typed with the mouse, as in a text field. Clicking to move the cursor has shipped (Task 211). The
rest needs a design for each shell.

**Trigger:** a request. B.71 belongs with it.

---

### B.182 — A Dropdown Window

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

A window that slides in from the edge of the screen on a global shortcut. It is separate work on every platform, and whether winit can
support it was not checked.

**Trigger:** a request, and a check of what winit supports.

---

### B.183 — `libfreminal`: The Emulator as a Library

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Publish the emulator crates with an API that others can rely on. Deferred with no version (maintainer, 2027-01-02). It is more than
a promise about an API: `freminal-terminal-emulator` depends on `portable-pty`, `nix` and `windows-sys`. libghostty-vt already
offers a stable C interface.

**Trigger:** **someone asks to embed the crates**, and the crates have been separated from operating-system code.

---

### B.184 — A Conformance Suite for Any Terminal

**Severity: Low** | **Reference: the roadmap rearrangement, 2027-01-02**

Run freminal's conformance tests against other terminals. Deferred with no version (maintainer, 2027-01-02). **It needs a new
driver:** the tests read freminal's own buffer, and another terminal can be judged only by its replies or its pixels. So this is not
packaging of what exists. terminfo.dev already publishes results for many terminals.

**Trigger:** the maintainer wants it as a version of its own.

---

### B.185 — More Bundled Shaders

**Severity: Low** | **Reference: Task 290, its former part B**

Task 290 bundles the example shaders and adds a picker. Growing the set toward shaders someone would use all day has no natural
end, and every bundled shader is a standing obligation: it has to compile on every GL version and platform freminal supports.
So this never holds a release.

Leaning on usability, as asked, with fun kept deliberately rather than by accident:

- **Colour-vision-deficiency correction** (daltonisation for deuteranopia, protanopia,
  tritanopia). The strongest usability candidate by some distance, a real accessibility feature,
  and related to Task 89. Also the one most easily done badly: it must be a correct transform,
  not a plausible-looking tint.
- **Warm / night tint** — reduce blue without a separate screen-tinting tool.
- **Contrast or gamma lift** for a bright room, and a dim pass for a dark one.
- **Text sharpening** — a light unsharp mask for crispness at small sizes.
- **Vignette** — draw the eye to the centre.
- **Restrained phosphor glow** — the subtle half of `crt.frag`, usable all day.
- Fun, kept: film grain, and the existing demos stay.

**Trigger:** Task 290 has shipped, and someone wants a particular shader. **Scope:** Small for each.

---

### B.186 — Buffer Benchmarks That Count Work They Do Not Do

**Severity: Low** | **Reference: Task 301's audit of the 25 `throughput` calls in `buffer_row_bench.rs`, 2027-01-02**

The audit fixed two calls and found 19 correct. The other four declare a count that is slightly wrong, so the rate Criterion
prints for them is wrong by as much. The times are right.

| Benchmark                                | Declared          | Real   | Error     |
| ---------------------------------------- | ----------------- | ------ | --------- |
| `bench_scrollback_flatten`               | 81,920 cells      | 83,040 | 1.3% low  |
| `bench_flatten_wrapped_url_heavy`        | 4,000 cells       | 3,940  | 1.5% high |
| `bench_scrollback_render`, at offset 0   | 1,920 cells       | 1,904  | 0.8% high |
| `bench_lf_eviction_long_run`             | 20,462 line feeds | 20,400 | 0.3% high |

**The cause that matters more than the percentages: a `TChar::NewLine` inside inserted text is an ordinary cell and does not end
a row.** A fixture that puts one after every 80 characters is one long wrapped line, and not the separate lines it reads as. That
is why the "1,024-row" fixture of `bench_scrollback_flatten` holds 1,038 rows, and why the last row of `bench_scrollback_render`
is not full. The fixtures of `bench_scroll_into_compressed_region` and of the idle-tick benchmarks are built the same way.

**The other two have causes of their own.** The URL in `bench_flatten_wrapped_url_heavy` is 4,020 cells long, so it runs into a
51st row and leaves the last one mostly empty. `bench_lf_eviction_long_run` runs whole bursts of 200 line feeds, and 20,462 is not
a multiple of 200.

**Also:** the `wrap_at_region_bottom` case of `bench_region_scroll` writes 100 rows and should scroll 99 times, because the last
wrap stays pending.

**Approach:** end rows with `handle_lf` and `handle_cr`, as `bench_flatten_url_heavy` does and explains, and take each count from
what the benchmark does instead of writing it beside it. Keep **rows** as the unit of the scroll group: Task 301 chose it because
compression works in rows (a block is 256 rows, and the idle budgets count rows). **Verification:** an assertion in each setup
that the declared count is the real one.

**Why it was not fixed in Task 301:** correcting a fixture changes the measured times and makes saved baselines useless. It wants
a change of its own, with a capture before and after.

**Trigger:** the next work that needs new baselines for `buffer_row_bench.rs`, before they are taken. B.81 owes a baseline for the
same file, so take both in one session. **Scope:** Small.

---

### B.187 — No Test Holds Layouts to Their Compatibility Promise

**Severity: Low** | **Reference: the surfaces list in `DESIGN_DECISIONS.md`, 2027-01-02**

`LAYOUT_FORMAT.md`, "Compatibility", tells users that a freminal from before tab groups ignores the keys it does not know, and so
loads a grouped layout without its groups. **The behaviour is right. Nothing keeps it so.** It is what serde does by default, and
no test was found that looks for it: one `#[serde(deny_unknown_fields)]` on a layout type, added for tidiness, would break the
promise for every later format change, and nothing would say so.

Presets and custom themes have such a test, in the same crate (`an_unknown_key_in_a_preset_is_ignored`,
`an_unknown_key_in_a_theme_is_ignored`). So do the protocols that promise the same (`unknown_keys_are_ignored` in
`kitty_graphics.rs`, `empty_value_for_unknown_key_is_ignored` in `osc_notify_99.rs`).

**Approach:** a test in `freminal-common/src/layout.rs` that loads a layout with an unknown key in each of its tables (the
metadata, a window, a tab, a tab group, a pane) and an unknown table, and finds every known part intact.
**Verification:** with `deny_unknown_fields` on any one of the layout types, the test fails.

**Trigger:** the next change to the layout format, before it is made, or spare room in a patch (slot 4). **Scope:** Small.

---

### B.188 — No Test Shows That a Home Manager Option Left Out Is Noticed

**Severity: Low** | **Reference: the audit of the backlog, 2027-01-02**

`nix/home-manager-module.nix` is written by hand, and `every_live_option_has_its_home_manager_path_and_keybindings_is_one_option`
(`xtask/src/site_data/config.rs`) is what keeps it in step with the configuration. From reading the code, it does fail for an
option the module leaves out: `key_option` then gives no path, and the test demands one. **No test shows that.** The opposite case
has one (`a_module_key_the_configuration_does_not_have_is_an_error`). If a later change stopped the check from looking, it would
still pass.

**Approach:** move the check into a function that names the options without a path. Call it for the real module, and for a made-up
module that leaves one option out, which has to be named. **Trigger:** the next change to the module's reader or to this test, or
spare room in a patch. **Scope:** Small.

---

### B.189 — Record What Came Before the Recording Started

**Severity: Low** | **Reference: the maintainer's feedback on rewind, 2027-01-02**

**The idea.** `ToggleRecording` writes the windows, tabs and panes as they are into the header, and records events from then on. What
was already on the screen is not in the file. With what came before it, a `.frec` could be used to diagnose something that has
already happened.

**The constraint, which is why this entry exists.** FREC stores the bytes a program sent (`PtyOutput`, 0x01), and a reader rebuilds
the screen by replaying them. The scrollback is what freminal made of those bytes. Writing it out would record freminal's own
reading and lose the input, which is the wrong evidence when that reading is what is in doubt. So this needs the raw bytes to have
been kept.

**So the way rewind stores its history (Task 305) decides whether this is ever possible:**

- kept bytes with a saved state from time to time: this becomes a writer over a buffer that exists;
- saved screen states, or the differences between them: this is impossible, because input cannot be worked out from output. **If
  rewind ships that way, this entry is closed, not deferred.**

**Two consequences, recorded and not solved:**

- It would be an exception to keeping the history in memory only and never on disk, which is what v0.18.0 recommends.
- The user agrees after the bytes were captured and not before, and they include whatever was echoed in the meantime.

**Trigger:** the activation of v0.18.0. The storage question has to be answered with this entry in view.

---

## Category C — Deferred Master Plan Tasks

These have a row in `MASTER_PLAN.md` and no version.

### C.4 — Task 105: Kitty Drag & Drop (OSC 72)

**Status:** Planned, taken out of v0.13.4 on 2026-12-25 (maintainer). Blocked by the windowing
stack: winit 0.30 has no drag-and-drop API that can carry what the protocol needs, so the work
waits for a winit release that has one, or for platform code in `freminal-windowing`. The stub
follows.

**Goal.** Implement the drag-and-drop protocol: accepting drops (including remote machines
and remote directory reading), starting drags (including to remote machines), the `t=q`
detection query, multiplexer behaviour and the machine-id.

**Status change (2026-10-08).** The spec was marked stable upstream on 2026-06-12 (commit
`8be4ea67`, "Mark dnd protocol as stable", kitty #9984 closed). Later edits are
security-driven (0.49.0: data requests before a drop must fail with `EPERM`; session data
is discarded on leave) or informational. The protocol therefore meets the "current, stable"
criterion and it joined v0.13.4 from a separate deferred document.

**Blocker (local, not spec).** winit 0.30.13 exposes only `DroppedFile`, `HoveredFile` and
`HoveredFileCancelled`. It has no hover position, no MIME list, no drag source and no lazy
data. Activation requires one of:

- a winit upgrade (0.31 is still beta and its DnD API is unverified);
- per-platform integration in `freminal-windowing`, which likely needs FFI. `unsafe` needs
  explicit approval.

That is an architecture decision, made at activation.

**Ruling (maintainer, 2026-12-21).** Task 105 stays in v0.13.4, blocked. No FFI route is
approved. If it is still blocked when the rest of v0.13.4 is done, it is pulled out of the
version and rescheduled then.

**Durable constraints (carried over).**

- Reverse-write and consent reuse Tasks 130 and 133; no new mechanisms.
- **Security is high-stakes.** Refuse to serve data for a drag originating in the same window
  as the drop target. Enforce POSIX error replies (`EPERM`, `EMFILE`, `ENOMEM`, `EFBIG`)
  during remote directory traversal. HMAC-SHA256 the machine-id.
- The consent overlay follows `freminal-modal-input-suppression`.
- Dual-doc update on implementation.

**Re-audit additions (2026-12-18, kitty 0.51.1).**

- 0.50: padded base64 must be accepted.
- 0.51: a move event (`t=m`) carries the MIME list on the first move and afterwards only
  when the list changes; the drop event (`t=M`) must carry the full list (mandatory).
- 0.49.0 security fix: refuse identically named symlink and directory entries.
- Unreleased (kitty 1.0, Task 192): the `T=` and `o=` keys and the `T=1` advertisement.

**`262.C6` — a file dragged from another program may never count as over a pane** (from Task 262,
2027-01-01). This is dropping files to paste their paths, which works without the kitty protocol, but it has
the same blocker. Found by reading the code; not reproduced.

- **Cause:** `handle_file_drop` asks where the pointer is. winit 0.30 sends no position with a file drag,
  and egui forgets the last one when the pointer leaves the window. X11 has one exception: winit sends the
  pointer's position once when the window gains the keyboard focus, which can happen during a drag.
- **Impact:** the "Drop files here" prompt may not appear, and a dropped file may be ignored. On native
  Wayland winit reports no file drags at all, so neither works there.
- **Impact on X11 if the focus arrives during the drag** (from the source, not reproduced): that one position
  is never updated, so the prompt can stay on the pane it names, and the files go there wherever they are let go.
- **Fix:** the position that a winit with a drag-and-drop API supplies. If dropping must work before then,
  choosing a pane without a position (the focused one, say) is a change of behaviour and needs a ruling.
- **Also needed then:** moving from one pane to another with a file held must draw a frame.
  `pointer_motion_needs_repaint` does not look at held files, so the prompt could stay on the pane it left.
  It cannot happen while no moving position arrives.
- **Verified by:** a real drag from a file manager on X11, Wayland, macOS and Windows.

---

### C.5 — Task 189: Kitty Keyboard Lock-State Bits

**Status:** Stub, taken out of v0.13.4 on 2026-12-25 (maintainer). winit does not report Caps
Lock and Num Lock state; an earlier attempt was reverted in Task 114. The stub follows.

**Goal.** Give the kitty keyboard protocol's `caps_lock` and `num_lock` modifier bits (and
the lock keys' own events) an owner. Added on 2026-12-18 from the kitty re-audit: it is a
documented deviation of Task 137 (`KITTY_PROTOCOL_REFERENCE.md`), not a regression, but no
task tracked it.

**Finding.** winit exposes no lock state, so freminal never sets the bits. ISO_LEVEL5_SHIFT
and MEDIA_REVERSE remain undeliverable and stay documented as such.

**Blocked on** winit's lock-state support (upstream PR #4244). Track it; activate when it
ships in a winit release freminal can take (`freminal-egui-upgrade` governs the windowing
stack's pins).

**Ruling (maintainer, 2026-12-21).** Task 189 stays in v0.13.4, blocked. No FFI route is
approved. If it is still blocked when the rest of v0.13.4 is done, it is pulled out of the
version and rescheduled then.

**Open questions (decide at activation).**

- Whether a platform fallback (for example xkb state on Linux) is worth it before winit
  ships. It may need `unsafe`, which needs explicit maintainer approval.

---

### C.6 — Tasks 190–192: the Kitty 1.0 Watch (TENTATIVE)

**Status:** Tentative, taken out of v0.13.4 on 2026-12-25 (maintainer). Input protocols (190),
text and rendering (191) and small additions (192, which also depends on Task 105) wait for
kitty 1.0 and stable specifications. The stubs follow.

kitty's master branch (changelog section `1.0.0 [future]`, 2026-12) adds protocols and
protocol changes that are in no tagged release. The v0.13.x goal is "current, stable", so
these are recorded as TENTATIVE stubs (maintainer, 2026-12-18) and activated only when
kitty tags 1.0. At that point each spec is re-read in full: master text may still change.
Changes to protocols that already have a task are recorded on that task's stub, marked
"unreleased".

**Task 190 — Kitty 1.0 Input Protocols.**

- Detailed mouse events (mode `?5523`), keyboard flag `0b100000` (event serials, a fourth
  `CSI u` field), the open-url protocol, and smooth scrolling (`OSC 2254` regions).
- They share event serials, so they are built together.
- If `?5523` ships, it joins the bare XTSAVE set (R141.1).
- Depends on Tasks 128, 129, 130, 141.

**Task 191 — Kitty 1.0 Text and Rendering.**

- Bidi: BDSM (`CSI 8 h`), `?2501`, SCP (`CSI Ps ; Ps SP k`). Large.
- The glyph protocol (a third-party proposal; TENTATIVE twice over).
- Text-sizing partial draw (`x`/`y`/`c`/`r` keys) lands here, not in Task 104, which stays at
  kitty v0.51.1 (R104.14). It changes the block model: a part with `x > 0` has no top-left
  cell, which freminal's text reading, reflow and mark attachment rely on.
- If `?2501` ships, it joins the bare XTSAVE set (R141.1).
- Other kitty master width and text-sizing changes (from v0.13.3, entry 104.C15), each
  re-read at activation: the rewritten IL rule, which keeps blocks partly scrolled off the
  screen bottom (freminal erases such a block at once); spacing marks widening
  a cell up to 4 columns (conflicts with `CellWidth`'s 2-column limit); ten precomposed
  letters becoming width 2; a variation selector after a spacing mark having no effect; and
  the move to Unicode 18, which goes through the `freminal-unicode-tables` watch.

**Task 192 — Kitty 1.0 Small Additions.**

- OSC 5524 (XDG activation tokens): on Wayland it needs a winit activation request;
  elsewhere it replies unsupported.
- Graphics `a=r` (read with a token): the terminal decides who gets a token, so freminal can
  truthfully issue none and answer `EPERM`.
- The drag-and-drop `T=` (symlink target type, advertised as `T=1` in the `t=q` reply) and
  `o=` (action on drag finished) keys fold into Task 105.

---

### C.7 — Task 208: Nix Binary Cache (Cachix)

**Status: delivered in v0.14.0** (PRs #784 and #786). The cache, its retention and its token are described in
`DESIGN_DECISIONS.md`, "Nix Binary Cache (Task 208)".

**One check is open, and it is the maintainer's:** install freminal from the cache on an Apple Silicon Mac and start it. The
push and CI's check of what the cache serves say nothing about whether the program runs there.

- **How:** add the substituter and key as `docs/install.md` says, install from the flake, confirm that nothing is compiled,
  then open a window.
- **If it does not start,** that is a new defect with its own entry, not a reopening of Task 208.

**v0.14.0 itself may not be in the cache for macOS.** The tag's push and pin ran for both Linux systems, but its
`aarch64-darwin` job failed on a test (B.175, in v0.14.1), before the push. Until that job is run again for the tag, a Mac compiles
v0.14.0, and "nothing is compiled" can only be checked with a build that was pushed.

---

### C.8 — Task 212: macOS Option-as-Alt Check

**Status:** Stub, taken out of v0.13.4 on 2026-12-25 (maintainer); it does not gate a release.
A hands-on check of shipped behaviour (137.C17) that needs a Mac; it is on the maintainer's
manual checklist. The stub follows.

**Goal.** Verify `[keyboard] macos_option_as_alt` on a real Mac and rule how Ctrl+Option and
Cmd+Option encode under the kitty keyboard flags. Added on 2026-12-21 (maintainer) from v0.13.1
entries 152.C2 and 137.C17. Not in a lane: the maintainer runs it.

**Evidence.**

- **152.C2 (unverified docs).** Option as Alt shipped in v0.13.1 and the coverage documents
  describe it as shipped, but CI cannot exercise macOS key composition and the manual checklist
  was never run. Maintainer ruling 2026-12-06: the run happens after the release, and any
  behaviour fix it finds ships in a follow-up.
- **137.C17 (Ctrl/Cmd+Option drops Alt).** With `macos_option_as_alt` naming the held Option
  side, Ctrl+Option+a and Cmd+Option+b lose the Alt bit in every encoding: `CSI 97;5u` under a
  kitty flag, not `CSI 97;7u`. The legacy half (no `ESC` prefix with Ctrl or Cmd held) is the
  macOS Option-as-Alt rule; it is applied to the one modifier set every encoding reads. winit
  applies the Option-as-Alt policy only with neither Control nor Command held, and then reports
  the key with Option ignored. Documented today as a difference in `KITTY_PROTOCOL_REFERENCE.md`
  ("macOS Option with Ctrl or Cmd held").

**The checklist** (the maintainer runs it; CI cannot):

- `none`, `left`, `right` and `both`, each with left and right Option + a letter;
- Option+Shift+letter (`ESC B`) and Option+Shift+symbol on the Alt side;
- a dead key (Option+e, then e) on the non-Alt side, and Option+e on the Alt side (`ESC e`);
- AltGr-style Ctrl+Option, and Cmd+Option;
- a Settings change applied without restarting.

In the same session, run the macOS notification checks that v0.13.0 (Tasks 138 and 149) could
only verify by reading the source and by the macOS CI compile: OSC 9 and the Settings "Test
Notification" button show a system notification; an OSC 99 notification with a title, body and
a transmitted icon (`p=icon`) shows it; and a standard icon name shows its glyph tile. The known
platform limits (no activation or close reports on macOS) are in `docs/kitty-protocols.md`.

Also in the same session (281.C4): set `paste` to another shortcut and press Cmd+Shift+V, which must
no longer paste; then set another action to Cmd+Shift+V, which must run. Only tests have covered this.

Also in the same session (210.C16): start freminal with `--recording-path`, quit with Cmd+Q, and
check that `sequence_decoder.py --summary` reports a complete file (a footer, no truncation).
Then do the same with a recording started from the toggle.

**Ruling needed (137.C17).** Keep the shipped behaviour (documented), or keep Alt for the kitty
encodings when the policy names that Option side, leaving legacy unchanged. Changing it changes
the bytes users' programs see, so it is not done without the ruling. Seams:
`freminal/src/gui/terminal/key_event_builder.rs` (`modifiers`, the macOS arm) and
`freminal/src/gui/terminal/alt_text.rs`.

**Verification.** The checklist result recorded here. If a fix follows: builder tests for the
ruled shape, `KITTY_PROTOCOL_REFERENCE.md` and the `?1036` and keyboard rows of the
escape-sequence data updated, and the macOS CI job green.

Decomposed after the run, from its result.

---

### C.9 — Tasks 87a and 87b: AI Assist (Advisory and Generative)

**Status:** Deferred on 2027-01-02 (maintainer), with no version. Freminal hosts agents (v0.19.0, Tasks 308 to 311) and does not
call a model itself. The stubs are kept whole because the invariants in them still bind the agent work: see `DESIGN_DECISIONS.md`,
"Agents Are Hosted, Not Built In". **Trigger:** the maintainer wants freminal to call a model.

87a depends on Task 72 (complete). 87b depends on 87a. Neither depends on hooks (Task 84).

#### Task 87a — AI Assist — Advisory

Read-only AI features, all triggered by an explicit user gesture, all producing reviewable
text:

- **Output analysis & remediation** — a command exited (OSC 133 gives exact block
  boundaries and exit code); feed the block's output to the endpoint for analysis.
- **Explain-this-error** — on a non-zero exit, a quiet, **local** gutter affordance offers
  "Ask AI about this?"; clicking it (a user gesture) sends the block.
- **Summarization** — summarize a long output block, a `git diff`/`git log`, or the last N
  commands.

##### Shared AI foundation (built by 87a, reused by 87b)

This comes first: every later AI feature sits on it.

- **One OpenAI-compatible chat client.** Config: `base_url`, `model`, `api_key`. Ollama,
  llama.cpp, LM Studio, OpenAI, OpenRouter, etc. all speak this dialect, so there is **one
  client, not a provider matrix**. (Ollama exposes `/v1/chat/completions`.)
- **Default-off, default-local.** Ships pointing at nothing (or example Ollama localhost);
  the user must deliberately configure a remote endpoint + key. No preconfigured cloud.
- **Blocking request + spinner + cancel** at first (streaming is a
  consideration for 87b if it earns its keep).
- **Key storage — layered tagged reference** in `config.toml`:
  - `api_key = { keychain = "..." }` — OS keychain via the `keyring` 4.x crate.
  - `api_key = { env = "..." }` — env-var reference (universal; the GUI round-trips the
    reference, never the secret).
  - `api_key = { literal = "..." }` — discouraged; **the settings GUI never writes this**.
  - **macOS** `use_apple_keychain_store`; **Windows** `use_windows_native_store`.
  - **Linux ladder, persistence-first, never the auto-picker:** Secret Service (zbus) →
    kernel keyutils (with a visible "won't survive reboot" warning) → env-ref/literal.
    Rationale: Secret Service is persistent; keyutils is session-scoped (silent key loss
    on reboot), so it is a warned fallback, not a default.
  - **No SQLite store** (`use_sqlite_store`) — encrypted-with-what-key theater; rejected.
  - Pull only the needed store crates, target-gated, full-semver pinned (`keyring` 4.x +
    per-platform store crates).
- **Privacy = legibility, not redaction.** See invariants below.

##### Open questions for 87a

- Which Advisory features ship in this first cut vs slip (error-explain is the anchor;
  summarization is cheap; full output-analysis prompt design needs care).
- Payload-preview UX: the three-button consent (below) is decided; the exact rendering of
  the preview is not.
- Key storage: ship the full tagged-reference (`keychain`/`env`/`literal`) now, or start
  `env`+`literal` (local Ollama needs no key) and add `keychain` with 87b? (Advisory
  against localhost needs no auth, so the key UI can follow later.)
- The proactive gutter affordance's exact placement (ties into Task 73 command gutters).

---

#### AI Invariants (NON-NEGOTIABLE — apply to 87a and 87b)

These are durable design decisions, not open questions. They apply to both tasks.

1. **Never auto-execute.** AI output never runs on its own. It populates the prompt line
   or a scratch buffer; the human presses the key. (Relevant mostly to 87b's generation,
   but stated globally.)
2. **No agentic interaction.** freminal will never run LLM-decided commands in a loop. An
   agent that auto-runs commands is a different product and is explicitly out of scope.
3. **No redaction — byte-for-byte send.** freminal sends exactly what the user asked for,
   unmodified. A scrubber is rejected: it cannot reliably catch secrets and it manufactures
   false trust that makes the user less careful. The honest contract keeps the user's own
   vigilance engaged.
4. **Explicit privacy warnings** on both the AI config page (persistent) and the confirm
   dialog: AI sends terminal output to the configured endpoint, exactly as shown, with no
   filtering; if pointed at a remote service, that service receives whatever is on screen,
   including any visible secrets; freminal does not and cannot scrub this.
5. **Local detection, gestured send.** Proactive _offers_ (e.g. an "Ask AI?" gutter
   affordance on a non-zero exit) are 100% local — detecting the failure and showing the
   affordance sends zero bytes. The network call happens only on a user gesture (a
   keybinding or clicking the affordance). No bytes leave the machine without a gesture in
   _this_ interaction. No background traffic, no model pre-warming, no telemetry.
6. **First-time-per-endpoint consent**, three-button: `[Send & don't ask again for this
endpoint] [Send once] [Cancel]`. Adding a new remote endpoint re-triggers the prompt.
   The payload preview shows the exact bytes to be sent. (Lean: preview always for remote
   endpoints; localhost may skip — decide at activation.)
7. **Adults make the decision.** freminal does not police endpoint choice. Its job is to
   make the data flow legible (visible preview, no surprise traffic), not to restrict it.

#### Task 87b — AI Assist — Generative

Generation features, all producing runnable text into a reviewable surface:

- **Command generation (NL→command)** — the highest daily-driver value ("generate a
  command to push this repo to GitHub"). Output lands at the prompt for review; the user
  presses enter. The "I forget the git/rsync syntax" case.
- **Script generation** — "parse this dir and sort by X"; output lands in a scratch buffer
  / `$EDITOR`, never executed.
- **Regex / jq / awk / sed builder** — "jq to extract `.name` from this array", with the
  actual JSON from scrollback as context. This is where terminal-context AI beats a
  generic chatbot: it sees the real data.
- **Commit message generation** from the staged diff — narrow, beloved, low-risk.
- **Pipeline explanation (reverse)** — explain a gnarly pasted one-liner before running it
  (sits between advisory and generative; include here or in 87a at activation).

##### Open questions for 87b

- Which generation features ship first (command-gen is the anchor).
- Where generated commands land: prompt line vs a reviewable inline widget. Whichever, it
  is **populate-then-user-triggers**, never auto-run (invariant 1).
- Whether streaming responses (typewriter effect) are added here vs kept blocking. (Lean:
  consider streaming now that the foundation is proven; weigh SSE-parsing + cancel-mid-
  stream complexity.)
- Whether `keychain` key storage (if deferred from 87a) is completed here.
- Prompt templates / customization surface (without inventing the event hook API).

#### Design decisions for 87a and 87b

- **Advisory first, then generative.** 87a only produces text to read, so it carries no risk of running anything, and it builds the
  endpoint client, consent and key storage that 87b uses.
- **The place where generated text lands is the safety model.** Everything generated goes somewhere the user edits and then
  triggers.
- **Out of scope for both:** inline autocomplete as ghost text, suggesting the next command (it would call ahead of a gesture,
  against invariant 5), and agentic execution (against invariants 1 and 2).
- Any consent, preview or review overlay is focusable and MUST follow `freminal-modal-input-suppression`.
