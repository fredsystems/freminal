# PLAN_VERSION_130_2.md — v0.13.2 "New Protocols: Small & Medium"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.2 tasks only.

**Status:** In progress. Tasks 160–164 were activated and decomposed on 2026-12-10, and
Task 165 (fuzzing review) was added the same day; Tasks 103 and 141–145 remain enriched
stubs.

New kitty protocols of small and medium size: the misc-protocol extensions, unscroll,
DECCARA, colour control and the colour stack, kitty shell-integration compatibility, and
multiple cursors. Those tasks are enriched stubs, decomposed at activation. Tasks 160–164
(clipboard, PRIMARY, and three performance items carried over from Task 156) are decomposed
below, under "Activation 1".

## Tasks

| #   | Task                                  | Milestone | Scope | Status  | Depends on               |
| --- | ------------------------------------- | --------- | ----- | ------- | ------------------------ |
| 103 | Multiple Cursors                      | v0.13.2   | L     | Planned | 127, 128, 131, 132, 141  |
| 141 | Misc Protocol Extensions              | v0.13.2   | M     | Planned | 128, 131                 |
| 142 | Unscroll (`CSI Ps + T`)               | v0.13.2   | M     | Planned | 128                      |
| 143 | DECCARA / DECSACE                     | v0.13.2   | M     | Planned | 128, 140                 |
| 144 | Color Control (OSC 21) & Colour Stack | v0.13.2   | L     | Planned | 128, 129, 130, 132       |
| 145 | Kitty Shell-Integration Compatibility | v0.13.2   | M     | Planned | 129; maintainer decision |
| 160 | Freminal-Owned Clipboard              | v0.13.2   | L     | Planned | 156 (hybrid clipboard)   |
| 161 | PRIMARY Selection                     | v0.13.2   | M     | Planned | 160                      |
| 162 | Full-Redraw Shaping Cost              | v0.13.2   | M     | Planned | 156                      |
| 163 | Output-Flood CPU Against Peers        | v0.13.2   | M     | Planned | 156                      |
| 164 | System Fallback Coverage Index        | v0.13.2   | M     | Planned | None                     |
| 165 | Fuzzing Review: Time, Load, Coverage  | v0.13.2   | M     | Planned | None                     |
| 166 | Full Present After a Font Change      | v0.13.2   | S     | Planned | 164                      |
| 167 | Font-Change Stall: Chrome Font Reuse  | v0.13.2   | S     | Planned | 164                      |
| 168 | Cursor in Scrollback After Reflow     | v0.13.2   | S     | Planned | None                     |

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

## Activation 1 — Tasks 160–164 (2026-12-10)

Tasks 160–164 were activated together on 2026-12-10. None of them depends on Tasks 103 or
141–145, and none of those depends on them, so they run first. Running them first also has
two benefits. Task 163 profiles the parser before 141–144 add new parsing to it, and Task
162's shaping work lands before 103 and 144 change the text pass. Recon was five read-only
passes over the current code (one per task); the seams below come from those passes.

### Maintainer rulings at activation

- **R1 — Task 160 is "Freminal-owned clipboard".** It is no longer just a shared Wayland
  clipboard. egui-winit's `clipboard` feature is turned off, and freminal owns copy, paste and
  PRIMARY on every platform: a Wayland guest clipboard on winit's connection, and arboard
  on X11, macOS and Windows. The 156.19 hybrid, its data-control probe and the second-window
  paste workaround are deleted. If the guest clipboard cannot start, Wayland falls back to
  arboard.
- **R2 — `unsafe` is approved for Task 160** because recon found no safe alternative (see
  "Why `unsafe`" in Task 160). The contract is a single one: winit's display must outlive the
  clipboard. It appears in two places: the `from_foreign_display` call inside the new crate,
  and the `unsafe` constructor call in `freminal-windowing` that discharges it.
- **R3 — A new crate, `freminal-clipboard`, holds the platform backends.** This is the
  sign-off that `freminal-extend-or-extract` requires before a new crate. It depends only on
  external crates and `freminal-common`, and has no egui or winit dependency. The event-loop
  wiring stays in `freminal-windowing`. `freminal` reaches the clipboard only through
  `freminal-windowing`'s API. The dependency direction is `freminal` →
  `freminal-windowing` → `freminal-clipboard`.
- **R4 — Task 161 includes the Shift override for both left-drag selection and middle-click
  paste while mouse reporting is on**, as xterm, kitty and WezTerm do.
- **R5 — Task 164's coverage index is per session.** It is built once per process on a
  background thread, shared by every window, and never written to disk. A font installed
  while freminal runs is picked up on restart, as today.
- **R6 — Measurements are taken on the laptop.** All baselines for Tasks 160–164 come from
  this machine: a Ryzen AI 7 PRO 360 with a Radeon 880M, running Hyprland on a 60 Hz
  `eDP-1` panel. Figures in earlier plan documents were taken on the 9950X desktop at
  144 Hz and must not be compared with figures from this machine. Every capture records the
  CPU governor, the platform profile, AC or battery, and any frequency cap, and an A/B pair
  is taken with those settings held fixed.
- **R7 — Manual test platforms.** The maintainer tests on Hyprland (this laptop), macOS and
  Windows. GNOME and KDE checks are **deferred** until a session is available. Each task's
  checklist marks them so, and they are not release-blocking for `0.13.2-beta.N`.
- **R8 — Wins must pay for their complexity (2026-12-11).** A performance fix is taken
  when the win is clear and the code stays simple. Complex or hard-to-maintain code for a
  small win is not taken, even when it passes the 5% gate. Every fix proposal states its
  measured share and a plain complexity estimate (lines touched, new invariants, new
  types). The orchestrator drops small, complex candidates and records why, rather than
  scheduling them.
- **R9 — Disk stewardship (2026-12-11).** Rust build caches fill the laptop's disk
  quickly; at activation the main checkout's `target/` alone was about 190 GB. So:
  - the orchestrator checks free space at each quiet slot and before each lane starts;
  - a task's worktree is removed (or its `target/` cleaned) as soon as the task branch has
    merged into the integration branch and nothing still needs that build;
  - scratch copies and benchmark exports under `/tmp/opencode` are deleted when the
    measurement or study that needed them is recorded;
  - `cargo clean` of the main checkout, or anything outside this effort's own worktrees and
    scratch directories, happens only with the maintainer's agreement.
- **R10 — PR scope (2026-12-11).** The integration branch `v0.13.2-protocols` reaches `main`
  as one PR containing Activation 1 only: Tasks 160–167, plus any follow-on work they produce
  (a bug found along the way, a cleanup entry scheduled into this batch). Tasks 103 and
  141–145 are a separate, later PR on their own integration branch, cut from `main` after
  this one merges.

### Branch topology and lanes

- **Integration branch:** `v0.13.2-protocols`, in worktree
  `/home/fred/GitHub/freminal-v0132`. It starts at `66085ae3`, "chore: bump version to
  0.13.2-beta.1".
- **Task branches** are cut from the integration branch, each in its own worktree
  (`agents.md`, "Worktrees"). After review they merge back with `--no-ff`. The
  integration branch reaches `main` by PR when v0.13.2 is released.

| Lane | Branch                         | Worktree                         | Runs                                         |
| ---- | ------------------------------ | -------------------------------- | -------------------------------------------- |
| A    | `task-160/freminal-clipboard`  | `/home/fred/GitHub/freminal-160` | Now                                          |
| A    | `task-161/primary-selection`   | `/home/fred/GitHub/freminal-161` | After 160 merges into the integration branch |
| B    | `task-164/fallback-index`      | `/home/fred/GitHub/freminal-164` | Now                                          |
| C    | `task-162/full-redraw-shaping` | `/home/fred/GitHub/freminal-162` | Now                                          |
| D    | `task-163/flood-cpu`           | `/home/fred/GitHub/freminal-163` | Now                                          |
| E    | `task-165/fuzz-review`         | `/home/fred/GitHub/freminal-165` | When the maintainer schedules it             |
| F    | `task-166/font-change-present` | `/home/fred/GitHub/freminal-166` | After 164 merges                             |
| B    | `task-167/chrome-font-reuse`   | `/home/fred/GitHub/freminal-167` | After 164 merges (lane B again)              |
| G    | `task-168/reflow-cursor`       | `/home/fred/GitHub/freminal-168` | Now (follow-on from 165.C3)                  |

How the parallel lanes avoid each other:

- **B and C both touch `freminal/src/gui/font_manager.rs`**, and the file is partitioned
  between them:
  - **Task 164 owns** `try_system_fallback`, `find_system_face_for_char`,
    `register_test_face`, the `system_fallback_cache`, `system_faces` and `font_db` fields,
    their initialisation in `FontManager::new` and their clears in `rebuild`,
    `set_font_size` and `update_pixels_per_point`.
  - **Task 162 owns** `resolve_glyph`, `cache_resolved_glyph`, `shape_cached`,
    `build_cached_shaper`, `units_per_em`, and the `shaper_cache`, `plan_cache` and
    `units_per_em_cache` fields.
  - **Neither edits `resolve_glyph_uncached`** except Task 164, which may change only its
    call to `try_system_fallback`. The signature
    `try_system_fallback(&mut self, c: char) -> Option<(FaceId, u16)>` does not change.
  - A new field goes next to the fields its owner already owns.
- **Benchmarks:** Task 162 adds its benchmark to `freminal/benches/render_loop_bench.rs`.
  Task 164 adds a new file, `freminal/benches/font_fallback_bench.rs`, and does not edit
  `render_loop_bench.rs`.
- **Lanes A and D** touch nothing the others touch.
- **Lane E (Task 165)** works in `fuzz/`, `.github/workflows/fuzz-nightly.yml`, the fuzz
  jobs of `.github/workflows/ci.yml` and the fuzz modules of `xtask`. Its one possible
  overlap is `ci.yml`, which 160.10 also edits (a new job). Whichever lands second rebases
  its `ci.yml` hunk; the two edits are in different jobs.
- **Task 161 runs after 160** because it is written against 160's clipboard API.

**Quiet slots.** Builds in the four lanes may overlap. Benchmark captures and harness runs
need a quiet machine, so they may not. A capture (any "before" or "after" subtask, or a
harness run) runs only when the orchestrator has paused the other lanes' builds and the
quiet check in `performance-benchmarks` passes. Lanes queue for this slot, and the
orchestrator serialises them. The gate is the `freminal-bench-table` threshold (5%), measured
against a baseline taken on this machine in the same session or under recorded identical
settings.

**Desktop actions.** Anything that opens a window or drives input needs the maintainer's
go-ahead before it runs: prototypes, harness runs, `--frame-times` captures, manual checks.
The subtask that needs this says so.

### Verification commands (every implementation subtask)

Run from inside the task's worktree, through its dev shell
(`nix develop . --command …`):

```text
cargo xtask test
cargo clippy --all-targets --all-features -- -D warnings
cargo machete
```

Also run these when they apply:

- `cargo xtask check-windows`, for any change to `freminal-clipboard`,
  `freminal-windowing`, threads, closures or paths (`freminal-windows-crosscheck`);
- `cargo xtask lint-markdown`, for any `.md` change;
- `cargo deny check`, for any dependency change.

Every implementation subtask carries the standing prohibitions. Do not touch files outside
the subtask's scope. Do not commit (the task lead commits). Do not start the next subtask.
Stop by reporting files changed, a summary, and the verification results. A bug found
outside scope is reported, not fixed. The orchestrator records it as a `NNN.CM` cleanup
entry in the task's section.

---

## Task 160 — Freminal-owned clipboard (v0.13.2)

**Goal.** freminal owns copy, paste and PRIMARY on every platform. On Wayland a single
clipboard, dispatched on the main thread over winit's own connection, replaces egui-winit's
per-window smithay-clipboard workers. That removes their cross-thread wakes on every
compositor, GNOME included, and removes the per-window multiplication. Added on 2026-12-08
from 156.8, and widened on 2026-12-10 (R1).

**Why `unsafe` (recon, 2026-12-10).** Every alternative was checked against the pinned code:

| Alternative                                                 | Why it was rejected                                                                                         |
| ----------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| One shared egui-winit clipboard injected into every `State` | No injection API exists (`State.clipboard` is private), so it needs a fork of the exactly pinned egui-winit |
| One "host" `State` owning the only clipboard                | Still one smithay worker polling the shared display fd; with one window it saves no wakes                   |
| A safe `wayland_client::Connection` from winit 0.30.13      | winit exposes only the raw `rwh_06` display pointer                                                         |
| An own safe connection (`Connection::connect_to_env`)       | Has no focus and no input serials, so compositors reject its selections                                     |
| Data-control only (the 156.19 hybrid)                       | Mutter does not offer data-control (as far as is known), so GNOME is not served                             |
| A lazily started worker                                     | Mutter sends no selection to a late-bound data device (156.8)                                               |
| Upstream guest mode in smithay-clipboard                    | Needs both smithay-clipboard and egui-winit to change; the `unsafe` would only move into egui-winit         |

The Wayland clipboard protocol is bound to the connection that holds keyboard focus. That
connection is winit's, and `wayland_backend::client::Backend::from_foreign_display` is the
only way to attach to it. egui-winit's smithay clipboard makes the same call on the same
pointer today, so the `unsafe` moves from a dependency into freminal and is not new to the
process.

**Stability of what this relies on.**

Public mechanisms:

- the `rwh_06` `WaylandDisplayHandle`;
- `from_foreign_display`, which needs the `client_system` backend; winit enables it through
  `wayland-dlopen`;
- separate libwayland event queues on one display, which Mesa's EGL already uses on
  freminal's display;
- serials from the clipboard's own `wl_keyboard` and `wl_pointer`;
- removing commands from egui's public `PlatformOutput`.

One internal behaviour (from recon, not yet tested):

- Under `ControlFlow::Wait`, winit 0.30's Wayland loop swallows a socket wake that produces
  no winit events, so an idle freminal would not answer another client's paste.
- The proposed fix, a far `WaitUntil` deadline, depends on how that loop is written.
- 160.1 must prove it or find another mechanism.
- If it holds, 160.11 records it as a new assumption in `EGUI_UPGRADE_ASSUMPTIONS.md`, and
  160.10 adds a regression test. winit is already in the never-auto-merge Renovate group.

**Shape (R1, R3).**

- **`freminal-clipboard` (new crate).** A `Clipboard` type with two backends:
  - `Wayland`: the guest clipboard, adapted from smithay-clipboard's `state.rs` (MIT) onto
    sctk 0.19.2's `data_device_manager` and `primary_selection`. It is the same sctk
    version winit uses, so no new copy of sctk enters the graph.
  - `Arboard`: X11, macOS, Windows, and the Wayland fallback.
- **`freminal-windowing`** creates the clipboard and dispatches it on the main thread. It
  routes egui's `CopyText` commands and the paste shortcuts through it, and exposes it to
  the app.
- **egui-winit's `clipboard` feature is turned off.** Its `Clipboard` then becomes an
  in-memory `String` stub (`egui-winit-0.38.0/src/clipboard.rs:27`). With it go
  smithay-clipboard, egui-winit's arboard, and its eager PRIMARY read on every middle-button
  press (`lib.rs:900-909`).
- **Asynchronous reads.** A paste from another Wayland client arrives through a pipe and
  completes later, so every read is a request that completes through a callback. arboard
  reads complete immediately through the same path.

### 160.1 — Spike: prove the guest clipboard (READ-ONLY plus a throwaway prototype)

- **Scope:** a throwaway crate under `target/spike-160/`. Nothing in it is committed except
  the findings written into this section. Reading winit 0.30.13, wayland-backend 0.3.17,
  wayland-client 0.31.15, sctk 0.19.2, smithay-clipboard 0.7.3, egui-winit 0.38.0 and arboard
  3.7.
- **Needs the maintainer's go-ahead:** the prototype opens a window on Hyprland.
- **Prove each of these, with evidence:**
  1. **Attach.** A guest `EventQueue` on winit's display through `from_foreign_display`
     receives `wl_seat` capabilities, and its own `wl_keyboard` and `wl_pointer` deliver
     enter events and serials while winit's own input keeps working.
  2. **Idle serve.**
     - Copy in the prototype, leave it idle with no timers, and run `wl-paste` from another
       terminal.
     - Record the result under `ControlFlow::Wait` and under `WaitUntil(now + 1 h)`
       re-armed in `about_to_wait`.
     - If `WaitUntil` does not serve the paste, look for any mechanism that does not depend
       on loop internals, such as `EventLoopProxy` wakes from a helper. **Stop and report if
       none works.** Nothing is built on an unproven idle path.
  3. **Foreign paste.** A `wl_data_offer.receive` into a pipe, read on a short-lived thread
     and completed through `EventLoopProxy`, delivers text without stalling the loop. Also
     test PRIMARY through `zwp_primary_selection_device_v1`.
  4. **Copy.** Our selection's `send` request is served by writing into the received fd on
     a short-lived thread, without blocking the main thread when the reader is slow.
  5. **Self paste.** Reading our own selection is served from the local copy, with no
     round trip through the compositor. A round trip would deadlock, because the main
     thread would be both the reader and the server.
  6. **egui-winit with `clipboard` off.**
     - Confirm the stub behaviour.
     - List which keyboard shortcuts egui-winit still turns into `Event::Copy`, `Cut` and
       `Paste`, and what `Paste` carries when the stub is empty.
     - Confirm that `PlatformOutput::commands` still carries `CopyText` for egui text
       fields.
  7. **Wakes.** Using Task 156's attribution method, count wakes per update, per thread, for
     the spinner workload under both the prototype and egui-winit's smithay worker. This
     confirms or refutes the 6-of-17 estimate.
  8. **Headless test.** Can `weston --backend=headless` (from nixpkgs) host a winit window
     and serve `wl_data_device` and `zwp_primary_selection`, so that 160.10 can test the
     idle-serve path without a desktop?
- **Deliverable:** the findings, written into this section under "160.1 findings". Each
  point gets pass, fail or partial, with evidence. Also record any change the findings force
  on 160.2–160.10.
- **Stop:** report to the orchestrator. If point 2 fails, the task stops for a maintainer
  decision.

### 160.2 — Crate scaffold, public API and the arboard backend

- **Scope:**
  - new `freminal-clipboard/` (`Cargo.toml`, `src/lib.rs`, `src/arboard_backend.rs`,
    `src/error.rs`);
  - workspace `Cargo.toml`: add it to `members` and `default-members`, and add any new
    workspace dependency entries;
  - `Cargo.lock`.
- **Dependencies:**
  - `[lints] workspace = true`;
  - `arboard` (workspace) and `raw-window-handle` (workspace);
  - `freminal-common` only if a shared type is genuinely needed. None is expected.
- **Public API, decided here:**

  ```rust
  pub enum SelectionKind { Clipboard, Primary }

  pub struct ReadToken(pub u64);

  pub enum ReadOutcome { Text(String), Empty, Unsupported, Failed(ClipboardError) }

  pub struct CompletedRead { pub token: ReadToken, pub kind: SelectionKind, pub outcome: ReadOutcome }

  pub enum BackendKind { WaylandGuest, Arboard }

  pub type Waker = Box<dyn Fn() + Send + Sync>;

  pub struct Clipboard { /* backend enum */ }

  impl Clipboard {
      /// Arboard on every platform; on Wayland only as the fallback.
      pub fn arboard(waker: Waker) -> Self;
      pub fn backend(&self) -> BackendKind;
      pub fn supports(&self, kind: SelectionKind) -> bool;
      pub fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), ClipboardError>;
      pub fn request_text(&mut self, kind: SelectionKind, token: ReadToken);
      pub fn take_completed(&mut self) -> Vec<CompletedRead>;
      /// Main-thread pump. A no-op for arboard.
      pub fn dispatch(&mut self);
  }
  ```

  - `ClipboardError` is a typed `thiserror` enum. It has no `anyhow`, and no variant
    carries a payload of clipboard text.
  - `waker` is called whenever a completed read is waiting, from whatever thread completed
    it.
- **Arboard backend:**
  - `set_text(Primary)` and `request_text(Primary)` use arboard's Linux
    `SetExtLinux`/`GetExtLinux` with `LinuxClipboardKind::Primary`, behind
    `cfg(all(unix, not(target_os = "macos")))`.
  - On macOS and Windows, `supports(Primary)` is `false`, `set_text(Primary)` returns
    `Err(ClipboardError::Unsupported)`, and `request_text(Primary)` completes
    `Unsupported`.
  - A read completes synchronously, is pushed to the completed queue, and calls `waker`.
- **Tests:**
  - token round trip through `take_completed`;
  - `Unsupported` for Primary on non-Linux, through a cfg-independent seam: the backend's
    capability table is a function of a `Platform` value, which is testable everywhere;
  - error mapping;
  - no test touches a real clipboard.
- **Verification:** the commands above, plus `cargo xtask check-windows` and
  `cargo deny check`.
- **Do not** start the Wayland backend here.

### 160.3 — Wayland guest: attach, seat, focus and serials

- **Scope:**
  - `freminal-clipboard/src/wayland/` (`mod.rs`, `state.rs`, `seat.rs`);
  - `freminal-clipboard/Cargo.toml`: `wayland-client`, `wayland-backend` (feature
    `client_system`), `smithay-client-toolkit` `=0.19.2` (the version winit resolves) and
    `wayland-protocols`, all gated to `cfg(all(unix, not(target_os = "macos")))`;
  - workspace `Cargo.toml` entries;
  - `ATTRIBUTIONS.md`, for the smithay-clipboard MIT adaptation.
- **What:**
  - `pub unsafe fn Clipboard::wayland_guest(display: NonNull<c_void>, waker: Waker) ->
    Result<Self, ClipboardError>`.
  - Its doc comment states the safety contract: `display` is a live `wl_display*`, and it
    outlives the returned `Clipboard`.
  - Inside, one `unsafe` block calls `Backend::from_foreign_display`, with a `SAFETY`
    comment that refers to the function's contract.
  - It creates its own `EventQueue` and registry, and binds `wl_seat`, the data device
    manager and the primary selection manager.
  - It binds its own `wl_keyboard` and `wl_pointer` per seat, tracking keyboard focus and
    the latest serial from key, button and enter events.
  - `dispatch()` calls `dispatch_pending` on that queue only, and never blocks.
  - With no data device manager, `wayland_guest` returns `Err(ClipboardError::Unavailable)`.
- **Tests:** the serial and focus tracker as a pure state machine (`seat.rs`), fed
  synthetic enter, leave, key and button events. The live path is covered by 160.10.
- **Verification:** the commands above, plus `cargo xtask check-windows` (the module must
  vanish cleanly on Windows and macOS) and `cargo deny check`.

### 160.4 — Wayland guest: copy (clipboard and PRIMARY)

- **Scope:** `freminal-clipboard/src/wayland/` (`source.rs`, plus wiring in `state.rs` and
  `mod.rs`).
- **What:**
  - `set_text` creates a `wl_data_source` (or a `zwp_primary_selection_source_v1` for
    Primary) offering `text/plain;charset=utf-8`, `UTF8_STRING`, `TEXT`, `STRING` and
    `text/plain`, then calls `set_selection` with the latest serial.
  - With no serial yet, or no focus, it returns `Err(ClipboardError::NoSerial)`.
  - Each `send(mime, fd)` moves the fd and a clone of the text, held as `Arc<str>`, to a
    short-lived named thread (`freminal-clip-send`) that writes it and closes the fd. The
    main thread never writes to a pipe.
  - On `cancelled`, the source and the local copy for that kind are dropped.
  - The local copy kept per kind serves 160.5's self paste.
- **Tests:** the mime-list and local-copy state as pure logic, and replacing or cancelling
  a selection.

### 160.5 — Wayland guest: paste (own and foreign selections)

- **Scope:** `freminal-clipboard/src/wayland/` (`offer.rs`, plus wiring in `state.rs`).
- **What:**
  - Track the current `wl_data_offer` and primary offer, with their mime types.
  - `request_text(kind, token)`:
    1. If freminal owns that selection, complete at once from the local copy.
    2. With no offer, complete `Empty`.
    3. Otherwise pick the first offered mime in this order:
       `text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain`, `TEXT`, `STRING`.
    4. Call `receive` into a pipe, flush the connection, and read on a short-lived named
       thread (`freminal-clip-read`). The read stops at **64 MiB** (the excess is dropped and
       a payload-free `warn` is logged) or after **2 s** with no data (completes `Failed`).
    5. Push the result into the completed queue and call `waker`.
  - Invalid UTF-8 is decoded lossily, matching smithay-clipboard.
  - Newline normalisation stays in `freminal-windowing`, unchanged.
- **Tests:** the mime choice, the cap and timeout logic over an in-process pipe (a
  `std::os::unix` pipe pair), and the own-selection short cut.

### 160.6 — Windowing: create, own and dispatch; egui-winit's clipboard off

- **Scope:**
  - `freminal-windowing/Cargo.toml` (add `freminal-clipboard`; remove `wl-clipboard-rs`);
  - workspace `Cargo.toml` (remove `"clipboard"` from `egui-winit`'s feature list; remove
    `wl-clipboard-rs` if nothing else uses it);
  - `freminal-windowing/src/event_loop.rs` (`Handler` ownership, `about_to_wait`,
    `update_control_flow`, `LoopExiting`);
  - a new `freminal-windowing/src/clipboard.rs` (creation, dispatch and backend choice);
  - delete `freminal-windowing/src/clipboard_backend.rs` and its wiring in
    `egui_integration.rs:538-568`;
  - `Cargo.lock`.
- **What:**
  - On the first window creation, `Handler` takes the window's `rwh_06` display handle.
  - On Wayland it calls `Clipboard::wayland_guest` inside the one `unsafe` block in
    `freminal-windowing`. The `SAFETY` comment states that `Handler` owns the clipboard and
    drops it in `LoopExiting` before any window or the event loop, so the display outlives
    it.
  - On `Err`, or on non-Wayland platforms, it uses `Clipboard::arboard`.
  - Log the chosen backend once at `info`, with no payload.
  - The waker is an `EventLoopProxy` user event.
  - `dispatch()` runs in `about_to_wait`, before every clipboard operation, and on that
    user event.
  - The control flow is whatever 160.1 proved, recorded as a named function with a test.
  - Every `egui_winit::State` gets the real display handle. With the feature off, it no
    longer matters for the clipboard.
- **Lands with 160.7 and 160.8 as one commit.** The feature switch alone would break copy
  and paste between commits (`commit-discipline`).

### 160.7 — Windowing: copy routing

- **Scope:** `freminal-windowing/src/egui_integration.rs` (around `handle_platform_output`,
  line 795) and its tests.
- **What:**
  - Before `handle_platform_output`, remove every `OutputCommand::CopyText(text)` from
    `platform_output.commands` and send it to `clipboard.set_text(SelectionKind::Clipboard,
    text)`. Do the same for `OutputCommand::TextSelectionSettled(text)`, sent with
    `SelectionKind::Primary`; egui text fields emit it.
  - `CopyImage` is dropped with a `debug` line. freminal never emits it, and egui-winit's
    stub cannot serve it.
  - A failed `set_text` logs at `debug`, with no payload.
- **Tests:** a pure function `route_clipboard_commands(&mut Vec<OutputCommand>) ->
  Vec<(SelectionKind, String)>`, covering order, mixed commands, and what is left behind for
  egui-winit.

### 160.8 — Windowing: paste routing

- **Scope:**
  - `freminal-windowing/src/event_loop.rs`: `read_shared_clipboard`,
    `serve_paste_request`, the intercepted paste shortcuts at about lines 1217-1290, the
    `RequestPaste` serving at about line 1576, and the second-window workaround at about
    lines 1205-1223;
  - `freminal-windowing/src/egui_integration.rs` (`clipboard_text`,
    `with_clipboard_shortcuts_off`);
  - tests.
- **What:**
  - `serve_paste_request` becomes asynchronous. It issues
    `request_text(Clipboard, token)` and records the token against the target window.
  - On completion, the text is normalised with `normalize_clipboard_newlines` and injected
    with `inject_paste` into that window, if it still exists, which is then repainted.
  - Each request still yields exactly one paste event, even when empty (the existing
    contract).
  - The terminal paste shortcuts already intercepted go through the same request.
  - **egui text-field paste** (`Ctrl+V`, `Shift+Insert`, `Cmd+V`) while an egui widget has
    focus is intercepted in `freminal-windowing` on every platform. It goes through the same
    request and injects `egui::Event::Paste` on completion.
  - egui-winit's own paste shortcut is suppressed with the existing
    `with_clipboard_shortcuts_off` mechanism, so the stub's empty `Paste` never reaches
    egui.
  - Delete `read_shared_clipboard`, the `find_map` across windows, and the second-window
    workaround.
  - The `PasteWindow` and `FakeWindow` test seams are kept and updated.
- **Tests:**
  - request-to-completion matching;
  - a closed window gets nothing;
  - an empty completion still injects one empty paste;
  - normalisation;
  - the text-field shortcut decision function, per platform modifier.

### 160.9 — App-facing API and OSC 52 through it

- **Scope:**
  - `freminal-windowing/src/lib.rs`: add `WindowHandle::set_clipboard_text`,
    `WindowHandle::request_clipboard_text`, `App::on_clipboard_text` (with a default
    no-op), and re-export `SelectionKind`, `ReadToken` and `ReadOutcome`;
  - `freminal-windowing/src/event_loop.rs`: the `WindowOp` variants and their delivery;
  - `freminal/src/gui/rendering.rs`: `read_clipboard_base64` and its callers;
  - the `freminal` app's `App` impl (`freminal/src/gui/app_impl.rs`);
  - `freminal/Cargo.toml`: remove `arboard` if it becomes unused;
  - tests.
- **What:**
  - `set_clipboard_text(kind, text)` queues a `WindowOp` that the loop applies.
  - `request_clipboard_text(kind, token)` queues a read. Its `CompletedRead` is delivered
    to `App::on_clipboard_text(window_id, token, kind, outcome)` on the main thread.
  - The OSC 52 query reply becomes asynchronous:
    1. The query handler allocates a token.
    2. It records `token → (pane, selector)` in a small map owned by the window's state.
    3. It requests a read.
    4. On completion, it base64-encodes the result with the existing 100 KiB cap and sends
       the reply through the existing `GuiReply` path (`freminal-reply-path`).
    5. A pane closed in between gets nothing.
  - OSC 52 write already goes through `ctx.copy_text`, which reaches the clipboard through
    160.7. Check that, and do not change it.
- **Tests:**
  - the token map (insert, complete, pane gone);
  - the reply framing, unchanged from today's tests;
  - the reply carries the same bytes as before for a given text.
- **Not in scope:** the OSC 52 `p`/`s` selectors still write the regular clipboard. The
  selector is a separate protocol decision, not taken here.

### 160.10 — Live Wayland test under a headless compositor (if 160.1 point 8 passed)

- **Scope:**
  - `flake.nix`: add `weston` to a new dev shell, `wayland-test`. **This stops for the
    maintainer to run `nix develop`**, per `flake-dev-shell-discipline`.
  - a test file `freminal-windowing/tests/wayland_clipboard.rs`, gated by an env var in
    the way the `gl-pixel` tests are gated;
  - an `xtask` subcommand, `test-wayland`, that starts weston headless and runs the test;
  - a CI job modelled on the `gl-pixel` Nix job.
- **The test**, with a real winit event loop on the headless compositor:
  - copy from freminal with the loop idle under the production control flow, then
    `wl-paste` from a child process, which must return the text within 2 s (this is the
    regression test for the winit assumption);
  - `wl-copy` from a child process, then a freminal paste;
  - the same two for PRIMARY, if weston offers it; otherwise mark them skipped, with the
    reason.
- **If 160.1 point 8 failed:** this subtask becomes a manual-only check in 160.13, and is
  marked here with the reason. It keeps its number.

### 160.11 — Documentation

- **Scope:**
  - `agents.md` (workspace layout and the crate paragraphs);
  - `.opencode/skills/freminal-architecture/SKILL.md` (dependency direction, and the
    crate's charter);
  - `.github/copilot-instructions.md` and `.github/SECURITY.md` (crate lists);
  - `Documents/DESIGN_DECISIONS.md` (a new entry, "Freminal-Owned Clipboard (Task 160)",
    covering why `unsafe`, the backend choice, asynchronous reads, the caps, and the hybrid's
    removal);
  - `Documents/EGUI_UPGRADE_ASSUMPTIONS.md`:
    - a new assumption for the winit Wayland idle-wake behaviour 160.1 proved, with its
      test;
    - an update to A15 for the removed `clipboard` feature;
    - removal of any assumption about the 156.19 display-handle trick;
  - `Documents/PROFILING.md` (the manual clipboard checklist).
- **Verification:** `cargo xtask lint-markdown`.

### 160.12 — Measurement: wakes per update (quiet slot, needs go-ahead)

- **Scope:** no source change.
- **What:** using Task 156's attribution method on this laptop (R6), on Hyprland:
  - wakes per update, per thread, for the spinner and btop workloads;
  - compared against the integration branch just before 160 merges (the hybrid, which on
    Hyprland already avoids smithay);
  - compared against a build with the hybrid forced off (the smithay worker), to measure the
    GNOME-equivalent saving on this compositor.
- **Deliverable:** the table in this section. There must be no `smithay-clipboard` thread,
  and no clipboard thread alive at idle.

### 160.13 — Manual checklist (maintainer)

| Check                                                          | Hyprland | macOS | Windows | GNOME    | KDE      |
| -------------------------------------------------------------- | -------- | ----- | ------- | -------- | -------- |
| Copy in freminal, paste in another app, freminal idle          | yes      | yes   | yes     | deferred | deferred |
| Copy in another app, paste in freminal (terminal)              | yes      | yes   | yes     | deferred | deferred |
| Same, in a second window                                       | yes      | yes   | yes     | deferred | deferred |
| Settings-modal text field: copy, cut, paste                    | yes      | yes   | yes     | deferred | deferred |
| OSC 52 write, then paste elsewhere; OSC 52 query reply         | yes      | yes   | yes     | deferred | deferred |
| Large paste (over 1 MiB) completes; a stalled source times out | yes      | —     | —       | deferred | deferred |

### 160.14 — Review

- A `reviewer` pass over the whole task diff against this section, checking the `unsafe`
  contract, thread lifetimes, the caps, and that no clipboard text appears in logs.
- Every finding is fixed or becomes a `160.CN` entry.

---

## Task 161 — PRIMARY selection (v0.13.2)

**Goal.** freminal takes part in the PRIMARY selection, as other Linux terminals do. A
settled terminal selection becomes PRIMARY, and a middle click pastes PRIMARY through the
normal paste path. A Shift override lets the user select and middle-click paste while an
application has mouse reporting on (R4). Added on 2026-12-08 from 156.C8.

**Built on Task 160.** It sets PRIMARY with `WindowHandle::set_clipboard_text(Primary, …)`
and reads it with `request_clipboard_text(Primary, token)`. egui-winit no longer produces
`MiddleClickPaste` (160 turned its clipboard off), so freminal handles the middle button
itself. On macOS and Windows, `supports(Primary)` is false, and the feature is inert
there.

**Decisions taken at activation.**

- **Triggers.** PRIMARY is set when a selection settles:
  - a drag release (`finalize_selection_drag`, `freminal/src/gui/terminal/input.rs:1114`);
  - a double- or triple-click word or line selection;
  - an interrupted drag being finalised (`finalize_interrupted_drag`, `widget.rs:3720`);
  - select-all (`actions.rs:110`, `widget.rs:1271`).
- **Clearing.** A cleared selection leaves PRIMARY as it is, as kitty and most peers do.
  Ownership is not released.
- **Middle click on an inactive pane** focuses that pane and pastes into it.
- **No size cap** is added for PRIMARY. The selection is the user's own, and an explicit
  Copy has no cap either.
- **Config:** a new `[selection]` section with `primary_on_select = true` and
  `middle_click_paste = true`. These are TOML toggles, so `bool` is correct
  (`freminal-state-representation`). Values passed into the input code are named enums:
  `PrimaryOnSelect::{Enabled, Disabled}` and `MiddleClickPaste::{Enabled, Disabled}`.
- **Paste origin.** `PendingPaste` gains `origin: PasteOrigin::{Shortcut, Primary}`, so a
  stale `PasteRequest` cannot change the guard decision for a middle-click paste.
- **Not in scope:**
  - OSC 52's `p` selector;
  - middle-click paste into egui chrome text fields.

### 161.1 — Config: `[selection]` section

- **Scope:**
  - `freminal-common/src/config.rs`: `SelectionConfig`, `Default`, `ConfigPartial`,
    `apply_partial`, and the `every_config_section_survives_partial_merge` destructure;
  - `config_example.toml`;
  - `nix/home-manager-module.nix`;
  - `freminal/src/gui/settings.rs`: two checkboxes, each with a hint noting that the
    feature is inert on macOS and Windows;
  - `freminal/src/gui/settings_dispatch.rs`: hot-apply;
  - the two enums, which live in `freminal-common` beside the config.
- **What:** follow `freminal-config-options` item by item. Hot-apply reaches the widget
  fields 161.4 and 161.5 read.
- **Tests:** round trip, partial merge, defaults, and settings apply.

### 161.2 — Copy tracker: a destination per in-flight copy

- **Scope:** `freminal/src/gui/panes/copy_request.rs` and its tests;
  `freminal/src/gui/app_impl.rs` (the completion at about lines 2809-2818).
- **What:**
  - `CopyDestination::{Clipboard, Primary}`.
  - `CopyTracker` keeps one in-flight slot per destination, so a PRIMARY extraction never
    replaces an explicit Copy, or the reverse.
  - `begin` takes the destination.
  - `CopyPoll::Copied` carries it.
  - Completion:
    - `Clipboard` keeps today's behaviour (`ctx.copy_text` and the "Copied" toast);
    - `Primary` calls `handle.set_clipboard_text(SelectionKind::Primary, text)`, with no
      toast, and applies no `SelectionAfterCopy` clearing.
- **Tests:** both slots in flight at once, out-of-order replies, no toast for Primary, and
  the existing tests unchanged in substance.

### 161.3 — Set PRIMARY when a selection settles

- **Scope:**
  - `freminal/src/gui/terminal/input.rs` (`finalize_selection_drag` and the click
    selection);
  - `freminal/src/gui/terminal/widget.rs` (the interrupted drag, and select-all from the
    context menu);
  - `freminal/src/gui/actions.rs` (select-all);
  - a new helper module, `freminal/src/gui/terminal/primary_selection.rs`, which issues the
    `InputEvent::ExtractSelection` for `CopyDestination::Primary`;
  - tests.
- **What:**
  - At each trigger, and only when `PrimaryOnSelect::Enabled` and the clipboard
    `supports(Primary)`, send `ExtractSelection` for the settled selection with destination
    `Primary`.
  - A selection that collapses to nothing sends nothing.
- **Tests:**
  - every trigger sends exactly one extraction;
  - the config off sends none;
  - a collapsed selection sends none;
  - a drag still in progress sends none.

### 161.4 — Shift override while mouse reporting is on

- **Scope:** `freminal/src/gui/terminal/input.rs` (the `PointerButton` arm and the
  `effective_mouse_tracking` gate) and `freminal/src/gui/mouse.rs`
  (`handle_pointer_button`), with their tests.
- **What:**
  - While mouse reporting is on, a Shift+left press, the drag after it, and its release do
    terminal selection exactly as with reporting off, and nothing is reported.
  - A Shift+middle press is handled by 161.5 and not reported.
  - Wheel events, and buttons without Shift, are reported as today.
  - Shift+right (the context menu) is unchanged.
- **Tests:**
  - with reporting on, Shift+left drag selects and reports nothing;
  - without Shift, it reports as before;
  - a release without Shift after a Shift press still ends the selection, and is not
    reported;
  - the existing mouse-report vector tests stay green.

### 161.5 — Middle-click paste

- **Scope:**
  - `freminal/src/gui/terminal/input.rs`: a middle-press branch;
  - `freminal/src/gui/view_state.rs`: `PendingPaste.origin` and `PasteOrigin`;
  - `freminal/src/gui/app_impl.rs`: the `on_clipboard_text` delivery to the pane, and
    `PasteGuardMode::resolve`'s use of the origin;
  - `freminal/src/gui/actions.rs` (the pending-paste drain);
  - tests.
- **What:**
  - A middle press inside a pane's terminal rect starts a paste when:
    - mouse reporting is off for that pane, or Shift is held; and
    - `MiddleClickPaste::Enabled`; and
    - PRIMARY is supported.
  - If the pane is inactive it is focused first.
  - The paste requests `request_clipboard_text(Primary, token)` with
    `token → pane` recorded.
  - On completion with text, it sets that pane's pending paste with
    `PasteOrigin::Primary` and a guard mode of `Enforced`. Bracketed paste, the paste
    guard, broadcast and the held-pane gate then apply unchanged.
  - Empty or unsupported completions do nothing.
  - `PasteGuardMode::resolve` ignores outstanding `PasteRequest`s for `PasteOrigin::Primary`.
- **Tests:**
  - the gating matrix (reporting × Shift × config × supported);
  - an inactive pane is focused, then pasted into;
  - the guard applies to a PRIMARY paste;
  - a stale `PasteRequest` does not bypass it;
  - an empty completion does nothing.
  - Use the `key_vector_tests` driver and the `actions.rs` pending-paste harness.

### 161.6 — Documentation and manual checklist

- **Scope:**
  - `Documents/DESIGN_DECISIONS.md`: a short "PRIMARY Selection (Task 161)" entry covering
    the triggers, the no-clear rule and the Shift override;
  - `Documents/PROFILING.md`: the checklist below added to 160's.
- **Checklist (maintainer):**

| Check                                                       | Hyprland | GNOME    | KDE      |
| ----------------------------------------------------------- | -------- | -------- | -------- |
| Select in freminal, then `wl-paste --primary` shows it      | yes      | deferred | deferred |
| Select elsewhere, middle-click in freminal pastes it        | yes      | deferred | deferred |
| In tmux or vim (reporting on): middle click goes to the app | yes      | deferred | deferred |
| In tmux or vim: Shift+drag selects, Shift+middle pastes     | yes      | deferred | deferred |
| Middle click on an inactive pane focuses it and pastes      | yes      | deferred | deferred |
| Both config toggles off: neither happens                    | yes      | deferred | deferred |
| macOS and Windows: middle click does nothing; no error      | —        | —        | —        |

(The macOS and Windows row is checked on those machines.)

### 161.7 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `161.CN` entry.

---

## Task 162 — Full-redraw shaping cost on slow CPUs (v0.13.2)

**Goal.** A frame that reshapes most of the screen fits comfortably within a 144 Hz frame
budget (6.94 ms; target under 4 ms total and under 2 ms shaping) on this laptop at 2.0 GHz.
Added on 2026-12-09 from 156.C11 and 156.C17.

**What recon found (2026-12-10; read from code, not measured).**

- **No benchmark models the case.**
  - Every shaping fixture uses a single `FormatTag` for the whole screen, so splitting
    runs by colour is never exercised.
  - The fixtures are ASCII only.
  - The `crossframe` rows change only the first character of about half the rows.
- **Ranked candidates.** All are in `freminal/src/gui/shaping.rs` unless noted:
  1. **Per-run fixed cost:**
     - `shape_run_via_run_cache` (line 622) clones `text` and `char_widths` into a
       `RunCacheKey` on every lookup, hit or miss, and hashes them with std SipHash;
     - a hit from the previous generation clones the key again;
     - each run allocates a `String`, a `Vec<usize>` and a `Vec<ShapedGlyph>`
       (`placement.rs:157`).
  2. **Tag scans:**
     - `tag_at_position` (line 867) is a reverse linear scan over every tag, once per cell,
       in `segment_line` (line 917);
     - `hash_line` (lines 840-855) walks all tags from index 0 for each line.
  3. **The harfrust call with `calt` on:**
     - `shape_cached` (`font_manager.rs:870`) allocates a new `harfrust::Buffer` for every
       call;
     - the parity fixture runs with ligatures on, but most benchmarks run with them off.
  4. **Per-cell glyph lookup:** `resolve_glyph` does a foldhash lookup for every cell, even
     when the cell has the same `(char, style)` as the one before it.
  5. **Fallback:** probably not on the redraw path after the first frame. It is Task 164's
     concern.

**Approach.** Measure first. 162.1 builds the missing benchmark and takes the laptop
baseline. 162.2 profiles it. Subtasks 162.3–162.7 are the candidate fixes, each with its
design already decided. A fix is implemented only if 162.2 attributes at least 5% of the
benchmark's time to it. One that is not needed is marked "not needed (162.2)" and keeps its
number. The order of 162.3–162.7 is set by 162.2's ranking. Ruling (2026-12-11): 162.3, then 162.4, then 162.5, then a
re-profile (instruction counts and shares, frame-pointer build), then a decision on 162.7.

### 162.1 — Benchmark: `shaping_full_redraw` (then a quiet-slot baseline)

- **Scope:** `freminal/benches/render_loop_bench.rs`. Add a new function,
  `bench_shaping_full_redraw`, and register it in `criterion_group!`. Add nothing else to
  the file.
- **What:**
  - **Fixture:** a persistent `FontManager::new(&Config::default(), 1.0)` and a
    `ShapingCache`.
  - **Grids:** 124×31 (the parity grid) and 200×50.
  - **Content, btop-like and deterministic:**
    - box-drawing borders (`│ ─ ┌ ┐ └ ┘ ├ ┤`);
    - braille graph cells (U+2800–U+28FF);
    - digits and labels;
    - a few `Utf8` cells and a few width-2 cells.
  - **Colour:** an 8–16 colour palette that changes every few cells, with explicit
    `FormatTag` ranges sorted by start.
  - **Frames:** a cycle of at least 30 pre-built frames. Each frame changes digits and graph
    cells in every row, so every row misses the line cache. Epochs are fresh per frame.
  - **IDs:**
    - `shaping_full_redraw/{w124x31,w200x50}/{ligatures_on,ligatures_off}`;
    - `shaping_full_redraw/w124x31/ligatures_on_cold`, which clears the `ShapingCache`
      every iteration.
  - `Throughput::Elements(cells)`.
  - **Guard:** in each iteration, assert `stats().misses == lines`, in the same way
    `bench_shape_unchanged_redraw` asserts its hits.
- **Then (quiet slot):**
  - capture the baseline on this laptop with `--save-baseline before_162`;
  - capture the existing `shaping_ligatures/*` and `shaping_crossframe/*` rows into the
    same baseline;
  - record the CPU settings (R6).
- **Verification:** the commands above, plus `cargo bench --no-run --all`.
- **Ruling (2026-12-10):** module-level helpers are allowed: `full_redraw_`-prefixed, next to the
  bench, editing no existing item, and with no `too_many_lines` allow.
- **Done (code, 2026-12-10):** five IDs; the fixture per frame is 31/50 lines, 860/2230 tags,
  and 30 frames.
- **Baseline `before_162` (captured 2026-12-10 16:09, quiet slot):**
  - **Machine (R6):** battery (Discharging, 54%), `powerprofilesctl` power-saver, platform
    profile `low-power`, governor `powersave` and EPP `power` on all 16 CPUs, max frequency
    capped at 2.0 GHz.
  - **Where it is stored:** saved as `before_162` under the worktree's `target/criterion`.
  - **Variance:** `shape_visible_partial_dirty_200x50` is noisy (37.6–48.4 µs across runs);
    compare it over at least two passes.

| Benchmark                                                     | Median    |
| ------------------------------------------------------------- | --------- |
| `shaping_full_redraw/w124x31/ligatures_on`                    | 2.2845 ms |
| `shaping_full_redraw/w124x31/ligatures_off`                   | 2.1172 ms |
| `shaping_full_redraw/w124x31/ligatures_on_cold`               | 2.4358 ms |
| `shaping_full_redraw/w200x50/ligatures_on`                    | 9.2728 ms |
| `shaping_full_redraw/w200x50/ligatures_off`                   | 9.2871 ms |
| `shaping_ligatures/shape_visible/ligatures_off`               | 483.38 µs |
| `shaping_ligatures/shape_visible/ligatures_on`                | 1.2986 ms |
| `shaping_ligatures/shape_visible_cache_hit`                   | 1.4258 µs |
| `shaping_ligatures/shape_visible_cache_hit_hash_only`         | 10.352 µs |
| `shaping_ligatures/shape_visible_partial_dirty_200x50`        | 48.354 µs |
| `shaping_ligatures/shape_visible_clusters`                    | 2.6933 ms |
| `shaping_crossframe/shape_visible_persistent_fm_cache`        | 914.74 µs |
| `shaping_crossframe/shape_visible_identical_redraw`           | 1.3985 µs |
| `shaping_crossframe/shape_visible_identical_redraw_hash_only` | 24.601 µs |
| `shaping_crossframe/shape_visible_scroll_by_one_line`         | 383.52 µs |

### 162.2 — Profile (READ-ONLY, quiet slot)

- **Scope:** no source change.
- **What:**
  - Build with `cargo bench --no-run -p freminal --bench render_loop_bench`.
  - Run `perf record --call-graph dwarf,65528` on the bench binary filtered to
    `shaping_full_redraw/w124x31/ligatures_on`, then `perf report --no-inline` (the tier 2
    recipe in `PROFILING.md`).
  - Also run `perf stat -e instructions:u` for the same filter.
- **Deliverable:**
  - the top self and inclusive symbols;
  - each candidate's share of the benchmark;
  - the resulting order of 162.3–162.7, and which are not needed.
  - Anything that dominates but is not a candidate is reported, and the orchestrator adds a
    subtask for it.
- **Stop:** report. No code.

**Findings (2026-12-11):**

- **Setup.**
  - The machine was on AC, power-saver, with a 2.0 GHz cap.
  - Two other lanes were profiling at the same time, so these findings use only sample
    shares and instruction counts. No wall time is used.
  - The bench binary was built under the `profiling` profile (release plus debug info).
  - **DWARF unwinding did not work.** With `perf_event_paranoid = 2`, `perf record`
    accepts a call graph only together with `--user-callchains`. Even then, about 85% of
    the DWARF samples came back without a stack.
  - **The attribution therefore comes from a frame-pointer build:** the same profile
    with `RUSTFLAGS="-C force-frame-pointers=yes"`, in a separate target directory,
    recorded with `--call-graph fp --user-callchains`, 29k samples.
  - Shares are of the samples under criterion's `Bencher::iter`, the timed span, which
    holds 85% of all samples.
  - The DWARF run's self profile agrees with the frame-pointer run.
  - The data is in `/tmp/opencode/p162/` (not durable).
- **Instructions (`perf stat -e instructions:u`).**
  - Method: one `--test` pass (setup, 30 priming shapes and one timed shape), minus a pass
    whose filter matches no row.
  - That difference is 625 M instructions for `w124x31/ligatures_on` and 2,404 M for
    `w200x50/ligatures_on`. It covers `FontManager::new` plus 31 shapes.
  - That gives about **19–20 M instructions per 124×31 frame**.
  - `ligatures_on_cold` is the same as the warm row to within 0.1%. The run cache saves
    almost nothing on this content, because every frame's digits and braille are new runs.
- **Top self symbols** (% of the timed span):
  - `ShapingCache::shape_visible`: 42.9%. Most of it is code inlined into it.
  - `FontManager::resolve_glyph`: 5.4%.
  - harfrust `apply_layout_table<Gsub>`: 5.2%.
  - SipHash `write`: 5.2%.
  - `_int_malloc`: 2.4%.
  - the `RunCacheKey` `HashMap` lookup: 2.4%.
  - harfrust `apply_forward`: 2.3%.
- **Top inclusive symbols:**
  - `shape_visible`: 98%.
  - `shape_run_via_run_cache`: 36%.
  - `shape_run_canonical`: 21%.
  - `shape_cached` (harfrust): 18.5%.
  - the `RunCacheKey` hash, lookup and insert: 10.2%.
  - `push_non_ascii_cell_to_run`: 5.9%.
  - `resolve_glyph`: 5.4%.
- **Share per candidate:**

| Subtask             | Candidate                         | Share of timed span | Verdict                         |
| ------------------- | --------------------------------- | ------------------- | ------------------------------- |
| 162.3 tag cursor    | `tag_at_position` reverse scan    | ~36%                | Needed, dominant                |
|                     | `hash_line` tag walk              | ~0.6%               | Folded into 162.3 (same cursor) |
| 162.4 run-cache key | `RunCacheKey` SipHash and lookup  | ~10.2%              | Needed                          |
|                     | key-clone allocations             | ~2.0%               |                                 |
| 162.5 per-run alloc | `String`/`Vec` growth and frees   | ~6–7%               | Needed (marginal)               |
| 162.6 harfrust buf  | allocation under `shape_cached`   | ~0.5%               | Not needed (162.2)              |
| 162.7 glyph memo    | `resolve_glyph` (whole lookup)    | ~5.4%               | Re-measure after 162.3          |

- **Notes on the shares.**
  - **162.3.** The two hottest instructions in the profile are both in `tag_at_position`'s
    loop (`shaping.rs:870-871`, inlined through `segment_line` into `shape_visible`). They
    make up about 85% of `shape_visible`'s self time.
  - **The scan explains the superlinear baseline.** Its cost grows with cells × tags. From
    124×31 to 200×50 that product grows 6.7×, against 2.6× more cells, and the median
    grew 4.06×.
  - **162.5.** The ~6–7% is allocation and free under `push_non_ascii_cell_to_run` (3.2%),
    `shape_visible` (2.4%) and `shape_runs_via_run_cache` (1.2%).
  - **162.6.** No `Buffer::new` appears under `shape_cached` at all.
  - **162.7.** The memo could save only the share of cells that repeat the previous cell's
    `(char, style)`, so it is below 5% today.
- **Shares grow after 162.3.** Removing ~36% scales every remaining share by about 1.56×.
  - `resolve_glyph` would be ~8.5%.
  - The 162.5 allocations would be ~10%.
  - That is why 162.7 is re-profiled after 162.3, not dropped.
- **Recommended order:**
  1. 162.3.
  2. 162.4.
  3. 162.5.
  4. Re-profile, then decide 162.7.
  - 162.6 is not needed.
- **Not a candidate but large:** harfrust shaping itself, about 18.5% inclusive with `calt`
  on (GSUB 5.2% self). It is inherent work for the runs that miss the run cache, and none
  of 162.3–162.7 touches it. Fewer, longer runs, for example by not splitting runs when
  only the colour changes, would cut it. That is a design question for the orchestrator,
  not a subtask proposal. No other non-candidate symbol is above 2%.

### 162.3 — Tag cursor (candidate 2)

- **Scope:** `freminal/src/gui/shaping.rs` (`segment_line`, `tag_at_position` and its
  callers, `hash_line`) and its tests.
- **What:**
  - Tags are sorted by start, which the snapshot guarantees; check that guarantee in the
    builder and record where it is established.
  - Replace the per-cell `tag_at_position` with a forward `TagCursor`: index plus the
    current tag, advanced monotonically across a line. Each line seeks its first tag once by
    binary search.
  - `hash_line` uses the same seek instead of walking from index 0.
  - Behaviour is identical.
- **Tests:**
  - the cursor against the old function over randomised sorted tag lists, using a `proptest`
    property test (already a workspace dependency);
  - the golden shaping tests stay green.
- **Gate:** `before_162`, 5%.
- **Done (2026-12-11).** The tags are sorted and disjoint (`Buffer::merge_rows_range`,
  `splice_auto_urls`, `build_reused_prefix`, `finish_merge`). The change is a private
  `TagCursor` plus a `partition_point` seek; production code is about +65/−38 lines, and two
  property tests were added.
  - **Gate passed:** quiet slot 2, 2026-12-11 10:20; AC, power-saver, 2.0 GHz cap; base
    `0ac8efe8`; two interleaved passes.
  - **`shaping_full_redraw`:** w124x31 `ligatures_on` −44.9/−45.8%, `ligatures_off`
    −48.0/−47.6%, `ligatures_on_cold` −42.0/−41.1%; w200x50 `ligatures_on` −72.4/−72.4%,
    `ligatures_off` −73.5/−74.8%.
  - **Other rows:** the `shaping_ligatures` and `shaping_crossframe` rows are flat or faster.
    No regression was reproduced (`partial_dirty_200x50` is noisy, as known). Logs are in
    `/tmp/opencode/quiet-slot-2/`, the `G162*` files.

### 162.4 — Run-cache lookup without clones (candidate 1, key half)

- **Scope:** `freminal/src/gui/shaping.rs` (`RunCache`, `RunCacheKey`,
  `shape_run_via_run_cache`) and its tests.
- **What:**
  - Compute one 64-bit `foldhash` of `(face_id, ligatures, text, char_widths)` from
    borrowed slices.
  - Each generation becomes `foldhash::HashMap<u64, Vec<RunEntry>>` (almost always one
    entry per bucket), where an entry holds the owned text and widths, used to check for
    collisions. A lookup compares
    slices with no allocation.
  - The owned key is built only on insert, and a promotion from the previous generation
    moves the entry instead of cloning it.
  - Generation rotation is unchanged.
- **Tests:**
  - hits, misses and promotion are unchanged;
  - a forced hash collision through a test-only hasher seam still separates the entries;
  - the stats counters are unchanged.
- **Gate:** `before_162`, 5%. `shape_visible_cache_hit` must not regress.
- **Done (2026-12-11).** The key is a borrowed `RunKey`, hashed once with a randomly seeded
  foldhash. Each generation is `foldhash::HashMap<u64, Vec<RunEntry>>`, the owned identity is
  copied only on insert, and promotion moves the entry. Production code is about +105/−51
  lines, half of it doc comments, and a forced-collision test was added.
  - **Gate:** quiet slot 3; AC, power-saver; base `8284b06e`; logs are in
    `/tmp/opencode/quiet-slot-3/`, the `G162*` files.
  - **`shaping_full_redraw`:** w124x31 `ligatures_on` 1.30 → 1.06 ms (−17.7/−14.3%),
    `ligatures_off` −18.2/−15.4%, `ligatures_on_cold` −12.6/−11.9%; w200x50 −16% to −22%.
  - **`shaping_crossframe`:** `scroll_by_one_line` −14.0/−9.7%, `persistent_fm_cache`
    −13.3/−12.9%.
  - **One row over 5%:** `shaping_ligatures/shape_visible_cache_hit_hash_only` went
    9.70 → 10.17 µs (+5.2/+5.8%). It is not caused by this change:
    - every line on that path is a line-cache hit found by `hash_line`, and the run
      cache is never reached;
    - a fixed-count probe of the row's routine, built from exports of base and head with
      `perf stat -e instructions:u`, ran 100.8k instructions per iteration on base and
      100.7k on head (within 0.1%), and the cycles were not higher on head;
    - the likely cause is code layout in the bench binary (`ShapingCache`'s field layout
      changed, and so did the code inlined into `shape_visible`). The maintainer accepted
      this.

### 162.5 — Per-run allocation reuse (candidate 1, allocation half)

- **Scope:** `freminal/src/gui/shaping.rs` (`segment_line`, `push_cell_to_run`, the run
  assembly) and `freminal/src/gui/shaping/placement.rs` (`build_shaped_run_from_template`).
- **What:**
  - The per-run `String` and `Vec<usize>` become scratch buffers in `ShapingCache`, reused
    across runs and taken only when a run is complete.
  - `runs` gets a capacity hint from the previous line.
  - `build_shaped_run_from_template` writes into a reused buffer and then allocates once,
    exactly sized.
  - The public types do not change.
- **Tests:** the existing tests stay green; one new test checks that runs built across two
  lines with reused scratch equal fresh ones.
- **Gate:** `before_162`, 5%.
- **Done (2026-12-11, R8 minimal form).** A run that ends mid-line takes an exact-size clone
  of the line's buffers, which are then cleared and reused (`segment_line` and
  `shape_placeholder_line`). That is +7/−2 production lines and one test.
  - **Not done, by R8:** scratch fields on `ShapingCache`, and the `runs` capacity hint.
  - **Already met:** `build_shaped_run_from_template` already allocates once, exactly
    sized.
  - **Gate:** quiet slot 4; AC, power-saver; base `ec961289`; logs are in
    `/tmp/opencode/quiet-slot-4/`, the `G162*` files.
  - **Results:** the five `shaping_full_redraw` rows are −2.8% to −4.2% and −3.1% to
    −5.3% over the two passes, with w124x31 `ligatures_on` at 1.035–1.046 ms on head.
    `cache_hit_hash_only` is −5.3/−4.7%, and `identical_redraw_hash_only` is −5.4/−6.4%.
    `partial_dirty_200x50` is −2.9/+8.1%, which was not reproduced. The other rows are flat.
  - Kept under R8: the win is small but clear, and the code is simple.

### 162.6 — Reuse the harfrust buffer (candidate 3)

**Not needed (162.2).** Allocation under `shape_cached` is ~0.5% of the benchmark (ruling,
2026-12-11). The number is kept.

- **Scope:** `freminal/src/gui/font_manager.rs` (`shape_cached` only, and one new field
  beside `plan_cache`) and its tests.
- **What:**
  - Keep one `harfrust::UnicodeBuffer` in a `RefCell` on `FontManager`.
  - `shape_cached` takes it, clears it, fills it, shapes, and puts the returned
    `GlyphBuffer` back with `clear()` for reuse.
  - Behaviour is identical.
- **Tests:** the golden shaping tests stay green; two consecutive shapes of different
  scripts give the same output as fresh buffers.
- **Gate:** `before_162`, 5%.

### 162.7 — Same-glyph memo in `segment_line` (candidate 4)

**Not needed (R8; ruling, 2026-12-11).** After 162.5, the whole lookup is 4.9% of the
benchmark and the memo would save only part of it. The number is kept.

- **Scope:** `freminal/src/gui/shaping.rs` (`segment_line`).
- **What:** remember the last `(char, GlyphStyle) → (FaceId, u16)` within a line, and skip
  `resolve_glyph` when the next cell repeats it. This is common for borders, spaces and
  braille runs. The memo is reset at each line start.
- **Tests:** a line of repeated glyphs resolves once (through the existing glyph-cache stats
  seam); the output is unchanged.
- **Gate:** `before_162`, 5%.
- **Re-profile after 162.5 (2026-12-11).**
  - **Method:** the same as 162.2. A frame-pointer `profiling` build, recorded with
    `--call-graph fp --user-callchains` on `shaping_full_redraw/w124x31/ligatures_on` (30k
    samples). Shares are of criterion's `Bencher::iter` span.
  - **Load:** the load average was about 30 because other lanes were building, so only
    shares and instruction counts are used.
  - **Instructions:** the same `--test` delta as 162.2 is 326 M (it was 625 M at 162.2) for
    `FontManager::new` plus 31 shapes. That is about **9–10 M instructions per frame**,
    against 19–20 M at 162.2.
  - **Wall time:** the quiet-slot 4 medians for this row are 1.035–1.046 ms.
- **Top inclusive:**
  - `shape_runs_via_run_cache`: 58.7%.
  - `shape_run_canonical`: 37.4%.
  - harfrust (`shape_cached`): 31.9%, of which GSUB is 14.0%.
  - `RunCache::rotate`: 7.4%.
  - `resolve_glyph`: 4.9%.
  - `push_non_ascii_cell_to_run`: 4.2%.
  - `build_shaped_run_from_template`: 3.0%.
- **Top self:**
  - harfrust GSUB: 9.3%.
  - `shape_visible`, with the segmentation inlined into it: 8.7%.
  - `shape_run_via_run_cache`: 7.2%.
  - `resolve_glyph`: 4.9%.
  - `_int_malloc`: 4.3%.
  - `free`: 3.8%.
  - `from_utf8`: 2.7%.
- **Decision data for 162.7.** `resolve_glyph` is 4.9% of the timed span, all of it. The memo
  saves only the cells that repeat the previous cell's `(char, style)`, so its ceiling is
  below 5%. **Recommendation under R8: not needed.**
- **Decision data for 162.10.** Its condition is the w124x31 `ligatures_on` row being above
  ~1.5 ms. It is at 1.035–1.046 ms after 162.5, so **the condition is not met** and 162.10
  is not scheduled.
- **New finding: freeing the previous generation (`RunCache::rotate`, 7.4%).**
  - It is dropping the previous generation's map: the `RawTable` drop is 7.2% and the
    `Vec<RunEntry>` drop 4.7%.
  - At 162.2 it was 1.7%. With 162.4's layout, each entry costs one extra allocation and
    free: the `Vec` bucket.
  - On content that changes every frame, every entry is freed at the next rotation, so that
    cost is paid once per run per frame. See 162.C1.

### 162.8 — End-to-end check (needs go-ahead)

- **Scope:** no source change.
- **What:**
  - Run `capture-steady.sh --frame-times` with the `btop-default` workload on this laptop.
  - Use the same CPU settings as Task 156's laptop run: battery, power-saver, a 2.0 GHz
    cap. The maintainer sets the cap.
  - Run once on the integration branch before 162 merges and once on the task head.
- **Deliverable:** median, p99 and max for `shaping` and `total`, and the count of frames
  over 4 ms.
- **Target:** shaping under 2 ms and total under 4 ms at p99. If it is missed, the gap and
  its profile go to the maintainer. No tolerance is loosened.

### 162.9 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `162.CN` entry.

**Done (2026-12-11).** The reviewer pass covered `fe81b640..20f15a8c`. It found nothing
blocking and no behavioural regression in the four production changes. Each finding and
its disposition:

- **R1 (should-fix), two unexplained rows in the 162.C1 gate.**
  - `identical_redraw_hash_only` was +6.2/+4.8%, and `shape_visible/ligatures_on` was +9.1%
    on one pass.
  - **Disposition: explained, no code change.** A fixed-count `perf stat -e instructions:u`
    probe compared base `66ff7089` with head `20f15a8c`, built from exports.
  - The identical-redraw hash-only routine at 200×50 runs 227.35k instructions per
    iteration on base and 227.39k on head (+0.02%). That path is all line-cache hits and
    never reaches the run cache.
  - A cold `shape_visible` with ligatures on at 80×50, with `FontManager::new` subtracted,
    runs 7.80 M instructions on base and 7.71 M on head.
  - No extra work is done, so the rows are code layout or timing noise, as with 162.4.
- **R2 (should-fix), trust boundary.** The doc on `RunCache::hasher` now states the
  structural bound beyond the random seed: two generations, each holding at most one call's
  runs.
- **R3, the `TagCursor` doc.** It now says zero-width tags are never selected as covering
  a position (only the `first()` fallback can return one), and it cites `finish_merge`.
- **R4, R5:** comment wording fixed.
- **R6:** the scratch test is renamed and its doc corrected (the scratch is per call).
- **R7:** the collision test now checks that entries promoted by move survive the next
  rotation.
- **R8:** the bench doc now says the epochs repeat every 30 frames and that the miss guard
  proves every line misses.

### 162.10 — Colour-agnostic shaping runs (conditional)

**Not scheduled (ruling, 2026-12-11).** The condition is not met: the w124x31
`ligatures_on` row is about 1.04 ms after 162.5.

- **Origin:** 162.2 found harfrust shaping at ~18.5% of the benchmark. Runs split on colour,
  which the shaper never reads (ruling, 2026-12-11).
- **Condition:** scheduled only if, after the re-profile that follows 162.5,
  `shaping_full_redraw/w124x31/ligatures_on` is still above ~1.5 ms in the power-saver
  setting (R6).
- **Scope:** READ-ONLY audit. Can runs split on face- and ligature-relevant properties only,
  with colour applied per cell at vertex build? Report the seams, the risks (for example
  ligatures that span a colour change), and the expected saving.
- **No implementation** without the maintainer's decision.

### 162.C1 — Run-cache bucket allocation (found by the re-profile after 162.5)

- **Surface:** the `RunGeneration` type (`foldhash::HashMap<u64, Vec<RunEntry>>`) and
  `RunCache::{get, insert, rotate}` in `freminal/src/gui/shaping.rs`.
- **Impact:** every cached run costs an extra `Vec` allocation and free, because almost
  every bucket holds one entry. Rotation drops the previous generation, and that is 7.4% of
  `shaping_full_redraw/w124x31/ligatures_on` (1.7% before 162.4).
- **Scope of fix:** the run cache only. One possibility is to store the first entry inline,
  with a rare overflow on collision, or to use hashbrown's `HashTable<RunEntry>` keyed by
  the stored hash. Either removes the per-entry bucket allocation and keeps lookups
  allocation-free.
- **Verification:** the run-cache tests, including the forced-collision test; the gate is
  `shaping_full_redraw` and `shaping_crossframe` at 5%.
- **Scheduling:** approved for this task by the 2026-12-11 ruling, if it stays contained
  (about 40 production lines at most, no new invariant). It is implemented with
  `hashbrown::HashTable<RunEntry>`, where each entry stores its hash. That is +12/−17
  production lines, and `hashbrown` 0.17.2 is now a direct dependency at the version
  already resolved.
- **Done (2026-12-11).** The gate passed.
  - **Setup:** quiet slot 5; battery, power-saver; base `66ff7089`; logs are in
    `/tmp/opencode/quiet-slot-5/`, the `G162*` files.
  - **`shaping_full_redraw`:** w124x31 `ligatures_on` 0.97 ms (−5.3/−5.2%), `ligatures_off`
    −5.5/−4.2%, `ligatures_on_cold` −3.9/−1.1%; w200x50 `ligatures_on` 1.83 ms
    (−6.7/−20.4%), `ligatures_off` −9.0/−7.0%.
  - **Other rows:** no row was over 5% on both passes. `shape_visible/ligatures_on` was
    +2.4/+9.1%, `identical_redraw_hash_only` +6.2/+4.8%, and `partial_dirty` was noisy,
    over 5% on one pass only.

---

## Task 163 — Output-flood CPU against the peers (v0.13.2)

**Goal.** Under a raw output flood, freminal uses no more CPU than WezTerm and Ghostty.
Added on 2026-12-09 from 156.C16.

**What recon changed (2026-12-10).**

- **There is no Task 125 baseline for this workload.** The `throughput` workload (`while :;
  do seq 1 100000; done`) was added on 2026-12-08 (`1a8865e7`, during 156.20). Task 125
  measured only the paced `sustained-output*` workloads, so the stub's "at or below both
  peers as in Task 125" cannot be checked from the documents. Whether the gap is new can
  only be answered by an A/B against an old build.
- **The gap is flood-specific.** freminal stays well below both peers on
  `sustained-output-varying`.
- **Where the per-line work is.** A `seq` line produces three parser outputs: `Data`,
  `CarriageReturn` and `Newline`. Per-line and per-output costs therefore dominate, and
  per-chunk costs are amortised. Since `5a3e1a48`, output dispatch changed from three
  passes over the batch to four steps per output (`internal.rs:616-636`). The per-line
  `Data` vector is re-allocated after `std::mem::take` (`ansi.rs:230`).
- **No benchmark covers the whole PTY-thread pipeline.**
  `bench_sustained_output_at_capacity/seq_200_burst` stops at `handle_incoming_data`. No
  benchmark covers the snapshot build per batch, the channel hop or the wake.
- **Runner:** it has no freminal-only mode for `series` or `confirm`; the terminal list is
  hard-coded at `run-matrix.sh:1122`. Its defaults assume the desktop GPU
  (`PARITY_GPU_PCI`, `PARITY_EXPECTED_RENDERER`).

### 163.1 — Runner: terminal selection and laptop defaults

- **Scope:** `assets/profiling/parity/run-matrix.sh`, its tests under
  `assets/profiling/parity/`, and `Documents/PROFILING.md`.
- **What:**
  - Add `PARITY_TERMINALS`, a space-separated subset of `freminal wezterm ghostty`. It
    defaults to all three and is validated against that set.
  - Document the laptop settings:
    - `PARITY_EXPECTED_RENDERER=any-hardware`;
    - the iGPU's PCI address, or `PARITY_GPU_PCI=none` with
      `PARITY_ALLOW_GPU_UNAVAILABLE=1`;
    - that frames/s on a 60 Hz panel are not comparable with 144 Hz figures.
  - No change to the default behaviour.
- **Tests:** the runner's existing shell tests, plus subset parsing and the rejection of an
  unknown terminal.
- **Verification:** the runner's own test command, plus `cargo xtask lint-markdown`.

### 163.2 — Benchmark: the whole PTY-thread flood pipeline

- **Scope:** `freminal-terminal-emulator/benches/buffer_benches.rs`. Add a new function,
  `bench_flood_pipeline`, and register it.
- **What:**
  - Start from an emulator at 124×31 with the default scrollback already full.
  - Feed `seq`-style output (`N\r\n` lines with increasing numbers) in 4 KiB chunks,
    grouped into batches of 64 chunks (`MAX_PTY_READ_BATCH`).
  - Each batch runs `handle_incoming_data` per chunk, then `build_snapshot()` once,
    mirroring `publish_snapshot`.
  - IDs: `flood_pipeline/seq_batch64` and `flood_pipeline/seq_batch1`.
  - `Throughput::Bytes`.
- **Then (quiet slot):** capture `--save-baseline before_163` on this laptop for this
  benchmark and the parser, handler and snapshot rows named in recon, and record the CPU
  settings.
- **Verification:** the commands above, plus `cargo bench --no-run --all`.

### 163.3 — Laptop A/B against the peers (quiet slot, needs go-ahead)

- **Scope:** no source change.
- **What:**
  1. Build release binaries of `5a3e1a48` (the Task 125 merge) and the integration head.
  2. If the fixture `freminal.toml` contains keys the old build rejects, use that commit's
     fixture for that build, and record the fact.
  3. Run `run-matrix.sh confirm` on `throughput`, first for the head against WezTerm and
     Ghostty, then for the old build alone through `PARITY_TERMINALS`, in the same session
     and with the same CPU settings.
  4. Run the desktop guards as always, with lan-mouse and 1Password stopped.
- **Deliverable:**
  - the confirmed gap against each peer on this machine (paired median delta and 95% CI);
  - whether the old build is lower than the head.
- **Stop:** report. Three outcomes:
  - no material gap on this machine: the task goes to 163.8 and closes;
  - a gap that is not new: go to 163.4 without 163.5;
  - a new gap: go to 163.4 and 163.5.

### 163.4 — Attribution (READ-ONLY, quiet slot)

- **Scope:** no source change.
- **What:**
  - Run `perf record --call-graph dwarf,65528` on `flood_pipeline/seq_batch64` (profiling
    profile).
  - With the maintainer's go-ahead, also attach `perf record -t` to the
    `freminal-pty-consumer-N` thread during a 30 s `throughput` window.
  - Take `perf stat -e instructions:u` per line of output for both.
- **Deliverable:**
  - each stage's share: parser, dispatch, handler and buffer, eviction, snapshot, wake;
  - the top symbols;
  - whether the benchmark reproduces the window profile closely enough to be the fix
    gate.
- **Stop:** report.

### 163.5 — Bisect (only if 163.3 found a new gap)

- **Scope:** scratch worktrees under `/home/fred/GitHub/freminal-bisect-163` (removed
  afterwards); no change to the integration branch.
- **What:**
  - Bisect `5a3e1a48..` over the first-parent PR merges listed in recon: #535, #536, #537,
    #539, #555, #572, #575, #576, #586, #587, #588 and #589, then the v0.13.1 merges.
  - Measure with `flood_pipeline/seq_batch64`, copied into each checkout. Where the
    benchmark's APIs did not exist yet, use a single-window `perf stat` on `throughput`
    instead.
  - Then bisect inside the guilty merge, starting with the recon suspect list: the
    per-output dispatch commits (`d45d9389`, `7b869c20`, `d701e6e2`, `6a348645`,
    `ac76ad31`) and the insert-path commits (`0b1e5c78`, `517338ba` and its follow-ups).
- **Deliverable:** the commit or commits responsible, and the cost each one adds per line.
- **Stop:** report.

### 163.6 — Fix decomposition (orchestrator)

The fixes depend on 163.4 and 163.5, so they are decomposed after those report. They are
written here as 163.6a, 163.6b and so on, each with the full subtask contract and a
`before_163` gate, **before** any implementer is spawned. This is a second-stage
decomposition of an already-activated task, the same pattern as Task 156's Phase 2, and not
a deferred design decision handed to an implementer. Two candidates are already visible from
code:

- removing the per-line `Data` re-allocation after `std::mem::take` (`ansi.rs:230`);
- folding the per-output steps that only need to run once per read back out of
  `process_outputs_at_depth`.

They are confirmed or dropped by 163.4.

### 163.7 — Final matched comparison (quiet slot, needs go-ahead)

- **Scope:** no source change.
- **What:** `run-matrix.sh confirm` on `throughput`, the task head against both peers, on
  this laptop. Also run the steady series for every other workload, so that no workload
  regresses against the integration-branch baseline from 163.3.
- **Target:** at or below both peers. If the target is missed, the residual gap and its
  attribution go to the maintainer.

### 163.8 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `163.CN` entry.

---

## Task 164 — System fallback coverage index (v0.13.2)

**Status: done (2026-12-11).** Subtasks 164.1–164.6 are complete. 164.C1–C3 are closed;
164.C4 and 164.C5 are scheduled as Tasks 166 and 167. Merging into the integration branch is
the orchestrator's step.

**Goal.** Finding the system font that covers a character missing from the primary, bundled
and emoji faces never reads every installed font file. Added on 2026-12-10 from the
font-zoom stall found before the v0.13.1 tag.

**Current state (recon, 2026-12-10).** All references are to
`freminal/src/gui/font_manager.rs`:

- **`find_system_face_for_char` (line 1680):**
  - runs synchronously on the GUI thread during shaping;
  - walks every `fontdb` face with a `Source::File`;
  - reads the whole file with `std::fs::read`, copies it again into an `Arc`
    (`from_owned`, line 263), and tests `has_glyph`.
- **Results are cached in `system_fallback_cache` (line 483):**
  - misses are cached as well;
  - the map is unbounded, so a stream of distinct uncovered codepoints from terminal output
    costs one full walk each (`freminal-trust-boundary`).
- **`rebuild` (line 1074) clears the discovered faces** on every size or line-height change
  made through the settings path. The v0.13.1 fix (#608) covers only `set_font_size` and
  `update_pixels_per_point`.
- **Available APIs:**
  - fontdb 0.24's `Database::with_face_data` memory-maps a face's file, runs a closure, and
    unmaps it. The `unsafe` is inside fontdb (its default `memmap` feature), so freminal
    needs none.
  - swash's `Charmap::enumerate` lists every mapped codepoint, using the same subtable
    choice as today's `has_glyph`.

**Design (decided at activation; R5).**

- **`FallbackIndex`:** for each system face with a file source, in `fontdb` order, the
  face's `(path, collection index)` and its coverage as sorted, coalesced codepoint ranges.
  - A lookup is a binary search per face and returns the first face that covers the
    codepoint, which is the same order semantics as today's walk.
  - It lives in a new module, `freminal/src/gui/font_fallback_index.rs`. It is a separate
    concept from the font manager (`freminal-module-cohesion`), and it keeps the new tests
    out of a 3472-line file.
- **Build:**
  - once per process, on a named background thread (`freminal-font-index`), started when
    the app starts;
  - it scans its own `fontdb::Database::load_system_fonts()`, so it shares nothing with any
    window's database;
  - it is published through an `ArcSwapOption` inside a `FallbackIndexHandle` that the app
    owns and gives to every `FontManager`;
  - it does no GUI-thread locking (`freminal-architecture`).
- **Lookup while the index builds:** use today's walk, so nothing is slower than now. Once
  the index is ready, the walk is never used again in that process.
- **Hit:** read only the winning face's file (once, as today), reuse an existing
  `system_faces` entry for the same `(path, index)`, and cache the result.
- **Cache bound:** `system_fallback_cache` is bounded at **4096** entries and cleared when
  the bound is reached, in the same way as `GLYPH_CACHE_CAP`.
- **Log:** the build's time and face count, once at `info`, with no paths.
- **Not in scope:**
  - picking up fonts installed during a session (restart, as today);
  - persisting the index;
  - sharing the three per-window system `Database` scans (`fonts.rs:263`, `fonts.rs:378`);
  - adding `read-fonts` as a direct dependency (swash is used unless 164.4 shows the build
    is too slow; then it stops for the maintainer).

### 164.1 — `FallbackIndex`: build and lookup

- **Scope:** new `freminal/src/gui/font_fallback_index.rs`, `freminal/src/gui/mod.rs`
  (declare it; `pub` like the sibling modules the benches already use), and tests.
- **What:**

  ```rust
  pub struct FaceLocator { pub path: Arc<Path>, pub index: u32 }

  pub struct FallbackIndex { /* faces: Vec<IndexedFace { locator, ranges: Box<[(u32, u32)]> }> */ }

  impl FallbackIndex {
      pub fn build(db: &fontdb::Database) -> Self;
      pub fn lookup(&self, c: char) -> Option<&FaceLocator>;
      pub fn face_count(&self) -> usize;
  }
  ```

  - `build` visits `db.faces()` in order. It skips faces without a `File` or `SharedFile`
    source, as today. It calls `with_face_data`, enumerates the charmap with
    `swash::FontRef::from_index(data, index)?.charmap().enumerate`, and coalesces
    consecutive codepoints into ranges.
  - A face that fails to parse is skipped, with a `debug` line and no path.
- **Tests:**
  - **hermetic:** a `Database::new()` loaded from the bundled fonts copied into a
    `tempfile` directory as files, so the real mmap path runs;
  - the lookup agrees with `has_glyph` for every codepoint in a sample that includes the
    range edges;
  - the first face in order wins;
  - an uncovered codepoint (U+FFFFF) returns `None`;
  - a corrupt file is skipped;
  - empty databases.
- **Done (2026-12-10):** `font_fallback_index.rs` with 14 tests. Faces whose charmap is
  empty are skipped as well, because a truncated file can parse yet map nothing. See 164.C1.

### 164.2 — `FallbackIndexHandle`: background build, shared per process

- **Scope:** `freminal/src/gui/font_fallback_index.rs`, the app start-up site that creates
  it (`freminal/src/gui/run.rs` or the `FreminalGui` constructor, whichever owns app-wide
  state; record which), the window or widget creation site that hands it to `FontManager`
  (`terminal/widget.rs:3170`), and tests.
- **What:**
  - `FallbackIndexHandle` (an `Arc<ArcSwapOption<FallbackIndex>>`, `Clone`):
    - `FallbackIndexHandle::spawn_system_build() -> Self` starts the named thread;
    - `FallbackIndexHandle::empty()` never becomes ready, for tests and benches;
    - `FallbackIndexHandle::ready(index)` is for tests;
    - `get(&self) -> Option<Arc<FallbackIndex>>`.
  - A failed thread spawn logs a `warn` and leaves the handle empty, so lookups keep using
    the walk.
- **Tests:** an empty handle stays empty, a ready handle returns the index, and a build
  through a test database publishes once.
- **Done (2026-12-10):** the handle and its three tests. Wiring it into app start-up and the
  widget moved to the 164.3 commit, because `FontManager::set_fallback_index` is part of
  164.3 and a stored handle nobody reads would be dead code.

### 164.3 — Use the index in `try_system_fallback`; bound the cache

- **Scope:** `freminal/src/gui/font_manager.rs`, limited to the parts Task 164 owns (see
  "Branch topology and lanes"), plus `FontManager::set_fallback_index(&mut self,
  FallbackIndexHandle)`, which is new and placed beside the `system_*` fields; and tests.
- **What:**
  - In `try_system_fallback`, the checks of the cache and of the already-loaded faces stay.
  - Then, if the index is ready:
    - on `lookup` → `Some(loc)`, reuse a `system_faces` entry whose locator matches, or
      read that one file into a new `LoadedFace`;
    - on `None`, cache the miss.
  - If the index is not ready, use today's `find_system_face_for_char`.
  - `system_faces` entries record their `FaceLocator`.
  - `system_fallback_cache` is cleared when it reaches 4096 entries (a new constant,
    `SYSTEM_FALLBACK_CACHE_CAP`).
- **Tests:**
  - with a ready index over the tempdir faces, an uncovered codepoint does no file read
    (through a read-count seam on the loader);
  - a covered one loads exactly one face, and a second codepoint in the same face loads
    none;
  - without an index, the behaviour matches today's;
  - the cap clears;
  - the #608 tests stay green.
- **Done (2026-12-10):** 6 tests, and the app wiring deferred from 164.2.
  - The handle lives in `StartupState`, which is the `FreminalGui` constructor's
    production-only source. `load` spawns the build; `Default` leaves it empty for tests.
  - The handle reaches `FontManager` through a new parameter on
    `FreminalTerminalWidget::new`.
  - A new helper, `new_terminal_widget_or_exit`, avoids a `too_many_lines` allow.
  - A failed read of the winning face is cached as a miss; the walk never runs once the
    index is ready.

### 164.4 — Benchmark and before/after (quiet slot)

- **Scope:** new `freminal/benches/font_fallback_bench.rs` and its `[[bench]]` entry in
  `freminal/Cargo.toml`.
- **What:**
  - **Fixture:** a tempdir of 200 face files made from the bundled fonts.
  - **Rows:**
    - `fallback_index/build/200_faces`;
    - `fallback_index/lookup/{hit,miss}`;
    - `fallback_lookup/uncovered/{walk,index}`, which is `try_system_fallback` for a new
      uncovered codepoint on a fresh cache, with an empty versus a ready handle. (As built,
      both rows time `FontManager::resolve_glyph`, so they also include the
      primary, bundled and emoji checks, which cost the same in both rows.)
  - Take the "before" figure from the `walk` row on the same fixture, in the same quiet
    session, and record the CPU settings (R6).
  - Also record, once, the real system index's build time and face count on this laptop,
    from the `info` log.
- **Gate:**
  - `index` must be at least 100× faster than `walk`;
  - if the real build exceeds 2 s on this laptop, stop for the maintainer (the `read-fonts`
    question).
- **Ruling (2026-12-10):** the `walk` row reaches the fixture through
  `#[doc(hidden)] pub FontManager::replace_font_database_for_bench`, as `window_bench`
  and `dirty_bench` do. It is never called from production code.
- **Code done (2026-12-10):** the five rows build, and the single-execution `-- --test` smoke
  passes.
  - The `fallback_lookup` rows use plane 16 PUA codepoints. CaskaydiaCove maps plane 15,
    from U+F0001.
  - They clear the caches through a scale-change `rebuild` before each run of at most
    4000 resolutions.
  - Still open: the quiet-slot before/after capture and the real system build time.
- **Capture (2026-12-10 16:09):**
  - *Machine (R6):* on battery, `power-saver` profile (`low-power`), governor
    `powersave`, EPP `power`, a 2.0 GHz frequency cap. Criterion data is saved as
    `after_164` in this worktree.

    | Row                                     | Time      |
    | --------------------------------------- | --------- |
    | `fallback_index/build/200_faces`        | 1.4996 ms |
    | `fallback_index/lookup/hit`             | 12.190 ns |
    | `fallback_index/lookup/miss`            | 528.28 ns |
    | `fallback_lookup/uncovered/walk` (old)  | 5.1624 ms |
    | `fallback_lookup/uncovered/index` (new) | 832.21 ns |

  - *Gate:* `index` is about 6,200× faster than `walk`, well past the 100× gate. **Passed.**
  - *Shaping regression gate:* the `render_loop_bench` shaping groups were run in two
    interleaved passes. The base was the `task-162` tree at `48dce4a8`, which is
    integration plus a bench-only commit; the head was this branch.
    - 11 of 12 rows passed or improved.
    - `shaping_ligatures/shape_visible_partial_dirty_200x50` was flagged: +8.58%
      (p = 0.08, not significant) in pass 1 and +16.69% (significant) in pass 2.
    - The same base binary read 39.17, 37.57 and 48.35 µs across three runs, so the flag
      may be noise. See 164.C2.
  - *Real system index build time and face count:* deferred to 164.5. They come from the
    `info` log of a real app start, which opens a window and needs the maintainer's
    go-ahead. The 2 s `read-fonts` stop and 164.C1 are decided then.

### 164.5 — End-to-end check (needs go-ahead)

- **Scope:** no source change.
- **What:**
  - With `--frame-times` on this laptop, print a never-seen uncovered codepoint, then a
    screen of Nerd Font icons and CJK, before and after the change.
  - Zoom in and out three times through the settings path, which exercises the `rebuild`
    clear.
- **Deliverable:** the first-use frame times, and the zoom frame times, against the
  540–824 ms recorded before v0.13.1.
- **Done (2026-12-11, about 13:45 MST):**
  - *Machine:* on AC, `power-saver`, 2.0 GHz cap.
  - *Builds:* the frame-times builds of `7e7e61bd` (before) and `b326a969` (after).
  - *Artifacts:* `/tmp/opencode/desktop-1/w164.5-{before,after}-*`, from the runbook
    `RUNBOOK.md` and the analyser `analyze-164.5.py`.

  | Step                           | Before slowest frame          | After slowest frame          |
  | ------------------------------ | ----------------------------- | ---------------------------- |
  | First use of U+13000           | 115.7 ms (shaping 108.4)      | 8.8 ms (shaping 0.6)         |
  | Screen of Nerd icons and CJK   | 147.7 ms (shaping 142.0)      | 42.8 ms (shaping 36.7)       |
  | Each settings Apply or preview | 223–236 ms (shaping 0.2)      | 222–238 ms (shaping 0.2)     |

  - The Apply and preview frames are spent in `egui_other`, not shaping, and they are the
    same in both builds. They are outside Task 164's code path; see 164.C5.
  - *Real system index:* built in 438.6 ms over 4770 faces, under the 2 s stop, so the
    `read-fonts` question does not arise.
  - *Maintainer's observations:*
    - In the after build, new text in the grid did not show until he moved the pointer
      over the grid (164.C4).
    - Both builds resize the text twice, once for the preview and once on Apply (164.C5).

### 164.6 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `164.CN` entry.

- **Done (2026-12-11):** the reviewer found nothing blocking; it reported 2 should-fix and
  6 nits.
  - **R1, fixed:** a test checks that two windows' font managers share the one app index.
    The test fixture now builds widgets through the production helper.
  - **R2, fixed:** a test checks that a face loaded by the walk and the index name the
    same locator, and that the face is reused with no file read.
  - **R3, fixed:** the walk accepts `SharedFile` sources, as the index does; there is a
    test for it.
  - **R4, fixed:** the reference lookup in the index test parses each face once.
  - **R5, fixed:** one database seam; the test-only setter is gone.
  - **R6, fixed:** the bench builds the ready index once.
  - **R7, fixed:** the plan's row wording now says the rows time `resolve_glyph`; the
    markdown lint passes.
  - **R8:** became 164.C3 and was fixed.
  - 164.5 ran afterwards; its findings are 164.C4 and 164.C5.

### Cleanup entries

- **164.C1 — Index build cost on a malformed format-12 `cmap`.**
  - *Surface:* review of 164.1. `FallbackIndex::build` uses swash's `Charmap::enumerate`,
    which walks every codepoint of each format-12 group, `start..=end`. Codepoints above
    U+10FFFF are dropped, but they are still iterated.
  - *Impact:* a malformed installed font with a group spanning up to 2^32 codepoints makes
    the background build take a very long time. It never blocks the GUI, because lookups
    use the walk until the index is ready. Only installed system fonts are indexed, never
    bytes from terminal output.
  - *Fix and approach:* clamp each group to U+10FFFF before iterating. That needs either
    our own format-12 group reader or `read-fonts`, which is the same question the 164.4
    build-time gate raises.
  - *Verification:* a synthetic font with an oversized group builds in bounded time.
  - *Scheduling:* decided together with the 164.4 build-time gate (the `read-fonts`
    question goes to the maintainer there). Until then, record the measured build time.
  - **Closed (2026-12-11):** the real build took 438.6 ms over 4770 faces, about 92 µs per
    face on average.
    - The `info` log has no per-face timings, but one pathological format-12 group would add
      seconds, and the total rules that out on this machine.
    - The residual risk is a single malformed font installed later. It costs only
      background-thread time; until the index is ready, lookups use the walk.
    - That risk is accepted; reopen the entry if a slow build is ever reported.
- **164.C2 — `partial_dirty_200x50` gate flag.**
  - *Surface:* the 164.4 quiet slot (2026-12-10). In pass 2,
    `shaping_ligatures/shape_visible_partial_dirty_200x50` read +16.69% (significant); in
    pass 1 it read +8.58% (p = 0.08). The same base binary read 39.17, 37.57 and
    48.35 µs across three runs.
  - *Impact:* none known.
    - The timed routine reshapes one edited ASCII row. The Task 164 code it can reach is
      the one-line `SystemFace` indirection in `loaded_face`.
    - `try_system_fallback` runs only in the untimed setup: there, `FontManager::new` has an
      empty handle, so the walk runs exactly as on base.
    - A layout shift from the new `FontManager` field is the only other candidate.
  - *Approach:* decide whether the flag is noise or real by two checks.
    1. **Instruction counts**, which are insensitive to contention. `perf stat` over a
       whole Criterion process cannot isolate this row, because its per-batch setup
       (`FontManager::new` plus a full-screen priming shape) dwarfs the timed routine.
       Use a scratch probe outside the repository instead:
       - Copy each tree with `git archive` into `/tmp/opencode/c2/{base,head}`: base is
         `48dce4a8`, head is the branch tip. The base copy and its bench build
         (`/tmp/opencode/c2/base-target`) already exist.
       - In each copy, gate `main` of `render_loop_bench.rs` on an environment variable
         `C2_PROBE=<K>,<0|1>`. With it set, run the row's setup K times; when the flag is
         `1`, also run its routine once after each setup.
       - Run each mode five times:
         `perf stat -x, -e instructions:u -r 5 env C2_PROBE=200,0 <binary>` and the same
         with `C2_PROBE=200,1`.
       - Per-routine instructions = (mode `1` - mode `0`) / 200, for base and head.
    2. **Alternated timing** (in a quiet slot). The binaries are the two probe builds,
       which are full `render_loop_bench` binaries made with the same toolchain and
       target directory. Without `C2_PROBE` set they run Criterion as usual.
       - Base: `/tmp/opencode/c2/probe-base` (sha256 `8b0725cb...bec930`).
       - Head: `/tmp/opencode/c2/probe-head` (sha256 `ca43950c...e7f7c7`).
       - Run:
         `for i in 1 2 3 4 5; do for t in base head; do CRITERION_HOME=/tmp/opencode/c2/crit-$t-$i /tmp/opencode/c2/probe-$t --bench 'shaping_ligatures/shape_visible_partial_dirty_200x50$' --measurement-time 10 --sample-size 50; done; done`
       - Base and head alternate, ten runs in total. Compare the medians.
  - *Verdict rule:* if instructions differ by under 1% and the alternated medians overlap,
    it is noise and the entry closes. Otherwise it is real: attribute it (`perf record` on
    the probe) and report to the orchestrator. Do not fix it without the orchestrator's
    decision.
  - *Instruction counts (2026-12-11), done:*
    - `perf stat -e instructions:u`, K = 200, two rounds (`-r 5`, then `-r 10`).
    - The scratch sources are in `/tmp/opencode/c2/{base,head}` and the probe main in
      `/tmp/opencode/c2/probe.rs`.
    - Per routine, base then head: 367k then 282k in round 1, and 240k then 243k in
      round 2.
    - The whole setup-plus-routine total agrees within 0.01% in both rounds (13.770e9
      against 13.768e9, then 13.762e9 against 13.761e9).
    - Resolution is about ±15% per routine, because setup noise (±0.05% of 13.7e9) is
      divided by 200. Within that, head executes no more instructions than base.
    - *Verdict:* no instruction-count evidence of a regression. The alternated timing half
      gives the final verdict.
  - *Alternated timing (quiet slot 2, 2026-12-11):*
    - *Settings:* on AC with `power-saver`. The probe sha256 sums matched those above.
    - *Medians over five runs:* base 48.20, 45.36, 43.00, 46.63 and 45.54 µs; head 41.91,
      56.94, 50.23, 48.24 and 47.11 µs.
    - Head is typically +5.9%, but the ranges overlap and head is more erratic.
  - **Closed (2026-12-11): noise, borderline.** The instruction counts show no extra work,
    and the timing ranges overlap. The scratch directory `/tmp/opencode/c2` was deleted.
- **164.C3 — `freminal-bench-table` does not list `font_fallback_bench`.**
  - *Surface:* the 164.6 review.
  - *Impact:* an agent changing system font fallback is not pointed at
    `freminal/benches/font_fallback_bench.rs` or its rows.
  - *Fix:* add the file and its five rows, `fallback_index/build/200_faces`,
    `fallback_index/lookup/{hit,miss}` and `fallback_lookup/uncovered/{walk,index}`, to
    `.opencode/skills/freminal-bench-table/SKILL.md`, under font fallback.
  - *Verification:* `cargo xtask lint-markdown`.
  - *Scheduling:* this branch; the orchestrator approved editing the skill file.
  - **Fixed (2026-12-11)** in the 164.6 review-fix commit.
- **164.C4 — Grid text not shown until the pointer moves (164.5 observation).**
  - *Surface:* the 164.5 after run. The maintainer could not say at which step it
    happened. The evidence comes from the frame-times logs, read only, with the main window
    and the settings window separated by `window_id`.
  - *Evidence 1 — output bursts:* every burst got a frame that rebuilt the terminal
    promptly.
    - The U+13000 frame came 14 ms after its marker, and the icons/CJK frame 50 ms after.
    - The main-window frames that followed until the next burst have `vertex_us = 0`: the
      snapshot did not change, so no output arrived after the drawn frame.
    - So there is no lost PTY wake for the output steps.
  - *Evidence 2 — font changes:*
    - Every font change (preview or Apply) is drawn by a 222–238 ms main-window frame with
      `present = "partial"` that rebuilds every instance (`vertex_us` about 5 ms).
    - A second `partial` frame follows 5 ms later.
    - Then, 1–3 s later, comes a `present = "full"` frame with no content change
      (`vertex_us` about 40 µs, `shaping_us` 2–3). That is the pattern of a pointer move.
    - **The same sequence is in the before build** (frames 175–177, 207–209, 236–238,
      261–263, 296–298).
  - *Interpretation, not confirmed:*
    - A frame that changes every glyph is presented as partial, and the screen is only fully
      updated by the next full present, which a pointer move triggers.
    - That matches "new text does not show until the pointer is over the grid".
    - A font metrics change is a global damage trigger (`freminal-damage-model`), so a
      partial present there is suspect.
    - The logs record only partial or full, not the present region, so whether the region
      left rows stale is unproven.
  - *Task 164's paths:* none of them touches repaint or damage.
    - `FallbackIndexHandle` publishes once, before the first frame (log 20:47:42.279; first
      frame 42.329).
    - `try_system_fallback` returns glyph choices only.
    - `new_terminal_widget_or_exit` and `StartupState` affect only construction.
  - *Verdict:* not attributable to Task 164 on this evidence. The most likely cause is a
    pre-existing damage or present-region gap on the font-change frame, present in both
    builds.
  - *Next step:* reproduce headless, if the damage or present-region decision for a
    font-size rebuild can be driven by a test, and assert that it is `Full`. Otherwise
    take a desktop run with damage-region logging.
  - Do not fix without the orchestrator's decision.
  - **Scheduled (2026-12-11, maintainer decision):** Task 166, v0.13.2.
- **164.C5 — Font size applied twice, and a ~230 ms `egui_other` stall on each change
  (pre-existing).**
  - *Surface:* 164.5. Both builds resize the text twice for one change: once while the
    size is typed (the Settings preview) and again on Apply.
  - *The stall:* each resize costs 222–238 ms in `egui_other` with shaping at 0.2 ms, the
    same in both builds.
  - *Confirmed by reading code:*
    - Each font change calls `fonts::setup_font_files` (`FreminalTerminalWidget`,
      `apply_config_changes`, or `flush_egui_fonts_if_dirty` on the next frame).
    - With the default `FontConfig` (`enable_emoji_fallback: true`), it runs
      `emoji_fonts::add_emoji_fallback`. That builds a new `fontdb::Database`, calls
      `load_system_fonts()` (4770 faces here), then `std::fs::read`s candidate files.
    - With a user font family set, `find_system_font_by_name` does a second full
      `load_system_fonts()`.
    - `add_last_resort_system_fonts` reads fixed fallback files.
    - `ctx.set_fonts` then rebuilds egui's chrome font atlas.
    - The system scan is the likely bulk of the 230 ms. The split against `set_fonts` is
      not measured.
  - *Fix options:*
    - Resolve the chrome emoji and named-font data once per process, or reuse the cached
      `FontDefinitions` data when only the size changes. A size change does not alter
      which faces egui needs.
    - Separately, decide whether the preview should resize the grid at all, or only Apply
      should.
  - *Verification:* the Apply and preview frames fall well below 50 ms in a `--frame-times`
    run, and the existing font tests pass.
  - **Scheduled (2026-12-11, maintainer decision):** Task 167, v0.13.2.

---

## Task 165 — Fuzzing review: time, load and coverage (v0.13.2)

**Goal.** Base the nightly fuzz job on measurements from its own runs. Added on 2026-12-10
(maintainer request), after the first week of full nightly runs. The maintainer asked four
questions:

- **(a)** Is each target getting the right share of the time?
- **(b)** Does the session need to be this long? The machine that runs it, fredhub, raises
  drive-temperature alerts during the run.
- **(c)** Do the targets cover what v0.13.0 and v0.13.1 added?
- **(d)** Anything else that is relevant.

**Current state (2026-12-10).**

- **The run.** `fuzz-nightly.yml` is dispatched daily at 01:00 UTC by github-ci-exporter's
  scheduler. It runs on fredhub, a self-hosted runner, with `--on-crash keep-going`, 8 fork
  workers and a 300 min job timeout. It pulls the persistent corpus first and minimises,
  commits and pushes it at the end.
- **The time plan.** `fuzz/nightly-plan.txt` totals 200 min. Its weights come from a single
  long run on 2026-10-18, before most of the v0.13.0 and v0.13.1 work landed.
- **The data.** Seven complete runs (2026-12-04 to 2026-12-10, about 3.5 h each) are the
  first data set. Earlier dispatches were skips that lasted seconds.
- **The 11 targets:**
  - `ansi_parser`, `terminal_state`, `terminal_state_host_media`;
  - `kitty_graphics_parse`, `sixel_parse`, `osc99_parse`, `base64`, `compact_row`;
  - `config_toml`, `layout_toml`, `frec_parse`.
- **Not in this repository.** The runner's systemd unit and the scheduler live in
  `fredsystems/nixos` (`hosts/linux/fredhub/configuration.nix`,
  `modules/monitoring/master/github-ci-exporter.nix`, and the alert rules under
  `modules/monitoring/master/alert-rules/`). Task 165 reads them, and proposes any change to
  them to the maintainer; it does not edit that repository.

**Approach.** Measure and audit first (165.1–165.3), then put one proposal to the maintainer
(165.4). The implementation subtasks are decomposed from his rulings (165.5). It is the same
two-stage pattern as Task 163.

### 165.1 — Per-target time and yield from the nightly runs (READ-ONLY)

- **Scope:** no file changes. Read the seven complete runs with `gh run view --log` (and
  the `fuzz-nightly-findings` artifacts, where present), the corpus repository's history
  (`cargo xtask fuzz-corpus pull` into a scratch directory under `/tmp/opencode`, read-only
  afterwards), `fuzz/README.md`, `fuzz/nightly-plan.txt`, and the workflow.
- **Deliverable, per target and per run:**
  - planned minutes, actual minutes, and any scaling for a late start;
  - executions per second;
  - `cov` and `ft` at start and end, and the share of the growth in the last quarter of the
    run (the metric `nightly-plan.txt` is tuned on);
  - corpus file count and bytes before and after the push's minimisation;
  - findings (crash, OOM, timeout, slow unit), deduplicated across runs.
- **Also per run:** the time spent outside fuzzing (toolchain and build, corpus pull,
  minimisation and push), and the run's start and end times against the 08:00 UTC window.
- **The answer to (a):** which targets have plateaued over the seven runs (no new `cov` or
  `ft` across nights), which are still growing, and how many minutes the current plan gives
  to each. Report it in this section as a table.
- **Stop:** report. No changes.

### 165.2 — Disk load on fredhub (READ-ONLY)

- **Scope:** no file changes. Read the workflow, `xtask`'s fuzz modules, the libFuzzer
  options the job passes, `fuzz/README.md`, and the fredhub runner and alert-rule
  configuration in `~/GitHub/nixos`.
- **What:** list every source of disk writes during a run, with where it writes and, from
  the logs and the code, roughly how much:
  - fork mode's per-job temporary directories and the inputs it writes and merges back
    (`TMPDIR`);
  - corpus growth, and the minimisation (`-merge`) at the end;
  - artifacts, logs and `fuzz/target` builds;
  - whatever else turns up.
- **Heat: the maintainer's observations (2026-12-10).**
  - The drive-temperature warning usually arrives 30–45 minutes after fuzzing starts.
  - The cause may not be disk writes at all: fredhub's case is poorly ventilated, and the
    CPU at about 95 °C under the 8 fuzz workers may be heating the whole case, drives
    included.
  - So identify which alert fires (its rule and threshold). Then use the Prometheus
    metrics for fredhub over the seven runs (read-only HTTP API queries; find the server
    and metric names from the monitoring configuration in `~/GitHub/nixos`) to line up, per
    run:
    - CPU temperature and load;
    - drive temperature;
    - disk write rate;
    - the run's phases (build, each target, minimisation).
  - Conclude whether the drive heat follows CPU heat, disk writes, or both. Run no query
    that writes or changes anything on the monitoring side.
- **The answer to (b), in part:**
  - whether the heat is driven by the CPU (worker count, session length, duty cycle) or by
    the disk;
  - independently of that, which writes could move to `tmpfs`, be batched, or be avoided.
    Cutting unnecessary disk load is worth doing even if it is not the cause of the heat.
    For each mitigation, give the memory it would cost on fredhub.
- **Stop:** report. Any measurement on fredhub itself needs the maintainer's go-ahead.

### 165.3 — Coverage-gap audit against the v0.13.x surface (READ-ONLY)

- **Scope:** no file changes. Read every fuzz target and its harness code in `fuzz/src`,
  the dictionaries in `fuzz/dict`, the seeds in `fuzz/seeds`, and the code the targets
  drive.
- **What:**
  1. **List the untrusted-input surfaces.** List every place freminal acts on bytes from
     terminal output, a file, or another process (the `freminal-trust-boundary` list). Add
     the surfaces v0.13.0 and v0.13.1 added or changed: the CSI router (Task 128); the kitty
     wire infrastructure (129: APC/OSC/DCS caps, base64); the reverse path (130:
     XTGETTCAP, DECRQSS, DA, the bounded reply queue, tmux passthrough); the colour spec
     parser (132); OSC 99 (138); OSC 22 (139); SGR and underline parsing (140); Unicode
     width and segmentation (134); graphics placement and deletion (135, 136); keyboard
     protocol queries and modes (137); and the shell-integration OSCs (133, 1338, 7).
  2. **Map each surface to the targets that reach it.** Where the tooling allows, use a
     source-based coverage report of the current corpus (`cargo fuzz coverage` per target).
     If the fuzz dev shell lacks the tooling, this stops for the maintainer under
     `flake-dev-shell-discipline`; the audit falls back to reasoning from the harness code
     and marks each result "unmeasured".
  3. **Check the dictionaries and seeds.** Do they contain the tokens for the new sequences
     (the CSI prefix and intermediate forms, kitty keyboard queries, the OSC numbers above,
     XTGETTCAP names, the placement keys)?
- **The answer to (c):** a table of surfaces, the targets that reach them, measured or
  reasoned coverage, and the gaps ranked by trust-boundary risk. Each gap gets a proposed
  remedy: a new target, a harness extension, or seeds and dictionary tokens only.
- **Stop:** report.

### 165.4 — Proposal to the maintainer (orchestrator)

- **What:** from 165.1–165.3, one proposal with a recommendation on each point:
  - **(a)** a new `nightly-plan.txt`, with the per-target minutes and their reasons;
  - **(b)** the session length and cadence: a shorter nightly, a rotation that runs
    different targets on different nights, or a short nightly plus a weekly long run. Also
    the worker count, and the disk-load mitigations from 165.2, including any change to the
    runner's unit in `fredsystems/nixos`, which the maintainer makes himself;
  - **(c)** new targets and harness extensions, in priority order, plus dictionary and seed
    additions;
  - **(d)** anything else 165.1–165.3 surfaced, for example:
    - a committed report script, so future retunes do not repeat 165.1 by hand;
    - the noise in the findings issue and how it is deduplicated;
    - the growth of the corpus repository;
    - the value of the advisory `fuzz-smoke` job;
    - how long `fuzz-replay` adds to required CI;
    - the nightly toolchain pin.
- **Stop:** for the maintainer's rulings. Nothing is implemented before them.

### 165.5 — Implementation decomposition (orchestrator)

After the rulings, the implementation subtasks are written here as 165.5a, 165.5b and so on,
each with the full subtask contract. Expected shapes:

- a time-plan change to `nightly-plan.txt` and `fuzz/README.md`;
- workflow and `xtask` changes for the cadence, the worker count and `TMPDIR`;
- one subtask per new target, following `fuzz/README.md` "Adding a new target", each with
  seeds, dictionary tokens, a `fuzz-replay` entry and a short local run;
- dictionary and seed additions to existing targets;
- documentation.

### 165.6 — Verification run (needs go-ahead)

- **What:** one `fuzz-nightly.yml` dispatch with the new plan, using `window: none`, at a
  time the maintainer chooses.
- **Deliverable:** the 165.1 metrics for that run, compared with the seven-run baseline,
  and whether the drive-temperature alert fired.

### 165.7 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `165.CN` entry.

---

## Task 166 — Full present after a font change (v0.13.2)

**Goal.** The grid never shows stale or blank content after a font change. Added on
2026-12-11 (maintainer decision) from 164.C4; re-scoped the same day after the first audit
and the maintainer's repro (below).

**Repro (maintainer, 2026-12-11; also on `main`, so pre-existing).**

1. Open Settings. It is a separate OS window and has focus.
2. Change the font size and press Apply.
3. The main window's grid is cleared, but no content is drawn.
4. It stays blank until the pointer enters the main window. Then everything draws.

**Cause (found 2026-12-11, 166.1 pass 3).** The blank is not caused by the font change, by
focus, or by the compositor.

- Apply always queues a window-shader *clear* when no shader is configured.
- On the next frame:
  - the pre-pane callback creates the window FBO for that pending clear;
  - the panes therefore draw into the FBO;
  - the post callback then destroys the FBO without compositing it.
- The grid's pixels for that frame are lost, and nothing redraws them until a later
  full repaint (for example, focus returning when the pointer enters).

The details are in 166.1, pass 3.

**Finding (164.C4, from the 164.5 frame logs).**

- After a font-size change through Settings (the preview while typing, or Apply), the
  frame that rebuilds every glyph is presented as a *partial* update. A full present follows
  1–3 s later, when something else triggers one, such as a pointer move.
- It happens in both the old build (`7e7e61bd`) and the 164 build, so Task 164 did not cause
  it.
- Not yet proven: the logs do not record the present region.

**Decided at activation.** A change of font size, font family, line height or DPI changes
every cell's geometry. Under `freminal-damage-model` it is a **GLOBAL** trigger, so `Full`
is correct here: this is not a case for bounding.

### 166.1 — Audit (READ-ONLY; done 2026-12-11, two passes)

**Pass 1: damage.** The premise that a partial present leaves rows stale is not supported.

- Every font, size, zoom and DPI change clears the atlas and invalidates the content
  (`actions.rs:169`, `invalidate_all_pane_atlases`). The next `show()` runs a full rebuild
  (`decide_full_rebuild`, `widget.rs:2635`).
- That rebuild reports `Region(pane_rect)` (`pane_damage_for_full_rebuild`,
  `widget.rs:2674`).
- `pane_rect` comes from the pane layout, not from the cell size (`widget.rs:3458`;
  `app_impl.rs:2591-2649`). So the old and new grid extents both lie inside it, and the
  bound is complete.
- The "full present 1–3 s later" in the 164.5 logs is a rebuild frame, not a no-change frame
  (`vertex_us` 36–50, against 0 for a plain pointer frame). It fits the main window getting
  OS focus back:
  - Hyprland focuses the window under the pointer;
  - `focus_changed` forces `Full`;
  - the cursor goes from hollow (`unfocused_style`) to solid.

**Pass 2: the repro (what can withhold the content frame).** Read only; nothing was run.

- **Chain.** These steps were verified by reading:
  - Apply requests a repaint of every window, plus one more 50 ms later
    (`settings_dispatch.rs:194-197`).
  - In main frame A:
    - `size_window_panes` sends `InputEvent::Resize` at once. Nothing settles or defers
      it for the active tab; that happens only for hidden tabs (`hidden_sizing.rs:562`).
    - The frame then loads the pre-reflow snapshot (`app_impl.rs:3249`).
    - It does a full rebuild, uploads the whole atlas and all instance buffers
      (`gpu.rs:1026`, `2569-2625`, `1089-1175`), and presents `Partial`.
  - On the PTY side:
    - the reflow publish returns `Repaint` (`pty.rs:226`);
    - it is not gated by pane visibility (`pty.rs:318-334`);
    - it wakes the owning window with `request_repaint_after(wid, 0)` (`pty.rs:1694`).
  - In the windowing layer:
    - `request_throttled_frame` schedules the frame (`event_loop.rs:1680-1711`);
    - `take_due` spends the deadline, then calls `request_redraw`
      (`event_loop.rs:1727-1736`);
    - nothing depends on focus: `Focused` and `Occluded` only record state.
- **Ruled out by reading:**
  - a re-clear of the atlas after the rebuild (every clear site runs before `show()` and
    pairs with `invalidate_content`);
  - a mismatch between the atlas texture and `GlyphAtlas::size()`;
  - a cursor-only draw from a slot that was never uploaded (frames A and B both rebuilt);
  - egui multi-pass (nothing calls `request_discard`);
  - the pane-visibility wake gate;
  - deferral of the active-tab resize;
  - `follow_up_frame.rs`, which does not take part in resize at all.
- **Most likely cause (H1, inferred): the Wayland frame-callback gate.**
  - Every presented frame calls `window.pre_present_notify()`
    (`freminal-windowing/src/egui_integration.rs:812, 817`).
  - After that, winit 0.30 (`platform_impl/linux/wayland/event_loop/mod.rs:486`,
    `wayland/state.rs:376-395`) holds every `RedrawRequested` until the compositor sends
    `wl_callback.done`.
  - If Hyprland does not complete frame B's callback for the unfocused window, every later
    wake is held: the reflow snapshot, the shell's SIGWINCH redraw and the 50 ms
    follow-up.
  - A pointer entering the window makes Hyprland repaint, which releases the callback. That
    matches the log: no main-window frames after B until the pointer enters, then one
    rebuild frame.
  - The frame watchdog's `on_frame_withheld` (`app_impl.rs:1462`) only does non-egui work.
    It never re-requests a frame or recovers the callback.
- **Alternative (H2, inferred): swap damage that does not cover the grid.**
  - `swap_buffers_with_damage` (`gl_context.rs:458-469`) is sent a rect list that can be
    narrower than the redraw box (`frame_paint.rs`, `swap_damage_rects`).
  - If the compositor takes A's or B's damage to cover less than the grid, it shows the
    cleared, unrepainted pixels. A commit with empty damage may also never get a
    frame-done (which leads to H1).
- **Not settled by the code.** Two things remain unexplained:
  - Frames A and B both drew glyphs, so a blank grid means the compositor did not show
    their pixels (H2), or showed a buffer this trace does not account for.
  - Whether Hyprland withholds frame-done (H1) is compositor behaviour.
- **No headless reproduction.** The frame-callback gate lives in winit and the compositor,
  and the offscreen harnesses have neither. A unit test can pin the damage of the
  font-change frame (already `Region(pane_rect)`), but it would pass on the current code.

**Desktop repro with logging (needs the maintainer's go-ahead).**

- **Build:** a `frame-profiling` build of the integration head.
- **Run:**
  - `WAYLAND_DEBUG=1`, with stderr to a file;
  - `RUST_LOG='warn,freminal::frame_times=debug,freminal_windowing::frame_profiling=debug'`.
- **Steps:**
  1. Do the repro once.
  2. Keep the pointer outside the main window for about 5 s.
  3. Take a screenshot of the blank main window (`grim -g`).
  4. Move the pointer in.
  5. Repeat once with the Settings window placed so it does not overlap the main window.
- **What decides it:**
  - Use the main window's `wl_surface` id.
  - H1 holds if, after frame B's `wl_surface.frame` and `commit`, there is no
    `wl_callback.done` until `wl_pointer.enter`. A `done` followed by no frame would refute
    it.
  - H2 holds if the `wl_surface.damage_buffer` rects sent with A's or B's commit do not
    cover the grid.
  - The `frame_times` lines line up the commits with frames A, B and C.

**Pass 3: the desktop run (2026-12-11 22:55–22:56 UTC).**

- **The run:**
  - integration-head `frame-profiling` build `7e7e61bd`, hermetic fixture, Hyprland;
  - one Apply, with the windows tiled and not overlapping (`hyprctl`: main at
    `[14,588]`, Settings at `[14,48]`, both 937x522), so occlusion plays no part;
  - artifacts in `/tmp/opencode/desktop-1/w166-20261211-155539/`.
  - The screenshots were deleted after they were read (R9). Only their checksums
    and contents are recorded here.
- **Sequence.** The main surface is `wl_surface#27`. The Settings surface is
  `wl_surface#41`.
  1. **22:56:04.9–05.1:** the size "14" is typed in Settings.
  2. **22:56:06.217, main frame 101:**
     - This is the debounced font preview: `egui_pass` 941 ms, vertex 17 ms, `partial`.
     - Commit with `damage_buffer(0, 0, 937, 522)`, the whole surface.
     - `wl_callback#40.done` arrives 5 ms later.
  3. **22:56:06.226, frame 102:**
     - `partial`, with `damage_buffer(7, 39, 923, 476)`, which is exactly the pane.
     - `wl_callback#50.done` arrives 16 ms later.
     - Screenshots at 15:56:06.8, 07.7 and 08.5 show the grid **drawn at the new size**.
  4. **22:56:08.820:** the Apply click is released (`wl_pointer` button on `#41`).
  5. **22:56:08.891, main frame 103:**
     - `present = "full"`, `shaping_us` 5, `vertex_us` 29, `gl_submit_us` 25 233.
     - Full-surface damage; `done` arrives 30 ms later.
     - From the 15:56:09.3 screenshot to the end of the run (15:56:48), the grid is
       **blank**: background only, menu bar intact.
  6. Frame 104 (22:56:08.92) and frame 105 (22:56:40) are `present = "none"`.
  7. The pointer and keyboard left Settings at 09.35 and never entered the main window
     again, so nothing redrew it.
- **Verdict:**
  - **H1 is refuted.** Every main-surface commit had its `wl_callback.done` within 30 ms.
  - **H2 is refuted.** Every `damage_buffer` covered the grid.
  - The font change itself (the preview) drew correctly.
  - **The Apply frame blanked the grid.**
- **Mechanism (verified by reading):**
  - `apply_config_state` sets `window_post.pending_shader = Some(None)` on every Apply
    when `config.shader.path` is `None`, whether or not a shader was ever active
    (`settings_dispatch.rs:431-437`). The shader-path revert does the same at `:1268`.
  - On the next main frame:
    1. The pre-pane callback runs because `pending_shader.is_some()`
       (`app_impl.rs:3083-3086`). It calls `ensure_fbo`, which creates the window FBO,
       so `is_active()`, which is `fbo.is_some()` (`gpu.rs:3010`), becomes `true`.
    2. Each pane's callback therefore renders into that FBO
       (`widget.rs:4698-4715`).
    3. The post callback (`app_impl.rs:3852-3911`) takes `Some(None)` and calls
       `clear_shader` (`gpu.rs:3232`). That destroys the FBO, so `is_active()` is false
       and no post pass composites the FBO to the screen.
  - The frame presents in full (`shader_recomposites`): the windowing clear and the
    chrome, but no grid.
  - `gl_submit` of 25 ms is the passthrough shader recompiling.
  - The follow-up frame that `follow_up_frame.rs:97` requests for the hand-off finds no
    content change, so its damage is `None` and it presents nothing.
  - The blank stays until a full repaint, which is why the pointer entering (focus
    change, `Full`) fixed it in earlier sessions.
- **Scope of the bug.** It is not specific to font changes. Any Apply with no shader
  configured, and a shader-path revert, blank every terminal window's grid for one
  frame. The blank stays on screen whenever nothing redraws afterwards.
  - An Apply while a shader *is* active loses the same frame: the panes draw into the
    FBO, and `clear_shader` destroys it before compositing.
  - 164.C4's "full frame 1–3 s later" was most likely this Apply frame.

### 166.2 — Fix: process a pending shader clear before the panes draw

- **Scope:**
  - `freminal/src/gui/app_impl.rs`, the pre-pane window-post callback (~3077-3111) and
    the post callback (~3852-3911);
  - `freminal/src/gui/renderer/gpu.rs` (`WindowPostRenderer`), for one new method and
    its tests;
  - `freminal/src/gui/settings_dispatch.rs:431-437`.
- **What:**
  1. Add `WindowPostRenderer::prepare_for_pane_draws(gl, w, h)`, called from the pre-pane
     callback in place of its inline body:
     - a pending clear (`Some(None)`) is taken there: `clear_shader` if the renderer is
       active, otherwise it is dropped. Nothing creates the FBO for a clear;
     - a pending compile (`Some(Some(_))`), or an active shader, keeps today's
       `ensure_fbo` and clear.
     - The pre-pane callback is still registered while a clear is pending.
     - The post callback is unchanged apart from now never seeing `Some(None)`; its
       `None` arm stays as a safe no-op path.
     - The panes then draw to egui's framebuffer on the clearing frame, and the frame
       is already `Full`.
  2. In `apply_config_state`, queue `Some(None)` only when the old config had a shader
     path. This removes a needless 25 ms passthrough recompile on every Apply. The
     orchestrator may drop this half under R8; part 1 fixes the bug on its own.
- **Size (R8):** about 30–40 lines plus tests, with no new type and no new invariant
  beyond "a clear never creates the FBO".
- **Tests:**
  - `WindowPostRenderer` unit tests on the recording GL facade:
    - a pending clear with no FBO leaves `is_active()` false and creates no
      framebuffer;
    - a pending clear with an active FBO deactivates before the pane draws;
    - a pending compile still activates.
    - The first of these fails against today's pre-pane logic, re-expressed in the
      same test, and is the regression test.
  - An `apply_config_state` test: Apply with no shader before and after queues no
    pending shader.
  - If the GL pixel harness can drive the window-post path, add a capture: grid pixels
    present on the frame that consumes a clear. Otherwise record that it cannot reach it.
- **Verification:** the standard three commands and `cargo xtask check-windows`. No
  benchmark gate: no damage or render-loop path changes.
- **Manual check (166.3):** Apply in Settings with the pointer kept outside the main
  window. The grid stays drawn. Also test with a shader configured and then removed.
- **Done (2026-12-11, `fd4dfe19`).** The commit adds `WindowPostRenderer::prepare_for_pane_draws`
  and `request_shader_clear`, with eight recording-GL tests and two `apply_config_state`
  tests.
  - A temporary revert to the old logic fails four of them, including both pending-clear
    tests.
  - **No pixel-harness test.** `pixel_harness.rs` drives only `HeadlessRenderer` into the
    offscreen default framebuffer. It has no `WindowPostRenderer`, no egui painter and no
    pane paint callback, and the choice of render target lives inside that callback
    (`widget.rs`). A capture would have to re-implement that choice by hand.
  - No benchmark gate: no `freminal-bench-table` row covers these paths.
  - **Deviations from the contract (166.4 R7):**
    - `prepare_for_pane_draws` takes a fourth argument, `restore_fbo` (egui's
      framebuffer), so the method owns the whole bind, clear and restore sequence.
    - The regression evidence is a temporary revert to the old logic, rather than the
      old logic re-expressed inside a test.
  - **Not tested (166.4 R6):** the `app_impl.rs` wiring itself, meaning that the
    pre-pane callback is registered for a pending clear and calls the method. It runs
    inside an egui paint callback, which no headless harness reaches (see above). 166.3
    covers it manually.

### 166.4 — Review (2026-12-11)

A `reviewer` pass over `0c30b889..HEAD` found nothing blocking. It confirmed the 166.1
root cause against the code and that `request_shader_clear` never drops a compile the user
still wants.

| Finding | Severity | Disposition |
| ------- | -------- | ----------- |
| R1: the method created the FBO with nothing pending and no shader active | Should-fix | Fixed in the review-fix commit |
| R2/R3: losing a frame on the first compile, or after a failed init | Should-fix | 166.C1 |
| R4: a failed compile leaves a passthrough FBO and a 16 ms repaint loop | Nit | 166.C2 |
| R5: the post-callback comment overstated "never" | Nit | Fixed in the review-fix commit |
| R6: no test of the `app_impl.rs` wiring | Nit | Recorded under 166.2 |
| R7: the contract named three arguments and an in-test re-expression | Nit | Recorded under 166.2 |

### Task 166 cleanup entries

- **166.C1 — Losing a pane frame on the first shader compile, or after a failed init.**
  This existed before Task 166.
  - *Surface:*
    - On the first compile, the pre-pane callback creates the FBO before the post
      callback's lazy `init()`. `init()` calls `release_gl_objects`, which deletes the FBO
      the panes just drew into, so the post pass composites an empty FBO. One frame is
      lost, including at startup when a shader is configured.
    - With init latched as failed, a pending compile still makes the pre-pane callback
      create an FBO that is never composited. The grid stays blank while the window
      repaints every 16 ms.
  - *Fix:* run the lazy init inside `prepare_for_pane_draws`, before any `ensure_fbo`.
    Never create the FBO for a renderer whose init failed.
  - *Verification:* recording-GL tests for both cases.
  - *Scheduling:* this task, in the 166.4 review-fix commit.
  - **Fixed (2026-12-11)** in the 166.4 review-fix commit. The lazy init moved into
    `prepare_for_pane_draws` (`init_if_needed`). A latched failure drops the pending
    compile and creates no FBO. Tests: `the_first_compile_keeps_the_fbo_the_panes_drew_into`,
    `a_compile_with_init_latched_failed_creates_no_fbo_and_is_dropped` and
    `an_init_failure_found_before_the_panes_draw_is_reported_once`.
- **166.C2 — A failed compile leaves the window in passthrough "active" mode.** This
  existed before Task 166.
  - *Surface:* when `update_shader` fails on a window that had no user shader, the FBO
    created for the attempt stays. The grid shows through passthrough, but the window
    repaints every 16 ms until a later clear.
  - *Fix:* after the post pass of a failed compile on a window with no user shader
    before, remove the FBO. That frame's grid still shows.
  - *Verification:* a recording-GL test, if a compile failure can be injected.
  - *Scheduling:* this task, in the 166.4 review-fix commit.
  - **Fixed (2026-12-11)** in the 166.4 review-fix commit. `WindowPostRenderer::post_pass`
    records the installed program in a `PostProgram` enum. After compositing through the
    passthrough program, it releases the FBO. Tests:
    `a_failed_first_compile_shows_this_frame_then_releases_the_fbo` and
    `a_failed_recompile_keeps_the_user_shader_and_its_fbo`.

### 166.3 — Manual check (maintainer)

On Hyprland: change the font size through Settings (preview and Apply) several times. The
grid redraws at the new size at once, without moving the pointer.

### 166.4 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `166.CN` entry.

---

## Task 167 — Font-change stall: reuse the chrome fonts (v0.13.2)

**Goal.** Changing the font size no longer stalls a frame for about 230 ms. Added on
2026-12-11 (maintainer decision) from 164.C5.

**Finding (164.C5, from the 164.5 frame logs and code reading).**

- Every font change, the preview while typing the size and the Apply alike, takes about
  230 ms in `egui_other`, with 0.2 ms of shaping, in both builds.
- Each change calls `fonts::setup_font_files` (`freminal/src/gui/fonts.rs:88`). By default it
  builds a fresh `fontdb::Database`, scans every installed system font and reads candidate
  files for the emoji fallback (`add_emoji_fallback`, line 377). With a user font family it
  scans again (`find_system_font_by_name`, line 262). Then egui rebuilds its font atlas.
- The split between the scan and the atlas rebuild is not measured.
- Settings previewing the size as it is typed is by design
  (`freminal-pending-visual-preview`), so the cost is paid twice per change. The fix is to
  make the change cheap, not to remove the preview.

### 167.1 — Measure the split

- **Scope:** no source change, or a throwaway probe outside the repository.
- **What:** with the frame-profiling build on this laptop (R6), measure how much of a
  font-change frame is `setup_font_files` (and within it, the database scan and the file
  reads) and how much is egui's atlas rebuild and `set_fonts`.
- **Deliverable:** the split, written into this section. It decides 167.2's shape.
- **Needs the maintainer's go-ahead** if it opens a window; a headless probe does not.

### 167.2 — Resolve the chrome font files once

- **Scope:** `freminal/src/gui/fonts.rs`, the widget's font-change paths in
  `terminal/widget.rs`, and tests.
- **What (adjusted by 167.1's split):**
  - Resolve the system font files `setup_font_files` needs (the emoji fallback and any
    named family) once per process, keyed by family name, and reuse the resolved bytes.
    A family change resolves the new family once. No full database scan per change.
  - If egui's `FontDefinitions` do not depend on the size, a size-only change does not call
    `set_fonts` at all.
  - Keep R8 in mind: the simplest form that removes the scan.
- **Tests:** a size-only change does not rebuild the font definitions; a family change
  resolves the new family once; the existing font tests stay green.
- **Gate:** a font-change frame, measured as in 167.1, before and after. Target: well
  under one 60 Hz frame on this laptop.

### 167.3 — Manual check (maintainer)

Change the font size through Settings several times, with the default font and with a named
system family: no visible stall at the preview or at Apply.

### 167.4 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `167.CN` entry.

---

## Task 168 — Cursor left in scrollback after a narrowing reflow (v0.13.2)

**Goal.** After a resize reflows the primary screen, the cursor is always inside the visible
screen, so new output never lands in a scrollback row. Added on 2026-12-11 as a follow-on
of Task 165 (R10): the `terminal_state` harness change of 165.5h found it within 120 s
(165.C3).

**Finding (165.C3).**

- After a resize narrows the terminal, `Buffer::reflow_to_width` can leave the cursor on a
  row above the visible screen, in scrollback. Output that follows is written into that
  history row instead of onto the screen.
- If the idle tick has already compressed that row, a debug build trips the assertion at
  `freminal-buffer/src/row.rs:242`. In release the write is presumably lost when the row is
  decompressed (inferred, not run).
- Reachable in the GUI but uncommon: the cursor must be near the top of the primary screen
  when the terminal is narrowed.
- Reproducer: 24 bytes, minimised by libFuzzer; the hex is in 165.C3.

**Decided at activation (superseded 2026-12-11, see below).** The height-change resize
paths already move the cursor back into the visible screen after reflow; the width-change
path does the same, keeping the cursor on its logical line (`freminal-row-addressing`:
logical `RowNumber` versus screen position, `ReflowRemap`). No new terminal semantics are
introduced.

**Premise refuted (2026-12-11, task lead).** No height path clamps the cursor into the visible
screen, so there is nothing to mirror:

- `Buffer::set_size` calls only `clamp_cursor_after_resize` (`resize_and_alt.rs:1047`), which
  keeps `cursor.pos.y < rows.len()`; it never looks at `visible_window_start`.
- The primary height-shrink branch (`resize_and_alt.rs:937-950`) leaves the cursor's row
  index unchanged on purpose. Every row stays, the window is bottom-anchored, and the rows
  that fall off the top become scrollback.
- `TerminalHandler::handle_resize` (`scroll_ops.rs:266`) only calls `set_size` and records
  the remap; it adds no clamp.
- A throwaway probe (removed) confirmed both paths:
  - a 6→3-row height shrink with the cursor on screen row 0 left the cursor at absolute
    row 0 with the window starting at row 3;
  - an 8→4-column narrowing with the cursor on row 0 and two full lines below left it at
    row 0 with the window starting at row 2;
  - in both cases `cursor_screen_pos` saturates to y=0 and hides the problem.

**Task widened.** The defect is the same in the height path: a height shrink with the cursor
near the top and content below it also leaves the cursor in scrollback. Task 168 covers
both paths. The behaviour is a terminal-semantics choice and waits for the maintainer
(below).

**Semantics survey (2026-12-11, read-only).** Every case has the primary screen, the cursor
near the top, and content below it. All projects are described, not copied (kitty is
GPLv3; the clean-room rule applies to all of them).

- **xterm** (`screen.c`, `ScreenResize`, the `GravityIsSouthWest` / `delta_rows < 0`
  branch).
  - (a) Height shrink: the rows below the cursor are dropped first, whatever they hold;
    `Reallocate` truncates the bottom. Top rows are pushed into the saved lines only when
    the cursor would otherwise fall off the screen (`amount < 0`), and then only enough to
    put it on the bottom row. The cursor keeps its line. Content below it is lost.
  - (b) xterm does not reflow; a width change clips or pads columns and clamps the cursor
    column.
- **VTE** (`src/vte.cc`, `Terminal::screen_set_size`; design notes in `doc/rewrap.txt`).
  - The same rule serves (a) and (b): rewrap first, then, if the content no longer fits,
    drop rows from the bottom (any content, comment "as XTerm does", bug 708213). It drops
    the fewest of three amounts: the overflow; the rows below the cursor's paragraph; and
    how far the cursor's paragraph would otherwise move up.
  - The cursor keeps its (rewrapped) line and its screen row where possible. Content below
    the cursor's paragraph is lost.
- **Alacritty** (`alacritty_terminal/src/grid/resize.rs`).
  - (a) `shrink_lines` scrolls the top rows into history only as far as the cursor needs
    to stay visible (`required_scrolling`), then drops the remaining bottom rows (any
    content) with `rotate` + `shrink_visible_lines`. The cursor keeps its line. Content
    below it is lost.
  - (b) `shrink_columns` keeps every row. The extra wrapped rows push older rows up into
    history, the bottom stays anchored, and the cursor's screen row is decremented for each
    new row at or below it, clamped at row 0 (`max(... - 1, Line(0))`). If its line goes
    into history, the cursor stays on screen row 0, on a different line. Nothing is lost.
- **kitty** (`kitty/screen.c`, `screen_resize` and `rewrap`; `kitty/resize.c`,
  `resize_screen_buffers`, `exclude_empty_lines_at_bottom`, `linebuf_next_dest_line`,
  `move_placed_cursors_up`).
  - The same rewrap serves (a) and (b). Empty lines at the bottom of the screen are left out
    first; only blank lines are dropped. History and the remaining lines are then written
    top-down into the new screen. When it fills, the top line goes into history and every
    cursor already placed moves up one row, stopping at row 0.
  - `screen_resize` then clamps the cursor to the new size. If the cursor was below all
    content, it goes to the first line after the content.
  - Content below the cursor is kept. If the cursor's line is pushed into history, the
    cursor sits on row 0 at its old column, on a different line.
- **WezTerm** (`term/src/screen.rs`, `Screen::resize` and `rewrap_lines`;
  `term/src/terminalstate/mod.rs`, `TerminalState::resize` and `set_cursor_pos`).
  - The same code serves (a) and (b). First it pops whitespace-only lines from the bottom
    of the buffer down to the cursor row; blank lines only. It then rewraps (width change,
    primary only), keeps every remaining line with the bottom anchored, and computes the
    cursor's visible row as its physical row minus (lines − rows). The result can be
    negative.
  - `set_cursor_pos` then clamps it into `0..rows`, so a cursor whose line went into
    scrollback lands on row 0 at its old column. Nothing non-blank is lost. The ConPTY mode
    (`resize_preserves_scrollback`) pads instead.
- **Ghostty** (`src/terminal/PageList.zig`, `resize`, `resizeWithoutReflow`, `resizeCols`,
  `trimTrailingBlankRows`; `src/terminal/Screen.zig`, `resize` and `cursorReload`).
  - (a) It trims trailing rows that have no text, but never the row the cursor (a tracked
    pin) is on or anything above it; the comment cites macOS Terminal.app. The rest of the
    shrink turns top rows into history. Non-blank rows below the cursor are kept.
  - (b) It reflows every row with the bottom anchored, and the preserved-cursor step grows
    the screen so the cursor keeps the same number of rows beneath it (pushing top rows into
    history). A row shrink runs first.
  - Both: if the cursor's pin ends up outside the active area, `cursorReload` moves the
    cursor to the top-left (0, 0). Nothing non-blank is lost.

In short there are two families:

- **A, drop below the cursor** (xterm, VTE, Alacritty height): the cursor keeps its line and
  screen row; the content below the cursor is lost (any content, not only blank lines).
- **B, keep the content, pin the cursor to the top row** (kitty, WezTerm, Ghostty,
  Alacritty width): trailing blank lines are dropped first (kitty, WezTerm, Ghostty); every
  non-blank line is kept; if the cursor's line still leaves the screen, the cursor stays on
  screen row 0, on a different line (kitty and WezTerm keep the column; Ghostty goes to
  column 0).

Every reflowing peer except VTE is in family B for a width change.

**Proposal (for the maintainer's decision).** Use one rule for both paths, run in `set_size`
after the reflow and the height change and before `clamp_cursor_after_resize`, on the
primary screen only:

1. Reclaim the pristine blank padding rows below the cursor. This is the existing
   `reclaim_trailing_blank_padding` (`ScrollFill` rows with no cells, never the cursor's
   row, with its `prune_marks_from`). It means a shell prompt with blank screen below it
   never leaves the screen. (Correction from the final review: only WezTerm drops every
   blank row below the cursor on any resize. kitty keeps the screen top-anchored, and
   Ghostty trims only as many blank rows as a row shrink needs; see 168.C5.)
2. If the cursor's row is still above `visible_window_start(0)`, move the cursor to the
   window's top row and keep its column (clamped). This is family B as kitty and WezTerm do
   it. The saved cursor keeps its own existing pin/settle path.

- **Trade-off.** No content is lost; family A's dropping of output below the cursor is
  avoided. The cost is that in the rare case where the cursor's own line goes into
  scrollback, the cursor leaves its logical line and the next output overwrites the top
  visible row. Family A keeps the cursor on its line, but loses everything below it on
  every such resize.
- **Visible change in the common case.** Step 1 applies to height shrinks too. A shrink with
  blank screen below the cursor now drops those blank rows instead of pushing top rows into
  scrollback. This matches Ghostty, kitty and WezTerm.
- **Size.** About 20–40 production lines in `resize_and_alt.rs`: one helper called from
  `set_size`. There is no new type or field. The parked-primary resize runs through
  `set_size` on its temporary buffer, so `reflow_anchor` follows the same rule.
  `reflow_to_width` has no production caller outside `set_size`. Tests: narrowing and
  height shrink, each with blank padding below the cursor and with content below it; the
  write-lands-on-screen check; and the reproducer. The resize benchmarks are touched (the
  helper runs on every resize), so the quiet-slot gate applies.

**Maintainer ruling (2026-12-11): family B, the proposal above.** On the primary screen, in
`set_size` after the reflow and the height change:

1. drop the never-written blank rows below the cursor with
   `reclaim_trailing_blank_padding`;
2. if the cursor is still in scrollback, move it to the top screen row and keep its column
   (as kitty and WezTerm do).

This rule supersedes "the same clamp the height-change paths use" in 168.1, and 168.1's
scope includes the height path.

### 168.1 — Failing test and fix

**Unblocked by the ruling above.** Tests come first, for both paths: a height shrink and a
narrowing reflow with the cursor near the top; the common case of blank space below the
cursor, which now drops the blanks instead of pushing top lines into scrollback; and no
regression on the alternate screen. The reproducer may not reproduce on this branch until
Task 165's harness lands, so the unit tests are the reliable failing tests.

- **Done (2026-12-12).** Both steps of the ruling, plus 168.C1 and the 168.2 first-pass
  fixes (R1–R3, R5, R6).
  - **Deviation:** the reclaim runs at the start of `set_size`, after the saved cursor is
    pinned. It drops the same rows as running it after the reflow, and keeps the popped
    rows out of the reflow's row translation.
  - **Tests and fuzz:** new tests in `resize_cursor_on_screen_tests.rs` and
    `resize_reclaim_tests.rs`; reproducer
    `fuzz/regressions/terminal_state/reflow-narrow-cursor-left-in-scrollback`. A 180 s
    `terminal_state` run found nothing.
  - **Gate:** quiet slot 6 (AC, power-saver profile), base `e0115156`.
    - `buffer_resize`, 7 rows: −4.5% to +1.3%.
    - `reflow_full_depth`, 9 rows: −2.9% to +3.3%.
    - `clean_pending_reflow` and `hidden_sizing`: flat.
    - Eviction guards: no change reproduced (prompts +1.1/+5.7%, scaling 10k −0.5/+6.7%,
      single pass).
    - Passed.

- **Scope:** `freminal-buffer/src/buffer/` (the reflow and resize modules that own
  `reflow_to_width` and the cursor clamp), their tests, and
  `fuzz/regressions/terminal_state/` (the reproducer).
- **What:** a unit test in `freminal-buffer` that narrows a buffer with the cursor near the
  top of the primary screen and asserts that the cursor's row is inside the visible screen
  and that the next write lands there. It must fail on the current code. Then the fix,
  the rule in the maintainer ruling above (this replaces the original "same clamp the
  height-change paths use", which did not exist).
- **Tests:** the new unit test; the reproducer under `fuzz/regressions/terminal_state/`;
  `nix develop .#fuzz --command cargo xtask fuzz-replay`; a sandboxed 120–300 s
  `terminal_state` run; the existing reflow and resize tests (Tasks 113, 120 and 159) stay
  green.
- **Gate:** the resize and reflow benchmarks named in `freminal-bench-table`, in a quiet
  slot, if the fix touches them.

### 168.3 — Blank by content; placements are never blank (168.C2, 168.C4)

**Maintainer rulings (2026-12-12).**

- **168.C2, yes.** A row counts as blank by its content: every cell is a default blank,
  however the row got that way (never written, erased by ED or EL, or written with default
  spaces).
- **168.C4, yes.** A row that carries an image placement is never blank.

**Peer check (read-only, described, not copied).**

- **kitty** (`kitty/resize.c`, `exclude_empty_lines_at_bottom`): a line is empty when no
  cell holds a character. Attributes are ignored, so a background-coloured row with no text
  is empty. Cell images are removed on every resize (`grman_remove_all_cell_images` in
  `screen_resize`).
- **WezTerm** (`wezterm-surface/src/line/line.rs`, `Line::is_whitespace`): every visible
  cell's text is a space. Attributes are ignored.
- **Ghostty** (`PageList.zig`, `trimTrailingBlankRows`): a row with no text is blank even if
  styled. A row holding a tracked pin is never trimmed, and Ghostty's own pins include
  image placements, so a row carrying a placement stays (as 168.C4 rules).

All three treat "blank" as content, whatever the row's history, which confirms 168.C2's
direction. The ruling is stricter on styling: a row of background-coloured (BCE) blanks
is not blank in freminal, while all three peers would drop it. That is a deliberate
narrowing (no coloured fill is lost), recorded rather than changed.

- **Scope:** `freminal-buffer/src/buffer/` (the reclaim predicate in `resize_and_alt.rs`,
  the placement query it needs, the tests).
- **What:** widen the reclaim predicate from "pristine `ScrollFill` with no cells" to
  "every cell is a default blank". Stop at any row a placement covers. Re-check 168.C1's
  `drop_placements_from_origin` against the new predicate.
- **Tests:** `clear` (ED 2), then a shrink, keeps the prompt on screen; an EL-erased row and
  a row of default spaces are dropped; a BCE-coloured blank row is kept; a row under a
  placement (origin or covered extent) is kept; the cursor's row is never dropped.
- **Gate:** the resize benchmarks (the predicate runs on every resize).
- **Gate (passed):** quiet slot 7 (AC, power-saver profile), base `9d881e6d`.
  - 29 rows, all within ±3.7%, except `buffer_resize/shrink_height/20` at +2.6/−9.8%
    (a single-pass improvement).
  - `clean_pending_reflow`: +0.4/+1.0%.
- **Done (2026-12-12).**
  - `row_is_blank_by_content`: every stored cell is a space with a visually default
    format; a row compressed into a block is never read.
  - `Buffer::last_row_touched_by_a_placement`: returns at once when there is no placement.
  - Dropping a soft-wrap continuation row needs nothing else: the wrap is recorded on the
    continuation row.
  - 168.C1's `drop_placements_from_origin` became unreachable (no popped row can carry a
    placement) and was removed. Its tests now check that the placement's row survives.
  - Eight new tests failed before the fix. The BCE-row and hyperlink-row guards pass both
    ways.
  - `cargo xtask test` 13230/13230 with the vttest goldens unchanged; clippy, fmt, machete,
    check-windows and fuzz-replay clean.

### 168.4 — GUI anchors through a reclaim (168.C3)

**Audit (2026-12-12, read-only).**

- **Anchors:** the GUI holds selection endpoints, the last click, the context-menu cell and
  a copy's held selection. `follow_reflow` translates them only through the `ReflowLog`.
  `SelectionState::reconcile` deliberately accepts an anchor past the end; the last click
  and the context-menu cell are not reconciled at all. No snapshot field records a previous
  next-row number.
- **Option B is unsound:** "the GUI drops anchors when the next row number moves backwards"
  misses a pop followed by new rows between two frames. It also needs new per-pane state,
  and cannot fix an in-flight `ExtractSelection` on the PTY thread.
- **Option A, the buffer records a truncating remap when the reclaim pops rows:** this goes
  through the existing generation-stamped log, so hidden panes, `Gap` handling and in-flight
  copies are all covered. `ReflowRemap::single` can express it with synthetic metadata:
  popped rows get no new line and come out `Gone`, and rows past the old end shift down.
  That costs O(retained rows) per popping resize; a cut-only stage would be O(1) but is a
  new stage variant.
  - Each popping resize also bumps the reflow generation: one `ReflowApplied` message, the
    open search is invalidated, and the selection auto-clear is exempt for one frame.
  - A selection with an endpoint on a popped row is cleared, and a copy of it in flight
    returns an empty string.
  - Docs and the `height_only_resize_records_nothing` test, which say reflows are width-only,
    need updating.
- **Plan:** option A, recorded only when rows are popped. Prefer the O(1) cut stage if it is
  small and clear (R8), otherwise `single` with synthetic metadata. It runs on the resize
  path, so the resize benchmarks gate it. Starts after 168.3 is committed.
- **Gate (passed):** quiet slot 8 (AC, power-saver profile), base `7e5e7a5a`.
  - `buffer_resize`, `reflow_full_depth`, LF eviction, `clean_pending_reflow` and
    `hidden_sizing`: all within ±3.2%.
  - `build_snapshot`: mixed signs, none over 5% on both passes.
- **Done (2026-12-12).**
  - **Cut stage:** an O(1) `CutStage { base, kept, dropped }` inside a `RemapStage` enum,
    built by `ReflowRemap::cut` (about 100 lines in `reflow_remap.rs`). Kept rows map to
    themselves, dropped rows are gone, and rows past the old end move up.
  - **Live screen:** `reclaim_trailing_blank_padding` chains the cut ahead of any reflow
    and only when it pops rows. The buffer's own marks still go through `prune_marks_from`,
    which clamps a surviving block's later boundary rather than clearing it.
  - **Parked primary:** the cut travels with the parked primary's remap.
  - **Tests:** buffer, emulator, GUI and in-flight-copy tests failed before the fix.
    `height_only_resize_records_nothing` is unchanged.
  - **Verification:** `cargo xtask test` 13243/13243 (vttest goldens unchanged); clippy,
    fmt and check-docs clean.

### 168.2 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `168.CN` entry.

- **First pass (2026-12-11), over the uncommitted 168.1 diff:**
  - **R1, blocking:** a shrink after the reclaim exposed compressed rows in the window. Fixed:
    the window is decompressed before the cursor is pulled.
  - **R2:** DECSC was pinned after the reclaim. Fixed: it is pinned first, and a pin on a
    dropped row keeps its screen position.
  - **R3:** marks on rows the parked primary dropped were left behind. Fixed:
    `prune_marks_from` now takes the store's base.
  - **R5:** the scrolled-back view jumped by the dropped rows. Fixed: the offset follows the
    content.
  - **R6:** tests tightened.
  - **R4:** became 168.C4.
  - **R7:** no change; 168.C2 and 168.C3 are accurate.
- **Final pass (2026-12-12), over the whole branch (`6485630c..f20a9300`):** no defect in
  the cut stage. The nextest run of the buffer and emulator crates passed (6352/6352), and
  clippy was clean.
  - **R1:** became 168.C5 (maintainer decision).
  - **R2:** became 168.C6.
  - **R3:** became 168.C7.
  - **R4, stale docs:** fixed.
  - **R5, overclaiming placement doc:** fixed.
  - **R6:** the second cut a grow-branch reclaim can record is now documented.
  - **R7, plan text:** fixed here.
  - **R8, wrapping:** fixed.

### 168.5 — Capped drop, saved cursor, parked block ends (168.C5–C7)

All three fixes touch the resize path and share one gate.

**Maintainer ruling on 168.C5 (2026-12-12): option (a).** A resize drops only as many
blank rows below the cursor as it needs to keep the cursor on screen. A width-only grow, or
any resize that does not need room, drops none; after `clear` the prompt stays at the top.
Which rows are eligible is unchanged: blank by content (168.C2), never a row carrying a
placement (168.C4). The exact rule is the maintainer's wording: it differs from Ghostty's
literal rule, which trims up to the full height reduction.

- **Consequence for the order:** the rows a narrowing adds are only known after the reflow.
  So the drop moves to after the reflow and the height change, its size being how far the
  cursor's row sits above the window. The rows it pops are recorded by the 168.4 cut stage,
  chained after the reflow stage.
- **Tests first:**
  - `clear` then widen: nothing dropped, the prompt stays on the top row.
  - `clear` then shrink by N: exactly the rows needed are dropped.
  - A narrowing that pushes the cursor up drops just enough.
  - DECSC restore across a drop (168.C6).
  - A finished command block's end row with the alternate screen up (168.C7).
- **Gate (passed, combined with 168.6):** quiet slot 9 (AC, power-saver profile), base
  `7973ca9b`. No row over 5% on both passes. Rows over 5% on the second pass only:
  `command_blocks` clean/500 +0.3/+9.3% and /10000 +1.8/+8.1%,
  `snapshot_10k_scrollback_dirty` +2.0/+5.1%, reflow compressed/widen +0.6/+5.6%. Several
  rows were faster (`emoji_zwj_flags` −6.4/−5.8% on both passes).
- **Done (2026-12-12).**
  - **Order in `set_size`:** pin the saved cursor, reflow, change the height, update the
    scalars, clamp. Then drop min(rows the cursor sits above the window, eligible trailing
    rows) in `drop_blank_rows_the_cursor_needs`, reduce the scroll offset by that many,
    decompress the window, and pull up any shortfall. The pending remap is the reflow stage
    then the cut stage.
  - **Height grow:** it never needs room, so its reclaim was removed. The Task 113, 120 and
    159 tests pass unchanged.
  - **168.C6:** a pin on a dropped row keeps its screen y. With the capped drop that is a
    blank row below the prompt, never history.
  - **168.C7:** `CutStage`'s end mapping clamps a dropped row to the last kept row (the
    only production use of `map_end` is a block's `end_row`). On the parked path the remap
    alone handles marks, so its `prune_marks_from` call was removed.
  - **Tests:** `resize_drop_cap_tests.rs`, where 10 tests failed before, including the
    parked width-change-plus-drop end clamp. The 168-era tests that assumed every blank row
    was dropped were revised. Two pre-168 tests that exercised the removed grow reclaim now
    reach the same state through a shrink that needs room: `row_number_tests`
    `growing_the_height_*` → `shrinking_the_height_*`, and the `saved_cursor_resize_tests`
    below-every-row case.
  - **Verification:** `cargo xtask test` 13259/13259 (vttest goldens unchanged); clippy,
    fmt, machete, check-docs, check-windows and fuzz-replay clean.

### Task 168 cleanup entries

- **168.C1 — a placement whose origin is a reclaimed row survives and re-attaches.**
  - **Surface:** `reclaim_trailing_blank_padding` (`resize_and_alt.rs`) pops rows, and
    `RowStore::pop` re-issues their numbers. A width reflow drops such placements through
    the remap, but a height-only resize has no remap. A placement (any protocol) whose
    origin is a popped row therefore survives, and resolves onto the next row pushed under
    that number.
  - **Impact:** an image reappears on a row the application never placed it on. This was
    already possible on the height-grow path; 168.1 runs the reclaim on every primary
    resize, so every resize can now reach it.
  - **Fix and approach:** when `reclaim_trailing_blank_padding` pops rows, drop every
    placement whose origin is at or past the next row number, and free the images left
    without a placement, through a small helper in `images.rs` that reuses the existing
    removal path.
  - **Verification:** tests for a height shrink and a height grow (each must fail before
    the fix), and one showing a placement on the cursor's row or above survives.
  - **Scheduling:** 168.1, same change (scope widened to `images.rs`).
  - **Done:** in 168.1, where `Buffer::drop_placements_from_origin` ran when rows were
    popped, with five tests. Superseded in 168.3 (168.C4): a row carrying a placement is
    never dropped, so the helper became unreachable and was removed, and the tests now
    check that the placement's row survives.
- **168.C2 — rows cleared by ED do not count as blank, so `clear` then shrink leaves the
  prompt in scrollback.**
  - **Surface:** `reclaim_trailing_blank_padding` drops only pristine rows (`ScrollFill`
    origin, no cells). ED 2 (`erase_display`) and ED 0 blank rows with
    `Row::clear_with_tag`, which keeps the row's origin (`HardBreak` for a row a line feed
    made). After `clear` on a screen that had been full, the rows under the prompt are
    empty but not pristine.
  - **Impact:** a height shrink (or a narrowing that adds rows above them) keeps those
    empty rows. The bottom-anchored window then pushes the prompt line into scrollback,
    and rule 2 moves the cursor to the top screen row, on an empty row. Output still lands
    on the screen, but the prompt line the user saw is now in scrollback, under the shell's
    redrawn prompt. kitty (no characters), WezTerm (whitespace only) and Ghostty (no text;
    styling allowed) drop such rows, so this is where freminal still differs from the
    peers the ruling follows.
  - **Fix:** a maintainer decision is needed on which rows count as blank: rows with no
    text whatever their origin (Ghostty, kitty), and whether BCE-coloured blank cells
    count (Ghostty: yes, when there is no text).
  - **Approach once decided:** widen the reclaim predicate; the tests for the `clear`-then-
    shrink case and for a BCE-filled row go in the same change.
  - **Verification:** unit tests, plus the vttest goldens unchanged.
  - **Scheduling:** 168.3 of this task, after the maintainer rules (reported 2026-12-11).
- **168.C3 — GUI anchors on a reclaimed row alias a re-issued row number after a
  height-only resize.**
  - **Surface:** `follow_reflow` translates the GUI's held anchors (selection, last click,
    context-menu cell) only through the `ReflowLog`, which only reflows feed. A height-only
    resize that reclaims rows emits no remap. An anchor on a popped row keeps its number,
    and the next row pushed under that number takes it over.
  - **Impact:** cosmetic. For example, a selection ending on a blank row below the cursor
    grows onto new output after a shrink and further output. It was already possible on the
    height-grow path; 168.1 widens it to every primary resize.
  - **Approach:** investigate first. Candidates: have the reclaim emit a truncating remap
    into the existing log, or have the GUI drop anchors at or past the snapshot's next row
    number when that number moves backwards.
  - **Verification:** a GUI-side test that an anchor on a reclaimed row is dropped, not
    re-attached.
  - **Scheduling:** 168.4 of this task, after the 168.1 gate.
  - **Done:** in 168.4 (`f20a9300`). Dropped rows are recorded as an O(1) cut stage in the
    reflow log.
- **168.C4 — the reclaim deletes an image placed deliberately on a blank row below the
  cursor.**
  - **Surface:** 168.C1's fix removes placements whose origin is a popped row. A
    primary-screen application can place an image on a blank row and then move the cursor
    above it (CUP). Every primary resize now reclaims that row and deletes the image; before
    168.1 only a height grow did.
  - **Impact:** the image disappears on resize. Found by the 168.2 review (R4).
  - **Fix:** a maintainer decision is needed: either keep the current behaviour, or have
    the reclaim stop at a row that anchors a placement.
  - **Approach once decided:** the latter is a predicate change in
    `reclaim_trailing_blank_padding`. It belongs with the 168.C2 predicate decision, as
    both decide which rows count as droppable.
  - **Verification:** a test that a placement below the cursor survives a resize (if that
    option is taken).
  - **Scheduling:** 168.3, together with 168.C2, after the maintainer rules.
  - **Done:** in 168.3 (`7e5e7a5a`), per the ruling that a row carrying a placement is never
    blank.
- **168.C5 — a resize after `clear` (Ctrl-L) pulls the cleared history back into view.**
  - **Surface:** `drop_blank_rows_below_cursor` (`resize_and_alt.rs`), now blank by content
    (168.C2). After ED 2 with the cursor on the top row, every row under the prompt is
    blank. Any resize, even a width-only grow, drops them all, and the bottom-anchored
    window then shows the history above the prompt.
  - **Impact:** the user cleared the screen and a resize brings old output back, with the
    prompt at the bottom. The final review reproduced it: 20 lines of history, ED 2, a
    prompt, then 10→12 columns gives a screen of `out10…out14, prompt`. kitty keeps the
    prompt on the top row, and Ghostty trims only as many rows as a row shrink needs. Only
    WezTerm behaves like freminal now does.
  - **Fix:** a maintainer decision is needed on what the drop is limited to. Option (a), as
    Ghostty does it: drop at most as many blank rows as the resize needs (the height
    reduction, or the rows a narrowing adds), and none on a width-only grow. Option (b):
    record that freminal follows WezTerm.
  - **Approach once decided:** (a) moves the limit into `drop_blank_rows_below_cursor`; the
    rows a narrowing adds are only known after the reflow, which interacts with the
    drop-first order. Tests with history present.
  - **Verification:** a test with history, then `clear`, then a width-only grow, a narrowing
    and a shrink; resize benchmarks gate it.
  - **Scheduling:** 168.5 of this task, after the maintainer rules (reported 2026-12-12).
- **168.C6 — a saved cursor on a dropped row restores onto history.**
  - **Surface:** `drop_blank_rows_below_cursor` clears the DECSC pin of a slot on a dropped
    row, so the slot keeps its screen y. The window has moved up by the dropped rows,
    though, so that y now names a history row.
  - **Impact:** found by the final review. DECSC on a blank row below the prompt, any
    resize that drops rows, then DECRC: the cursor lands on old output above the prompt.
    The existing test only covers a window starting at row 0.
  - **Approach:** keep the slot's distance below the end (past-the-end semantics, as
    `CutStage::follow_cell` does), then clamp. It depends on 168.C5's outcome: with option
    (a) fewer rows drop, but the case remains.
  - **Verification:** a probe-derived test with history present; resize benchmarks gate it.
  - **Scheduling:** 168.5, with 168.C5.
- **168.C7 — a command block's end row is clamped on the live screen but cleared on the
  parked one.**
  - **Surface:** on the live screen `prune_marks_from` clamps an `end_row` on a dropped row.
    With the alternate screen up, the parked primary's cut goes through
    `record_reflow_remap`, where `map_end` returns `None` and `end_row` is cleared.
  - **Impact:** a finished block shows as having no extent after a resize made while the
    alternate screen was up: not foldable, and its gutter runs to the running extent.
  - **Approach:** run `prune_marks_from` with the parked store's next row number before
    applying its remap on the parked path. Cost is O(marks), and it lives in `set_size`.
  - **Verification:** a test with the alternate screen up and a finished block ending on a
    dropped row.
  - **Scheduling:** 168.5, with 168.C5 (same gate).
- **168.C8 — on the parked screen a block's command or output start on a dropped row is
  cleared; on the live screen it is clamped.**
  - **Surface:** `record_reflow_remap` maps `command_start_row` and `output_start_row`
    with `map_start`, which is strict on a cut (a dropped row gives `None`). On the live
    screen `prune_marks_from` clamps them to the last surviving row.
  - **Impact:** small. A block whose command or output start sits on a blank row below the
    cursor, while the alternate screen is up and a resize drops that row, loses that field.
    This needs an application that moved the cursor up past its own block's start on the
    primary screen. Found in the 168.5 C7 round.
  - **Approach:** a clamping start mapping for the cut stage only, used for the two optional
    start fields in `record_reflow_remap`, so `map_start` stays strict for prompt rows and
    for the GUI and PTY consumers.
  - **Verification:** a parked-screen test for each field, with and without a width change.
  - **Scheduling:** 168.6 of this task. It runs on the resize path (O(blocks)), so it
    shares 168.5's gate (maintainer, 2026-12-12).
  - **Done (2026-12-12),** gated with 168.5 (quiet slot 9, passed).
- **168.C9 — a narrowing that wraps the prompt's own line after `clear` pushes the
  prompt's first part into scrollback.**
  - **Surface:** `drop_blank_rows_the_cursor_needs` (`resize_and_alt.rs`) counts the rows
    it needs from the cursor's row, not from the first row of the cursor's line. When the
    prompt line (or a long typed command) wraps, the cursor moves down with its piece, so
    no room is "needed" and nothing is dropped. The prompt's first piece then goes above the
    window while blank rows stay below; `resize_blank_row_tests.rs`
    (`clear_then_a_narrowing_keeps_the_cursor_on_the_screen`) pins this.
  - **Impact:** this follows the plan's wording ("how far the cursor's row sits above the
    window"), but not the ruling's intent ("after `clear` the prompt stays at the top").
    kitty keeps the prompt on top. Found by the 168.5/168.6 review (R1).
  - **Fix:** a maintainer decision: measure from the first row of the cursor's logical line
    (still keeping the cursor on screen), or keep the current rule.
  - **Approach once decided:** the needed count uses the line's first row. A test with
    `clear`, a long prompt and a narrowing.
  - **Verification:** the resize benchmarks gate it.
  - **Scheduling:** 168.7 of this task, after the maintainer rules (reported 2026-12-12).
    It may merge after this branch if the maintainer prefers.
- **168.C10 — a saved cursor on a dropped row keeps a screen y at or past the new
  height.**
  - **Surface:** `drop_blank_rows_the_cursor_needs` clears the DECSC pin, so the slot keeps
    its old screen y, which can be at or past the new height (e.g. y=5 with height 5).
  - **Impact:** none observable. DECRC clamps through `buffer_row_for_screen_row`, and the
    row it lands on is at or below the cursor row, never history. Found by the 168.5/168.6
    review (R4).
  - **Approach:** clamp the slot's y to the new height at settle time.
  - **Verification:** extend `saved_cursor_resize_tests` to assert the slot is in range.
  - **Scheduling:** 168.7, with 168.C9 (both on the resize path, so they share a gate).
    `ReflowRemap::map_start_clamped`: a cut moves a dropped row to the last kept row, and a
    reflow stays strict. It is used only for `command_start_row` and `output_start_row` in
    `record_reflow_remap`, mirroring `prune_marks_from`, whose clamping keeps the three
    boundaries in order. Two parked-screen tests failed before (height-only, and a width
    change plus a drop), and there are three cut-stage unit tests.
