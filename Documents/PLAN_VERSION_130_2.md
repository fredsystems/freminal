# PLAN_VERSION_130_2.md — v0.13.2 "New Protocols: Small & Medium"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.2 tasks only.

**Status:** Planned.

New kitty protocols of small and medium size: the misc-protocol extensions, unscroll,
DECCARA, colour control and the colour stack, kitty shell-integration compatibility, and
multiple cursors. Every task is an enriched stub, decomposed at activation.

## Tasks

| #   | Task                                  | Milestone | Scope | Status  | Depends on               |
| --- | ------------------------------------- | --------- | ----- | ------- | ------------------------ |
| 103 | Multiple Cursors                      | v0.13.2   | L     | Planned | 127, 128, 131, 132, 141  |
| 141 | Misc Protocol Extensions              | v0.13.2   | M     | Planned | 128, 131                 |
| 142 | Unscroll (`CSI Ps + T`)               | v0.13.2   | M     | Planned | 128                      |
| 143 | DECCARA / DECSACE                     | v0.13.2   | M     | Planned | 128, 140                 |
| 144 | Color Control (OSC 21) & Colour Stack | v0.13.2   | L     | Planned | 128, 129, 130, 132       |
| 145 | Kitty Shell-Integration Compatibility | v0.13.2   | M     | Planned | 129; maintainer decision |
| 160 | Shared Main-Thread Clipboard          | v0.13.2   | M     | Planned | 156 (hybrid clipboard)   |
| 161 | PRIMARY Selection                     | v0.13.2   | M     | Planned | 160                      |
| 162 | Full-Redraw Shaping Cost              | v0.13.2   | M     | Planned | 156                      |
| 163 | Output-Flood CPU Against Peers        | v0.13.2   | M     | Planned | 156                      |
| 164 | System Fallback Coverage Index        | v0.13.2   | M     | Planned | None                     |

---

## Task 141 — Misc Protocol Extensions (stub, v0.13.2)

**Goal.** Implement every item on the misc-protocol page.

**Audit findings.** All of the following are missing:

- **Bare XTSAVE/XTRESTORE (`CSI ? s`/`CSI ? r`)**, plus the explicit `CSI ? Pm s/r` xterm
  form. Kitty's side-effect-free set: LNM, IRM, DECARM, 2004, 1004, 2031, 2048, 5522,
  DECCKM, DECTCEM, DECAWM, mouse tracking and encoding, DECSCNM. There is one global slot.
- **`CSI 22 J`** (move screen to scrollback, then ED 2; main screen with full margins only).
  `EraseDisplayMode` has no variant for it. **Task 103 needs it**, because ED 22 clears extra
  cursors.
- **Mouse-leave report.** `CSI < 288;x;y M` is sent when the encoding is SGR-pixel, on window
  leave and pane-to-pane transitions. Bit `1<<8 | MOTION` per kitty `mouse.c`; the docs'
  "eighth bit" wording is ambiguous.
- (SGR 221/222 belong to Task 140.)

**Seams.**

- Mode state is split three ways: `TerminalModes`, handler-owned modes and buffer-owned
  modes. XTSAVE must snapshot all three consistently.

**Open questions.**

- Whether mouse-leave also requires a tracking mode other than none (kitty doesn't check).
- How the explicit-list XTSAVE form handles DECOM and DECCOLM side effects.

## Task 142 — Unscroll `CSI Ps + T` (stub, v0.13.2)

**Goal.** Pull `Ps` lines back from scrollback into the top of the screen, filling with blank
lines when scrollback is empty or on the alternate screen.

**Seams.**

- `RowStore::pop` is documented as popping blank padding only.
- Stable-`RowNumber` anchors (selection, search, command blocks, placements) shift.
- Scrollback rows may be compressed.
- Cursor buffer-row accounting changes.
- `row_epochs` damage over the shifted rows.

**Open questions.** Behaviour with DECSTBM/DECLRMM margins: the spec is silent, and kitty's
behaviour looks like a quirk. This is a maintainer decision; do not guess terminal semantics.

## Task 143 — DECCARA / DECSACE (stub, v0.13.2)

**Goal.** Kitty's extended DECCARA.

- `CSI Pt;Pl;Pb;Pr;<SGR…> $ r` applies **any** SGR (colours, underline styles, colon forms) to
  a rectangle or stream extent.
- `CSI Ps * x` (DECSACE) selects the extent: 2 = rectangle, 0/1 = stream.
- DECOM-relative; visible screen only.
- Parameterless `CSI $ r` is a full-screen SGR reset (kitty).

**Seams.**

- A `Buffer` method taking a rectangle, an extent and a `FnMut(&mut FormatTag)`.
- `Cell::set_tag`.
- Reuse `apply_sgr` (`terminal_handler/sgr.rs:178`).
- Compact-row storage (Task 118).
- `row_epochs` bumps: region-bounded damage.
- Advertise DA1 feature 28 once implemented.

DECRARA is out of scope; kitty does not implement it.

## Task 144 — Color Control (OSC 21) & Colour Stack (stub, v0.13.2)

**Goal.** Full OSC 21 and the colour stack.

- **OSC 21 keys:** foreground, background, selection_background/foreground, cursor,
  cursor_text, visual_bell, transparent_background_colorN, and palette indices 0–255. Each
  supports `?` queries and the three-state set/empty/bare value. `unknown=` replies are
  unpadded base64.
- **Colour stack:** `CSI Ps # P` / `# Q` / `# R` (XTPUSHCOLORS/XTPOPCOLORS/XTREPORTCOLORS)
  and kitty's `OSC 30001`/`30101`. Depth 10, per window (not per screen). The reply is
  `CSI idx;count # Q`.
- **Saved state** covers dynamic colours, `cursor_text`, `visual_bell`, transparent-bg
  overrides and the 256-colour palette.
- **Owned here, not by Task 132 (maintainer decision 2026-10-11):** the `cursor_text` and
  `visual_bell` colours (fields, rendering and setters; their only setter is OSC 21; today
  `ThemePalette::cursor_text` has no reader and the bell colour is hard-coded) and kitty's
  `@alpha` colour suffix (meaningful only for `transparent_background_colorN`; the shared
  colour-spec parser rejects `@`).
- **Builds on Task 132:** add the new slots to `DynamicColorOverrides` /
  `DynamicColorSlot` and, where they are content colours, to `ResolvedColors`; parse OSC 21
  values with the shared `parse_color_spec` (which already accepts names, `rgbi:`,
  `oklch()` and `lab()`); push/pop must go through `ColorState`'s mutators so the resolved
  `Arc` and the GUI's damage trigger follow.

**Depends on.**

- Task 132: rendered dynamic colours and render-time palette lookup. Without them a pop does
  not recolour existing text.
- Task 128: `#` routing.

**Open questions.**

- `transparent_background_color1..7` (spec table) versus `1..8` (kitty code).
- Whether per-colour background opacity is in scope or split out.
- From Task 132 review R18: with `background_opacity` < 1, the OSC 11 base fill is drawn at
  that opacity over the theme panel fill, so a `(1 − opacity)` share of the theme background
  shows through. A replace blend for the fill would fix it but needs `blend_func` in the
  frozen GL facade; decide here alongside per-colour opacity.

**Absorbs 136 D4 follow-up (user ruling 2026-12-06).** Task 136.16 makes freminal follow
kitty's `background_opacity` rule: below full opacity only default-background cells are
translucent and every other background is opaque, with the base fill drawn only under
default-background cells and outside the grid. kitty's exception list,
`transparent_background_colors` (each colour translucent at its own `@alpha`, settable through
OSC 21 `transparent_background_colorN`), is added here, on top of 136.16's per-cell base fill.
Re-check the R18 note above against 136.16's per-cell fill before deciding on `blend_func`.

## Task 145 — Kitty Shell-Integration Compatibility (stub, v0.13.2; decision-gated)

**Goal.** Accept the shell-integration escape codes that kitty's own scripts, fish 3.8+ and
nushell emit.

**Audit findings.**

- **`kitty-shell-cwd://host/path` OSC 7 is rejected**, with a warn on every prompt
  (`shell_integration.rs:25`). Kitty accepts both schemes.
- **`OSC 133;k;…`** (bash-kitty integration, six per prompt) warns on every prompt.
- **Untagged OSC 133 A/C/D is dropped by design.** The same goes for `k=s` secondary
  prompts, `cmdline=`/`cmdline_url=`, `redraw=`, `special_key=` and `click_events=`. The
  `freminal=1; fid=` gate is recorded in `DESIGN_DECISIONS.md:837-848`.
- **Click-to-move-cursor-at-prompt is missing.**

**Gate.** Accepting untagged OSC 133 reverses a recorded design decision and rewrites tests
that pin the drop, so it needs maintainer approval before decomposition. The OSC 7 scheme fix
and the silent consumption of `133;k;…` are independent and decision-free; they may be pulled
forward into v0.13.0 as cleanup.

## Task 103 — Multiple Cursors (stub, v0.13.2; previous breakdown superseded)

**Goal.** Implement the multiple-cursors protocol: `CSI > SHAPE ; (TYPE:COORDS)* SP q`.

**Spec surface.**

- Shapes: 0 clear, 1 block, 2 beam, 3 underline, 29 follow-main.
- Coordinate types: 0 main, 2 `y:x` points, 4 `top:left:bottom:right` rectangles (no numbers
  means the full screen).
- Colours: 40 cursor, 30 text-under-cursor. Colour spaces: 0 unset, 1 special
  (reverse-video), 2 sRGB, 5 indexed.
- Queries and replies:
  - support: `CSI > SP q` → `CSI > 1;2;3;29;30;40;100;101 SP q`;
  - cursors: `CSI > 100 SP q`;
  - colours: `CSI > 101 SP q`.
- Extras share the main cursor's blink and opacity, are **not** hidden by DECTCEM (kitty
  0.49 fix), do not scroll, and clear on ED 2/3/22, reset and alternate-screen switch.
- Stable since the warning was removed on 2026-01-08.

**Corrections to the previous breakdown.**

- The `q` dispatch collision is handled by 126.3 and 128.
- **103.3 is much larger than "iterate in `build_cursor_verts_only`".** It needs:
  - a variable-length cursor region (**delivered by 127.3/127.4**);
  - a text-under-cursor colour capability in the foreground pass;
  - change detection: an extras epoch;
  - BOUNDABLE-NOW damage via `PaneDamageRect::from_cursor_cells`;
  - its own visibility, scroll and fold gating.
- No reusable `2:r:g:b`/`5:i` colour parser exists (Task 132).
- `CSI 22 J` is a prerequisite (Task 141).
- The state lives in a new handler module, not inline in `terminal_handler/mod.rs`.
- Indexed colours are resolved at snapshot-build time.
- Query-100 replies are emitted in row-major order, for determinism.

**Open questions.**

- Type-4 rect with 1–3 numbers: the spec says ignore; kitty treats it as the full screen.
- Colour component outside 0–255: clamp or reject (kitty masks).
- DECSTR clears extras (kitty does).
- Extras while scrolled back: hide, or draw at screen coordinates.
- Extras in inactive panes: follow Task 127's hollow rule, or hide.
- Resize: clip out-of-range extras.

## Task 160 — Shared main-thread clipboard (stub, v0.13.2)

**Goal.** Remove the clipboard's cross-thread wakeups on every Wayland compositor, GNOME
included. Added on 2026-12-08 (maintainer decision) from Task 156's P2 investigation (156.8),
which put the hybrid data-control clipboard in v0.13.1 and this option here.

**Finding (156.8).** egui-winit creates one smithay-clipboard worker per window, each with its
own event queue on freminal's Wayland connection. Every compositor event for freminal wakes the
main thread and each worker, and they then wake each other: about 6 of 17 wakes per small update.
A worker must track keyboard focus, input serials and selection offers continuously (the core
`wl_data_device` clipboard only serves the focused client, and setting a selection needs a recent
input serial), so a lazily started worker misses GNOME's selection, and an own connection has no
focus or serial and loses every copy.

**Approach (to be confirmed at activation).** One clipboard for the whole application, driven
from the main thread on winit's own Wayland connection (Wayland has one selection per seat):
track focus, the latest serial and the current offer from events the main thread already
receives; copy creates the data source itself; paste reads the offer through a pipe that joins
what the event loop waits on, so a paste from another client cannot stall while freminal is
idle. Hooks into egui-winit's copy, paste and platform-clipboard paths. Removes the
second-window paste workaround. Costs: one `unsafe` call (winit exposes its connection only as a
raw display pointer; attaching a Wayland client to it is an unsafe constructor), which needs the
maintainer's explicit approval at activation; about 500 lines; medium-high risk. Possibly
upstreamable to smithay-clipboard later.

**Verification.** The attribution method of Task 156 (wakes per update, per thread) on Hyprland
and GNOME; the manual clipboard checklist from 156's hybrid subtask on GNOME, KDE and Hyprland.

## Task 161 — PRIMARY selection (stub, v0.13.2)

**Goal.** freminal takes part in the PRIMARY selection, as other Linux terminals do: selecting
text makes it the PRIMARY selection, and a middle click pastes PRIMARY. Added on 2026-12-08
(maintainer decision), after the Task 156 clipboard checklist found that no freminal version has
ever set or read PRIMARY, on either clipboard backend (smithay before 156.19, arboard and
wl-clipboard-rs after); egui-winit uses the regular clipboard only.

**Scope (confirmed at activation).** Set PRIMARY when a selection is made or extended (Wayland:
`zwp_primary_selection` or data-control's primary; X11: the PRIMARY atom), and clear ownership
the way peers do when the selection is cleared; paste PRIMARY on middle click, through the
existing paste path so bracketed paste, the paste guard and broadcast apply; a config toggle
for each (copy-on-select and middle-click paste), defaulting to on as in other terminals, wired
per `freminal-config-options`; middle click still goes to the application when mouse reporting
is on, with the usual Shift override. Works on both clipboard backends, and with Task 160's
shared clipboard if that lands first (one clipboard object owns both selections).

**Verification.** Unit tests for the selection-to-PRIMARY and middle-click paths; the manual
checklist from Task 156 (select in freminal then `wl-paste --primary`; select elsewhere then
middle-click into freminal; with mouse reporting on and off) on Hyprland, GNOME and KDE.

## Task 162 — Full-redraw shaping cost on slow CPUs (stub, v0.13.2)

**Goal.** A frame that reshapes most of the screen fits comfortably in a 144 Hz frame budget
(6.94 ms, target under 4 ms) on slow hardware. Added on 2026-12-09 (maintainer decision) from
Task 156's frame-time measurement.

**Finding (Task 156, laptop run).** On a Ryzen AI 7 PRO 360 (Radeon 880M) on battery in
power-saver with the CPU capped at 2.0 GHz, scrolling, output floods and typing stayed at
1–2 ms per frame at p99, but btop's full-screen redraws took up to 5.2 ms, with shaping up to
3.2 ms of it (0.74 ms on the 9950X desktop). Task 156's P5 made unchanged lines nearly free;
lines whose content changed still go through full shaping, so a program that redraws the whole
screen every frame pays this every frame.

**Approach (decided at activation, from a profile).** Profile cold shaping per line on a
full-screen redraw (cluster lookup, font fallback, harfrust shaping, glyph resolution, run
building) on a frequency-capped build; candidates include caching shaped runs by content across
rows (a redraw often moves identical lines), shaping only the changed span of a line, and
cheaper fallback resolution. Benchmarks: the existing `shaping_*` cold rows, plus a full-redraw
row at the laptop's frequency where possible; Task 156's `--frame-times` mode on the laptop for
the end-to-end check.

## Task 163 — Output-flood CPU against the peers (stub, v0.13.2)

**Goal.** Under a raw output flood freminal uses no more CPU than WezTerm and Ghostty, as Task
125 measured it doing. Added on 2026-12-09 (maintainer decision) from Task 156's final matched
comparison, entry 156.C16.

**Finding (156.17).** At 144 Hz with equal grids, the `throughput` (`seq`) workload costs freminal
1806 ms/s against WezTerm's 1663 and Ghostty's 1564 (+9% and +15%). The Phase 2 starting point
measured the same, so Task 156 did not cause it; Task 125 had freminal at or below both peers on
matched workloads, so it may have arrived since. Freminal now presents 143.8 frames/s on this
workload at 12.6 ms CPU per frame, almost all of it parsing.

**Approach (at activation).** Run the matched runner's confirm pass first; then `perf` on the
PTY reader and emulator threads (instruction counts against identical work, as in Task 156);
bisect against Task 125's merge if the gap is real and new. Work alongside Task 162 where the
cost is shared.

## Task 164 — System fallback coverage index (stub, v0.13.2)

**Goal.** Finding the system font that covers a character the primary, bundled and emoji
faces lack never reads every installed font file. Added on 2026-12-10 (maintainer decision)
from the font-zoom stall found on the laptop before the v0.13.1 tag.

**Finding.** `find_system_face_for_char` in `freminal/src/gui/font_manager.rs` walks every
`fontdb` face, reads its file with `std::fs::read` and parses it until one has the glyph. A
codepoint no installed font covers reads every font file. Before the v0.13.1 tag, a size or
DPI change also discarded the discovered faces, so every zoom step repeated the walk: on a
Ryzen AI 7 laptop at 2.0 GHz the zoom frame took 540–824 ms, almost all of it shaping. The
narrow fix shipped with v0.13.1 keeps the discovered faces, the codepoint-to-face cache and
their shaping data across size and DPI changes; the walk itself still runs the first time a
session meets each uncovered codepoint (a new icon in a prompt, a CJK or emoji character).

**Approach (at activation).** Build a coverage index once, off the GUI thread or lazily per
face: each face's cmap ranges (or a per-face codepoint set), so a lookup is a range search
instead of file reads; memory-map rather than read whole files; cache misses ("no installed
font covers this") for the session. Decide at activation whether to persist the index across
runs (keyed by the font directory's contents) and how a font installed while freminal runs is
picked up. Measure the first-use cost of an uncovered codepoint and of a screen of icons on the
laptop with `--frame-times` before and after; add a benchmark for the lookup.
