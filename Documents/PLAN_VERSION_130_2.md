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

**Findings (2026-12-11; done).**

- **Data.** There are eight complete runs, not seven: 2026-12-04 to 2026-12-11.
  - The first seven fuzzed pre-v0.13.1 code (`c4cbd6b2`, `21d55b56`, `9d6a2c18`).
  - The 12-11 run (`c70db3dc`) is the first on v0.13.1 code (PR #604), and the first to
    include `terminal_state_host_media`.
  - Sources: the run logs, step timings, `fuzz-nightly-findings` artifacts and the corpus
    repository's commits and tree, read through `gh` into `/tmp/opencode` and deleted
    afterwards.
- **What the numbers mean.** `cov` and `ft` are the fork-mode parent's totals. exec/s is total
  executions over wall time, summed across the 8 workers. "Last quarter" is the share of a
  run's growth that came in its final 25% of time, as a median over the 12-04 to 12-10 runs.

| Target                      | Plan | `cov`, 12-04 → 12-10       | Last-quarter cov/ft | exec/s | `cov`, 12-11    | Verdict             |
| --------------------------- | ---- | -------------------------- | ------------------- | ------ | --------------- | ------------------- |
| `terminal_state`            | 50   | 17,370 → 18,099; +50–130/n | 0.19 / 0.11         | ~575   | 20,225 → 21,255 | Growing; v0.13.1    |
| `terminal_state_host_media` | 10   | not in those runs          | —                   | —      | 3,287 → 4,317   | New; growing        |
| `frec_parse`                | 30   | 21,107 → 21,585; +30–85/n  | 0.28 / 0.24         | ~220k  | 21,587 → 21,634 | Slow growth         |
| `config_toml`               | 30   | 6,798 → 7,148; +40/n       | 0.16 / 0.20         | ~63k   | 7,147 → 7,214   | Slow growth         |
| `layout_toml`               | 30   | 5,559 → 5,778; +0–45/n     | 0.06 / 0.15         | ~44k   | 5,771 → 5,811   | Slowing             |
| `ansi_parser`               | 25   | 5,878 → 5,890 after 1st n  | 0.00 / 0.13         | ~23k   | 5,890, flat     | Plateaued           |
| `compact_row`               | 5    | 793, flat                  | 0 / 0               | ~500k  | 1,069 → 1,153   | Flat; v0.13.1 grows |
| `kitty_graphics_parse`      | 5    | 551, flat                  | 0 / 0               | ~730k  | 573 → 599       | Flat; v0.13.1 grows |
| `osc99_parse`               | 10   | 707, flat                  | 0 / 0               | ~240k  | 707, flat       | Plateaued           |
| `sixel_parse`               | 10   | 362, flat                  | 0 / 0               | ~3.8k  | 363, flat       | Plateaued; slow     |
| `base64`                    | 5    | 297, flat                  | 0 / 0               | ~115k  | 296, flat       | Plateaued           |

(`/n` is per night.)

- **`ft` growth.** It follows `cov`. `terminal_state` went from 88.9k to 98.2k over the seven
  nights, then from 105.5k to 124.4k on 12-11. `ansi_parser` added about 70 a night. The flat
  targets added 0–2.
- **Corpus files before and after the push's minimisation.** Medians over the seven runs:
  - `terminal_state`: 10,778 → 10,485. Every other target lost under 1%.
  - On 12-11: `terminal_state` 15,049 → 12,605, `compact_row` 1,034 → 803,
    `terminal_state_host_media` 883 → 662.
  - The corpus repository holds 43,500 files: about 60 MB in its tree, 22 MB packed. It
    grows by about 0.2–0.5 MB a night.
- **Findings: none in the eight runs.** Every target ended at `oom/timeout/crash: 0/0/0`, and
  every `findings.md` lists 0. The tracking issue #571 is closed. All of its traffic came from
  the October runs; one comment reported 57,876 finding files.
- **Timing.** No run was scaled. Runs started at 01:00–01:02 UTC; 12-04, the last `schedule:`
  run, started at 01:57. They ended at 04:31–04:46, more than 3 h before the 08:00 limit.
  Actual minutes matched the plan to within 0.3 min.
- **Time outside fuzzing: 12–16 min per run.**
  - Pull: 0.4–0.7 min.
  - Builds and corpus load inside the fuzz step: 5.5–6.8 min.
  - Push: 5.7–8.8 min.
  - Most of this is **22 rebuilds**. `cargo fuzz build <t>` runs once per target in the fuzz
    step and again in the push step. Each one recompiles `freminal-terminal-emulator` and
    `freminal-fuzz`, at about 25 s each, about 9.5 min a night (165.C1).
  - The workflow allows 45 min for this overhead.
- **Answer to (a).**
  - **Wasted time.** 55 of the 200 minutes went to targets that found nothing new for seven
    nights: `ansi_parser` 25, `osc99_parse` 10, `sixel_parse` 10, `base64` 5,
    `kitty_graphics_parse` 5. `compact_row` (5) was also flat until v0.13.1 arrived.
  - **Low-risk inputs.** 90 minutes went to the three local-file parsers (`frec_parse`,
    `config_toml`, `layout_toml`). They grow slowly and steadily, but their inputs are files
    the user loads, not terminal output.
  - **The trust boundary.** `terminal_state` is the target that sits on it. It grew every
    night, gained 1,030 edges on the first v0.13.1 night, and is the slowest target per input
    (165.3 D).
  - **A stale comment.** `nightly-plan.txt` says `sixel_parse` is throttled by an open crash.
    That crash is fixed; its slowness is intrinsic (165.3 D).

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

**Findings (2026-12-11; done).** Sources: the workflow, `xtask/src/fuzz/args.rs`, the run
logs, fredhub's runner unit (`hosts/linux/fredhub/configuration.nix`) and the upstream
`services.github-runners` module, the alert rules, and Prometheus on corehub
(`192.168.31.20:9090`, read-only `query_range`, 1-min steps, 00:00–06:30 UTC on 2026-12-03 to
2026-12-11; 12-03 had no run and is the control). Series used, for `hostname="fredhub"`:

- CPU: `node_hwmon_temp_celsius` (`Tctl`), and busy share
  `1 - avg(rate(node_cpu_seconds_total{mode="idle"}))`.
- Case: the mainboard-ambient sensor (`cros_ec` `temp3`).
- Drive: `smartctl_device_temperature{temperature_type="current"}` (what the alert reads) and
  the NVMe hwmon sensors.
- Disk: `rate(node_disk_written_bytes_total{device="nvme0n1"})`.

- **The alert.** `SmartDriveHot` (`alert-rules/smart-alerts.yaml`):
  `smartctl_device_temperature{temperature_type="current"} >= 50` held for 30 min, severity
  `warning`. On every run the drive crossed 50 °C **5–7 min after the CPU load started**, so
  the alert fires 35–37 min in, plus scrape and evaluation delay. That matches the 30–45 min
  the maintainer sees. The drive then sat at 57 °C (median) for 204–242 min a night.
- **Heat verdict: driven by the CPU and the case, not by disk writes.**
  - Over all eight run windows, drive temperature correlates with:
    - `Tctl`: r = 0.95;
    - mainboard ambient: r = 0.99;
    - CPU busy: r = 0.89;
    - disk write rate: r = 0.20.
  - Per target, the drive sat at 57.0–58.2 °C whether the target wrote 0.7 MB/s (`base64`) or
    10.4 MB/s (`frec_parse`).
  - During the runs, `Tctl` held at **99–100 °C** (the CPU's limit). CPU busy was only about
    25% (8 of 32 threads) and the mainboard ambient was 63–65 °C. The cooling saturates at
    about 8 busy threads.
  - On the control night, a 15-min fleet-CI burst at 12–18% CPU took the ambient from 37 to
    54 °C and the drive from 33 to 53 °C. That burst also wrote at 55–61 MB/s. Its write spikes
    lifted the NVMe controller sensor by up to 25 °C at once, but the composite temperature
    the alert reads followed the ambient.
  - **Inference:** 4 workers (12.5%) would very probably still pass 50 °C, only more slowly.
    This is not measured; 165.6 can measure it with the maintainer's go-ahead.
- **Disk writes during a run.** Average 3.7–4.2 MB/s, p95 8–11 MB/s, peaks to 29 MB/s during
  the push. The idle baseline is 0.03–0.3 MB/s. That is **about 50–90 GB written a night**,
  roughly 20–30 TB a year. The drive was at 2% of its endurance in August.
- **Where the writes come from:**
  - **libFuzzer fork mode's temp directory (the main source).** Each target's log shows
    `starting to fuzz in /tmp/nix-shell.XXXX/libFuzzerTemp.FuzzWithFork<pid>.dir`. `nix develop`
    puts `TMPDIR` under `/tmp`. The runner unit has `PrivateTmp=true` (upstream default), which
    is a private directory on the root ext4 NVMe; fredhub has no tmpfs `/tmp`.
    - Every fork job (150–211 per target per run) gets a seed-list file, a log, and a directory
      of new inputs, and the parent merges them back.
    - Write rate follows corpus size times job turnover: `frec_parse` (10.8k files) 10.4 MB/s,
      `ansi_parser` 5.9, `config_toml` 4.4, `layout_toml` 3.9, `terminal_state` 2.2 (slow jobs),
      `base64` 0.7.
  - **The push step's merges.** They also use `TMPDIR`; one control file was 1.2 MB, with
    peaks up to 29 MB/s.
  - **Not on disk.**
    - The runner's work directory is the unit's `RuntimeDirectory`,
      `/run/github-runner/freminal-fuzz`, which is tmpfs. That is also `HOME`.
    - So the checkout, `fuzz/target`, the corpus (`RUNNER_TEMP`), the artifacts, the 22 cargo
      rebuilds and the nix eval cache are all in RAM. The unit cleans the work directory at
      start, so the "non-ephemeral" build cache lasts only until the next service restart.
  - **Small or unmeasured:** the runner's `_diag` logs in its `StateDirectory` (on disk), and
    nix store paths substituted when `flake.lock` changes.
- **Ways to cut disk writes, whatever caused the heat:**
  1. **Point `TMPDIR` at tmpfs.**
     - Repository side: export `TMPDIR="${RUNNER_TEMP}/tmp"` in the fuzz and push steps before
       `nix develop`. It is already tmpfs, about 4 lines.
     - nixos side, the alternative: a tmpfs `/tmp` for the unit through
       `TemporaryFileSystem=/tmp:size=…`, set by the maintainer.
     - Removes almost all of the 50–90 GB a night.
     - **Memory cost:** what the fork temp directory holds at once: 8 in-flight jobs' seed
       lists, logs and new inputs, plus one merge control file. The estimate is tens of MB,
       and well under 1 GiB worst case, charged to the unit's `MemoryMax=40G`. This is **not
       measured**: 165.6 samples it with `du` at the maintainer's go-ahead.
  2. **Build once per run.** Saves about 9.5 min of full-CPU compile a night (heat, not disk:
     the target directory is already on tmpfs). See 165.C1 and 165.4 (d).
  3. **Shorter sessions.** Writes scale with fuzzing minutes; see 165.4 (b).
  - Nothing else is worth batching: corpus and artifact writes are already in RAM.
- **Answer to (b), part.**
  - The heat comes from CPU duty: 8 workers at about 100 °C `Tctl` in a poorly ventilated case.
  - **At 8 workers the alert fires on any session longer than about 35 min.** No session
    length within reason avoids it.
  - What reduces it is **less CPU time** (fewer fuzzing minutes, fewer rebuilds), **better
    cooling**, or **an alert ruling**. The last two are the maintainer's, in the nixos
    repository.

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

**Findings (2026-12-11; done).** All coverage below is **unmeasured** and reasoned from the
harness code and the code it reaches.

- **Tooling.** The fuzz shell has `cargo-fuzz` 0.13.2 and the pinned nightly
  (`rustc 1.102.0-nightly 2026-11-13`), but no `llvm-profdata` or `llvm-cov`. That toolchain's
  `rustlib/bin` has no LLVM tools, so `cargo fuzz coverage` cannot produce a report.
- **What measuring needs.** The `llvm-tools-preview` extension on `fuzzToolchain` in
  `flake.nix`, for example `rust-bin.nightly.<date>.default.override { extensions = [
  "llvm-tools-preview" ]; }`. That is a flake change for the maintainer under
  `flake-dev-shell-discipline`, proposed in 165.4 (d).

**Harness facts the mapping depends on.**

- **`terminal_state`** (`fuzz_targets/terminal_state.rs`):
  - uses `TerminalEmulator::new_headless(None)` and resizes once, before any bytes;
  - feeds the input in chunks, builds a snapshot every 4 chunks, and clears window commands
    and drains replies;
  - leaves its host capabilities at their defaults: OSC 99 `Unsupported`, kitty file transfer
    `Refused`. `terminal_state_host_media` turns on only file transfer.
- **`ansi_parser`** drives the parser only.
- **Every target** runs with `-max_len=65536`.

**A. Surfaces and reach.**

- **Reached:**
  - the CSI router with prefix and intermediate forms;
  - kitty chunk assembly and `base64`;
  - tmux passthrough;
  - colour specs (through OSC 4/10–19/104);
  - OSC 99 parsing, OSC 22, SGR with colon sub-parameters, and OSC 133/1338/7, 8, 0/1/2;
  - kitty graphics parsing, placement, relative placement, z-layers, the delete targets, and
    host media (`terminal_state_host_media`);
  - sixel, DECSLRM, DECDWL and wrap;
  - config, FREC and compact rows.
- **Partly reached:**
  - **Replies.** XTGETTCAP, DECRQSS, DA, DECRQM, DSR/CPR and `CSI t` are generated, but
    nothing checks their bytes.
  - **Size caps.** APC/OSC at 1 MiB, DCS at 64 MiB and OSC 52 cannot be reached with 64 KiB
    inputs.
  - **Unicode width and segmentation.** Reached only through printing, with no invariants.
  - **Kitty PNG and zlib decode.** One valid PNG seed; checksums block random mutation.
  - **Kitty keyboard.** `CSI = f;m u` has no seed or token.
  - **iTerm2 `File=`.** In the dictionary, but no seed.
  - **Layout.** No round-trip check, and `apply_variables` is skipped on purpose.
- **Not reached:**
  - **The OSC 99 handler** (reassembly, the pending map and its caps, icons, the `p=?` reply).
    `notify_99.rs` returns early when OSC 99 is `Unsupported`.
  - **Resize or cell-size change on populated content** (reflow remap, placement rescale and
    eviction, anchors).
  - **Scrollback compaction, LZ4 compression, decompress-on-read, and the scrolled snapshot
    window.** These are called only from `freminal/src/gui/pty.rs`.
  - **The bounded reply queue and byte budget.** `new_headless` uses an unbounded channel.
  - **`write_gui_reply` and its sanitisers.**
  - **`freminal-notify` icon decode and markup escape** on OSC 99 payloads. That module is
    private and not a fuzz dependency.
  - **The OSC 1338 HISTFILE history parsers.** They live in the binary crate, behind an
    allow-list and `SymlinkPolicy::Refuse`.

**B. Gaps, ranked by trust-boundary risk, with remedies.**

| #   | Risk   | Gap                                                             | Remedy                                                                | Complexity                          |
| --- | ------ | --------------------------------------------------------------- | --------------------------------------------------------------------- | ----------------------------------- |
| 1   | High   | OSC 99 handler never runs                                       | `terminal_state`: OSC 99 supported, feature bits from the header byte | ~10 lines; no invariant             |
| 2   | High   | No resize or cell-size change mid-stream                        | `terminal_state`: `set_win_size` at a header-chosen chunk             | ~15 lines; no invariant             |
| 3   | High   | Compaction, compression, scrolled snapshots unreached           | `terminal_state`: idle-tick calls every N chunks; set a scroll window | ~15 lines; optional differential    |
| 4   | High   | Reply bytes unchecked; GUI-reply sanitisers and budget unfuzzed | Reply invariant; new `gui_reply` target; bounded channel with budget  | ~25 + ~40 + ~20 lines; 2 invariants |
| 5   | Medium | Size caps above 64 KiB unreachable                              | New `string_caps` target expanding a short repeat spec                | ~40 lines; output-bounded check     |
| 6   | Medium | `freminal-notify` icon decode on untrusted bytes                | New target plus a feature-gated re-export (outside lane E's files)    | ~40 lines; pulls `zbus` into fuzz   |
| 7   | Medium | Valid PNG and zlib payloads rare                                | Seeds and dictionary tokens only                                      | Seeds only                          |
| 8   | Medium | Five targets have no dictionary                                 | Dictionaries for kitty, OSC 99, sixel, config and layout              | 5 files; ~10 lines of `xtask`       |
| 9   | Low    | No direct `parse_color_spec` target                             | Small new target                                                      | ~15 lines; stable re-parse          |
| 10  | Low    | No Unicode differential target                                  | New target over `segment`, `graphemes`, widths                        | ~35 lines; spec check first         |
| 11  | Low    | Layout has no round trip                                        | `to_toml_string` then re-parse equality                               | ~8 lines                            |
| 12  | Low    | Shell-history parsers in the binary crate                       | Needs an extraction first (`freminal-extend-or-extract`)              | ~150 lines moved; low value         |

Notes on the table:

- **Gap 4's reply invariant:** no CR, LF, NUL or DEL, no C0 except ESC and BEL, and no
  `DCS tmux;` framing. Before enabling it, confirm that no kitty reply echoes application text
  legitimately.
- **Gap 5's risk:** the worst-case run time per input.

**C. Dictionary and seed tokens.**

- **`ansi.dict` has:**
  - C0/C1 controls, DA1 and `[>c`, DSR `6n`, `CSI t`, `[>1u` and `[?u`, and `38;2;`, `48;5;`,
    `58;5;1m`;
  - OSC 0, 2, 7, 8, 22 (all forms), 52, 99, `133;A`, `1337;File=`, `1338;HISTFILE=`;
  - DCS `+q`, `$q`, sixel and `tmux;`;
  - most kitty keys, including `P/Q/H/V`, `z`, `C`, `U` and the delete targets `I`, `x`, `Y`,
    `z`, `p`;
  - the sixel tokens, and wide, combining and ZWJ UTF-8.
- **`ansi.dict` lacks:**
  - **CSI forms:** `[<u`, `[=1;1u`, `[=c`, `[>q`, the DECRQM forms (`$p`), `[ q`, `[!p`,
    XTSMGRAPHICS, `[14t`/`16t`/`18t`/`21t`, `[?996n`.
  - **Modes:** `?3 ?40 ?47 ?1047 ?1048 ?80 ?1070 ?2027 ?2031 ?2048 ?1016 ?1004 ?7727`.
  - **OSC:** 1, 4, 9 (including `9;4`), 10–19, 104, 110–119, 777, 66.
  - **ESC and SGR:** S7C1T/S8C1T and doubled ESC; `[4:3m`, `[58:2::`, `[59m`, `[38:2::`,
    `[21m`, `[53m`.
  - **DECRQSS and XTGETTCAP:** the DECRQSS arguments, and the XTGETTCAP hex names (`RGB`, `Tc`,
    `Su`, `Ms`, `Smulx`, `Setulc`, `query-os-name`, `u`).
  - **Kitty keys:** `a=q/f/a/c`, `t=f/t/s`, `o=z`, `f=24/32`, `i= I= p= s= v= S= O= r= q=`, and
    the delete targets `a A n N c C f F q Q r R i`.
  - **PNG signature and chunk tags.**
- **`seeds/terminal_state` (46 files) lacks:** `CSI = f;m u`, `rgbi:`, OSC 1338/9/777/66 and
  110–119, iTerm2 `File=`, XTSMGRAPHICS, `?3h`/`?40`, `?1070`, `?2027`, `?2048`, `58:2::`, and
  the DECRQSS `SP q` and `"p` forms.
- **No dictionary:** `kitty_graphics_parse`, `osc99_parse`, `sixel_parse`, `config_toml`,
  `layout_toml`. Each has an obvious one: its own keys, or its sections and keys.

**D. Throughput (reasoned).**

- **`terminal_state` at about 70 exec/s per worker.**
  - **Snapshots.** One per 4 chunks; the mean chunk is about 65 bytes (`fuzz/src/lib.rs`). A
    64 KiB input therefore builds about 250 snapshots, and up to about 6,500 for a low seed
    byte.
  - **Grid size.** The grid is uniform up to 256 × 120, a mean of about 9,000 cells, and each
    snapshot flattens it.
  - **Cheap fixes:**
    - cap snapshots per input (for example 32 evenly spaced, plus the last);
    - map the size bytes to a table that keeps the edge widths (1–5, 80, 132, 256);
    - lower `-max_len` for this target to 16–32 KiB (the largest seed is 16 KiB).
  - **Header-range bug (165.C2).** The header's `cols = 1 + b % 300` on a `u8` never exceeds
    256.
- **`sixel_parse` at about 3.8k exec/s.** The cost is in the data: a raster declared up to
  4096 × 4096 (64 MiB, zero-filled), and `!9999~` repeats (about 60k pixel writes per 7 bytes).
  The corpus skews toward large canvases. The cheap fix is a per-target `-max_len` of 4–8 KiB.
  Do not cap the raster in the harness: the cap-boundary regressions must replay.
- **Answer to (c).**
  - **v0.13.1's new handler code** is reachable only through `terminal_state`, which explains
    its jump on 12-11.
  - **The biggest gaps are code `terminal_state` never calls:**
    - the OSC 99 handler;
    - resize on populated content;
    - the idle-tick compaction and compression;
    - checks on the bytes of the replies it does generate.
  - **The parse-only targets** have plateaued. What they need is dictionaries and seeds, not
    time.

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

**Proposal (drafted 2026-12-11; approved in full on 2026-12-11, see 165.5).** Each item gives its
benefit and a plain complexity estimate (R8), and ends with a recommendation.

**(a) Time plan.**

- **Proposed `nightly-plan.txt`: 90 min, down from 200.**

  | Target                      | Min |
  | --------------------------- | --- |
  | `terminal_state`            | 40  |
  | `terminal_state_host_media` | 12  |
  | `frec_parse`                | 8   |
  | `config_toml`               | 6   |
  | `layout_toml`               | 6   |
  | `compact_row`               | 4   |
  | `kitty_graphics_parse`      | 4   |
  | `ansi_parser`               | 4   |
  | `sixel_parse`               | 2   |
  | `osc99_parse`               | 2   |
  | `base64`                    | 2   |

- **Reasons:**
  - The terminal-stream targets carry the trust boundary and are still growing: 52 of 90
    minutes, 58% against 30% today.
  - `compact_row` and `kitty_graphics_parse` started growing again on v0.13.1 code.
  - The three local-file parsers keep a top-up. Their growth is slow and their risk is low.
  - The four plateaued parse-only targets get 2–4 min each. Their gains will come from the
    dictionaries in (c), not from time.
  - **Retune** after the (c) harness changes land, since they change `terminal_state`'s
    exec/s and reach.
- **Benefit:** about 55% less CPU-hot time a night. The fuzzing minutes saved are the ones
  165.1 shows produced nothing.
- **Complexity:** edit one file and the README's total. No code.
- **Recommendation:** take it.

**(b) Session length, cadence, workers and disk.**

- **Options:**
  - **B1. One shorter nightly**, the (a) plan, about 105 min with overhead. No new
    mechanism.
  - **B2. Short nightly plus a weekly long run.** A second plan file, a workflow input to pick
    it, and a weekly scheduler entry in `github-ci-exporter.nix`. About 20 lines here plus a
    nixos change. It buys depth for slow growers.
  - **B3. Fewer workers (4).** No code (the `jobs` input). Probably still passes 50 °C, only
    later (165.2). It halves the throughput per minute.
- **Recommendation:**
  - **Take B1 now**, keep 8 workers, and **measure in 165.6** (window `none`, the new plan).
  - **Revisit B2** only if `terminal_state` coverage stalls under B1.
  - **Skip B3 unless 165.6 shows it keeps the drive under 50 °C.** A one-off run at 4 workers
    can test that, with the maintainer's go-ahead.
- **The alert.** No session length within reason stops `SmartDriveHot` firing: the drive
  passes 50 °C 5–7 min into any 8-worker load. Ending it needs **case cooling**, or **a
  per-host threshold or `for:`** on fredhub. Both are the maintainer's calls, in hardware and
  the nixos repository.
- **Disk.**
  - **Take:** `TMPDIR` on the work directory's tmpfs (165.2, mitigation 1).
    - **Benefit:** removes about 50–90 GB of NVMe writes a night.
    - **Complexity:** about 4 workflow lines; no nixos change.
    - **Memory:** estimated tens of MB, confirmed in 165.6.
  - **Alternative:** the same through the runner unit in nixos (`TemporaryFileSystem=/tmp`).
    That one is the maintainer's to make.

**(c) Targets and harness, in priority order.**

1. **`terminal_state` reach.** These are gaps 1–3, one subtask each, with seeds:
   - turn on OSC 99 support from header bits;
   - one resize or cell-size change mid-stream;
   - an idle-tick compaction and compression call, plus a scrolled snapshot window.
   - **Benefit:** the highest-risk unreached code.
   - **Complexity:** about 10–15 lines each, no new invariants.
   - **Recommendation:** take all three.
2. **`terminal_state` throughput** (165.3 D):
   - a cap on snapshots per input;
   - a table for the size bytes, which also fixes 165.C2;
   - a per-target `-max_len` for `terminal_state` (32 KiB) and `sixel_parse` (8 KiB), through
     a table in `xtask/src/fuzz/args.rs`.
   - **Benefit:** probably several times the exec/s on the most valuable target. This is
     measured in 165.6.
   - **Complexity:** about 20 harness lines, plus about 20 `xtask` lines with a unit test.
   - **Recommendation:** take it.
3. **Reply bytes** (gap 4):
   - first the invariant in `terminal_state`, after a spec check of which replies may echo
     text;
   - then a `gui_reply` target;
   - the bounded-channel variant last.
   - **Benefit:** guards the one path where a terminal writes back to the application (reply
     injection).
   - **Complexity:** about 25, 40 and 20 lines, with two new invariants.
   - **Recommendation:** take the invariant and `gui_reply`; defer the budget variant to a
     later retune.
4. **Dictionaries and seeds** (gaps 7 and 8, and list C):
   - new dictionaries for the five targets that have none;
   - the missing `ansi.dict` tokens;
   - the missing `terminal_state` seeds, including PNG and `o=z` payloads.
   - **Benefit:** the cheapest way to move the plateaued parse targets.
   - **Complexity:** data files, plus about 10 lines of `xtask` (`dictionary_for_target` and
     its test).
   - **Recommendation:** take it.
5. **`string_caps` target** (gap 5).
   - **Benefit:** reaches caps above 64 KiB.
   - **Complexity:** about 40 lines; the risk is slow inputs.
   - **Recommendation:** take it after items 1–4, with its own `-max_len`.
6. **Low-risk extras** (gaps 9–11): a colour-spec target, a Unicode differential target, and a
   layout round trip.
   - **Benefit:** low.
   - **Complexity:** 8–35 lines each. The Unicode invariants need a spec check.
   - **Recommendation:** take only the layout round trip (8 lines); schedule the other two
     with a later Unicode or colour change.
7. **Not recommended now:**
   - **The `freminal-notify` icon-decode target** (gap 6). It needs a visibility seam in
     another crate, and pulls `zbus` into the fuzz build. Schedule it with the next
     `freminal-notify` change.
   - **The shell-history extraction** (gap 12). About 150 lines moved for a parser whose input
     is the user's own file.

**(d) Other.**

- **Build once per run.**
  - Stop the 22 rebuilds (about 9.5 min a night of compile at full CPU):
    - fix the `build.rs` rerun cause (165.C1);
    - and/or have `xtask` build every target once per run, with the push step reusing the
      binaries.
  - **Complexity:** a few `build.rs` lines (outside lane E's files) or about 30 `xtask` lines.
  - **Recommendation:** fix the cause (165.C1). Add the `xtask` change only if the cause
    cannot be fixed cleanly.
- **Lower the workflow's overhead allowance** from 45 to 25 min. The measured overhead is
  12–16 min. One line in two places. **Recommendation:** take it with (a).
- **Committed report.**
  - A `cargo xtask fuzz-report <log>` that turns a downloaded nightly log into the 165.1 table
    (per-target plan and actual minutes, `cov`/`ft` start and end, last-quarter share,
    exec/s, findings).
  - **Benefit:** every retune stops repeating 165.1 by hand.
  - **Complexity:** about 250 lines with tests.
  - **Recommendation:** take it. Drive-temperature correlation stays out of it: Prometheus
    access is machine-specific.
- **Findings issue.** No noise now: zero findings in eight runs, and #571 is closed. The
  October flood came from crashes since fixed. Name-based deduplication works.
  **Recommendation:** no change.
- **Corpus growth.** 22 MB packed, growing about 0.2–0.5 MB a night. **Recommendation:** no
  change. Squash it if it passes about 200 MB.
- **`fuzz-smoke` (advisory).** Median 9.0 min (max 10.3) per CI run. It runs in parallel with
  `build-and-check` (median 16.5 min), so it adds no wall time, only hosted-runner minutes.
  The nightly finds what it would. **Recommendation:** keep it; it catches a crash on the PR
  that introduces it, a day before the nightly would.
- **`fuzz-replay` (required).** Median 4.2 min (max 5.5), in parallel, never the critical
  path. **Recommendation:** no change.
- **Nightly toolchain pin** (`2026-11-14`). It is fine as it is. **Recommendation:** add
  `llvm-tools-preview` to `fuzzToolchain` so `cargo fuzz coverage` works.
  - **Benefit:** measured coverage for future gap audits, and for 165.6.
  - **Complexity:** a one-line `flake.nix` change, then a `nix develop` restart.
  - This is the maintainer's to approve (`flake-dev-shell-discipline`).
  - Bump the date at the same time only if the extension needs it.

**Cleanup entries.**

- **165.C1 — `freminal-terminal-emulator` rebuilds on every cargo invocation in CI.**
  - **Where:** `freminal-terminal-emulator/build.rs`, `emit_git_rerun_directives`. It emits
    `rerun-if-changed` for `git rev-parse --git-path` results (`HEAD`, `packed-refs`, `refs`).
    Its own comment says a missing path is "re-evaluated each build". Cargo treats a missing
    path as always stale.
  - **Likely trigger:** a fresh `actions/checkout` clone has no `packed-refs`. This is likely,
    not confirmed.
  - **Impact:** 22 rebuilds of about 25 s per nightly run. Probably the same in every CI job
    that builds twice.
  - **Fix:** emit the directive only for paths that exist, plus `rerun-if-changed` on the git
    directory so a later `packed-refs` is still noticed. Confirm the cause first, with
    `CARGO_LOG=cargo::core::compiler::fingerprint=info` on a fresh clone.
  - **Verification:** a second `cargo fuzz build` in a fresh clone compiles nothing.
  - **Scheduling:** 165.5, if the maintainer extends lane E's scope to this file. Otherwise,
    the next task that touches the build scripts.
- **165.C2 — `terminal_state` header width never exceeds 256.**
  - **Where:** `fuzz_targets/terminal_state.rs`, `cols = 1 + b % 300` on a `u8`.
  - **Impact:** widths 257–300 are never tried.
  - **Fix:** the size table in (c) item 2.
  - **Verification:** a unit test of the mapping.
  - **Scheduling:** 165.5, with (c) item 2.

### 165.5 — Implementation decomposition (orchestrator)

**Maintainer rulings on 165.4 (2026-12-11).** Every recommendation was approved:

- **(a)** the 90-minute time plan.
- **(b)** Keep 8 workers. Move `TMPDIR` to the work directory's tmpfs, and measure the effect
  in 165.6. Drop to 4 workers only if 165.6 shows that is needed to keep the drive under
  50 °C.
- **(c)** The harness work, in the proposed order. There is no `freminal-notify` icon target
  and no shell-history extraction.
- **(d)** Fix 165.C1; lane E's scope is widened to `freminal-terminal-emulator/build.rs`.
  Lower the overhead allowance from 45 to 25 min. Add `cargo xtask fuzz-report`. Add
  `llvm-tools-preview` to the fuzz toolchain in `flake.nix`.
- Case cooling and alert thresholds stay with the maintainer, in the nixos repository and
  outside this task.

**Order.** The subtasks run in the order 165.5a to 165.5o, one implementer at a time. Each
is reviewed, verified and committed before the next starts. After 165.5e is committed, the
task lead reports to the maintainer, who confirms a fresh `nix develop`. Later subtasks do
not need the new tools, so work continues meanwhile.

**Standing rules for every 165.5 subtask.**

- **Where:** work only in `/home/fred/GitHub/freminal-165`. Run cargo through the dev shells
  with `CARGO_BUILD_JOBS=4`:
  - `nix develop . --command …` for the workspace;
  - `nix develop .#fuzz --command …` for fuzzing.
- **Scope:** touch only the files listed in the subtask. Any change to non-fuzz production
  code, other than `freminal-terminal-emulator/build.rs` in 165.5a, is a stop.
- **Verification**, as applicable:
  - for the workspace: `cargo xtask test`,
    `cargo clippy --all-targets --all-features -- -D warnings` and `cargo machete`;
  - for `fuzz/` or `xtask/src/fuzz/`: also `nix develop .#fuzz --command cargo xtask
    fuzz-replay`, and a short local run of each changed target
    (`cargo xtask fuzz <t> --time 60` to `300`, never more than 5 min);
  - for any `.md`: `cargo xtask lint-markdown`.
- **Prohibitions:**
  - no long fuzz sessions and no dispatch of `fuzz-nightly.yml`;
  - nothing that opens a window;
  - no commits; the task lead commits;
  - no git state changes;
  - no `flake.nix` edit outside 165.5e.
- **Source comments** follow `freminal-source-comments`: no task numbers.
- **Corpus:** a harness change that alters how a target reads its input keeps the existing
  seeds and regressions passing in `fuzz-replay`. It also says in the target's `//!` doc how
  the input is now laid out.
- **Stop when** the deliverable is done. Report the files changed, a summary and the
  verification results.

#### 165.5a — 165.C1: stop the emulator crate rebuilding on every invocation

- **Scope:** `freminal-terminal-emulator/build.rs` only.
- **What:**
  1. Confirm the cause first. In a fresh clone or worktree, run the same build twice and
     read Cargo's fingerprint log
     (`CARGO_LOG=cargo::core::compiler::fingerprint=info`) to see which path or variable
     marks the build script stale.
  2. Then fix it in `emit_git_rerun_directives`, or wherever the log points. Emit
     `rerun-if-changed` only for paths that exist. Keep a directive on the git directory
     itself (or on the refs) so that a later tag or commit still re-runs the script and
     `VERGEN_GIT_DESCRIBE` stays fresh.
  3. If vergen's own output (timestamp or sysinfo) is the cause instead, stop and report
     with the evidence. That is a product decision about what the About modal shows.
- **Tests:** a build script has no unit tests. The verification below is the test.
- **Verification:**
  - Run two consecutive no-op `cargo build -p freminal-terminal-emulator` invocations. The
    second must not compile `freminal-terminal-emulator`.
  - Run two consecutive `nix develop .#fuzz --command cargo fuzz build terminal_state`
    invocations (in `fuzz/`). The second must not compile the emulator.
  - After a new commit (an empty commit in a throwaway clone under `/tmp/opencode`), the
    build script must re-run.
  - The standard workspace verification.

- **Done (2026-12-11).** Confirmed cause: Cargo reported `StaleItem(MissingFile .../.git/packed-refs)`. Directives are now emitted only for existing paths. The second no-op build compiles nothing (workspace and `cargo fuzz build`), and a new commit still re-runs the script.

#### 165.5b — Time plan

- **Scope:** `fuzz/nightly-plan.txt` and `fuzz/README.md`.
- **What:** set the 165.4 (a) minutes (90 in total). Rewrite the header comment so its
  reasons come from 165.1 (the 2026-12-04 to 12-11 runs, not the 2026-10-18 run), and drop
  the stale "open sixel crash" line. Change the README's "(200 minutes in total)" to 90.
- **Verification:** `cargo xtask lint-markdown`. The workflow's awk sum over the file gives
  90 and names every target.

- **Done (2026-12-11).** 90 minutes across 11 targets; the header reasons come from the December runs.

#### 165.5c — `TMPDIR` on the work directory's tmpfs

- **Scope:** `.github/workflows/fuzz-nightly.yml`; also `fuzz/README.md` ("Nightly run").
- **What:**
  - In the "Fuzz all targets" and "Push corpus" steps, create `${RUNNER_TEMP}/tmp` and
    export `TMPDIR` to it before `nix develop`. `RUNNER_TEMP` is under the runner's
    `RuntimeDirectory`, which is tmpfs. libFuzzer's fork and merge temp directories then
    stay in RAM.
  - Remove the directory at the start of each of those steps.
  - Document why in the workflow comment, citing the 165.2 measurement in prose only, with
    no task numbers.
  - The pull step needs no change: it writes only the corpus checkout.
- **Verification:**
  - `actionlint`, if it is in the dev shell; otherwise the pre-commit hooks.
  - A local dry run of the step's shell fragment with `RUNNER_TEMP` set to a scratch
    directory, to show `nix develop` then reports `TMPDIR` under it.

- **Done (2026-12-11).** `TMPDIR` is `${RUNNER_TEMP}/tmp` in the fuzz and push steps. A dry run showed `nix develop` nests its `nix-shell.*` directory under it.

#### 165.5d — Overhead allowance 45 → 25 minutes

- **Scope:** `.github/workflows/fuzz-nightly.yml`.
- **What:** `OVERHEAD_MIN` falls from 55 to 35 (25 plus the 10-minute reporting margin) and
  `overhead=45` becomes 25. Update the matching comments. The measured overhead is 12–16 min.
- **Verification:**
  - With the 90-minute plan, the budget check passes (90 + 25 ≤ 290).
  - A late start still scales: work through the arithmetic for a 05:00 UTC start in the
    report.

- **Done (2026-12-11).** `OVERHEAD_MIN` is 35 and `overhead` 25. With the 90-minute plan, a 05:00 UTC start runs at 100% and a 06:30 start at 61%.

#### 165.5e — `llvm-tools-preview` on the fuzz toolchain

- **Scope:** `flake.nix`, the `fuzzToolchain` binding and its comment only. Keep the hunk
  self-contained: lane A's 160.10 edits a different shell later. Also `fuzz/README.md`, a
  short "Coverage" note.
- **What:**
  - Make `fuzzToolchain` `pkgs.rust-bin.nightly.${fuzzNightlyDate}.default.override {
    extensions = [ "llvm-tools-preview" ]; }`.
  - Keep the date unless the extension is missing for it.
  - Document `cargo fuzz coverage <t>` (run from `fuzz/`) and where `llvm-cov` lives in the
    sysroot.
- **Verification:**
  - `nix develop .#fuzz --command bash -c 'ls "$(rustc --print sysroot)"/lib/rustlib/*/bin'`
    lists `llvm-profdata` and `llvm-cov`.
  - `cargo xtask fuzz-replay` still passes in the new shell.
  - `nix flake check`, if it is cheap; otherwise the nix pre-commit hooks.
- **Then:** report to the maintainer so he can confirm a fresh `nix develop`.

- **Done (2026-12-11).** The fuzz shell now has `llvm-profdata` and `llvm-cov`, and `cargo fuzz coverage base64` works end to end. The README documents coverage, with a sandbox warning for `terminal_state`. Waiting on the maintainer to confirm a fresh `nix develop`.

#### 165.5f — `terminal_state`: OSC 99 handler reached

- **Scope:** `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/seeds/terminal_state/`,
  `fuzz/README.md` (the Targets row).
- **What:**
  - Before feeding bytes, call `set_host_capabilities` (on `emulator.internal.handler`) with
    `osc99: Osc99Support::Supported(...)` and every optional feature on. Leave
    `kitty_file_transmission` refused.
  - Header bytes do not change.
  - Add seeds for OSC 99 multi-chunk reassembly, `p=?`, an icon payload, buttons, close and
    alive.
- **Tests:** `fuzz-replay` passes. The new seeds reach the handler: check in a debug run
  that `handle_osc99` gets past its early return, then remove the check.
- **Verification:** the standard verification, plus `cargo xtask fuzz terminal_state
  --time 120`.

- **Done (2026-12-11).** OSC 99 is supported with every feature on, and there are five new seeds. Reach was confirmed through the drained replies and window commands. `fuzz-replay` passes, and a 120 s sandboxed run found nothing (74 exec/s).

#### 165.5g — `terminal_state`: resize on populated content

- **Scope:** as 165.5f.
- **What:** derive a resize point from the existing header, with no new header bytes. At one
  chunk index, call `set_win_size` with a different size and a different cell size, then
  keep feeding bytes. That exercises reflow remap, placement rescale and eviction, and
  saved-cursor and anchor translation. Choose the index and the second size
  deterministically from the header bytes; the `//!` doc says how.
- **Tests:** `fuzz-replay`. Add seeds with placements, a prompt mark and scrollback before
  the resize point.
- **Verification:** the standard verification, plus `--time 120`.

- **Done (2026-12-11).** `handle_resize_event` runs at chunk `len/2` with the header bytes swapped and a 10x20 cell. There are three seeds. In a 120 s run, `cov` went from 17,347 to 17,792 and exec/s from 74 to 29 (reflow cost; 165.5i addresses throughput).

#### 165.5h — `terminal_state`: idle-tick compaction, compression, scrolled snapshots

- **Scope:** as 165.5f.
- **What:**
  - Every N chunks (a named constant), make the idle-tick calls the GUI makes on the PTY
    thread: `handler.buffer_mut().compact_idle_scrollback(budget)`, then
    `compress_idle_scrollback(budget)` when compaction returned 0. Use the same order as
    `freminal/src/gui/pty.rs`, and name the budgets.
  - Before some snapshots, call `set_requested_scroll_window(offset, extra)`, with values
    derived from the header or the chunk index, so the scrolled and fold-extended flatten
    paths run.
- **Tests:** `fuzz-replay`, and a seed with enough scrollback for compaction to have rows to
  work on.
- **Verification:** the standard verification, plus `--time 120`.

- **Done (2026-12-11).** Every 3 chunks, the GUI's idle tick runs: compaction with a budget of 1024, then compression with 4096 when compaction returned 0. Every second snapshot is built at a scrolled or fold-extended window. One seed was added. The first 120 s run found 165.C3.

- **165.C3 — after a width-shrinking reflow the cursor can sit above the visible window.**
  - **Found by:** the 165.5h harness. A 24-byte minimised reproducer has the hex `0a0600 1b5b3f2c72 1b2338 ff 6e6f70 0000000000000000 6e`.
  - **Where:** `Buffer::reflow_to_width` (`freminal-buffer`). It leaves the cursor at an absolute row inside scrollback, and `cursor_screen_pos` hides this by saturating to y=0.
  - **Impact:**
    - Output after the resize is written into a history row, not onto the screen.
    - Once the idle tick has compressed that row, the write goes into the evicted placeholder. In debug builds that trips the `debug_assert` at `row.rs:242`. In release it is lost when the block is restored.
    - Reachable in the GUI when the cursor is near the top of the primary screen and a width shrink creates enough wrapped rows. That is uncommon: a shell prompt usually sits at the bottom.
  - **Scope of fix:** production code in `freminal-buffer` (reflow cursor placement), outside lane E's files.
  - **Approach:** clamp or translate the cursor into the visible window after reflow, the same rule the height paths use. Add a unit test in `freminal-buffer` from the reproducer's sequence, and commit the reproducer under `fuzz/regressions/terminal_state/` with the fix.
  - **Verification:** the unit test, `fuzz-replay`, and a 120–300 s `terminal_state` run.
  - **Scheduling: Task 168** ("cursor left in scrollback after a narrowing reflow", 2026-12-11 ruling). It runs in its own lane, not lane E, and lands in the same PR as this task. The reproducer has been handed over at `/tmp/opencode/t168/repro-165C3.bin`.

#### 165.5i — Throughput, and the size table (fixes 165.C2)

- **Scope:** `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/src/lib.rs` (a shared size-table
  helper with unit tests), `xtask/src/fuzz/args.rs` (a per-target `-max_len` table with a
  unit test), `fuzz/README.md`.
- **What:**
  1. Build at most a named number of snapshots per input, evenly spaced, plus the last,
     instead of one every 4 chunks.
  2. Map the column and row bytes through a table that keeps the edge sizes: widths 1–5, 8,
     10, 20, 40, 80, 132, 200, 256 and 300, and rows to match. This fixes 165.C2.
  3. Set `-max_len` per target: `terminal_state` 32 KiB, `sixel_parse` 8 KiB, every other
     target 64 KiB as now. Document the table in the README.
- **Tests:**
  - unit tests for the size table and the snapshot spacing (in `fuzz/src/lib.rs`);
  - an `xtask` unit test for the `-max_len` mapping;
  - `fuzz-replay`.
- **Verification:**
  - the standard verification;
  - `--time 120` on `terminal_state` and on `sixel_parse`;
  - report exec/s before and after for both, from short runs of equal length on this
    machine.

- **Done (2026-12-11).**
  - **Size table (fixes 165.C2):** shared in `fuzz/src/lib.rs`. Columns 1–5, 8, 10, 11, 20, 40, 80, 132, 200, 256, 300; rows 1–5, 8, 10, 24, 40, 50, 120. All 52 seed headers were re-indexed, and every seed whose name states a size keeps that size.
  - **Snapshots:** at most 16 per input, plus the last.
  - **Per-target `-max_len`:** `terminal_state` 32 KiB, `sixel_parse` 8 KiB, the rest 64 KiB (`xtask/src/fuzz/args.rs`). It applies to `fuzz` and `fuzz-smoke` only, not to replay or merge.
  - **`terminal_state` speed:** one `-runs=0` pass over the same 2,888 inputs took a median of about 115 s before and 47 s after, about 2.4x faster on a loaded machine. Five inputs that hit 165.C3 were excluded.
  - **`sixel_parse` speed:** not shown. No corpus input is over 8 KiB, and the 120 s runs were noise.
  - **Findings:** the short runs found only 165.C3.

#### 165.5j — Reply-bytes invariant in `terminal_state`

- **Scope:** `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/src/lib.rs` (the checker, with unit
  tests), `fuzz/README.md`.
- **What:**
  - **First**, list every reply the handler can write (`freminal-reply-path`) and check
    against the specs which of them can carry application-supplied text.
  - **Then**, instead of dropping the drained `PtyWrite`s, assert on each reply that it
    contains no CR, LF, NUL or DEL, no C0 other than ESC and BEL, and no tmux `DCS tmux;`
    framing.
  - **Stop and report** if a spec allows any of these in a legitimate reply.
- **Tests:**
  - checker unit tests, both accepting and rejecting;
  - `fuzz-replay`.
- **Verification:** the standard verification, plus `--time 120`.
- **On a finding:** an assertion failure found by the short run is a finding. Report it; do
  not fix production code.

- **Done (2026-12-11).**
  - **Invariant:** `check_reply_bytes` (`fuzz/src/lib.rs`) is asserted on every reply `terminal_state` drains. It forbids C0 except ESC and BEL, DEL, and the 7-bit `ESC P tmux;` envelope. C1 is allowed, for S8C1T and UTF-8.
  - **Spec check:** none of the replies the handler writes (CSI, DCS, OSC, APC, VT52) legitimately carries the forbidden bytes. Application text reaches them only hex-encoded, numeric or sanitised.
  - **Run:** 120 s found only 165.C3.

#### 165.5k — New target `gui_reply`

- **Scope:**
  - new `fuzz/fuzz_targets/gui_reply.rs`;
  - `fuzz/Cargo.toml` (a `[[bin]]`);
  - `fuzz/seeds/gui_reply/` and `fuzz/regressions/gui_reply/.gitkeep`;
  - `fuzz/nightly-plan.txt` (2 min, taken from `ansi_parser`'s 4);
  - `fuzz/README.md`.
- **What:**
  - Build each `GuiReply` variant from the input (arbitrary strings and numbers) and call
    `TerminalEmulator::write_gui_reply` with S8C1T both on and off.
  - Assert the 165.5j invariant on the written bytes, sharing its checker.
  - Follow "Adding a new target".
- **Tests:** `fuzz-replay` and `cargo xtask fuzz-list`.
- **Verification:** the standard verification, plus `--time 120`.

- **Done (2026-12-11).** New target `gui_reply`, covering all 10 `GuiReply` variants with S8C1T off and on, checked by `check_reply_bytes`. 17 seeds; 2 min in the plan, taken from `ansi_parser`. A 120 s run found nothing (about 4.8k exec/s).

- **165.C4 — the writer frames `GuiReply::Clipboard::base64_payload` verbatim.**
  - **Where:** `freminal-terminal-emulator/src/terminal_handler/pty_writer.rs:256-261`. Every other string is sanitised in the writer.
  - **Why it is safe today:** the only producer (`read_clipboard_base64`) always base64-encodes.
  - **Impact:** none today. It is a missing defence in depth: a future producer passing raw text could inject control bytes into the reply. The `gui_reply` target base64-encodes that field to match the producer's contract.
  - **Fix:** validate the payload against the base64 alphabet in the writer (or carry it as a validated type), with a unit test. The target can then pass raw bytes.
  - **Scope:** production code outside lane E.
  - **Scheduling:** routed to lane A, Task 160, recorded there as 160.C11 (2026-12-11). When it lands, `gui_reply` can pass raw bytes for that field.

#### 165.5l — Dictionaries and seeds

- **Scope:**
  - new `fuzz/dict/{kitty_graphics,osc99,sixel,config_toml,layout_toml}.dict`;
  - `fuzz/dict/ansi.dict`;
  - `xtask/src/fuzz/dictionary.rs` (the mapping and its test);
  - new seed files under `fuzz/seeds/terminal_state/` and `fuzz/seeds/kitty_graphics_parse/`;
  - `fuzz/README.md`.
- **What:**
  - Add the missing tokens from 165.3 C. Take kitty keys from the kitty spec, and TOML keys
    from `config_example.toml` and `LAYOUT_FORMAT.md`.
  - Add the missing seeds from 165.3 C, including a valid PNG and an `o=z` payload.
  - Follow the existing byte-exact seed rules.
- **Tests:** the `xtask` dictionary test, and `fuzz-replay`.
- **Verification:** the standard verification, plus 60 s each on the five newly mapped
  targets.

- **Done (2026-12-12).**
  - **Dictionaries:** five new ones (kitty graphics, OSC 99, sixel, config, layout), each mapped to its target, plus the missing `ansi.dict` tokens.
  - **`sixel.dict`:** huge raster and repeat tokens are left out, because they halved exec/s in a 60 s A/B.
  - **Seeds:** 9 for `kitty_graphics_parse` and 7 for `terminal_state` (PNG, zlib, `CSI = u`, `rgbi:`, OSC 9/777/1338/66/110–119, `File=`, newer modes).
  - **Runs:** the 60 s runs of the five mapped targets found nothing. The 120 s `terminal_state` run found only 165.C3.

#### 165.5m — New target `string_caps`

- **Scope:** as 165.5k, for `string_caps`. Also the per-target `-max_len` table in
  `xtask/src/fuzz/args.rs`, if it needs its own entry.
- **What:**
  - Decode a short spec: an introducer (APC, OSC, DCS, CSI params, OSC 52), a block of up to
    64 bytes, a repeat count clamped to just past the largest cap, and a terminator.
  - Expand it in pieces into `TerminalEmulator::handle_incoming_data`, so the 1 MiB APC and
    OSC caps, the 64 MiB DCS cap and the OSC 52 cap are reached without a 64 MiB input.
  - Assert that memory stays bounded by checking the snapshot or the handler state the cap
    protects. Where no observable exists, assert "no panic" only, and say so in the `//!`
    doc.
  - Add a nightly-plan entry of 2 min, taken from `osc99_parse` and `base64` (1 min each).
- **Tests:** `fuzz-replay`.
- **Verification:**
  - the standard verification, plus `--time 120`;
  - report the slowest input's time (libFuzzer `-print_final_stats`);
  - stop if one input exceeds the 25 s timeout.

- **Done (2026-12-12).**
  - **Target:** `string_caps` expands a short spec (10 introducers, 4 terminators, a length that spreads to or straddles each cap) in 64 KiB pieces. It asserts the APC, DCS and CSI accumulation caps, and the title and OSC 52 limits, and that the parser is back in ground after a terminator.
  - **Runs:** 20 seeds; 2 min in the plan (1 each taken from `osc99_parse` and `base64`); `-max_len` 128. A 120 s run found nothing (about 3 exec/s).
  - **The two 64 MiB caps (DCS, OSC 1337) are fed at most 1 MiB.** A 64 MiB feed takes 33–95 s in the instrumented build, over the 25 s timeout. Their boundaries stay covered by the unit tests. The orchestrator accepted this on 2026-12-12: no fuzz-only production hook.
  - **Finding:** 165.C5.

- **165.C5 — ESC-dense string bodies parse superlinearly. Refuted by Task 171 (2026-12-12).**
  - **Task 171's measurement:** parsing is linear. In release it costs about 221 instructions per byte in the parser and about 631 through the emulator. The fuzz build went from 1.41 G instructions at 64 KiB to 20.63 G at 1 MiB, 14.6x for 16x the input.
  - **Why the earlier figures were wrong:** the 2.9, 11 and 14.9 s figures were wall-clock times of an instrumented build on a machine at load 25–34. The 1.5 and 2 MiB points cannot come from the unmodified target, which feeds at most 1 MiB.
  - **Reproducer:** `/tmp/opencode/t165-findings/slow-esc-dense-string/original` (hex `0506017e3b0010041b1b03ad6111`).
  - **Nightly risk (R11):** the reproducer runs in 2.4–2.5 s on this laptop at load 15 (fuzz build, one input). That is about 4x under libFuzzer's default slow-unit report threshold (`-report_slow_units`, 10 s), and 10x under the 25 s timeout. With 8 workers on fredhub there is no realistic risk of a `slow-unit-` or `timeout-` artifact from this input class.
  - **The `LARGE_CAP_FED` comment in `string_caps.rs`** now states the measured instruction cost.

#### 165.5n — `layout_toml` round trip

- **Scope:** `fuzz/fuzz_targets/layout_toml.rs` and `fuzz/README.md`.
- **What:** after `resolve`, parse `to_toml_string` again with `from_str_content`, and assert
  equality on the parsed `Layout` (or on a second serialisation, if `Layout` is not
  `PartialEq`).
- **Stop** if a short run finds a mismatch that is a real production bug. Report it; do not
  fix it.
- **Verification:** the standard verification, plus `--time 120`.

- **Done (2026-12-12).** A layout that parses must serialise, the output must re-parse, and serialising again must give the same document. Key order inside a table is ignored, because the `HashMap` write order is unstable. A 120 s run found nothing (585 exec/s).

#### 165.5o — `cargo xtask fuzz-report`

- **Scope:** a new `xtask/src/fuzz/report.rs`, its registration in `xtask/src/fuzz/mod.rs`
  and `xtask/src/main.rs`, and `fuzz/README.md`.
- **What:**
  - `cargo xtask fuzz-report <log>...` reads one or more downloaded nightly logs
    (`gh run view --log` output). Downloading is left to the user, so no GitHub access is
    built in.
  - It prints, per run and per target: planned and actual minutes, `cov` and `ft` at start
    and end, the last-quarter share of growth, exec/s, the corpus count before and after
    the push's minimisation, and the finding counts.
  - It also prints the time outside fuzzing: pull, per-target build, and push.
  - Output is a markdown table.
- **Tests:** unit tests on a trimmed fixture log committed under `xtask` test data. Cover:
  - a normal run;
  - a target with no stats lines;
  - a scaled (late) run;
  - ANSI colour codes in the log.
- **Verification:**
  - the standard verification;
  - run the command on one real downloaded log (scratch under `/tmp/opencode`, deleted
    afterwards) and compare its figures with the 165.1 table.

- **165.5o done (2026-12-12).** `cargo xtask fuzz-report <log>...` (alias `frp`). Checked against the 12-11 log: `terminal_state` `cov` 20,225 → 21,255, about 382 exec/s, corpus 15,049 → 12,605, push 8.8 min. The 165.1 figure of 6.8 min is builds 4.9 plus corpus load 1.9, now reported separately. The fixture is `xtask/src/fuzz/testdata/nightly-run.txt`: a `.log` name is ignored by the repo's `*.log` rule.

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

**Goal.** A frame that changes the terminal's font size or font is presented in full, so the
grid never shows stale content until the pointer moves. Added on 2026-12-11 (maintainer
decision) from 164.C4.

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

### 166.1 — Audit and failing test

- **Scope:** reading `freminal/src/gui/frame_damage.rs`, `chrome_damage.rs`,
  `terminal/widget.rs` (the font-change paths near `setup_font_files`, lines ~3257 and
  ~5635), the `*_changed` signals feeding `PaneFrameDamage`/`FrameDamage`, and
  `freminal-windowing`'s present-region path. Write a test in the owning module.
- **What:** find where a font change should raise full damage and why it does not. Write a
  headless test that changes the font size on a widget with content and asserts that the
  resulting frame's damage is `Full` and its present region covers the whole surface. The
  test must fail on the current code.
- **Stop:** if the audit shows a different cause (for example, the present is full but the
  swap is skipped), report it before writing the test.

### 166.2 — Fix

- **Scope:** the file the audit names, plus the test from 166.1.
- **What:** the font-change signal feeds the damage derivation as a global trigger. Follow
  `freminal-damage-model`'s precedence chain (monotonic toward `Full`), with no new
  `bool` signal (`freminal-state-representation`).
- **Tests:** 166.1's test passes; the existing damage tests stay green.
- **Gate:** the `damage_decision` benchmark rows against the base, in a quiet slot.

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
