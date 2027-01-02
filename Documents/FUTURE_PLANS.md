# FUTURE_PLANS.md — Freminal Deferred & Unscoped Work

## Overview

This document tracks features and work items that are **not yet assigned to a version milestone**.
Items here are either deferred pending further design thinking, or are existing tracked tasks from
the Master Plan that have not been folded into a release.

For scoped, versioned work see the version roadmap in `MASTER_PLAN.md`. Completed versions'
plan documents are retired; their durable decisions live in `DESIGN_DECISIONS.md`.

### Promotion Note (post-v0.7.0 audit)

Items B.1, B.2, B.3, B.7, and B.8 below have been **promoted from deferred into scheduled
versions** as a result of the post-v0.7.0 senior-engineer audit:

- **B.1 (Remote Mux)** and **B.7 (SSH Integration)** → absorbed into **Task 86** in v0.15.0.
- **B.2 (Command Palette)** → absorbed into **Task 83** in v0.14.0.
- **B.3 (Quick-Select / Hints)** → absorbed into **Task 82** in v0.14.0.
- **B.8 (IME / CJK)** → absorbed into **Task 88** in v0.16.0.

B.16 (reconcile the two key-encoding functions) was resolved by Task 137 (v0.13.1), which deleted
both functions; every key is now encoded by `KeyEvent::encode`. Its entry is removed.

B.83 (the command history list: stale filter, highlight out of view) was resolved by Task 78 (`78.C14`,
`R78.25`), which moved the list onto `select_list`. Its entry is removed.

### Promotion Note (v0.14.0 activation, 2026-12-26)

Three further items were promoted when v0.14.0 was activated, two of them because their own
triggers named this version (`R140.5`, `R140.2`):

- **B.79 (remove the legacy `freminal=1;fid=` OSC 133 form)** → **Task 258** in v0.14.0. Its
  trigger was "the first release after v0.13.4", and ruling R145.1 limited the compatibility
  window to one version.
- **B.36 (GUI-originated changes missing from recordings)** → **Task 259** in v0.14.0. Its trigger
  was literally "v0.14.0 activation".
- **B.13 (chrome UI font and menu-bar hover-switch)** → absorbed into **Task 261** in v0.14.0. Its
  `UiFont` design is part of why non-tab chrome reads as generic, which Task 261 addressed; the
  menu-bar hover-switch needed no code. Closed.

Their entries below are retained for historical context but the source of truth is now the
respective version plan document.

### Severity Ratings

| Rating       | Meaning                                                            |
| ------------ | ------------------------------------------------------------------ |
| **Critical** | Users will abandon the terminal immediately without this           |
| **High**     | Serious daily-use friction; power users will notice within minutes |
| **Medium**   | Noticeable gap but workarounds exist; affects specific workflows   |
| **Low**      | Polish item; absence is tolerable but presence signals maturity    |

---

## Deferred Features — Awaiting Design Decisions

These are features present in one or more major competitors that require deeper thinking about
scope, architecture, and whether/how they fit Freminal's direction. They are not assigned to
any version.

---

### B.1 — Built-in Multiplexer / Remote Mux

**Severity: Low** | **Reference: WezTerm**

WezTerm includes a built-in multiplexer that supports remote sessions (SSH + mux protocol),
eliminating the need for tmux in many workflows. This is WezTerm's signature differentiator.

**Note:** The _local_ multiplexing portion (split panes, navigation, resize, zoom) is now
covered by Task 58 in v0.5.0. B.1 remains as a placeholder for the _remote_ mux features:
SSH domains, detach/reattach, session persistence across network connections, and a mux
wire protocol. These are very large scope and deferred until core features are solid.

**Scope:** Very Large. Requires a mux protocol, session persistence, and SSH transport.

---

### B.2 — Command Palette

**Status: delivered by Task 83 (v0.14.0).** See `DESIGN_DECISIONS.md`, "Command Palette and Filterable Lists".

---

### B.3 — Quick-Select / Hints Mode

**Status: delivered by Task 82 (v0.14.0).** See `DESIGN_DECISIONS.md`, "Hints Mode".

---

### B.7 — SSH Integration

**Severity: Low** | **Reference: WezTerm**

Direct SSH connection from the terminal (connection dialog, key management, session
persistence) without requiring an external SSH client. Often paired with the multiplexer
(B.1).

**Scope:** Very Large. Recommend deferring.

---

### B.8 — IME Support for CJK Input

**Severity: Medium** | **Reference: WezTerm, Ghostty, Kitty**

Input Method Editor support for Chinese, Japanese, Korean text input. This is a hard
requirement for CJK users — without it, Freminal is unusable for a significant portion of
the global developer population.

egui has partial IME support. The degree to which it works with Freminal's custom renderer
needs investigation.

**Scope:** Medium-Large. Requires:

- Verify egui's IME events are correctly forwarded
- Position the IME candidate window at the cursor location
- Handle pre-edit (composing) text display
- Wide character (fullwidth) cell handling in the buffer

**Primary files:** `freminal/src/gui/terminal/`, `freminal/src/gui/input.rs`

---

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

**Scope:** Medium (mostly mechanical reclassification but spans every crate).

---

### B.10 — Windowed / Lazy Scrollback Reflow

**Severity: Low** | **Reference: internal (former Task 120 design, deferred 2026-10-08)**

Make width-resize reflow cost proportional to what is visible rather than to total
scrollback depth. This was Task 120 ("Compression-Aware Windowed Reflow") until a
2026-10-08 measurement showed a single full reflow costs ~100–190 ms at the 10k default and
~1–1.5 s at the 100k maximum, with LZ4 decompression adding only ~25–50%. Task 120 was
re-scoped to the cheaper fixes (resize coalescing and reflow constant-factor work); this
entry preserves the windowed design in case the post-Task-120 numbers still show an
unacceptable single-resize latency, most likely only at very large configured scrollback.

**Design principle (from the former Task 120):** on a width resize,

1. reflow only the visible region plus a small scroll-headroom margin synchronously,
   decompressing only the blocks that band needs;
2. publish that snapshot immediately;
3. reflow the remaining scrollback lazily on the existing PTY idle tick and/or on demand as
   the user scrolls into not-yet-reflowed history, then let normal deferred
   compaction/compression follow.

**Why it is hard:** the buffer must track which regions are reflowed to the current width
and which are stale, handle scrolling into a stale and/or compressed region, and keep the
`command_blocks` / `prompt_rows` / placement remaps correct across a buffer with mixed
widths and mixed compression states.

**Open questions:** per-row or per-region target width; scroll-offset mapping over a
mixed-width buffer; `visible_window_start` and snapshot bounds mid-reflow; how the single idle
driver orders compaction, compression and reflow-tail work; and how a partially-reflowed
snapshot is represented without violating the lock-free snapshot model.

**Post-Task-120 numbers (120.4, 2026-10-08):** after resize coalescing (120.2) and the
reflow constant-factor work (120.3), one width change costs 26–67 ms at 10k (live to
compressed) and ~0.28 s / ~0.64 s / ~0.88 s at 100k (live / compacted / compressed). A drag
no longer queues a backlog; it refreshes about once per reflow. The 120.4 recommendation is
that this design is not warranted at the default depth, and that at very deep scrollback the
dominant remaining cost is decompaction and LZ4 decompression, so reflowing directly from the
compact run representation should be tried first.

**Trigger to revisit:** a user report of resize latency at 50k+ configured scrollback, and
only after the compact-path lever above has been measured.

**Scope:** Large.

---

### B.11 — Render Residuals After Task 124

**Severity: Low** | **Reference: Task 124 post-merge triage (2026-10-08)**

Three residual render costs left after Task 124's damage-model work. Each is small in
absolute terms; they are recorded so they are not lost, and each must be measured before it
is fixed (the Task 121 Group D lesson: four of six candidates were refuted by their own
verification step).

1. **No-change frames cost a full egui run.** Under btop with mouse reporting, the
   maintainer observes ~0.1% (0.2% on a slower laptop) CPU where WezTerm shows none. The
   mouse path itself is already efficient (reports only on cell change; 99.9% of motion
   events schedule no frame). The likely cost, inferred from 124.3's capture, is PTY wakes
   where the TUI rewrote identical cells: 110 of 240 frames ran the full UI (~491 µs) and
   presented `FrameDamage::None`. Candidate fix: when a wake carries no input and the new
   snapshot's row epochs are unchanged, skip the egui run entirely. **First step:** a
   matched btop capture with and without mouse motion to confirm the attribution. This
   applies to every TUI that redraws identical content, not just btop.
2. **`tab_title_changed` forces the whole window `Full`.** A title spinner or progress title
   can fire this at ~10 Hz indefinitely. Bound it to the tab-bar rect. Saves present
   bandwidth more than CPU (the UI still runs).
3. **`text_blink_changed` forces the whole pane `Full`** on every ~167 ms blink tick while
   any blinking text is on screen, including ticks where only the phase that is not on
   screen changed. Cheapest step: report a change only when a phase actually present on
   screen flips; fuller step: bound damage to the rows carrying blinking text (needs a
   per-row signal; today `has_blinking_text` is one whole-snapshot bool).

**Not included, deliberately:** the other BOUNDABLE-WITH-WORK triggers in 124.21 (bell,
kitty animation, scrollbar transitions, overlays, layout, focus) are one-shot, rare, or
interactive-only, and remain `Full`.

**Scope:** Small to Medium, per item.

---

### B.12 — Close-Guard and Multi-Pane Follow-ups (from Task 98)

**Severity: Low** | **Reference: Tasks 74, 76, 98 (v0.9.0)**

- "Close Other Panes" button (closes only panes without a running command) on the tab/window
  close dialog.
- Optional auto-confirm timer; show the real command text (needs `CommandBlock` to capture it).
- Cross-tab/cross-window broadcast with explicit pane selection; notification batching; command
  history search across panes.

**Scope:** Small to Medium, per item.

---

### B.13 — Chrome UI Font and Menu-Bar Hover-Switch (from Task 112)

**Severity: Low** | **Reference: Task 112 (v0.10.0), subtasks 112.3b and 112.15, never delivered**

**Status: closed by Task 261 (v0.14.0, 2026-12-27).** The chrome font is delivered: IBM Plex Sans in
Modern and the terminal's own font in Retro (the Settings window followed in Task 262). The menu-bar
half needed no code: on the current egui, hovering a sibling while a menu is open switches to it, and
hovering with none open opens nothing. A headless test over the real menu bar pins both
(`hovering_a_menu_opens_it_only_while_another_menu_is_open`). The original findings, for history:

- **Chrome font.** egui chrome text uses epaint's built-in proportional font (Ubuntu Light), because
  `setup_font_files` only overrides `FontFamily::Monospace`. Intended design: a toolkit-agnostic
  `UiFont` on `GuiTheme` (Modern = proportional, Retro = monospace), mapped to egui families in
  `fonts.rs`. A proportional face must clear the bundled-font licence gate.
- **Menu-bar hover-switch.** Clicking one top-level menu then hovering a sibling does not switch:
  egui's `SubMenuButton` opens on hover only when no menu is open. Re-check on the current egui;
  otherwise the fix is a custom armed-menu-bar state machine.

**Scope:** Small per item.

---

### B.14 — Render Measurement-Surface Residuals

**Severity: Low** | **Reference: Tasks 123-125**

Each is worth doing only if its trigger fires.

1. **`Gl` facade across the `freminal-windowing` boundary.** The windowing crate calls `glow` directly,
   so the recording harness omits two calls per `Full` frame and the raw-call guard is blind to that
   crate. Trigger: a measurement that needs the windowing-layer calls recorded.
2. **An instrument spanning egui, the app paint callback and the windowing clear.** No test reproduces
   blend-against-stale at `background_opacity < 1.0` through the full-draw arm, and the full-draw scissor
   is covered only by structure (`HeadlessRenderer` issues no `glClear` and hardcodes opacity 1.0).
   Trigger: any change to the paint callbacks or the partial-present clear.
3. **Promote `gl-pixel.yml` to a required check** after a recorded stability period. Root-cause any
   flake; never widen the tolerance or add retries.
4. **Pointer-workload parity.** The Task 125 interactive pointer screen was never run. Run it only if a
   pointer-cost report arrives.

**Scope:** Small each.

---

### B.15 — Dynamic Scrollback Compaction Pacing

**Severity: Low** | **Reference: Task 118 follow-up (`TODO` in `freminal/src/gui/pty.rs`)**

Idle compaction and compression run at a fixed interval and budget, chosen small so a per-tick
burst stays cheap on weak hardware. The price is a slow catch-up after a very large dump (about
25 s to settle 100k lines). A dynamic pacer (larger budget or shorter interval while a large
backlog exists, decaying once caught up) would give fast catch-up without a large fixed burst.
**Trigger:** a report of memory staying high after a large dump. Measure first. **Scope:** Small.

---

### B.17 — Paged Cluster-Table Storage

**Severity: Low** | **Reference: Unicode width and segmentation conformance (cluster table)**

The per-pane cluster table keeps its entries in one shared list that a snapshot's view holds;
the first new entry interned after a snapshot copies the list of entry handles, so a table that
keeps growing while snapshots are taken costs O(n) per snapshot cycle (bounded by the 1 MiB
table cap). Paged storage (fixed-size shared pages, a view sharing every full page) would make
that O(page). **Trigger:** a profile showing cluster-table copy cost in a real workload, or a
fuzz or trust-boundary finding that drives it. **Scope:** Small to medium.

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

### B.19 — Hitch Hunt: Operations Over 1 ms

**Severity: Low** | **Reference: Task 156 (maintainer, 2026-12-09)**

Task 156 measured steady per-frame cost; the hitches a user feels are single operations that take
more than 1 ms on the GUI thread or delay the next frame: a width-changing reflow at full
scrollback, a large paste, a font or size change (atlas rebuild and placement rescale), loading a
layout, the first frame of a new tab or pane (GL programs and atlas built lazily), session
restore, opening the Settings window, a big kitty image upload. Profile each (the
`frame-profiling` feature, `perf` with frame-pointer builds as in Task 156), list every one over
1 ms with its cause, and rank them. Task 156's per-phase frame-time breakdown is the starting
point; it found isolated frames of 1.1–2.1 ms under an output flood and one 1.5 ms spinner frame,
each with a different dominant phase. **Trigger:** maintainer request, or a reported hitch. **Scope:** Medium (investigation);
fixes are scheduled per finding into a version, or left here.

---

### B.20 — OSC 52 Clipboard Reply Can Follow a Later DA1 Reply

**Severity: Low** | **Reference: Task 160.C5 (accepted limitation, maintainer, 2026-12-11)**

With `[security] allow_clipboard_read = true`, an OSC 52 query is answered by the GUI when the
clipboard read completes, and a read of another Wayland client's selection completes later (it
crosses a pipe). A DA1 sent after the query in the same read is answered on the PTY thread at
once, so its reply can arrive **before** the clipboard reply. The ordering rule in
`freminal-reply-path` is therefore not met for a permitted query. This was already true in kind,
because the GUI has always answered the query; making the read asynchronous (Task 160) widened the
gap. The default configuration is unaffected: a denied query is answered on the PTY thread, in
stream order. Candidate fix: hold a DA1 reply while a GUI-answered query from the same read is
still outstanding, with a timeout so a stalled selection owner cannot hold the DA1 reply back
for ever. **Trigger:** a real application that sends an OSC 52 query followed by DA1 (as a
terminal-capability probe does) and misbehaves because the replies arrive in the other order.
**Scope:** Small to medium (the reply path in `freminal-terminal-emulator` and the GUI's
`QueryClipboard` handling).

The same limitation covers an OSC 52 query and an OSC 52 write in one read: the read is started
from `pending_ops` and the copy is routed from egui's output, so their relative order is not
guaranteed (raised in the PR #622 review).

---

### B.21 — Settings Font Preview Ignores the Drafted Family

**Severity: Low** | **Reference: Task 167.C4 correction (PR #622 review, 2026-12-13)**

**Status: closed by Task 262 (262.1, v0.14.0).** The Settings window has its own chrome fonts, and they
follow the drafted family while the window is open. The original finding, for history:

The Settings window runs in its own egui context, which never receives the chrome fonts, so the
font tab's sample is drawn in the window's default monospace face, not in the family being
drafted. Candidate fix: hand the Settings context the same chrome fonts (and the drafted family)
the main window uses, rebuilding them when the draft changes. **Trigger:** maintainer request.
**Scope:** Small to medium (egui font definitions for a second context; tests through a headless
pass).

---

### B.22 — Escape-Sequence Examples Rendered by the Emulator

Deferred from Task 19. Feed each escape-sequence entry's example to a headless
`TerminalEmulator`, turn the resulting snapshot into HTML, and export it in the `site-data`
bundle, so each example on freminal.com shows exactly what freminal draws. **Trigger:** the
website is live and the text examples prove insufficient. **Scope:** Medium (a snapshot-to-HTML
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

### B.25 — Font Fallback Lookup Miss About 8–12% Slower (cause unknown)

**Severity: Low** | **Reference: Task 178 (`DESIGN_DECISIONS.md`, "System Font Fallback")**

After the last Task 178 commits (the uniform-ASCII Settings font picker), the
`fallback_index/lookup/miss` row of `freminal/benches/font_fallback_bench.rs` measured +12.1% and
+8.2% in two interleaved passes (about 185 → 205 ns), against −4.9% / +0.4% at the earlier gate;
`lookup/hit` was flat (+0.5% / +0.3%) and `build/200_faces` +9.2% / +8.5% (an accepted build-time
cost). The lookup code and `IndexedFace` did not change; the later commits added only build-time
state (the family set and the direct ASCII bitmap). The likely cause is the allocation layout of
each face's ranges after a busier build, since a miss binary-searches every face's ranges, but it
is not confirmed. **Impact:** about 20 ns per lookup of a code point no font covers, paid once,
because the result is cached (`system_fallback_cache`). **Investigate:** compare instruction
counts before and after (equal counts mean layout, not code) before changing anything.
**Trigger:** a fallback-heavy profile that shows the miss path, or a later change to
`fallback_index`. **Scope:** Small.

---

### B.26 — A Resize After a Maximise in the Same Drain Keeps the Old Size

**Severity: Low** | **Reference: Task 183 (`DESIGN_DECISIONS.md`, "Escape-Sequence Reference as Data")**

When one frame's window-manipulation drain holds a maximise or fullscreen request (XTWINOPS)
followed by a resize that omits an axis, the omitted axis resolves from the last queued resize,
not from the maximised size, which xterm would use. freminal learns the maximised size only after
the window manager applies it, a frame later, so matching xterm means holding a resize with an
omitted axis that follows a maximise or fullscreen in the same drain until the next frame's
measured size, then resolving it. Both operations are behind `[security] allow_window_ops`, off
by default, and the sequence is unlikely. **Trigger:** a report from a program that relies on
it. **Scope:** Small to Medium (a deferred-resize state in the window-command drain).

---

### B.27 — `config.json` Embeds a Website URL Path

**Severity: Low** | **Reference: Task 19 (`DESIGN_DECISIONS.md`, "Website and the Site-Data Bundle")**

The `site-data` `config.json` keybindings section description embeds the site path
`/docs/keybindings/` (`KEYBINDINGS_POINTER` in `xtask/src/site_data/config.rs`), tying
freminal's published data to the website's URL layout. **Fix when taken up:** export a
structured cross-reference (for example `reference: "keybindings"`) instead of a URL in the text,
with a `manifest.json` `schema_version` bump and the website's schema changed in step
(`freminal-site-data`). **Trigger:** the website's URL layout changes, or a second cross-reference
is needed. **Scope:** Small, in both repositories.

---

### B.28 — Windows Manual Verification Backlog

**Severity: Low** | **Reference: Tasks 148, 149, 281 (`281.C4`)**

Behaviour that compiles and passes `cargo xtask check-windows` but has never been run on
Windows, because no Windows machine was available to those tasks and no CI job exercises it:

- the kitty graphics `t=s` read on Windows (`MapViewOfFile`; `S=` required; capped at 400 MiB):
  an oversize or missing `S=` is refused;
- the refusal of Windows UNC and device paths before any filesystem call
  (`freminal_common::windows_path`: kitty file transmission, `HISTFILE`);
- the Windows notification toast (OSC 9 and the Settings "Test Notification" button): title,
  body, silent, short, the PowerShell app id, and an `Error` toast that is no longer a reminder;
- shortcuts on paste keys: with an action set to Shift+Insert, or to it with another key held, the
  action runs and nothing is pasted, and Settings can record the combination.

**Trigger:** the first Windows manual run, which Task 88 (v0.16.0) needs for 137.C16 anyway; run
this list in the same session and file any failure as a fix. **Scope:** Small (a manual run).

---

### B.29 — Steady-Load Residuals Against WezTerm

**Severity: Low** | **Reference: Task 156 (`DESIGN_DECISIONS.md`, "Steady-Load CPU")**

After Task 156, freminal is below Ghostty on every steady workload except the flood, but still
above WezTerm on small updates: `watch` +11%, a status line +73%, a spinner +66% (4.9 against
2.95 ms/s). Left open when the task closed:

- the egui chrome pass (menu and tab bar) is laid out on every drawn frame, about a quarter of
  the per-frame pass; the earlier chrome cache was deleted in Task 124, so a fresh design is
  needed;
- of the 2.36 ms keystroke latency (WezTerm 0.34 ms), 2.1 ms from the echo's PTY read to the
  frame commit is unattributed;
- the pointer-motion workload (`run-matrix.sh pointer-screen`) was never run against the peers
  (skipped by maintainer ruling); its per-event cost runs with no frame.

**Trigger:** a user report of small-update CPU or typing latency, or a chrome-layout design.
**Scope:** Medium (investigation first; each lever gated on the parity harness).

---

### B.30 — Skip the Previous-Cell Lookup for Plain ASCII Runs

**Severity: Low** | **Reference: Task 134 (`DESIGN_DECISIONS.md`, "Unicode Width and
Segmentation")**

Each `Data` chunk looks up the previous cell once, because a new code point may continue its
cluster. Deferring the lookup past the first code point is unsafe (a Prepend cell continues with
ASCII), so the remaining idea is a per-row "all cells ASCII" summary that would let a plain run
skip the lookup. It is a representation change and was not taken while the hot paths were already
faster than their base. **Trigger:** a profile showing the lookup on a text-heavy path. **Scope:**
Small to Medium (a row summary kept in step by every cell writer, gated on the parser and buffer
benchmarks).

---

### B.31 — `fuzz-replay` Once Failed to Find `target/debug/xtask`

**Severity: Low** | **Reference: Task 159 (seen once, 2026-12-08)**

One `nix develop .#fuzz --command cargo xtask fuzz-replay` run failed with ENOENT on
`target/debug/xtask` and passed on re-run. The suspected cause, unconfirmed, is the `default` and
`fuzz` dev shells building the same xtask binary with different toolchains into one target
directory, so one shell's build replaces the binary while the other runs it. ENOENT on exec
also fits a binary whose ELF interpreter is missing in the other shell. **Trigger:** a second
occurrence. **Approach:** reproduce by alternating the two shells' `cargo xtask` runs in one
checkout; if confirmed, give the `fuzz` shell its own `CARGO_TARGET_DIR` for xtask
(`flake-dev-shell-discipline`). Per `flaky-tests-are-bugs`, a recurrence is root-caused, not
retried. **Scope:** Small.

---

### B.32 — Flood and Full-Redraw Residuals

**Severity: Low** | **Reference: Tasks 162, 163, 174 (`DESIGN_DECISIONS.md`, "Full-Redraw Shaping
and Flood Cost")**

Measured candidates that fell under the 5% bar, kept so they are not re-discovered from scratch:

- colour-agnostic shaping runs (split runs on face and ligature properties only, not colour); it
  was conditional on a full btop-like redraw staying above about 1.5 ms, and it fell to about
  1.0 ms. Needs a read-only study first: a ligature that spans a colour change is the risk;
- pooling flatten-cache entries at eviction, and keeping one output vector across reads (2–3.5% and
  under 3% of the flood bench, next to the layout-sensitive parser);
- under an unpaced flood the GUI thread uses more CPU than v0.13.1's (31–62 against 22–43 ms/s),
  unattributed;
- the unpaced flood ceiling is set by the reader (about 841,000 reads/s of about 30 bytes), a
  read-size question.

**Trigger:** a window profile (not a bench) showing one of these at 5% or more, or a user report of
flood or redraw cost. **Scope:** Small to Medium per item, each gated on the parity harness.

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

### B.34 — Generate the Home Manager Module's Options From the Schema

**Severity: Low** | **Reference: Task 19**

`nix/home-manager-module.nix` mirrors the configuration options by hand, while the website's
configuration reference is generated from `Config`'s JSON schema. Generating the module's option
list from the same schema would stop the two drifting. **Trigger:** a config option missed in the
module. **Scope:** Medium (a generator in xtask, plus a check that the committed module is current).

---

### B.35 — CAN and SUB Do Not Cancel a CSI

**Severity: Low** | **Reference: Task 170**

The parser's CSI state executes CAN and SUB as C0 controls and continues the sequence; the DEC
VT100/VT500 behaviour, and xterm's, is that they abort a control sequence in progress (OSC, DCS,
APC and VT52 already cancel). The escape-sequence data (`docs/vt/sequences/c0/c0-can.toml`,
`c0-sub.toml`) states that they cancel, which is false for CSI until this is fixed; correcting
those entries to `partial` is the first step, ahead of the parser fix. **Approach:**
confirm the exact semantics in the VT510 / DEC STD 070 text (including whether SUB shows the error
character), then abort to ground, with parser tests, `fuzz-replay` and the parser benchmark gate;
correct the two data entries in the same change. **Trigger:** the next parser-conformance task.
**Scope:** Small.

---

### B.36 — GUI-Originated Changes Are Missing From Recordings

**Severity: Low** | **Reference: Task 170**

**Status: delivered by Task 259 (v0.14.0).** See `DESIGN_DECISIONS.md`, "Recording Layout Changes".
This entry is kept for its history.

Reset Terminal and Clear Scrollback change emulator state on the PTY thread with no FREC event, so
a recording that spans either no longer explains the screen that follows. **Approach:** a FREC event
for each (or one "user action" event), emitted where the consumer handles them as `PaneResize` is,
with `FREC_FORMAT.md` and `sequence_decoder.py` updated. **Trigger:** v0.14.0 activation, or Task
210's format change if it lands first. **Scope:** Small (a format change).

---

### B.37 — Mouse Reporting Edge Cases

**Status: promoted to Task 243** (maintainer, 2026-12-23), complete in v0.13.4; see
`DESIGN_DECISIONS.md`, "Mouse Reporting Edge Cases". Unpaired
releases, the encoding of motion with no button held, and the held-pane Reset Terminal toast are
tracked there, with rulings R243.1 and R243.2.

---

### B.38 — Manual Checks Never Recorded

**Severity: Low** | **Reference: Tasks 160, 161, 178, 179**

- The Settings font picker lists `Caskaydia Cove Nerd Font` (the non-Mono variant) on Linux.
- The first `wayland`-flagged coverage upload: dispatch `wayland-test.yml` with `--coverage` and
  confirm Codecov shows the Wayland guest covered.
- On macOS and Windows, a middle click does nothing and logs no error (PRIMARY is inert there); run
  with B.28 and Task 212's macOS session.
- GNOME and KDE rows of the clipboard and PRIMARY checklists in `PROFILING.md`, including that a copy
  the compositor rejects is not kept.

**Trigger:** the next session on each platform. **Scope:** Small (manual runs).

---

### B.39 — Semantic-Prompts Fresh-Line (OSC 133 `L`, and on `A` / `N`)

**Status: done in Task 237 (2026-12-24).** `OSC 133 ; L` does the fresh-line; `A` and `N`
deliberately do not, as kitty, foot and Konsole do not. See `DESIGN_DECISIONS.md`, "The OSC 133
marker convention", for the decision and its reason.

---

### B.40 — Move Cells in Place in the Column-Confined Scroll

**Severity: Low** | **Reference: Task 213 (cleanup entry 213.C3)**

A scroll confined to DECLRMM left/right margins narrower than the screen (SU, SD, IL, DL, LF/IND
and RI at the region edge, an autowrap at the region bottom) goes through
`Buffer::copy_margin_columns` (`freminal-buffer/src/buffer/scroll.rs`), which collects each
row's margin cells into a new `Vec<Cell>` before writing them back: about 180 instructions per
cell moved, a third of it building the vectors. A whole-row scroll moves row pointers instead.
Since Task 213 a full-screen region with partial margins also takes this path, as xterm's
`scrollInMargins` does, where it used to push a row into the scrollback (wrongly).

Measured with callgrind on a 100×30 screen with margins 2–99, against `main` at `a7f8e091`
(each figure is the mode's whole count divided by its operations, so it includes the cursor
moves and text around them):

- LF at the bottom of the full-screen region: about 2.7 k instructions per line feed before
  (the wrong row push), about 540 k after (2,940 cells moved).
- Autowrap at the bottom of the same region (ten characters written across it): about 12 k
  per wrap before, about 547 k after.
- SU by 2 in a 21-row region: about 378 k per SU, unchanged by Task 213.

**Approach:** move each row's margin cells in place (a copy within the destination row from the
source row, or a rotate for a single row) without collecting them, keeping the straddler
blanking and the placement handling exactly as they are. **Trigger:** a program that uses
DECLRMM with narrower margins showing scroll cost in a profile, or the next pass over the
scroll primitives. **Scope:** Small (`copy_margin_columns` and its callers; no behaviour change,
verified by the existing confinement tests, the `bench_region_scroll_declrmm` group and the
callgrind modes `su_m`, `sd_m`, `il_m`, `dl_m` and `lf_full_mi`, the line feed with the cursor
inside the margins; `lf_full_m` starts outside them, does not scroll, and is only a control).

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

### B.46 — Pixel Harness Opaque Frames Blend Like Production

**Severity: Low** | **Reference: Task 225 (cleanup entry 225.C2)**

The `gl-pixel` harness draws opaque frames with blending off (`set_blend_for` in
`freminal/src/gui/renderer/pixel_harness.rs`), but production always enters a pane's paint
callback with blending on (egui_glow's `prepare_painting`: `ONE, ONE_MINUS_SRC_ALPHA` for colour).
Content with fractional alpha (glyph edges, images with alpha, decorations) is therefore checked
under a different blend state than it is drawn with. Task 225 made the harness always set the
blend function, but enabling blending for opaque frames too fails three existing tests (an
image-below-text golden, a Region-versus-Full comparison and a decoration-buffer reuse check),
whose expectations were derived with blending off.

**Approach:** enable blending for every harness frame, then re-derive the affected goldens and
expectations one by one, confirming each new value is what production draws (a translucent and an
opaque window at the same pixel). **Trigger:** the next change to the renderer's blend handling or
to those three tests. **Scope:** Small (`pixel_harness.rs` and the three tests' expectations).

The SGR decoration pixel tests (`decoration_pixel_tests` in `pixel_harness.rs`, Task 200 cleanup
entry 200.C4) render at 99 % opacity to get blending on, because with it off a glyph quad
overwrites the frame and circle under its bounding box. Once blending is on for every frame,
return their `plain()` frame to the default opacity.

---

### B.44 — Should DL at the Top of the Screen Save to the Scrollback (xterm)

**Severity: Low** | **Reference: Task 142 (cleanup entry 142.C2)**

xterm's `DeleteLine` (`util.c`) saves the deleted lines to the scrollback when the cursor is on
the top row of a full-width scroll region whose top margin is the first row, on the main screen,
and its `canSave` argument allows it. kitty's `screen_delete_lines` never saves, and freminal
follows kitty: DL rotates the region and discards. Task 142 aligned SU, LF, IND, NEL and the
autowrap with both terminals (they agree there); DL is where they differ.

**Open question:** which terminal to follow. First confirm from xterm's `charproc.c` whether
`CSI Ps M` reaches `DeleteLine` with `canSave` set, since an internal caller may be the only
one that does. **Approach if xterm wins:** DL with the cursor on row 0 of a region that adjoins
the scrollback becomes a save splice (`splice_below_region`) of the deleted count, as SU is.
**Trigger:** a maintainer decision, or an application found to rely on either behaviour.
**Scope:** Small (`delete_lines` in `freminal-buffer/src/buffer/lines.rs`, its tests, the
`csi-dl` entry and a changelog fragment).

### B.45 — Fuzz Command Blocks and Placements Through Row Splices

**Severity: Low** | **Reference: Task 142 (cleanup entry 142.C4)**

**Status: done.** Absorbed into Task 193 as subtask 193.7 (R193.4, 2026-12-22), complete in
v0.13.4. The entry is kept for its history.

The `multicell_ops` target's differential oracle followed row content and prompt marks through
every remap a scroll splice records, but had no operation that created a command block or an
image placement, so the splice's remap of those two was pinned only by the deterministic
equivalence test (`freminal-buffer/src/buffer/splice_remap_tests.rs`), not fuzzed.

**What was done:** extended operations (the 245 escape) open and close a command block at the
cursor and place a small image, and an oracle checks that each surviving block boundary and
placement sits on the content it was on (`fuzz/src/multicell_ops/row_holders.rs`).

### B.54 — The VT420 Rectangle Set, and DA1 Feature 28

**Severity: Low** | **Reference: Task 143 (cleanup entry 143.C1)**

DA1 feature 28 ("rectangular editing" in xterm's control sequences) means the whole VT420
rectangle set: DECCRA (`CSI … $ v`), DECERA (`$ z`), DECFRA (`$ x`), DECSERA (`$ {`), DECCARA,
DECRARA (`$ t`) and DECSACE. freminal implements DECCARA and DECSACE only, and DECRARA is not
planned, so 28 is not advertised; a capability answer must be truthful.

**Approach:** reuse DECCARA's rectangle resolution (origin mode, margins, clamping) and its
extent walker. DECFRA and DECERA follow xterm's `ScrnFillRectangle` / `ScrnWipeRectangle`,
including the wide-glyph repair at the rectangle's edges; DECSERA honours DECSCA. Then add 28
to the DA1 reply and its pinned tests. **Trigger:** a maintainer decision to implement the set
(DECRARA would need to be scoped in). **Scope:** Medium (buffer, parser, docs, fuzzing).

### B.55 — Narrowing Erases a Text-Sizing Block Whose Row Stores Blanks to the Edge

**Severity: Low** | **Reference: Task 143 (cleanup entry 143.C2)**

Reproduction, with no DECCARA involved: a 10×5 screen; row 0 is `ab`, a 2×2 text-sizing block
(scale 2, width 1) at columns 2–3, then `cd`; row 1 is `ef` plus the block's lower row. Set a
red background, move the cursor to column 6 of row 0 and send ECH 4, so row 0 stores 10 cells.
Resize to 8 columns: the block's cells go blank. Without the erase, the block survives.

**Cause:** row 0 is wider than the new width, so the reflow splits it and inserts a
continuation row, which lands between the block's two rows. The resize rule then blanks the
block because it is no longer kept whole (documented at the top of `multicell/resize.rs`).

**Approach:** in `multicell/resize.rs`, or in how trailing coloured blanks are rewrapped
(whether blanks past the new width may be dropped, or carried without splitting a block's
rows); check kitty's rewrap of trailing coloured blanks for behaviour. DECCARA's rectangle
mode stores blanks out to the rectangle's right edge, so it makes this easier to hit.
**Verification:** the reproduction keeps its block through the narrowing. **Scope:** Small to
medium (`freminal-buffer` reflow).

### B.57 — Recover a Cluster Table Whose Slots Are All Retired

**Severity: Low** | **Reference: Task 193 (ruling R193.7)**

Each slot of a pane's cluster table can be reused 8,191 times; after that it is retired so a
raw id is never issued twice. A hostile stream that interns and frees every slot repeatedly
(about 8.6 GB of output) retires them all. From then on that pane shows long grapheme clusters
and long text-sizing block text as U+FFFD (the block keeps its size), through the ordinary
refusal path. Nothing
crashes or leaks, other panes are unaffected, and a new pane recovers. RIS does not, because it
keeps the table.

**Approach:** rebuild the table once no published view can name an old id. For example, when
every slot is retired and no `ClusterTableView` but the table's own is alive (an `Arc` count
check on the PTY thread), re-intern the live entries into a fresh table, rewrite the ids in
rows and block summaries (decompressing blocks that hold clusters), and start generations
again. Alternatively widen the generation by taking bits from the width field, if a layout
change is cheaper. **Trigger:** a maintainer decision, or a report of a pane that stopped
drawing long clusters. **Scope:** Medium (`freminal-common` cluster table, `freminal-buffer`
id rewrite, fuzzing).

### B.67 — A Width-Changing Resize Makes Every Line Single Size

**Severity: Low** | **Reference: Task 220 (cleanup entry 220.C4)**

Make a line double width (`ESC # 6`) or double height (`ESC # 3` / `ESC # 4`), then resize the
window so the column count changes (or switch columns with `?3`): every double-size line, on
screen and in the scrollback, is drawn single size afterwards. The reflow in `Buffer::set_size`
rebuilds the rows and never carries `line_width`. A resize that keeps the width keeps the sizes.
xterm does not reflow, so its line attributes survive a resize.

**Approach:** decide how a double-size line reflows. Either keep it as its own unwrapped
logical line at half the width (its cells past half the new width are lost, as when a line is
made double), or carry the attribute to the first rebuilt row of its logical line. kitty has no
double-size lines and xterm does not reflow, so neither breaks the tie: this is a design
decision. Anything that keys on line width across a reflow (the halved wrap column, block
scale limits, `ReflowRemap`) must agree. **Verification:** a narrowing and a widening resize
keep a double line double, on screen and in the scrollback. **Scope:** Small to medium
(`freminal-buffer` reflow).

### B.60 — Erase the Scrollback Rows of a Text-Sizing Block a Scroll Tears

**Promoted to Task 246** (maintainer, 2026-12-23), complete in v0.13.4. See `DESIGN_DECISIONS.md`,
"Erasing a Text-Sizing Block Erases It Whole, History Included".
Cell edits and line-size changes, which the task leaves alone, are Task 249 (R246.5).

### B.65 — Marks and Blocks Follow Text Through a Rotating Scroll

**Severity: Low** | **Reference: Task 142 (cleanup entry 142.C7)**

SD, RI at the top margin, IL, DL, and a line feed or IND in a region that does not adjoin the
scrollback rotate the region's rows in place (`freminal-buffer/src/buffer/scroll.rs`,
`lines.rs`) and record no `ReflowRemap`. Prompt marks and command blocks are held by row number,
so after such a scroll they name whatever text rotated under them, and the GUI's anchors are not
told either. Task 142's splices (the scrollback save and unscroll's restore) record their
renumbering; unscroll's blank-line tail is plain SD and shares this deficiency.

**Approach:** record a rotation as splice stages (remove the rows leaving at one edge, insert the
blank rows at the other) through the existing remap path, so marks, blocks and GUI anchors follow
the text; check the cost against `bench_region_scroll` and the callgrind region modes.
**Trigger:** a report of a misplaced prompt mark or command block after a region scroll, or the
next pass over the scroll primitives. **Scope:** Medium (the rotating paths, remap recording,
tests per scroll kind).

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

### B.68 — SGR: an Unknown 38/48 Colour Type Consumes Like xterm Instead of Stopping

**Severity: Low** | **Reference: Task 143 (cleanup entry 143.C9)**

freminal's `CSI m` stops at an unknown extended colour type: `CSI 1;38;9;4 m` applies bold and
drops the trailing underline (`handle_semicolon_color` / `handle_colon_color` return
`SgrFlow::Stop`, `freminal-terminal-emulator/src/ansi_components/csi_commands/sgr.rs`). xterm
415 consumes only the `38`/`48` and its type value and carries on: in `parse_extended_colors`
(`charproc.c`), an unknown type gives `need = 0`, so `next` is the type's own index, and the
SGR loop's `++item` resumes after it; the colon form consumes the code's sub-parameters.

**Approach:** switch `CSI m` to the skip mode DECCARA already uses: the SGR parser takes a
named mode for an unknown colour type (stop the sequence, or skip only the colour), so the
change is one line at `CSI m`'s call plus its tests (`sgr_unknown_color_type_drops_rest_of_sequence`,
`csi_unknown_colour_type_emits_nothing_and_drops_rest` invert), the `sgr` VT entry and a
changelog fragment. **Trigger:** an application relying on xterm's behaviour, or the next SGR
conformance pass. **Scope:** Small.

---

### B.69 — Seeded Random Source for the Clipboard Fuzz Harness

**Promoted to Task 247 (2026-12-23), complete in v0.13.4.** See `DESIGN_DECISIONS.md`, "Seeded
Paste Password for the Clipboard Fuzz Harness", for the
maintainer's ruling (R247.1) and the work.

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

### B.74 — Refresh the Search Corpus After In-Place Edits

**Severity: Low** | **Reference: Task 246 (cleanup entry 246.C3)**

**Status: done in Task 81 (81.8, v0.14.0, 2026-12-27)**, with a generation advanced by every change of
text. This entry is kept for its history and describes the code before that task.

The GUI's search corpus is refreshed only when the buffer's extent changes
(`freminal/src/gui/search.rs`), so while a search is open, a match on text that an in-place edit
removed (an erase, an overwrite, or erasing a torn text-sizing block's scrollback rows) stays
highlighted until something else triggers a refresh. Highlights only; nothing is written.

**Approach:** refresh the corpus when rows it covers change content (for example through a
content generation bumped by row edits), not only on an extent change, and check the cost with
a large scrollback. **Trigger:** a user report of a stale match, or the next change to the
search corpus. **Scope:** Small (the refresh trigger, a GUI test).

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

### B.76 — Image Placements Whose Origin Lies Before Row 0

**Severity: Low** | **Reference: Task 253 (ruling R253.1, 2026-12-24)**

A placement's origin is a `RowNumber`. The primary screen's numbers start at 0 and the alternate
screen's at `RowNumber::ALTERNATE_BASE`, and `RowNumber::checked_offset` refuses to go below
either. kitty's image rows can be negative, so it keeps an image whose top lies above the first
line the terminal ever had. freminal cannot, and three places handle that case differently, each
documented in `KITTY_PROTOCOL_REFERENCE.md` as a difference from kitty. Unscroll exists only on
the primary screen; reflow and placement hit the limit on both screens:

- **Unscroll** (`Buffer::remap_placements_by_screen` in `freminal-buffer/src/buffer/images.rs`):
  an image straddling the window's top (or wholly below the region) keeps its screen rows by
  moving its origin up by the rows the unscroll restored. When that origin would be before row 0
  the image is removed, although part of it was on screen. Found by the `multicell_ops` fuzz
  target (`fuzz/regressions/multicell_ops/placement_straddling_window_top_origin_before_row_0`).
- **Reflow** (`Buffer::remap_placements`, same file): a placement whose origin, moved back up
  from the first row it still shows, would be before row 0 is removed.
- **Placement** (`Buffer::make_room_for_inline_image`, same file): an image taller than the room
  in a scroll region is aligned to the bottom margin, but when its top row would be before row 0
  it is placed at the region's top row instead and cut at the bottom, so its top part shows
  rather than its bottom part.

**Approach (design open):** make such an origin representable, so all three keep the image where
kitty does. Two candidates: a source-row offset on the placement (the origin stays at row 0 and
the first rows of the image are skipped when drawn; it interacts with the row clip, the pixel
conversion of the clip on a cell-size change, deletes by geometry and damage; it covers both
screens at once), or namespaces that do not start at their first row (a large base for the
primary screen and headroom above `ALTERNATE_BASE` for the alternate one, so an origin can go
below the first row ever numbered on either; it touches every place that assumes the primary
screen starts at `RowNumber::ZERO` or the alternate at `ALTERNATE_BASE`, and the two must stay
disjoint). Decide at activation. The oracle in
`fuzz/src/multicell_ops/row_holders.rs` excuses the unscroll removal only when the moved origin
cannot be numbered; that excuse goes when this lands. **Trigger:** a report of an image vanishing
or showing the wrong part early in a session, or other work on placement anchoring. **Scope:**
Medium (the placement model, its three users, renderer and damage, tests for each site).

---

### B.77 — Chorded Drags Report the Lowest Held Button

**Severity: Low** | **Reference: Task 243 (cleanup entry 243.C7)**

The window keeps one held press (`PerWindowState::held_pointer_button`, a single `HeldPress`):
the last button pressed wins, and releasing it while an earlier button is still down sets the
state to "nothing held". Motion is then reported as a hover (`CSI < 35`) although a button is
down. xterm keeps a mask of held buttons and reports a drag of the lowest one
(`EditorButton`, `FirstBitN(screen->mouse_button)` in `button.c`), so a left+right chord whose
right button comes up first still drags as button 1 (`CSI < 32`). **Approach:** make the held
state a per-button set, each with its own press origin and Shift state, and report the lowest
held button whose press the pane reported. **Trigger:** a report of a chorded drag in a mouse
program, or the next change to the held-button state. **Scope:** Small to medium (the held
state, its two readers, `next_held_pointer_button` tests).

---

### B.78 — Fish on Windows: the XDG_DATA_DIRS Separator

**Severity: Low** | **Reference: Task 237 (cleanup entry 237.C13)**

freminal's fish injection joins its resources directory to `XDG_DATA_DIRS` with `:` on every
platform. On Windows the directory starts with a drive letter (`C:\...`), so a fish that splits the
variable on `:` would see `C` and `\...` instead of one path. This predates Task 237 and was not
introduced by it.

**Open question:** which separator a Windows fish (MSYS2, Cygwin, native builds) expects in
`XDG_DATA_DIRS`, and whether it converts paths.

**Approach:** check on a real Windows fish, then pick the separator per platform in the injection
and in the fish restore's fallback branch, with tests. **Why deferred:** no user report, and the
semantics need a Windows fish to check. **Trigger:** a report of fish integration not loading on
Windows. **Scope:** Small (the separator in the injection and the restore script, plus tests).

---

### B.79 — Remove the Legacy `freminal=1;fid=` OSC 133 Form

**Severity: Low** | **Reference: Task 145 (cleanup entry 145.C2, ruling R145.1)**

**Status: delivered by Task 258 (v0.14.0), which removed the form.** See `DESIGN_DECISIONS.md`, "The
OSC 133 marker convention". This entry is kept for its history and describes the code before that
task.

Since Task 145 freminal's shell scripts mark their OSC 133 sequences with `aid=freminal-<pid>`.
`parse_ftcs_params` still accepts the older `freminal=1` with `fid=<id>` form, as freminal's own
marker with `aid = fid`, so a shell that loaded the previous scripts keeps working across an
upgrade. R145.1 limits that to one version; no script emits the old form any more.

**Approach:** delete the legacy branch in `parse_ftcs_params`, its tests (reversed: the old form
is then a foreign marker) and its mention in `DESIGN_DECISIONS.md` ("The OSC 133 marker
convention") and the user docs. **Trigger:** as the retired plan scheduled it, "the first
release after v0.13.4; the maintainer gives it a task number when that version is activated". **Scope:** Small.

---

### B.80 — Desktop Flood Parity Run Across the Wakeable PTY Reader

**Severity: Low** | **Reference: Task 199 (ruling R199.5, as amended 2026-12-21)**

Task 199 merged on the callgrind gate and timed runs on a quiet machine (the wait costs about
0.5 µs per read, `pipe_io/poll_read_4x4k`). The maintainer moved the desktop parity `flood` run
off the merge path: compare CPU per line on the commit before Task 199's merge and the one after,
under `Documents/PROFILING.md`'s quiet-machine rules. No record shows it was run before v0.13.4
shipped.

**Approach:** the parity harness in `assets/profiling/parity/` (maintainer-run; it drives real
windows), `flood` workload, both commits, CPU per line recorded in the Task 199 section of
`DESIGN_DECISIONS.md`. **Trigger:** the maintainer's next parity session. **Scope:** Small (a
measurement; a regression past the 15% threshold becomes a task).

---

### B.81 — Quiet-Machine Timing for `sweep_clusters/10000`

**Severity: Low** | **Reference: Task 193 (cleanup entry 193.C8)**

193.C8 fixed `build_reclaim_buffer` in `freminal-buffer/benches/buffer_row_bench.rs`, which had
built about 3,100 scrollback rows instead of 10,000, so `sweep_clusters/10000` now sweeps about
three times the rows and at last includes compact rows. No timing was recorded after the fix (the
machine was loaded), and the benchmark has no earlier counterpart, so it has no baseline.

**Approach:** one quiet-machine run of `bench_cluster_reclaim` (interleaved passes, per
`performance-benchmarks`), recorded as the baseline in the Task 193 section of
`DESIGN_DECISIONS.md`. **Trigger:** the next change to cluster reclamation, or any quiet-machine
benchmark session. **Scope:** Small.

---

### B.82 — Pending Skill Edits From v0.13.4

**Severity: Low** | **Reference: Tasks 145–256 (cleanup entries below)**

**Status: done (2026-12-26).** Every entry below was applied to its skill or to `agents.md`, each
checked against the code first and adjusted where the proposed text no longer matched it. The
entry is kept for its history.

Skills and `agents.md` are maintainer-owned, so v0.13.4's task leads proposed these edits instead
of making them, and none was applied before the release. The proposed text lives in the retired
plan: `git show 75ec9052:Documents/PLAN_VERSION_130_4.md` (line numbers below are in that file).

`freminal-bench-table`, missing catalogue rows:

- **193.C5:** `bench_cluster_text`, `bench_cluster_reclaim`, `cluster_clock_probe` (line 5492).
- **200.C5:** `bench_parse_sgr_decorations`, `render_sgr_decorations` and the `instanced_bg`
  warm-buffer note (line 7424).
- **201.C15:** the program-status watch benchmarks (line 7877).
- **202.C29b (and R202.12):** a section for `pty_read_channel_benches.rs` (`drain_batch64_4k`),
  saying the micro-bench is not a gate; the flood tests are (line 8463).
- **210.C2 (part):** a section for `recording_benches.rs` (`write_pty_output/4MiB`,
  `write_tui_redraw/4MiB`, `write_mixed_small/10k`, `emit_accepted/4KiB`, `emit_under_load/4KiB`;
  `write_*` measures writer-thread drain time) (line 10805).
- **215.C2:** `bench_scrolled_back_output` (line 12512).
- **225.C1:** `instanced_bg_indexed/build_bg_instances_transparent_colours` and
  `bench_parse_osc_heavy/transparent_colours` (line 2325).
- **180 (R22):** `tab_bar/groups/12` and `tab_bar/overflow_groups/40` (lines 4128 and 4486).

Other skills:

- **202.C29a, `freminal-trust-boundary`:** list `allow_kitty_file_transfer` as `ask`, not `off`
  (line 8463).
- **209.C1, `freminal-site-data`:** any change to an exported file's shape bumps
  `SCHEMA_VERSION` (now 2), and the website accepts both versions first; today it says adding a
  field is not breaking (line 10250).
- **209.C2, `freminal-config-options` and `freminal-site-data`:** a new option needs its
  `config_reference.rs` row (Settings location, `since`, the Home Manager `inherit` list); the
  `config.json` fields `settings`, `home_manager`, `since` (line 10262).
- **209.C3, `freminal-release`:** at the changelog fold, add the release's option count to
  `ROWS_PER_RELEASE` in `xtask/src/site_data/config.rs`; the pinning test fails until it is added.
  This also surfaced when v0.13.4 was cut (line 10275).
- **210.C2, `freminal-frec-decoder`:** describe FREC v3 (compressed blocks; a footer-less file
  decodes to its last complete block; `--summary` reports blocks, sizes and dropped events)
  (line 10805).
- **219.C15, `freminal-shell-integration`:** bash injection is `--posix --login` with `ENV` for a
  login shell and `--rcfile` otherwise, not the old argv (line 13433).
- **243.C2, `freminal-toast-options`:** eight freminal toast categories, adding `KittyFileImages`
  and `HeldPaneReset`, not six (line 16920).
- **228 (201.C25), `freminal-windows-crosscheck`:** the lib/bin-only pass with dev-dependency
  features off, and what it catches (line 17529).
- **`freminal-user-docs`:** a row for `docs/tabs.md` (Task 180, R22; line 4486).

References to the retired plans:

- **`agents.md:434`:** "Task 194's stub in `Documents/PLAN_VERSION_130_4.md` carries
  `175.C10`–`175.C14`" becomes "Task 212's stub in `FUTURE_PLANS.md` C.8 carries `152.C2` and
  `137.C17` from earlier tasks".
- **`freminal-kitty-protocol-work`, line 10:** the cross-milestone decisions are in
  `DESIGN_DECISIONS.md`, "Kitty Protocol Compliance: Scope and Cross-Milestone Decisions
  (v0.13.x)".
- **`freminal-plan-status-lifecycle`, lines 88–99:** drop the overview-table and Milestone-row
  clauses; no v0.13.x plan remains.
- **`freminal-changelog`, line 115:** the example plan name `PLAN_VERSION_130_4` becomes
  one that does not go stale when a plan is retired.
- **`freminal-retire-plan`, line 29:** the example `PLAN_VERSION_130_N.md` becomes
  `PLAN_VERSION_NNN_N.md`.

Maintainer rulings:

- **256.C18:** `agents.md` says `freminal-buffer` mutations "return a structured description of
  what changed", but the comparable `Buffer` setters (`set_cursor_pos`, `set_tab_stop` and
  others) return `()`. Either the rule is narrowed or the setters change (line 16721).
  **Ruled (maintainer, 2026-12-26): narrow the rule.** Mutations whose effects other layers must
  react to (damage, scrolling, reflow, eviction) produce a structured description of what
  changed; plain state setters (cursor position, tab stops and the like) may return `()`.
  `agents.md` and `freminal-architecture` now say so, naming what the buffer actually hands
  over: per-row content epochs, the `ReflowRemap` from `take_reflow_remap`, and outcome types
  such as `ReclaimOutcome`.
- **Task 216's two open website questions** (redirect `/nightly/` URLs while the nightly is
  hidden; a "No changes since" line in the changelog): **ruled not tracked** (maintainer,
  2026-12-26). Neither becomes an entry.

**Trigger:** the maintainer's next skill pass. **Scope:** Small (text edits; each entry's
verification is that the skill names what the entry lists).

---

### B.84 — A Theme Colour for Warnings

**Severity: Low** | **Reference: Task 261 (ruling R261.5)**

The pane borders and the "BROADCAST" label shown while input goes to every pane are hard-coded
yellows (`freminal/src/gui/chrome_paint/pane_border.rs`), because a theme has no warning colour.
They ignore the theme, and on light themes the focused border contrasts the background by only 1.42
to 1.54, while the unfocused ones contrast it more (about 2.5), so the wrong borders stand out. A
`warning` role in `ChromeRole` was declined for v0.14.0.

**Approach:** add `ChromeRole::Warning` (`freminal-common/src/themes.rs`), authored where a theme
defines one and taken from its yellow otherwise. Draw the broadcast borders and the label from it,
the focused borders held to at least 3:1 against the background and the others faded to at most 2:1,
as `pane_border_colors` does. Tests: both limits over every bundled theme.
**Trigger:** the next chrome surface that needs a warning colour, or a report that broadcast mode is
hard to see on a light theme.
**Scope:** Small.

---

### B.85 — Bulk Decompression Costs Rows Times Blocks

**Severity: Low** | **Reference: Task 81 (cleanup entry 81.C4)**

`Buffer::ensure_decompressed` (`freminal-buffer/src/buffer/compression.rs`) loops over every row of
the buffer once for each compressed block it restores, looking for the rows that belong to it. A
range covering the whole scrollback therefore costs rows times blocks: about 39 million steps at the
100,000-row maximum, with 256 rows to a block. A full-width reflow takes this path. Restoring one or
two blocks, as scrolling does, is not affected in practice.

**Approach:** walk the block map once, decoding each block when its first row is reached and restoring
rows as they are visited. Keep the recovery for a corrupt block and the debug check on live row
counts. Measure with `bench_scroll_into_compressed_region` and the `compressed` IDs of
`reflow_full_depth` and `reflow_full_depth_100k`. **Trigger:** the next change to reflow or scrollback
compression, or a report of a slow resize with a large scrollback. **Scope:** Small.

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

### B.87 — The Pixel Gate Catches a Toolchain Change Only Weekly

**Severity: Low** | **Reference: the nixpkgs bump that moved Mesa to 23.1.7**

The GL pixel harness compares each golden against its recorded renderer name before comparing
pixels, so a Mesa or LLVM update invalidates the goldens even when the rendering is unchanged. With
`FREMINAL_REQUIRE_GL` set, as `.github/workflows/gl-pixel.yml` sets it, that mismatch fails loudly —
the gate is not silent. But two gaps remain. `gl-pixel.yml` runs **weekly and advisory, not on pull
requests**, so a bump that changes the renderer name merges green and fails at the next weekly run;
and a local run **without** the variable prints a skip and passes, even inside the `gl-pixel` shell.
The Mesa 23.1.7 bump demonstrated both: its recaptured goldens were byte-identical (0 of 80,000 and
0 of 48,000 pixels differed), so only the `.renderer` sidecars needed rewriting, and nothing on the
pull request would have said so.

**Approach:** two halves, both needed. Run the pixel job on pull requests that touch `flake.lock`,
the renderer or the goldens — that is what catches a bump which genuinely changes pixels (making the
job a _required_ check is a separate decision; the workflow's own header says it must stay advisory
until it has proved stable). And compare pixels **before** checking the renderer name, so identical
pixels pass whatever the name says — that is what stops needless recaptures. Also fix the failure
message, which blames a golden regenerated under the wrong renderer even when the cause is a
toolchain update.

**Rejected, with reasons:** a comparison tolerance (could hide a real regression, and the workflow
comment records that the tolerance is not to be widened), and a "goldens are stale" escape hatch
(recreates a silent gap, and `UPDATE_GOLDEN=1` already covers deliberate updates).

**What makes this larger than it looks:** the harness cannot simply fail everywhere. Real GPUs
legitimately differ — a code comment records 9,648 of 80,000 pixels on a Radeon — and the pre-commit
hook runs these tests, so a developer on real hardware must not be blocked. Setting
`FREMINAL_REQUIRE_GL` in the `gl-pixel` dev shell would close the local gap, but `wayland-test`
shares that environment and would then fail when run without `xvfb-run`.

**Trigger:** the next `flake.lock` bump that moves Mesa or LLVM, or the next change to the renderer
or the goldens. **Scope:** Small (one workflow trigger, one reordered comparison, one message).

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

### B.90 — Moving Lines Leaves a Stale Wrap Mark

**Severity: Low** | **Reference: Task 263 (cleanup entry 263.C1)**

Found by Task 263's branch review; older than that task.

IL, DL and a scroll inside a region keep the mark that says the region's top row continues the row above it.
When an unrelated line lands on that row, the two join on widening, and in line selection and copy: at 10
columns, `abcdefghijklm`, `two`, then deleting the second row gives `abcdefghijtwo`.

- **Impact:** programs that delete, insert or scroll lines directly below a wrapped line. Cosmetic until a
  resize, a copy or a line selection.
- **Peers:** xterm keeps the flag and does not reflow. Ghostty resets it because it reflows
  (`Terminal.zig`, `rowClearWrap`), and its comment says VTE and iTerm2 do the same.
- **Decision needed:** depart from xterm, as `R263.1` did for EL 2. `?45` changes with it.
- **Approach:** end the wrap into the region's top row in place of `Buffer::restore_slot_join`, and decide the
  row below the region's bottom the same way. A scroll of the whole screen must not split a line that
  continues into the scrollback.
- **Verification:** reflow tests for IL, DL, SU, SD and region line feeds, and `multicell_ops` replayed.

**Trigger:** the maintainer rules on departing from xterm, or a report of lines joined after a line delete,
insert or region scroll. **Scope:** Small to Medium.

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

### B.92 — Measure a Toast's Text Once

A toast's text is measured again on every frame while it is on screen, though it changes only when a
program updates the notification. Task 265 (`265.C7`) limited how much is measured, so the cost is
bounded; this would remove it for a toast that has not changed. Key the fitted lines by toast, scale
and width, and drop them when `replace_keyed` changes the text.

Measured after that limit, for one error toast: 50 chars a frame for a 40-char detail, 1,602 for 200
chars, and 2,211 for anything from 1,024 chars up. That took about 2, 31 and 44 µs in a release
build on a shared machine, so the times are approximate. Judge from that whether it is worth doing.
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

### B.103 — A Fuzz Check That No Config Value Is Quoted

**Severity: Low** | **Reference: `R78.22`**

A layout's `env` and `[layout.variables]` both once quoted a mistyped value in a load error or in `Debug`
output, and a value there can be a secret. The `config_toml` and `layout_toml` fuzz targets cannot notice
that: they discard the error unread, so their seeds find panics and hangs only.

**Most of the need is already met.** `ParseDetail`, which every config and layout parse error goes
through, drops the quoted value whatever the field (`78.C9`), and unit tests guard it. What a fuzz check
would add is mainly `Debug` output, where each secret needs its own type and nothing notices a new field
without one.

**Two ways were considered:**

- **Build the TOML from structured input**, so the target knows which strings are values. Both targets
  take raw bytes, so this rewrites them and their seeds.
- **Markers on raw bytes.** If the input is valid TOML, parse it again as a plain tree, replace each value
  with a unique marker, load the result, and check that no marker is shown. Roughly 100 to 150 lines and
  a `toml` dependency in `fuzz/Cargo.toml`.
  `ParseDetail` already walks a parsed file to name the key that is wrong, but that saves little here: it
  is private, borrows the source, and looks for the one entry at an error's position. The check has to
  visit every value, replace it and write the file out again.

**Why it is deferred: the list it needs.** "No value may appear" is false today. Validation errors quote
values on purpose (`"draculaa" is not a recognized theme slug`), and a layout's `Debug` output shows its
commands and folders. So the check needs a list of the fields that may be shown, kept up to date by hand.
A new field failing until someone lists it is the useful part, and also the upkeep.
**Trigger:** another secret found in `Debug` output, or a config section that holds several secrets.
**Scope:** Small to build, with lasting upkeep.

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
test. **Trigger:** a config section that holds a token or password (Tasks 86 and 87a are likely).
**Scope:** Small.

---

### B.106 — A Keyboard Way Into the Menus

**Severity: Medium** (every feature should work without a mouse) | **Reference: `R78.26`**

No key action opens the menu bar or the menu of all tabs. While no menu or dialog is open, the active pane
takes the focus on every frame and keeps Tab for the program in it, so egui's own focus never reaches the
window's bars. Many menu entries have a key action of their own; some, such as Keybindings and About in the
Help menu, do not.

**A second fault waits behind it, in a window with tab groups:** Tab does not get past the first visible
group label (chip). `show_group_chip` in `menu.rs` registers the chip twice in a frame under one egui id:
first the frame it paints, which cannot take the focus, then `.interact(sense)`, which can. egui takes the
focus from a widget that is registered as unable to hold it (`Memory::ignore_focus`), so the chip gets the
focus, loses it in the next frame, and Tab starts again from the first widget. Everything drawn after that
chip is cut off from Tab: the tabs behind it, the `+` button and the menu of all tabs. Shift+Tab still
reaches that menu from the other end. It shows only once a menu has been opened with the mouse, and it
arrived with the chips in Task 180 (v0.13.4).

**What was measured:** in a test over the real tab bar, with the chip's clickable part given an id of its
own, Tab passed through the chip and every entry of the menu. The state before that change was not measured
again for this entry: it rests on an earlier test run in which Tab never reached the menu, and on egui's
source. The application itself was not tried.

**Approach:** first the chip: `ui.interact` with its own id over the painted rect, about three lines, as
`item_row` in `chrome_paint/row.rs` does. Then a key action that opens the menu bar and one that opens the menu of
all tabs, with the focus on the first entry, arrows to move, Escape to return to the terminal, and a decision
on what they do when the bar is hidden. Give the entries without a key action one, or accept that the menu is
their only route. Tests: Tab visits every widget of a bar with groups; each menu opened by key can be used
and left without a mouse.
**Trigger:** the next work on the menu bar or tab bar. **Scope:** Medium; the chip alone is Trivial.

---

### B.107 — Loading a Layout Ends Running Commands Without Asking

**Severity: High** (loses running work) | **Reference: `R78.26`**

**This is a defect.** Closing a pane, a tab or a window that has a running command asks first, by default
(`[close_guard] enabled`). Loading a layout replaces every tab of the window without that check
(`apply_layout_to_window` in `layout_ops.rs` assigns the new tabs over the old ones), both from the Layouts
menu and from the layout picker. Whatever was running in the window is ended, and nothing asks at any point.
Found by reading; not tried in the application. The documentation says "no confirmation", which describes
the tabs being replaced but not that running commands are lost.

**Approach:** use the existing check and its settings, as a window close does: gather the running commands of
the window, and if there are any, ask with the existing close prompt, naming them, before the layout is
applied. Both routes go through `queue_layout_load`, so one place can cover them. **Do not ask on every
load:** a window with nothing running loads as it does now. The startup layout and a restored session replace
nothing and must never ask. Decide what the prompt holds on to if the layout file changes while it is open.
Update `docs/layouts.md`, which says "no confirmation" twice, and the `[close_guard]` documentation. Tests:
each route with and without a running command, with the guard off, and with the prompt declined, which must
leave every tab as it was.
**Trigger:** the maintainer may schedule it at any time. **Scope:** Small to Medium.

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
**Trigger:** the next work on the consent prompts; B.107 uses the same prompt. **Scope:** Small, except the early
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

### B.111 — `portable-pty` Writes the User's Environment Values to the Log

**Severity: High (secrets in a log)** | **Reference: `78.C20`; found by reading, not run on Windows**

**On Windows, with the log at trace level, `get_base_env` (`portable-pty/src/cmdbuilder.rs`) logs the name and
the value of nearly every environment variable in the system's and the user's Windows settings** (`adding SYS
env`, `adding USER env`; only `Path` and the system's `USERNAME` are skipped). People keep access tokens and
passwords there. A log at that level is what a user turns on to report a bug and then attaches to a public
issue. None of these variables needs to have anything to do with freminal.

The same file has a smaller case on Linux and macOS: `CommandBuilder::get_shell` warns with the value of `SHELL`,
which a pane's `env` can set, when it is not executable. That is the path of a program, and rarely more.

**Approach:** log the names only, never a value, which is the rule everywhere else in freminal. For `SHELL`, say
that it does not name an executable file. Look through the rest of the crate, and `filedescriptor`, for other
values while there. The crate is vendored, so `freminal-vendored-crates` applies: a version bump, a numbered
`vendored.md` entry, and the workspace lints with no `#[allow]`. The change needs a changelog fragment for
Windows. Tests: capture the log with a marker value and assert that it is absent; the Windows half needs the
registry reading apart from what is logged, or a test on the Windows CI job.
**Trigger:** soon, as a task of its own. **Scope:** Small.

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
**Trigger:** the next work on the consent prompts (B.107, B.109). **Scope:** Small.

---

### B.120 — The Save Layout Prompt Belongs to the Application, Not to a Window

**Severity: Low to Medium** | **Reference: Task 83; older than Task 83, found by reading, not tried**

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

### B.140 — URL Detection Splits a Shaped Run, So Ligatures Stop at a Link

**Severity: Low** | **Reference: found while answering `R140.7`, by reading the code, not seen**

Shaping treats two cells as part of the same run only if their formatting matches, and
`a.url == b.url` is part of that comparison (`same_format` at
`freminal/src/gui/shaping.rs:1144`, the run split at `:1214-1217`, the link hashed at `:1044`). A detected or declared link therefore ends a
shaped run at each of its edges, so an OpenType ligature can never form across the boundary
between linked and unlinked text. Where a link begins or ends mid-word — ordinary for a bare
`example.com/a` followed by punctuation — a font's ligatures are silently suppressed at that join.

The comparison exists for a reason: cells carrying different links must not be shaped as one run,
because the run is also what a click and a hover resolve against. The fix is not to drop it but to
split on a link's identity only where that identity changes, which needs the identity to be cheap
to compare — Task 270 made it so.

**Approach:** first decide whether ligature continuity across a link edge is wanted at all; a link
that visually merges with the text around it may be worse than one that does not. If it is, compare
link identity rather than splitting at every edge, and add a shaping test with a font whose
ligature spans the join. **Trigger:** a report of a missing ligature beside a link, or the next
change to run splitting. **Scope:** Small to Medium.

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

### B.137 — Writing a Link's `id` or `url` Would Make Link Equality Wrong

**Severity: Low (latent)** | **Reference: Task 270 (`270.C2`, `R270.7`)**

`Url` (`freminal-common/src/buffer_states/url.rs`) stores a digest of its text when it is built. Hashing uses
only the digest, and comparing rejects on it before reading any text. Its `id` and `url` fields are public, so
code that wrote either one would leave the digest describing the old text: two links with the same text would
compare as different, and a changed link would hash as the old one, so a line on screen could keep the old link.

**Nothing does this today.** Every use of the two fields was checked and is a read; a link is always replaced
whole. Only a comment on the fields prevents it.

**Approach:** make both fields private with accessors, so that a stale digest cannot be written. The readers to
convert are two places in `freminal/src/gui/terminal/widget.rs`, one in `coords.rs` beside it, and a few in
`freminal-buffer` and tests.
**Trigger:** the next change to `Url`, or the first code that wants to alter a link in place.
**Scope:** Small.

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

### B.129 — The Dev Shells Load `msgpack` for a Different Python

**Severity: Low** | **Reference: Task 259 (cleanup entry 259.C9)**

`flake.nix` takes `msgpack` from `python313Packages`, and `python3` in both the default and the `ci` shell is 3.14.
The compiled part of the package does not load there, so `sequence_decoder.py` uses its slower Python code. The
output is the same. `fonttools`, in the default shell, is taken from the same set.

**Approach:** name the Python version once in `flake.nix`, take `python3` and both packages from it, and check that
`msgpack` loads its compiled part. **Trigger:** the next change to `flake.nix`. **Scope:** Small.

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
Then write or remove each of the six types. **Trigger:** a bug report that needs a recording's
colours or cursor, or the next change to the recording format. **Scope:** Small.

---

### B.131 — Show the Running Command in a Pane's Title Bar

**Severity: Medium** | **Reference: Task 96, `R96.6`. From reading the code, not run**

The pane title bar shows a pane's title or its folder. A pane running `htop` or `cargo watch` shows neither
name unless something set a title for it, although telling such panes apart was the reason the bar was
first proposed. freminal does not know the text of a running command:

- `extract_command_text` (`freminal/src/gui/command_history.rs`) reads it from the visible rows, and is
  called only when a command finishes. A program on the alternate screen has replaced those rows, and fast
  output scrolls them away.
- kitty's `cmdline_url` on the OSC 133 `C` marker carries the text. The parser accepts it and drops it
  (`freminal-common/src/buffer_states/ftcs.rs`), and freminal's bash, zsh and fish scripts do not send it.

**Do not test `end_row: None` to find a running command.** An idle prompt has an open block with no end row
too. The test is `CommandBlock::is_open()` and `CommandBlock::executed()`.

**Approach:** send `cmdline_url` from all three scripts, with a new version marker; parse it under a named
length cap, drop control characters, and never log it; keep it on the command block, which the snapshot
already shares; and show it in the bar while the command runs. Read kitty's shell-integration page first
for the encoding and for `cmdline`. **Decide:** whether it goes before or after a title a program set, and
whether it needs an option, as a command line can hold a secret that the bar would keep on screen after it
has scrolled away.
**Trigger:** a request for it, or the maintainer's validation of Task 96. **Scope:** Medium (parser,
snapshot benchmark, three shell scripts, bar, docs, changelog, fuzz seeds).

---

### B.142 — Rearrange Panes by Dragging Them With the Mouse

**Severity: Low** | **Reference: issue #750 (second idea), `R265.2`, Task 96. From reading the code, not run**

Issue #750 asked for two ways to rearrange a tab's panes: more keyboard shortcuts, and dragging a pane with the
mouse. Task 265 built the keyboard half and `R265.2` deferred the mouse half to "a separate entry, triggered by
Task 96" — this is that entry, written after Task 96 shipped the pane title bar.

**It adds convenience, not reach.** A model of the split tree searched every arrangement of two, three and four
named panes: the four moves plus Stack Pane with Neighbor reach all 4, all 36 and all 528 of them (Task 265
recon). So nothing is unreachable from the keyboard, and a drag would be a faster way to do what can already be
done — which is why it is Low and why the keyboard half shipped alone.

**What it would need, and the hazards already known:**

- **A grab handle.** The pane title bar is the obvious one, and it is deliberately read-only today except that a
  click focuses its pane (`R96.4`). A bar that is both a click target and a drag source needs the press
  disambiguated, and `never` is a supported value of the title-bar option (`R96.1`), so a tab with no bars needs
  either another handle or no drag at all.
- **Drop targets and their feedback.** A drag has to say where the pane will land — swap with the pane under the
  pointer, or take a side of it and make a split. The keyboard moves answer this with geometry one level deep
  (`R265.6`); a pointer can name a half or a quarter of a pane instead, which is a different model, not the same
  one with a mouse.
- **Two live defects in the drag machinery.** B.123 (a divider drag can stop when a program exits, because drag
  sensors are numbered by position) and B.138 (one press both resizes a pane and acts on the command gutter) are
  both in the code a pane drag would build on. Fixing or accounting for them comes first.
- **Sizes.** `R265.7` keeps sizes with the slot so a move back is an exact undo, and `R265.8` makes a new split
  even. A drag should follow both, so that dragging a pane out and back leaves the tab as it was.

**Decide:** whether a drag swaps or splits, and whether a pane can be dragged to another tab or window, which is
a larger question that meets B.63 (move tabs and tab groups between windows).
**Trigger:** a request for it, or the maintainer's validation of Tasks 96 and 265. **Scope:** Medium (hit
testing, drag state, drop feedback, damage, tests from synthetic pointer events, docs, changelog).

---

### B.143 — Clippy Does Not Run for a `Cargo.toml` or Toolchain-Only Commit

**Severity: Low** | **Reference: the pre-commit audit, 2026-12-31. Measured from the evaluated hook config**

The `cargo-clippy` hook is gated to `\.rs$`, so a commit that changes only `Cargo.toml`,
`clippy.toml` or `rust-toolchain.toml` runs no clippy at all — although lint levels live in exactly
those files, and the workspace lints in the root `Cargo.toml` are what every crate inherits. A commit
raising a lint to `deny` therefore passes its own hooks and fails later.

**Why it is low:** CI runs clippy over everything, so nothing reaches `main` unlinted; the cost is a
surprise after the commit rather than a defect in the product.

**Approach:** extend the hook's `files` to include those three paths — the merge form is
`cargo-clippy // { files = "(\\.rs|^Cargo\\.toml$|^clippy\\.toml$|^rust-toolchain\\.toml$)$"; }`.
Note this widens rather than narrows, so nothing can slip past that does not already.
**Trigger:** the next time a lint-level change surprises someone. **Scope:** Small.

---

### B.144 — No Hook Lints the Fuzz Crate

**Severity: Low** | **Reference: the pre-commit audit, 2026-12-31. Measured**

`fuzz/` holds 62 Rust files, and editing one triggers `cargo-fmt`, `cargo-clippy` and `xtask-check`
— **none of which lint it**, because `fuzz/` is a separate workspace. So the hooks pay full price for
a fuzz-only change and check none of it. CI's `fuzz-replay` builds the targets, which is the only
reason this is not worse.

**Approach:** either lint `fuzz/` explicitly (a hook that runs clippy with its own manifest) or
exclude `fuzz/` from the three cargo hooks so the cost matches the coverage. **Do not simply
exclude it** without deciding where its linting then happens — the first option is the better one if
fuzz code is worth linting at all, and it is: `freminal-fuzz-coverage` treats the targets as real
code.
**Trigger:** the next change to a fuzz target. **Scope:** Small.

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

### B.138 — One Press Both Resizes a Pane and Acts on the Command Gutter

**Severity: Low** | **Reference: Task 96, `R96.27`. Older than Task 96. Measured in a real egui context**

A press in a pane's command gutter within 3 points of a divider's centre goes to both: the divider starts a
resize, and the gutter acts on the press too. The gutter reads the raw press by position
(`freminal/src/gui/terminal/widget.rs`) and does not ask whether a divider has it. It happens beside a vertical
divider and below a horizontal one.

**The family:** a divider and another interactive element overlap, and each decides on its own who has the
press. There are two known cases, and they differ in how they go wrong:

- **The gutter:** both act, within the divider's own sensor. egui's extra reach plays no part, because the
  gutter senses clicks.
- **A pane title bar, before `96.C8`:** the divider alone acted, over 7.5 points of the bar, because egui widens
  a sensor by 5 points where nothing else senses a press.

A new element beside a divider should be checked for both.

**Approach:** the gutter ignores a press inside a divider's sensor. Verify with presses at literal distances
from both kinds of divider. **Trigger:** the next change to the gutter's press handling, or a report.
**Scope:** Small.

---

### B.139 — The Keypad Does Nothing in Lists and Text Fields

**Severity: Medium** | **Reference: Task 267, `R267.7`; from reading, not tested**

Keypad keys appear to do nothing in the search bar, a tab's name and the Save Layout prompt. If so, a user with a keypad
cannot type a digit with it into any text field freminal has, and keypad Enter neither confirms a dialog nor chooses a list
entry. That is a fault of daily use, not an edge case.

**Why, by reading:** the windowing layer takes every keypad digit, operator and Enter before egui sees it (`is_blocked_key`,
`freminal-windowing/src/event_loop.rs`), because egui cannot tell them from the main-row keys and a program in the terminal
must be able to. They wait in a queue that only the terminal reads, and while something else has the keyboard the queue is
emptied and dropped.

**First: reproduce it** in those three places. **Approach, not ruled:** while something other than the terminal has the
keyboard, give its keypad text and Enter to egui. The rules of Task 266 must hold: nothing of it reaches the shell, and a
key held as the surface closes stays quiet.
**Trigger:** none needed; schedule it. **Scope:** Small to Medium.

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

### B.134 — Two Long Tests Have Thin Headroom Under Their Time Limit

**Severity: Low** | **Reference: Task 267. Not a flaky test and not a fault in the test**

`instances_sample_their_own_glyph_from_a_small_gpu_atlas` (`freminal/src/gui/terminal/widget/atlas_gpu_texture_tests.rs`)
was killed once at nextest's 120-second limit. **The cause was load from other lanes:** five were building on one machine,
with a load average of 129 on 32 cores, and every long test in that run took about four times its usual time.

**Measured:** 38 seconds run by itself, with other lanes still building (load average 67 afterwards), and 29 seconds
inside a full suite run earlier that day. Later runs under lighter load took 20 to 22 seconds. The headroom is three times or more, enough on a machine that is not
overloaded.

**A second test, the same cause** (Task 284, 2026-12-31): `a_prompt_over_a_focused_menu_entry_leaves_it_alone`
(`freminal/src/gui/live_window.rs`) was killed once in a full run while the load average went from 40 to 133. It runs a
fixed matrix of cases one after another, about 25 seconds of CPU time, and nothing in it waits on a clock. Run with its 39 neighbours
at a load of about 50 it took 21, 21 and 26 seconds, and the next full suite passed. To win the time back, split the matrix
into several tests.

**Both seen again on 2026-12-31 (Task 82),** in a full suite run beside a fuzz replay at a load average of 158. By themselves
they use 22 and 16 seconds of processor time. The whole suite passed when it was run alone at a load of 72 to 86. Task 262
has since split the second test into six (`262.C2`, PR #797).

**What to keep from it:** these are the first tests to be killed when a machine is overloaded, so look at the load before
looking at the test. If it is killed at low load, that is a new finding, and is root-caused then.

**Approach, only if the time is wanted back:** it runs 24 cases, eight seeds in three atlas sizes. **Not** a longer limit
and not a retry. `.config/nextest.toml` says the slowest test takes about 2 seconds; several take 10 to 30, so correct
that comment.
**Trigger:** the next change to these tests or the nextest settings. **Scope:** Small.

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

### B.126 — The Palette's Tests Cannot See a Wiring Mistake in `App::update`

**Severity: Medium** | **Reference: Task 83, whole-branch review; the test harness is new in Task 83**

The test harness in `live_window.rs` (`Live`) draws a window frame by frame, terminals included, but it **copies the
order of `App::update` by hand** instead of running it. Every test there inherits that. They exercise the real
functions, joined up by the harness and not by the app.

**A green run there means** that the palette, the lists, the dialogs and the terminals behave when called in the right
order with the right values. **It does not mean the app calls them so.** These faults in `App::update` pass every one of
those tests:

- a sample taken too late (an overlay cover, or which overlays were open as the frame began, read after one has drawn);
- a surface drawn in another place in the order, or not drawn;
- a wrong or stale value passed to `keyboard_owner`, `hold_terminals` or the terminal widget;
- a queued or deferred action applied at another point in the frame, or never.

It also has no pane-border sensors, and drops the answers of the consent prompts. The order had already drifted once: the harness drew command history before the terminal, the reverse of the
app. It was found by reading; no test noticed.

The harness in `window_overlay.rs` sees less still: it draws no terminal, so a green run there says who has the
keyboard, never what reaches the shell.

**The gap is not only the palette's.** `cargo xtask coverage` on 2026-12-30 found 1,396 measured lines in `App::update`
and none run by any test, so what the app passes to the hover-focus check, for one, is untested too. Measured lines are
those the coverage tool counts; comments, blank lines and some others are not among them, so the function is longer.

**Approach:** move the part of `App::update` between the start-of-frame samples and the drawing of the panes into a
function that needs neither a GL context nor a window handle, and have the app and both harnesses call it. Proof that it
worked: move one sample below the draws in that function, and a palette test fails.
**Trigger:** the next change to what is drawn, or who has the keyboard, in `App::update`. **Scope:** Medium.

---

### B.122 — Why the Full Repaint After a Pane Move Is Not Worth Bounding

**Severity: Low (cost only; what is drawn is right)** | **Reference: Task 265 (265.6); older than Task 265. From
reading the code, not from measurement**

**The cost.** A key press that moves a pane costs one full present for the change of layout, and nothing on the
next frame, which a test pins. Bounding that signal alone would save little: a pane whose grid changed reports
`PaneFrameDamage::Full` (`dims_changed`), and one such pane makes the whole window `Full` in
`decide_frame_damage`. The moved pane really does have to be drawn again in full.

**The only real saving is the panes that did not move, and the bars.** It shrinks as the split that holds the
move grows. When the move spans the whole tab, as it always does with two panes, only the bars are left.

**Why the layout signal is `Full`.** `ChromeDamage` has two values, `Changed` and `Unchanged`, and the pane
layout is one of its inputs. `FrameDamage` does have `None` and `Partial`, but any chrome change overrides them
(`compose_with_chrome_damage`).

**All three of these are needed before a move that resizes a pane saves anything:**

1. Split `pane_layout_changed` in two. It also fires when the menu bar or the tab bar moves, which is GLOBAL.
2. Give `ChromeDamage` a value that carries rectangles, united with the panes' own. Any other signal on the same
   frame still has to force `Full`.
3. Have a resized pane report its own rectangle instead of `Full`.

**The bound is known; the plumbing is the hard part.** It is the smallest split that contains everything that
moved, with the borders around it, because the active-pane highlight is drawn there. The change is
BOUNDABLE-WITH-WORK, none of the eight global categories in the `freminal-damage-model` skill. That judgement is
older than this entry: the comment on `ChromeLayoutSample` in `chrome_damage.rs` makes it for a moved divider,
for the same reason.

**First step: a measurement, not an implementation.** A change of layout that repeats on many frames, such as
dragging a divider, is the one to measure. If a bound is built, `the_frame_after_a_move_is_presented_in_full_once`
may change: its `Full` records today's behaviour. That the move reaches the screen, and that the next frame does
not repeat it, must stay.
**Trigger:** a measurement that shows a repeating layout change costs too much. **Scope:** Medium.

---

### B.123 — A Divider Drag Can Stop When a Program Exits, Because Drag Sensors Are Numbered by Position

**Severity: Low (rare; releasing and pressing again recovers)** | **Reference: Task 265 (`265.C10`, `R265.32`);
the numbering is older than Task 265. From reading the code, not tried**

**Identity versus position, one level down.** Task 265 made a drag name its split by the panes on each side
(`R265.23`, `SplitMembers`), so an exiting program no longer confuses which split is resized. The invisible drag
sensors are still numbered by their place in the list of dividers (`pane_border_sensor` with `border_idx`, in
`app_impl.rs`), and egui knows a drag by that number. This was left out on purpose, not missed: it is the same on
older versions, and it fails safe.

**What happens.** When a program exits during a drag and takes a divider earlier in the list with it, the later
ones move up one number. If the dragged divider was the last, its number is gone and it stops moving. egui keeps the
drag alive all the same, so it resumes if a sensor with that number comes back before the release. If the dragged
divider was not the last, its number now belongs to the next one, and the drag goes on. Either way the wrong
split is never resized, because the split is looked up by its panes; the pointer may show the other divider's
arrow.

**Related, both older than Task 265:**

- A drag keeps the size its split had when it began (`parent_extent`). If an exit makes the split larger, the
  divider no longer keeps pace with the pointer until the next drag.
- Escape ends a drag while the button is still down, because egui reports `drag_stopped` for it. The pane under
  the pointer is then focused, as on a release, and the held button is no longer kept from the terminals.

**Approach:** give each sensor an id that stays with its split while panes exit. The first pane of each side is
not enough, since it changes when that pane exits; the dragged divider can keep the id it started with, found
through `SplitMembers`. Read the size from the current layout at each step. Tests: with real egui frames, close
the pane that owns an earlier divider while the last one is dragged.
**Trigger:** the next work on pane dividers. **Scope:** Small.

---

### B.125 — Every Divider Is Named on Every Frame, Though Only a Drag's Start Needs It

**Severity: Low (cost only)** | **Reference: Task 265 (265.2, `R265.23`, `R265.34`)**

**What the code does.** `PaneNode::split_borders` names each divider's split by the first pane of each side
(`SplitId`), and so walks down both sides of every split. A frame with several panes and none zoomed calls it
once to draw the dividers and, unless something holds the terminals back, once more for the drag sensors. The
name is read in one place: when a drag starts, to collect the panes of each side (`PaneTree::split_members`).
Before Task 265 one side was named, for the same purpose.

**Measured cost.** Callgrind, `280ae43a` against `a0d66c7d`: freminal's own code runs 13 more instructions per
call with 2 panes, 48 with 4, 127 with 8 and 294 with 16, whichever pane is active. For the whole call that is
+5.7% with 4 panes and up to +9.9% with 16, over the +5% at which a change is fixed or escalated. The full
table was in Task 265's plan, now in git history.

**Approach:** leave the names out of `SplitBorder`, and find the dragged split when the drag starts, by its place
in that frame's list of dividers. That should cost less than before Task 265, since neither side would be walked.

**Why it was not done at the end of Task 265:** together with B.123 it is one design, not two. Both decide how a
divider is known, and when: B.123 asks for a sensor id that stays with its split while panes exit, and that may
need a name on every frame, which is what this entry removes. A place in the list is safe only within the frame
that made it. A drag already remembers its panes and its split's size from its start, and the size is one of
B.123's faults, so nothing more should be remembered there without answering B.123.
**Trigger:** B.123, or the next work on pane dividers. **Scope:** Small, together with B.123.

---

### B.59 — Notification Backend Errors Logged by Kind

**Severity: Low** | **Reference: Task 241 (cleanup entry 241.C3)**

Promoted to Task 245 (2026-12-23), complete in v0.13.4. See `DESIGN_DECISIONS.md`, "Notification
Errors Are Logged by Kind", for the rulings (R245.1–R245.3).

---

### B.48 — Program-Status Notifications: Click to Focus and Withdrawal

**Severity: Low** | **Reference: Task 201 (rulings R201.9, R201.10)**

A program-status notification (OSC 7501 `blocked`, `done` or `error`) is a plain notification:
freminal keeps no handle to it. So clicking the desktop notification or the toast does nothing,
and a notification stays up after its record has cleared or the user has looked at the pane.
Only OSC 99 notifications are tracked today (the OSC 99 registry, with activation on the
Linux/BSD D-Bus leg).

**Approach:** track program-status notifications per pane and record `id`, as the OSC 99
registry does. A click focuses the window, tab and pane. The notification is withdrawn when the
record leaves the state that raised it, or when the user acknowledges it under R186.3's model,
on every platform whose backend can close a notification. Toasts gain the same click and
withdrawal. With more than one window open, "In tab N, pane M" does not say which window, and
the toast stack is shared by every window. The tracked notification should name the window, and
its toast should show in it (cleanup entry 201.C11). Confirming delivery before the
watch records a notification as fired (`last_fire`) was declined in Task 201 (201.C24) and is
revisited with this registry, which is the first thing able to report delivery. **Trigger:** a user asking to jump to the
waiting program, or the next notification task. **Scope:** Medium (the notification backends'
close and activation paths, a registry in the GUI, tests per backend).

---

### B.49 — Program Text Shown Outside the Grid: Combining Marks and Layout

**Severity: Low** | **Reference: Task 201 (cleanup entry 201.C7)**

Program-status `title` and `msg` text is sanitised before freminal shows it in the tab tooltip
or a notification: control, format and invisible characters are removed. But a grapheme can
still carry a long stack of combining marks, which draws over the lines around it. And a
200-character message can wrap so that its end looks like the notification's own
`In tab N, pane M` line.

**Approach:** cap combining marks per grapheme in `sanitize_for_display`, for the tooltip and for
notifications. Ask the maintainer whether the location line should come first in the body,
since R201.7 ruled it last. **Trigger:** a report of a misleading or garbled program-status
notification, or B.48. **Scope:** Small (the sanitiser, its tests and the notice body).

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

### B.63 — Move Tabs and Tab Groups Between Windows

**Severity: Low** | **Reference: Task 180 (ruling R180.10)**

Tabs and tab groups belong to one window. Freminal has no way to move a tab, or a whole group,
to another window or out into a new one; browsers offer both, from a tab's or group's menu and by
dragging out of the strip. Task 180 ruled groups per window and left this out.

**Approach:** a "Move Tab to Window" / "Move Group to Window" menu entry (and a "New Window"
target) that hands the `Tab` values `TabManager::close_tab` already returns to the target
window's manager, with the group recreated there under the same name and colour. The panes'
PTY threads and snapshot handles move with their `Tab`; hidden-tab sizing and the window's chrome
samples must pick them up on the target's next frame. Dragging a tab out of the strip is a second
step: it needs a cross-window drag the windowing layer does not offer today. **Trigger:** a user
request, or multi-window work that already touches tab ownership. **Scope:** Medium (the menu
path); Large with drag-out.

---

### B.56 — Double-Click Word Class

**Status: Promoted to Task 244 (2026-12-23), complete in v0.13.4.** See `DESIGN_DECISIONS.md`,
"Selection Units: Logical Lines and Word Characters", for the
rulings (kitty's model: Unicode letters and numbers plus `[selection] word_characters` and
`word_characters_forward`). One correction to what this entry said: kitty's code does keep
`https://` together, because it counts a `:` followed by `//` as a word character (R244.3).

---

### A.2 — Split Panes

**Status: Subsumed by Task 58 (Built-in Multiplexer) in v0.5.0.**

Task 58 (see `DESIGN_DECISIONS.md`, "Built-in Multiplexer / PaneTree") implements built-in terminal multiplexing with a binary pane
tree, directional navigation, resize, zoom, and all the functionality described below. See
Task 58 for the full design.

<!-- markdownlint-disable MD033 -->

<details>
<summary>Original description (for reference)</summary>

Severity: Medium. No horizontal or vertical split pane support. Users who want side-by-side terminals must use
OS window tiling or tmux.

Less critical than tabs because tmux/zellij are common workarounds, but expected by users coming
from iTerm2, WezTerm, or Windows Terminal.

**Scope:** Large. Requires:

- Pane layout engine (tree of horizontal/vertical splits)
- Per-pane PTY ownership
- Focus tracking across panes
- Keyboard shortcuts for split/navigate/resize
- Pane border rendering

**Primary files:** `freminal/src/gui/mod.rs`, new `freminal/src/gui/panes.rs`

</details>

<!-- markdownlint-enable MD033 -->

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

### B.98 — Local Gates Miss What CI Builds

**Severity: Low** | **Reference: Task 81 (cleanup entry 81.C24)**

Four gaps. The first three were found when every platform failed on a pull request whose branch had passed
every check on the list:

- **Nothing builds the merge result.** CI builds the branch merged with `main`. A method removed on one side
  and called on the other merges without a conflict and does not compile.
- **`cargo xtask check-msrv` does not check the minimum version locally.** It runs whichever compiler is on
  the path: 1.101.0 in the dev shell, not 1.96.0. It passes there whatever the code needs.
- **`cargo xtask check-macos` leaves out `freminal` and `freminal-notify`**, since one build script needs
  Apple's headers. A stand-in C compiler that writes empty files is enough to lint both from Linux.
- **A merge can compile and still fail lint.** Two branches each added lines to one function, and together
  they passed the 100-line limit. `cargo check` on the merge result passes there, so checking it is not
  enough.

**Approach:** an `xtask` command that writes out the merge of `HEAD` and `origin/main` (`git merge-tree
--write-tree`, `git archive`) and runs `cargo xtask lint` and the fuzz crate's clippy on it, added
to the list of checks before a pull request in `agents.md`; a 1.96.0 toolchain in the dev shell
that `check-msrv` selects, and a failure when the compiler is not the declared version; the stand-in
compiler for `check-macos`. **Trigger:** the next change to `xtask` or the dev shell. **Scope:** Small.

---

### B.99 — Two Branches Can Give Different Entries the Same Number

**Severity: Low** | **Reference: Task 81 (`R81.44`, `R81.45`)**

Entries here are numbered by hand on each branch. Two branches that take the same number merge without a
conflict, and one identifier then names two entries. Tasks 81 and 265 both took B.92; it was found by reading
all the branches. **This entry collided too, while it was being written:** it and the one above were numbered
B.98 and B.97, and Task 78 took B.97 on its own branch at about the same time.

**Approach:** a check that no `### B.N` or `### C.N` heading in this file repeats. Run by CI, which builds the
merge result, it catches a collision with anything already on `main`. Two open branches still collide unseen
until the first one merges. **Trigger:** the next collision, or work on the documentation checks. **Scope:**
Small.

---

### B.100 — Narrowing a Pane Loses Text, and a Minimum Width Cannot Fix It

**Severity: Medium** | **Reference: Task 81 (cleanup entry 81.C26)**

**History.** A narrow pane wraps each long line into many rows, and every row counts against the scrollback limit. Rows
over the limit are dropped, oldest first, and widening the pane does not bring them back. Measured with 5,000
lines of 44 characters and the default limit of 10,000 rows, taken from 80 columns to a narrow width and back:

| Narrow width | Lines left of 5,000 |
| ------------ | ------------------- |
| 1 column     | 228                 |
| 2 columns    | 456                 |
| 10 columns   | 2,005               |

**Enlarged text.** A text sizing block (OSC 66) that is wider than the pane is blanked in the reflow. A
character at three times the size is lost at 2 columns and survives at 3 (reproduced).

**Why a bigger minimum is not the fix.** Resizes now stop at 2 columns, enough for an ordinary wide character
and no more. The history loss follows from the row count at any width. A block can be up to 49 columns wide
(scale 7, width 7), so a minimum that kept every block would be wider than many real panes. The fix has to be
to stop dropping text.
Nested splits can leave a pane this narrow in a window of ordinary size (shown by a test of the layout code).

**Approach, undecided:** count whole lines and not rows against the limit, or put off dropping rows after a
narrowing until new output arrives. Both raise the memory a narrow pane may hold, so either needs a bound.
Keep a block that does not fit in the stored row and leave it undrawn, rather than blank it.
**Trigger:** a report of history lost after a resize, or the next change to the scrollback limit or to
reflow (B.10). **Scope:** Medium.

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

**The change:** in `fuzz/nightly-plan.txt`, set `multicell_ops` to 4, and remove the two notes marked TEMPORARY. The total then returns from 97
to 93 minutes. **Scope:** Small.

---

### B.124 — Each Preset in the Settings List Is Its Own Tab Stop

**Status: closed by Task 262 (v0.14.0, subtask 262.5).** The list is one Tab stop, and moving in it with the arrow
keys also selects (`R262.3`). The shared code is now in `one_stop_list.rs`.

**Severity: Low** | **Reference: Task 79 (`R79.18`), found by reading**

The Presets tab draws its list with one `selectable_label` per preset (`show_list` in `settings_presets.rs`),
so passing the list by keyboard takes one Tab press for each, and egui's arrow keys can run off its end to
another control.

**This is mild.** The list holds only the presets the user made. The Theme tab had the same fault with 27
built-in themes in each of two lists, about 55 presses, which is why it was fixed there and recorded here.

**Approach:** a conversion, not new capability. Task 79 built it for the Theme tab: `item_row_with_stop` in
`chrome_paint/row.rs`, and `one_stop_list` and `keys_in_lists` in `settings_theme.rs`, which make a list one
Tab stop with the arrow keys moving inside it and know nothing about themes. Move them somewhere both tabs can
use them, and convert `show_list` from `selectable_label`. Decide whether moving also selects, since selecting a preset here only shows it.
**Trigger:** the next work on that list. Task 262 may take it if it rewrites the list anyway.
**Scope:** Small.

---

### B.147 — A Configured Shortcut Adds to the Default Instead of Replacing It

**Status: closed by Task 281 (v0.14.0, PR #800).** Found as `82.C5`. What a configured shortcut does now is in
`DESIGN_DECISIONS.md`, "A Configured Shortcut Replaces the Default".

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

### B.153 — The Toast for a Write to PRIMARY Says "Clipboard"

**Severity: Low** | **Reference: Task 292, `292.C1`, `R292.6`, 2027-01-01**

A program can write PRIMARY with OSC 52 (`p`) as well as the clipboard (`c`). Both show "Clipboard updated" and "An
application copied N bytes to the clipboard.", which is wrong for PRIMARY alone.

**Decided for now (`R292.6`):** the wording stays. Naming the selection makes the two texts differ, so an application that
writes both for one copy would show two toasts where it now shows one. The maintainer chose one toast, knowing that on Linux
a user is not told that their primary selection was written too. **Proposed text:** "Primary selection updated" and "An application copied N bytes to
the primary selection." **Where:** `Osc52ToastEvent::Wrote` and `osc52_toast_text`. **Verification:** a test of the text for
each selection, and the end-to-end test of three writes for one copy. **Trigger:** the next change to the OSC 52 toasts, above
all one that could name both selections in a single toast. **Scope:** Small.

---

### B.152 — A Steady or Hidden Cursor Is Still Presented as if It Blinked

**Severity: Low** | **Reference: Task 262, `262.C8`, 2027-01-01. Measured**

In the focused pane, `effective_cursor_blink_phase` lets the blink phase run whatever the cursor's style, and also when
the cursor is hidden. Each flip, twice a second, counts as a change of the cursor, so its cell is reported as damage.

**It does not wake an idle window.** The scheduler decides separately and correctly (`cursor_blink_wants_repaint`). In 10
simulated seconds of an idle window, a blinking cursor drew 20 frames; a steady one, and a hidden one of either style,
drew 1. The cost falls only on frames drawn for another reason: of 100 such frames in 10 seconds, about 20 presented one
cell where they would have presented nothing.
It can be more than one cell where another part of the window changed in the same frame: what is redrawn is one box round
all the damage, so a needless cell far from the real change enlarges it.

**Approach, not ruled:** hold the phase for a cursor that does not blink or is not shown, by the same test the scheduler
uses, so that the two cannot disagree. **Verification:** a focused pane with a steady cursor, and one with a hidden one,
present nothing across a blink boundary; a blinking one still does. **Trigger:** the next change to cursor damage.
**Scope:** Small.

### B.157 — With a Shader the Terminal Is Drawn 8 Points Too Far Up and Right

**Severity: Medium** | **Reference: Task 297, `297.C1`, 2027-01-01. Measured**

With any `[shader] path` set, even one that changes nothing, the whole terminal is 8 points too high and too far right, and
the last 8 points at the top and the right are cut off. Gutters, title bars and borders stay in place, so text no longer
lines up with them, and a click lands 8 points from what it points at. The last is read from the code, not tried.

**Cause, read from the code:** the shader's buffer is the size of the terminal area without the window's margin, but each
pane keeps the viewport egui gave it, which counts from the window's corner. The margin, 8 points, is added twice. A menu
bar or tab bar does not add to it, because OpenGL counts from the bottom, unless the tab bar is at the bottom.

**Approach, not ruled:** draw each pane at its place in the buffer, or make the buffer the size of the window.
**Verification:** pixels of a frame with a shader that changes nothing equal those of a frame with none, tab bar at the top
and at the bottom. **Trigger:** a v0.14.x patch, before Task 290 ships shaders and a
picker for them. **Scope:** Small.

### B.158 — A Translucent Pane With Its Own Background Is Blended Twice Under a Shader

**Severity: Low** | **Reference: Task 297, `297.C2`, 2027-01-01. Measured**

With a shader and a window opacity below 1.0, a pane whose background is not the window's (a preset, OSC 11) is more opaque
than asked: at 0.5 it is 0.75. The pane is drawn into the shader's buffer at its opacity, and that is blended over a fill
that is already at that opacity. Its margin has the right opacity, so the two differ. Without a shader both are right.

**Approach, not ruled:** under an active shader, clear the pane's rectangle to transparent in the window before the shader's
buffer is drawn there. **Verification:** pixels of the cells and the margin are equal at opacity 0.5 with a shader that
changes nothing. **Trigger:** the same v0.14.x patch as B.157, which
decides where that rectangle is. **Scope:** Small.

### B.159 — A Pane Opened From a Layout Has No Background Image

**Severity: Low** | **Reference: Task 297, `297.C3`, 2027-01-01. Measured**

With a background image configured, starting with `--layout` shows none, in any pane; starting without it does. The image
is given to the first pane of a window, to a pane made by a split, and to every pane when settings are applied. No other
place gives it. A new tab looks affected too; that was read, not tried.

**Approach:** give the image wherever a pane's render state is made, not at each place that opens one. **Verification:** a
test that every way of opening a pane leaves it with the configured image pending. **Trigger:** a v0.14.x patch. **Scope:** Small.

### B.160 — At Some Fractional Scales a Line of the Theme's Colour Shows Beside a Divider

**Severity: Low** | **Reference: Task 297, `297.C4`, 2027-01-01. Measured at scale 1.25**

Two panes with backgrounds of their own, split side by side at scale 1.25, have one pixel of the window's colour between the
divider and the right-hand pane. Each pane stops half a point short of the divider. That gap rounds to two or three pixels,
and the divider, 1.25 pixels wide, does not fill it. Scales 1 and 1.5 show none. By calculation 1.1, 1.2, 1.33 and 2.25 can.

**Approach, not ruled:** round the divider's width and place to whole pixels and give the panes the rest. **Verification:**
pixels of a split at scale 1.25, across four neighbouring divider positions. **Trigger:** a v0.14.x patch. **Scope:** Small.

---

### B.155 — The Settings Window Stays Stretched After a Resize While Unfocused

**Severity: Low** | **Reference: Task 294, `294.C2`, 2027-01-01**

In a tiling compositor, resizing the terminal window beside an unfocused Settings window resizes Settings too. It does not
redraw: its last frame is shown scaled to the new size. Seen under a headless sway, where it was still wrong 6 seconds
later. Whether focusing the window repairs it was not checked. Cosmetic.

---

### B.156 — `nix flake check` Cannot Pass

**Severity: Low** | **Reference: Task 280, `280.C2`, 2027-01-01**

The `pre-commit-check` output runs every hook inside the Nix sandbox, which has no network. The `cargo clippy` hook then
fails to fetch the crates.io index, after about 25 minutes of retries. No workflow runs `nix flake check`, and the hooks pass in the
dev shell, where CI runs them, so the cost is a command that looks useful and always fails.

**Approach, not ruled:** leave the cargo hooks out of the sandboxed check, or give it vendored crates as the package build
has. The check comes from the shared `pre-commit-checks` flake, so the first choice may belong there. **Verification:**
`nix flake check` exits 0. **Trigger:** the next change to the hook setup in `flake.nix`. **Scope:** Small.

---

### B.161 — Faint and Warning Text Is Illegible Outside the Settings Tabs

**Severity: Medium** | **Reference: Task 262, `262.C11`, 2027-01-01** | **Scheduled: v0.14.1**

Found by 262.6, by calculation.

- **Where:** egui's weak text is still used in the prompts, the welcome text, the pickers and the menus. The warning
  colour as text is used there and in Settings. Hints inside empty text boxes are weak too.
- **Also:** in the tab bar, the lock icon and the badge of a program that waits for the user have the warning colour. On
  a hovered tab that is 1.37 to 2.34:1 in the seven light themes.
- **Also:** every text in Settings when the config file cannot be changed, as with home-manager. Disabled controls are
  faded, and so are the labels and values beside them, which a user still wants to read: about 2:1 in light themes.
- **Impact:** weak text is under 4.5:1 in 15 of the 27 themes, 2.37 at worst. Warning text is 2.05 to 3.06:1 in seven
  light themes. Old, and in released versions.
- **Fix:** use `help_text`'s colour, given the ground it is on; choose a legible warning colour for text.
- **Verified by:** a contrast test over every theme for each surface.

---

### B.162 — Two Footer Buttons of Settings Overlap in a Very Narrow Window

**Severity: Low** | **Reference: Task 262, `262.C12`, 2027-01-01** | **Scheduled: v0.14.1 if there is room**

Found by 262.6: in Retro at 300 points
"Reset to Defaults" and "Cancel" are painted over each other. At 400 they are not. Old.

- **Impact:** cosmetic, in a window no one has reason to make. The window has no minimum size.
- **Fix:** a minimum size, or a footer that wraps.
- **Verified by:** the overlap test of 262.6 at 300 points.

---

### B.163 — A Saved Layout's Long Description Hides Its Delete Button

**Severity: Low** | **Reference: Task 262, `262.C13`, 2027-01-01** | **Scheduled: v0.14.1 if there is room**

Found by the review of 262.6: on the Startup
tab, in Retro at 600 points, the button is pushed out of sight to the right. Old.

- **Impact:** the tab has to be scrolled sideways to delete that layout.
- **Fix:** lay the button out first, from the right, and the name and description in the room it leaves, cut with an
  ellipsis (`show_layout_library_group`). Tried here and it works; taken out again, because this task did not cause it.
- **Verified by:** a test that name, description and button are all in sight and apart, in both profiles at 600 points.

---

### B.164 — What a Cut Label's Tooltip Costs Is Set by Text the Terminal Does Not Control

**Severity: Low** | **Reference: Task 262, `262.C14`, 2027-01-01** | **Scheduled: v0.14.1**

Found by the review of
262.3. Old: a cut command in the history had the same tooltip before. Apply `freminal-trust-boundary`.

- **The fault:** the row and its tooltip each lay out the whole entry, however long that is: work in proportion to input
  that something else chose. An entry comes from two places a program in the terminal can reach:
  - a history file. A program can name one (OSC 1338), and up to 8 MiB is read. No entry in it has a limit of its own, so
    one entry can be nearly all of that;
  - the command line read from the screen when shell integration reports that a command ended. That is at most 256 KiB.

  Both limits protect memory. Neither was chosen for what it costs to draw.
- **Impact, measured in a release build:** the GUI thread stalls once, not on every frame, because egui keeps a text it
  has laid out while it is in use. For an entry of 1 MB the row takes 70 ms when the list first shows it, and the tooltip
  115 and then 37 ms in the two frames it opens in. Later frames take 0.2 ms. For 50 KB it is 4 ms each. Pointing away
  and back, or opening the list again, stalls it again. By calculation, a file of 8 MiB in long entries would hold
  the window up for about half a second each time the list opens. The tooltip is also taller than the window, at 60
  lines already, and its end cannot be seen.
- **Fix:** a named cap on the text a tooltip is given, applied before it is laid out, in `item_row` and `label_within`,
  with "…" where it was cut. The same cap on the row's own label, which shows far less than it lays out. What is chosen
  and sent to the shell stays whole.
- **Verified by:** tests at the cap and one past it; and a test that counts the characters laid out for a 1 MB entry,
  not the time, for the row and for its tooltip.

---

### B.165 — In Retro a Text Field Grows by a Point When It Takes the Focus

**Severity: Low** | **Reference: Task 262, `262.C15`, 2027-01-01** | **Scheduled: v0.14.1**

Measured for 262.7: 22.125 points tall
at rest and 23.125 focused, so what is below it moves. Old.

- **Cause:** egui keeps the border's width as a whole number of points in its padding. Retro's border is 1.5 points and
  the focused one is 1. Modern's are both 1, and it does not move.
- **Fix:** give the focused border the profile's width.
- **Verified by:** a test that a field is as tall focused as at rest, in both profiles.

---

### B.166 — Text in the Settings Window Is Hard to Read When the Background Is See-Through

**Severity: Medium** | **Reference: Task 262, `262.C16`, 2027-01-01** | **Scheduled: v0.14.1**

Found by the close-out
review. Old: the code is the same in v0.13.4.

- **Cause:** the window is cleared to a fixed dark grey (`clear_color`), and its panel is painted over that with the
  terminal's `background_opacity`. In a light theme the ground gets darker, and the dark text with it is lost.
- **Impact:** worked out, not seen on a screen: at an opacity of 0.5 ordinary labels are between 1.80 and 3.88:1 in the
  light themes, and at 0 as low as 1.09:1. Help text in `one-light` is 5.16:1 opaque, 3.56 at 0.8 and 1.59 at 0.5.
- **Fix:** paint that window's panel with the opaque colour (`window_fill`): the desktop does not show through it anyway.
- **Verified by:** the contrast test of the Settings tabs, run at several opacities, over the colour the window is
  cleared to.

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

### B.167 — A Link's Tooltip Shows the Whole Address

**Severity: Low** | **Reference: Task 268, `268.C3`, 2026-12-30** | **Scheduled: v0.14.1**

Confirmed in the code. Hovering a link, detected or declared, shows its address in a tooltip that lays out all of it. The
8,192-byte limit on addresses (`MAX_URL_BYTES`) bounds the cost: before it, a 410 KB address took 71 to 86 ms to lay out.
What is left is a tooltip of up to 8 KB that can fill the window.

**Where:** the tooltip with the id `freminal_url_hover_tooltip` in `freminal/src/gui/terminal/widget.rs`.
**Approach:** shorten only the text shown, with a visible ellipsis, never the address that opens. Keep the host in view, since
that is what a user checks. **Verification:** a test that a long address is shown shortened and opened whole.
**Scope:** Small.

---

### B.168 — A Wrapped URL Cut Off by the Window's Bottom Edge Links to a Shorter Address

**Severity: Medium** | **Reference: Task 268, `268.C4`, 2026-12-30** | **Scheduled: v0.14.1**

**Found by reading only. Reproduce it before fixing it.** Older than Task 268.

URL detection joins the rows of a wrapped line, but sees only the rows in the window. When the view is scrolled back so that
the last rows of a URL are below the window, the part in view should be a link of its own, which opens the wrong address.
The address opened is the text in view. A URL over the 8,192-byte limit, which has no link at the bottom, can gain such a
link when scrolled back.

**Where:** `redetect_urls_for_group` in `freminal-buffer/src/buffer/flatten.rs`. **Approach:** give no link to a match that
reaches the window's end when the next row continues the line, or join the rows below. Hints mode already leaves such a
target out. **Verification:** a test that scrolls a wrapped URL partly out of view. **Scope:** Small; it changes when links
appear.

---

### B.169 — `CSI 3 J` Can Leave the Lower Rows of a Sized-Text Block on Screen

**Severity: Low (cosmetic)** | **Reference: Task 276, `276.C3`, ruling `R276.8`** | **Scheduled: v0.14.1**

**Ruled (maintainer, 2027-01-02): ED 3 erases the whole block.** When a block straddles the history and the screen, ED 3
drops its upper rows with the history and leaves the lower ones: at most six rows of text that cannot be copied, until they are
written over. Older than v0.14.0. No panic.

The ruling narrows an earlier one that listed ED 3 among the controls that do not erase blocks. Why is in
`DESIGN_DECISIONS.md`, "Erasing a Text-Sizing Block Erases It Whole, History Included".

**Approach:** erase a straddling block through the one path every other eraser uses (`blank_tall_block_from`) before the history
is dropped. **Verification:** a test with a straddling block; the fuzz oracle for straddlers (`straddling_tear.rs`) covers ED 3
as well; the `ED 3` entry under `docs/vt/` says what it does to blocks. **Scope:** Small.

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

### B.171 — The Nightly Fuzz Job's Build Time Is an Old Figure

**Severity: Low** | **Reference: Tasks 269 and 276, `269.C6` and 276.6** | **Scheduled: v0.14.1**

The time budget in `fuzz-nightly.yml` rests on builds of about 5 minutes, measured before some targets had counted builds of
their own, one of which links the GUI crate. The comment there says so. It has to be measured: take the figure from a nightly
run that has those targets, with `fuzz-report`, and compare it with the 50 minutes allowed for work around the fuzzing, and
with the time `consumer_work` spends loading its corpus. A run that starts late is scaled down; its log says by how much.

That same run is the first live check of the step that judges the night's own log (targets never fuzzed, lost coverage),
which was tested on made-up logs only. **Verification:** the run's log. **Scope:** Small.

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

### B.175 — A Menu Test Fails Sometimes on macOS

**Severity: Medium (it stops a release job)** | **Reference: the v0.14.0 tag's Deploy run, 2027-01-02** | **Scheduled: v0.14.1**

`covered_dialogs::a_key_that_answers_a_prompt_over_a_menu_leaves_the_menu` (`freminal/src/gui/live_window.rs`) failed in the
package build of the job "Nix cache / Push aarch64-darwin", in an assertion that checks its own setup. The nightly passed the
same job on the same test code, so the test is flaky. The package's tests run before the push, so the failure also kept
v0.14.0 for macOS out of the cache (C.7).

**The cause is not known.** The setup opens a menu with simulated clicks, then a prompt over it, and expects the menu to be open
still. The place to start is which setup assertion it was, and for which menu: the job's log has the message.
**Approach:** find the cause and fix that. Not a retry, a longer wait or an ignored test. **Verification:** the failure is
made to happen on demand first, and then no longer happens. **Scope:** Small to Medium.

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

## Category C — Remaining Master Plan Tasks

These are tracked in `Documents/MASTER_PLAN.md` and their respective plan documents. They are
not assigned to a version milestone.

---

### C.1 — Performance Plan Task 11: Dead Code Cleanup

**Status:** Largely completed during Task 8 (FairMutex elimination) and Task 31 (Dead Code
Audit). May need a final verification pass.

---

### C.2 — Task 18: Client-Side Update Mechanism

**Status:** Moved to v0.16.0 on 2026-12-21, as an enriched stub (`PLAN_VERSION_160.md`,
Task 18; detail in `PLAN_18_UPDATE_MECHANISM.md`). Task 19 has published the feed it reads.

---

### C.3 — Task 19: Website & Update Feed

**Status:** Complete (2026-12-17); no longer a backlog item. freminal.com is live and its
freminal-side phases shipped in v0.13.2.

---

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
`aarch64-darwin` job failed on a test (B.175), before the push. Until that job is run again for the tag, a Mac compiles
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

## Notes

- B.1 (Remote Mux) remains deferred — local muxing is Task 58 (v0.5.0); remote mux is Task 86.
- B.2 and B.3 shipped in v0.14.0. B.7 and B.8 are scheduled, as Tasks 86 (v0.15.0) and 88 (v0.16.0).
- B.9 (Logging Hygiene) was added 2026-05-17 from a `bugs.txt` audit item.
- A.2 (Split Panes) is subsumed by Task 58 (Built-in Multiplexer) in v0.5.0.
- Task 56 (Session Restore) is subsumed by Task 61 (Saved Layouts) in v0.7.0.
- Category C items remain tracked in `MASTER_PLAN.md`. C.2 and C.3 are kept only as pointers:
  Task 18 is now in v0.16.0 and Task 19 is complete.
