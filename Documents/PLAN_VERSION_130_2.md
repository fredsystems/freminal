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
- **Done (2026-12-10, `010b9665`):** `PARITY_TERMINALS` is validated before any window
  opens. A subset run skips `summarize.py` and names its CSVs. The new tests are in
  `test_terminals.py`, and the laptop settings are in `PROFILING.md`.

### 163.2 — Benchmark: the whole PTY-thread flood pipeline

- **Scope:** `freminal-terminal-emulator/benches/buffer_benches.rs`. Add a new function,
  `bench_flood_pipeline`, and register it.
- **What:**
  - Start from an emulator at 124×31 with the default scrollback already full.
  - Feed `seq`-style output (`N\r\n` lines with increasing numbers) in 4 KiB chunks,
    grouped into batches of 64 chunks (`MAX_PTY_READ_BATCH`). A real drain takes the first
    read and then up to 64 more, so up to 65 chunks; the bench keeps 64 so that its IDs and
    the baseline stay stable.
  - Each batch runs `handle_incoming_data` per chunk, then `build_snapshot()` once,
    mirroring `publish_snapshot`.
  - IDs: `flood_pipeline/seq_batch64` and `flood_pipeline/seq_batch1`.
  - `Throughput::Bytes`.
- **Then (quiet slot):** capture `--save-baseline before_163` on this laptop for this
  benchmark and the parser, handler and snapshot rows named in recon, and record the CPU
  settings.
- **Verification:** the commands above, plus `cargo bench --no-run --all`.
- **Done (code) (2026-12-10, `67325cf2`):** `flood_pipeline/seq_batch64` and
  `flood_pipeline/seq_batch1` use only public APIs.
- **Baseline `before_163` (captured 2026-12-10 16:09 in the orchestrator's quiet slot,
  saved in this worktree's `target/criterion`):**
  - **Machine state:**
    - on battery (AC offline, discharging, 54%);
    - `powerprofilesctl` set to power-saver, platform profile `low-power`;
    - all 16 CPUs on the `powersave` governor with EPP `power`;
    - `scaling_max_freq` and `cpuinfo_max_freq` capped at 2.0 GHz.

    Every later A/B against this baseline must hold these settings.
  - **Rows (Criterion median):**

    | Benchmark                                                            | Median    |
    | -------------------------------------------------------------------- | --------- |
    | `flood_pipeline/seq_batch64`                                         | 21.293 ms |
    | `flood_pipeline/seq_batch1`                                          | 365.06 µs |
    | `bench_sustained_output_at_capacity/seq_200_burst`                   | 75.239 µs |
    | `bench_handle_incoming_data/handle_incoming_data_4096`               | 229.97 µs |
    | `bench_parse_plain_text/parser_push/4096`                            | 50.551 µs |
    | `bench_parse_bursty/bursty_10_small_plus_1_large`                    | 238.10 µs |
    | `bench_parse_cup_writes/parse_and_handle_80x24`                      | 105.58 µs |
    | `bench_build_snapshot/build_snapshot_80x24_dirty`                    | 36.011 µs |
    | `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty` | 6.8349 ms |

    The remaining rows of the run are in the capture log. The log itself is a
    temporary file, not kept in the repository.

### 163.2b — Runner: a second freminal build as a fourth terminal

Added on 2026-12-10 by orchestrator ruling. With a freminal-only subset run, an old build
could only be compared with the head across two separate runs, and `summarize.py` cannot
pair samples from different runs. A fourth terminal puts both builds in one run, in one
rotation, with paired repeats.

- **Scope:**
  - `assets/profiling/parity/run-matrix.sh`, `workloads.sh` and `summarize.py`;
  - their tests under `assets/profiling/parity/`;
  - `Documents/PROFILING.md`.
- **What:**
  - **The new terminal.** Add `freminal-base`. It is launched exactly like `freminal`: the
    same isolated environment, RUST_LOG, first-run state seed, window class and
    executable-root rule. Its binary comes from `FREMINAL_BASE_BIN`.
  - **Selecting it.** `freminal-base` is valid in `PARITY_TERMINALS`, and its canonical
    position is after `freminal`.
    - The default set stays `freminal wezterm ghostty`, so behaviour without the variable
      does not change.
    - When `freminal-base` is selected, `FREMINAL_BASE_BIN` must be set and executable.
      If it is not, the run is rejected with status 2 before any window or prompt.
    - The selected set rotates per repeat in the same way as today.
  - **Its fixture.** `freminal-base` renders the same `freminal.toml` fixture as `freminal`.
    `FREMINAL_BASE_CONFIG` optionally names a different fixture template for it, for an old
    build that rejects newer keys. That template goes through the same token substitution,
    and a missing file is rejected up front.
  - **Metadata.** `environment.txt` records:
    - the base binary's path and sha256;
    - the effective base fixture (the default, or the override path and its sha256).
  - **Every per-terminal path that today special-cases `freminal`** treats `freminal-base`
    as a freminal build, unless the path is about the head build specifically (record any
    such case in the report). This covers renderer validation, log parsing, the GPU and
    grid checks, `capture-steady.sh`'s expectations if it is affected, and the
    per-terminal medians table order.
  - **`summarize.py`: paired deltas for any pair of the selected terminals.**
    - It accepts the set of terminals actually present.
    - It requires every present terminal to carry the same repeat IDs, and the expected
      number of them.
    - It reports a paired median delta with its 95% interval for:
      - `freminal` against `freminal-base`, when both are present;
      - each freminal build present against each peer present.
    - Output for the existing three-terminal set is unchanged byte for byte. This includes
      the "worst peer" row.
    - Pairs are added as further rows or sections.
    - Once `summarize.py` can summarise any set of two or more terminals, the subset-run
      skip from 163.1 is replaced by a summary of that set. A single-terminal set still
      has no summary.
- **Tests:**
  - parsing and validation of `freminal-base`, including a missing or non-executable
    `FREMINAL_BASE_BIN` and a missing `FREMINAL_BASE_CONFIG`;
  - rotation with four terminals;
  - its launch arguments and fixture selection (with stubs, no window);
  - the metadata lines;
  - `summarize.py`:
    - the three-terminal output is unchanged (a golden test);
    - a four-terminal set gives every required pair;
    - a two-terminal set gives one pair;
    - mismatched repeat IDs are rejected;
  - the runner's existing tests stay green.
- **Verification:** the runner's test command, plus `cargo xtask lint-markdown`.
- **Done (2026-12-10, `9c1b572f`):** the runner suite has 609 tests. The default
  three-terminal output is pinned by golden tests. A set of two or more terminals that
  includes a freminal build now gets a summary. The head-only passes are `profile-smoke`,
  `frametimes` and `capture-steady.sh`.

### 163.3 — Laptop A/B against the peers (quiet slot, needs go-ahead)

- **Scope:** no source change.
- **What:**
  1. Build release binaries of `5a3e1a48` (the Task 125 merge) and the integration head.
  2. If the fixture `freminal.toml` contains keys the old build rejects, use that commit's
     fixture for the old build through `FREMINAL_BASE_CONFIG`, and record the fact.
  3. Run one `run-matrix.sh confirm` on `throughput` with all four terminals
     (`PARITY_TERMINALS="freminal freminal-base wezterm ghostty"`). `FREMINAL_BIN` is the
     head and `FREMINAL_BASE_BIN` is `5a3e1a48`. Hold the CPU settings fixed and record
     them.
  4. Run the desktop guards as always, with lan-mouse and 1Password stopped.
- **Deliverable:**
  - the confirmed gap against each peer on this machine (paired median delta and 95% CI);
  - whether the old build is lower than the head (the paired `freminal` against
    `freminal-base` delta and its 95% CI).
- **Stop:** report. Three outcomes:
  - no material gap on this machine: the task goes to 163.8 and closes;
  - a gap that is not new: go to 163.4 without 163.5;
  - a new gap: go to 163.4 and 163.5.

#### Result (desktop session 1, 2026-12-11 13:08–13:46)

- **Settings:** AC, power-saver, 2.0 GHz cap, the 60 Hz `eDP-1` panel. The artifacts are
  in `/tmp/opencode/desktop-1/` (`RUNBOOK.md`, `confirm-163.3/`).
- **The run:** `confirm` on `throughput`, 7 paired repeats, with all four terminals.
  - `freminal` was the integration head, `7e7e61bd`. That is before the 163.6 fixes; its
    code matches `fe81b640`.
  - `freminal-base` was `5a3e1a48`.
- **Median task clock, in ms/s:**

  | Terminal        | Total | User | Kernel |
  | --------------- | ----- | ---- | ------ |
  | `freminal`      | 1870  | 1165 | 696    |
  | `freminal-base` | 1866  |      |        |
  | WezTerm         | 1603  |      |        |
  | Ghostty         | 1558  | 293  | 1197   |

- **Paired deltas, in ms/s with the 95% CI:**

  | Pair                         | Delta  | 95% CI         | Material |
  | ---------------------------- | ------ | -------------- | -------- |
  | `freminal` − `freminal-base` | +3.3   | −0.4 .. 9.2    | no       |
  | `freminal` − WezTerm         | +268.4 | 264.8 .. 278.5 | yes      |
  | `freminal` − Ghostty         | +314.8 | 299.4 .. 317.9 | yes      |

- **Outcome: the gap is real, and it is not new since Task 125.** So 163.4 runs and 163.5
  is not needed.
- **Where the gap is:** freminal spends most of its time in user space (1165 ms/s), and
  Ghostty most of its in the kernel (1197 ms/s). The gap is user-space work, which is
  what 163.6 targets.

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

#### Findings, bench part (2026-12-11)

**Method.**

- **Why not DWARF:** `perf --call-graph dwarf` could not unwind past the first frame of the
  bench binary. On this machine (`perf_event_paranoid=2`), `perf record` also needs
  `--user-callchains` before it will record any call graph.
- **What was used instead:** the profile comes from a frame-pointer build of the
  `profiling` bench binary, kept separate from the Criterion baseline. It was built with
  `CARGO_TARGET_DIR=target/fp RUSTFLAGS="-C force-frame-pointers=yes" cargo bench --profile
  profiling -p freminal-terminal-emulator --bench buffer_benches --no-run`.
- **Recording:** `perf record -e cycles:u --user-callchains --call-graph fp -F 999` over
  `--bench '^flood_pipeline/seq_batch64$' --profile-time 30`, read with
  `perf script --no-inline`. That gave 31,560 samples.
- **Filtering:** only samples under the bench's timed closure were kept (`Bencher::iter`
  inside `bench_flood_pipeline`): 30,814 samples, 98% of the total.
- **Machine:**
  - on AC power, `powerprofilesctl` at power-saver, CPUs capped at 2.0 GHz;
  - other lanes were profiling at the same time (load average 2.5 to 3.3 during the
    recording);
  - the shares and instruction counts below do not depend on that load; timings were
    not taken.

**Instructions per line.**

- **Method:** `perf stat -e instructions:u` on the plain `profiling` binary, in Criterion
  `--test` mode, which runs one iteration after the same setup.
  - `seq_batch64` (64 chunks) took 3,866,275,9xx instructions in three runs, and
    `seq_batch1` (1 chunk) took 3,722,57x,xxx. Each set of three runs agrees to within
    5,000 instructions.
  - The difference is 143.7 M instructions for 63 chunks (258,048 bytes, 38,195 lines).
- **Result:**
  - **≈ 3,760 instructions per line of output.** That is about 1,250 per parser output,
    since a line produces three: `Data`, `CarriageReturn` and `Newline`.
  - About 557 instructions per byte, and about 2.28 M per 4 KiB chunk.
- **Cross-check:** the `before_163` median is 21.293 ms per batch at 2.0 GHz. The ring
  averages 7.23 bytes per line, so a batch is about 36,260 lines, giving about
  1,175 cycles per line. That implies an IPC of about 3.2, which is consistent.

**Stage shares (of the timed loop, cycles).** Each sample is assigned to its innermost
freminal stage. Eviction and snapshot are assigned first, whenever they appear anywhere in
the stack.

| Stage                                                          | Share |
| -------------------------------------------------------------- | ----- |
| Handler and buffer (insert, LF, charset, new rows)             | 49.8% |
| Eviction (`Buffer::evict_front_rows` and everything under it)  | 22.1% |
| Parser (`FreminalAnsiParser`, including its `Data` allocation) | 20.0% |
| Dispatch (`TerminalState`, per-output loop, output drop)       | 6.7%  |
| Snapshot (`build_snapshot`, once per 64 chunks)                | 0.1%  |
| Unattributed allocator leaves                                  | 1.3%  |

There is no wake in the bench. That share can only come from the window part.

**Top self symbols.**

| Symbol                                                      | Self  |
| ----------------------------------------------------------- | ----- |
| `Row::insert_clusters_with_limit`                           | 19.0% |
| `__memmove_avx512_unaligned_erms`                           | 11.6% |
| `Vec<Cell>::resize` (all from `insert_clusters_with_limit`) | 10.3% |
| `FreminalAnsiParser::push_to_limit`                         | 6.0%  |
| `Buffer::insert_clusters`                                   | 4.5%  |
| `FreminalAnsiParser::ansi_parser_inner_empty`               | 4.0%  |
| `TerminalHandler::handle_data`                              | 3.7%  |
| `RowStore::evict_front`                                     | 3.4%  |
| `_int_malloc`                                               | 3.2%  |
| `RowStore::reset_if_drained`                                | 2.8%  |
| `TerminalState::process_outputs_at_depth`                   | 2.7%  |
| `drop_glue::<Row>`                                          | 2.5%  |
| `drop_glue::<Option<RowCacheEntry>>`                        | 2.4%  |
| `cfree`                                                     | 2.3%  |

Where `memmove` comes from:

- `RowStore::evict_front`: 4.2%;
- the parser's `Data` growth: 4.2%;
- `Vec<TerminalOutput>` growth: 1.5%;
- `Buffer::handle_lf`: 1.4%.

Inclusive shares:

- `Buffer::handle_lf`: 25.9%, which contains the eviction;
- `Buffer::insert_clusters`: 38.0%;
- `TerminalHandler::handle_data`: 43.5%.

**The two 163.6 candidates.**

1. **The per-line `Data` re-allocation after `std::mem::take` (`ansi.rs`, in
   `push_data_if_non_empty`) is material.**
   - Growing, allocating and copying the parser's `Vec<u8>` under `push_to_limit` costs
     8.2% of the loop. Most of that is `RawVec<u8>::grow_one` (3.9%), and `memmove` adds
     4.2%.
   - Dropping and freeing the `Data` and the output vector costs another ≈ 4.2%, part of
     which belongs to the output vector.
   - Together that is about 10–12%, well above the 5% gate.
   - **A related third candidate:** `Vec<TerminalOutput>` re-grows on every read
     (`grow_one` 1.8%, plus 1.5% `memmove`), about 3%.
2. **Folding the per-output steps out of `process_outputs_at_depth` is marginal.**
   - Its self time, including inlined callees, is 2.7%: `sync_mode_flags` 1.2%, the tmux
     passthrough queue take and drop about 0.8%, `apply_parser_mode_change` 0.14%, and
     the loop itself about 0.4%.
   - Running these once per read would save at most about 2–2.5%. That is below the 5%
     gate on its own.
   - The per-output match in `process_output_in_batch` (1.4%) is needed in any case.

**Larger costs that neither candidate addresses.**

- **New rows (about 35%).** Each new line allocates a row's cell vector and appends about
  6 cells to it. 163.4b corrected an earlier reading of this bullet: rows are sparse, and
  nothing fills a row to the full 124-cell width.
  - `insert_clusters_with_limit` self time is 19%, and `Vec<Cell>::resize` is 10.3%.
  - Its own growth and `malloc` add about 5%.
- **Eviction (22.1%).** This is `RowStore::evict_front` at 17.5% inclusive. Its parts:
  - its `memmove`: 4.2%;
  - `reset_if_drained`: 2.8%;
  - `RowCacheEntry` drops: 2.6%;
  - `Row` drops and frees: about 4%;
  - `prune_marks_below`: 0.8%.

These are for the 163.6 decomposition to rule on. This lane does not decide them.

**Is the bench a valid fix gate?** Answered by the window part below.

#### Findings, window part (desktop session 1, 2026-12-11)

**Method.**

- **What was profiled:** the `freminal-pty-consumer` thread of a `throughput` window.
  - The binary was integration head `7e7e61bd`, before the 163.6 fixes.
  - The grid was 95×53, with 10 s of warm-up and a 30 s window.
- **The recordings:**
  - `perf record -e cycles:u --user-callchains --call-graph fp -F 999 -t TID`, 29,501
    samples. The release binary's frame-pointer chains are complete.
  - `perf stat -e instructions:u,cycles:u -t TID`: 130.19 G instructions and 55.50 G
    cycles.
- **Where it is:** `/tmp/opencode/desktop-1/w163.4/`, as `perf.data` and `perf.script`
  (`--no-inline`).
- **Attribution:** the same stage rules as the bench part, plus the stages only a window
  has.

**Instructions per line.**

- **The runbook's figure is 2,582,** but it divides the `rchar` bytes by 5.889 bytes per
  line, which is `seq`'s output with a bare `\n`.
- **The terminal receives more bytes than that:** the tty's ONLCR turns each `\n` into
  `\r\n`, which makes 6.889 bytes per line. The bench assumes the same.
- **Corrected:** 296.96 MB / 6.889 = 43.1 M lines, so **≈ 3,020 instructions per line**.
  That is about 438 instructions per byte, against the bench's 557.
- **The bench is about 20–25% higher per line.** Its lines carry slightly more digits on
  average (5.2 against 4.9), but that explains only part of the difference. The rest is
  not explained. The shares below agree, so the bench overstates the absolute cost but not
  its distribution.

**Stage shares, as a share of the consumer thread's user cycles.**

| Stage                                | Window | Bench `seq_batch64` |
| ------------------------------------ | ------ | ------------------- |
| Handler and buffer                   | 29.7%  | 49.8%               |
| Eviction                             | 26.7%  | 22.1%               |
| Parser                               | 17.1%  | 20.0%               |
| Dispatch                             | 11.2%  | 6.7%                |
| Snapshot (`build_snapshot`)          | 8.8%   | 0.1%                |
| Channel hop (`crossbeam` `try_recv`) | 1.6%   | not covered         |
| Publish (`ArcSwap` store)            | 0.6%   | not covered         |
| Wake                                 | 0.5%   | not covered         |
| Allocator leaves, loop               | 3.8%   | 1.3%                |

**Notes on the window profile.**

- **Snapshots are far more frequent than in `seq_batch64`.** The real drains are much
  smaller than 64 chunks. `seq_batch1` puts the snapshot at about 9% of its time
  ((365 − 333) / 365 µs from `before_163`), which matches the window's 8.8%.
- **That drives two further differences:**
  - eviction frees more flatten-cache entries (`drop_glue::<Option<RowCacheEntry>>` is
    7.0% inclusive, against 2.6%);
  - the output vector re-grows once per read (`RawVec<TerminalOutput>::grow_one` is 6.3%,
    against 1.8%).
- **Top self symbols:**

  | Symbol                       | Self  |
  | ---------------------------- | ----- |
  | `insert_clusters_with_limit` | 11.9% |
  | `_int_free_chunk`            | 7.4%  |
  | `memmove`                    | 6.6%  |
  | `_int_malloc`                | 5.4%  |
  | `push_to_limit`              | 5.0%  |
  | `Vec<Cell>::resize`          | 4.8%  |
  | `drop_glue::<Row>`           | 4.2%  |
  | `cfree`                      | 3.9%  |

  The same symbols lead as in the bench, with more allocator weight.

**Verdict: the bench is a fair gate,** with two caveats.

- It reproduces the parse, handler, buffer and eviction stages, about 85% of the window's
  consumer cycles, with the same leading symbols. That is enough for it to gate 163.6a–c.
- **Caveat 1:** `seq_batch1` stands in for the window's snapshot frequency, so both ids
  belong in every gate.
- **Caveat 2:** the channel hop, publish and wake (about 3%) and the kernel side are
  outside the bench. Only 163.7's window run can confirm the end result.
- **Not yet ruled on:** the window adds two allocation costs the bench under-weights —
  the output vector re-growing once per read (6.3%), and cache-entry drops at eviction
  (7.0%). They are listed here for the orchestrator; no subtask is proposed for them yet.

### 163.4b — Design study: new-row allocation, blank fill and eviction

Added on 2026-12-11 by the maintainer.

- **Scope:** read-only on the repository. Throwaway prototypes are allowed only in a scratch
  copy under `target/` or `/tmp/opencode`, and are never committed.
- **What:** study at least these options, each against the current code:
  1. recycling evicted rows;
  2. a cheaper blank fill;
  3. lazy or short rows;
  4. eviction layout and batching;
  5. anything better found.

  The code to check them against: `Row`, `RowStore`, eviction, `CompactRow` compaction,
  LZ4 blocks, row epochs, reflow, `RowNumber` stability, and every reader of row cells.
- **For each option, give:**
  - the expected saving;
  - where the cost moves;
  - complexity (files, lines, new invariants and types);
  - risk to correctness;
  - its interaction with the parser-buffer candidate.

  Then recommend a combination. R8 applies.
- **The maintainer's concern:** not pre-filling may only move the cost onto every later
  insert or read.

#### Findings (2026-12-11)

**Method.**

- **The scratch copy:** a copy of this worktree in `/tmp/opencode/scratch163`, with its own
  target directory.
- **The prototypes:** each was built as the `profiling` bench binary.
- **The measurement:** user instructions per line, with the same method as 163.4. That is
  `perf stat -e instructions:u` over one `--test` iteration of `seq_batch64` minus one of
  `seq_batch1`, divided by the 38,195 lines between them. Each variant was run twice, and
  both runs agree to within 10 instructions per line.
- **The baseline:** the unmodified scratch build measures **3,717 instructions per line**.
  163.4 got 3,762 from the worktree's build of the same source. Compare the prototypes with
  each other, not across builds.
- **A limit of the method:** glibc's `memmove` uses `rep movsb`, which retires as very few
  instructions, so instruction counts hide copy cost. Changes that only remove copying need
  cycles from a quiet slot. Cycles taken today, at load average 9 to 15, scattered by 2x and
  are not used.
- **Prototype tests:** with P1, P2 and P4 applied, the scratch copy passes all 6,306
  `freminal-buffer` and `freminal-terminal-emulator` tests.

Struct sizes, from a scratch test:

| Type                    | Bytes |
| ----------------------- | ----- |
| `Cell`                  | 64    |
| `FormatTag`             | 40    |
| `Row`                   | 128   |
| `Option<RowCacheEntry>` | 144   |
| `Option<BlockRowRef>`   | 12    |

So each row slot in `RowStore` is 284 bytes.

**What the new-row cost actually is.** The premise that a new row is filled to 124 blank
cells is **refuted**. Rows are already sparse: "trailing default-blank cells are not
allocated" (`Row` docs and `trim_trailing_blanks`). Two things make up the new-row cost:

1. **The blank written per character.** `Row::insert_clusters_with_limit` appends each
   character in two steps.
   - It calls `cells.resize(col + 1, Cell::blank_with_tag(FormatTag::default()))`, which
     builds a 64-byte blank cell and writes it.
   - It then immediately overwrites that cell with `Cell::new(.., tag.clone(), ..)`, which
     drops the blank.

   So every appended character costs a second construction, write and drop, and
   `Vec<Cell>::resize` alone is 10.3% of the loop.
2. **One allocation per line.** A new row starts with an empty `Vec`, and the first insert
   reserves about 6 × 64 bytes. The evicted row's vector is freed in the same LF, so every
   line costs one malloc/free pair, plus a realloc when a line straddles a 4 KiB read.

**Option 1 — recycle evicted rows (prototype P2).**

- **How it works:**
  - `RowStore::evict_front` keeps the cell vector of an evicted live row (cleared, with its
    capacity kept) in a single `spare` slot.
  - The new-row site in `handle_lf` builds its row from that vector with `Row::from_cells`.
  - `handle_lf` pushes before it evicts, so the spare lags one line behind. In steady state
    every new row still reuses one.
- **How often there is a vector to reuse:**
  - Compaction to `CompactRow`, and then LZ4, runs only on the PTY idle tick, after
    100 ms without output, at up to 1,024 rows a tick.
  - During a flood the evicted row is about 10,000 lines (a few milliseconds) old, so it is
    always `Live` and its vector is reusable.
  - After idle periods, the evicted rows are compacted or compressed and have no vector. The
    new row then allocates exactly as it does today, so nothing is worse.
- **Measured:** 3,267 → 2,876 instructions per line on top of P1, which is **−10.5% of the
  baseline**. Copying is unaffected.
- **Where the cost moves:** clearing the evicted cells still runs their drop (each
  `FormatTag` holds an `Option<Arc<Url>>`), exactly as freeing them does today. Nothing
  moves to readers.
- **Complexity:** about 40 lines across `row.rs`, `row_store.rs` and `lines.rs`. That is a
  `take_live_cells` accessor, the `spare` field, its handling in
  `Default`/`FromIterator`/`take_rows`/`replace_all`, and two or three creation sites.
  - **New invariant:** `spare` is empty and its capacity is bounded. Drop it if the
    capacity exceeds about twice the width, so one wide line cannot pin memory.
  - Memory accounting (`heap_bytes`) must count the spare's capacity.
- **Risk:** low.
  - `RowNumber`, epochs and anchors are untouched, because identity is the slot and not
    the vector.
  - A row whose content is in a compressed block (`evicted_to_block`) has an empty
    placeholder vector and is skipped.
  - `Compact` rows are skipped.
  - Reflow replaces all the rows, and the spare with them.

**Option 2 — a cheaper blank fill (prototype P1).**

- **How it works:** a narrow cell appended at `col == cells.len()` is pushed directly as
  its final `Cell`, so no blank is written and then replaced. A gap before `col`, a wide
  head, and an overwrite keep today's path.
- **The "memset or zeroed allocation" idea does not apply:** a blank is not all zero bytes
  (`TChar::Space`, a default `FormatTag` with colour enums, `CellRole`), and on this hot path
  only a single blank is ever written before it is overwritten.
- **Measured:** 3,717 → 3,267 instructions per line, **−12.1%**.
- **Complexity:** about 12 lines in one function, and no new invariant. The pushed cell is
  the same cell the old path ended with, for a width-1 append.
- **Risk:** very low.
- **Where the cost moves:** nowhere.

**Option 3 — lazy or short rows.** This is already the design: sparse rows, trimmed by
`trim_trailing_blanks`. The maintainer's concern, that the cost would move to every insert
and reader, is already paid today and correctly so. Every reader treats a short row as
implied blanks. There is nothing to change.

**Option 4 — eviction.** The 22.1% is made up of:

- dropping the evicted row's cells and freeing them (P2 removes the free);
- `drop_placements_below` and `prune_evicted_marks`, which run on every LF (about 1–2%);
- `RowStore` compaction, below.

**Compaction.** `drain(..head)` moves all live slots once every `live / 2` evictions. That
is about 2 × 284 bytes copied per line (the 4.2% `memmove` plus the drain loops, about 8%
of cycles in all). The instruction counts hide it: changing the divisor to 1 measured no
instruction change, because the work is `rep movsb`. Three ways to cut it:

- **(a) `COMPACT_LIVE_DIVISOR` from 2 to 1.**
  - One constant; it halves the moves.
  - The dead slots can then reach 1× live instead of 0.5×, about 2.8 MB instead of 1.4 MB
    at 10k rows.
- **(b) Box the cache entry.** `Option<Box<RowCacheEntry>>` is 8 bytes instead of 144.
  - That cuts the slot from 284 to 148 bytes, which halves the compaction bytes and the
    dead-slot memory.
  - It costs one more allocation per flatten of a visible row.
  - It means a few dozen lines at the cache read and write sites.
- **(c) A ring layout (`VecDeque`).** This removes compaction entirely. But `RowStore`'s
  contract is contiguous slices (`Deref<Target = [Row]>`, `split_mut` windows), and every
  buffer path uses them. That is a large change, and under R8 it is **not recommended**.

(a) and (b) both need cycles from a quiet slot before they can be judged. By the profile
shares, their upside is at most about 4–8% of the loop.

**Batching eviction (evict in chunks of N).**

- It saves only the per-call fixed costs (marks, placements, the closure set-up): about
  1–2%.
- It changes observable behaviour: scrollback exceeds the limit by up to N − 1 rows, and
  the exact-capacity assertions and the maximum scroll offset depend on the exact limit.
- **Not recommended.**

**Option 5 — other findings.**

- **Shrinking `Cell` (64 bytes) or `Row` (128 bytes).** Interning tags, or boxing the
  `Compact` variant, would help every path. But it touches every cell reader, so under R8
  it is not proposed for this task.
- **The parser candidate (prototype P4) is additive to P1 and P2,** because it is a
  different stage.
  - The cheap form keeps the `Data` vector's capacity across the `mem::take`, using
    `mem::replace` with `Vec::with_capacity(cap)`. It measured 2,876 → about 2,737, **−3.7%
    of the baseline**.
  - It still allocates once per line, but it no longer re-grows or copies.
  - It must cap the carried capacity (say 256 bytes), or a single long line would make
    every later line allocate that much.
  - Removing the per-line allocation entirely needs `TerminalOutput::Data` to stop owning a
    `Vec`, a larger change across the parser and handler that 163.6 would rule on.

**Recommendation.** P1 and P2 are simple and independent, and together they measure −22.6%
of instructions per line:

| Change                                        | Instructions per line    | Lines touched | New invariant         |
| --------------------------------------------- | ------------------------ | ------------- | --------------------- |
| P1, append without a blank                    | −450 (−12.1%)            | about 12      | none                  |
| P2, recycle the evicted vector                | −391 (−10.5%)            | about 40      | bounded empty `spare` |
| P4, carry the parser `Data` capacity (capped) | −139 (−3.7%)             | about 5       | capacity cap          |
| (a) compaction divisor 1                      | copies only (quiet slot) | 1             | memory bound changes  |
| (b) boxed cache entry                         | copies only (quiet slot) | a few dozen   | none                  |

- **Schedule P1 and P2** as 163.6 subtasks, each gated on the `before_163` rows.
- **Schedule P4 (capped)** together with the parser candidate.
- **Hold (a) and (b)** until cycles from a quiet slot show their share.
- **Reject** the ring layout, batched eviction and the `Cell` and `Row` shrink, under R8.

### 163.5 — Bisect (only if 163.3 found a new gap)

**Not needed (163.3).** The head and `5a3e1a48` differ by +3.3 ms/s (95% CI −0.4 .. 9.2), so
the gap is not new since Task 125.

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

**Outcome (2026-12-11).**

- **The parser candidate** is confirmed in its capped, cheap form as 163.6c.
- **The per-output fold is dropped under R8:** 163.4 measured at most about 2–2.5% for it.
- **163.4b added three more:** P1 (163.6a), P2 (163.6b) and the compaction question
  (163.6d).

**Common to 163.6a–c.**

- **Verification:** the "Verification commands" above, plus `cargo bench --no-run --all`.
- **Gate:** the orchestrator runs it in a quiet slot, as an interleaved base/head pair on
  this laptop, with the `before_163` CPU settings (power-saver, 2.0 GHz cap) recorded.
  - "Base" is the commit before the subtask. The `freminal-buffer` rows have no
    `before_163` capture, so the interleaved base is their reference.
  - **Pass:** the subtask's target rows improve, and no listed row regresses by more than
    5% **in both interleaved passes**. A rise in one pass only that the other pass does not
    reproduce is noise, and is recorded but does not fail the gate. 163.6b was judged this
    way from the start. The rule was written down after the 163.8 review (R3).
- **Commit:** the implementation stays uncommitted until the gate passes. Each subtask
  starts only after the previous one is committed.
- **Rules:** freminal-source-comments, freminal-numeric-conversions and the standing
  prohibitions apply.

### 163.6a — Append a character without writing a blank first (P1)

- **Scope:** `freminal-buffer/src/row.rs`, `Row::insert_clusters_with_limit` and its tests
  in the same file.
- **What:**
  - **The fast path.** When the cluster is one column wide and `col == cells.len()`, push the
    final `Cell` (text, `tag.clone()`, the cluster's width, `WidthSource::Natural`) and
    advance one column.
  - **Today's path is unchanged for everything else:** the blank-then-overwrite `resize`
    for a gap before `col`, for a wide head and its continuation, and for an overwrite
    with the wide-debris cleanup.
  - **Unchanged too:** the limit and `Leftover` checks before the push, and the up-front
    `reserve`.
  - The comment says why: appending needs no blank placeholder.
- **Tests:**
  - **Append equivalence.** A row filled by appends equals a row built with
    `Row::from_cells` from the same final cells. Cover a tag with colours and a URL, and
    check `dirty`.
  - **The mixed sequence.** Within one insert: append, then a gap (padded with default
    blanks, not the text's tag), then a wide character at the end, then an overwrite.
  - **The right limit:** with DECLRMM's `right_limit` below the width, appends stop with
    `Leftover` at the limit.
  - Every test fails if the fast path writes the wrong cell, or skips the limit or the
    padding.
- **Gate rows:**
  - **Target:** `flood_pipeline/seq_batch64`, `flood_pipeline/seq_batch1`, and
    `bench_sustained_output_at_capacity/seq_200_burst`.
  - **No regression:** `bench_handle_incoming_data/*`, `bench_parse_cup_writes`,
    `bench_parse_bursty`, `buffer_insert_large_line`, `buffer_insert_chunks`,
    `bench_insert_with_color_changes`, `bench_lf_heavy` and `softwrap_heavy`.
- **Expected:** about −12% instructions per line (163.4b).
- **Done (`104b78c5`). The gate passed** in quiet slot 2 (2026-12-11 10:20).
  - **Settings:** AC, power-saver, 2.0 GHz cap.
  - **Base:** `987d433a`.
  - **Runs:** two interleaved passes. The insert rows ran with
    `MALLOC_TRIM_THRESHOLD_=2147483648` on both sides.
  - **Results**, change in each pass:

    | Row                                 | Change                     |
    | ----------------------------------- | -------------------------- |
    | `handle_incoming_data_4096`         | −30.0% / −29.7%            |
    | `handle_incoming_data_mixed`        | −13.6% / −14.8%            |
    | `handle_incoming_data_combining`    | −5.4% / −8.0%              |
    | `handle_sgr_indexed`                | −10.4% / −13.6%            |
    | `seq_200_burst`                     | −14.4% / −14.3%            |
    | `flood_pipeline/seq_batch64`        | −10.8% / −19.9%            |
    | `flood_pipeline/seq_batch1`         | −12.2% / −19.3%            |
    | `bench_parse_plain_text`            | flat                       |
    | `bench_lf_eviction_at_capacity`     | −30% to −48%               |
    | `bench_lf_eviction_scaling`         | −28% to −39%               |
    | `bench_lf_eviction_long_run`        | −37.5% / −38.9%            |
    | `buffer_insert_large_line`          | −41.9% / −45.6%            |
    | `buffer_insert_chunks`              | −35% to −46%               |
    | `buffer_insert_chunks` (CJK; emoji) | −5.6% / −7.1%; −15% / −16% |

  - No row regressed. The logs are in `/tmp/opencode/quiet-slot-2/` (`G163*`).

### 163.6b — Reuse the evicted row's cell vector (P2)

- **Scope:**
  - `freminal-buffer/src/row.rs`, for an accessor that takes a live row's cell vector;
  - `freminal-buffer/src/buffer/row_store.rs`, for the spare, its handling and its tests;
  - `freminal-buffer/src/buffer/lines.rs`, for the new-row sites in `handle_lf`;
  - and the buffer's `heap_bytes` accounting, wherever it lives (named in the report).
- **What:**
  - **The spare.** `RowStore` holds one spare `Vec<Cell>`: empty, with its capacity kept.
  - **Filling it.** `evict_front` moves an evicted row's cell vector into the spare when
    all of these hold:
    - the row is `Live` and not `evicted_to_block`;
    - its capacity is larger than the spare's;
    - its capacity is at most `MAX_SPARE_CELL_CAPACITY` = **512 cells** (32 KiB), a named
      constant.

    The vector is cleared before it is kept.
  - **Using it.** The row-creating sites in `handle_lf` take the spare through
    `Row::from_cells`. These are the full-screen fast path and the "outside DECSTBM, above
    the last row" path. Every other row-creating site is unchanged.
  - **Keeping it consistent.**
    - `Default`, `FromIterator`, `from_rows_at`, `replace_all`, `take_rows` and `Clone`
      leave the spare empty or carry it correctly.
    - The spare is never visible as a row.
    - Its capacity is counted in `heap_bytes`.
  - **Must not change:**
    - `RowNumber`s, row epochs, cache entries and block references;
    - how compressed or `Compact` rows are evicted;
    - any reader's behaviour.
- **Tests:**
  - At capacity, the spare is reused: the new row's capacity comes from the evicted row,
    and the spare is empty afterwards.
  - A `Compact`, or block-evicted, front row leaves the spare as it was.
  - A row above the cap is not kept.
  - The spare is never observable through `Deref`, `len` or iteration.
  - `heap_bytes` includes the spare.
  - The existing eviction, anchor and reflow tests stay green.
- **Gate rows:**
  - **Target:** `flood_pipeline/*`, `seq_200_burst` and `bench_lf_eviction_at_capacity`.
  - **No regression:** the 163.6a list, plus `bench_lf_eviction_scaling`,
    `bench_lf_eviction_long_run`, `reflow_full_depth` and the memory bench
    `buffer_memory_bench`. The memory figure may grow by at most one spare per buffer.
- **Expected:** about −10% instructions per line on top of 163.6a.
- **Done (`5c79b6f2`). The gate passed** in quiet slot 3.
  - **Settings:** AC, power-saver, 2.0 GHz cap.
  - **Base:** `604a564c`.
  - **Runs:** two interleaved passes. The logs are in `/tmp/opencode/quiet-slot-3/`.
  - **Target rows:**
    - `bench_lf_eviction_at_capacity` plain: 279 → 202 µs (−27.6% / −24.8%);
    - its compressed, prompts and image rows: −19.4% to −27.9%;
    - `bench_lf_eviction_scaling` 1k, 10k and 50k: −18% to −30%;
    - `bench_lf_eviction_long_run`: −4.0% / −4.5%.
  - **Rows that rose in one pass, and did not reproduce in the other:**
    - `flood_pipeline/seq_batch64`: +12.5% / −5.4%, with a noisy 17–21 ms spread;
    - `flood_pipeline/seq_batch1`: +3.6% / +2.0%, within the gate;
    - `seq_200_burst`: +1.2% / +10.9%;
    - `parser_push_cjk`: +2.1% / +7.8%.
  - The other parse, handle and insert rows were flat.

### 163.6c — Keep the parser `Data` buffer's capacity, capped (P4)

**Dropped (the re-gate failed; R8).** No code was committed.

- **Gate 4** (base `24bebfe4`): ASCII `parser_push` −16.0% / −17.2%, but `parser_push_cjk`
  +21.5% / +22.9%, `combining` +13.6% / +13.5% and `emoji_zwj_flags` +34.1% / +26.6%.
- **163.C4** traced this to a code-layout effect: `push_data_if_non_empty` falls out of line,
  and non-ASCII bytes then mispredict their branches. It proposed `#[inline]`.
- **Re-gate with `#[inline]`** (quiet slot 5, on battery, base `7e002f7c`, logs in
  `/tmp/opencode/quiet-slot-5/`):
  - ASCII −18.3% / −17.1%;
  - CJK +29.0% / +26.9%, combining +16.0% / +15.8%, `emoji_zwj_flags` +31.4% / +33.9%;
  - `handle_incoming_data_emoji_zwj_flags` +6.8% / +7.2% on the full path;
  - `flood_pipeline/seq_batch1` −4.7% / −5.1%, `seq_batch64` −2.0% / −0.3%.
- **Why it was dropped:** a gain of about 4% on the flood rows does not justify losing
  15–34% on non-ASCII parsing. The result also depends on code layout, which is fragile.
  `ansi.rs` was reverted to HEAD.

- **Scope:** `freminal-terminal-emulator/src/ansi.rs`, `push_data_if_non_empty` and its
  tests.
- **What:**
  - **The change.** Replace `std::mem::take(data)` with
    `std::mem::replace(data, Vec::with_capacity(c))`. Here `c` is `data.capacity()` capped
    at `MAX_CARRIED_DATA_CAPACITY` = **256 bytes**, a named constant.
  - **The cap's reason**, stated in the comment: without it, one long `Data` run would make
    every later line allocate that much.
  - The emitted `TerminalOutput::Data` is byte-for-byte unchanged.
- **Tests:**
  - After a short `Data` is emitted, the parser's buffer keeps a capacity of at least the
    run length, up to the cap.
  - After a run longer than the cap, the carried capacity is exactly the cap.
  - The output sequences are unchanged across chunk splits (the existing parser tests).
- **Gate rows:**
  - **Target:** `flood_pipeline/*` and `bench_parse_plain_text/*`.
  - **No regression:** `bench_parse_*`, `bench_handle_incoming_data/*` and
    `bench_parse_kitty_apc_chunks`.
- **Expected:** about −3.7% instructions per line.
- **Not taken (R8):** carrying the capacity across reads as well. `push_to_limit` resets
  the buffer at each read boundary, which costs one allocation per 4 KiB read, about one
  per 500 lines.

### 163.6d — Eviction compaction: box the cache entry, then divisor 1 (two gated diffs)

**Maintainer ruling (2026-12-11):** do both, subject to measurement. This waits for the
orchestrator's go after 163.6c.

- **Scope:**
  - `freminal-buffer/src/buffer/row_store.rs`;
  - `freminal-buffer/src/buffer/flatten.rs`, and every reader and writer of `RowStore`'s
    cache table (`cache`, `cache_mut`, `split_mut` users, named in the report);
  - `Buffer::heap_bytes` in `freminal-buffer/src/buffer/mod.rs`.
- **Two separate diffs, in this order. Each is gated, then committed, on its own.**
  1. **163.6d-1, box the cache entry.**
     - The cache table holds `Option<Box<RowCacheEntry>>`: 8 bytes instead of 144.
     - Readers and writers deref through the box, and no behaviour changes.
     - `heap_bytes` counts each boxed entry's allocation where it counts the entry today.
  2. **163.6d-2, `COMPACT_LIVE_DIVISOR` from 2 to 1.** Update the constant's doc comment,
     including the memory bound.
- **The point to check first, for 163.6d-1:** whether boxing adds a heap allocation on the
  per-line path.
  - It should not: a cache entry is built only when a visible row is flattened, not per
    line feed.
  - But the window profile shows cache entries being freed at eviction (7.0%). A box adds
    one allocation per flattened row, which in a flood is about one per snapshot per
    visible row.
  - **Count the allocations per line on `flood_pipeline/seq_batch1` before and after.** If
    boxing adds allocations that cancel 163.6b's gain, stop and report before committing.
- **Tests:**
  - **163.6d-1:** the existing flatten, cache-invalidation and eviction tests stay green.
    Add a size assertion: an `Option<Box<RowCacheEntry>>` slot is one word.
  - **163.6d-2:** a compaction-threshold test at the new divisor, at its boundary.
  - **Both:** `heap_bytes` tests updated for the new accounting.
- **Gate:** each diff gets its own run in a quiet slot, as an interleaved base/head pair,
  reporting **cycles**, not only instructions.
  - **Rows:** `flood_pipeline/seq_batch64`, `flood_pipeline/seq_batch1`, every
    `bench_lf_eviction_*` row, and `bench_handle_incoming_data/*`.
  - **Pass:** the eviction or flood rows improve, and nothing regresses by more than 5%.
- **Worst-case dead-slot memory, per pane, at the default 10,000-row scrollback.** Record
  it in the plan, and keep `heap_bytes` consistent with it.

  | Layout                     | Slot bytes (`Row` + cache + block) | Dead-slot bound | Worst case |
  | -------------------------- | ---------------------------------- | --------------- | ---------- |
  | Today (unboxed, divisor 2) | 128 + 144 + 12 = 284               | 0.5 × live      | ≈ 1.42 MB  |
  | Boxed, divisor 2           | 128 + 8 + 12 = 148                 | 0.5 × live      | ≈ 0.74 MB  |
  | Boxed, divisor 1           | 148                                | 1 × live        | ≈ 1.48 MB  |

  - **Correction for the maintainer:** the ruling's figure of "≈ 80 KB boxed even at
    divisor 1" counts only the cache column (8 bytes × 10k).
  - A dead slot also keeps a 128-byte placeholder `Row` and a 12-byte block reference.
  - So with both changes the worst case stays about where it is today (1.48 MB against
    1.42 MB), not 80 KB.
  - Shrinking the placeholder `Row` is the `Row`-shrink option that 163.4b rejected under
    R8.
  - **Accepted (2026-12-11):** the orchestrator accepted the correction, and the
    maintainer's "do both" stands. Memory ends about where it is today, and the copying
    drops.
  - **Order:** 163.6d starts only after 163.6c is committed, so the worktree holds one
    gated diff at a time.
- **Unchanged by boxing:** the live table. Boxing moves 136 bytes per live row with a
  `Some` entry out of the table onto the heap. Rows with `None`, the usual case in
  scrollback, save the full 136 bytes.
- **Expected gain:** at most about 4–8% of the loop, from the profile shares. Instruction
  counts cannot show it, because the copy is `rep movsb`.
- **163.6d-1 done (`b15796a1`). The gate passed** in quiet slot 6.
  - **Settings:** AC, power-saver, 2.0 GHz cap.
  - **Base:** `a6a372d2`. The logs are in `/tmp/opencode/quiet-slot-6/` (`G163d1*`).
  - **Allocations:** boxing adds about 31 per snapshot, one per rebuilt visible row. That is
    +0.055 per line on `seq_batch1` (1.308 → 1.363), small next to the roughly one per
    line that 163.6b removed.
  - **Results:**
    - `flood_pipeline/seq_batch64`: 15.86 → 13.89 ms (−12.0% / −9.8%);
    - `flood_pipeline/seq_batch1`: −10.0% / −8.9%;
    - `seq_200_burst`: −10.0% / −14.8%;
    - `bench_lf_eviction_at_capacity` (plain, compressed, prompts): −6% to −10%;
    - `bench_lf_eviction_scaling` (10k, 50k): −6% to −9%;
    - `snapshot_10k_scrollback_dirty`: −10.7% / −14.2%;
    - `buffer_insert`: flat.
  - **No row regressed by more than 5% in both passes.** The rows that rose in one pass
    only:
    - `build_snapshot` `dirty_cjk`: +6.8% / +0.3%;
    - `partial_dirty`: +1.6% / +6.3%;
    - `dirty_combining`: +5.6% / +4.2%.

- **163.6d-2 dropped: no measurable gain, and the memory bound goes up.**
  - **Gate:** quiet slot 7, AC, power-saver. Base `bee4facb`; logs in
    `/tmp/opencode/quiet-slot-7/` (`G163d2*`).
  - **No row regressed in both passes, but nothing improved either:**
    - `flood_pipeline/seq_batch64` −1.4% / +3.6%, and `seq_batch1` −0.7% / +4.3%;
    - the LF-eviction rows were within ±5%, and `buffer_insert` within ±1.3%;
    - `snapshot_10k_scrollback_dirty` was slower in both passes (+3.4% / +14.1%).
  - **Memory:** the dead-slot bound would double, from 0.74 to 1.48 MB.
  - Per "subject to measurement" and R8, `row_store.rs` was reverted to HEAD, and the
    divisor stays at 2.

### 163.6e — R8 assessment of the two window-profile candidates (2026-12-12)

**Re-profile after 163.6d-1.**

- **Build:** a frame-pointer `profiling` build of commit `b15796a1`, from a scratch copy that
  has since been deleted.
- **Recording:** `perf record --user-callchains --call-graph fp` on both flood ids, sampled
  on `instructions:u` and on `cycles:u`, keeping only the timed loop.
- **Machine:** other lanes were building, so the cycle shares are indicative only.

| Share of the timed loop         | `seq_batch1` instr | `seq_batch1` cycles | `seq_batch64` instr | `seq_batch64` cycles |
| ------------------------------- | ------------------ | ------------------- | ------------------- | -------------------- |
| Handler and buffer              | 36.8%              | 41.2%               | 39.4%               | 41.8%                |
| Parser                          | 33.5%              | 22.2%               | 36.4%               | 24.0%                |
| Eviction                        | 11.7%              | 20.8%               | 11.0%               | 24.0%                |
| Dispatch                        | 13.3%              | 9.6%                | 13.1%               | 10.0%                |
| Snapshot                        | 4.6%               | 6.0%                | 0.1%                | 0.1%                 |
| Cache-entry drop under eviction | 1.3%               | 3.5%                | 0.8%                | 2.0%                 |
| `Vec<TerminalOutput>` re-growth | 0.9%               | 3.1%                | 0.6%                | 1.8%                 |

The window figures (163.4, before any 163.6 fix) were 7.0% and 6.3%. The bench
under-weights both: it builds 31 cache entries per 4 KiB chunk, and the window's drains are
smaller.

**Candidate 1: freeing flatten-cache entries at eviction.**

- **The cost cannot be removed outright, only moved.**
  - Each visible row that is flattened while it is on screen carries its entry into
    scrollback, and the entry is freed when the row is evicted.
  - Dropping entries earlier, as rows scroll off, frees the same memory at another time.
- **The real fix would recycle the evicted entries.**
  - That means a pool of entries, with their `chars`, `tags` and `bytes` capacities,
    handed back to `flatten_row`.
  - `flatten_row` would have to fill an existing entry, which changes its API, and the
    pool needs a cap and accounting.
- **Estimate:** about 60–100 lines across `flatten.rs` and `row_store.rs`, with one new
  invariant (a bounded pool of cleared entries).
- **Gain:** 2.0–3.5% of bench cycles. The window could gain up to its 7% share, but that was
  measured before boxing and is unconfirmed since.
- **R8 verdict: not now.**
  - The complexity is moderate and the confirmed gain is small.
  - Re-check its share in 163.7's window profile, and propose a contract only if it is still
    at least 5% there.

**Candidate 2: `Vec<TerminalOutput>` re-growth on every read.**

- **The cause:** `FreminalAnsiParser::push` starts each read with `Vec::new()` (`ansi.rs`,
  in `push_to_limit`). For a 4 KiB `seq` read it grows to about 1,700 outputs, about ten
  doublings, each with a realloc and a `memmove`.
- **The simple fix:**
  - The parser gains `push_into(&mut self, incoming, out: &mut Vec<TerminalOutput>)`, and
    `push` becomes a wrapper around it.
  - `TerminalState::handle_incoming_data` keeps one output vector, clears it after
    dispatch (which keeps its capacity), and shrinks it back if it exceeds a named cap,
    so one huge burst cannot pin memory.
  - The tmux passthrough path is unchanged.
- **Estimate:** about 20–30 lines in `ansi.rs` and `state/internal.rs`, plus tests. The
  only new invariant is the capacity cap.
- **Gain:** 1.8–3.1% of bench cycles, and up to the window's 6.3%.
- **R8 verdict: worth a gated subtask, 163.6f,** if the orchestrator agrees. It is simple,
  local and easy to measure.
- **Risk:** low. The outputs are already consumed and dropped within the same call.
- **Watch for:** the code-layout sensitivity seen in 163.C4. The gate must include the
  non-ASCII `bench_parse_plain_text` rows.

**Ruling (2026-12-12): neither candidate is taken now (R8).**

- Both are under 5% in the bench.
- The output-vector change would sit in `ansi.rs`, next to the code-layout sensitivity that
  sank 163.6c (163.C4).
- Both are treated the same way: 163.7's window profile re-checks their shares, and a fix is
  proposed only if one is still at least 5% there.
- There is no 163.6f.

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

#### Review findings (2026-12-12)

The `reviewer` pass covered `fe81b640..d25c0e09`, 27 commits. Nothing was blocking: the
review found no correctness bug in the buffer changes and none in the runner logic. The
reviewer's own runs of clippy, the 6,331 buffer and emulator tests and the 609 runner tests
all passed.

| ID  | Severity   | Finding                                                                               | Disposition                                 |
| --- | ---------- | ------------------------------------------------------------------------------------- | ------------------------------------------- |
| R1  | should-fix | `summarize.py` infers the set, so a default run that lost a terminal no longer errors | Fixed: `--terminals`, passed by the runner  |
| R2  | should-fix | `bench_flood_pipeline` is missing from the `freminal-bench-table` catalog             | Fixed                                       |
| R3  | should-fix | The gate rule was applied as "regressed in both passes" but not written down          | Fixed: rule amended in "Common to 163.6a–c" |
| R4  | nit        | Reusing the existing `Box` on re-flatten saves about 31 allocations per snapshot      | Scheduled: 163.C5 (gated)                   |
| R5  | nit        | The bench comment says 64 chunks per drain; a real drain is up to 65                  | Fixed: comment and 163.2 text               |
| R6  | nit        | The bench comment says "numbers keep changing"; the ring repeats every 1 MiB          | Fixed                                       |
| R7  | nit        | Clauses of the spare-constructor test cannot fail                                     | Fixed: run on a store with a spare          |
| R8  | nit        | The flatten test comment says the slot moves on every line feed                       | Fixed                                       |
| R9  | nit        | `$(parity_now_seconds)` forks once per page-scroll batch                              | Fixed: `printf -v` seam                     |
| R10 | nit        | `key_latency.py` column misaligns for `freminal-base`                                 | Fixed: the column widens                    |

**Review fixes:**

- `3b47881a`, the runner (R1, R9, R10);
- `07af303e`, the bench and buffer comments and the strengthened test (R5–R8);
- `5c55920d`, the bench catalog (R2);
- this docs commit, the R3 rule and the 163.2 text (R5).

The runner suite now has 615 tests, all passing.

### Cleanup entries

- **163.C1 — Flaky page-scroll runner test.**
  - **Surface:** `test_series.py`,
    `PageScrollWorkloadTests.test_keys_go_in_batches_with_shift_held_across_each_batch`.
  - **Impact:** it fails about once in ten runs of the runner suite under load, typing one
    batch too few. It existed before Task 163, and it makes the runner's test command
    unreliable.
  - **Cause:** the test's `wtype` stub advances bash's `SECONDS` by one per batch, but
    `SECONDS` also advances in real time. A real second boundary inside the loop ends it
    one batch early.
  - **Approach:** give `parity_page_scroll_loop` a clock seam that the test can replace
    entirely, rather than adding to `SECONDS`.
  - **Scope:** `workloads.sh` and `test_series.py`.
  - **Verification:** the runner suite, run repeatedly in parallel under load.
  - **Schedule:** Task 163, before 163.3.
  - **Done (`208f6576`):** the loop's clock now goes through `parity_now_seconds`. A
    deterministic regression test was added, and 20 suite runs under 5-way parallel load
    all passed.
- **163.C2 — `capture-steady.sh` and `PARITY_TERMINALS`.**
  - **Surface:** `capture-steady.sh` runs `run-matrix.sh steady` and expects its paired
    summary.
  - **Impact:** with `PARITY_TERMINALS` exported, the summary is missing.
  - **Approach:** make `capture-steady.sh` reject (or unset) a subset, and test it.
  - **Schedule:** Task 163, before 163.3.
  - **Done (`6478ad9e`):** the full steady capture now refuses a set `PARITY_TERMINALS`
    with status 2, and the other modes ignore it or pass it through.
- **163.C3 — Subset runs still check peer binaries.**
  - **Surface:** a subset run still checksums the peer binaries in `record_metadata`, and
    may still require them.
  - **Impact:** a freminal-only run needs WezTerm and Ghostty installed.
  - **Approach:** limit the peer metadata and preflight checks to the effective terminal
    set, and test it.
  - **Schedule:** Task 163, before 163.3.
  - **Done (`45ef6bda`):** the preflight checks and `environment.txt` now cover only the
    selected peers. Unselected peers are recorded as `not-selected`.
- **163.C4 — The 163.6c gate regressed the non-ASCII parser rows.**
  - **Surface:** `bench_parse_plain_text`, gate 4. `parser_push_cjk` +21.5% / +22.9%,
    `combining` +13.6% / +13.5% and `emoji_zwj_flags` +34.1% / +26.6%, while ASCII
    improved by 16–17%. The full handle path stayed within ±4.2%, and the flood rows were
    unchanged.
  - **Cause, found in a scratch probe:**
    - **The probe:** a scratch example ran `FreminalAnsiParser::push` over each 4 KiB
      corpus 20,000 times, under `perf stat`, base `24bebfe4` against head.
    - **Instructions fell for every corpus,** by 11–15% per push. So the parser is not
      doing more work: no extra allocations and no extra regrowth. The emitted `Data`
      capacities are equal for CJK and slightly larger for combining and emoji.
    - **Branch mispredictions are what rose.** Per push, CJK went from 158 to 1,373,
      emoji from 288 to 1,955 and combining from 358 to 1,271, while ASCII fell from 335
      to 96. `perf record -e branch-misses` puts them in `push_to_limit` and
      `ansi_parser_inner_empty`, the per-byte loop, not in the allocator.
    - **Why:** the larger body of `push_data_if_non_empty` (the `with_capacity` and `min`)
      pushed it past the inliner's threshold. It became an out-of-line function, which
      changed the hot loop's code layout, and the branches taken on non-ASCII bytes now
      mispredict.
    - This is a code-generation effect, not an allocation effect.
  - **Fix measured in the probe: `#[inline]` on `push_data_if_non_empty`** (one line).
    Cycles per push against base, with the machine loaded (load average about 26), so read
    them as indicative:

    | Corpus    | Base | Head as gated | `#[inline]` |
    | --------- | ---- | ------------- | ----------- |
    | ASCII     | 110k | 90k           | 90k (−18%)  |
    | CJK       | 104k | 138k          | 94k (−10%)  |
    | Combining | 115k | 128k          | 101k (−12%) |
    | Emoji     | 112k | 156k          | 105k (−6%)  |

    Branch misses with `#[inline]` are back near base (339, 451 and 327 per push).
    Instructions stay 11–13% lower than base.
  - **Another variant tested:** keeping the cold part out of line (`#[inline(never)]`)
    left the mispredictions in place, so inlining is the fix.
  - **Risk:** the result depends on the inliner. The gate's ASCII and non-ASCII
    `bench_parse_plain_text` rows are the guard against it drifting back.
  - **Recommendation (a):** add `#[inline]` to 163.6c, then re-run 163.6c's gate. R8:
    one line, no new invariant, and the ASCII gain is kept.
  - **Scope:** `freminal-terminal-emulator/src/ansi.rs`.
  - **Schedule:** Task 163, as part of 163.6c before its commit, on the orchestrator's go.
  - **Outcome:** `#[inline]` did not fix the non-ASCII rows in the real gate, and 163.6c was
    dropped (see 163.6c).
- **163.C5 — Reuse the boxed cache entry on re-flatten (review R4).**
  - **Surface:** `freminal-buffer/src/buffer/flatten.rs`, in
    `refresh_row_cache_and_refine_wrapped_urls`. Every rebuild stores
    `Some(Box::new(entry))`, even when the slot already holds a box.
  - **Impact:** about 31 extra allocations per snapshot in a flood, one per rebuilt visible
    row (163.6d-1 measured +0.055 per line).
  - **Approach:** write the new entry into the existing box when the slot holds one,
    otherwise box it. That is three lines with no new invariant.
  - **Verification:** the flatten and cache tests, plus an allocation-count check.
  - **Gate:** a quiet slot, cycles on `flood_pipeline/*` and `snapshot_*`. It is taken only
    if the gate shows a gain (R8).
  - **Schedule:** Task 163, after the review fixes and before 163.7, as one gated diff.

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
