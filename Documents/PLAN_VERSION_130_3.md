# PLAN_VERSION_130_3.md — v0.13.3 "New Protocols: Text Sizing, Transfer & Clipboard"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.3 tasks only.

**Status:** In progress. Activated on 2026-12-17 for Tasks 141, 103, 133 and 185, each its
own branch and pull request against `main` (maintainer, 2026-12-17; no integration
branch). Task 103 follows Task 141, whose `CSI 22 J` it hooks. Tasks 104, 102 and 146 stay enriched
stubs until activated. Tasks 186 (OSC 7501), 187 (graphics `t=s` fix) and 188 (kitty
0.51 terminal controls) were added and activated on 2026-12-18 from a re-audit of every
kitty protocol page against kitty 0.51.1 (maintainer: complete kitty conformance). All seven
activated tasks merged on 2026-12-19: 187 (#651), 188 (#652), 185 (#653), 133 (#654),
141 (#656), 186 (#655) and 103 (#658). The version stays in progress until 104, 102
and 146 are done.

The shared consent prompt and the three large new protocols that need it or the width work:
text sizing (OSC 66), file transfer (OSC 5113) and the kitty clipboard (OSC 5522). Tasks 141
(misc protocol extensions) and 103 (multiple cursors) moved here from v0.13.2 on 2026-12-14,
when v0.13.2 was re-scoped: Task 104 depends on 103, and 103 on 141's `CSI 22 J`. Task 185
(the layout picker) was added on 2026-12-14 from 184.4.

## Tasks

| #   | Task                             | Milestone | Scope | Status      | Depends on              |
| --- | -------------------------------- | --------- | ----- | ----------- | ----------------------- |
| 141 | Misc Protocol Extensions         | v0.13.3   | M     | Complete    | 128, 131                |
| 103 | Multiple Cursors                 | v0.13.3   | L     | Complete    | 127, 128, 131, 132, 141 |
| 133 | Shared Consent Prompt            | v0.13.3   | M     | Complete    | None                    |
| 104 | Kitty Text Sizing (OSC 66)       | v0.13.3   | XL    | Planned     | 129, 134, 103           |
| 102 | Kitty File Transfer (OSC 5113)   | v0.13.3   | XL    | Planned     | 129, 130, 133           |
| 146 | Kitty Clipboard (OSC 5522)       | v0.13.3   | XL    | Planned     | 129, 130, 133           |
| 185 | Layout Picker                    | v0.13.3   | S     | Complete    | 184                     |
| 186 | Kitty Program Status (OSC 7501)  | v0.13.3   | M     | Complete    | 129, 130, 131, 72       |
| 187 | Graphics `t=s` Non-Blocking Open | v0.13.3   | S     | Complete    | 135, 148                |
| 188 | Kitty 0.51 Terminal Controls     | v0.13.3   | S     | Complete    | 76, 21                  |

---

## Task 141 — Misc Protocol Extensions (stub, v0.13.3)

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

**Activated on 2026-12-17.** Branch `task-141/misc-protocol`, one PR against `main`. Recon
(2026-12-17) confirmed the audit: nothing of XTSAVE/XTRESTORE is parsed (`question()` in
`csi_dispatch.rs` routes only `h l n u S`, and `tests/csi_dispatch_matrix.rs` pins `?s`/`?r`
as unhandled), `EraseDisplayMode` stops at 3, and no leave report exists
(`on_pointer_presence_lost` in `gui/app_impl.rs` only resets pointer state).

**Rulings (maintainer, 2026-12-17).**

- **R141.1 — The bare XTSAVE set** is the stub list minus `?5522` (not implemented; DECRQM
  reports 0): LNM, IRM, DECARM, `?2004`, `?1004`, `?2031`, `?2048`, DECCKM, DECTCEM, DECAWM,
  mouse tracking (`?9`/`?1000`/`?1002`/`?1003`) and mouse encoding (`?1005`/`?1006`/`?1016`),
  DECSCNM.
- **R141.2 — The explicit-list form follows xterm.** How `?3` (DECCOLM) and `?6` (DECOM)
  behave in `CSI ? Pm s/r`, and what restoring a never-saved mode does, are looked up in
  xterm's source (141.1), cited, and implemented as found. If the source is unclear, stop.
- **R141.3 — `CSI 22 J` on the primary screen** pushes the whole visible screen (text and
  images) into the scrollback and leaves the screen as ED 2 would, whatever the margins. On
  the alternate screen (no scrollback) it is exactly ED 2. The stub's "full margins only"
  rule had no source and is dropped.
- **R141.4 — The mouse-leave report matches kitty:** sent whenever the encoding is
  SGR-pixel (`?1016`), with no tracking-mode check; on leaving the OS window and on a
  pane-to-pane move (to the pane left, including to chrome such as the tab bar); not on
  focus loss and not while a drag or grab holds a button; Shift/Alt/Ctrl bits included; the
  pane's last pointer position; final byte `M`. Entering a pane sends nothing.
- **R141.5 — The bare form's saved set matches kitty** (2026-12-18, resolving 141.C2; the
  maintainer named it R141.4, but that number is the mouse-leave ruling above). kitty 0.51.1
  (`kitty/screen.c`) starts `saved_modes` at `empty_modes`, its power-on defaults (DECAWM,
  DECTCEM, DECARM on, everything else off; line 48), and resets it there on RIS (lines 162,
  267); the bare `CSI ? r` copies the whole set back (`screen_restore_modes`). So in freminal
  the bare set starts at each mode's power-on default and RIS resets it there: a bare
  `CSI ? r` with nothing saved restores defaults. The explicit `CSI ? Pm r` form keeps xterm's
  never-saved rule (R141.2c). DECSTR, checked against kitty: `do_screen_reset` runs for both
  the hard and the soft reset (`screen_soft_reset` calls it with `is_hard_reset` false) and
  sets `saved_modes = empty_modes` unconditionally, so DECSTR resets the bare set too; freminal
  matches. kitty keeps one saved set for both forms (`screen_save_mode` writes the same
  `saved_modes`), so freminal keeps one slot: RIS and DECSTR clear the bare-set keys (a
  list-form save of one of them included), and keys outside the bare set still survive both
  (R141.2d).

**Design (orchestrator, within the rulings).**

- One global save slot (xterm's "one-level cache"), held on `TerminalState` beside
  `vt52_saved_input_modes`, because the saved modes span all three owners (`TerminalModes`,
  handler fields, `Buffer`). `Vt52SavedModes` and `InputReportingReset` are the structural
  precedents: one named operation whose halves are always called together.
- The slot stores per-mode values, so the explicit form saves and restores only what it
  lists and the bare form is "the R141.1 list". Modes freminal does not implement are
  ignored in a list. Whether RIS and DECSTR clear the slot is part of 141.1's lookup.
- `CSI 22 J` gets its own `EraseDisplayMode` and `TerminalOutput` variants. The buffer
  primitive slides the screen up by pushing `height` blank rows, as LF at the bottom does,
  so content, placements and command blocks move into the scrollback and `RowStore`
  eviction applies; then the ED 2 tail (image freeing, BCE fill). Task 103 hooks it to clear
  extra cursors.
- The leave report is a generated mouse sequence (`freminal-reply-path`: S8C1T-aware
  framing, never tmux-wrapped), sent as `InputEvent::Key` to the pane left. Pane-to-pane
  needs a per-window "pane under the pointer" record, which does not exist today.

### 141.0 — Upstream spec recheck (read-only)

Added 2026-12-17 (maintainer): the goal is complete conformance with the kitty misc-protocol
page, so every normative requirement of the three sections in scope is listed and mapped.

**Done (2026-12-17).** Read kitty master `docs/misc-protocol.rst` (raw.githubusercontent.com)
and the published page. The three sections in scope are word for word the same in both.

| Req  | Section       | Requirement                                                                   | Covered by    |
| ---- | ------------- | ----------------------------------------------------------------------------- | ------------- |
| S1   | Save/restore  | `CSI ? s` / `CSI ? r` with no modes save / restore all side-effect-free modes | 141.2, 141.3  |
| S2   | Save/restore  | Modes with side effects (DECOM, DECCOLM) are not in the bare form             | R141.1, 141.3 |
| S3   | Save/restore  | With a list, xterm's XTSAVE / XTRESTORE apply unchanged                       | R141.2, 141.3 |
| M1   | Mouse leave   | Reported when the mouse leaves the window, as an SGR-pixel (`?1016`) event    | R141.4, 141.5 |
| M2   | Mouse leave   | Bit 8 (256) set on the first number                                           | 141.5         |
| M3   | Mouse leave   | Bit 5 (32, motion) set                                                        | 141.5         |
| M4   | Mouse leave   | Remaining bits carry button and modifier information                          | R141.4, 141.5 |
| M5   | Mouse leave   | Receivers ignore the other bits and the position (no sender requirement)      | R141.4        |
| J1   | `CSI 22 J`    | Moves all screen text into the scrollback                                     | 141.4         |
| J2   | `CSI 22 J`    | Moves images into the scrollback too                                          | 141.4         |
| J3   | `CSI 22 J`    | Leaves the screen exactly as `CSI 2 J` would                                  | 141.4         |

Every requirement maps to an existing subtask; none contradicts R141.1–R141.4. M4: the leave
report is sent only with no button held (R141.4), so its button bits are zero and the first
number is `288` plus the modifier bits, as R141.4 and the design say. SGR 221/222 (Task 140)
were checked in passing and are implemented (`freminal-common/src/sgr.rs`).

Upstream master also carries sections that are not on the published page yet and are not in
this task's scope: "Requesting XDG activation tokens" (OSC 5524), "Detailed reporting of
mouse events" (`?5523`, which says it is saved and restored like the mouse tracking modes),
"Bidirectional text" and "Glyphs registered by programs". Reported to the orchestrator for
its audit; nothing here implements them.

### 141.1 — xterm lookup (read-only)

- **Scope:** no code. xterm's `charproc.c` (XTSAVE/XTRESTORE, `DoSM`/`DoRM` or their
  current names), `ctlseqs`, and kitty's misc-protocol page. Describe, never copy.
- **What:** answer, with file and function citations: which modes xterm saves; what
  restoring `?3` and `?6` does (resize, clear, cursor home); what restoring a never-saved
  mode does; whether RIS or DECSTR clear the slot; what an empty list does in xterm (kitty
  defines it). Record the answers as R141.2a–e in this section.
- **Stop:** if xterm contradicts R141.1 or R141.3, or the behaviour cannot be determined.

**Done (2026-12-17).** Read xterm-414 (`charproc.c`, `ptyx.h`, `ctlseqs.txt`, "Save DEC
Private Mode Values" / "Restore DEC Private Mode Values"). Nothing contradicts R141.1 or
R141.3: xterm has no `ED 22`, and kitty's bare form is a separate extension of an empty list.

- **R141.2a — what xterm saves.** `savemodes()` / `restoremodes()` (`charproc.c`) switch on
  each listed DEC private code and store one value per code in `screen->save_modes[]`
  (`DoSM` / `DoRM`, `ptyx.h`). Of the modes freminal implements it saves `?1` `?3` `?5` `?6`
  `?7` `?9` `?12` `?25` `?40` `?42` `?45` `?47`/`?1047`/`?1049` `?66` `?67` `?69` `?80`
  `?1000`/`?1002`/`?1003` `?1004` `?1005`/`?1006`/`?1016` `?1007` `?1036` `?1039` `?1045`
  `?1046` `?1048` `?1070` `?2004`. Several codes share one value: `?1000`/`?1002`/`?1003`
  store the whole tracking level (`DP_X_MOUSE`), so restoring any of them restores whatever
  level was saved; `?9` has its own slot holding the same variable; the encodings share
  `DP_X_EXT_MOUSE`; the three alternate-screen codes share `DP_X_ALTBUF`, and restoring
  switches screens with `ToAlternate` / `FromAlternate` without clearing (freminal's `?47`
  switch). `?1048` saves and restores the cursor (`CursorSave` / `CursorRestore`) instead of a
  value, and only when alternate-screen switching is allowed. `?3` is saved only when column
  switching is allowed (`?40`). `?2` and `?8` are deliberately ignored ("ignore autorepeat");
  unknown codes are ignored. `?2004` is a per-save bit stack (`SCREEN_FLAG_save` shifts),
  not one level. Restoring runs each mode's update hook, so side effects re-run.
- **R141.2b — `?3` and `?6`.** Restoring `?3` (when `c132`) clears the screen unless DECNCSM,
  homes the cursor, requests a resize to 132 or 80 columns if that differs from the current
  width, then sets the flag. Restoring `?6` sets the flag and homes the cursor
  (`CursorSet(screen, 0, 0, flags)`), under the restored origin mode.
- **R141.2c — restoring a never-saved mode.** `VTInitialize` zeroes the whole `TScreen`
  (`memset`), `save_modes[]` included, and nothing else writes it. A never-saved mode is
  restored to its reset value, with the usual side effects (`?25` hides the cursor, `?7`
  turns autowrap off, `?1049` leaves the alternate screen).
- **R141.2d — RIS and DECSTR.** `ReallyReset` (both `full` and soft) never touches
  `save_modes[]`: the slot survives RIS and DECSTR.
- **R141.2e — empty list.** CSI entry seeds one `DEFAULT` parameter (`CASE_CSI_STATE`), which
  matches no case, so in xterm `CSI ? s` and `CSI ? r` do nothing. kitty defines the empty
  list as the side-effect-free set (R141.1).

**Consequences for 141.2–141.3 (within the rulings).** The explicit form honours the codes in
R141.2a, plus `?2031` and `?2048` (R141.1 modes xterm does not know); `?2`, `?8`, codes freminal
does not implement and freminal-only modes outside R141.1 (`?2026`, `?2027`, `?7727`) are
ignored, as xterm ignores codes it does not handle. LNM and IRM are ANSI modes with no DEC
private number, so only the bare form reaches them; DECARM too (xterm ignores `?8`). The slot
starts at every mode's reset value and survives RIS and DECSTR. A restore replays the saved
value through the mode's normal set/reset path, so side effects match setting the mode (the
`?2048` report included); the alternate-screen codes replay as `?47` and `?1048` saves and
restores the cursor. `?2004` keeps one level, not xterm's stack (one global slot, as the
design says) (differs from xterm).

### 141.2 — Parse XTSAVE and XTRESTORE

- **Scope:** `freminal-common/src/buffer_states/terminal_output.rs` (variants and
  `Display`), `freminal-terminal-emulator/src/ansi_components/csi_dispatch.rs` (`question()`
  arms and the module table), a parser in `csi_commands/` reusing
  `push_split_mode_params`, `tests/csi_dispatch_matrix.rs`.
- **What:** `CSI ? s` / `CSI ? r` produce the bare form; `CSI ? Pm s/r` the listed modes.
  The outputs reach the handler but do nothing yet only if that passes `-D warnings`;
  otherwise commit with 141.3.
- **Tests:** dispatch matrix rows replacing the "unhandled" pins; parse of bare, single,
  multiple, unknown and duplicate modes.

**Done (2026-12-17).** `TerminalOutput::SaveModes` / `RestoreModes` carry an
`XtModeSelection` (`freminal-common/src/buffer_states/xtsave.rs`): `SideEffectFree` for the
bare form, else the listed modes as `SavedModeKey`s, one per save-slot value (codes sharing a
value in xterm map to one key), ignored codes and duplicates dropped, so a list never holds
more than the number of keys. Parser in `csi_commands/xtsave.rs` via `push_split_mode_params`;
`?` routes `s` and `r`; the matrix has 54 routed keys. The handler ignores both outputs until
141.3.

### 141.3 — Save and restore across the three owners

- **Scope:** `freminal-terminal-emulator/src/state/internal.rs`, a new
  `terminal_handler/saved_modes.rs` (or the name `freminal-module-cohesion` suggests),
  `terminal_handler/reset.rs` (classify any new handler field), the `Buffer` accessors in
  `freminal-buffer` as needed, and tests (`tests/` integration file).
- **What:** the slot and both halves per the design and 141.1. DECAWM and LNM restore
  through their existing setters so the duplicated LNM copies stay in sync; `?2048`
  restored on sends the resize report exactly as setting it does today (state the reason in
  a comment, or skip the report if 141.1 shows xterm does not re-run side effects).
- **Tests:** a round trip for every R141.1 mode, both forms; explicit list saves only what
  it lists; restore without save per R141.2c; `?3`/`?6` per 141.1; RIS/DECSTR per 141.1;
  the saved value survives an alternate-screen switch (one global slot).

**Done (2026-12-18).** `SavedModes` (`terminal_handler/saved_modes.rs`) holds one `Mode` per
`SavedModeKey` on `TerminalState`; `TerminalHandler::mode_to_save` reads each key from its
owner. `sync_mode_flags` handles both outputs: a restore replays the saved `Mode` (or its
DECRST value if never saved, R141.2c) through the handler and `sync_mode_flags`, so side
effects match setting the mode (`?2048` report, `?6` home, `?3` resize). `?1048` replays DECSC
/ DECRC; `?3` is saved only with `?40` on; RIS and DECSTR keep the slot. Also fixes the
misplaced module doc from 141.2. 28 integration tests (`tests/xtsave_xtrestore.rs`). Found
141.C1.

### 141.4 — `CSI 22 J`

- **Scope:** `csi_commands/ed.rs`, `terminal_output.rs`, `terminal_handler/edit_ops.rs`,
  `freminal-buffer/src/buffer/` (new primitive beside `erase_display`), and tests.
- **What:** per R141.3 and the design. Cursor ends where ED 2 leaves it. The GUI's scroll
  offset is untouched (the user's view stays put, as with any output).
- **Tests:** the old screen's text and images are in the scrollback, in order; the screen
  is blank with BCE; with DECSTBM/DECLRMM set the whole screen still moves; at the
  scrollback cap the oldest rows evict; alternate screen behaves as ED 2; `22` previously
  produced `Invalid` and now does not.
- **Benchmark:** the buffer and parser rows `freminal-bench-table` names for ED, before
  and after (`performance-benchmarks`).

**Done (2026-12-18).** `EraseDisplayMode::ScreenToScrollback` / `TerminalOutput::ClearDisplayToScrollback`;
`Buffer::erase_display_to_scrollback` pushes `height` rows as LF at the bottom does (margins
ignored), keeps the cursor's screen position, lets the scrollback limit evict, then runs the
ED 2 tail on the new screen; placements, images and command blocks on the old screen survive
as scrollback. The alternate screen runs ED 2. 11 buffer tests, 3 parser tests, a matrix test,
3 handler tests (`tests/ed_screen_to_scrollback.rs`). Benchmarks: the existing ED rows cover
code this change does not touch (`erase_display` and the ED 0/1 paths are unchanged; the
parser gains one match arm); against the pre-change baseline every row was faster in both
confirming runs, but the machine was at load 55–77, so the numbers only show no regression,
not a speed-up. New row `bench_erase_display_to_scrollback`: 200x50 at the cap 27–33 µs,
80x24 at the cap 8.4–8.6 µs, 80x24 with room 11.7–12.0 µs.

### 141.5 — Mouse-leave report

- **Scope:** `freminal/src/gui/app_impl.rs` (`on_pointer_presence_lost`),
  `freminal/src/gui/mouse.rs` (the encoder), the pane-hover record (where
  `freminal-extend-or-extract` places it; `gui/panes/` is the natural home), the per-frame
  pointer path that sees a pane-to-pane change, and tests.
- **What:** R141.4. Track the pane under the pointer per window; when it changes, or the
  pointer leaves the window, send `CSI < 288+mods ; x ; y M` to the pane left if that pane's
  snapshot has `?1016` on. No send while a button is held.
- **Tests:** the encoded bytes (with and without S8C1T, each modifier); window leave sends
  to the hovered pane only; pane A to pane B sends to A only; to the tab bar sends; focus
  loss sends nothing; held button sends nothing; any other encoding sends nothing.

**Done (2026-12-18).** `encode_sgr_pixel_leave` (`gui/mouse.rs`) writes `CSI < 288+mods ; x ; y M`
with the SGR-pixel motion encoder's coordinates and S8C1T framing. `PointerHover`
(`gui/panes/pointer_hover.rs`, on `PerWindowState`) records the pane under the pointer,
resolved out of frame by `PublishedFrameState::pane_at` from published geometry (terminal
rect, plus gutter strip and scrollbar, which count as the pane, as kitty's padding counts as
the window). `on_pointer_moved` sends the leave on a pane change or a move onto chrome;
`on_pointer_presence_lost` sends it on `LeftWindow` only, before the held-button reset. No
send while a button is held, to an ended pane, or for any encoding but `?1016`; no tracking
check. Review sent back one finding (the pane's own gutter counted as outside the pane),
fixed. Encoder, decision and wiring tests (`app_impl::mouse_leave_tests`).

### 141.6 — Documentation

- **Scope:** `docs/vt/sequences/csi/` (`csi-xtsave`, `csi-xtrestore`,
  `csi-move-to-scrollback`, `csi-mouse-leave`, `csi-ed`), `docs/vt/sources.toml` if a
  source is new, `docs/kitty-protocols.md`, `Documents/KITTY_PROTOCOL_REFERENCE.md`, a
  `changelog.d/` fragment, then `cargo xtask vt check` and `cargo xtask lint-markdown`.
- **What:** `freminal-escape-sequence-docs`, `freminal-user-docs`, `freminal-changelog`.

**Done (2026-12-18).** The five `docs/vt` entries are `done` (`csi-ed` gains Ps=22), COVERAGE
and GAPS regenerated; `docs/kitty-protocols.md` lists the three as supported (OSC 7501 and the
kitten DCS still not); `KITTY_PROTOCOL_REFERENCE.md` gains a "Miscellaneous protocol
extensions" section with the differences (the `?1048`/`?1046` one goes when 141.C1 lands);
fragment `changelog.d/misc-protocol-save-restore-leave.toml`. `vt check`, `lint-markdown`,
`changelog check` and `site-data` pass.

### 141.7 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `141.CN` entry.

**Done (2026-12-18).** Reviewer found no blocking issue. Fixed: R1 `pane_at` prefers a
terminal rect over another pane's overlapping margin, deterministically; R2 a leave onto
chrome carries that motion's modifiers; R3 tmux-passthrough XTSAVE/XTRESTORE tests; R4
`CSI 22 J` tests at scrollback limit 0 and DECSC/DECRC across it (the saved cursor is
screen-relative, no bug); R9 wrapper removed. Documented: R5 a never-saved mode restores to
its reset value in the bare form too (maintainer confirmation requested, see 141.C2); R6 no
leave for a pane hidden while hovered; R7 leaves are sent under modal overlays; R8 a placement
reaching below the old screen is dropped as ED 2 drops it. R4's "GUI scroll offset untouched"
needs no test: the PTY side cannot reach `ViewState`.

- **141.C2 — bare `CSI ? r` with nothing saved.** Surface: 141.7 review R5. The bare form
  restores never-saved modes to their reset values (R141.2c applied to kitty's bare form by
  the 141.1 "Consequences"), so a defensive `CSI ? r` hides the cursor and turns autowrap and
  auto-repeat off. The kitty page is silent; xterm has no bare form. Impact: only programs
  that restore without saving. Scope: `terminal_handler/saved_modes.rs` (`mode_to_restore`)
  if the maintainer wants never-saved bare-form keys skipped instead. Verification: the
  existing `restoring_without_a_save_applies_reset_values` test flips. Scheduling: a
  maintainer decision at this task's merge review; if changed, a follow-up commit on this
  branch before merge, else close as documented behaviour. **Resolved (2026-12-18) by
  R141.5:** the bare form now falls back to power-on defaults, and RIS and DECSTR clear
  the bare-set keys. The slot moved onto `TerminalHandler` and is classified in `reset.rs`.
  Tests and docs updated.

### Cleanup entries

- **141.C1 — `?1048` ignores `?1046`.** Surface: 141.3 (implementer report). `handle_save_cursor`
  runs `CSI ? 1048 h/l` whatever `?1046` (allow the alternate screen) says, unlike the
  alternate-screen arms; xterm saves and restores the cursor for `?1048` only when switching
  is allowed (141.1, R141.2a). Impact: with `?1046` off, `?1048` (and an XTSAVE/XTRESTORE list
  naming it) still moves the cursor. Scope: the `SaveCursor1048` arm in
  `terminal_handler/mod.rs`. Approach: gate it on `allow_alt_screen` as the `?47`/`?1047`/`?1049`
  arms are gated. Verification: a test that `?1046l` then `?1048h`, move, `?1048l` leaves the
  cursor where it moved, and the existing `?1048` tests still pass. Scheduling: this task,
  after 141.6 and before 141.7. **Done (2026-12-18):** both arms gated on `allow_alt_screen`;
  three tests in `tests/xtsave_xtrestore.rs`; the documented difference removed; fragment
  `changelog.d/save-cursor-1048-follows-1046.toml`.

## Task 103 — Multiple Cursors (stub, v0.13.3; previous breakdown superseded)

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

**Activated on 2026-12-17.** Branch `task-103/multiple-cursors`, one PR against `main`,
**sequenced after Task 141** (maintainer, 2026-12-17): the branch is cut from `main` and
does everything except the `CSI 22 J` hook, which lands in 103.7 after 141 merges and the
branch is rebased. Recon (2026-12-17): `CSI > … SP q` falls through `dispatch_csi` to
`warn_unhandled` (no `(Greater, Space)` arm); `split_params_into_colon_delimited_usize`
and `parse_sgr_color` (`csi_commands/sgr_color.rs`) were written with this task in mind;
the cursor tail region (`patch_cursor_only_deco_verts`, `CursorVertRange`) is already
variable-length; no text-under-cursor colour exists in the foreground pass.

**Rulings (maintainer, 2026-12-17).**

- **R103.1 — A type-4 rectangle with 1–3 numbers is the full screen:** the spec ignores the
  trailing numbers "as if they were not specified", and kitty agrees.
- **R103.2 — Colour components above 255 are masked to 8 bits** (kitty; freminal's SGR
  parser does the same).
- **R103.3 — DECSTR clears the extras**, as RIS does.
- **R103.4 — Extras are hidden while the pane is scrolled back**, as the main cursor is.
- **R103.5 — In an inactive pane or unfocused window the extras take the main cursor's
  appearance** (Task 127's hollow, steady or hidden rule), per "the same color and opacity
  and blink state as the main cursor".
- **R103.6 — On resize, extras outside the new screen are dropped.**
- **R103.7 — Shape 29 follows the main cursor's shape live** (DECSCUSR after the set
  changes the extras).
- **R103.8 — The query-100 reply coalesces** each shape's cells into one-row type-4
  rectangles (horizontal runs), listed row-major; shape 29 is reported as 29. Deterministic,
  and bounded by rows × runs rather than cells.

**Design (orchestrator, within the rulings).**

- Spec first; kitty's behaviour is a tie-breaker only, described never copied
  (`freminal-kitty-protocol-work`, clean room).
- Types in `freminal-common/src/buffer_states/multi_cursor.rs`; parser in
  `ansi_components/csi_commands/multi_cursor.rs` with a new `(Greater, Space)` dispatch
  group; state and replies in `terminal_handler/multi_cursor.rs` (`mod.rs` is not grown),
  following the OSC 22 split (`pointer_shape.rs` / `osc_pointer_shape.rs` /
  `osc_pointer.rs`).
- State: a per-cell shape map bounded by the screen (cells outside are ignored at set time,
  so size is capped at width × height), the shared colour pair, and a generation counter
  bumped on every change. Not `ScreenScoped`: a screen switch clears it.
- Colours: `0` unset, `1` special, `2`/`5` delegated to `parse_sgr_color` with semicolon
  semantics on the sub-parameter slice; indexed colours resolve at snapshot-build time.
- Replies through `write_csi_response` (S8C1T-aware, bounded queue, FIFO with DA1).
- Snapshot: an `Arc` of the extras, cached by generation (the `command_blocks` pattern), and
  gated on `scroll_offset == 0` separately from `show_cursor` (DECTCEM must not hide them).
- Render: the extras extend the cursor tail region; change detection joins
  `cursor_state_changed`; damage is BOUNDABLE-NOW, one rect per run through
  `PaneDamageRect::from_cursor_cells` (classify per `freminal-damage-model`). Rows mapping to
  `None` through the fold/row map are dropped, as the main cursor is hidden. DECDWL rows use
  that row's x scale. The trail animation applies to the main cursor only.

### 103.1 — Tie-breaker lookup (read-only)

- **Scope:** no code. The kitty spec (`docs/multiple-cursors-protocol.rst`) and kitty's
  behaviour where the spec is silent.
- **What:** answer, citing spec text or describing kitty's behaviour: is a type-0 position
  captured at set time; may `30` and `40` share one sequence, and may several groups follow
  `WHICH`; what a malformed sequence does (ignored whole, or partially applied); whether
  any reply form other than the documented ones exists (a `-1` form was seen in a kitty
  commit); whether indexed extras colours follow later OSC 4 changes. Record as R103.9+.
- **Stop:** if an answer contradicts R103.1–R103.8.

**Done (2026-12-17).** Read the spec (`docs/multiple-cursors-protocol.rst`, kitty master)
and kitty's observable behaviour (`screen.c` `screen_multi_cursor`, `vt-parser.c`
`_parse_multi_cursors`, the changelog and commit history). None contradicts R103.1–R103.8.

- **R103.9 — A type-0 position is captured at set time.** The spec: type 0 "refers to the
  position of the main cursor"; kitty stores the main cursor's cell (clamped to the
  screen) as a fixed cell when the sequence is processed. Later cursor movement does not
  move the extra.
- **R103.10 — One `WHICH` per sequence; several groups may follow it.** The first parameter
  is the shape or `30`/`40`; every following top-level parameter (with its colon
  sub-parameters) is one group, applied in order. So `30` and `40` cannot share a sequence.
  For `30`/`40` each group sets the same colour in turn and the last valid one wins.
- **R103.11 — Malformed input is applied group by group, as kitty does.** An unknown shape
  (anything but 0, 1, 2, 3, 29, 30, 40, 100, 101) ignores the whole sequence; within a known
  shape an unknown coordinate type ignores that group only; a colour group with an unknown
  space, `2` with fewer than three components or `5` with no index changes nothing. A shape
  with no groups (`CSI > 1 SP q`) does nothing. Non-numeric parameter bytes fail the whole
  CSI, as for any other sequence.
- **R103.12 — No other reply form exists.** The `-1` seen in a kitty commit was a draft
  encoding withdrawn before release ("Dont use negative numbers in multi cursor protocol");
  the only replies are the support list, `100` and `101`. kitty's own `100` reply lists
  one type-2 point per cell; freminal's coalesced type-4 rows (R103.8) carry the same set
  (differs from kitty, by ruling).
- **R103.13 — Indexed extras colours follow later OSC 4 changes.** kitty keeps the index and
  resolves it when drawing; the `101` reply reports `5:N`. freminal resolves at
  snapshot-build time, so the snapshot cache must also be invalidated by a palette change,
  not only by the extras generation (103.4).
- **R103.14 — A rectangle partly outside the screen is clipped to the intersection, including
  a `0` top or left** (the spec's "only the intersection of the rectangle with the screen
  must be considered"; kitty skips such a rectangle entirely through unsigned underflow --
  differs from kitty, spec first). A point with a `0` or missing coordinate is outside the
  screen and ignored, as both agree. A rectangle whose bottom is above its top, or right left
  of its left, is empty.
- **R103.15 — RIS and DECSTR also return the colour pair to unset.** The spec says only
  "remove all extra cursors"; kitty's reset zeroes the colour pair with them. An ED 2/3/22
  or a screen switch removes the cursors and keeps the colours (kitty).
- **R103.16 — Coordinates are screen coordinates.** `1,1` is the top-left cell of the screen
  whatever DECOM, DECSTBM or DECSLRM say (the spec's single coordinate system; kitty).
- **R103.17 — No scrolling or editing control moves or clears the extras** other than the
  clears the spec names. The spec names IND and RI; kitty touches the extras nowhere else, so
  LF, SU, SD, IL, DL, ICH, DCH, ED 0/1 and EL leave them as they are.
- **R103.18 — The maintainer accepted the four choices left open by the implementation
  (2026-12-18):** echo-off counts as hiding the main cursor and so does not hide the extras
  (103.5); the `30` text colour applies only under a solid block extra (103.6); the `100`
  reply is capped at `MAX_MULTI_CURSOR_REPLY_BYTES` (64 KiB) and cut at a group boundary,
  still one well-formed reply (103.9 R2); and an extra's text colour wins over the
  selection foreground (103.6).

**103.1b — Requirement map (scope addition, maintainer 2026-12-17).** Every normative
statement on the page (raw `docs/multiple-cursors-protocol.rst` on kitty master and the
published `sw.kovidgoyal.net/kitty/multiple-cursors-protocol/`, identical text; the
`/kitty/multiple-cursors/` URL is a 404), mapped to where it is met. Requirements not
covered by the original breakdown were added to the subtask named.

| #   | Requirement (section)                                                                | Where                                 |
| --- | ------------------------------------------------------------------------------------ | ------------------------------------- |
| 1   | `CSI > SHAPE ; TYPE:COORDS ... SP q` grammar (Quickstart)                            | 103.2                                 |
| 2   | Shapes 0, 1, 2, 3, 29; `30`, `40`, `100` (Quickstart)                                | 103.2, 103.3                          |
| 3   | Both Quickstart examples and the `1;2:3:4;4:5:6:7:8` example behave as described     | 103.2 tests, 103.3 tests (added)      |
| 4   | Type 0 is the main cursor's position, no coordinates                                 | R103.9, 103.2, 103.3                  |
| 5   | Type 2 `y:x` pairs, origin 1,1, any number, each a new location                      | 103.2, 103.3, R103.16                 |
| 6   | Type 4 `top:left:bottom:right`, inclusive; no numbers = full screen; any number      | 103.2, 103.3, R103.1                  |
| 7   | Groups repeat, separated by `;`, each applied                                        | R103.10, 103.2                        |
| 8   | Cells outside the screen ignored; rectangles clipped to the intersection             | 103.3, R103.14                        |
| 9   | Odd type-2 trailer and type-4 remainder of 1-3 ignored                               | 103.2, R103.1                         |
| 10  | Support query `CSI > SP q` replies `CSI > 1;2;3;29;30;40;100;101 SP q`               | 103.3                                 |
| 11  | Replies in FIFO order; support query works when followed by DA1                      | 103.3 (DA1 ordering test)             |
| 12  | Clearing a cell by shape 0; `CSI > 0;4 SP q` clears all                              | 103.2, 103.3                          |
| 13  | One shared colour pair (`30` text, `40` cursor)                                      | 103.3                                 |
| 14  | Colour spaces 0 unset, 1 special, 2 sRGB, 5 indexed                                  | 103.2, R103.2                         |
| 15  | `40` special: block extra drawn reverse video; `30` ignored                          | 103.6                                 |
| 16  | `30` special with `40` not special: cell foreground becomes its background           | 103.6                                 |
| 17  | Unset: exactly the main cursor's colours, even when the main cursor is reverse video | 103.5, 103.6 (test added)             |
| 18  | Contrast adjustment for special is permitted, not required                           | not taken (no adjustment)             |
| 19  | `CSI > 100 SP q`: one reply listing shape:type:coords blocks; empty when none        | 103.3, R103.8                         |
| 20  | `CSI > 101 SP q`: one reply `101;30:CS:...;40:CS:...`                                | 103.3                                 |
| 21  | Extras share the main cursor's colour, opacity and blink state                       | 103.5, R103.5                         |
| 22  | Main cursor visibility (DECTCEM) does not affect the extras                          | 103.4, 103.5                          |
| 23  | Visibility and shape set only by this protocol                                       | 103.3; see note                       |
| 24  | ED 2, 3 and 22 remove all extras                                                     | 103.3 (2, 3), 103.7 (22)              |
| 25  | Reset removes all extras                                                             | 103.3, R103.3, R103.15                |
| 26  | Switching between main and alternate screens removes all extras                      | 103.3                                 |
| 27  | IND and RI leave extras exactly where they are                                       | 103.3, R103.17 (tests widened)        |
| 28  | Footnotes [anim], [rv]: describe kitty features, not requirements                    | none                                  |
| 29  | Footnote [bidi]: extras at the visual column of a reordered line                     | not applicable (no bidi reordering)   |
| 30  | Special is decided by the colour space alone, never by a colour value (changelog)    | 103.2 (typed), 103.6 (test added)     |
| 31  | Special block extra on SGR 2 text: dimmed fg as cursor colour, undimmed text (log)   | 103.6 (added)                         |

Rows 30 and 31 come from kitty's 0.49.2 changelog ("Fix reverse-video extra cursors to use
the color type encoded by the multiple-cursors protocol"; "Make reverse-video cursors
follow dimmed text colors while keeping text under block cursors legible"), not from the
spec text. Described behaviour (clean room): an extra is drawn reverse video only when `40`
was set with colour space `1`; an sRGB or indexed `40` whose value happens to equal the
special code is an ordinary colour. A reverse-video block extra on an SGR 2 (faint) cell
takes the cell's *effective*, dimmed foreground as its cursor colour, and the text under it
is drawn in the cell's background colour without the faint dimming, so it stays readable
against the dimmed block. freminal applies the same no-dimming rule to the `30` special
case (text in the cell's background colour over an ordinary-coloured extra), for the same
legibility reason; the spec and kitty's changelog are silent there.

Note on row 23: R103.4 (hidden while scrolled back) and R103.5 (an inactive pane's extras
take the main cursor's hollow, steady or hidden appearance) are maintainer rulings on how
the extras are *drawn* in GUI states the protocol does not describe; they do not change
the protocol state, which only this protocol sets. kitty instead draws the extras on their
screen rows when scrolled back (differs from kitty, by ruling R103.4).

### 103.2 — Types and parser

- **Scope:** `freminal-common/src/buffer_states/multi_cursor.rs` (new) and its `mod`
  entry, `terminal_output.rs` (variants and `Display`), `csi_commands/multi_cursor.rs`
  (new), `csi_dispatch.rs` (`(Greater, Space)` arm and module table),
  `tests/csi_dispatch_matrix.rs`.
- **What:** typed shapes, coordinate groups (types 0/2/4), colour specs and the three
  queries. Every bound from `freminal-trust-boundary` named and tested (the 64 KiB CSI cap
  already bounds the input; the parser must not allocate per coordinate beyond it).
- **Tests:** each spec example; odd trailing type-2 number ignored; R103.1; R103.2;
  unknown shape or type; empty and malformed groups per 103.1; `CSI > SP q`, `> 100 SP q`
  and `> 101 SP q` parse as queries; `CSI > 0;4 SP q` no longer reaches XTVERSION.

**Done (2026-12-18).** Types in `buffer_states/multi_cursor.rs`; parser in
`csi_commands/multi_cursor.rs` behind a `(Greater, Space)` dispatch arm. Coordinates are
kept as written (a missing number is `0`) for the handler to clip; `MAX_MULTI_CURSOR_TARGETS`
(half the CSI cap) bounds the target list; colour groups read a fixed four-value array. An
empty colour value is `0`, as an empty coordinate is. The handler ignores the new variant
until 103.3.

### 103.3 — Handler state, clears and replies

- **Scope:** `terminal_handler/multi_cursor.rs` (new), `terminal_handler/mod.rs` (one
  dispatch arm and the field), `reset.rs` (classify the field: both kinds per R103.3),
  `edit_ops.rs` (ED 2 and 3), `scroll_ops.rs` (`handle_alternate_screen` on an actual
  switch; `handle_resize` per R103.6), and tests (`tests/` integration file).
- **What:** set/clear semantics, the colour pair, the generation, and the support, 100 and
  101 replies (R103.8).
- **Tests:** set and clear by point, rect and full screen; out-of-screen cells ignored;
  ED 2, ED 3, RIS, DECSTR and an alternate-screen switch clear; re-entering the same screen
  does not; resize drops out-of-range cells and keeps the rest; IND/RI and LF scrolling
  leave them in place; replies byte-exact, with S8C1T, and ordered before a following DA1;
  the support reply lists `1;2;3;29;30;40;100;101`. Added by 103.1b: the spec's examples
  produce the cells it describes; RIS and DECSTR reset the colour pair, ED 2/3 and a screen
  switch keep it (R103.15); coordinates ignore DECOM and margins (R103.16); SU, SD, IL, DL,
  ED 0/1 and EL leave the extras (R103.17); a type-0 extra stays put when the cursor moves
  (R103.9).

**Done (2026-12-18).** `terminal_handler/multi_cursor.rs`: a dense row-major shape grid of
the screen's size, allocated on the first set and freed when empty (a coordinate group is a
slice fill, so a 64 KiB request of full-screen targets costs the order of as many ED 2s),
the colour pair and a generation bumped only on a real change. ED 2/3 and an actual screen
switch clear the cells; RIS and DECSTR also unset the colours; resize and DECCOLM drop
cells off the new screen. The `100` reply walks the same `runs()` iterator 103.4 uses. 14
unit tests and 26 integration tests (`tests/multi_cursor.rs`) observe state through the
`100`/`101` replies.

### 103.4 — Snapshot transport

- **Scope:** `freminal-terminal-emulator/src/snapshot.rs` (field, `empty()`),
  `interface.rs` (`build_snapshot` and a generation cache), and tests.
- **What:** per the design; resolved colours (indexed through the current palette, special
  kept as a typed variant).
- **Tests:** unchanged generation reuses the `Arc` (`Arc::ptr_eq`); DECTCEM off still
  carries the extras; scrolled back carries none; indexed colour resolves through OSC 4.

**Done (2026-12-18).** `TerminalSnapshot::extra_cursors: Arc<ExtraCursors>` (runs plus the
resolved colour pair, types in `freminal-common`), cached on the extras generation, the
resolved-colour `Arc` identity (so an OSC 4 change rebuilds, R103.13) and a typed
live/scrolled-back key. Five tests in `interface.rs`. The `build_snapshot` before/after
comparison could not be confirmed (load average ~100 from parallel lanes): see 103.C1.

### 103.5 — Draw the extras

- **Scope:** `freminal/src/gui/renderer/vertex.rs` (cursor quads),
  `freminal/src/gui/terminal/widget.rs` (cursor-only and full paths, the tail region),
  `freminal/src/gui/terminal/frame_dirty.rs` (change detection, fold mapping, blink),
  `cursor_appearance.rs` (R103.5), the headless and pixel harnesses, and tests.
- **What:** each extra drawn with its shape (29 resolved live, R103.7), the cursor colour
  (`40`, or the main cursor's when unset), blink and appearance shared with the main
  cursor; damage per the design.
- **Tests:** vertex counts and positions per shape; hollow and hidden in an inactive pane;
  blink phase off hides solid blinking extras; folded rows drop their extras; a cursor-only
  change damages only the old and new runs; recording-harness byte counts for an
  extras-only change are bounded.
- **Benchmark:** the render rows `freminal-bench-table` names (cursor-only frame and full
  frame), before and after, with zero and with many extras.

**Done (2026-12-18).** Extras ride in the cursor tail of `deco_verts` after the main cursor
(both builders agree; zero extras is byte-identical). `frame_dirty/extra_cursors.rs` maps
runs through the fold/row map (unmapped rows dropped), applies the row's DECDWL scale, and
owns the baseline (`Arc` identity, follow-main appearance, one rect per drawn run) and the
BOUNDABLE-NOW damage; no new `Full` trigger. `ExtraCursorAppearances` resolves each shape
from the main cursor's inputs minus its visibility: DECTCEM **and the echo-off hide** count
as main-cursor visibility (map row 22), so neither hides the extras. The blink wake in
`app_impl.rs` also fires for blinking extras while the main cursor is hidden (found in
review, fixed here). `Special` draws in the main cursor's colour until 103.6. New bench
group `instanced_bg_extras`; comparisons unconfirmed under load (103.C1). Code landed in
`20625387`; this note follows it.

### 103.6 — Text under the extras

- **Scope:** `freminal/src/gui/renderer/vertex.rs` (`build_foreground_instances`,
  `FgRenderOptions`), the colour plumbing from 103.4, and tests.
- **What:** `30` recolours text under extras; `40` special draws a block extra in reverse
  video and ignores `30` (a beam or underline extra takes the cell's effective foreground
  as its colour and leaves the text alone, the spec's "cursor color becomes the foreground
  color of the cell"); `30` special with a non-special `40` sets the cell foreground to
  its background; unset uses exactly the main cursor's colours.
- **Tests:** each of the four cases per spec, on the pixel harness where it runs (Linux,
  `gl-pixel` shell) and as instance-colour assertions elsewhere. Added by 103.1b: with the
  pair unset, an extra on a cell whose colours differ from the main cursor's cell uses the
  main cursor's colours, not its own cell's. Added by 103.1b (kitty 0.49.2 changelog, rows 30-31): `40`
  as `2:0:0:1` or `5:1` is an ordinary colour, never special; a special block extra on a
  faint cell uses the dimmed foreground as its quad colour and draws the text in the cell's
  background colour undimmed; `30` special text over an ordinary extra is likewise
  undimmed.
- **Benchmark:** the foreground-pass row, before and after.

**Done (2026-12-18).** The colour table lives in one function,
`renderer/extra_cursor_look.rs::extra_cursor_cell_look`, shared by the frame builder and
the pixel harness. `40` special: quad = the cell's effective (faint-dimmed) foreground; a
solid block also draws its text in the cell's background, undimmed, and ignores `30`.
Ordinary `40`: `30` applies under a **solid block only** (freminal choice: a text colour
only makes sense where the cursor covers the glyph; the spec is silent per shape), `30`
special being the undimmed cell background; unset changes no text. An extra's text
override wins over the selection foreground (the opaque block hides the selection
background). A change in the text-override set takes the bounded path over the old and
new rows, never `Full`; with no overrides the cursor-only path is unchanged and the fg
instances byte-identical. Four `gl-pixel` readback tests cover the spec's cases. Bench
`instanced_fg/build_fg_instances` after: 0.77 ms (80x24), 0.92 ms (200x50); with many
overrides 0.77 / 0.96 ms. The baseline was taken under load (103.C1).

### 103.7 — `CSI 22 J` clears the extras (after Task 141 merges)

- **Scope:** `terminal_handler/edit_ops.rs` (the variant 141.4 adds), and a test.
- **What:** rebase onto `main` once Task 141 has merged, then hook the clear.
- **Tests:** ED 22 clears the extras on both screens.

**Done (2026-12-18).** After Task 141 merged (#656) and the branch was rebased onto `main`,
`handle_erase_in_display`'s `ScreenToScrollback` arm calls `clear_multi_cursor_cells()` after
either screen's erase (the alternate screen runs a plain ED 2). Integration test
`ed22_removes_the_extras_on_both_screens`, and ED 22 joined the colours-kept loop. The
sequence entries (`csi-multiple-cursors`, `csi-move-to-scrollback`), the user page, the
changelog fragment and the reference doc (behaviour, current state, roadmap row "Filled in;
conformant", a "Last updated" entry; the old "ED 22 does not clear them yet" difference is
gone) now include ED 22. Rebase review: the dispatch and matrix merges (56 routed keys),
`reset.rs` using 141's `clear_stacks` in place of this task's identical
`clear_screen_stacks`, and `edit_ops.rs` were checked and are correct. `cargo xtask check-docs`
caught a module doc in `renderer/extra_cursor_look.rs` linking to a `pub(crate)` item; the
link is now plain code text.

### 103.8 — Documentation

- **Scope:** `docs/vt/sequences/csi/csi-multiple-cursors.toml` (status, notes), the
  `csi-decscusr` notes if shape 29 is mentioned, `docs/kitty-protocols.md`,
  `Documents/KITTY_PROTOCOL_REFERENCE.md`, a `changelog.d/` fragment, `cargo xtask vt check`,
  `cargo xtask lint-markdown`.

**Done (2026-12-18).** Sequence entry `done` with the gap removed; `csi-decscusr` notes shape
29; `docs/kitty-protocols.md` has a "Multiple cursors" section; the reference doc's section
lists seven differences from kitty; fragment `changelog.d/kitty-multiple-cursors.toml`.
COVERAGE/GAPS regenerated. ED 22 is described as not yet clearing: 103.7 updates the entry,
the user page, the reference doc and the fragment when it hooks ED 22.

### 103.9 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `103.CN` entry.

**Done (2026-12-18), for 103.2-103.8 and 103.C1; 103.7 is reviewed when it lands.** Findings
and dispositions, all fixed in the commit carrying this note:

- R1 (blocking): the cursor-only damage unioned every extra and both main quads into one
  box. Now a `Region` of one rect per main quad and per old/new run, and only when the
  drawn extras changed (`ExtraQuads::changed_since`); an unchanged far extra no longer
  widens a blink.
- R2: the `100` reply had no size cap. `MAX_MULTI_CURSOR_REPLY_BYTES` (64 KiB): built group
  by group and cut at a group boundary, still one well-formed reply so FIFO holds (differs
  from kitty, which has no cap; recorded in the reference doc).
- R3: extras past the visible half of a DECDWL/DECDHL row were drawn outside the pane. Runs
  and text overrides are clipped to `term_width / 2`.
- R4: a parser test comment misdescribed the spec example. Corrected.
- R5: the reference doc placed the DECCOLM hook in `scroll_ops.rs`. Corrected to `mod.rs`.
- R6: 103.3 moved the pointer-shape and kitty-keyboard stack clears in `reset.rs` into
  `clear_screen_stacks` to keep `reset()` under the line limit; behaviour-neutral, noted
  here.
- R7: `fill_rect`'s unchecked subtraction is now `saturating_sub` with a `debug_assert!`.

### 103.C1 — Confirm the snapshot and render benchmarks on a quiet machine

- **Surface:** 103.4 and 103.5 (103.6 if it hits the same condition). 103.5's baseline is
  `before_103_5` (`render_loop_bench`, cursor-only and full-frame rows). The baseline
  `before_103_4` (`bench_build_snapshot`, `freminal-terminal-emulator/benches/buffer_benches.rs`)
  was captured on the clean tree, but the after-run was taken at load average ~100 and its
  deltas contradict each other (-58 % to +326 %), so the 15 % gate is unchecked.
- **Impact:** an undetected `build_snapshot` regression on every frame.
- **Fix:** re-run `bench_build_snapshot` and `bench_flood_pipeline` against the baseline (or
  rebuild the baseline at `b9e0ae79` in a scratch tree) once PSI `some avg10` is under 2;
  interleave passes per `performance-benchmarks`; record the numbers here.
- **Verification:** every row within 15 %, or the regression explained and fixed.
- **Scheduling:** this task, before 103.9.

**Done (2026-12-18).** Base `b9e0ae79` (a `git archive` copy) against the branch head after
103.6, two interleaved passes, then three interleaved passes of the two rows near the gate,
PSI `some avg10` under 1.3 for the confirming runs. Every `bench_build_snapshot*`,
`instanced_bg`, `instanced_fg` and `damage_decision` row was within 15 % except two that
were confirmed close to it: `damage_decision/cursor_only_steady_glide` 13.85 -> 15.85 ns
(+14.4 %) and `build_snapshot_80x24_clean` 108 -> 123 ns (+14 %). Both were fixed in the
same commit as this note: `cursor_only_damage` again holds the original no-extras body
(the extras variant delegates to it), now 13.8 ns; the extras snapshot cache compares in
place on a hit instead of building a key that clones the colour `Arc`, now 114.6 ns
(+6 %). Others (min of passes, base -> head): `build_bg_instances` 80x24 53.2 -> 55.7 ns,
200x50 91.1 -> 98.7 ns; `build_fg_instances` 80x24 0.751 -> 0.783 ms, 200x50 0.884 ->
0.935 ms; `evaluate_dirty_steady_frame` 60.6 -> 63.7 ns; `build_snapshot_80x24_dirty`
12.80 -> 13.05 µs.

---

## Task 133 — Shared Consent Prompt (stub, v0.13.3)

**Goal.** One consent-overlay component, used by file transfer (102), clipboard (146) and
drag and drop (105). Without it, each of those would build its own modal.

**Audit findings.**

- Three separate modal guards exist (`paste_guard.rs`, `close_guard.rs`,
  `broadcast_guard.rs`), each with its own `ui_overlay_open` registration.
- The dialogs are per window, but a consent request can come from a background tab or
  another window.
- Registration must cover both `ui_overlay_open` (`app_impl.rs:~2275-2281`) **and**
  `sample_dismissible_presence` / `chrome_damage::DismissiblePresence`
  (`app_impl.rs:~4325-4337`).

**Scope sketch.**

- A queue of typed consent requests, captured with (tab_id, pane_id) in the same way as
  `PasteTarget`.
- One overlay that follows `freminal-modal-input-suppression`.
- The decision travels back over a typed `InputEvent`, so the PTY-side state machine stays
  authoritative.
- Toast categories follow `freminal-toast-options`.

**Activated on 2026-12-17.** Branch `task-133/consent-prompt`, one PR against `main`. Recon
(2026-12-17): the three guards share one shape (`struct XDialog { Option<State> }`, `open`,
`is_open`, `show(ctx) -> Outcome`, applied by the caller in `app_impl.rs`), are per window
(`PerWindowState`), and each adds a line to `ui_overlay_open` and a bool to
`chrome_damage::DismissiblePresence`. PTY-originated requests already reach the owning
window's drain with `(WindowId, PaneId)` (`frame_drain::drain_window_manipulation_commands`,
the `Osc99Origin` pattern); `TabId` alone is not unique across windows.

**Rulings (maintainer, 2026-12-17).**

- **R133.1 — The component is built and the three existing guards move onto it**: paste
  (`paste_guard.rs`), close (`close_guard.rs`) and broadcast (`broadcast_guard.rs`). Their
  user-visible behaviour, keys and toasts stay exactly as they are.
- **R133.2 — A request from a background tab or an unfocused window prompts at once** in
  the owning window, over whatever tab is active. The prompt names the tab and pane it is
  for; an unfocused window requests OS attention. One prompt at a time, the rest queued
  FIFO. When a pane closes, its pending requests are dropped and answered as denied.
- **R133.3 (maintainer, 2026-12-18) — A close prompt jumps the queue.** When a close prompt
  is opened it goes to the head of the queue and is shown at once; the prompt it displaces
  waits behind it and keeps its state, including the paste editor's text. `ForceClose` acts
  only on a close prompt that is currently shown; it never confirms a queued one.
- **R133.4 (maintainer, 2026-12-18) — Three-valued decision.** `Allowed`,
  `AllowedForSession`, `Denied`. The request says whether a session choice may be offered;
  the "allow for this session" button appears only then. The prompt only reports the choice;
  the protocol tasks (146, 102) own any allow-list.
- **R133.5 (maintainer, 2026-12-18) — Withdrawal.** The terminal side can withdraw a queued
  or shown prompt by `ConsentId`, through a typed withdraw message on the same PTY-to-GUI
  path (admitted by the budget like the request). Withdrawing removes the prompt without
  answering it and shows no toast. A decision for an id the emulator is not waiting for is
  ignored and logged.
- **R133.6 (maintainer, 2026-12-18) — No drag-and-drop value.** `ConsentProtocol` carries
  file transfer and clipboard only; the drag-and-drop spec requires no prompt. Task 105 adds
  a value if it ever needs one.

**Design (orchestrator, within the rulings).**

- A `gui/consent/` module: the queue, the one overlay shell (centred `egui::Window`, keys,
  focus, button order), and a typed request enum whose variants are the three guards plus
  protocol consent. Each variant supplies its body and its key policy (Escape always
  cancels; the confirm chord is the variant's: Ctrl+Enter for paste and close, Enter for
  broadcast). `freminal-modal-input-suppression` applies once, to the shell, including the
  paste editor's `TextEdit`.
- One registration: a single `ui_overlay_open` term and a single `DismissiblePresence`
  field replace the three guard terms and bools (and the duplicated expression in the
  `chrome_damage.rs` doc comment).
- Protocol consent wire, so Tasks 102 and 146 only fill in their request:
  - PTY → GUI: a new `WindowManipulation` variant carrying a `ConsentId` and a typed
    `ConsentProtocol` (file transfer and kitty clipboard, R133.6) plus whether a session
    choice may be offered (R133.4), and a second variant withdrawing a `ConsentId`
    (R133.5). Both are admitted by `WindowCommandBudget` (counted in `payload_bytes` and
    `is_mutating_window_op`), drained into new `WindowManipulationEvents` fields; a request
    is queued in the owning window with its `(TabId, PaneId)`, a withdrawal removes it.
  - GUI → PTY: a typed `InputEvent` decision (`Allowed` / `AllowedForSession` / `Denied`)
    keyed by `ConsentId`, sent on the pane's channel; a closed pane means no send (R133.2),
    a withdrawn prompt sends nothing. The PTY consumer routes it to the emulator, which
    ignores an id it is not waiting for (logged).
  - Nothing in the emulator emits a request until Task 102 does; the wire is public and
    tested end to end through `test_support` (`feed_window_commands`,
    `gui_with_windows`). Prompt text per `ConsentProtocol` is GUI-side.
- Windows that get no frames (`drain_window_commands_without_frame`, Task 157): requests
  stay queued and the window requests attention; nothing is answered until shown.

### 133.1 — The component

- **Scope:** `freminal/src/gui/consent/` (new), `freminal/src/gui/window.rs`
  (`PerWindowState` field), `freminal/src/gui/app_impl.rs` (`ui_overlay_open`,
  `sample_dismissible_presence`, applying outcomes), `freminal/src/gui/chrome_damage.rs`
  (`DismissiblePresence`, its doc comment and table test), and tests.
- **What:** the queue, the shell, the registration, with no variant migrated yet if that
  passes `-D warnings`; otherwise land with 133.2.
- **Tests:** FIFO order; one shown at a time; outcome per key and button (button wins in the
  same frame, as today); presence transitions in the table test.
- **Done (2026-12-17), with 133.2.** `gui/consent/`: `ConsentQueue` (FIFO, head-only shell,
  ids never reused), `ConsentRequest` / `ConsentOutcome`, the pure key/button `resolve`. A
  guard kind is single-slot: reopening it replaces its entry in place under a new id, as the
  old dialogs' `open` overwrote. `DismissiblePresence::consent_prompt` holds the shown id, so
  a successor replacing a resolved prompt in one frame is a transition. Button clicks are
  covered through `resolve` only (no stable widget handle headless).

### 133.2 — Broadcast guard onto the component

- **Scope:** `broadcast_guard.rs` (removed or reduced to its variant), `actions.rs`
  (`ToggleBroadcastInput`), `app_impl.rs`, tests.
- **Tests:** the existing broadcast tests, moved; Enter confirms, Escape cancels; the tab is
  found by `TabId` as today.
- **Done (2026-12-17), with 133.1.** `broadcast_guard.rs` removed; `consent/broadcast.rs`
  holds the prompt (texts unchanged), `consent/outcome.rs` applies it. Headless egui tests
  for Enter and Escape; the outcome test finds the tab by `TabId` with another tab active.

### 133.3 — Close guard onto the component

- **Scope:** `close_guard.rs`, `actions.rs` (`guarded_close_*`, `guard_window_close`),
  `app_impl.rs` (`pending_force_close`, the `ForceClose` key action,
  `force_close_windows`), tests.
- **Tests:** the existing close-guard tests (`close_guard.rs` window-level tests), moved;
  every `CloseScope`; the `ForceClose` key path.
- **Done (2026-12-18).** `close_guard.rs` keeps detection and the guarded entry points;
  `consent/close.rs` holds the prompt (texts, hint footer and `Ctrl+Enter` unchanged),
  `consent/outcome.rs` applies each scope. `ForceClose` takes the close prompt wherever it
  stands in the queue. The settings-discard teardown is split so everything but the
  handle-bound half is tested headless (see 133.C1).
- **133.C1 — Settings-discard teardown has no test.** *Surface:*
  `consent/outcome.rs` `finish_settings_discard` (ending the settings session and closing the
  Settings OS window), moved verbatim from `app_impl.rs`, where it was also untested. *Impact:*
  a regression in that teardown would not be caught. *Fix:* drive it through a
  `WindowHandle` test seam, if one can be built without widening windowing's API.
  *Verification:* a test that a confirmed `WindowUnsavedSettings` close ends the session and
  closes the Settings window. *Scheduling:* assessed in 133.7's review; if no seam exists
  without a windowing API change, it moves to `FUTURE_PLANS.md` with that reason.
  **Assessed in 133.7 (2026-12-18):** no seam exists without a windowing API change
  (`WindowHandle` borrows a winit `EventLoopProxy`); moved to `FUTURE_PLANS.md` B.23.

### 133.4 — Paste guard onto the component

- **Scope:** `paste_guard.rs`, `actions.rs` (`guarded_paste_text`, `take_pending_paste`,
  `send_paste_to_target`), `settings_dispatch.rs` (the sample paste), `app_impl.rs`, tests.
- **Tests:** the existing paste-guard tests, moved; edit mode keeps focus; queued pastes
  wait behind the prompt; Cancel raises the `PasteBlocked` toast.
- **Done (2026-12-18).** `paste_guard.rs` keeps the analyser; `consent/paste.rs` holds the
  prompt (texts, widths, gaps, the non-resolving "Edit and Paste" button and `Cmd/Ctrl+Enter`
  unchanged; the edit flag is now `PasteEditMode`). Only a queued paste prompt holds back
  pending pastes, as only the paste dialog did before. The "Edit and Paste" click is covered
  through `start_editing` (no widget handle headless).
- **133.C2 — FIFO changes two close-guard behaviours (needs a maintainer ruling).**
  *Surface:* `consent/mod.rs` (`open_in_slot`, `take_close`), `consent/outcome.rs`
  (`forced_close_outcome`). *Impact:* (1) a window close vetoed while a paste or broadcast
  prompt is on screen queues behind it, so the close click shows nothing new until that
  prompt is answered (before, the close dialog appeared at once beside it); (2) the
  `ForceClose` key confirms a queued close prompt the user cannot see yet (before, the
  dialog was always visible). R133.1 (behaviour exactly as before) and R133.2 (one prompt
  at a time, FIFO) conflict here. *Options:* a close prompt jumps to the head of the queue,
  and `ForceClose` acts only on a shown close prompt; or record both as accepted changes under
  R133.1. *Verification:* queue-order and `ForceClose` tests for whichever is chosen.
  *Scheduling:* fixed with 133.5, after the ruling. **Resolved by R133.3 (2026-12-18):** a
  close prompt is opened at the head of the queue and the prompt it displaces keeps its
  state; `ForceClose` confirms only a shown close prompt. Implemented ahead of 133.5.
- **133.C3 — Stale reference to `broadcast_guard.rs`.** *Surface:*
  `Documents/DECOUPLING_FRAMEWORK.md` (~line 459) names the removed file. *Impact:* a reader
  is sent to a file that no longer exists. *Fix:* point it at `gui/consent/`. *Verification:*
  `rg broadcast_guard Documents/` finds only plan history. *Scheduling:* 133.6.

### 133.5 — Protocol consent wire

- **Scope:** `freminal-common/src/buffer_states/window_manipulation.rs` (variant and
  types), `freminal-terminal-emulator/src/io/mod.rs` (`InputEvent` variant),
  `freminal-terminal-emulator/src/io/pty.rs` (budget class), `gui/rendering.rs`
  (`payload_bytes`, `is_mutating_window_op`, the drain arm), `gui/frame_drain.rs`
  (`WindowManipulationEvents`), `gui/pty.rs` (consumer routing and
  `input_event_needs_repaint`), the emulator entry point that receives a decision, the
  `consent/` prompt body per protocol, and tests.
- **What:** the design's wire, R133.2 (names, attention, pane-closed denial), R133.4
  (session choice), R133.5 (withdrawal) and R133.6 (two protocols).
- **Tests:** a request from a background tab prompts in the owning window naming that tab
  and pane; from a second window prompts there; an unfocused window requests attention;
  the decision reaches only the requesting pane's channel; closing the pane drops its
  queued requests; budget rejection over the cap; an unknown id is ignored; the session
  button appears only when the request allows it and sends `AllowedForSession`; a withdrawal
  removes a queued or shown prompt and sends nothing, with no toast; request caps hold.
- **Done (2026-12-18).** Types in `window_manipulation.rs` (`ConsentId`, `ConsentProtocol`,
  `ClaimedText` with its caps, `SessionChoice`, `ConsentDecision`), the `RequestConsent` /
  `WithdrawConsent` variants (Report class), `InputEvent::Consent` and the emulator's
  awaited-id set (`await_consent`, for Tasks 102 and 146 to fill). GUI side in
  `consent/protocol.rs` and `consent/wire.rs`; a request dropped by the budget is answered
  `Denied` on the PTY thread. The frame path's queueing shares the drain the frameless tests
  drive; button clicks are covered through `resolve`.
- **133.C4 — A withdrawal dropped by the budget leaves a stale prompt.** *Surface:*
  `gui/pty.rs` admission of `WithdrawConsent` (R133.5 puts it under the Report cap).
  *Impact:* with the Report cap full, a withdrawal is dropped, the prompt stays, and the
  user's later answer is ignored by the emulator (logged); nothing unsafe is allowed.
  *Fix:* the emitting task re-sends the withdrawal when the budget frees, or withdrawals
  bypass the count (needs a ruling against R133.5). *Verification:* a test that a withdrawal
  dropped at the cap still removes the prompt. *Scheduling:* Task 102, the first task that
  emits requests and withdrawals.
- **Recon corrections (2026-12-17).** `WindowCommandBudget`, `payload_bytes` and the
  Report/Viewport classifier in `post_event` live in `freminal/src/gui/pty.rs`, not in
  `freminal-terminal-emulator/src/io/pty.rs`; a consent request is reply-producing, so it
  is classed `Report`. `payload_bytes` has a `_ => 0` wildcard, so the new variant must be
  added to it explicitly. A closed pane's PTY consumer exits with its input channel, so
  "answered as denied" on pane close means the emulator that asked no longer exists; the
  GUI side drops the queued prompt (liveness through the request's `Weak` reply sender, as
  `prune_osc99_dead_panes` does) and sends nothing.
- **Consumer spec requirements (kitty `master` docs, checked 2026-12-17).** Every consent
  or permission rule in the three consumer specs, and how the wire covers it:

  - **FT1.** File transfer: every send and receive session is approved by the user before
    data moves; refusal is `status=EPERM:User refused the transfer`. *Coverage:* One request
    per session; `Allowed` / `Denied` maps to `OK` / `EPERM`. The emulator writes the reply.
  - **FT2.** Send sessions: the prompt opens on `action=send` before any `file` command, so
    no file names exist yet. *Coverage:* The file-transfer request carries a direction; a
    send request carries no names, and the prompt says so ("wants to send files to this
    computer").
  - **FT3.** Receive sessions: the client lists the requested paths before waiting for `OK`.
    *Coverage:* A receive request carries the requested paths, capped in count and bytes
    (named caps, counted in `payload_bytes`), so the prompt can show what will be read.
  - **FT4.** Bypass: a pre-shared password (`pw=`, hashed with the session id) skips the
    prompt; kitty fixed a bypass that worked with no password configured. *Coverage:*
    PTY-side only: the emulator checks the configured password before emitting a request and
    emits none on a match. No password configured means no bypass (Task 102 owns the
    option). Nothing crosses the wire.
  - **FT5.** A client may `cancel` a session at any time, and the terminal drops a session
    that sends commands before `OK`, both possibly while the prompt is up. *Coverage:* The
    emulator withdraws the request by `ConsentId` (R133.5); the prompt goes without an
    answer or a toast.
  - **FT6.** `quiet=1` / `quiet=2` suppress the permission acknowledgement. *Coverage:*
    PTY-side only (reply framing).
  - **CB1.** Clipboard: terminals should ask before a read; denial is `status=EPERM`. A read
    of only the MIME list (payload `.`) is allowed without a prompt. *Coverage:* One request
    per read, with its location (clipboard or primary). The MIME-list exemption is decided
    PTY-side; no request is emitted.
  - **CB2.** Writes may also be refused by "the system or the user" (`EPERM`); a write
    prompt is permitted, not required. *Coverage:* The clipboard request carries the
    operation (read or write), so Task 146 can prompt for writes if its policy says so.
  - **CB3.** `pw` plus `name`: the terminal may offer to allow all future requests with that
    password on the same tty; `pw` without `name` counts as no password. *Coverage:* The
    request says a session choice may be offered (only when a name came with the password),
    and only then does the prompt show "allow for this session"; the decision is
    `AllowedForSession` (R133.4). The password never crosses the wire: the emulator (Task
    146) keeps the per-pane allow-list. The `name` is untrusted: capped, sanitised, shown as the
    program's claim.
  - **CB4.** A new `type=write` while a previous write waits for permission silently
    replaces it; no response for the discarded one. *Coverage:* Emulator-side, the old id is
    forgotten, so its decision is ignored. The stale prompt is withdrawn as in FT5.
  - **CB5.** Paste events (mode 5522, a tentative ancillary spec) hand out a one-time
    password; a read with it needs no prompt. *Coverage:* PTY-side only; no request is
    emitted.
  - **DD1.** Drag and drop: the spec has no user consent prompt. Its safety rules (`EPERM`
    for data requested before a drop, or for a drag dropped back into its own window,
    `EMFILE` past a request cap) are protocol logic, not consent. *Coverage:* Nothing in the
    spec needs the wire, so `ConsentProtocol` has no drag-and-drop value (R133.6); Task 105
    adds one if freminal policy ever wants a prompt.

  The three decisions raised on 2026-12-17 were ruled as R133.4 (three-valued decision),
  R133.5 (withdrawal) and R133.6 (no drag-and-drop value).
- **Protocol prompt keys and naming (orchestrator, 2026-12-18).** A protocol prompt can
  appear at once while the user is typing (R133.2), so plain `Enter` never allows: `Escape`
  denies, `Ctrl+Enter` allows (the close guard's deliberate chord), and "allow for this
  session" is a button only. Buttons: Deny, Allow, then Allow for this session when offered.
  The prompt names the tab by its display name and the pane by its title, or by its position
  in the tab when it has none. Prompt ids stay window-local; a protocol entry also carries
  the requesting pane and its `ConsentId`, and a withdrawal matches both, since
  `ConsentId`s are allocated per emulator.
- **Request contents (orchestrator, from the notes above).** File transfer: a direction;
  a receive request carries the requested paths, capped in count and in bytes by named
  constants, with the overflow counted rather than carried; a send request carries none.
  Clipboard: the operation (read or write), the location (clipboard or primary) and an
  optional program-supplied name, capped and stripped of control characters when the request
  is built. Both carry whether a session choice may be offered. All untrusted text is shown
  as the program's claim.

### 133.6 — Documentation

- **Scope:** `Documents/DESIGN_DECISIONS.md` (a "Shared Consent Prompt" entry: one shell,
  the wire, R133.2), `.opencode/skills/freminal-modal-input-suppression/SKILL.md` if it
  names the three guards as the registration examples, and `cargo xtask lint-markdown`.
- **Changelog:** none if behaviour is unchanged (`no-changelog` label); a fragment if the
  review finds a visible difference that is kept.
- **Done (2026-12-18).** `DESIGN_DECISIONS.md` "Shared Consent Prompt (Task 133)"; the
  modal-input skill names the single `win.consent` registration; 133.C3 fixed in
  `DECOUPLING_FRAMEWORK.md`. Fragment `changelog.d/one-confirmation-at-a-time.toml`: prompts
  now show one at a time and a close confirmation comes to the front (R133.2, R133.3).

### 133.7 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `133.CN` entry.

- **Done (2026-12-18).** First pass (133.1–133.4): R1/R2 became 133.C2 (ruled R133.3), R3–R7
  fixed. Final pass over the branch: R1 protocol prompts ignore key repeat and start disarmed
  (Allow disabled, `Ctrl+Enter` ignored) until shown for 0.5 s with Enter and Escape released
  (`consent/arming.rs`; Escape and Deny always work); R2 at most eight queued protocol prompts
  per pane, more answered `Denied`; R3 the heading names tab and pane by position, program-set
  titles go on a separate "not checked" line, and `ClaimedText` strips bidi, zero-width and
  BOM characters; R4 doc comments; R5 two tests made able to fail (`refuse_dropped_command`
  extracted); R6 consent types moved to `freminal-common/src/buffer_states/consent.rs`.
  133.C1 moved to `FUTURE_PLANS.md` B.23.

### 133.8 — PR #654 review fixes

- **Done (2026-12-18).** Three CodeRabbit findings, all confirmed against the code and fixed:
  (1) confirm chords now read the modifiers carried by the `Enter` key event, not the
  frame-end modifier state, so `Enter` then `Ctrl` in one frame no longer confirms (the old
  close and paste guards had the same flaw); (2) a prompt cannot be answered on the frame it
  is first drawn as the head, so a prompt revealed by `ForceClose`, by a close jumping ahead,
  by a resolution or by arriving never takes that frame's keys (`take_shown_close` also
  requires the close prompt to have been drawn); (3) protocol prompts keep the pane's
  identity and resolve tab and pane positions and titles at draw time, dropping a prompt
  unanswered when no tab holds its pane (a closed pane's prompt is already dropped earlier in
  the frame through its `Weak` reply path). Regression tests for each.

## Task 104 — Kitty Text Sizing (OSC 66) (stub, v0.13.3; previous breakdown superseded)

**Goal.** Implement `OSC 66 ; metadata ; text ST`.

- Integer scale: `s=1..7` occupies `s*w × s` cells.
- Explicit width: `w=0..7`.
- Fractional scale: `n/d`, aligned by `v` (top/bottom/centre) and `h` (left/right/centre).
- Payload: escape-safe UTF-8, at most 4096 bytes.
- Rules: 4 overwrite rules, the wrap/discard rules (DECAWM on and off), and erasure rules
  for 7 editing controls (ICH, DCH, ECH, ED incl. 22, EL, IL, DL), plus IRM.
- The block should draw as a large cursor.

**Corrections to the previous breakdown.**

- **There is no Contour OSC 66.** Contour's colour-scheme notification is `CSI ? 996 n` /
  `CSI ? 997 ; Ps n` / `?2031`. The freminal `OscTarget::ColorSchemeNotification` (commit
  `9c053f4b`) is an unsupported attribution and a warn-logging no-op.
  - **Decision:** delete the variant and map OSC 66 solely to text sizing. Do not sniff the
    metadata shape. Keep a regression test that the legacy `66;dark` produces no cells. The
    old 104.1 audit subtask is therefore discharged by this activation.
- **Detection needs no terminal reply.** The client measures cursor movement with CPR, so
  there is no handshake subtask. A width-only stage would pass the `w=2` probe and fail the
  `s=2` probe, which is truthful.
- **Width and segmentation are Task 134**, a separate gate. Width cannot be a pure function
  of a string: explicit `w` wins over VS15/VS16, and SARA AM depends on the previous cell.
- **The renderer change is smaller than claimed.** Instance geometry is already `f32`. There
  is a per-row scaling precedent (`x_scale`, `RowGlyphParams` for DECDWL/DECDHL).
  `GlyphKey` already carries `size_px`.
  - The real cost is the **model**: multi-row blocks in the shaping run model, and snapshot
    transport, since continuation cells are skipped from `visible_chars` and `TChar` caps at
    16 bytes.

**Dependencies to add.**

- Task 125 (stable row numbers);
- Task 124 (damage: a block mutation is multi-row and must bump every covered row's epoch);
- Task 136 (cell side-slot precedent);
- Task 103 (shared cursor geometry for the large cursor).

**Corrected staging.**

1. Parse and route (with the doc fix).
2. Cell model.
3. Width-only milestone (`w≠0, s=1`): a ship gate.
4. Multi-row blocks and editing rules.
5. Snapshot plus damage.
6. Renderer, with mandatory benchmarks.
7. Docs.

**Absorbs 134.C28 (scheduled 2026-12-06).** Tall stacked combining marks are clipped at the
cell's vertical extent (Task 134 draws every code point of a cluster but keeps glyphs inside
the cell). Decide how far a glyph may draw outside its cell, and how that interacts with the
rows above (damage, clearing, draw order), together with this task's per-cell vertical
sizing.

**Open questions (the spec is silent; do not guess).**

- Block behaviour under scrolling, DECSTBM, DECLRMM, backspace, alternate-screen switch,
  RIS, and resize/reflow.
- DECDWL/DECDHL interplay.
- The over-4096-byte payload policy.
- REP exclusion (kitty does not update `last_graphic_char`).

**Re-audit additions (2026-12-18, kitty 0.51.1).**

- Follow the released 0.51.1 text. Master (unreleased 1.0) changes the IL/DL rule for
  multi-line characters partly scrolled off the bottom and adds partial-draw keys
  (`x`/`y`/`c`/`r`), spacing-mark widening and fractional-scale fill; record any divergence
  as a decision, and take the 1.0 additions only once released (Task 191).
- freminal's Unicode 17 tables match the release; master's Unicode 18 move is a watch item
  under `freminal-unicode-tables`, not to be taken ahead of kitty's release.

## Task 102 — Kitty File Transfer (OSC 5113) (stub, v0.13.3; previous breakdown superseded)

**Goal.** Implement the full file-transfer protocol in both directions:

- files, directories (recursive), symlinks and hard links;
- `zip=zlib`;
- rsync deltas (`tt=rsync`) in both directions;
- `q=` quiet levels, `cancel`, `pw=` bypass;
- a mandatory consent prompt by default.

**Corrections to the previous breakdown.**

- **Wire keys are the short names:** `ac`, `zip`, `ft`, `tt`, `id`, `fid`, `pw`, `q`, `mod`,
  `prm`, `sz`, `n`, `st`, `pr`, `d`. Not `quiet=` / `compression=` / `bypass=`.
- **The terminal's own base64 replies must be unpadded**, because the stock kitten uses Go
  `RawStdEncoding`.
- **Integer sentinels.** Kitty uses `-1` for unset mtime, permissions and size.
- **There is no `finished` action.** The spec prose's `finished` is a typo for `finish`.
- **The send-direction consent prompt cannot show file names.** No metadata exists until the
  terminal replies `OK`. The receive direction can show paths, if they are buffered.
- **"Files-only v1" is dropped.** Directories and links are in the spec, and the goal is 1:1.
- **Security requirements derived from kitty's CVE fixes:**
  - `O_NOFOLLOW` on destination and signature opens;
  - unlink an existing symlink or multi-link destination before writing;
  - rsync only into plain regular files with `nlink == 1`;
  - a temp file beside the destination, then an atomic rename;
  - never allow bypass without a configured secret;
  - compare in constant time.
- **rsync wire details found only in kitty's `algorithm.c`:**
  - the `Hash` op is XXH128 over the whole output, as 16 canonical big-endian bytes;
  - the default block size is 6 KiB, or `round(sqrt(size))` when the size is known;
  - the weak hash is classic rsync `a + (b << 16)` mod 2^16;
  - the strong hash is XXH3-64, written little-endian.
- **Reference limits:**
  - 10-minute session idle expiry;
  - at most 10 concurrent sessions per direction;
  - commands without an id are ignored;
  - a duplicate `send` on an active id aborts it.
- **Replies use the handler path** (`write_osc_response`), not the GUI-side `pty_write_tx`
  idiom (Task 130).
- **Receive-direction data needs backpressure**, because the write channel is unbounded.
- **New dependencies are needed.**
  - XXH3: a direct `twox-hash` dependency with the `xxhash3_64`/`xxhash3_128` features.
  - SHA-256: no crate is present today.
  - A constant-time comparison crate (e.g. `subtle`).
  - `flate2` is already a dependency.

  Each new dependency follows `rust-best-practices` dependency hygiene.

**Open questions.**

- Bypass scheme:
  - `sha256:` only (spec-compliant, but the stock kitten never sends it);
  - or also kitty's `kitty-1` scheme (ECDH + AES-256-GCM, published via
    `KITTY_PUBLIC_KEY`).
- I/O thread model: a worker per session that emits structured replies for the handler to
  serialise.
- Whether RIS aborts in-flight transfers (kitty: no).

**Re-audit additions (2026-12-18, kitty 0.51.1).**

- `pw` is a `base64_string` on the wire.
- 0.51.1 security fix: a malicious remote must not write outside the destination through
  symlinks it sent earlier in the same session, in either direction. Treat as a
  requirement.

## Task 146 — Kitty Clipboard (OSC 5522) (stub, v0.13.3)

**Goal.** Implement OSC 5522:

- `type=read|write|wdata|walias`, `mime=`, `loc=primary`, `id=`, `pw=`/`name=`;
- strict padded base64;
- chunking at ≤4096 raw bytes;
- `DONE` and error statuses (`EINVAL`, `ENOSYS`, `EPERM`, `EBUSY`, `EFBIG` at ≥64 MB);
- listing (`.`) without a prompt;
- a permission prompt with session-scoped `pw`/`name` allow-lists.

**Audit findings.**

- Zero code exists.
- arboard 3.6 supports only text, image and HTML, with no arbitrary MIME types. Full 5522
  needs per-platform multi-MIME backends (X11/Wayland incl. primary, macOS, Windows). That is
  a dependency decision.

**Scope sketch.**

- The protocol and state machine (on Task 129).
- The multi-MIME backend.
- Consent via Task 133.
- OSC 52 hardening: selection honoured, empty-data clear, binary-safe, framed replies. The
  `p` selector now has a target: read and write PRIMARY through the freminal-owned
  clipboard's `SelectionKind::Primary` (Tasks 160 and 161); today every OSC 52 query and
  write uses CLIPBOARD.

**Gate.** The paste-events mode `?5522` (unsolicited MIME list on paste, taking precedence
over 2004) is **TENTATIVE**: its ancillary spec is third-party and was revised 2026-05 to
2026-08. Implementing it needs explicit maintainer sign-off at activation. Until then
DECRQM `?5522` correctly reports 0 (unsupported).

**Open questions.**

- Which clipboard backend crate(s) to use.
- The config surface under `[security]` (prompt/allow/deny).

**Re-audit additions (2026-12-18; unreleased kitty fixes, treated as requirements).**

- A write must not be lost if permission is granted before all its chunks have arrived.
- The program name shown in the permission prompt must not be program-controlled.

## Task 185 — Layout Picker (stub, v0.13.3)

**Goal.** A layout-picker modal that lists the saved layouts and loads the one chosen. The
`load_layout` action opens it; it has no default key, like the other layout actions.

**Background.** Added on 2026-12-14 when Task 184.4 was deferred: `KeyAction::LoadLayout` is
accepted in `[keybindings]`, but its dispatch does nothing, because the only way to load a
layout is the Layouts dropdown in the menu bar, and a key cannot open that.

**Scope sketch.**

- The modal follows `freminal-modal-input-suppression`.
- It lists the layouts the Layouts menu lists, and loading one goes through the same path.
- `load_layout` dispatches to it; `config_example.toml`'s "no effect" note is updated.
- Takes 184.C1 with it: the GUI receives its layouts directory instead of resolving it, so the
  tests stop touching the real one.

**Open questions.**

- What happens when the menu bar is hidden; decided at activation.

**Activated on 2026-12-17.** Branch `task-185/layout-picker`, one PR against `main`. Recon
(2026-12-17): the menu's load path is inline in the `show_layouts_menu` closure
(`menu.rs`), reading the `discovered_layouts` cache; the apply happens at
`app_impl.rs` after the window is reinserted (`pending_load_layout`, `apply_layout`,
`inject_layout_commands`); `KeyAction::LoadLayout`'s dispatch is a `trace!` no-op in
`actions.rs`, with a test asserting it requests no frame; `layout_library_dir()` is called
from five GUI sites and creates the directory as a side effect, which is how
`session.rs`'s tests reach the real one (184.C1).

**Rulings.**

- **R185.1 — A hidden menu bar changes nothing** (orchestrator, answering the stub's open
  question from recon): the picker is a floating overlay rendered in `update()`, like the
  Save Layout prompt, so it works whether or not the menu bar is shown.
- **R185.2 — The picker loads into the window that dispatched the action**, replacing its
  tabs exactly as the menu does (no confirmation, the same toasts).
- **R185.3 — The picker is a filterable list** in the `command_history` palette's pattern
  (single-line filter, Up/Down, Enter loads, Escape closes), centred in the window, its
  state on `PerWindowState`. It lists the `discovered_layouts` cache, as the menu does.

### 185.1 — Inject the layouts directory (184.C1)

- **Scope:** `freminal/src/gui/mod.rs` (`StartupState` gains the directory; `FreminalGui`
  keeps it), the five call sites (`mod.rs`, `actions.rs` SaveLayout, `session.rs` twice,
  `settings_dispatch.rs`), `freminal/src/main.rs` (resolves it once, as for the config
  files), `test_support.rs` (a temporary directory), and tests.
- **Tests:** the `session.rs` tests run against a temporary directory and the real one is
  never resolved under `cfg(test)` (assert through the injected path); save and discovery
  use the injected directory.
- **Done (2026-12-17).** `main` resolves the directory once; `FreminalGui::layout_library_dir`
  replaces every GUI call; `gui_with_layout_library` gives tests a temporary one. The
  `DeleteLayout` arm became `delete_layout` so its refresh is testable. Eight new tests.

### 185.2 — One load function

- **Scope:** `freminal/src/gui/menu.rs` (the closure), the new function's home
  (`layout_ops.rs` or where `freminal-module-cohesion` puts it), tests.
- **What:** extract "read, resolve, queue, toast" from the menu closure; the menu calls it.
- **Tests:** success queues the resolved layout and toasts; a bad file raises the error
  toast and queues nothing.
- **Done (2026-12-17).** `FreminalGui::queue_layout_load` in `layout_ops.rs` (where the
  layout apply already lives); the menu closure calls it. Two tests.

### 185.3 — The picker

- **Scope:** a new `freminal/src/gui/layout_picker.rs` (or as cohesion suggests),
  `window.rs` (state), `app_impl.rs` (render, `ui_overlay_open`,
  `sample_dismissible_presence`), `chrome_damage.rs` (`DismissiblePresence` field, doc
  comment, table test), `actions.rs` (`LoadLayout` in `apply_deferred_action`; the
  `follow_up` test now expects a frame), tests.
- **What:** R185.1–R185.3 under `freminal-modal-input-suppression`; an empty library shows
  a one-line hint naming the layouts directory. No new bool (`freminal-state-representation`).
- **Tests:** pure filter and selection logic; `LoadLayout` opens the picker in the
  dispatching window; choosing an entry goes through 185.2; Escape closes without loading;
  presence transitions.
- **Coordination:** Task 133 also changes `ui_overlay_open` and `DismissiblePresence`;
  whichever merges second rebases and resolves.
- **Done (2026-12-18).** `layout_picker.rs` holds `LayoutPicker` (an `Option` of its state,
  no bool) on `PerWindowState`; `LoadLayout` opens it and costs a frame; a choice goes
  through `queue_layout_load`. Registered in `ui_overlay_open` and `DismissiblePresence`.
  Twenty new tests, six of them headless egui frames.

### 185.4 — Documentation

- **Scope:** `config_example.toml` (replace the "no effect" note),
  `freminal-common/src/keybindings.rs` (the `LoadLayout` doc comment, exported by
  `site-data`), `docs/layouts.md`, a `changelog.d/` fragment, `cargo xtask site-data` still
  generating, `cargo xtask lint-markdown`.
- **Done (2026-12-18).** `load_layout` documented in `config_example.toml`, its doc comment
  and `docs/layouts.md` (example key `Ctrl+Alt+O`, free of defaults); `changelog.d/layout-picker.toml`.
  `site-data` generates (21 files); `lint-markdown` clean.

### 185.5 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `185.CN` entry.

- **Done (2026-12-18).** No blocking findings. Fixed: R1 (the picker is not drawn while
  another dialog is open), R2 (`modal_open` / `modal_other_than_layout_picker_open`, tested),
  R3 (a misplaced test doc line), R4 (a dead match arm), R5 (keys in press order, only
  unmodified presses taken, applied after the filter takes the frame's text), R6 (a headless
  row-click test, which also widened rows to the full list width). The one pre-existing gap
  it found is 185.C1.

A second `reviewer` pass over the fixes (R7–R11) found nothing blocking. Fixed: R7
(`deliver_pending_raw_keys`, tested through `ShowHarness` with the real `show()`), R8 (all
seven dialogs in the modal-predicate test), R9 (the picker also yields to an open menu
dropdown or tab-bar popup), R10 (the background-tab latch is documented), R11 (the test finds
the picker window by its title-derived id; the fixed id is gone).

### 185.6 — PR #653 review fixes

- **Done (2026-12-18).** Four review findings fixed. Whether another dialog covers the picker
  is sampled before any dialog draws (`PickerCover`), so the Escape that closes the Save
  Layout prompt or the tab rename editor no longer also closes the picker. The picker's
  full-present trigger is documented as boundable with work. Up/Down scroll the highlighted
  row into view. `layout_row` takes `LayoutRowSelection`, not a bool. Four new tests.

### 185.7 — Yield to search and the history palette

- **Done (2026-12-18).** PR #653 review, round 2. Edit → Find can open search under an open
  picker, and `load_layout` can open the picker while search is open, so the two text fields
  could fight for focus. `picker_cover` and the live re-check now also treat a search bar or
  command-history palette open on any pane of the active tab as covering the picker. No other
  self-focusing widget was missing. The doc comments state what the picker yields to. Six new
  tests, two with a split tab. The merge of Task 133's consent queue was reviewed: one
  `consent.is_open()` term replaces the three old dialogs in both predicates.

### Task 185 cleanup entries

- **185.C1 — Queued raw keys can reach the terminal on the frame a dialog closes.**
  - **Surfaced:** the 185.5 review (pre-existing; every dialog shares it).
  - **Impact:** the drain of `pending_raw_keys` in `app_impl.rs` is gated on
    `ui_overlay_open`, which is already false on the frame a dialog closes itself, while the
    terminal widget also holds input back for one trailing frame
    (`overlay_was_open_last_frame`). A keypad or media key queued on that frame reaches the PTY.
  - **Fix:** gate the drain on the same trailing suppression the widget uses.
  - **Verification:** a test that a raw key queued on the closing frame is dropped.
  - **Scheduling:** this task, after the 185.5 review fixes.
  - **Done (2026-12-18).** `show()` records its decision as `InputSuppression` on the pane's
    render cache, and the drain reads it (`raw_key_suppression`). The two bool latches became
    one `previous_live_suppression`. The latch tests now call the production method.

## Task 186 — Kitty Program Status Protocol (OSC 7501) (v0.13.3)

**Goal.** Implement the Program Status Protocol, revision 0.4 (2026-10-10), which kitty
supports from 0.51.0 and documents in its misc-protocol page ("Reporting the status of a
program"). Added and activated on 2026-12-18 from the kitty re-audit (maintainer: complete
kitty conformance). Branch `task-186/program-status`, one PR against `main`.

**Spec surface (summary; the spec is authoritative).**

- `OSC 7501 ; key=value(:key=value)* ST` reports; `OSC 7501 ; ? ST` queries. Keys
  `[a-z]+`, values `[A-Za-z0-9_.,+/=-]*`; whitespace stripped; malformed pairs skipped,
  unknown keys ignored, last duplicate wins.
- `state` is required (`idle`, `working`, `blocked`, `done`, `error`, `clear`); a missing
  or unknown state ignores the report. `kind` (`permission`/`question`/`auth`, with
  `blocked` only), `progress` (0–100, with `working`/`blocked`), `app`
  (`[A-Za-z0-9_.+-]{1,32}`, inherited from the nearest ancestor), `title` and `msg` (base64
  UTF-8, no C0/DEL/C1), `id` (`/`-separated segments, 32 each, 8 levels, 128 total; malformed
  ignores the report, no fallback to root).
- A report replaces its record wholly; a report breaking any limit or carrying bad base64
  or control characters is discarded whole, before any record is touched. Limits: 4096-byte
  sequence, 16-byte key, `msg` 2732 encoded / 2048 decoded, `title` 256 / 192, 256 records
  with least-recently-updated eviction.
- `clear` removes the addressed record and its descendants (all records with no `id`).
  `working` and `blocked` drop on process exit and on the next OSC 133 A; `done` and `error`
  survive both. RIS removes every record; DECSTR and alternate-screen switches do not.
- The query reply is `OSC 7501 ; ? ST` (optionally with `states=`/`kinds=` lists) and never
  echoes report content.

**Rulings (maintainer, 2026-12-18).**

- **R186.1 — Presentation is a tab badge plus a tooltip.** Each tab shows a badge for its
  active pane's most urgent record (working with progress when given, blocked, done,
  error), in the bell dot's slot. Hovering shows app, title and message, sanitised (bidi
  overrides and invisible formatting characters disarmed, never markup). `done` and `error`
  stop showing when the user switches to the tab or types in that pane. No desktop
  notifications in this task.
- **R186.2 — OSC 9;4 stays separate.** Its existing progress display is unchanged and it is
  not mapped onto the root record.
- **R186.3 — What counts as seen, and where the badge shows (2026-12-18, at review).**
  `done` and `error` are also acknowledged when a pane of the visible tab becomes active
  (click, directional focus, a pane closing or dying) and when closing the active tab
  brings another into view. The badge shows on the active tab too, unlike the bell dot.
  The glyphs and colours (working U+F252 with the percentage, blocked U+F256 in the
  warning colour, done U+F00C, error U+F057 in the error colour, no animation) and the
  overflow menu's 412 pt maximum width are accepted, subject to the visual check.

**Design (orchestrator, within the rulings and the spec).**

- Spec limits as named constants (`freminal-trust-boundary`), including the spec's 128-byte
  `id` (not kitty's 263). The sequence cap is enforced at the OSC layer (a new `OscLimit`
  for 7501), so an over-long body is consumed without being buffered past 4096 bytes.
- Parsing reuses `freminal_common::key_value::tokenize` (colon separator) with per-pair
  validation on top; `title` and `msg` decode with the one-shot
  `freminal_common::base64::decode` (padding optional, interior padding rejected, as
  `osc_notify_99::decode_base64_utf8` already uses), never the chunk-stream decoder.
- Records live on the handler (terminal-scoped, not `ScreenScoped`), classified in
  `reset.rs` as Hard-only. Process exit is observed on the PTY thread.
- OSC 133 A: the spec drops `working`/`blocked` on the next OSC 133 A, from any emitter.
  freminal discards untagged OSC 133 at parse (the `freminal=1` gate), so the parser
  reports a bare "prompt start seen" signal for this one consumer, tagged or not. It can
  only remove records, so it needs no trust; every other OSC 133 consumer keeps the gate.
  (Revised 2026-12-18 from the PR #650 review; it was trusted-A only.)
- The GUI reads a snapshot field (`Arc`, rebuilt only when the record set changes): level
  state, not a window command. The badge joins `TabBadges` so the existing tab-bar damage
  path (`diff_tab_snapshots`) covers it (`freminal-damage-model`).
- "Most urgent" order: error, blocked, working, done, idle.

### 186.1 — Parse and validate

- **Scope:** `freminal-common/src/buffer_states/` (record types), `freminal-common/src/buffer_states/osc.rs`
  (`OscTarget`), `freminal-terminal-emulator/src/ansi_components/osc.rs` (dispatch,
  `OscLimit`), a new parser module beside `osc_notify.rs`, tests.
- **Tests:** every limit at and over its boundary; malformed pairs skipped; unknown keys
  ignored; duplicate keys; bad base64 (including interior padding such as `YQ==Yg==`) and
  control characters discard the whole report;
  malformed `id`; missing and unknown `state`; `kind`/`progress` honoured only with their
  states; the 4096-byte cap; the query parses.

**Done (2026-12-18).** Types in `freminal-common/src/buffer_states/program_status.rs`,
parser `ansi_components/osc_program_status.rs`, `OscLimit::{Unclassified, ProgramStatus}`
(4092-byte body; every OSC classified once, on first passing the smallest cap). Title and
msg decode with the one-shot `base64::decode` (`YQ==Yg==` discards). 14857 tests.

**Requirement map (spec rev 0.4, read in full 2026-12-18).** Every normative statement and
the subtask that owns it:

| #    | Requirement                                                                     | Subtask      |
| ---- | ------------------------------------------------------------------------------- | ------------ |
| PS1  | `OSC 7501 ; pairs ST`, `:`-separated, key `[a-z]+`, value set, whitespace trim  | 186.1        |
| PS2  | Malformed pair (no `=`, empty key, byte outside value set) skipped              | 186.1        |
| PS3  | Unknown keys MUST be ignored                                                    | 186.1        |
| PS4  | Last duplicate wins                                                             | 186.1        |
| PS5  | `msg`/`title` base64 UTF-8, padding optional, MUST refuse C0/DEL/C1             | 186.1        |
| PS6  | Discard whole on a limit, bad base64 or control char; check before any store    | 186.1, 186.2 |
| PS7  | Limits: seq 4096, key 16, msg 2732/2048, title 256/192, app 32, id 128/32/8     | 186.1        |
| PS8  | `id` grammar; malformed id ignores the report, no root fallback                 | 186.1        |
| PS9  | One record per id; no `id` is the root record; root and children coexist        | 186.2        |
| PS10 | A report replaces its record completely                                         | 186.2        |
| PS11 | Parent/child used for clearing and `app` inheritance (MUST)                     | 186.2, 186.3 |
| PS12 | Alternate-screen switch no effect; RIS removes all; DECSTR keeps                | 186.2        |
| PS13 | `state` required; missing or unknown ignores the report                         | 186.1        |
| PS14 | `clear` removes the record and descendants; no `id` removes all                 | 186.2        |
| PS15 | Process exit and OSC 133 A MUST drop working/blocked; done/error survive        | 186.2        |
| PS16 | No heartbeat; MUST NOT require re-sending                                       | 186.2        |
| PS17 | `kind` with `blocked` only; unknown value is absent                             | 186.1        |
| PS18 | `progress` 0-100 with working/blocked only; else absent (indeterminate)         | 186.1        |
| PS19 | `app` `[A-Za-z0-9_.+-]{1,32}`, else absent; inherits from nearest ancestor      | 186.1, 186.3 |
| PS20 | `?` MUST be answered with `?` (lists optional)                                  | 186.2        |
| PS21 | Reply contains nothing from any report; records cannot be read back             | 186.2        |
| PS22 | 256 records (at least 64), least-recently-updated evicted                       | 186.2        |
| PS23 | `msg`/`title` never markup; SHOULD disarm bidi and invisible formatting         | 186.4        |
| PS24 | What is shown SHOULD say which terminal it came from                            | 186.4        |
| PS25 | Terminal decides when done/error stop showing                                   | 186.4        |
| PS26 | SHOULD rate-limit effects outside the terminal                                  | n/a (R186.1) |
| PS27 | MAY map OSC 9;4 onto the root record                                            | not (R186.2) |

PS24 is met by placement: the badge and tooltip sit on the tab that holds the reporting pane.
PS26 has nothing to limit while no record causes a notification or sound (R186.1).

**Decisions where the spec leaves room (task lead, 2026-12-18; spec first, no kitty code).**

- **D1 Limits before grammar.** A key over 16 bytes, or an `id`, `app`, `msg` or `title` value
  over its encoded limit, discards the report even when the pair would otherwise be
  malformed or unknown (a limit is a hard cap; discarding is the safe direction).
- **D2 Every occurrence is checked.** Duplicated keys are each checked for limits, base64 and
  control characters, not only the winning one ("check every pair").
- **D3 A bad `id` never falls back to root.** An `id` pair whose value has a byte outside the
  value set is treated as a malformed id (report ignored), not as a skipped pair, because
  skipping it would address the root record, which the spec forbids. `id=` (empty) is
  malformed for the same reason.
- **D4 Empty `msg=` / `title=`** decode to nothing and are stored as absent.
- **D5 Sequence cap.** The OSC layer caps the stored body (number, `;` and pairs) at 4092
  bytes: 4096 less the 4 bytes of `ESC ]` and `ESC \`. A lower limit is permitted.
- **D6 Query** is a body of exactly `?` after whitespace trim; anything else is a report.
- **D7 Reply** is the bare `?` (no lists), which the spec defines as exactly the five states
  and three kinds freminal accepts.
- **D8 `idle` is kept** on process exit and on a new prompt (the spec makes dropping optional).
- **D9 Prompt start** is any OSC 133 A, tagged or not (see the Design block's revised OSC
  133 A item); every other OSC 133 consumer keeps the `freminal=1` gate.

### 186.2 — Records, lifetime and the query reply

- **Scope:** a new `terminal_handler/program_status.rs`, `terminal_handler/osc.rs` (the
  OSC 7501 arm, and the hook that consumes the untagged prompt-start signal),
  `ansi_components/osc.rs` (`handle_osc_ftcs`: emit the bare prompt-start signal for every
  OSC 133 A, tagged or not, without changing what the `freminal=1` gate passes to other
  consumers), `reset.rs`, the PTY consumer's child-exit path (`freminal/src/gui/pty.rs`),
  tests (`tests/` integration file).
- **What:** replace-on-report, `clear` with descendants, `app` inheritance, LRU eviction at
  256, the lifetime rules, RIS clears and DECSTR keeps, the query reply through the handler
  reply path (FIFO before DA1, S8C1T-aware; `freminal-reply-path`).
- **Tests:** each lifetime rule; eviction order; descendant clearing; inheritance; RIS vs
  DECSTR; alternate screen leaves records; reply bytes, with S8C1T, before a following DA1;
  the reply never contains report content; an untagged (foreign) OSC 133 A drops `working`
  and `blocked` but changes nothing else freminal does with OSC 133.

**Done (2026-12-18).** `ProgramStatusRecords` on the handler (clock per report, generation per
change), `AnsiOscType::PromptStartSeen` pushed for any bare `133;A` ahead of the unchanged
tagged-marker gate, `TerminalEmulator::note_child_exited` called from `hold_pane`, RIS clears
(`reset_in_flight_transfers` extracted to keep `reset` under the line limit). `effective_app`
skips ancestors without a record or `app`. The `hold_pane` call is tested in 186.3, once the
snapshot carries the records. 14899 tests.

### 186.3 — Snapshot transport

- **Scope:** `snapshot.rs`, `interface.rs` (`build_snapshot`, generation cache), tests.
- **Tests:** unchanged generation reuses the `Arc`; a report changes it.

**Done (2026-12-18).** `TerminalSnapshot::program_status: Arc<[ProgramStatusEntry]>` (app
already inherited), cached on the records' generation. Scope widened to
`freminal/src/gui/pty.rs`: a hidden (background-tab) pane's output now wakes the GUI when
the program-status generation changed (`ProgramStatusTransition`), since the badge is drawn
on background tabs; the held-pane child exit is tested there. Bench (interleaved A/B against
`63ab7eaa..66db06d2` HEAD, two quiet passes, PSI ~0): `build_snapshot_80x24_clean` 105–108
→ 114–117 ns (+~8 ns, ~7%), `images/clean/0` +1–7%, `images/text_change/0` within ±2%;
under the 15% gate. 14910 tests.

### 186.4 — Tab badge and tooltip

- **Scope:** `freminal/src/gui/chrome_damage.rs` (`TabBadges`, `badges_of`, `still_shows`,
  `refill`), `freminal/src/gui/menu.rs` (badge drawing, tooltip), the acknowledgement of
  `done`/`error` on tab switch and on input to the pane, the sanitiser, tests.
- **What:** R186.1. The tooltip follows `freminal-cursor-affordances` for hover. Sanitising
  is a pure, tested function.
- **Tests:** badge choice per state set; acknowledgement rules; tooltip text sanitised (bidi
  overrides, zero-width and other invisible formatting characters); a badge change damages
  the tab bar only.

**Done (2026-12-18).** `freminal/src/gui/program_status_badge.rs` (badge choice, ack,
sanitiser over every Unicode 17 `Cf` range, tooltip text); `TabBadges::program_status`, drawn
on every tab (active included) after the bell, and in the overflow menu. Glyphs: working
U+F252 (+ "NN%"), blocked U+F256, done U+F00C, error U+F057; colours from `ui.visuals()`
(blocked warn, error error, others the label colour); no animation. The acknowledgement lives
on `ViewState` (the typing path has no `Pane`); `Pane::mark_seen` clears bell and
acknowledges at every tab-switch site, including the tab revealed by closing the active one;
typing acknowledges at the three key-sent sites and the raw-key drain, never a broadcast
recipient. `OVERFLOW_MENU_MAX_WIDTH` 400 → 412 pt so the widest entry (bell + badge) still
holds ~64 characters (guard: 63.7 in both profiles). 14940 tests.

### 186.5 — Documentation

- **Scope:** `docs/vt/sequences/osc/osc-7501.toml` (new) and `docs/vt/sources.toml` (the
  Program Status spec), `docs/kitty-protocols.md`, `Documents/KITTY_PROTOCOL_REFERENCE.md`, a
  `changelog.d/` fragment, `cargo xtask vt check`, `cargo xtask lint-markdown`.

**Done (2026-12-18).** `osc-7501.toml` (done) and source `program-status` (rev 0.4, URL
confirmed); `osc-133-a.toml` notes that any A drops working/blocked records; user page and
reference section (five differences from kitty 0.51.1, including the 128-byte id);
`changelog.d/program-status-protocol.toml`. `vt check`, `lint-markdown`, `changelog check`
clean; `site-data` still generates.

### 186.6 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `186.CN` entry.

**Done (2026-12-18).** No blocking findings. Dispositions, all fixed in the review-fix
commit:

- **R1** The sanitiser also removes U+2028/U+2029 and the Hangul fillers (U+115F, U+1160,
  U+3164, U+FFA0), in a list separate from the UCD `Cf` table.
- **R2** A pane that becomes the active pane of the visible tab (focus by click or direction,
  closing a pane, a pane dying) is acknowledged, the pane-level counterpart of switching to
  the tab (task-lead reading of R186.1; maintainer to confirm).
- **R3** A 7501 number padded with leading zeros was classified `Default` at the OSC layer and
  escaped the 4092-byte cap; the handler re-checks the cap.
- **R4** A broadcast test renamed to what it checks.
- **R5** The raw-key drain acknowledges only when it sent a key (`RawKeyDrain`).
- **R6** Paste does not count as typing (literal to R186.1); documented in the reference.
- **R7** A comment explains why an identical re-report still bumps the generation.
- **R8, R9** Doc comments re-wrapped.

**186.C1 — Stale "split cannot be built headlessly" test comments.** Surface: 186.6 review
fixes (R2 tests build real splits with `pane_tree.split`). Impact: two `actions.rs` tests work
around a limitation that does not exist, and `frame_drain.rs` claims `process_dead_panes` is
not unit-tested. Fix: rewrite the two tests on real splits, correct the comments. Verify: the
suite. Scheduled: this task, before the final report. **Done (2026-12-18)**, in the same
commit as R1-R9: both tests use real splits and now also assert the focus pair the old setup
could not deliver; the `frame_drain.rs` comment names where `process_dead_panes` is tested.
14948 tests.

### 186.7 — PR #655 review fixes

**Done (2026-12-18).** Two review findings, both confirmed against the code:

- **OSC cap chosen before the number was complete** (from 186.1). The body was classified the
  first time it passed 4092 bytes even with no `;` yet, so 4093 leading zeros read as `0` and
  froze the 1 MiB default: a padded OSC 52 over 1 MiB was dropped (`main` dispatched it), and a
  padded 7501 was buffered to 1 MiB. Now an unfinished number past 4092 bytes is held as a
  compact, dispatch-equivalent selector (`OscLimit::Pending`, `canonical_selector`), the dropped
  bytes count toward the true length, and the cap is chosen when the number completes; a padded
  7501 is dropped with nothing buffered past the number. Fuzz seed
  `ansi_parser/osc_padded_selector`.
- **Background dead-tab cleanup acknowledged a hidden tab** (from 186.4). `process_dead_panes`
  makes a background tab active only to close it, so `close_tab` revealed its successor:
  acknowledged it, cleared its bell, sent it `FocusChange(true)`. `close_tab_with` takes a
  `TabCloseActivation`; cleanup of a background tab passes `Background`.

**186.C2 — Focus event to a hidden tab on background tab close.** The `FocusChange(true)` part
of the second finding predates this task. Fixed by the same change in 186.7.

**186.C3 — `FocusChange(true)` to a background tab's surviving pane** (`process_dead_panes`, a
pane dies and its tab survives). Investigated; no change. freminal's focus model is per tab: a
tab switch sends no focus events, so the active pane of every tab is the one told it is focused.
Withholding the event would leave the survivor believing it is unfocused when its tab is shown,
since it received `FocusChange(false)` when the dead pane took focus. Its program status is not
acknowledged (that part is gated on the visible tab). Changing the model is out of scope.

Verification: 14994 tests, clippy, machete, `check-docs`, `check-windows`, `fuzz-replay`.

### 186.8 — PR #655 review fixes, round 2

**Done (2026-12-18).** Three review findings, all confirmed against the code:

- **A padded number escaped every cap at the terminator** (from 186.7). A body still
  `Pending` was dispatched by BEL, `ESC \`, C1 ST or a bare ESC without its true length being
  compared to any cap, so `104` zero-padded past 1 MiB reset the palette (`main` dropped it).
  `finish_body` now resolves the cap from the finished number at every terminator and drops an
  over-cap body (a bare ESC still starts the next sequence); a `Pending` body past the largest
  cap (64 MiB) overflows at once. Fuzz seed `ansi_parser/osc_padded_selector_terminators`.
- **A debug log could carry a rejected OSC 7501** (from 186.1). The "Invalid ANSI sequence"
  check read the last item of the whole read's output, so an earlier invalid sequence made a
  later rejected 7501 log the raw trace. Each step now diagnoses only from its own output, and
  the trace ring replaces a finished 7501 with `OSC 7501 (N bytes, redacted)` however it ends.
- **A no-op tab switch acknowledged** (from 186.4). Switching to the active tab, or Next/Prev
  in a one-tab window, cleared done/error. `settle_tab_switch` acknowledges only when the
  active tab changed; the bell still clears either way, as before.

The merged `deliver_pending_raw_keys` (`NothingSent` when suppressed) and its test were
reviewed: correct, and the test fails if suppression reported `Sent`.

**186.C4 — Other sensitive OSC payloads reach debug logs.** Surface: the 186.8 audit. Impact:
at debug level, an OSC 52 with a non-UTF-8 body logs the trace ring (up to 8 KiB) and 256
payload bytes; OSC 9/99/777 log 256 payload bytes on non-UTF-8 (`osc_notify.rs`); 5113 and
5522 log bounded raw bytes via `warn_unknown_osc`; all of them stay in the trace ring for a
later failure to log; `AnsiOscParser::trace_str` logs the body at trace level. The 7501
redaction also misses a padded 7501 overflowed past 64 MiB while still `Pending`. Fix:
generalise `is_program_status` into a sensitive-OSC predicate driving the same ring redaction,
and make the per-handler logs payload-free. Verify: full-parser log-capture tests per OSC.
Scheduled: Task 146 (v0.13.3, which adds the OSC 5522 handler and its logging), unless the
orchestrator widens Task 186.

**186.C4 resolved (2026-12-19)** on branch `fix/osc-payload-free-logs`, its own PR (maintainer
ruling). The trace ring now redacts deny-by-default: every OSC except the structural colour and
pointer numbers (4, 10–19, 22, 104, 110–119), and every DCS and APC, becomes
`OSC <n> (N bytes, redacted)` (`OSC (…)` when the number is unknown or never finished, so the
padded 7501 dropped past 64 MiB is covered), `DCS (…)` or `APC (…)` however it ends, in place
on the ring. Titles, OSC 7, 8, 133 (kitty sends command lines in it), 1337, 1338, 66 and every
unmapped number are redacted too, so a new handler stays redacted until it is allowlisted. Every
handler log for those sequences, the PTY-read and parsed-output traces, the kitty file and shm
name logs, and the GUI logs of pasted/typed text, toast text, link targets, OSC 52 selections
and OSC 1338 paths log a length or a failure kind; DECRQSS selectors, XTGETTCAP names and OSC
99 ids only when they look like names (`selector_for_log`). New `bench_parse_osc_heavy`: within
the 5% gate after an in-place, allocation-free redaction (interleaved, hyperlinks +1.1%,
prompts +4.2%).

**186.C5 — Two toast-text warns have no failing-first test.** Surface: 186.C4 GUI pass.
Impact: none on behaviour; `toast_text_pass.rs`'s two "could not shape" warns now log a length,
verified by reading only, because `shape_cached` returns `None` only for an unloaded or
unparsable face and `resolve_glyph` hands it loaded faces. Scope of fix: a `#[cfg(test)]` way
in `font_manager.rs` to make a face's shaper entry `None`, then a log-capture test through the
real toast pass. Verification: the test fails with the old `{text:?}` line. Scheduled: the
orchestrator's review of this branch (approve the hook and do it here, or close it as covered
by reading, as the final review judged). The `open::that` failure line in `link_open.rs` is the
same case and needs a real opener to reach, so it is covered by reading.

Verification: 15310 tests, clippy, machete, fmt, `check-docs`, `check-windows`, `fuzz-replay`.

## Task 187 — Graphics `t=s`: no blocking open, regular objects only (v0.13.3)

**Goal.** Fix a defect in completed Tasks 135/148 found by the 2026-12-18 kitty re-audit.
Added and activated on 2026-12-18 (maintainer: fix now, own PR; any advisory is decided
separately). Branch `task-187/shm-nonblocking`, one PR against `main`.

**Finding.** `read_kitty_shared_memory` (unix, `terminal_handler/graphics_kitty.rs`) calls
`shm_open(name, O_RDONLY)` with no `O_NONBLOCK` and never checks that the object is a
regular file before reading it or deciding to `shm_unlink` it. `/dev/shm` is
world-writable, so a program can `mkfifo /dev/shm/x` and send a `t=s` command whose payload
is the base64-encoded name (`ESC _ G a=T,f=24,s=1,v=1,t=s;eA== ESC \`, where `eA==` is `x`):
the open blocks the pane's PTY thread forever (no writer), and a FIFO the user owns would be
unlinked. kitty
fixed the same bug in its 1.0 development branch. The `t=f` and `t=t` paths already open
`O_NONBLOCK | O_NOFOLLOW` and require `is_file()` (`open_regular_kitty_file`,
`require_regular_file`, `FileIdentity`). Reachable only with
`[security] allow_kitty_file_transfer = true` (default off). Windows (`OpenFileMappingW`)
names kernel objects, not paths, and has no equivalent hazard.

**Design.**

- Linux and the BSDs: the open must not block and the object must be a regular file before
  any read or unlink; refusal uses the existing uniform `t=s` failure reply
  (`freminal-trust-boundary`). Whether `O_NONBLOCK` passes through `shm_open` on every
  supported libc, or the open goes through `openat` on the shm directory instead, is
  established in 187.1 from the libc sources and documentation, not assumed.
- macOS: XNU shared-memory objects live in their own namespace (not a filesystem path, and
  not `S_IFREG` under `fstat`), so the check there is "is a shm object", established in
  187.1 the same way. If macOS has no reachable hazard, say so in a comment and leave its
  behaviour unchanged.

### 187.1 — Establish the safe open per platform (read-only)

- **Scope:** no code. glibc and musl `shm_open` (flag handling), the BSDs' `shm_open(2)`,
  XNU's `pshm_open`, and `nix`'s wrapper.
- **What:** for each supported unix platform, the call sequence that cannot block on a FIFO
  and the file-type check that identifies a genuine shm object. Record under this subtask.
- **Stop:** if no non-blocking open exists on a supported platform without new `unsafe`.

**Findings (2026-12-18).** `nix` 0.32 `shm_open` passes `OFlag` bits to `libc::shm_open`
unchanged (`src/sys/mman.rs`), so each libc's own flag handling decides.

| Platform  | Namespace                      | `O_NONBLOCK` via `shm_open` | Genuine object |
| --------- | ------------------------------ | --------------------------- | -------------- |
| glibc     | `/dev/shm/<name>` (tmpfs)      | passed through              | `S_ISREG`      |
| musl      | `/dev/shm/<name>` (tmpfs)      | always added by musl        | `S_ISREG`      |
| NetBSD    | `/var/shm/.shmobj_<name>`      | passed through              | `S_ISREG`      |
| DragonFly | `/var/run/shm/<name>` or /tmp  | passed through              | `S_ISREG`      |
| FreeBSD   | kernel table, not a filesystem | refused (`EINVAL`)          | always shm     |
| OpenBSD   | `/tmp/<sha256(name)>.shm`      | refused (`EINVAL`)          | `S_ISREG`      |
| macOS     | kernel table, not a filesystem | not needed                  | always shm     |

- **glibc** (`rt/shm_open.c`): `oflag |= O_NOFOLLOW | O_CLOEXEC` then
  `__open64_nocancel(dirname.name, oflag, mode)`; the name is mapped by `__shm_get_name`
  (`posix/shm-directory.c`: leading `/` stripped, interior `/` refused). Caller flags reach
  `open(2)`, so `O_NONBLOCK` makes a FIFO open return at once (`open(2)`: `O_RDONLY |
  O_NONBLOCK` on a FIFO succeeds without a writer). Hazard: yes, fix: pass `O_NONBLOCK`,
  then `fstat` and require `S_ISREG` before reading or unlinking.
- **musl** (`src/mman/shm_open.c`): `open(name, flag|O_NOFOLLOW|O_CLOEXEC|O_NONBLOCK, mode)`.
  musl never blocks; the type check is still missing, so a FIFO the user owns is unlinked.
  Fix: the `S_ISREG` check (passing `O_NONBLOCK` is a no-op).
- **NetBSD** (`lib/librt/shm.c`): `open(path, oflag | O_CLOEXEC | O_NOFOLLOW, mode)` under
  the sticky, world-writable `/var/shm`. Same as glibc.
- **DragonFly** (`lib/libc/gen/posixshm.c`): `_openat(dfd, path, flags, mode)` with the
  caller's flags, then its own `fstat`/`S_ISREG` check, which runs only after the open has
  returned, so a FIFO still blocks it. Fix: pass `O_NONBLOCK`; the type check is redundant
  but harmless. DragonFly adds no `O_NOFOLLOW` (freminal passes it, 187.4), and on
  `ENOENT` it creates the name's missing intermediate directories (`mkintermediatedirs`)
  whatever the flags, so a `t=s` naming `a/b` that does not exist leaves a directory `a`
  behind (`187.C3`).
- **FreeBSD** (`lib/libc/sys/shm_open.c` calls `shm_open2(2)`; `sys/kern/uipc_shm.c`
  `kern_shm_open2`): flags outside `O_ACCMODE | O_CREAT | O_EXCL | O_TRUNC | O_CLOEXEC |
  O_CLOFORK` fail with `EINVAL`, so `O_NONBLOCK` would break every legitimate `t=s`. The
  names live in the kernel's shm dictionary, never the filesystem, so no FIFO can be found;
  `shm_stat` reports `S_IFREG | mode`. No hazard; flags unchanged, the `S_ISREG` check holds.
- **macOS** (XNU `bsd/kern/posix_shm.c`): names live in the kernel's `pshm` cache, not a
  filesystem; `shm_open` can only return a `DTYPE_PSXSHM` descriptor. `pshm_stat` sets
  `st_mode = pinfo->pshm_mode` (permission bits only, no `S_IFREG`), so an `S_ISREG` check
  would refuse every genuine object. No hazard; behaviour unchanged.
- **OpenBSD** (`lib/libc/gen/shm_open.c`): flags outside `O_ACCMODE | O_CREAT | O_EXCL |
  O_TRUNC | O_CLOEXEC | O_CLOFORK | O_NOFOLLOW` fail with `EINVAL`. The object is
  `open("/tmp/<sha256(name)>.shm", flags | O_CLOEXEC | O_NOFOLLOW)`; libc's own
  `S_ISREG` and owner checks run after that open returns. `/tmp` is world-writable and the
  path is computable, so a FIFO there blocks the open, and **no non-blocking `shm_open`
  exists**. A non-blocking open would mean re-implementing libc's private path scheme
  (SHA-256 of the name: a new dependency for `freminal-terminal-emulator`) or refusing `t=s`
  on OpenBSD (a behaviour change for legitimate objects). Both need a maintainer decision:
  **stopped here** (`187.C1`).
- **Other sender-supplied opens:** none. The only production opens of sender-named objects
  in `freminal-terminal-emulator` are `t=f`/`t=t` (already `O_NONBLOCK | O_NOFOLLOW` with
  `require_regular_file`) and this `t=s` path.
- **Exposure (for the advisory decision):** `t=s` reading landed in `eb66d9d9` (first
  tag containing it locally: `v0.11.2`); not reachable by default since `v0.13.0`, where `[security] allow_kitty_file_transfer`
  gates it, default off). v0.11.2 and v0.12.0 are reachable by any program that can write
  to the terminal on a Linux, NetBSD or DragonFly host with a world-writable shm directory.

**187.C1 — OpenBSD has no non-blocking `shm_open`.** Surface: `read_kitty_shared_memory`
on OpenBSD. Impact: with the `[security]` gate on, a FIFO at `/tmp/<sha256(name)>.shm`
hangs the pane's PTY thread. Scope of fix: one of (a) compute the path and open it with
`O_NONBLOCK | O_NOFOLLOW` ourselves (new SHA-256 dependency, tied to libc's private
scheme), (b) refuse `t=s` on OpenBSD with the uniform failure reply, (c) accept and
document. Verification: a FIFO test on OpenBSD (no CI runner). Scheduling: resolved by
R187.1 (option b), implemented in 187.2.

**R187.1 — OpenBSD refuses `t=s` (maintainer, 2026-12-18).** On OpenBSD every `t=s`
transmission gets the uniform failure reply with no open attempted, because its libc
`shm_open` uses a predictable `/tmp` path that can be pre-created as a FIFO and rejects
`O_NONBLOCK`. The reason is stated in a source comment and documented in
`KITTY_PROTOCOL_REFERENCE.md` and the changelog fragment. macOS and FreeBSD behaviour is
unchanged.

**187.C2 — The feature query still reported `t=s` on OpenBSD.** Surface:
`format_feature_query_reply_body` (`freminal-common/src/buffer_states/kitty_graphics.rs`)
reports `t=s` whenever `[security]` allows host media. Impact: after R187.1 that answer is
untruthful on OpenBSD (`freminal-kitty-protocol-work`: capability answers are truthful).
Scope of fix: the `t=s` arm answers nothing on OpenBSD; the policy test expects that there.
Verification: the `freminal-common` feature-query tests and lib-and-test clippy with the
OpenBSD `cfg` temporarily aliased to `linux`. Scheduling: this task, after 187.2. **Done
(2026-12-18).**

### 187.2 — Fix and regression tests

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs` (the open,
  the type check, the unlink decision), its tests, `fuzz/regressions/terminal_state_host_media/`
  if a hermetic reproducer is possible (a FIFO fixture would hang the fuzzer, so the
  regression vehicle may be a unit test only; say which and why).
- **Tests:** a FIFO at the shm name returns the failure reply promptly (bounded by a
  watchdog thread in the test, so a regression fails rather than hangs) and is not
  unlinked; a directory or other non-regular object likewise; existing `t=s` tests stay
  green.
- **Done (2026-12-18).** `open_kitty_shm_object` opens with `O_NONBLOCK` everywhere except
  macOS and FreeBSD (kernel namespaces; FreeBSD rejects the flag), refuses anything that
  is not a regular file before it is read or unlinked (macOS: no type check, `pshm_stat`
  has none), and on OpenBSD refuses without opening (R187.1). `shm_unlink_decision` now
  takes the owner uid directly (an unreadable `fstat` is refused earlier). Regression
  vehicle: unit tests only (FIFO, directory, and the open itself), each FIFO case bounded
  by a 10 s watchdog thread that releases the blocked reader and fails; with the fix
  reverted both FIFO tests fail at the watchdog. No fuzz reproducer: the fuzz targets run
  without a planted filesystem fixture, and a FIFO fixture would hang the fuzzer. The
  OpenBSD, FreeBSD and macOS `cfg` branches were checked with lib clippy by temporarily
  aliasing each to `linux` (no target toolchains for them); the conformance suite's
  `shared_memory` module is excluded on OpenBSD.

### 187.3 — Documentation

- **Scope:** `Documents/KITTY_PROTOCOL_REFERENCE.md` (the `t=s` notes), a `changelog.d/`
  fragment (a security fix users can notice), `cargo xtask lint-markdown`.
- **Done (2026-12-18).** The reference's transmission-media section states the
  non-blocking open, the regular-file check per platform and the OpenBSD refusal (R187.1),
  and the deviations list gains "No `t=s` on OpenBSD". Fragment
  `changelog.d/kitty-shm-fifo.toml` (`security`, `graphics`); `lint-markdown` and
  `changelog check` clean.

### 187.4 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `187.CN` entry.

**Done (2026-12-18).** Reviewed `4f0617b2..304eebe4`: nothing blocking; the 187.1
platform findings were re-checked against the upstream sources. Dispositions, all fixed
in the 187.4 commit:

- **R1 (should-fix):** the user docs did not mention the OpenBSD refusal. Added to
  `docs/kitty-protocols.md`, the `allow_kitty_file_transfer` doc comment and
  `config_example.toml`.
- **R2 (should-fix):** the directory test also passed with the fix reverted (the read
  fails anyway). It and the FIFO test now assert the type check's own warn line.
- **R3 (nit):** DragonFly's `shm_open` adds no `O_NOFOLLOW`; freminal now passes it. Its
  directory-creation side effect is `187.C3`.
- **R4 (nit):** the watchdog was duplicated; now one `with_fifo_watchdog` helper.
- **R5 (nit):** `O_NOCTTY` added, so a planted terminal device cannot become the
  controlling terminal whatever the libc.

**187.C3 — DragonFly's `shm_open` creates directories on `ENOENT`.** Surface:
`open_kitty_shm_object` on DragonFly (libc `mkintermediatedirs`). Impact: with the
`[security]` gate on, a `t=s` naming a missing `a/b` creates `/var/run/shm/a` (libc
behaviour, before and after this task); nothing is read or deleted. Scope of fix: refusing
names with an interior `/` on DragonFly would break the spec's `app-group-id/name` form, so
no code change. Approach: documented here and in the 187.1 findings. Verification: none
possible (no DragonFly runner). Scheduling: closed as documented in this task; raised in
the final report for the maintainer, who may reopen it as a code change.

## Task 188 — Kitty 0.51 Terminal Controls (v0.13.3)

**Goal.** The terminal controls kitty 0.51.0/0.51.1 changed that sit on no protocol page.
Added and activated on 2026-12-18 from the kitty re-audit. Branch
`task-188/kitty-051-controls`, one PR against `main`.

**Findings (recon 2026-12-18).**

- **OSC 9:** `handle_osc_notify_9` (`ansi_components/osc_notify.rs`) special-cases only a
  valid `4;` progress report; every other body, including a malformed `9;4` and ConEmu's
  `9;9;<cwd>`, becomes a desktop notification. kitty 0.51 treats `9;9` as a working-directory
  report like OSC 7 and does not show ConEmu sub-commands as notifications; kitty has long
  discarded OSC 9 bodies starting `4;`.
- **DECST8C (`CSI ? 5 W`):** unhandled (`question()` has no `W` arm). Tab stops are
  `Buffer.tab_stops`; `default_tab_stops` is private to the buffer module.
- **RIS and the alternate screen:** already correct. `Buffer::full_reset` returns to the
  primary screen and discards both parked stores (tests in `screen_switch_tests.rs`). Only a
  conformance test through the full emulator remains.

**Rulings (maintainer, 2026-12-18).**

- **R188.1 — ConEmu sub-commands are never notifications.** An OSC 9 body that begins
  with a ConEmu sub-command number (`1;`–`12;`, or the bare number) is never shown as a
  notification, valid or not. `9;4` stays progress when valid and is discarded when
  malformed. `9;9` is a working-directory report. The others are ignored.
- **R188.2 — `9;9` goes through the OSC 7 sink with the same trust:** a local, absolute,
  native-style path only. A bare path has no host, so it is treated as local; anything
  else is rejected with the same payload-free logging as OSC 7.
- **R188.3 — DECST8C follows VT510 and kitty (2026-12-18, resolving 188.C1).** Only
  `CSI ? 5 W`, with exactly that one parameter, resets the tab stops. xterm also resets
  for an empty or `0` first parameter, ignores further parameters, and does so only at
  VT level 5 and above; freminal deliberately does not follow it.

### 188.1 — OSC 9 sub-commands

- **Scope:** `ansi_components/osc_notify.rs`, `freminal-terminal-emulator/src/shell_integration.rs`
  (or the terminal crate's equivalent: a bare-path validator beside `parse_osc7_uri`),
  `terminal_handler/osc.rs` (the CWD sink), tests.
- **Tests:** each sub-command number with and without arguments produces no notification;
  valid `9;4` still produces progress; malformed `9;4;99` produces nothing; `9;9;/abs/path`
  sets the working directory; relative, non-native or control-character paths are
  rejected; ordinary OSC 9 text that does not start with a sub-command number still
  notifies (including text like `12ab`).
- **Source re-read (2026-12-18).** kitty's 0.51.0 changelog names only two items here:
  `9;9` as a CWD report and RIS clearing the alternate screen; DECST8C is not in the
  0.51.x changelog (kitty handles `CSI ? 5 W` with exactly one parameter, which 188.2
  matches). kitty's behaviour, used as tie-breaker: a sub-command is a number `1`–`12`
  without leading zero followed by `;` or the end of the body (`0;`, `01;`, `13;`, `12ab`
  still notify), and a `9;9` path wrapped in one pair of double quotes is unquoted.
  ConEmu's page documents the argument quoted (`ESC ] 9 ; 9 ; "cwd" ST`), so freminal
  strips one enclosing pair too. No further requirement found.
- **Done (2026-12-18).** New `AnsiOscType::ConEmuWorkingDirectory`; `parse_conemu_cwd`
  beside `parse_osc7_uri` (no percent-decoding, Windows via `classify_windows_path`
  `LocalDrive`); both CWD arms share `apply_reported_cwd`, so a rejected `9;9` clears the
  stored CWD exactly like OSC 7. `9;` with an empty path is rejected; bare `9` ignored.

### 188.2 — DECST8C

- **Scope:** `csi_dispatch.rs` (`question()` arm, module table), `terminal_output.rs`
  (variant, `Display`), `freminal-buffer` (a public reset-tab-stops method),
  `terminal_handler/mod.rs`, `tests/csi_dispatch_matrix.rs`.
- **What:** reset tab stops to every 8 columns, as xterm's ctlseqs describes ("Reset tab
  stops to start with column 9, every 8 columns (DECST8C), VT510"). Only `Ps = 5` is
  DECST8C; other `CSI ? Ps W` stay unhandled.
- **Tests:** custom stops replaced by the default set; the matrix row; other parameters
  unhandled.
- **Done (2026-12-18).** `TerminalOutput::ResetTabStops`, `Buffer::reset_tab_stops`;
  routed in `question()` only for exactly one parameter of value 5 (`?05W` included),
  everything else unrouted. Tab stops are one table shared by both screens (as in
  xterm), so the reset applies to both; corrected in 188.5, which pins it with tests.
  No terminfo or XTGETTCAP change: no capability describes it.

### 188.3 — RIS leaves the alternate screen (conformance test)

- **Scope:** an integration test under `freminal-terminal-emulator/tests/`.
- **Tests:** enter `?1049`, write, RIS: the primary screen is shown, blank, and re-entering
  `?1049` shows a blank alternate screen.
- **Done (2026-12-18).** Two tests in `alt_screen_lifecycle.rs`; the second re-enters with
  `?47` (no clear on entry) for each mode, proving the alternate store itself is dropped.
  Both passed against the existing code, as the recon predicted.

### 188.4 — Documentation

- **Scope:** `docs/vt/sequences/osc/osc-9.toml` (sub-commands), `osc-9-4.toml` (malformed
  bodies), a new `csi`/DECST8C entry, `docs/vt/sources.toml` (the ConEmu escape-code page),
  `docs/kitty-protocols.md` if it lists these, a `changelog.d/` fragment,
  `cargo xtask vt check`, `cargo xtask lint-markdown`.
- **Done (2026-12-18).** New `osc-9-9` and `csi-decst8c` entries; `osc-9`, `osc-9-4` and
  `esc-ris` updated; source `conemu-ansi-escape-codes` (anchor `ConEmu_specific_OSC`
  verified); two fragments. `docs/kitty-protocols.md` lists none of these, unchanged.

### 188.5 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `188.CN` entry.

- **Done (2026-12-18).** No blocking findings. R1 (xterm DECST8C parameter rule) → 188.C1, resolved
  by R188.3.
  R2–R8 fixed in the 188.5 commit: alternate/primary DECST8C and end-to-end byte tests,
  `InvalidPath` doc, non-UTF-8 `9;9` comment, changelog split (new `added` fragment for
  `9;9`), named cross-references in `osc-9`, router row wording.

### 188.C1 — DECST8C parameter rule differs from xterm

- **Surface:** 188.5 review (R1), against 188.2 (`17c7f7c2`).
- **Impact:** xterm (`charproc.c`, `CASE_DECST8C`) resets tab stops when the first
  parameter is 5, default or 0, ignores further parameters, and only at VT level 5 and
  above. freminal follows R188's contract and kitty: exactly one parameter of value 5. A
  program sending `CSI ? W` gets a reset in xterm and nothing in freminal or kitty.
- **Scope of fix:** `is_single_param_five` in `csi_dispatch.rs`, the matrix tests, and
  `csi-decst8c.toml`, only if the maintainer prefers xterm's rule.
- **Approach:** maintainer decision; the divergence is recorded in the entry's
  `internal_notes`. No code change unless xterm's rule is chosen.
- **Verification:** matrix tests updated to the chosen rule.
- **Scheduling:** decided at the orchestrator's review of this task's PR (#650), before
  merge; if xterm's rule is chosen it lands as a follow-up commit on this branch.
- **Resolved (2026-12-18) by R188.3.** Maintainer kept the VT510/kitty rule; no code
  change. The xterm difference is recorded in `csi-decst8c.toml`'s `internal_notes`.
