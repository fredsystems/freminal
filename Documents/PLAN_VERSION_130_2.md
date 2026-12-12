# PLAN_VERSION_130_2.md — v0.13.2 "New Protocols: Small & Medium"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.2 tasks only.

**Status:** In progress. Tasks 160–164 were activated and decomposed on 2026-12-10; Tasks
103 and 141–145 remain enriched stubs.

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

#### 160.1 maintainer rulings (2026-12-10)

- **Run go-ahead.** Prototype steps 1–3 were run on Hyprland, driven by the agent with
  `wtype` and `hyprctl`. The run was bounded and every window was closed afterwards. Step 4
  (wakes, idle) is **not** authorised yet: it waits for a quiet slot scheduled by the
  orchestrator.
- **160.10 uses sway 1.12 headless plus `wtype`,** in a dedicated `wayland-test` dev shell,
  instead of weston. 160.10's text is updated to match.
- **If the run refutes `WaitUntil` idle serve, Task 160 stops** for a maintainer decision.
  The helper-reader fallback is not pre-approved. (The run confirmed `WaitUntil`; see
  point 2.)

#### 160.1 findings

Point 7 still waits for its quiet slot; the other points have a verdict. The first part
of these findings comes from reading the pinned sources. The second part, "Run results",
records prototype steps 1–3 on Hyprland 0.57.2 on the laptop, run on 2026-12-10.

| Point             | Verdict                                    | Still needed        |
| ----------------- | ------------------------------------------ | ------------------- |
| 1. Attach         | Pass (run)                                 | None                |
| 2. Idle serve     | Pass (run) under `WaitUntil`; `Wait` fails | None                |
| 3. Foreign paste  | Pass (run), CLIPBOARD and PRIMARY          | None                |
| 4. Copy           | Pass (run); non-blocking fd defect found   | Fix in 160.4        |
| 5. Self paste     | Pass (run); premise corrected              | None                |
| 6. egui-winit off | Pass (source)                              | None                |
| 7. Wakes          | Pending                                    | Quiet slot (step 4) |
| 8. Headless test  | weston: CLIPBOARD only; ruled: use sway    | Verified in 160.10  |

**Run results (steps 1–3, Hyprland, 2026-12-10).** Logs are in
`/tmp/opencode/spike160-*.log` on the laptop.

- **Point 1, attach: pass.**
  - The guest bound both managers (`data_device_manager=true`,
    `primary_selection=true`) and received the seat's `Keyboard` and `Pointer`
    capabilities.
  - It received keyboard enter and leave and pointer enter with serials (for example
    enter `serial=30671`).
  - `set_selection` with the key serial was accepted for both CLIPBOARD and PRIMARY.
  - winit's own events (`Focused`, `KeyboardInput`, close) kept arriving throughout.
- **Point 2, idle serve: pass under `WaitUntil(now + 1 h)`, fail under `Wait`.** In each
  flow the window copied with `c` and `p`, focus moved to another window, the window sat
  idle for 5 s, and then `timeout 5 wl-paste` and `timeout 5 wl-paste --primary` ran.
  - **`Wait`:** both timed out (rc 124, 5.0 s). The log has no entries from the keyboard
    leave (3.1 s) until focus returned (19.2 s). Then four queued `send` requests were
    dispatched at once: the two `wl-paste` reads and two from a background reader.
  - **`WaitUntil`:** both returned the text in 46–47 ms. Every `send` was served within
    about 1 ms of arriving.
  - **`--flow wait-helper`:** both returned in 44–52 ms. The helper thread woke 101
    times in 10.6 s while idle (9.5 a second), which confirms it costs as much as the
    worker it would replace.
    - Its first version failed. The sys backend's `ReadEventsGuard::read` moves the
      guest's libwayland queue into wayland-client's queue, so the helper must also wake
      the loop when `read` returns events.
- **Background clipboard readers on this desktop.**
  - A data-control client reads the CLIPBOARD as `UTF8_STRING` **once a second** for as
    long as freminal owns it, and two more read each new selection at once.
  - Under `WaitUntil` each of those reads is a main-thread iteration and a short-lived
    send thread. With a 32 MiB selection that is 32 MiB written each second.
  - The once-a-second reader is not identified. 160.12 must note it, because it adds
    wakes that are not freminal's own.
- **Point 3, foreign paste: pass.**
  - CLIPBOARD from `wl-copy`: 27 bytes in 0.5 ms, and 20,000,000 bytes in 81 ms. The
    10 Hz spinner kept its rate throughout (ticks 54 → 65 across the paste).
  - PRIMARY from another client: a `wl-copy --primary` made while the window was
    focused produced a `selection` event, and `b` pasted it (27 bytes, 5.7 ms). The offer
    was re-sent on the next keyboard enter, and pasted again (4.0 ms).
  - On this compositor, `wl-copy --primary` made while freminal was not focused did not
    take: `wl-paste --primary` also reported "Nothing is copied". This is outside
    freminal.
- **Point 4, copy: pass, with one defect found.**
  - A 32 MiB copy read by `wl-paste | (sleep 10; wc -c)` took 10.1 s, and the send thread
    finished at the same time. The spinner stayed at 10 Hz the whole time (ticks 34 → 146
    over 11 s), so the main thread was never blocked.
  - **Defect:** one send failed with `EAGAIN` ("Resource temporarily unavailable"). The
    reader had made its pipe non-blocking, and the fd we receive shares that file
    description, so a blocking `write_all` on the send thread fails partway.
  - 160.4 must clear `O_NONBLOCK` on the received fd, or poll it for writability with
    the 2 s stall timeout, before writing.
- **Point 5, self paste: pass.** `c` then `v` returned the local copy in 1.7 µs, and `p`
  then `b` did the same, with no `receive` call.
- **Clean-up.** Every prototype window was closed through `hyprctl`. CLIPBOARD was left
  holding "spike-160 test done", and PRIMARY was left empty. No input-sharing tool was
  running.
- **The driver** is `target/spike-160/drive.sh`.
  - Hyprland 0.57 uses Lua dispatchers:
    `hyprctl dispatch 'hl.dsp.focus({ window = "address:…" })'` and
    `hl.dsp.window.close(…)`. The old `focuswindow` syntax is rejected.
  - Do not pipe the driver's output: `wl-copy`'s background server keeps the pipe open.

**Source-reading results (before the run).**

**Point 1, attach.**

- `Backend::from_foreign_display` (wayland-backend 0.3.17, `sys/client_impl/mod.rs:271`)
  creates its own `wl_event_queue` on the foreign display. Every proxy the guest creates
  is moved to that queue, so its events never reach winit's queue.
- On drop, the backend destroys its proxies and its queue but does not disconnect a
  display it does not own (`mod.rs:1129-1153`).
- `client_system` reaches the build through winit's own dependency declaration
  (`features = ["client_system"]`), not through `wayland-dlopen`. `wayland-dlopen`
  adds `dlopen`.
- The guest's blocking `roundtrip` at creation is safe on the main thread. Any of winit's
  events it reads are queued on winit's queue, and calloop-wayland-source 0.3.0's
  `before_sleep` finds them pending and does not sleep on them.
- **Drop order:** `EventLoop::run_app` consumes the event loop and drops it, disconnecting
  the display, before the `App` is dropped. The clipboard must therefore be dropped in
  `exiting` (`LoopExiting`), as 160.6 states. Dropping it with the `App` would be a
  use-after-free.

**Point 2, idle serve** (winit 0.30.13,
`platform_impl/linux/wayland/event_loop/mod.rs:260-329`).

- Each pass of `poll_events_with_timeout` flushes, calls calloop `dispatch(timeout)` once,
  then computes the start cause.
- When the pass yields no winit event, the cause is `WaitCancelled`, and
  `dispatched_events` is false. The loop then `continue`s **only when `timeout.is_none()`**
  (`mod.rs:317-323`), without calling the application.
- `timeout` is `None` only under `ControlFlow::Wait`, because `run_app` pumps with
  `None`. Under `WaitUntil` it is `Some`, so the pass breaks out and runs a full iteration
  (`NewEvents(WaitCancelled)`, then `AboutToWait`), where the guest queue is dispatched.
- A `wl_data_source.send` that arrives alone is therefore swallowed under `Wait` (it
  waits for the next winit event) and served under `WaitUntil(far)`.
- The behaviour hangs on that one condition. It is a winit internal, which is why it needs
  160.10's regression test and the `EGUI_UPGRADE_ASSUMPTIONS.md` entry.
- **Only guest-only events depend on it:** `send`, `cancelled` and a selection change
  pushed while freminal is focused. Keyboard enter, which carries the selection offer,
  also reaches winit's keyboard and so always runs an iteration. `EventLoopProxy` sends
  set `dispatched_events` (`mod.rs:126-134`), so read completions work under either flow.
- **Cost:** under `WaitUntil`, wakes that `Wait` swallowed, such as Mesa EGL's
  buffer-release and frame events on its own queue, now run `about_to_wait`. The number
  of thread wakes is unchanged; the main thread does more work per wake. freminal already
  uses `WaitUntil` whenever a repaint deadline is set (`update_control_flow`,
  `event_loop.rs:1025`), so only the deadline-free idle case changes. 160.12 measures it.
- **Mechanisms that do not depend on loop internals**, looked for as point 2 asked:
  - a helper thread that takes `prepare_read` on the guest queue, polls the display fd,
    reads, and wakes the loop through `EventLoopProxy`. It works under `Wait`, but it is
    a second reader on the display fd, the same pattern as the smithay worker (one per
    process instead of one per window). The prototype implements it as
    `--flow wait-helper`, so its wakes can be measured.
  - `pump_events` with a timeout, which spawns winit's own `pump_events mon` reader
    thread (`mod.rs:236-251`). Same cost.
  - `ControlFlow::Poll`, which busy-loops. Rejected.
  - No other hook exists: the Wayland dispatcher callback is internal to winit.
  - **`WaitUntil(far)` is the only zero-extra-wake mechanism.** The helper thread is the
    fallback if the run refutes it, or if a winit upgrade breaks it.

**Point 3, foreign paste.**

- sctk 0.19.2 exposes `data_offer::receive_to_fd(offer, mime, OwnedFd)` and
  `PrimarySelectionOffer::receive_to_fd`. With `std::io::pipe()` (stable since Rust 1.87),
  the prototype needs no `libc` or `unsafe` for the pipe.
- The read runs on a short-lived thread (`spike-clip-read`) and completes through
  `EventLoopProxy`. That wakes the loop under either flow (see point 2).
- smithay-clipboard reads PRIMARY through the same calls, so PRIMARY needs no special
  handling.

**Point 4, copy.**

- winit enables sctk's `calloop` feature, and features unify, so the guest's
  `WritePipe` wraps a calloop `Generic`.
- The prototype therefore duplicates the fd (`as_fd().try_clone_to_owned()`), drops the
  `WritePipe` on the main thread, and writes the duplicate on `spike-clip-send`.
- Rust's runtime ignores `SIGPIPE` and freminal does not change that, so a reader that
  closes early gives the send thread `EPIPE` rather than killing the process.

**Point 5, self paste.** The plan's premise is corrected:

- A round trip through the compositor deadlocks only if the read is **synchronous** on the
  main thread. With 160.5's asynchronous read, it would complete one iteration later,
  through the point 2 behaviour.
- The local-copy short cut is still right: it saves the round trip, and it does not
  depend on point 2.
- **Residual race:** a `cancelled` that is still on the socket is not yet visible, so a
  paste in that window returns our stale text. `dispatch()` before each operation narrows
  the window but cannot close it. This is accepted, as smithay-clipboard accepts it.

**Point 6, egui-winit 0.38.0 with `clipboard` off** (`src/clipboard.rs`, `src/lib.rs`).

- **The stub.** With no backend, `get()` returns `Some(self.clipboard.clone())`,
  `set_text` stores into that `String`, `get_image()` returns `None`,
  `get_primary_text()` returns `None` and `set_primary_text` does nothing.
- **Shortcuts that still become events** (`lib.rs:1141-1165` and `1558-1574`), only while
  `clipboard_shortcuts` is on:
  - Cut: the `Cut` key, command-only `X`, and `Shift+Delete` on Windows;
  - Copy: the `Copy` key, command-only `C`, and `Ctrl+Insert` on Windows;
  - Paste: the `Paste` key, command-only `V`, and `Shift+Insert` on Windows only (on
    Linux, `Shift+Insert` is an ordinary key event).
- **What `Paste` carries.** On a paste shortcut egui-winit reads the stub, turns
  `\r\n` into `\n`, and pushes `Event::Paste` only if the text is non-empty. An empty stub
  therefore produces **no event**, and the key is consumed: no `Event::Key` is emitted
  for it, and the image fallback is not reached because `get()` returned `Some`.
  - The stub becomes non-empty only if a `CopyText` reaches `handle_platform_output`.
    160.7 removes all of them first, so egui widgets would never see a stale stub paste.
- **The PRIMARY read on a middle press is gone** (`lib.rs:900-909`):
  `get_primary_text()` returns `None`, so `Event::MiddleClickPaste` is never pushed.
  - If Task 161 wants middle-click paste in egui text fields, it must inject
    `MiddleClickPaste` itself. `TextEdit` consumes it at `text_edit/builder.rs:915`.
- **`CopyText` still arrives.** egui 0.38.0's `Context::copy_text` sends
  `OutputCommand::CopyText` (`context.rs:2014`). `TextEdit` uses it for Copy and Cut
  (`builder.rs:1248`) and sends `TextSelectionSettled` (`builder.rs:1105`), and label
  selection does the same (`label_text_selection.rs:328-334`). These are independent of
  the feature.
- **The arboard data-control feature goes too.** Only the `clipboard` feature enables
  egui-winit's `arboard` dependency. `wayland`'s `arboard?/wayland-data-control` is
  weak, so with the feature off nothing enables `wayland-data-control`.
  - Without it, arboard on Wayland, which is our fallback, would use X11 through XWayland.
  - **160.2 must enable `wayland-data-control` on its own arboard dependency** if the
    Wayland fallback should use data-control.

**Point 7, wakes.** Pending step 4, in a quiet slot. From source, the guest adds no thread and no
reader, so the worker's ~2.9 wakes and the ~3.1 futex ping-pong wakes per update should
disappear: about 6 of 17. The prototype reports voluntary context switches per thread
and per update for `--mode none|guest|smithay`, and the run script holds the Task 156
`sched:sched_waking` attribution.

**Point 8, headless compositor** (nixpkgs weston 16.0.0, upstream sources read, not
launched).

- **`wl_data_device`: yes.** It is in libweston (`data-device.c`).
- **`zwp_primary_selection`: no.** It is not in weston 16.0.0's generated protocol list
  (`protocol/meson.build`), and no libweston source implements it. weston has no
  data-control either.
- **A seat needs `--fake-seat`.** The headless backend creates a seat ("default", with a
  pointer and a keyboard) only with that option (`backend-headless/headless.c:606-616`,
  `frontend/main.c:4252`). Without a seat there is no data device and no serial.
- **weston does not check selection serials.** `data_device_set_selection` has a FIXME
  and only rejects a serial older than the current selection's. A serial bug would pass
  under weston, so it cannot be the serial test.
- **The window must be mapped to get focus,** so it must present a buffer:
  - with `--renderer=gl` on llvmpipe, the `gl-pixel` environment, EGL clients work;
  - with pixman, it depends on whether Mesa's Wayland EGL falls back to `wl_shm`
    (unverified).
- **`wl-paste` on weston** has no data-control, so it must map a surface to take focus.
  That focus change is itself a winit event, but the later `send` is not, so the test
  still exercises idle serve. Unverified until the first weston run.
- **Alternative for PRIMARY:** sway 1.12 headless (nixpkgs) offers primary selection and
  data-control, and `wtype` 0.5 (virtual keyboard) can give the seat a keyboard and
  serials. Neither has been tried yet.
- **Ruling:** 160.10 uses sway 1.12 headless plus `wtype` (see the rulings above).

**Changes this forces on later subtasks** (applied when each subtask starts; the run
confirmed the premises):

- **160.2:** add `wayland-data-control` to the arboard dependency, for the Wayland
  fallback.
- **160.3:**
  - add the `dlopen` feature to `wayland-backend`, so that `freminal-clipboard` tests
    built without winit behave as the application does;
  - set the latest seat on keyboard `Enter` too. smithay-clipboard sets it only on
    key, modifiers and button, so a copy made before any input in the window fails.
  - The guest must exist before the first window is mapped: create it right after the
    window, before the first frame. Mutter's late-bound-device rule (156.8) applies.
- **160.3–160.5:** smithay-clipboard 0.7.3 is written against sctk 0.20.0. sctk 0.19.2's
  `data_device_manager/` and `primary_selection/` are byte-identical to 0.20.0's, and the
  `seat` differences do not touch the parts used, so the adaptation is mechanical.
- **160.4:**
  - the fd for `send` is duplicated, not moved (point 4);
  - the send thread clears `O_NONBLOCK` on its fd, or polls it for writability with the
    2 s stall timeout, before writing. A reader's non-blocking pipe otherwise fails the
    write with `EAGAIN` (seen in the run);
  - a test covers writing to a non-blocking pipe whose reader drains it slowly.
- **160.6:**
  - the idle control flow is `WaitUntil(now + far)`, and only for the `WaylandGuest`
    backend; X11, macOS and Windows keep `Wait`. The function is named and tested.
  - The workspace `Cargo.toml` comment on duplicate crates loses smithay-client-toolkit
    0.20 and calloop 0.14 when smithay-clipboard leaves the graph.
  - `wl-clipboard-rs` stays in the graph through arboard's `wayland-data-control`.
- **160.10:** sway 1.12 headless plus `wtype`, by ruling, rather than weston (which offers
  no PRIMARY and does not check serials).
- **160.12:** note the unidentified background reader that polls the CLIPBOARD once a
  second on the laptop. Its reads are wakes that are not freminal's own.

**Prototype and run procedure.**

- **Location:** `target/spike-160/` in the task worktree. It is a standalone crate with
  the workspace's `Cargo.lock` copied in, built `--offline` in debug and release, and not
  committed. `src/main.rs` holds the prototype and `RUN.sh` the procedure.
- **Flags:**
  - `--mode guest|smithay|none`;
  - `--flow wait|waituntil|wait-helper`;
  - `--spinner-hz N`;
  - `--exit-after S`;
  - `--copy-bytes N`;
  - `--tick-log`;
  - `--quiet`.
- **Keys:** `c` and `p` copy, `v` and `b` (or a middle click) paste, `i` prints the stats,
  and `q` quits.
- **Steps 1–3 ran on 2026-12-10** through `drive.sh`, with the results above. Step 4 is
  still outstanding.
- **Run, in order (each step needs the go-ahead):**
  1. `RUN.sh wait`, `RUN.sh waituntil` and `RUN.sh wait-helper`: copy, move focus away
     with the keyboard, then run `timeout 5 wl-paste` and
     `timeout 5 wl-paste --primary` from another terminal. Expected: a timeout under
     `wait`, and the text at once under the other two.
  2. `RUN.sh paste`: run `wl-copy` and `wl-copy --primary` in another terminal, then
     paste with `v` and `b` in the prototype. Then repeat with a 20 MB paste and with a
     self paste.
  3. `RUN.sh slow-reader`: a 32 MiB copy read by `wl-paste | (sleep 10; wc -c)`. Expected:
     the spinner keeps redrawing throughout.
  4. In a quiet slot (R6), `RUN.sh wakes` and `RUN.sh idle`, with `RUN.sh perf <pid>` for
     the attribution.

### 160.2 — Crate scaffold, public API and the arboard backend

**Done (2026-12-10).**

- arboard is built with `wayland-data-control`.
- `raw-window-handle` was left out because nothing uses it yet (`cargo machete`). 160.3
  adds it if it needs it.
- `ClipboardError` has four variants: `Unsupported`, `Unavailable`, `NoSerial` and
  `Backend(BackendFailure)`, and none of them carries text.
- The tests run against a fake system clipboard, through a seam.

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

**Done (2026-12-10).**

- The crate has one `unsafe` block, in `wayland_guest`. The workspace has no
  `unsafe_code` lint, so no allow attribute was needed.
- `wayland-backend` is built with `client_system` and `dlopen`. Every crate resolves to
  the same smithay-client-toolkit 0.19.2 as winit.
- Keyboard enter sets the latest seat.
- The seat map is keyed by the seat's protocol id: `ObjectId` cannot be a map key under
  `clippy::mutable_key_type`.
- Until 160.4 lands, `set_text` reports `NoSerial` when it has no serial, and
  `Unsupported` otherwise.
- `raw-window-handle` is still not needed.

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

**Done (2026-12-10).**

- The send thread duplicates the fd, makes it non-blocking, and polls it for
  writability. It gives up after 2 s with no progress, and the stall clock restarts
  after every write that makes progress. It reports a `SendOutcome`.
- A `cancelled` for a replaced source is ignored.
- `nix` (`fs`, `poll`) was added from the workspace, at the version already locked.
- The tests include the slow non-blocking reader (4 MiB), a reader that stalls, and
  readers that close early.
- `own_text` is test-only until 160.5 uses it.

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

**Done (2026-12-10).**

- Reads go through a shared `CompletionQueue` (a mutex plus the waker). The waker is
  called after the lock is released.
- `read_limited` polls the pipe and applies the cap and the stall timeout. Both are
  parameters, so tests can use small values.
- A new payload-free error, `ClipboardError::TimedOut`.
- A paste uses the offer of the focused seat, which is the latest one. With no focused
  seat, it uses the lowest-numbered seat that holds an offer.
- An unsupported kind completes `Unsupported`.
- **Note for 160.6:** a read thread can call the waker after the event loop has exited,
  so the waker must tolerate that. An `EventLoopProxy` send that fails is ignored.
- **Ruling (maintainer, 2026-12-10): a paste while unfocused uses the last offer it
  knows of.** Under the core protocol the compositor gives an unfocused client no newer
  selection, so nothing fresher exists. This needs no code change.
  - 160.6–160.8 document it in the `freminal-clipboard` Wayland module's doc
    comment, since source files are outside this docs commit.
  - 160.11 records it in the `DESIGN_DECISIONS.md` entry.
- **Ruling (maintainer, 2026-12-10): in 160.6 the `EventLoopProxy` waker ignores a
  failed send,** with a payload-free `debug` log.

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

**Done (2026-12-11), together with 160.7 and 160.8 in one commit.**

- **160.6:**
  - `ClipboardHost` (`freminal-windowing/src/clipboard.rs`) is created right after the
    first window and released in `exiting`. It holds the clipboard in `ManuallyDrop`, so
    no other path drops it after the display is gone.
  - `freminal-windowing` has one `unsafe` block.
  - `idle_control_flow` uses `WaitUntil(now + 1 h)` for the Wayland guest only.
  - The waker ignores a failed send.
  - smithay-clipboard, sctk 0.20, calloop 0.14 and the `wl-clipboard-rs` direct dependency
    are gone.
- **160.7:** `route_clipboard_commands` runs before `handle_platform_output`. The copies
  are written right after `run_frame`, because a seventh parameter would trip
  `too_many_arguments`.
- **160.8:**
  - The new `paste.rs` holds `PendingPastes` and the pure `paste_action`. At most
    `MAX_PENDING_PASTES` (16) reads may be in flight (160.C3).
  - Windows Shift+Insert still pastes into the terminal.
  - An empty paste from a shortcut delivers nothing. An application request always gets
    one event.
- **New bench:** `freminal-windowing/benches/clipboard_routing_bench.rs`, group
  `clipboard_routing`.
- **Gate (quiet slot 2, 2026-12-11 10:20; AC, power-saver, 2.0 GHz cap):**
  - Base `5540b06a`, two interleaved passes. No regression over 5% reproduced.
  - `damage_decision/stage_chrome_steady_frame`: +3.80% and +2.36% (about 85 ns). This is
    under the gate, but it is a small and consistent rise.
  - `pointer_gate_*`: noise.
  - `drain_window_commands_*`: flat or faster.
  - `chrome` construct and tessellate: flat.
  - `render_terminal_text_bursty`, direct medians: base 1.404 and 1.418 ms, head 1.406
    and 1.412 ms.
  - `clipboard_routing` (absolute): `empty` 23.9 ns, `typical` 214.8 ns.
  - The logs are in `/tmp/opencode/quiet-slot-2/`.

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
    A failed send (the loop has exited) is ignored, with a payload-free `debug` log
    (ruling, 2026-12-10).
  - Add the unfocused-paste ruling (see 160.5) to the doc comment of
    `freminal-clipboard`'s Wayland module.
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

**Done (2026-12-11).**

- **Windowing API:** `request_clipboard_text(window, kind)` allocates its own token, so
  app tokens cannot collide with the windowing layer's paste tokens. `on_clipboard_text`
  also takes a handle.
- **New modules:** the windowing layer has `app_reads.rs`, which caps app reads at 16. The
  app has `clipboard_reads.rs`, the per-window map from token to purpose.
- **OSC 52 query:** answered asynchronously, with the existing 100 KiB cap. The query
  holds a `Weak` of the pane's reply sender, so a closed pane gets nothing.
- **Removed:** `arboard` from the `freminal` crate.
- **160.C1:** fixed. `PasteRequest` is deleted, and the guard mode travels with the read's
  token.
- **160.C2:** fixed.
- **Also removed:** `WindowHandle::request_paste`, `WindowOp::RequestPaste` and
  `PasteTarget::Application`, which nothing used any more. `pasted_text` is shared from
  the windowing layer.
- **Gate (quiet slot 5; battery, power-saver, 2.0 GHz cap; base `0e254b4a`):**
  - `stage_chrome_steady_frame`: +1.2% and +0.8% (86–87 ns).
  - `drain_window_commands_steady`: +0.2% and −2.2%.
  - `drain_window_commands_reports`: −0.2% and −1.0%.
  - All noise. The logs are in `/tmp/opencode/quiet-slot-5/`.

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
- **Also in this subtask:**
  - **160.C1:** the binding-map paste moves onto the token API, so its guard mode
    survives an asynchronous read. Scope adds `freminal/src/gui/view_state.rs`
    (`PasteRequest`) and `freminal/src/gui/actions.rs`.
  - **160.C2:** fix the stale clipboard comments and delete the dead Ctrl+V paste path.
    Scope adds `freminal/src/gui/terminal/{widget,input,key_input}.rs` and
    `key_vector_tests/emission.rs`.

### 160.10 — Live Wayland test under a headless compositor (sway, by ruling)

**Done (2026-12-11).** The `wayland-test` dev shell was committed separately
(`24da6c9a`).

- **The test:** `freminal-windowing/tests/wayland_clipboard.rs` (`harness = false`, because
  winit needs the main thread).
  - It drives `freminal_windowing::run` with a test `App`.
  - A thread plays `wtype`, `wl-copy` and `wl-paste`, with every wait bounded.
- **The runner:** `cargo xtask test-wayland` (`xtask/src/wayland_test.rs`).
  - It starts sway headless (pixman renderer, no libinput devices) on a private
    `XDG_RUNTIME_DIR`.
  - It removes `DISPLAY`, `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`,
    `HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK` and `I3SOCK` for sway, the test and
    every child.
  - It refuses to run unless the display resolves to a socket inside the private
    directory.
  - It always tears sway down.
- **The CI job:** `.github/workflows/wayland-test.yml`, advisory and dispatched like
  `gl-pixel.yml`.
- **Live results (laptop, 2026-12-11), 7 passing runs:**
  - copy from freminal, then `wl-paste` against the idle loop: 10.7–22.1 ms, for both
    CLIPBOARD and PRIMARY;
  - `wl-copy`, then a freminal paste: 28–66 ms.
- **The test can fail:** with `idle_control_flow` forced to `Wait` for the guest, the
  CLIPBOARD copy case fails with "wl-paste did not finish within 2s".
- **Limitation:** the guest also takes a serial from keyboard enter, so the test exercises
  sway's serial check only weakly. A copy without the key press could also pass.

- **Compositor (maintainer ruling, 2026-12-10):** sway 1.12 headless with `wtype`, not
  weston. weston 16.0.0 offers no PRIMARY and does not check selection serials (160.1
  point 8). Sway offers PRIMARY and data-control, and `wtype` gives the seat a virtual
  keyboard, and so the keyboard focus and serials.
- **Scope:**
  - `flake.nix`: add `sway`, `wtype` and `wl-clipboard` to a new dev shell,
    `wayland-test`. **This stops for the maintainer to run `nix develop`**, per
    `flake-dev-shell-discipline`.
  - a test file `freminal-windowing/tests/wayland_clipboard.rs`, gated by an env var in
    the way the `gl-pixel` tests are gated;
  - an `xtask` subcommand, `test-wayland`, that starts sway headless
    (`WLR_BACKENDS=headless`, software rendering) and runs the test;
  - a CI job modelled on the `gl-pixel` Nix job.
- **The test**, with a real winit event loop on the headless compositor:
  - copy from freminal with the loop idle under the production control flow, then
    `wl-paste` from a child process, which must return the text within 2 s (this is the
    regression test for the winit assumption);
  - `wl-copy` from a child process, then a freminal paste;
  - the same two for PRIMARY;
  - the copy is made with a serial from a `wtype` key press, so sway's serial check is
    exercised.
- **If sway headless cannot host the test** (for example, the window cannot be mapped or
  focused), stop and report. If it is then dropped, this subtask becomes a manual-only
  check in 160.13, marked here with the reason, and keeps its number.

### 160.11 — Documentation

**Done (2026-12-11).**

- **Updated:** `agents.md`, the `freminal-architecture` skill,
  `.github/copilot-instructions.md` and `.github/SECURITY.md`.
- **New entries:**
  - `DESIGN_DECISIONS.md`: "Freminal-Owned Clipboard (Task 160)".
  - `EGUI_UPGRADE_ASSUMPTIONS.md`: A16 (the winit idle wake), plus an updated A15
    (`clipboard` off).
  - `FUTURE_PLANS.md`: B.20, for 160.C5.
- **Rewritten:** the clipboard section of `PROFILING.md`.
- **Added:** the 160.C5 note in `config_example.toml`.
- **Also fixed:** stale references to the hybrid clipboard in `PROFILING.md`,
  `DESIGN_DECISIONS.md` (Paste Guard) and `EGUI_UPGRADE_ASSUMPTIONS.md`.

- **Scope:**
  - `agents.md` (workspace layout and the crate paragraphs);
  - `.opencode/skills/freminal-architecture/SKILL.md` (dependency direction, and the
    crate's charter);
  - `.github/copilot-instructions.md` and `.github/SECURITY.md` (crate lists);
  - `Documents/DESIGN_DECISIONS.md` (a new entry, "Freminal-Owned Clipboard (Task 160)",
    covering why `unsafe`, the backend choice, asynchronous reads, the caps, the hybrid's
    removal, and why an unfocused paste uses the last offer it knew of (ruling, see
    160.5));
  - `Documents/EGUI_UPGRADE_ASSUMPTIONS.md`:
    - a new assumption for the winit Wayland idle-wake behaviour 160.1 proved, with its
      test;
    - an update to A15 for the removed `clipboard` feature;
    - removal of any assumption about the 156.19 display-handle trick;
  - `Documents/PROFILING.md` (the manual clipboard checklist).
  - `Documents/FUTURE_PLANS.md` and `config_example.toml`, for 160.C5: the known
    limitation that an OSC 52 reply can follow a later DA1 reply. Write it as that
    entry's disposition describes.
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
| OSC 52 write while freminal is unfocused, then paste elsewhere | yes      | yes   | yes     | deferred | deferred |

### 160.14 — Review

- A `reviewer` pass over the whole task diff against this section, checking the `unsafe`
  contract, thread lifetimes, the caps, and that no clipboard text appears in logs.
- Every finding is fixed or becomes a `160.CN` entry.

**First review pass (2026-12-12, reviewer, at `65196386`).** Nothing blocking, three
should-fix findings and ten nits. The reviewer re-ran clippy, `cargo xtask test`, machete,
check-windows and `test-wayland`, and all passed. Dispositions:

| Finding                                               | Disposition                                  |
| ----------------------------------------------------- | -------------------------------------------- |
| R1 arboard reads uncapped and synchronous (docs part) | Fix: DESIGN_DECISIONS caps table, guest only |
| R1 (code part)                                        | Fix as 160.C12, Linux only                   |
| R2 DESIGN_DECISIONS in-flight pastes row is wrong     | Fix: an over-cap request pastes nothing      |
| R3 stale `RequestPaste` deferral comment              | Fix                                          |
| R4 no overall read deadline                           | Fix: `READ_TOTAL_TIMEOUT`, 60 s              |
| R5 `Debug` derives that can print clipboard bytes     | Fix: hand-written, lengths only              |
| R6 guest keyboard and pointer not released on drop    | Fix                                          |
| R7 a bound paste lands in the pane active on arrival  | Fix: record the pane with the token          |
| R8 "depends only on ... `freminal-common`" wording    | Fix: "may depend"                            |
| R9 `ESCAPE_SEQUENCE_GAPS.md` header not updated       | Fix                                          |
| R10 OSC 52 reply truncation can split a character     | Fix: cut at a char boundary                  |
| R11 no cap on send threads                            | Fix: `MAX_SEND_THREADS`                      |
| R12 unfocused-copy fallback not live-tested           | Fix: a 160.13 manual row                     |
| R13 the live test checks serials only weakly          | Accepted, already recorded under 160.10      |
| 160.C10                                               | Fix: retry the open at most once per 30 s    |

### Task 160 cleanup entries

#### 160.C1 — Binding-map paste guard mode expires before an asynchronous paste lands

- **Where:**
  - `freminal/src/gui/view_state.rs`: `PasteRequest::advance` expires a request one frame
    after it was made.
  - `freminal/src/gui/actions.rs`: `request_paste`.
- **Impact:**
  - Since 160.8, a paste from another Wayland client arrives through an asynchronous read.
    It can land more than one frame after the request.
  - The binding's guard mode (for example `PasteUnsafe`, the bypass) has expired by then.
    The paste falls back to the mode the event implies, so a bypassing paste can be
    guarded.
  - Synchronous backends (arboard, and our own selection) are unaffected.
- **Fix:**
  - Move the binding-map paste onto the 160.9 token API (`request_clipboard_text` and
    `App::on_clipboard_text`), so the guard mode travels with the read's token.
  - Retire the frame-counted `PasteRequest` expiry for that path.
- **Verification:** a test showing that a completion arriving several frames later still
  applies its own guard mode, and that a request with no completion leaves nothing stale.
- **Schedule:** 160.9. It touches the same app files.

#### 160.C2 — Stale app-side clipboard comments and a dead Ctrl+V paste path

- **Where:**
  - comments in `freminal/src/gui/actions.rs`, `terminal/widget.rs` and
    `terminal/input.rs` that still say egui-winit, or "whichever window", reads the
    clipboard;
  - `key_input.rs` and `key_vector_tests/emission.rs`, which still handle a paste
    appended to a Ctrl+V key record. Production no longer produces one.
- **Impact:** misleading comments and dead handling. There is no behaviour change.
- **Fix:** correct the comments, and delete the dead path together with its tests.
- **Schedule:** 160.9, which touches the app crate.

#### 160.C3 — No bound on in-flight pastes

- **Where:** `freminal-windowing/src/paste.rs`.
- **Impact:** an auto-repeated Paste key can queue foreign reads without limit, and each
  read costs a thread and a pipe.
- **Fix:** a named cap. A request over the cap completes at once as a failed read: an
  application request still gets its one empty paste.
- **Schedule:** fixed in 160.8, before the shared 160.6–160.8 commit.

#### 160.C5 — OSC 52 query reply can follow a later DA1 reply

- **Where:** `freminal/src/gui/rendering.rs` (the `QueryClipboard` arm) and
  `freminal/src/gui/clipboard_reads.rs`.
- **Impact:**
  - With `[security] allow_clipboard_read = true`, an OSC 52 query is answered by the GUI
    once the clipboard read completes.
  - A DA1 sent after it in the same read is answered on the PTY thread at once, so its
    reply can arrive before the clipboard reply.
  - This was already true in kind, because the GUI answered the query. 160.9 made the
    read asynchronous and widened the gap.
- **Fix (candidate):** hold a DA1 reply while a GUI-answered query from the same read is
  still outstanding.
- **Disposition: accepted, documented in 160.11** (maintainer ruling, 2026-12-11; no
  fix). 160.11 adds:
  - a `FUTURE_PLANS.md` entry recording the known limitation, with the candidate fix:
    hold a DA1 reply while a GUI-answered query from the same read is outstanding, with
    a timeout. Revisit if a real application breaks.
  - a one-line note beside `allow_clipboard_read` in `config_example.toml`.

#### 160.C6 — Denied OSC 52 query reply is sent from the GUI, out of stream order

- **Where:** `freminal/src/gui/rendering.rs` (the `QueryClipboard` arm), and
  `freminal-common/src/host_capabilities.rs`.
- **Impact:**
  - This predates Task 160.
  - Under the default `[security] allow_clipboard_read = false`, the empty reply to an
    OSC 52 query is sent from the GUI with `send_gui_reply`, not on the PTY thread. The
    PTY thread cannot answer it, because the policy is not part of `HostCapabilities`.
  - A DA1 sent after the query in the same read can therefore be answered first. That
    breaks the ordering rule in `freminal-reply-path`, in the default configuration.
- **Fix (contract):**
  - Add the clipboard-read policy to `HostCapabilities`, as a named enum alongside
    `KittyFileTransmission` (not a `bool`), and wire it from the config.
  - The handler answers a denied query itself, on the PTY thread and in stream order, with
    the empty payload. It frames the reply with the handler's own writer, and makes it
    S8C1T-aware.
  - The GUI is still told, so it can show the "read blocked" toast. It no longer sends a
    reply for a denied query.
  - A permitted query keeps the asynchronous GUI path (160.9; 160.C5 covers its ordering).
  - Follow `freminal-reply-path`, `freminal-trust-boundary`, and `freminal-config-options`
    if the wiring changes.
- **Tests:**
  - the exact reply bytes in 7-bit and 8-bit mode;
  - the denied reply precedes the reply to a following DA1 in the same read, through
    `handle_incoming_data`;
  - the selection name is stripped of control bytes;
  - the GUI is notified for the toast, and sends no second reply;
  - the policy wiring, from the config to `HostCapabilities`.
- **Schedule:** inside Task 160, after 160.9 is committed, as its own commit (ruling,
  2026-12-11).
- **Done (2026-12-11).**
  - `HostCapabilities` has a new `ClipboardRead { Denied, Allowed }` field.
  - `handle_osc_clipboard_query` answers a denied query with the same `write_gui_reply`
    serialiser that the GUI path uses. It pushes `ClipboardReadDenied`, and for that the
    GUI raises the toast only.
  - The GUI's `QueryClipboard` arm keeps a fail-closed empty reply for the moment between
    a config change and the new capabilities reaching the PTY thread.
  - No benchmark gate: only the OSC 52 arm of `handle_osc` changed, and no
    `freminal-bench-table` group exercises it.

#### 160.C7 — `cell_size_at_equals_the_cell_size_after_switching_to_that_size` is slow

- **Where:** a test in `freminal/src/gui/font_manager.rs`.
- **Impact:**
  - This predates Task 160 and is unrelated to it.
  - The test takes about 30 s alone in the debug profile. It timed out at 120 s once in
    a full `cargo xtask test` run under load (160.C6's run), and passed when re-run.
  - A test that fails on timing alone is a flaky test (`flaky-tests-are-bugs`).
- **Fix:** find out why it is so slow, probably repeated full font loads, and make it fast
  without loosening the timeout.
- **Schedule:** routed to Task 167's lane by the orchestrator (2026-12-11), as a
  follow-on under `flaky-tests-are-bugs`.

#### 160.C8 — The wayland-test workflow is not dispatched yet

- **Where:** `.github/workflows/wayland-test.yml`. It is `workflow_dispatch` only, like
  `gl-pixel.yml`.
- **Impact:** CI does not run the live test until the central scheduler dispatches it.
- **Fix:** add a `freminal-wayland-test` entry next to the `gl-pixel` one in
  `fredsystems/nixos`, `modules/monitoring/master/github-ci-exporter.nix`.
- **Schedule:** stays with the maintainer, who adds the entry in `fredsystems/nixos`
  (ruling, 2026-12-11). It is outside this repository and outside Task 160. It is listed
  in Task 160's final report.

#### 160.C9 — OSC 52 write from an unfocused window is dropped on the Wayland guest

**Fixed (2026-12-11).** The new `wayland/fallback.rs` handles it:

- `fallback_policy`: only `NoSerial` falls back.
- `resolve_copy`: on a successful fallback it releases the guest's copy for that kind, so
  no stale self-paste remains.
- `LazyFallback` opens one arboard backend on the first unfocused copy and keeps it. On
  X11 and XWayland, the data must outlive a single write.
- The live test still passes. The fallback path itself is covered by unit tests only.

- **Where:**
  - `freminal-clipboard/src/wayland/seat.rs` (`copy_authority`);
  - `freminal-windowing/src/clipboard.rs` (`write_copies`).
- **Impact:**
  - The guest refuses a copy without keyboard focus (`NoSerial`), because a compositor
    rejects a selection set without a serial and focus. An OSC 52 write from a background
    job while no freminal window is focused is therefore dropped, with only a `debug`
    line.
  - That matches the smithay path that GNOME used before.
  - But the 156.19 hybrid served unfocused copies on data-control compositors (Hyprland,
    Sway, KWin), so on those compositors this is a regression.
- **Candidate fix:** when the guest answers `NoSerial`, fall back to a one-shot arboard
  write. arboard uses data-control where the compositor offers it, so it needs no focus.
  Elsewhere arboard fails cleanly and nothing changes.
- **Schedule:** fixed inside Task 160 by maintainer ruling (2026-12-11): when the guest
  reports `NoSerial`, the write falls back to arboard, logged at `debug` without payload.
  On GNOME, which has no data-control, arboard goes through XWayland's X11 clipboard or
  fails. The ruling accepts that.

#### 160.C10 — The arboard fallback stays unavailable if it once failed to open

- **Where:** `freminal-clipboard/src/wayland/fallback.rs` (`LazyFallback`) and
  `ArboardBackend::new`.
- **Impact:** if arboard cannot open on the first unfocused copy, for example a transient
  XWayland failure, every later fallback reports `Unavailable` for the life of the
  process. Nothing retries.
- **Fix:** retry opening on a later fallback while the backend is unavailable, with
  backoff, or reopen on each fallback until one succeeds.
- **Schedule:** Task 160, after 160.14's review pass, which decides whether it is worth
  doing or is accepted and documented.

#### 160.C11 (from 165.C4) — OSC 52 reply payload passed through unsanitised

- **Where:** `freminal-terminal-emulator/src/terminal_handler/pty_writer.rs`, the
  serialisation of `GuiReply::Clipboard`.
- **Impact:**
  - `base64_payload` was the only reply field written without filtering.
  - It is safe today, because the only producer base64-encodes. But a malformed value
    could carry ESC, BEL or a C1 code point into the application's input.
- **Fixed (2026-12-12):**
  - `checked_clipboard_payload` validates the payload with the shared
    `freminal_common::base64::decode_strict`: standard alphabet, padding only at the end,
    and a length that is a multiple of 4.
  - A malformed payload becomes the empty reply. It is logged at `warn` with its length
    only, because the GUI is the producer, so a bad payload is an internal bug.
  - Tests cover 14 malformed payloads in 7-bit and 8-bit framing, and valid payloads
    passing through byte-identical.
- **Routed** from lane E (Task 165, 165.C4) by the orchestrator.

#### 160.C12 (from 160.14 R1) — arboard reads block the main thread, uncapped

- **Where:** `freminal-clipboard/src/arboard_backend.rs` (`request_text`).
- **Impact:**
  - A read through arboard runs synchronously on the main thread, with no size cap and no
    timeout.
  - On the Linux Wayland fallback, arboard's read has no timeout at all, so a selection
    owner that never writes freezes the GUI.
  - This predates Task 160: egui-winit's arboard behaved the same.
- **Fix:**
  - On Linux only, run each arboard read on a short-lived `freminal-clip-read` thread. It
    completes through the completion queue.
  - A read with no answer within 2 s completes `TimedOut`, and its late answer is dropped.
  - The returned text is capped at 64 MiB.
  - macOS and Windows stay synchronous, as before.
- **Schedule:** fixed inside Task 160 after the first review pass.

#### 160.C13 (from 160.14 R7) — A bound paste for a pane that is no longer active

- **Where:** `freminal/src/gui/clipboard_reads.rs`, and the pending-paste drain, which
  drains only the active pane.
- **Impact:**
  - Since the R7 fix, a binding-map paste is stashed in the pane that asked.
  - If the user switches pane or tab before the read completes, the paste waits in that
    pane's `pending_paste`. It runs, through the paste guard, when the user returns to
    the pane.
  - Before the fix it went to whichever pane was active on arrival.
- **Options:**
  - keep this deferred delivery;
  - drop a paste whose pane is no longer active;
  - deliver it to the inactive pane at once.
- **Schedule:** maintainer decision (asked in the report after the second round of review
  fixes). Deferred delivery stands until then.

#### 160.C4 — Middle-click PRIMARY paste into egui text fields

- **Where:** egui-winit with `clipboard` off never emits `MiddleClickPaste` (160.1,
  point 6).
- **Impact:**
  - On Linux, a middle click in a Settings text field pastes nothing. Before this task,
    egui-winit's own PRIMARY read served it.
  - Terminal PRIMARY was never implemented, and is Task 161.
- **Fix:** Task 161 injects `egui::Event::MiddleClickPaste` from a PRIMARY read made
  through the clipboard. `TextEdit` consumes it.
- **Schedule:** Task 161, which owns PRIMARY, including middle-click paste.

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
  - **160.C4:** a middle press over a focused egui text field (Linux only) reads PRIMARY
    through the same request and injects `egui::Event::MiddleClickPaste { pos, text }`.
    egui-winit with `clipboard` off no longer does this.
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
number. The order of 162.3–162.7 is set by 162.2's ranking.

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

### 162.6 — Reuse the harfrust buffer (candidate 3)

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

- **Scope:** `freminal/src/gui/shaping.rs` (`segment_line`).
- **What:** remember the last `(char, GlyphStyle) → (FaceId, u16)` within a line, and skip
  `resolve_glyph` when the next cell repeats it. This is common for borders, spaces and
  braille runs. The memo is reset at each line start.
- **Tests:** a line of repeated glyphs resolves once (through the existing glyph-cache stats
  seam); the output is unchanged.
- **Gate:** `before_162`, 5%.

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

### 164.4 — Benchmark and before/after (quiet slot)

- **Scope:** new `freminal/benches/font_fallback_bench.rs` and its `[[bench]]` entry in
  `freminal/Cargo.toml`.
- **What:**
  - **Fixture:** a tempdir of 200 face files made from the bundled fonts.
  - **Rows:**
    - `fallback_index/build/200_faces`;
    - `fallback_index/lookup/{hit,miss}`;
    - `fallback_lookup/uncovered/{walk,index}`, which is `try_system_fallback` for a new
      uncovered codepoint on a fresh cache, with an empty versus a ready handle.
  - Take the "before" figure from the `walk` row on the same fixture, in the same quiet
    session, and record the CPU settings (R6).
  - Also record, once, the real system index's build time and face count on this laptop,
    from the `info` log.
- **Gate:**
  - `index` must be at least 100× faster than `walk`;
  - if the real build exceeds 2 s on this laptop, stop for the maintainer (the `read-fonts`
    question).

### 164.5 — End-to-end check (needs go-ahead)

- **Scope:** no source change.
- **What:**
  - With `--frame-times` on this laptop, print a never-seen uncovered codepoint, then a
    screen of Nerd Font icons and CJK, before and after the change.
  - Zoom in and out three times through the settings path, which exercises the `rebuild`
    clear.
- **Deliverable:** the first-use frame times, and the zoom frame times, against the
  540–824 ms recorded before v0.13.1.

### 164.6 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `164.CN` entry.
