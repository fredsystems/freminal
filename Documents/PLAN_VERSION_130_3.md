# PLAN_VERSION_130_3.md — v0.13.3 "New Protocols: Text Sizing, Transfer & Clipboard"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.3 tasks only.

**Status:** Complete. Every task below has merged to `main`, and v0.13.3 is released from
the `release/v0.13.3` branch (dated 2026-12-22). Activated on 2026-12-17 for Tasks 141, 103, 133 and 185, each its
own branch and pull request against `main` (maintainer, 2026-12-17; no integration
branch). Task 103 follows Task 141, whose `CSI 22 J` it hooks. Tasks 186 (OSC 7501), 187
(graphics `t=s` fix) and 188 (kitty 0.51 terminal controls) were added and activated on
2026-12-18 from a re-audit of every kitty protocol page against kitty 0.51.1 (maintainer:
complete kitty conformance). All seven of those tasks merged on 2026-12-19: 187 (#651),
188 (#652), 185 (#653), 133 (#654), 141 (#656), 186 (#655) and 103 (#658). Tasks 104, 102
and 146 were activated on 2026-12-18 (maintainer: decomposed, not started). Each now has a
per-subtask breakdown, a requirement map against kitty 0.51.1 and a numbered list of questions for the maintainer. They stay
`Planned` until work starts, and no branch exists yet. Their order and shared files are under
"Execution model for Tasks 104, 102 and 146": the 186.C4 fix lands first, then Task 102's
Phase 0, which both 102 and 146 build on; 104 runs in parallel. Task 195 (fuzz coverage for
the three new protocols, the `freminal-fuzz-coverage` skill and a release-time fuzzing gate)
was added and activated on 2026-12-20 at the maintainer's request; its 104 and 102 targets
were waiting for those merges, which landed on 2026-12-20. Task 198 (abandoned dependencies
and vendored-crate hygiene) was added and started on 2026-12-20, on its own branch and pull
request, and merged on 2026-12-21 (PR #676). Task 204 (no frame drawn mid-way through a
chunked graphics transfer) was added and started on 2026-12-20 by maintainer ruling R204.1
and merged on 2026-12-21 (PR #679). Task 205 (text-sizing review follow-ups) merged on
2026-12-21 (PR #680). Task 206 (spawn error details, from 198.C3) was added on 2026-12-20 and
merged on 2026-12-21 (PR #681).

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
| 104 | Kitty Text Sizing (OSC 66)       | v0.13.3   | XL    | Complete    | 129, 134, 103           |
| 102 | Kitty File Transfer (OSC 5113)   | v0.13.3   | XL    | Complete    | 129, 130, 133           |
| 146 | Kitty Clipboard (OSC 5522)       | v0.13.3   | XL    | Complete    | 102.1–102.4, 133        |
| 185 | Layout Picker                    | v0.13.3   | S     | Complete    | 184                     |
| 186 | Kitty Program Status (OSC 7501)  | v0.13.3   | M     | Complete    | 129, 130, 131, 72       |
| 187 | Graphics `t=s` Non-Blocking Open | v0.13.3   | S     | Complete    | 135, 148                |
| 188 | Kitty 0.51 Terminal Controls     | v0.13.3   | S     | Complete    | 76, 21                  |
| 195 | v0.13.3 Fuzz Coverage            | v0.13.3   | L     | Complete    | 102, 104, 146           |
| 197 | Pane Close Submits Typed Input   | v0.13.3   | S     | Complete    | None                    |
| 198 | Abandoned Deps & Vendored Crates | v0.13.3   | M     | Complete    | None                    |
| 204 | Chunked Graphics Frame Hold      | v0.13.3   | M     | Complete    | 136, 187                |
| 205 | Text Sizing Review Follow-Ups    | v0.13.3   | S     | Complete    | 104                     |
| 206 | Spawn Error Details              | v0.13.3   | S     | Complete    | 198                     |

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

| Req | Section      | Requirement                                                                   | Covered by    |
| --- | ------------ | ----------------------------------------------------------------------------- | ------------- |
| S1  | Save/restore | `CSI ? s` / `CSI ? r` with no modes save / restore all side-effect-free modes | 141.2, 141.3  |
| S2  | Save/restore | Modes with side effects (DECOM, DECCOLM) are not in the bare form             | R141.1, 141.3 |
| S3  | Save/restore | With a list, xterm's XTSAVE / XTRESTORE apply unchanged                       | R141.2, 141.3 |
| M1  | Mouse leave  | Reported when the mouse leaves the window, as an SGR-pixel (`?1016`) event    | R141.4, 141.5 |
| M2  | Mouse leave  | Bit 8 (256) set on the first number                                           | 141.5         |
| M3  | Mouse leave  | Bit 5 (32, motion) set                                                        | 141.5         |
| M4  | Mouse leave  | Remaining bits carry button and modifier information                          | R141.4, 141.5 |
| M5  | Mouse leave  | Receivers ignore the other bits and the position (no sender requirement)      | R141.4        |
| J1  | `CSI 22 J`   | Moves all screen text into the scrollback                                     | 141.4         |
| J2  | `CSI 22 J`   | Moves images into the scrollback too                                          | 141.4         |
| J3  | `CSI 22 J`   | Leaves the screen exactly as `CSI 2 J` would                                  | 141.4         |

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
  emits requests and withdrawals. **Scheduled at Task 102's activation (2026-12-18):** subtask
  102.2 in Phase 0, with the ruling it needs asked as Q102.1. **Done in 102.2 (2026-12-19).**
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
  - **CB4 (master).** A new `type=write` while a previous write waits for permission silently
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

## Execution model for Tasks 104, 102 and 146

Recorded at activation (2026-12-18, maintainer: decomposed, not started). On 2026-12-19 the
maintainer accepted every recommendation (see each task's rulings) and started the work: 102
Phase 0 and 104 begin now; the rest of 102, and 146, start once Phase 0 merges.

- **Prerequisite for all three: the 186.C4 fix is merged** (branch `fix/osc-payload-free-logs`).
  That fix replaces the per-number `is_program_status` trace redaction in
  `ansi_components/osc.rs`, `ansi.rs` and `tracer.rs` with a deny-by-default rule: only an OSC
  for which `is_structural_osc_number` is true keeps its body in the trace. Each task adds an OSC
  route in the same file, so each branches from a `main` that already holds the fix. The fix
  covers the trace ring only. Keeping each new handler's own `debug!` lines payload-free is that
  task's work (104.3, 102.18, 146.17).
- **Shared foundation first: Task 102 Phase 0 (102.1–102.4)**, on its own branch
  `task-102/consent-and-pacing` with its own pull request. It holds everything 102 and 146 both
  need:
  - routing a consent decision into the handler;
  - the 133.C4 withdrawal fix;
  - the paced reply stream;
  - the OSC 5113 and 5522 routing shells with their caps.

  146 does not start until Phase 0 has merged, and the rest of 102 branches from that same
  `main`.
- **Then three parallel worktrees.** Each has its own branch and pull request against `main`;
  there is no integration branch, as for the rest of v0.13.3.
  - `task-104/text-sizing` does not depend on Phase 0; it needs only the 186.C4 fix. It may start
    before Phase 0 merges.
  - `task-102/file-transfer` and `task-146/kitty-clipboard` start after Phase 0.
- **Files that more than one of them touches.** Whichever merges second rebases and resolves.

| File                                                                      | Touched by                  | Note                                                                                     |
| ------------------------------------------------------------------------- | --------------------------- | ---------------------------------------------------------------------------------------- |
| `freminal-terminal-emulator/src/ansi_components/osc.rs`                   | 104.3, 102.4                | 102.4 adds both the 5113 and the 5522 shell, so 146 never touches `OscLimit`/`OscTarget` |
| `freminal-common/src/buffer_states/osc.rs`                                | 104.3, 102.4                | separate enum arms                                                                       |
| `freminal-common/src/config.rs`, `config_example.toml`, `gui/settings.rs` | 102.7, 146.11               | each adds its own `[security]` key; the config-options checklist runs once per key       |
| `freminal-common/src/host_capabilities.rs`, `gui/host_capabilities.rs`    | 102.7, 146.11               | one new field each                                                                       |
| `terminal_handler/reset.rs`                                               | 102.1, 102.3, 102.8, 146.12 | the exhaustive destructure binds each new field once                                     |
| `freminal/src/gui/pty.rs`                                                 | 102.1–102.3, 146.12         | Phase 0 owns the consent and pacing changes; 146.12 adds one admission class             |
| `Cargo.toml`, `Cargo.lock`                                                | 102.9, 102.13, 146.4–146.8  | `sha2` and `subtle` join `freminal-terminal-emulator` with whichever task lands first    |
| `fuzz/Cargo.toml`, `fuzz/nightly-plan.txt`                                | 104.16, 102.19, 146.18      | one or two new targets per protocol                                                      |
| `docs/kitty-protocols.md`, `Documents/KITTY_PROTOCOL_REFERENCE.md`        | 104.17, 102.20, 146.19      | separate sections                                                                        |
| `docs/vt/sources.toml`                                                    | 102.20, 146.19              | only if a source is new                                                                  |

- **Within each task,** the order and the subtasks that may run in parallel are in that task's
  own "Order" paragraph.

Every implementation subtask in the three tasks uses the same contract defaults unless it
overrides them:

- **Verification:** `cargo xtask test` and
  `cargo clippy --workspace --all-targets --all-features -- -D warnings`, both run through the
  worktree's dev shell (`cd <worktree> && nix develop . --command ...`). Add `cargo machete`
  when dependencies change, `cargo xtask check-windows` when a subtask touches `#[cfg(windows)]`
  code, paths or threads, and `nix develop .#fuzz --command cargo xtask fuzz-replay` when it
  touches a parser or adds a fuzz seed.
- **Prohibitions:** touch no file outside the subtask's scope; do not decide anything the
  subtask, its task's rulings or a cited question have already decided; do not proceed to the
  next subtask; no new `unsafe`, no new channel and no new crate dependency unless the subtask
  names it. Every new state value is a named enum (`freminal-state-representation`). Every cap
  is a named constant, with a test at the cap and one past it (`freminal-trust-boundary`).
- **Stop:** report the files changed and the verification results, then wait for review. Stop
  early and report if the code contradicts the subtask, or if the subtask needs a file outside
  its scope.

## Task 104 — Kitty Text Sizing (OSC 66) (v0.13.3; decomposed 2026-12-18, complete 2026-12-20)

**Goal.** Implement the text sizing protocol as released in kitty 0.51.1
(`docs/text-sizing-protocol.rst` at tag `v0.51.1`, read in full on 2026-12-18). The sequence is
`OSC 66 ; metadata ; text ST`, with scale, explicit width, fractional scale and alignment. The
task covers the wrap and overwrite rules, the editing-control rules and the large cursor.

**Activated on 2026-12-18 (maintainer: decomposed, not started).** Branch
`task-104/text-sizing`, one pull request against `main`, after the 186.C4 fix (see "Execution
model for Tasks 104, 102 and 146"). Recon against `c48f6180` found:

- **OSC 66 routing.** OSC 66 still maps to `OscTarget::ColorSchemeNotification`
  (`freminal-common/src/buffer_states/osc.rs:122`, mapped at `:196`), and
  `warn_unimplemented_osc` drops it (`ansi_components/osc.rs:862`). Three tests feed OSC 66
  bodies: `osc.rs:1187` (`66;dark`), `osc.rs:1761` and `terminal_handler/osc.rs:1668`.
- **The cell model caps a glyph at two columns on one row.**
  - The roles are `CellRole::{Narrow, WideHead, WideContinuation}`
    (`freminal-buffer/src/cell.rs:19`) and the widths `CellWidth::{Single, Double}`
    (`cell_width.rs:12`). Every writer, editing operation and reflow assumes them.
  - `WidthSource::Explicit` exists but nothing produces it, and `Segmenter::segment` already
    skips the VS15, VS16 and SARA AM width effects for it.
  - `CompactRow` keeps the role in a class byte whose bits 3–7 are free (`compact_row.rs:124`).
- **Cluster size.** `MAX_CLUSTER_BYTES` is 256 (`cluster_table.rs:36`), but one OSC 66
  multicell may carry 4096 bytes of text.
- **Row epochs come from comparing re-flattened rows** (`row_epochs_for_merge`,
  `flatten.rs:1253`; `row_renders_identically`).
  - Per-cell sizing data must be compared there, and in `tags_same_format`, so that text runs
    break at block edges. Otherwise the epoch under-reports.
  - Damage is row-granular (`diff_row_epochs`, `frame_dirty.rs:239`). A block is therefore
    bounded if every row it covers changes with it.
- **Renderer.**
  - `GlyphKey` carries `size_px` (`atlas.rs:43`), but `emit_glyph_instance` always rasterises at
    `rasterization_ppem()` (`vertex.rs:1428`).
  - The DECDHL bottom half already draws one glyph across two rows: `RowGlyphParams::y_origin_shift`
    moves it, and the per-row `cell_y_range` clip (`vertex.rs:1072`, clip at `:1511`) cuts it.
  - Cursor quads are one cell (`push_cursor_cell`, `vertex.rs:579`).
- **REP** repeats `last_graphic_char: Option<Cluster>` (`terminal_handler/mod.rs:288`).

**Stub decisions kept and corrected.**

- **Kept:**
  - There is no Contour OSC 66. `OscTarget::ColorSchemeNotification` is deleted, OSC 66 maps
    only to text sizing, the metadata shape is not sniffed, and a regression test keeps the
    legacy `66;dark` drawing nothing. Under the new parser that body is a lone metadata item
    with no text field.
  - Detection needs no terminal reply; clients use CPR.
  - The width-only stage is truthful. It is now an internal gate (Design, last item).
  - Width and segmentation are Task 134, which is complete.
  - The staging order, which became subtasks 104.3–104.14.
  - The 0.51.1 rule: kitty master's unreleased 1.0 additions go to Task 191. Those are the
    partial-draw keys `x`/`y`/`c`/`r`, the new IL rule for characters partly scrolled off,
    spacing-mark widening, bidi and the Unicode 18 move (104.C15 lists the rest; the
    "fractional-scale fill" once named here is not in kitty's text).
  - 134.C28 is absorbed, as Q104.9.
- **Corrected (the code contradicts the stub):**
  - *"The renderer change is smaller than claimed … the real cost is the model."* The renderer
    half holds. The model half is bigger than the stub says. `CellWidth`, `CellRole`, the
    compact form, reflow, every editing operation, selection and `MAX_CLUSTER_BYTES` all assume
    at most two columns on one row (recon above).
  - *Dependency "Task 136 (cell side-slot precedent)".* Task 136 added no per-cell side slot:
    Unicode placeholders are recognised by content (`is_placeholder_cell`, `flatten.rs:2338`).
    The sizing geometry rides on the cell role instead (Design). Task 136 is not a dependency.
  - *"Payload: escape-safe UTF-8, at most 4096 bytes."* The 4096-byte limit is on the text
    field. The OSC body cap adds a bounded metadata allowance (104.3).
  - *Task 103 "shared cursor geometry for the large cursor".* No shared geometry exists. Task
    103's extras are runs of one-cell quads (`ExtraCursorDraw`, `vertex.rs:447`). The large
    cursor is new work (104.14), and the extras stay per cell (Q104.11).

**Design (orchestrator; the parts a question can change name the question).**

- **Types**, in a new `freminal-common/src/buffer_states/text_sizing.rs`:
  - `TextScale` (1–7), `ExplicitWidth` (0–7, where 0 is natural), and
    `FractionalScale { numerator, denominator }`, held as an `Option`.
  - `VerticalAlign::{Top, Bottom, Centre}` and `HorizontalAlign::{Left, Right, Centre}`.
  - `TextSizing`, which bundles the five.
  - `MulticellGeometry`, a packed `NonZeroU32` holding the `TextSizing` fields plus the cell's
    column offset `dx` (0–48) and row offset `dy` (0–6) inside its block.
  - Invalid values are handled as 104.1 records.
- **Cell model.**
  - A new `CellRole::Multicell(MulticellGeometry)`, carried by every cell a block covers.
    `CellRole::columns()` is 1 for each such cell; the block's size comes from the geometry.
  - On each row of a block, the cell with `dx == 0` holds the text: a `TChar`, or
    `TChar::Cluster` for text over 14 bytes. The other cells hold `TChar::Space`.
  - Text extraction reads only the cell with `dx == 0` and `dy == 0`.
  - `w ≠ 0` cells are `WidthSource::Explicit`.
  - Compact form: role value 3 in the class byte. The geometry goes in a new
    `CompactRow::multicell: Vec<MulticellGeometry>`, in cell order. That vector is empty for a
    row with no blocks, so ordinary rows cost nothing extra.
- **Text storage.** Multicell text is interned in the `ClusterTable` under its own per-entry cap,
  `MAX_MULTICELL_TEXT_BYTES = 4096`; the table's total caps still apply. If the table refuses
  the entry, the sequence is discarded, with a payload-free debug log.
- **Writing.**
  - A new `Buffer::insert_multicell`, called from a new `terminal_handler/text_sizing.rs`, so
    `mod.rs` does not grow.
  - `w = 0`: the text is segmented with `Segmenter`, with the cell before the cursor as the
    previous cell, so the attach rules hold. Each cluster becomes a block of
    `s × natural width` columns by `s` rows.
  - `w ≠ 0`: the whole text is one block of `s*w` by `s`.
  - `s = 1`, `w = 0` with no fraction is ordinary text and goes through `insert_text`.
  - Ordinary writes over a multicell apply overwrite rules 1–4 inside `Buffer::insert_clusters`.
- **Snapshot.**
  - `visible_widths` carries a block row's column count at its `dx == 0` cell. That count is at
    most 49, so it fits the existing `u8`.
  - The other cells are skipped, as wide continuations are.
  - A sparse `TerminalSnapshot::multicells: Arc<[MulticellSpan]>`, holding row, column,
    columns, `dy` and `TextSizing`, is cached on the row epochs, following the
    `snapshot_image_placements` pattern.
  - `RowCacheEntry` carries the row's spans, and `row_renders_identically` compares them.
- **Rendering.**
  - The block's glyphs are rasterised at `ppem × s × n/d`.
  - Each row of a block draws its own slice of those glyphs, with a `y_origin_shift` of
    `-dy × cell height`, clipped to that row's `cell_y_range`. This generalises DECDHL-bottom
    rendering, and it keeps a bounded rebuild of one row correct.
  - Text wider than its block is scaled down to fit (Q104.2).
  - Backgrounds stay per cell.
- **REP** (kitty tie-breaker, recorded in the stub): an OSC 66 sequence does not update
  `last_graphic_char`, so REP repeats the last ordinary character.
- **Staging gate.** Until 104.6 lands, a sequence with `s > 1` is ignored whole. The `s=2` CPR
  probe then shows no movement, which is truthful for a width-only stage.

**Requirement map (kitty 0.51.1, every normative statement).**

| Req  | Section          | Requirement                                                                                        | Covered by            |
| ---- | ---------------- | -------------------------------------------------------------------------------------------------- | --------------------- |
| TS1  | Escape code      | `OSC 66 ; metadata ; text` ended by BEL or `ESC \`; metadata is `:`-separated `key=value`          | 104.3                 |
| TS2  | Escape code      | Text is escape-safe UTF-8 (no C0, DEL or C1) and at most 4096 bytes                                | 104.3, Q104.3         |
| TS3  | Keys             | `s` 1–7 (default 1), `w` 0–7 (0), `n`/`d` 0–15 with `d > n` when non-zero, `v`/`h` 0–2 (0)         | 104.3, 104.1          |
| TS4  | How it works     | The text occupies a block of `s*w` by `s` cells                                                    | 104.5, 104.6          |
| TS5  | How it works     | `w=0`: split as ordinary text, each cell becoming an `s` by `s` block                              | 104.5, 104.6          |
| TS6  | How it works     | `w≠0`: all the text in `s*w` cells; the terminal may truncate or shrink text that does not fit     | 104.5, 104.13, Q104.2 |
| TS7  | Note             | Sizes are relative to the base font size and follow changes to it                                  | 104.12, 104.13        |
| TS8  | Fractional       | `n/d` changes the rendered size only, never the number of cells                                    | 104.5, 104.13         |
| TS9  | Fractional       | `v`/`h` place the scaled area inside the block; they apply only when `n < d`                       | 104.13                |
| TS10 | Width issue      | A terminal may implement only the width part (`s` then defaults to 1)                              | staging gate (Design) |
| TS11 | Wrapping         | A block larger than the screen in either dimension is discarded; a resize too small loses it       | 104.5, 104.6, 104.9   |
| TS12 | Wrapping         | DECAWM set and the block does not fit: move to the start of the next line and draw there           | 104.5, 104.6          |
| TS13 | Wrapping         | DECAWM reset: move the cursor back far enough to fit `s*w` cells, then draw by the overwrite rules | 104.5, 104.6          |
| TS14 | Overwrite        | Rule 1: a combining character is added to the existing multicell                                   | 104.6                 |
| TS15 | Overwrite        | Rule 2: overwriting the top-left cell erases the whole multicell                                   | 104.5, 104.6          |
| TS16 | Overwrite        | Rule 3: overwriting any cell of the top row replaces the multicell with spaces                     | 104.5, 104.6          |
| TS17 | Overwrite        | Rule 4: writing into a later row moves the cursor past the block's cells on that row, any DECAWM   | 104.6                 |
| TS18 | Detection        | CPR probe: `w=2` moves the cursor 2 cells; `s=2` moves it 2 more                                   | 104.5, 104.6 (tests)  |
| TS19 | Cursor movement  | Movement stays in single cells; the cursor may sit on any cell inside a block                      | 104.6 (test)          |
| TS20 | Cursor movement  | After a multicell, the cursor moves `s*w` cells right on the same row                              | 104.5, 104.6          |
| TS21 | Cursor movement  | Should draw a large cursor covering the block (block: all cells; bar: first column; and so on)     | 104.14                |
| TS22 | Editing controls | ICH erases multi-line blocks meeting row `y` at `x` and beyond, and single-line blocks it splits   | 104.7                 |
| TS23 | Editing controls | DCH, by the same rule as ICH                                                                       | 104.7                 |
| TS24 | Editing controls | ECH erases every block meeting the erased cells                                                    | 104.7                 |
| TS25 | Editing controls | ED erases every block meeting the erased region; ED 22 first copies blocks into the history        | 104.8                 |
| TS26 | Editing controls | EL behaves as ECH                                                                                  | 104.7                 |
| TS27 | Editing controls | IL erases blocks split at line `y`, and blocks split at the bottom of the screen afterwards        | 104.8                 |
| TS28 | Editing controls | DL erases every block meeting the deleted lines                                                    | 104.8                 |
| TS29 | Splitting text   | The cell-splitting algorithm (UAX 29 C1-1 plus the width classes, Unicode 17)                      | Task 134 (complete)   |
| TS30 | Splitting text   | VS15, VS16 and SARA AM / LAO AM never resize a cell with an explicit width or a scale above 1      | 104.5                 |

The spec says nothing about the following, so each has a ruling, a decision or a question:

- REP: decided in the Design.
- Scroll regions: Q104.4.
- DECLRMM: Q104.5.
- DECDWL and DECDHL: Q104.6.
- Reflow: Q104.7 (differs from kitty: F104.11).
- IRM: Q104.8.
- A block that fits the screen but reaches below its bottom row: F104.8.
- Invalid metadata, empty text and `w = 0` splitting: F104.1, F104.2 and F104.5.
- The alternate screen, RIS and DECSTR need nothing extra, because blocks are cells.
- Backspace is cursor movement (TS19).

Coverage: 30 requirements. TS29 is met by Task 134; the other 29 map to subtasks. Deviations
from kitty (104.1): TS2, TS6, TS21, TS27 and reflow, each marked. Any answer to Q104.2–Q104.8 that departs from kitty's observed behaviour (104.1)
is recorded as "(differs from kitty)".

**Questions for the maintainer (Task 104).**

- **Q104.1 — Rendering scope.** Should this task render everything (integer scale, fractional
  scale and alignment), or ship width plus integer scale and leave fractional rendering to a
  follow-up? *Recommendation:* everything here. Glyph geometry is already `f32`, `GlyphKey`
  carries a size, and DECDHL proves the row-slice technique. 104.2 confirms that the atlas can
  hold 7× glyphs before 104.12 starts.
- **Q104.2 — Text wider than `w` cells.** Shrink it uniformly until it fits, or truncate it at
  the block edge? The spec allows either. *Recommendation:* shrink it, which keeps all the text
  legible.
- **Q104.3 — Text over 4096 bytes, or text that is not escape-safe UTF-8.** *Recommendation:*
  ignore the whole sequence and draw nothing, unless 104.1 shows that kitty draws a prefix, in
  which case follow kitty. The cap is enforced at the OSC layer, so an over-long body is never
  buffered.
- **Q104.4 — Scrolling that would split a block.** This covers SU, SD, LF, IND and RI inside a
  DECSTBM or DECSLRM region smaller than the screen. *Recommendation:* before such a scroll,
  erase the blocks that cross the region's edges. A full-screen scroll moves blocks intact, and
  partly into the scrollback, as ED 22 does.
- **Q104.5 — DECLRMM.** *Recommendation:* the left-to-right margin span is the line for the fit,
  wrap and back-up rules (TS11–TS13). A block wider than that span is discarded.
- **Q104.6 — DECDWL and DECDHL.** kitty has neither, so there is no tie-breaker.
  *Recommendation:*
  - A sequence with `s > 1` on a row that is not `LineWidth::Normal` is ignored.
  - `s = 1` behaves like a wide character in logical columns, doubled on screen.
  - Setting DECDWL or DECDHL on a row erases any `s > 1` block that touches it.
- **Q104.7 — Width-changing reflow.** *Recommendation:* a block survives if every one of its
  rows keeps the block's cells in the same columns after reflow. Otherwise it is erased. A block
  wider than the new width is dropped (TS11).
- **Q104.8 — IRM.** *Recommendation:* in insert mode, an OSC 66 sequence inserts `s*w` blank
  cells on each row it covers, applying ICH's erase rule, and then draws.
- **Q104.9 — 134.C28, tall stacked marks clipped at the cell.** *Recommendation:* close 134.C28
  as documented behaviour.
  - Unscaled cells keep clipping at the cell. Overflow into the row above cannot be bounded by
    row-epoch damage.
  - A multicell's glyphs are clipped to the block, slice by slice.
  - Programs that need tall stacks can use `s=2`.
- **Q104.10 — Copying a block.** *Recommendation:* a selection, linear or rectangular, copies a
  block's text once, and only if it includes the block's top-left cell. Otherwise it copies
  nothing for that block. A block whose top row has been evicted copies nothing.
  **Revised 2026-12-20 after the visual run (maintainer, 104.C30):** a selection, linear or
  rectangular, that covers any cell of a block includes the whole block. Its text is copied
  once, where the selection first reaches the block in reading order (the top-left cell, when
  that is selected), and the selection highlight covers the
  block's whole rectangle. A block whose top row has been evicted still copies nothing. Kitty's
  documentation does not describe how it selects multicell characters.
- **Q104.11 — Task 103's extra cursors on block cells.** *Recommendation:* they stay per cell.
  The multiple-cursors protocol addresses cells, so the large-cursor rule (TS21) applies to the
  main cursor only.

**Maintainer rulings (Task 104), 2026-12-19.** Every recommendation is accepted: R104.1–R104.11
each adopt the recommendation of Q104.1–Q104.11 above, as written. R104.9 closes 134.C28 as
documented behaviour. Where 104.1 finds that a ruling departs from kitty's observed behaviour,
the requirement table marks it "(differs from kitty)".

**Order.**

- 104.1 and 104.2 are read-only and come first.
- 104.3 (parser, in `freminal-common` and `ansi_components/`) and 104.4 (cell model, in
  `freminal-buffer` and `cell_width.rs`) touch disjoint files and may run in parallel.
- 104.5 → 104.6 → 104.7 → 104.8 → 104.9 → 104.10 run strictly in order, because they share
  `freminal-buffer/src/buffer/`.
- 104.11 starts after 104.10, since both touch `flatten.rs`.
- 104.12 → 104.13 → 104.14 follow 104.11, in the GUI crate.
- 104.15–104.19 close the task.

**Performance gate (maintainer, 2026-12-19).** Every subtask that touches a hot path (104.4–104.14)
gets its own before/after run against a scratch copy of the branch base (`47e012cf`, made with
`git archive`), with interleaved passes. Use the rows of `freminal-bench-table` that cover the
paths the subtask changes, and add a benchmark first where none covers a changed hot path. For
104.12–104.14 that includes the render and GL rows, with `--features frame-profiling` and the GL
measurement harness where the bench table names them.

- **The ordinary path matters most.** That is the path with no OSC 66 on screen. Any change over
  5 % on it is explained with a profile. Over 15 % is a stop.
- **Instruction counts settle noise.** When wall-clock runs are noisy (another task lead shares
  the machine), a fixed-work harness measured with `perf stat -e instructions:u` decides.
- **Memory.** `size_of::<Cell>()` (64) and `size_of::<CellRole>()` must not grow without the
  maintainer's sign-off, and ordinary rows' compact form stays byte-identical.
- **104.4's widened set:**
  - `buffer_row_bench` insert and flatten;
  - `bench_build_snapshot` (80x24 dirty, clean and partial) and
    `bench_build_snapshot_with_scrollback`;
  - `bench_idle_compaction_tick` and `bench_idle_compression_tick`;
  - `bench_compressed_block_round_trip` and `bench_scroll_into_compressed_region`;
  - `bench_lf_eviction_at_capacity` and `reflow_full_depth` (10k);
  - the parse and insert flood rows that write cells, ASCII and non-ASCII
    (`bench_parse_plain_text`, `bench_handle_incoming_data`, `bench_flood_pipeline`).

  104.15 re-runs the same set together with every other subtask's rows.
- **Records.** Each subtask's commit records its benchmark table in this section.

### 104.1 — Tie-breaker lookup (read-only)

- **Scope:** no code. The 0.51.1 spec, plus kitty's observable behaviour where the spec is
  silent (`freminal-kitty-protocol-work`: describe behaviour, copy nothing).
- **What:** answer each point, citing the spec text or describing kitty's behaviour, and record
  the answers as R104.1 onward in this section:
  1. Invalid metadata: out-of-range values, `d ≤ n` with `d ≠ 0`, `n > 0` with `d = 0`, unknown
     keys, malformed pairs, duplicate keys. Is the whole sequence ignored, or are values clamped?
  2. Empty text.
  3. Text with a control character.
  4. Text over 4096 bytes. Is a prefix drawn?
  5. `w = 0` with a leading combining mark and no previous cell, with wide characters, and with
     several graphemes.
  6. How kitty draws text that does not fit in `w` cells.
  7. A combining character arriving after a block (TS14), and which cell it attaches through.
  8. A block that fits the screen but reaches below the bottom row: does kitty scroll first?
  9. Scrolling inside margins across a block (feeds Q104.4).
  10. DECLRMM (Q104.5).
  11. Reflow on resize (Q104.7).
  12. IRM (Q104.8).
  13. DECAWM reset when `s*w` exceeds the width.
  14. Which cursor shapes kitty draws large on a block (TS21).
- **Stop:** if an answer contradicts the Design or a recommendation the maintainer has accepted.
- **Done (2026-12-19).** Spec read in full at `v0.51.1`; kitty's behaviour described from its
  source at that tag, prose only (clean room). The findings are numbered F104.N, because R104.N
  names the maintainer's rulings. Where a ruling departs from kitty, the ruling stands (maintainer,
  2026-12-19) and the departure is marked "(differs from kitty)" here, in the requirement map and
  in `KITTY_PROTOCOL_REFERENCE.md`'s differences list (104.17). The task lead decided the points
  that neither spec nor a ruling settles, following kitty as tie-breaker unless noted:
  - **F104.1 Invalid metadata (kitty followed).** An unknown key, a pair with no `=`, an empty or
    non-numeric value, or a number that does not fit a `u32` drops the whole sequence. A duplicate
    key: the last one wins. A parseable out-of-range value is clamped: `s` to 1–7, `w`, `n` and
    `d` to their maxima. `v` or `h` above 2 is clamped to 2 (differs from kitty, which treats 3 as
    top and right). An inconsistent fraction (`d ≤ n` with `d ≠ 0`, or exactly one of `n`, `d`
    zero) is kept as "no fraction" and changes nothing.
  - **F104.2 Empty text, or metadata with no text field** (`66;s=2`, legacy `66;dark`): nothing
    is drawn and the cursor does not move. Matches kitty.
  - **F104.3 Control characters and ill-formed UTF-8.** R104.3 holds: the whole sequence is
    ignored. Kitty strips C0, DEL and C1 and drops ill-formed bytes, then draws the rest; that is
    not a prefix of the text, so R104.3's "follow kitty if it draws a prefix" clause does not apply
    (differs from kitty). *Correction (104.18b):* by the time the text reaches the parser, the OSC
    layer has already stripped C0 and DEL, so `66;;a\x01b` draws "ab", as kitty does. Only C1
    and ill-formed UTF-8 drop the sequence.
  - **F104.4 Text over 4096 bytes.** R104.3 holds: the OSC layer refuses the body and nothing is
    drawn. Kitty enforces no 4096-byte limit (only its 256 KiB escape-code cap), and for `w ≠ 0`
    keeps only the first 24 code points of any text, however short; that is a storage limit, not a
    response to the 4096-byte rule (differs from kitty). freminal keeps up to 4096 bytes of a
    `w ≠ 0` text and shrinks it to fit (R104.2).
  - **F104.5 `w = 0` splitting (kitty followed; Design amended).** The text is segmented on its
    own, with no previous cell: a leading zero-width code point is discarded and never attaches
    to the cell before the cursor. Each cluster becomes an `s × natural width` by `s` block;
    zero-width clusters are skipped. This applies to the `s = 1`, `w = 0`, no-fraction shortcut
    too, so it segments with no previous cell before inserting. The Design's "with the cell before
    the cursor as the previous cell" is replaced by this. Dropping a leading mark differs from the
    text of the spec's rule 1 (R104.12; differs from spec text).
  - **F104.6 Text wider than `w` cells.** R104.2 holds: shrink uniformly. Kitty lays the glyphs out
    at full size and clips the excess (differs from kitty; the spec allows either).
  - **F104.7 Combining character after a block (TS14).** The previous cell is the block's
    rightmost top-row cell; the mark is appended to the block's text (every row's text cell is
    updated). A mark whose previous cell is a lower row of a block is discarded. Matches kitty.
    **VS15 (spec, corrects TS30):** the spec gates VS15 only on an explicit `w`, so VS15 after a
    natural-width two-wide block halves it at any scale (`2s` columns become `s`, the right half
    becomes blank). VS16 and SARA AM / LAO AM never widen a block with `s > 1` or an explicit `w`.
    Discarding a mark after a lower row differs from the text of the spec's rule 1 (R104.13;
    differs from spec text). A
    selector that arrives in a later write widens a one-column `s = 1` block of natural width,
    with or without a fraction, exactly as a single write does (R104.15, fixed by 104.C11).
  - **F104.8 Block reaching below the bottom row (kitty followed).** Before drawing, a block is
    discarded if `s*w` exceeds the line (R104.5) or `s` exceeds the height of the scroll region
    the cursor is in (the screen height when there is none). Otherwise the region scrolls up by
    the number of missing rows, the block is drawn with its top row on the cursor's (moved-up)
    row, and the cursor ends on that top row, `s*w` columns right.
  - **F104.9 Scrolling (R104.4).** Partial regions match kitty: blocks crossing a region edge are
    erased. Full-screen scroll up moves blocks intact, partly into the scrollback (matches kitty).
    At the bottom screen edge (SD, RI or IL pushing rows of a block off the bottom), freminal erases
    the block at once, as TS27 says for IL. Kitty leaves it drawn, clipped, and erases it when the
    next line scrolls in (differs from kitty).
  - **F104.10 DECLRMM.** kitty has no left/right margins; R104.5 stands with no tie-breaker.
  - **F104.11 Reflow.** R104.7 holds. Kitty relocates whole blocks during rewrap and drops only
    blocks wider than the new width or torn (differs from kitty).
  - **F104.12 IRM.** Matches R104.8: kitty inserts `s*w` blank cells on each covered row with
    ICH's erase rule, after any scrolling, then draws.
  - **F104.13 DECAWM reset.** A block wider than the line is discarded; otherwise the cursor backs
    up to `width − s*w` and draws by the overwrite rules. Matches kitty.
  - **F104.14 Large cursor (TS21, spec followed).** The cursor is drawn large on any cell of a
    block, as the spec says; kitty does so only on the top-left cell (differs from kitty). Block:
    every cell. Bar: the first column of every row. Underline: under the bottom row, full width.
    Hollow (unfocused): the outline of the whole block (differs from kitty, which draws one cell).
  - **F104.15 REP.** OSC 66 never updates `last_graphic_char`. Matches the Design and kitty.
  - **F104.16 Attributes.** The current SGR attributes go to every cell of the block; backgrounds
    stay per cell. Text extraction reads only the origin cell (matches R104.10).
  - **F104.17 Editing controls.** ICH, DCH, ECH, EL, ED and DL match TS22–TS28. IL at the true
    screen bottom: see F104.9.

### 104.2 — Code audit (read-only)

- **Scope:** no code; read only.
- **What:** record, with file and line, the following. 104.4–104.10 take their exact file lists
  from these findings.
  - Whether `GlyphAtlas` (`atlas.rs`, its `max_size`) can hold a glyph at 7× the base size, and
    a two-column one at 14× the cell width, and what happens when it cannot.
  - How `ClusterTable` behaves for a 4096-byte entry and when its total caps are reached.
  - `size_of::<Cell>()` and `size_of::<CellRole>()` with a `NonZeroU32` payload (from the type
    layouts).
  - Every `match` on `CellRole` and every place that assumes `columns() <= 2` or one row per
    glyph. That includes reflow (`resize_and_alt.rs:648`), selection and `extract_text`
    (`flatten.rs:2538`), search, URL detection, `flatten_row`, the compact form, and `Row`'s
    wide-overwrite clean-up (`row.rs:650`).
- **Stop:** if the Design's cell model cannot work. For example, if the atlas cannot hold
  scaled glyphs without a design change.
- **Done (2026-12-19).** The cell model works without an architectural change. Findings, with the
  task lead's decisions:
  - **Atlas.** `GlyphAtlas::default()` is 1024 growing to 4096 (`atlas.rs:175`). `GlyphKey::size_px`
    is passed to swash (`atlas.rs:382`), so no new key field is needed; `emit_glyph_instance`
    hard-codes `rasterization_ppem()` (`vertex.rs:1428`). A 7× glyph at 12 pt ×2 is about
    224×280 px, which fits. But `insert_rasterized` (`atlas.rs:443-485`, and
    `insert_rasterized_raw` at `:633`) evicts one LRU shelf and retries, and reaches `try_grow`
    only when no shelf exists, so a glyph taller than every shelf is dropped silently each frame
    (`vertex.rs:1438`). Pre-existing: recorded as **104.C1**, fixed in 104.12.
  - **ClusterTable.** `intern` refuses a text over `MAX_CLUSTER_BYTES` (256) and when the 1 MiB
    or 65,536-entry total would be passed (`cluster_table.rs:97-117`); the table never shrinks.
    4096-byte entries under the shared budget would starve ordinary clusters after 256 distinct
    texts. **Decision:** multicell text gets its own interning entry point and its own byte budget,
    `MAX_MULTICELL_TABLE_BYTES = 256 KiB`, counted separately from the 1 MiB; the entry-count cap
    is shared. `TChar::from_cluster`'s U+FFFD fallback is not used for it: a refusal discards the
    sequence (Design).
  - **Sizes.** `Cell` is 64 bytes (`TChar` 16, `FormatTag` 40, `CellRole` 1, `WidthSource` 1;
    asserted at `compact_row.rs:961`). A `NonZeroU32` payload has one niche, not the three the
    unit variants need, so `CellRole` would be 8 bytes and `Cell` 72. **Decision:**
    `MulticellGeometry` is a 4-byte packed value whose first byte is a `#[repr(u8)]` scale enum
    (1–7) and whose other three bytes hold `w`, `n`, `d`, `v`, `h`, `dx` and `dy` (exactly 24
    bits). The scale byte's spare values give `CellRole` its niche, so `CellRole` is 4 bytes and
    `Cell` stays 64, asserted in tests.
  - **`CellRole` sites.** Only three exhaustive matches (`cell.rs:35`, `compact_row.rs:132`,
    `:150`); everything else uses `is_head`, `is_continuation` and `columns`, so a multicell cell
    silently behaves as narrow until each site is handled. Sites by subtask:
    - 104.4: `cell.rs:34-198`; `compact_row.rs:46, 66, 119-162, 210, 232-297, 339-413` (runs keep a
      geometry-free class; the side vector is zipped and its decoded count bounded).
    - 104.5–104.6: `row.rs:650-693` (`cleanup_wide_overwrite`, the overwrite choke point),
      `:702`, `:846-1000`; `buffer/mod.rs:688, 717, 734, 1012, 1209`; `attach.rs:106-151`,
      `:198-224`; `terminal_handler/mod.rs:994, 1004, 1038` (REP), `:1122` (IRM);
      `unicode_cells/mod.rs:368` (TS30 gate).
    - 104.7–104.8: `row.rs:718-796, 1004-1402` (the erase, insert and delete primitives);
      multi-row erasure is orchestrated in `Buffer` (`lines.rs`, `erase.rs`, `scroll.rs`,
      `set_cursor_line_width`), since rows cannot see each other.
    - 104.9: `resize_and_alt.rs:648-719` (`reflow_to_width`), `row.rs:535-562`.
    - 104.10: `flatten.rs:2346-2355, 2538-2608, 2637-2724, 2804`.
    - 104.11: `flatten.rs:96-157, 444-465, 781-820, 1253-1290, 1977-1995, 2315-2420`,
      `buffer/mod.rs:1590` (`tags_same_format`); `interface.rs:55-62, 467, 508, 627, 1258,
      1428-1458`; `snapshot.rs:175, 574, 716-768`.
    - GUI width readers (`coords.rs`, `view_state.rs`, `search.rs`, `input.rs`,
      `extra_cursors.rs`, `shaping.rs`) work unchanged with a column count at `dx == 0` and the
      other cells skipped.
  - **OSC.** OSC 66 maps at `osc.rs:122/196/1031` and is dropped by `warn_unimplemented_osc`
    (`ansi_components/osc.rs:976-995`). The existing tests are `ansi_components/osc.rs:1298`,
    `:1873` and `terminal_handler/osc.rs:1662`. 66 is not in `is_structural_osc_number` and stays
    redacted. `OscLimit` needs a `TextSizing` arm in `max_bytes`, `for_body` and the match at
    `:532`.
  - **Renderer, for 104.13.** The box-drawing path is gated on `cell_width == 1`
    (`vertex.rs:1417`), colour emoji fit to the cell (`:1454-1489`) and fallback glyphs to the
    primary cell (`:1493`); each needs the block geometry.

### 104.3 — Types, parser and routing

- **Scope:**
  - `freminal-common/src/buffer_states/text_sizing.rs` (new) and its `mod` entry.
  - `freminal-common/src/buffer_states/osc.rs`: delete `ColorSchemeNotification`, add
    `OscTarget::TextSizing`.
  - The `AnsiOscType` enum, which gains `TextSizing(TextSizing, text)`.
  - `freminal-terminal-emulator/src/ansi_components/osc.rs`: an `OscLimit::TextSizing` variant,
    its `max_bytes`, `for_body` and `canonical_selector` arms, and the dispatch arm.
  - `ansi_components/osc_text_sizing.rs` (new).
  - The three existing OSC 66 tests (Activation).
  - `fuzz/fuzz_targets/string_caps.rs` (a cap arm).
- **What:**
  - Split the body at the first `;` after `66`. The metadata comes before the next `;` and the
    text after it, and the text may itself contain `;`. Tokenise the metadata with
    `key_value::tokenize(.., KeyValueSeparator::Colon, MAX_TEXT_SIZING_KEYS)`.
  - Validate per TS2, TS3 and R104.
  - Caps: `MAX_TEXT_SIZING_TEXT_BYTES = 4096`; `MAX_TEXT_SIZING_METADATA_BYTES = 256` (the
    longest valid metadata is under 40 bytes, so the rest is headroom for unknown keys);
    `MAX_OSC_TEXT_SIZING_BYTES` is their sum plus the selector.
  - The handler ignores the new output until 104.5. A debug log carries the lengths only, never
    the text.
- **Tests:**
  - Each key at its bounds and one past them.
  - Every 104.1 invalid case.
  - The first-`;` split.
  - Empty text, a control character in the text, and text of 4096 and 4097 bytes (Q104.3).
  - `66;dark` produces no cells.
  - A log-capture test that no OSC 66 text reaches any log line (replacing
    `unimplemented_osc_warn_omits_payload`'s OSC 66 use).
- **Done (2026-12-19).** `TextSizingText`'s `Debug` prints the length only; the parser lives in
  `osc_text_sizing.rs` (`MAX_TEXT_SIZING_KEYS = 16`, `MAX_OSC_TEXT_SIZING_BYTES = 4356`, raised
  to 4370 by 104.C24 R11).
  `warn_unimplemented_osc` had no other caller and is deleted, with
  `unimplemented_osc_warn_omits_payload`; `osc_66_text_reaches_no_log_line` replaces it. Note: the
  OSC layer already strips C0 and DEL bytes from every OSC body, so through the byte stream only a
  C1 control reaches the text check (and drops the sequence); C0 and DEL are tested on the parser
  function. Parser benchmarks (`bench_parse_osc_heavy`, `bench_parse_plain_text`, four
  interleaved passes against the base): every row within −5 % to −0.3 %.

### 104.4 — Cell model

- **Scope:**
  - `freminal-common/src/buffer_states/text_sizing.rs` (`MulticellGeometry`).
  - `freminal-buffer/src/cell.rs` (`CellRole::Multicell`).
  - `freminal-buffer/src/compact_row.rs` (role value 3, the `multicell` vector).
  - `freminal-common/src/buffer_states/cluster_table.rs` (multicell interning under
    `MAX_MULTICELL_TEXT_BYTES`).
  - Every `CellRole` match that 104.2 listed, made exhaustive.
  - `fuzz/fuzz_targets/compact_row.rs`.
- **What:** the Design's cell model and text storage. No behaviour changes: nothing produces a
  multicell yet.
- **Tests:**
  - The compact round trip with geometry, on rows with and without blocks.
  - An ordinary row's compact form is byte-identical to before.
  - Size assertions for `Cell` and `CellRole`, documenting the size 104.2 measured.
  - Interning a 4096-byte text, and refusal when the table is full.
  - The `compact_row` fuzz target generates geometry.
- **Benchmark:** `buffer_row_bench` insert and flatten rows, before and after
  (`performance-benchmarks`). The unscaled path must stay within 15 %. Widened by the maintainer
  (see "Performance gate" above).
- **Done (2026-12-19).**
  - **Layout.** `MulticellGeometry` is 4 bytes: a scale enum byte plus 24 packed bits (`width` in
    scaled cells 1–7, `n`, `d`, `v`, `h`, `dx`, `dy`). `CellRole` is 4 bytes, `Cell` stays 64, and
    ordinary compact rows are byte-identical (hard-coded byte test). Compact class runs hold the
    packed class byte, so geometry goes in the `multicell` side vector. Multicell text has its own
    256 KiB budget (`intern_multicell`).
  - **Two regressions fixed before commit.** Both were found by fixed-work harnesses measured with
    `perf stat -e instructions:u` against the base:
    - The insert path ran +16 % (ASCII) and +24 % (CJK) instructions because a larger
      `CompactRow::to_row` stopped `Row::cells_vec_mut` being inlined into
      `insert_clusters_with_limit`. Fixed with `to_row` `#[cold] #[inline(never)]`; the
      fragility is 104.C2.
    - Decompressing CJK and emoji rows took +50–63 % cycles from a store-forwarding stall:
      building a 4-byte `CellRole` per class run. Fixed by keeping the class byte in the runs and
      unpacking only in `to_row` and `cells()`.
  - **Gate** (interleaved Criterion, minimum of 4–8 passes, base `47e012cf`; load varied
    because the Task 102 lead shared the machine):

    | Row                                                                     | Delta                              |
    | ----------------------------------------------------------------------- | ---------------------------------- |
    | `buffer_insert_chunks` (5 corpora), `buffer_insert_large_line`          | −1.7 % to +1.6 %                   |
    | `bench_visible_flatten/visible_200x50`                                  | −0.7 %                             |
    | `bench_compressed_block_round_trip` compress and decompress (10 rows)   | −5.3 % to +1.6 %                   |
    | `bench_scroll_into_compressed_region` (2 rows)                          | −10.4 %, −3.8 %                    |
    | `bench_lf_eviction_at_capacity` (4 rows)                                | −5.9 % to +2.1 %                   |
    | `reflow_full_depth` (9 rows)                                            | −6.8 % to +1.2 %                   |
    | `bench_idle_compaction_tick/compact/1024`                               | +2.9 % (low cluster: 871 → 896 µs) |
    | `bench_idle_compression_tick/compress/4096`                             | bimodal; see below                 |
    | `bench_build_snapshot` (8 rows), `bench_build_snapshot_with_scrollback` | −3.9 % to +0.9 %                   |
    | `bench_parse_plain_text`, `bench_handle_incoming_data` (10 rows)        | −5.3 % to +0.6 %                   |
    | `flood_pipeline/seq_batch1`, `seq_batch64`                              | +0.6 %, −0.4 %                     |

    `bench_idle_compression_tick` read anywhere from −18 % to +22 % across runs. A fixed-work
    harness settles it: the tick itself is −0.8 % instructions and about +4 % cycles (noisy, +1
    to +8 %), and the setup (insert plus full compaction) is +3 %. Instruction counts for the
    insert path: ASCII +1.0 %, CJK −0.03 %.

### 104.5 — Single-row multicells (the width-only gate)

- **Scope:**
  - `terminal_handler/text_sizing.rs` (new) and one dispatch arm in `terminal_handler/osc.rs`.
  - `freminal-buffer/src/buffer/mod.rs` (`insert_multicell`, and overwrite rules 2 and 3 in
    `insert_clusters`).
  - `freminal-buffer/src/row.rs`.
  - `freminal-common/src/buffer_states/unicode_cells/mod.rs` (TS30: gate the width effects on
    the scale too).
  - Tests: a new `freminal-terminal-emulator/tests/text_sizing.rs`.
- **What:**
  - `s = 1` with `w = 0` plus a fraction, and with `w ≠ 0`.
  - TS11–TS13 for a single row.
  - Overwrite rules 2 and 3, both for a multicell written over a multicell and for ordinary
    text written over one.
  - TS20: the cursor advance.
  - REP is not updated (Design).
  - IRM per Q104.8.
  - Any `s > 1` sequence is ignored whole (the staging gate).
- **Tests:**
  - The spec's `w=1` examples and `cool- w=2:🐈`.
  - The CPR probe: `w=2` moves 2 cells, and `s=2` does not move the cursor yet.
  - Wrap and back-up at the right edge, and discard when `w` exceeds the width.
  - Each overwrite rule.
  - VS16, VS15 and SARA AM leave explicit-width cells alone.
  - REP after OSC 66 repeats the earlier character.
  - IRM.
- **Done (2026-12-19).** `Buffer::insert_multicells` lives in the new `buffer/multicell.rs`, and
  the handler in `terminal_handler/text_sizing.rs`.
  - Rules 2 and 3 apply inside `Row::cleanup_wide_overwrite`, the one choke point every overwritten
    cell passes. That covers ordinary text, blocks and wide continuations. Rule 2 erases to the
    erase tag (current background); rule 3 keeps each cell's own tag. Trailing-blank trimming no
    longer drops block cells.
  - The scale gate is `Segmenter::segment_scaled`, so 104.6 feeds the scale in.
  - A mark that would attach to a block is dropped until rule 1 (`TODO(104.6)` in `attach.rs`).
  - 104.C2 is done: `cells_vec_mut` and `ensure_live` are `#[inline]`, and decompaction is a cold
    out-of-line function. The insert loop also takes one borrow of the cell vector and skips the
    clean-up call for narrow cells.
  - Tests: 26 end-to-end (`tests/text_sizing.rs`), 11 buffer and 3 segmenter. Break-checks made the
    attach-guard, staging-gate and rules 2/3 tests fail.
  - **Gate:** the fixed-work harness against the base, in instructions: ASCII insert +0.47 %, CJK
    insert −1.43 %, overwrite −15.6 %. Criterion (minimum of 4–6 interleaved passes):

    | Row                                                              | Delta            |
    | ---------------------------------------------------------------- | ---------------- |
    | `buffer_insert_chunks` (5 corpora), `buffer_insert_large_line`   | +0.1 % to +2.7 % |
    | `bench_cursor_ops/cup_then_data_24x80`                           | +2.8 %           |
    | `bench_lf_heavy`, `bench_lf_heavy_bce`                           | −0.6 %, −4.2 %   |
    | `bench_visible_flatten/visible_200x50`                           | −0.3 %           |
    | `bench_handle_incoming_data` (5 corpora)                         | −4.0 % to −0.2 % |
    | `bench_parse_cup_writes`, `bench_parse_bursty`                   | −0.4 %, −0.3 %   |
    | `bench_insert_text_over_images/full_screen_8_placements`         | +0.1 %           |
    | `flood_pipeline/seq_batch1`, `seq_batch64` (6 passes)            | +2.5 %, +0.7 %   |

### 104.6 — Multi-row blocks

- **Scope:** the same files as 104.5, plus `freminal-buffer/src/buffer/attach.rs` (rule 1).
- **What:**
  - `s > 1`: the lower rows of a block, and discard when the block is taller than the screen.
  - Behaviour at the bottom of the screen, per 104.1 point 8.
  - Rule 4: skip past the block's cells on a later row, whatever DECAWM says.
  - Rule 1: a combining character attaches to the block.
  - Rules 2 and 3 for multi-row blocks.
  - The staging gate is removed.
- **Tests:**
  - The spec's quickstart examples (`s=2`, `s=3`, `n=1:d=2`, `n=1:d=2:w=1`).
  - The CPR probe: `s=2` now moves 2 more cells.
  - The cursor placed inside a block by CUP (TS19).
  - Rule 4 with DECAWM on and off.
  - Rule 1.
  - The bottom-of-screen case.
  - A block taller than the screen is discarded.
- **Done (2026-12-19).** `buffer/multicell.rs` places a block in a bounded loop:
  1. fit the top row;
  2. make room below (F104.8: scroll the cursor's region up by the missing rows, or move the
     block up when the cursor is below the region);
  3. skip past lower-row block cells (rule 4);
  4. draw.

  The rest:
  - Rules 2 and 3 on tall blocks are `tear_tall_blocks`, guarded by a per-row `TallBlocks` marker
    so ordinary rows pay one comparison. Ordinary text applies rule 4 in `insert_clusters`; with
    no room it wraps even with DECAWM reset.
  - Rule 1 is `attach_to_block`, with VS15 halving a natural two-wide block on every row.
    `PrevCell` gets only the block text's last grapheme (`attach_tail`), so marks join text of up
    to 4096 bytes; a refused intern drops the mark and keeps the block.
  - IRM opens `s*w` cells on each row through `erase_blocks_for_insert`, which 104.7 reuses.
  - `s > 1` on a DECDWL/DECDHL row is discarded (R104.6). One corner: if a wrap has already
    scrolled, that scroll stays.
  - Tests: 28 new end-to-end, 3 rewritten; break-checks for rule 1, rule 4, the bottom scroll and
    the tall tear each made tests fail.
  - **Regressions from 104.4 found by this gate and fixed here.**
    - `bench_region_scroll` was +10–15 %. Bisected to 104.4: `size_of::<Row>()` grew from 128 to
      152 when `CompactRow` gained a `Vec`, and the 4-byte role made per-cell clones dearer.
      Fixed: `CompactRow::multicell` is `Option<Box<..>>` (`Row` is 128 again, asserted), and
      `scroll_slice_up`/`down` move rows by `swap` instead of cloning them. The swap gives the
      same result and is faster than base.
    - `compress/256` (ASCII) was +12.6 % from code alignment of the per-cell push loop in
      `write_bytes`. Fixed with a bulk path for all-ASCII rows (byte-identical, tested); see
      104.C3.
  - **Gate.** The fixed-work harness against the base, in instructions: ASCII insert +0.58 %,
    CJK −1.3 %, overwrite −15 %. Criterion, minimum of 4 interleaved passes (ASLR on; PSI from
    0.2 to 1.6 for the first run, 1.0 to 1.5 for the re-runs):

    | Row                                                             | Delta                                     |
    | --------------------------------------------------------------- | ----------------------------------------- |
    | `bench_region_scroll` (7 rows)                                  | −76 % to −42 %                            |
    | `compress/256` (ASCII; re-run after the fix, 6 alternated runs) | about −25 %                               |
    | other `bench_compressed_block_round_trip` rows                  | −8 % to +2.4 %                            |
    | `bench_idle_compaction_tick`                                    | −34 % (bimodal)                           |
    | `bench_lf_eviction_at_capacity` (4 rows; prompts re-run)        | −3.6 % to +2.3 %                          |
    | `bench_scroll_into_compressed_region`                           | −11.2 %, −4.3 %                           |
    | `buffer_insert_chunks` (5 corpora)                              | −0.4 % to +2.8 %                          |
    | `reflow_full_depth/compressed` (3 rows)                         | −7.3 % to −2.6 %                          |
    | `bench_build_snapshot` (8 rows; `partial_dirty` re-run: −0.6 %) | −2.5 % to +2.2 %                          |
    | `flood_pipeline/seq_batch1`, `seq_batch64` (batch1 re-run)      | +0.5 %, +0.2 %                            |
    | `bench_lf_heavy_bce`                                            | bimodal (page faults), same modes as base |

    104.15 re-checks the bimodal rows with ASLR off (`setarch -R`, orchestrator 2026-12-19).

### 104.7 — In-line edits: ICH, DCH, ECH, EL

- **Scope:**
  - `freminal-buffer/src/buffer/lines.rs` (`insert_spaces`, `delete_chars`).
  - `freminal-buffer/src/buffer/erase.rs` (`erase_chars`, `erase_line_*`).
  - `freminal-buffer/src/row.rs` (the row primitives 104.2 named).
  - Tests.
- **What:** TS22, TS23, TS24 and TS26. Erasing a block clears its cells on every row it covers,
  so every one of those rows re-flattens.
- **Tests:**
  - For each control: a block split at `x`; a block split at `x + n - 1`; a multi-line block
    meeting the row; and an untouched block left alone.
  - Erasure reaches the block's other rows.
  - BCE on the erased cells.
- **Done (2026-12-19).** `erase_blocks_for_shift` (ICH and DCH, also used for IRM) and
  `erase_blocks_in_range` (ECH and EL) in `buffer/multicell.rs`. Tall blocks are erased on every
  row they cover with the erase tag, and every changed row is marked dirty.
  - IRM now follows ICH's full rule, as kitty does. Under DECLRMM, ICH and DCH also erase a block
    that straddles the right margin. EL keeps its existing behaviour: it ignores DECLRMM and
    selective erase.
  - The per-row marker is now `RowBlocks { Absent, SingleRow, Tall }`. It only rises while the
    row lives, and `CompactRow::to_row` derives it from the geometry table, so compact bytes are
    unchanged. Every block gate compares the marker first, and `trim_trailing_blanks` skips its
    multicell test on `Absent` rows.
  - The row shift loops in ICH and DCH move cells by `swap` instead of clone-and-assign, with the
    same result.
  - Tests: 36 end-to-end, plus unit tests for the marker after compaction, compression and reflow.
    Break-checks failed 11 to 24 tests each.
  - **Gate.** Fixed-work harness `ops_*` modes (100-column rows with no blocks, 7.68 M calls),
    pinned cycles and instructions against the base (PSI 0.0):

    | Mode                    | Cycles                   | Instructions             |
    | ----------------------- | ------------------------ | ------------------------ |
    | ascii / cjk / overwrite | +2.6 % / −1.5 % / −8.1 % | +0.6 % / −1.3 % / −15 %  |
    | ICH                     | −37.5 %                  | −26 %                    |
    | DCH                     | +2.6 %                   | +8.2 %                   |
    | ECH                     | +4.9 %                   | +4.2 %                   |
    | EL 0 / EL 1 / EL 2      | +5.5 % / +5.2 % / +1.1 % | +2.1 % / +4.5 % / +0.9 % |

    EL 0 and EL 1 were already +5 % in cycles before 104.7 (the step came with 104.4). 104.7's own
    cost is a row lookup plus a marker compare, 2–3 cycles per call. See 104.C4. Criterion
    (2 passes, ASLR off, PSI 0.0 to 2.2): `bench_erase_display*` −3.8 % to +0.7 %;
    `cup_then_data_24x80` +3.7 % (a path 104.7 does not touch).

### 104.8 — Lines, screen, scrolling and line attributes

- **Scope:**
  - `freminal-buffer/src/buffer/lines.rs` (IL, DL).
  - `erase.rs` (ED 0/1/2/3/22).
  - `freminal-buffer/src/buffer/scroll.rs` (scrolling within margins, per Q104.4).
  - The DECDWL/DECDHL setters (per Q104.6).
  - Tests.
- **What:** TS25, TS27 and TS28, plus Q104.4, Q104.5 and Q104.6 as ruled.
- **Tests:**
  - ED regions that meet blocks.
  - ED 22 moves blocks intact into the scrollback.
  - IL and DL splits per the 0.51.1 text.
  - A partial-region scroll erases torn blocks; a full-screen scroll keeps them.
  - DECLRMM fit and wrap.
  - DECDWL and DECDHL interplay.
- **Done (2026-12-19).** The helpers live in `buffer/multicell.rs`.
  - `erase_blocks_torn_by_scroll` handles SU, SD, LF, IND, RI and the wrap scroll in a partial
    region. A full-screen scroll up is exempt; a full-screen scroll down erases a block pushed
    partly off the bottom.
  - `erase_blocks_torn_by_lines` handles IL and DL, and `erase_blocks_crossing_margins` the
    partial DECLRMM case.
  - ED 0/1/2 erase every block meeting the region. ED 22 needed no change: the old screen passes
    into the scrollback with its blocks intact, which a test confirms.
  - Setting DECDWL or DECDHL erases the `s > 1` blocks on that row.
  - One history rule for every block erasure (ED, editing controls, IRM, DECDWL, scrolls,
    overwrites): only the block's rows on the screen are erased, and scrollback rows are never
    edited or decompacted. The clamp lives in `blank_tall_block`.
  - Every gate compares the `RowBlocks` marker on the rows that can matter (the rows leaving
    and the opposite edge row) and keeps the rest out of line.
  - Tests: 57 end-to-end plus unit tests; break-checks failed 1 to 9 tests each.
  - **Gate.** Callgrind driver (exact Ir, full stack, 100×30, no blocks) against `ec4a22be`:
    IL +0.37 %, DL +0.34 %, SU +0.38 %, SD +0.47 %, LF in a region +0.53 %, RI +0.41 %, ED 0/1/2
    +1.34 % / +1.26 % / +1.66 %, DECDWL +0.51 %; insert, ICH/DCH/ECH/EL, full-screen LF,
    compaction, reflow and snapshot 0.00 %. The buffer-level harness puts IL, DL and SD in a
    partial region at +2.0 % to +2.65 % instructions: two row lookups and marker compares, 25 to 45
    instructions per call. All of them stay 32 % to 46 % faster than the base. Criterion (3 passes,
    ASLR off, PSI 0.9 to 1.9): `bench_region_scroll`, `bench_lf_heavy` and
    `bench_lf_eviction_at_capacity` within −3.8 % to +2.2 %.

### 104.9 — Resize and reflow

- **Scope:** `freminal-buffer/src/buffer/resize_and_alt.rs` (`reflow_rows`), its tests, and
  `reflow_remap.rs` if a block's rows need remapping.
- **What:** TS11 on resize, and Q104.7 as ruled.
- **Tests:**
  - Shrinking below a block's width or height drops it.
  - A block whose rows keep their columns survives a width change.
  - A block whose line rewraps is erased.
  - Behaviour on the alternate screen.
- **Done (2026-12-19).** The resize-time helpers live in the new `buffer/multicell/resize.rs`
  (`multicell.rs` became a directory module).
  - In a width-changing reflow (scrollback included), a block survives only if every cell keeps
    its column, its rows land on consecutive new rows in order, and it fits. Otherwise it is
    erased on every row, to default blanks (reflow never erases with the current background).
  - On any resize of either screen, a block larger than the new screen in either dimension is
    erased wherever it is. Compressed rows are decompressed only where a block sits.
  - On the alternate screen, a width shrink erases blocks crossing or beyond the new edge, and
    a height shrink erases a block split by the dropped rows. The parked screens go through the
    same path. A primary height change is a scroll and keeps blocks.
  - Lines whose rows are all `Absent` take the old code path. `ReflowRemap` is unchanged:
    blocks are cell content, not anchors.
  - **Bug found and fixed:** `row_is_blank_by_content` counted a block of spaces as blank
    padding, so a resize could drop its rows. A row holding a block cell is now never blank.
  - Tests: 25 buffer and 3 end-to-end; break-checks failed 1 to 4 tests each.
  - **Gate.** Exact Ir against `fd47371b`: reflow ASCII +0.04 %, CJK +0.29 %, emoji +0.30 %,
    combining +0.05 %; compaction, insert and snapshot 0.00 %. Against the base, emoji reflow is
    +2.79 %, the `CellRole` residual 104.C5 explains. Criterion `buffer_resize` and
    `reflow_full_depth` (3 passes, ASLR off) were too noisy to read: PSI went from 1.2 to 8.6, and
    base rows were bimodal (`reflow_width_mixed` read 9.7 M and 17.0 M ns). 104.15 re-checks them.

### 104.10 — Copy, search and URL text

- **Scope:** `freminal-buffer/src/buffer/flatten.rs` (`extract_text`, `extract_block_text`), the
  search and URL-detection readers 104.2 listed, and tests.
- **What:** Q104.10 as ruled. Search and URL detection see a block's text once, at its top-left
  cell.
- **Tests:** a linear and a rectangular selection with and without the top-left cell; a block
  whose top row has been evicted; search finds text inside a block.
- **Done (2026-12-19).** `extract_text`, `extract_block_text` and `flatten_row` (which search and
  URL detection read) skip every block cell except the top-left one.
  - A selection copies a block once, and only if it includes the top-left cell. A block whose
    top row has been evicted copies nothing.
  - A search match inside a block maps to its top-left cell's column. The highlight covers the
    whole top row once 104.11 carries block widths. A URL inside a block is one link.
  - Rows marked `Absent` run the old loop. A local macro shares the loop body, because a single
    loop with a per-cell test cost +1.9 % Ir.
  - Until 104.11 adds block spans, the snapshot carries one character per block; blocks render
    only from 104.13.
  - Tests: 9 buffer, 3 end-to-end, 1 GUI search; break-checks failed 4 and 7 tests.
  - **Gate.** Exact Ir against `fea548a4`: `extract_text` linear and rectangular (ASCII, CJK)
    +0.03 % to +0.08 %; `flatten_row` +0.08 %; snapshot +0.43 %; insert and reflow 0.00 %.
    Criterion (ASLR off, PSI 1.5 to 1.6): `bench_visible_flatten` −0.7 %,
    `bench_flatten_url_heavy` +0.7 %, `bench_flatten_wrapped_url_heavy` +1.2 %.

### 104.11 — Snapshot transport and row epochs

- **Scope:**
  - `freminal-buffer/src/buffer/flatten.rs`: `flatten_row`, `RowCacheEntry`,
    `row_renders_identically` and `tags_same_format`.
  - `freminal-terminal-emulator/src/snapshot.rs` (`multicells` and its `empty()` value).
  - `interface.rs` (`build_snapshot` and the cache, in all three constructors).
  - Tests.
- **What:** the Design's snapshot part. `debug_verify_epochs` keeps passing.
- **Tests:**
  - Every row of a block changes epoch when the block is written or erased, and no other row
    does.
  - An unchanged frame reuses the `Arc` (`Arc::ptr_eq`).
  - Runs break at block edges.
  - Scrolled-back views carry the right spans.
- **Benchmark:** `bench_build_snapshot*` and `bench_visible_flatten`, before and after.
- **Done (2026-12-19).** `MulticellSpan` (row, column, columns, `dy`, sizing, text) lives in
  `freminal-common` (`buffer_states/multicell_span.rs`), so the GUI can name it without depending
  on `freminal-buffer`.
  - **Refinements of the Design (task lead).**
    - On a block's top row, the `dx == 0` cell flattens as the block's text, with its visible
      width set to the block's columns. On each lower row it flattens as one space of the same
      width. Every other block cell is skipped. Text after a block therefore maps to the right
      column on every row, and search still sees the text once.
    - The span carries the block's text, so one row's slice renders on its own.
  - `TerminalSnapshot::multicells` is `Option<Arc<[..]>>`, `None` with no blocks, following
    `image_placements`. The shared empty `Arc` cost +9.6 % on the idle frame. The list is cached
    on the row-epoch `Arc`, so an idle frame never asks the buffer and an unchanged frame reuses
    the `Arc`.
  - Row epochs compare each row's spans, ignoring the row number. Every row of a block changes
    epoch on write, erase or a resize to the same text, and no other row does.
    `debug_verify_epochs` passes. Format tags break at block edges.
  - Rows marked `Absent` take the old loop.
  - Also fixed: a rustdoc link to a private constant from 104.6, which failed `check-docs`.
  - Tests: 10 buffer, 6 end-to-end, 2 unit; break-checks failed 1 to 9 tests each.
  - **Gate.** Exact Ir against `9e8a3241` (and against main `bad96124`): snapshot +0.88 %
    (+1.31 %), dirty snapshot +0.19 %, scrolled snapshot +0.53 %, idle snapshot +1.63 % (about 28
    instructions per frame), flatten ASCII/CJK +0.15 % / +0.31 %; extract, insert and reflow
    0.00 %. Criterion (2 runs, ASLR off, PSI 0.5 to 1.4): `build_snapshot_80x24_clean` +1.3 % in
    both, `80x24_dirty` +1.3 % / +0.2 %, `partial_dirty` +0.1 % / +2.2 %, `bench_visible_flatten`
    −1.1 % / −0.1 %.

### 104.12 — Shaping and rasterisation at scale

- **Scope:**
  - `freminal/src/gui/shaping.rs` (`TextRun`, the run cache key).
  - `shaping/row_keys.rs` and `shaping/visible_content.rs`.
  - `freminal/src/gui/atlas.rs` (any capacity change 104.2 calls for).
  - Tests.
- **What:**
  - A block's text is one run carrying its `TextSizing`.
  - The line key, the line hash and the run cache key include the sizing.
  - Glyphs are rasterised at `rasterization_ppem() × s × n/d`, rounded to a whole pixel size,
    through `GlyphKey::size_px`.
  - A base-font change re-sizes blocks (TS7).
- **Tests:**
  - A scaled run shapes separately from the same text unscaled.
  - The cache distinguishes sizes.
  - A font-size change invalidates.
- **Benchmark:** `shaping_*`, `bench_shape_partial_dirty` and `bench_shape_scroll_by_one_line`,
  before and after.
- **Done (2026-12-19).** The new `shaping/block_runs.rs` holds block segmentation, placement and
  the pixel size.
  - A block's text is one run carrying its `TextSizing`. Every row of a block gets a run from
    the span's text with the same run key, so rows 2 to `s` are run-cache hits; 104.13 offsets
    each row by `-dy` cell heights and clips it.
  - The run key, the line hash and `LineKey` include the sizing. Spans reach shaping through
    `VisibleRowKeys::with_multicells`; `widget.rs` passes them in 104.13, so production output
    is unchanged until then.
  - Pixel size is `max(1, round_half_up(ppem × s × n / d))`, with `n/d` only when `n < d`.
    Glyph positions use the exact factor. A font change re-sizes blocks, because sizes come
    from `rasterization_ppem()` and the shaping cache clears.
  - **104.C1 done:** the atlas finds or creates a shelf, then evicts the least recently used
    shelf that is tall enough, then grows, and at maximum size evicts or clears. Ordinary
    glyphs never grow the atlas (the plan's "grow first" order would have raised memory on the
    ordinary path). A glyph wider than the atlas is no longer packed past its edge.
  - **Scope widened (task lead):** `shaping/placement.rs` (the run builder) and test-fixture
    literals in `test_support.rs`, `renderer/vertex.rs` and `renderer/decorations.rs`, because
    `TextRun` and `ShapedRun` gained a field.
  - The block paths are `#[cold]`. Without that, the ordinary scroll row was +8.6 % Ir.
  - Tests: 14 shaping, 4 row-key, 8 atlas, plus the rounding table; break-checks failed 1 to 3
    tests each.
  - **Gate.** Exact Ir (`/tmp/opencode/irdrvgui`) against `b087bf37`: cold shape −0.7 %, with
    ligatures −0.3 %, partial dirty +0.4 %, scroll by one line −1.3 %, atlas fill and evict
    −0.15 %; all within 1.3 % of main. Criterion (base `bad96124` against new, ASLR off, PSI 0.3
    to 1.1): scroll +0.7 % / −0.1 %; `ligatures_off` and partial dirty within noise over three
    50-sample passes.

### 104.13 — Draw the blocks

- **Scope:**
  - `freminal/src/gui/renderer/vertex.rs` (`RowGlyphParams`, `emit_glyph_instance`,
    `build_foreground_instances`).
  - `freminal/src/gui/terminal/widget.rs`.
  - The headless and pixel harnesses.
  - Tests.
- **What:**
  - Row slices, per the Design.
  - Fractional alignment (TS9).
  - Shrink-to-fit (Q104.2).
  - Clipping per Q104.9.
  - Backgrounds per cell.
  - No new full-repaint trigger (`freminal-damage-model`). A block's damage is the union of its
    rows, through row epochs.
- **Tests:**
  - Instance geometry for `s=2`, `s=3`, `w=1` with `n=1:d=2` in each alignment, and shrink.
  - A bounded rebuild of one lower row redraws its slice.
  - `gl-pixel` readback of a double-size glyph, on Linux.
- **Benchmark:** `instanced_fg*`, `instanced_bg*` and `render_terminal_text*`, before and
  after. The unscaled fast path must stay within 15 % (`PLAN_VERSION_130.md`).
- **Done (2026-12-19).** The new `renderer/vertex/block_glyphs.rs` draws blocks in a cold pass
  after the ordinary glyph loop (a branch inside the loop cost +3.2 % Ir).
  - Each row draws its slice of the block: glyphs at `size_px` in the block's box, shifted up by
    `dy` cell heights, clipped to that row's cells. The texture coordinates are clipped with the
    quad, so slices tile. When `n < d`, `v` and `h` place the scaled area inside the block. Text
    wider than its area shrinks uniformly on both axes.
  - Colour emoji are fitted to the area and never enlarged. Box-drawing and block-element glyphs
    stretch over the area. Fallback-face glyphs map to the area's line box. Backgrounds and
    decorations stay per cell, using the block's columns on each row.
  - Damage: no new trigger. Each block row redraws through its own row epoch, and a bounded
    rebuild of one lower row redraws the same slice (tested).
  - `widget.rs` passes the snapshot's spans to the row keys.
  - **104.C7 done:** a row-key fallback now keeps the spans and drops only the epochs
    (`VisibleRowKeys::without_epochs`). It fires for the empty snapshot and whenever the epochs
    do not match the line count.
  - Tests: 22 in `block_glyphs.rs` (geometry, alignment, shrink, clipping, emoji, procedural and
    fallback glyphs, bounded rebuild), 3 shaping and row-key, and one `gl-pixel` readback of a
    double-size glyph. Break-checks failed 1 to 6 tests each.
  - **Gate.** Exact Ir against `80b3f9a7`: warm foreground build −0.8 %, foreground with a
    fresh atlas −0.2 %, background 0 %; shaping rows 0 to +0.2 %. The GL call-recording harness
    (`headless_workloads`, frames with no blocks) shows identical calls, draws, state changes,
    uploads and bytes at 80×24 and 200×50, for 1 and 5 frames, and for a cursor-only frame.
    Criterion (base `bad96124`, 2 passes, ASLR off, PSI 0.0 to 0.13): `instanced_fg` within
    ±1.4 %; `instanced_bg` within noise. `frame-profiling` builds and lints clean.

### 104.14 — The large cursor

- **Scope:** `freminal/src/gui/renderer/vertex.rs` (`CursorDrawParams`, `push_cursor_quads`),
  `freminal/src/gui/terminal/frame_dirty.rs` (cursor damage), the snapshot field 104.11 added,
  and tests.
- **What:**
  - TS21 for the main cursor. When the cursor sits on any cell of a block, a block cursor covers
    the whole block, a bar is drawn down the first column of every row, and an underline under
    the last row, per 104.1 point 14.
  - Hollow, steady and hidden follow Task 127's rules.
  - Cursor damage is the block's rectangle, which stays BOUNDABLE-NOW.
  - Extras stay per cell (Q104.11).
- **Tests:** each shape on a block; the cursor on a lower row of a block; damage bounded to the
  block; blink.
- **Done (2026-12-19).** The new `renderer/vertex/cursor_block.rs` finds the block under the
  main cursor from the snapshot's spans (`snapshot_cursor_block`, about 46 Ir per frame with no
  blocks). `CursorDrawParams::drawn_rect` is the one extent shared by the quads and the damage
  rect.
  - Shapes: block covers every cell; bar runs down the first column of every row; underline
    sits under the last row at full width; hollow outlines the whole block. Bar, underline and
    border thickness come from one cell. Hidden, steady and blink follow the existing rules.
    Extra cursors stay on single cells.
  - Damage: the block's rectangle, clamped to the pane when the block's top row is scrolled
    above it (drawn from where the block begins and clipped by the viewport). Moving off a
    block damages the whole previous block.
  - Plumbing outside the listed files: `widget.rs` (one call site), `renderer/mod.rs`
    (re-exports), and `block: None` in `decorations.rs`, `headless.rs` and
    `benches/render_loop_bench.rs`.
  - A server restart killed the first implementer mid-subtask. A second one finished from the
    tree; the first confirmed it made no edits after the restart, and the diff was checked for
    duplicates.
  - Tests: 15 in `cursor_block.rs`, 5 in `frame_dirty.rs`; break-checks failed 1 to 11 tests each.
  - **Gate.** Exact Ir against `d464e77b`: cursor quads −4.8 % (+0.19 % against main),
    foreground 0 %, background +0.19 % (about 6 Ir), partial −0.23 %, scroll +0.44 %, cursor
    damage 0 %. GL call recording (cursor-only and steady frames, 80×24 and 200×50) is identical,
    including the call-sequence hash. Criterion (4 passes, ASLR off, PSI 0.3 to 1.3):
    `build_bg_instances/80x24` +1.2 % to +3.8 % (1 to 2 ns, matching the Ir change), damage
    decisions within noise.

### 104.15 — Confirm the benchmarks on a quiet machine

- **Scope:** no code. Compare against a scratch copy of the branch base (`git archive`), as
  103.C1 did.
- **What:** re-run every row 104.4–104.13 named, with interleaved passes and PSI
  `some avg10` under 2. Record the numbers here.
- **Verification:** every row is within 15 %, or the regression is explained and fixed before
  104.19.
- **Done (2026-12-19).** The gate ran after every 104.C fix, against main `bad96124` (not the
  original branch base, which main has since moved past). It covered the whole widened set plus
  the render rows: 3 interleaved Criterion passes, ASLR off, core 6, each group starting at PSI
  `some avg10` under 2. No row is over 15 %. Each row over 5 % was re-measured with exact Ir
  (fixed-work callgrind drivers that reproduce the bench's timed work) and 5–7 ASLR-off passes
  at PSI 0.1–0.9:

  | Row                                   | Gate    | Ir vs main     | ASLR-off rerun | Disposition |
  | ------------------------------------- | ------- | -------------- | -------------- | ----------- |
  | `erase_to_end_of_display_80x24`       | +9.8 %  | −0.6 %         | +4.1 %         | noise       |
  | `compress_cjk/256`                    | +5.5 %  | −2.4 %         | +1.0 %         | layout      |
  | `lf_eviction_at_capacity/compressed`  | +9.0 %  | −3.3 %         | +3.6 %         | noise       |
  | `reflow_width_cjk/40`                 | +5.3 %  | +2.63 %        | −3.4 %         | explained   |
  | `reflow_width_combining/40`           | +6.2 %  | +0.36 %        | −0.2 %         | noise       |
  | `shrink_height/20`                    | +14.5 % | −0.19 %        | +1.9 %         | noise       |
  | `build_snapshot_80x24_partial_dirty`  | +5.6 %  | −0.35 %        | −3.7 %         | noise       |
  | `build_bg_instances_all_rows/…sparse` | +6.0 %  | +1.3 → −0.06 % | +4.0 to +6.5 % | layout      |
  | `feed_data_ansi_heavy` 24 / 240       | +10 %   | +0.75 / −1.5 % | −13 %          | noise       |
  | `arcswap/store_and_load`              | +7.5 %  | 0 %            | +7.1 % (38 ns) | layout      |
  | `shape_visible_clusters`              | +7.6 %  | +0.5 %         | +0.9 %         | noise       |
  | `shape_visible_cache_hit`             | +9.1 %  | +21.8 → +3.6 % | +1.0 to +2 %   | fixed       |
  | `shape_visible_identical_redraw`      | +10.7 % | +23.9 → +6.8 % | +1.4 to +1.8 % | fixed       |

  - **Fixed (real regression on a per-frame path).** The keyed shaping cache hit had stopped
    inlining `VisibleRowKeys::key` into `reuse_all_keyed` after 104.11/104.12. The block-slice
    search is now an out-of-line `blocks_of_line`, and `key` exits early when the window has no
    blocks. The background builder's block branch in `run_col_count` is now an out-of-line cold
    `block_run_col_count`. About 7 Ir per row remain on the keyed path: the three-field key and
    the empty check. Folding the block digest into the epoch would remove them, but it changes
    how keys are built, and the timed cost is under 2 %.
  - **Explained.** `reflow_width_cjk` is 104.C5's recorded `CellRole` residual.
  - **`build_bg_instances_all_rows/200x50_sparse_1`.** Ir equals main, but the timed result
    stays at +4 % to +6.5 %. `ShapedRun` grew from 64 to 112 bytes with the block field, yet a
    boxed 72-byte variant timed the same, so its size is probably not the cause. Recorded as
    a layout-dependent residual under 15 %; it was profiled (Ir), not fixed.
  - Tried and reverted: a two-pass sized encoder for non-ASCII compaction was +35 % to +73 %
    slower (104.C3), and boxing `ShapedRun::block`.
- **Final gate on HEAD (2026-12-20, `e849a442`; PSI 1.0–1.3 at each group start).** 153 rows,
  none over 15 %, 8 over 5 %. The same method settled each of them:
  - **Fixed.** `instanced_bg_decorated` read +6.3 % (80×24) and +4.2 % (200×50). The early
    return the final review added to `push_run_decorations` cost about 2.3 % Ir on every
    decorated run. It is now gated on `run.block.is_some()`. Ir went from +0.8 % to −1.1 %, and
    the ASLR-off timing is +3 % to +4 % (layout).
  - **Bimodal layout.** `feed_data_ansi_heavy` read +8 % to +11.5 % in both gates. It is the
    same binary and filter, but with ASLR off the size of one environment variable moves either
    tree between about 90 and 106 µs (base −15 % at one padding, +11 % at another). Ir is
    +0.76 % / −1.49 %.
  - **Noise.** `bg_one_row/200x50_sparse_10` (Ir +0.23 %, rerun +1.3 %) and
    `drain_window_commands_reports` (no task code on the path, Ir −0.03 %, rerun +2.9 %).
    `compress_cjk` and `arcswap` were already classified as layout above.
  - **Explained, below 5 %.** `build_bg_instances_all_rows/200x50_sparse_1` is +4.8 % with ASLR
    off and Ir −0.06 %. `ShapedRun` grew from 64 to 112 bytes with the block field, and its hot
    fields (`col_start`, `colors`, `font_decorations`) now straddle two cache lines. Padding
    main's `ShapedRun` to 128 bytes reproduces about half the gap. A fix (narrower
    `BlockPlacement`/`ShapedBlock` fields, or a per-line block-presence marker) is a layout
    change across `shaping.rs`, `block_runs.rs` and `vertex.rs`. The maintainer accepted it as
    an explained residual (104.C27).

### 104.16 — Fuzz seeds

- **Scope:** `fuzz/seeds/terminal_state/`, `fuzz/seeds/ansi_parser/`, a new
  `fuzz/dict/osc66.dict`, `fuzz/nightly-plan.txt`.
- **What:**
  - Seeds for each key, for overwrite rules 1–4, and for every editing control over a block.
  - A run of `terminal_state` and `ansi_parser` for 300 s each.
  - Any finding becomes a `104.CN` entry, with its reproducer in `fuzz/regressions/` committed
    together with its fix.
- **Done (2026-12-19).**
  - Seeds: 138 `osc66_*` for `terminal_state` (format `[cols][rows][chunk seed][stream]`, some
    with a resize mid-stream) and 130 for `ansi_parser`. They cover:
    - every key at in-range, boundary and out-of-range values, and invalid metadata;
    - terminators, padding, C0, C1 and ill-formed UTF-8, and text at 4095, 4096 and 4097 bytes;
    - overwrite rules 1–4, including later-write VS15, VS16 and SARA AM;
    - wrapping with DECAWM on and off, and tall blocks;
    - every editing control over a block, alternate screens and resets;
    - the 104.C17 and 104.C18 crafted inputs.
  - Dictionary (deviation): xtask maps both targets to `ansi.dict` and passes one `-dict`, so a
    separate `osc66.dict` would never be read. Its 95 new tokens (23 were already there) went
    into `ansi.dict` instead, and `fuzz/README.md` says so.
  - `nightly-plan.txt` is unchanged. Every target is listed, and its time follows coverage
    growth.
  - Runs: replay ok on every target. 300 s each, with no crash, leak, timeout or OOM, and no
    artifacts:
    - `terminal_state` ran 58 841 executions, cov 25 675, ft 114 099;
    - `ansi_parser` ran 250 038 executions, cov 6160, ft 35 600.

### 104.17 — Documentation

- **Scope:**
  - `docs/vt/sequences/osc/osc-66.toml` (to `done`).
  - `docs/vt/concepts/text-and-width.md` (`w=` now produced).
  - `docs/kitty-protocols.md` (lines 22 and 162–166).
  - `Documents/KITTY_PROTOCOL_REFERENCE.md`: the roadmap row at `:207`, the note at `:2695`, and
    the section moved out of "Future-version protocols", with the list of differences.
  - A `changelog.d/` fragment.
  - Then `cargo xtask vt check`, `cargo xtask lint-markdown`, `cargo xtask changelog check` and
    `cargo xtask site-data`.
- **What:** `freminal-escape-sequence-docs`, `freminal-user-docs` and `freminal-changelog`. No
  terminfo or XTGETTCAP change, because no capability describes OSC 66 (`freminal-terminfo`).
- **Done (2026-12-19).** Changes:
  - `osc-66.toml` is `done`, with the differences from kitty listed.
  - `text-and-width.md` says `w=` is produced.
  - `docs/kitty-protocols.md` gains a "Text sizing" section with examples and the
    differences a user may notice.
  - `KITTY_PROTOCOL_REFERENCE.md` has a full "Text sizing (OSC 66)" section, moved before
    "Future-version protocols", with the differences list. Its roadmap row says the visual
    check is pending until 104.18's run.
  - The changelog fragment `changelog.d/kitty-text-sizing.toml`.
  - `ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md` regenerated with `cargo xtask vt
    render`.

  The task lead corrected two claims on the user page: text on a lower row is placed after
  the block, and kitty has no 4096-byte limit. `vt check`, `lint-markdown`, `changelog check`
  and `site-data` pass.

### 104.18 — Exerciser and visual check

- **Scope:** `test-scripts/text_sizing.sh` (new; follow `shebang-env-discipline`).
- **What:**
  - The script prints the spec's examples, each scale, each fractional alignment, the overwrite
    rules and each editing control.
  - The maintainer runs it in freminal and compares the result with kitty 0.51.1.
  - Differences become `104.CN` entries.
- **Script ready (2026-12-19); the maintainer's run is pending.** `test-scripts/text_sizing.sh`
  (listed in `test-scripts/README.md`) has ten sections: spec examples, scales 1–7,
  fractional alignment, explicit widths and shrink, overwrite rules 1–4, wrapping, every
  editing control (ten pages), the cursor-position probe, the large cursor, and copy/search.
  Each section heading says what to expect and where freminal deliberately differs from kitty.
  Use a window of at least 80×30; `--no-pause`, `--no-clear` and section numbers are accepted.
  - The "taller than the screen" discard is shown with a 3-row scroll region, because a
    whole-screen discard needs a window under 7 rows.
  - Deliberate differences the maintainer should not file:
    - `v=3:h=3` is clamped and centred (kitty: top-right).
    - Text wider than `w` shrinks to fit (kitty clips it, and keeps only 24 code points).
    - Resize erases a block unless its rows keep their columns (kitty relocates it).
    - A block pushed off the bottom by IL, SD or RI is erased at once (kitty leaves it until
      the next line scrolls in).
    - The large cursor shows on any cell of a block (kitty: top-left only), and the unfocused
      outline covers the whole block (kitty: one cell).
    - DECDWL has no kitty counterpart.

### 104.18b — Spec-conformance review (maintainer, 2026-12-19)

- **Scope:** no code. A `reviewer` whose only job is to compare the upstream specification with
  the branch diff. It runs before 104.19.
- **Inputs:**
  - `docs/text-sizing-protocol.rst`, fetched fresh from kitty master and checked against
    `v0.51.1`.
  - The requirement map, the 104.1 findings (F104.N) and the rulings, as context.
- **Method:** the spec is the source of truth and the plan is a claim to check. The reviewer reads
  the actual code paths: the parser, the cell model, every editing operation, reflow, copy and
  search, the snapshot and the renderer.
- **Deliverable:**
  - (a) Every spec requirement (every MUST and SHOULD and every described behaviour, not only
    the TS rows), each with its status: implemented and tested, implemented but untested,
    missing, or divergent, with file:line evidence.
  - (b) Every divergence that is not recorded as a ruling or a "(differs from kitty)" entry.
  - (c) Requirements the map missed.
- **Disposition:** every real finding is fixed, recorded as a `104.CN` entry, or raised with the
  maintainer as a question, before 104.19 runs.
- **Done (2026-12-19).** kitty master's text differs from v0.51.1 only by kitty 1.0 material.
  The review found three blocking defects:
  - R1 (104.C8): fractional text with an explicit width shrinks when it already fits.
  - R2 (104.C9): a block's width is the sum of its code points' widths.
  - R3 (104.C10): rule 3 instead of rule 4 at the last column with autowrap off.

  The rest, and where each went:
  - Should-fix:
    - R5: 104.C11 and Q104.15.
    - R6: 104.C12.
    - R7: 104.C13.
  - Nits:
    - R10: 104.C14.
    - R8: F104.3 corrected.
    - R11: the 104.17 documentation itself.
  - Spec text against kitty: R4 became Q104.12 and Q104.13.
  - Master-delta tracking: R9 became Q104.14 and 104.C15.

  All other spec requirements are implemented and tested, or are recorded rulings.

### 104.19 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a scheduled `104.CN` entry.

**Done (2026-12-19).** The adversarial review ran at `4684570a`.

- R1–R6 became 104.C18–C23, and R10–R14 became 104.C24. All are done, except 104.C21, which
  is documented and moved to Task 193.
- R7, the plan bookkeeping: the missing Done notes were written as each step finished.
- R8, the F104.7 wording, was corrected.
- R9, the 104.C8 note, was corrected.

A final review of `4684570a..HEAD` found nothing blocking:

- R1 became 104.C26, moved to Task 194; the current behaviour is pinned and the docs
  were narrowed.
- R2 (later-write widening right of the margin), R4–R7 and R9 are fixed in the final-review
  commit.
- R3, R8 and R11 (docs) and R10 (bookkeeping) were fixed by the task lead.

### Task 104 cleanup entries

- **104.C1 — A glyph taller than every atlas shelf is dropped instead of growing the atlas.**
  Surface: 104.2 audit. `insert_rasterized` (`freminal/src/gui/atlas.rs:443-485`) and
  `insert_rasterized_raw` (`:633`) evict one LRU shelf and retry, and call `try_grow` only when no
  shelf exists; when the evicted shelf is shorter than the glyph the insert fails, and
  `emit_glyph_instance` skips the glyph (`vertex.rs:1438`) and retries next frame, evicting
  another shelf each time. Impact: today only an unusually tall fallback glyph can hit it; scaled
  text (`s` up to 7) hits it routinely once the atlas holds a row of ordinary shelves, and then
  draws nothing while churning the atlas. Scope: `atlas.rs` insert paths. Approach: try growing
  before evicting, and when at the maximum size keep evicting until a shelf can take the glyph
  (or the atlas is reset), so a glyph that fits the maximum texture is always placed. Verification:
  a test that fills a small atlas with short shelves, then inserts a glyph taller than all of them
  and gets a placement; the existing atlas tests pass. Scheduling: 104.12 (its scope already
  includes `atlas.rs`), before scaled rasterisation lands. **Done (2026-12-19) in 104.12**
  (`80b3f9a7`); see the 104.12 Done note for the order the task lead chose.
- **104.C2 — The text insert path's speed hangs on an inlining decision.** Surface: 104.4 gate
  (implementer's root-cause report). `Row::cells_vec_mut` is inlined into
  `Row::insert_clusters_with_limit` only while the decompaction seam it calls stays small. 104.4's
  first draft grew `CompactRow::to_row` past the threshold, and the ordinary insert path then ran
  16–24 % more instructions (fixed in 104.4 by making `to_row` `#[cold] #[inline(never)]`). Impact:
  any later change to the seam can silently bring the regression back. Scope:
  `freminal-buffer/src/row.rs` (`cells_vec_mut`, `ensure_live`). Approach: mark the small hot
  accessor `#[inline]` and keep the decompaction call out of line, so the decision no longer
  depends on the callee's size. Verification: the fixed-work insert harness (`perf stat -e
  instructions:u`, ASCII and CJK) stays within 2 % of base, and so does an artificially enlarged
  `to_row`. Scheduling: 104.5, which has `row.rs` in scope. **Done (2026-12-19) in 104.5**
  (`17ea3130`): `cells_vec_mut` and `ensure_live` are `#[inline]`, and decompaction is a cold
  out-of-line function.
- **104.C3 — Compact-row encoding speed of non-ASCII rows depends on code alignment.** Surface:
  104.6 gate. The per-cell push loop in `CompactRow::write_bytes` ran 10 % slower on ASCII rows
  only because the loop's address moved from 32-byte to 16-byte alignment; the code was identical.
  104.6 gave all-ASCII rows a bulk path. Rows with any non-ASCII cell still run the per-cell loop
  and can swing by up to about 10 % from unrelated code moves (`compress_cjk` read +1.7 %).
  Impact: benchmark noise, and a real but layout-dependent cost on compaction of non-ASCII
  scrollback. Scope: `freminal-buffer/src/compact_row.rs` (`encode_tchars`). Approach: re-check
  the `bench_compressed_block_round_trip` compress rows with ASLR off at 104.15; if any is over
  5 %, size the output once per row (two passes: length, then write) so the loop no longer does
  a capacity check and a length store per push. Verification: the compress rows with ASLR off,
  and the byte-identity test `encoding_a_row_of_cells_equals_encoding_each_cell_alone`.
  Scheduling: 104.15. **Closed (2026-12-19) at 104.15: layout, no change.** Ir is −2.4 % against
  main. The gate-built binary read +5.6 %, and a rebuild of the same source reads +1.0 %. The
  two-pass sized encoder was tried and was +35 % to +73 % slower (+11.5 % Ir) on every
  non-ASCII compress row, so it was reverted.
- **104.C4 — Cell copies and erase-gate cost on the ordinary path.** Surface: 104.7 gate.
  1. Since 104.4 widened `CellRole` to a 4-byte payload enum, the derived `Cell::clone` copies the
     role piecewise and clones the format's refcount. 104.7 removed the clones from the ICH/DCH
     shift loops, and ICH is now 38 % faster than the base. The EL 0 / EL 1 harness modes are
     still about +5 % in cycles against the base, from 104.4; the cause was not isolated (probably
     the blank-cell fill in `erase_cells_at`).
  2. The DCH gate costs about 60 instructions per call, against 19 for ECH; why was not found.

  Impact: a few cycles per erase call on rows with no blocks; the Criterion erase rows are flat.
  Scope: `freminal-buffer/src/cell.rs`, `row.rs` (`erase_cells_at`, `delete_cells_at*`) and
  `buffer/multicell.rs` (the gates). Approach: profile EL 0/1 and DCH with `perf annotate`
  against the base, compare the codegen of the blank fill, and if the role copy is the cause,
  give `Cell` a hand-written `Clone` that copies the role and width source as one word, or fill
  blanks with a single prepared cell. Verification: the `ops_*` harness modes within 2 % of the
  base in cycles, plus the `bench_erase_display` rows with ASLR off. Scheduling: 104.15.
  **Closed (2026-12-19) at 104.15: below the threshold, no change.**
  `erase_to_end_of_display_80x24` is −0.6 % Ir against main and +4.1 % with ASLR off. Dropping
  24 rows takes 72 % of the timed region, and that work is identical in both trees. The erase
  itself is +23 Ir out of about 22 000 per iteration. The DCH gate cost is within the ops
  modes' 1 % against prev.
- **104.C5 — Compaction and reflow pay a per-cell multicell check on ordinary rows.** Surface:
  the callgrind driver (`/tmp/opencode/irdrv104`, exact Ir) at `ec4a22be` against the base:
  `compact_idle_scrollback` +7.2 % (ASCII) and +6.2 % (CJK), compaction plus compression +5.0 %
  and +2.8 %, `set_size` reflow +5.5 % and +7.4 %. All other measured paths are flat or faster.
  The cost came in with 104.4: `CompactRow::from_row` runs `if let CellRole::Multicell(..)` on
  every cell (about 108 M of the 166 M extra Ir, about 6 instructions per cell), and
  `reflow_rows` shows the same pattern in its cell iteration. Impact: over the 5 % line on the
  ordinary path. Scope: `freminal-buffer/src/compact_row.rs` (`from_row`) and
  `freminal-buffer/src/buffer/resize_and_alt.rs` (`reflow_rows`). Approach: gate the per-cell
  block work on the row's `RowBlocks` marker, so rows with `Absent` take the base loop. Reflow
  output must still carry block geometry for rows that have it. Verification: the driver's
  `compact`, `compress` and `reflow` modes within 2 % Ir of the base, plus the existing compaction,
  round-trip and reflow tests. Scheduling: after 104.8 is committed and before 104.9 starts, as
  its own commit. **Done (2026-12-19).**
  - `from_row` runs one loop of the base's shape and collects geometry in a second pass, only
    for rows whose marker is not `Absent`; a debug assertion guards the marker.
  - `reflow_rows` builds the rewrapped rows of a line with no blocks without scanning their
    cells for the marker. The marker is the highest of the line's old rows.
  - Exact Ir against the base:

    | Mode                                | Before      | After         |
    | ----------------------------------- | ----------- | ------------- |
    | `compact_idle_scrollback` ASCII/CJK | +7.2/+6.2 % | +2.48/+1.49 % |
    | compaction plus compression         | +5.0/+2.8 % | +1.61/+0.05 % |
    | reflow ASCII/CJK                    | +5.5/+7.4 % | +0.40/+2.46 % |

  - The two residuals over 2 % are explained. ASCII compaction encodes the class byte by matching
    on the payload-carrying `CellRole`, where the base compared two plain fields (about 3
    instructions per cell). CJK reflow pays the same in `Cell::is_continuation` and
    `Cell::columns`. Removing either would need a `CellRole` layout change, against the
    size constraint. A branch-free `columns` gave identical Ir.
  - `bench_idle_compaction_tick` read +77 % to +85 % in wall time against the base in Criterion.
    A driver that reproduces the bench exactly (ASLR off, pinned) gives the same minimum time
    (2.55–2.62 M ns base, 2.61–2.62 M ns new) and identical page faults (1,312,325). Both trees
    show the slow mode in some launches. This is placement noise, not a cost of this change, and
    104.15 re-checks it.
- **104.C6 — OSC 66 cap after the Task 102 Phase 0 merge.** Surface: the merge of `main`
  (`b5068f6f`), which changed the pending-selector logic in `ansi_components/osc.rs`. No test
  covered OSC 66 with its number padded past the smallest cap or split across writes. Impact: a
  regression would buffer or drop OSC 66 bodies under the wrong cap. Scope: tests in
  `ansi_components/osc.rs`. Approach: add the two tests. Verification: both fail when `for_body`
  classifies 66 as the default. Scheduling: before 104.11. **Done (2026-12-19).**
  `padded_osc_66_keeps_the_text_sizing_cap` and
  `osc_66_split_across_writes_keeps_the_text_sizing_cap`. The behaviour was already correct.
- **104.C7 — Block spans are dropped when the row keys do not match the line count.** Surface:
  104.12. `VisibleRowKeys` falls back to `none()` when `row_keys.len() != line_count`, and
  `none()` ignores spans, so a frame in that state draws blocks as plain spaces. Impact: blocks
  missing for a frame, or permanently if a path always hits the fallback. Scope:
  `freminal/src/gui/terminal/widget.rs` (where keys and spans are passed) and
  `shaping/row_keys.rs`. Approach: in 104.13, find when the fallback fires on real frames; make
  the spans independent of the row keys (or carry their own line index) so the fallback costs
  cache reuse, not blocks. Verification: a test that shapes a window whose row keys fall back
  and still gets the block runs. Scheduling: 104.13. **Done (2026-12-19) in 104.13**
  (`d464e77b`): a row-key fallback keeps the spans and drops only the epochs.
- **104.C8 — Fractional text with an explicit width shrinks when it already fits.** Surface:
  104.18b (R1). `BlockGlyphs` (`freminal/src/gui/renderer/vertex/block_glyphs.rs`) shrinks when
  the text's natural columns exceed `w`, and ignores the fraction. So `n=1:d=2:w=1;Ha` (the
  spec's quickstart example and its superscript recipe) draws at a quarter size instead of
  half. Impact: every superscript, subscript and half-size example renders wrongly. Scope:
  `block_glyphs.rs` and its tests. Approach: the text fits when `natural × n/d ≤ w`. Shrink only
  past that. Horizontal alignment places the text's real rendered width inside the block, not
  a box scaled by `n/d`. Verification: tests for `n=1:d=2:w=1;ab` (half size, full width, no
  shrink), for `n=1:d=2:w=1;abc` (shrinks), and for the existing fraction tests. A break-check
  restores the old condition and watches the new tests fail. Scheduling: before 104.19.
  **Done (2026-12-19), with 104.C12.** The text fits when `natural × n/d ≤ w`. `h` places the
  real rendered width inside the block, and `v` places the scaled line box. Without a fraction
  both are ignored (104.C12). New tests cover `w=1;ab` at half size (no shrink, full width),
  `w=1;abc` (shrink 2/3), and alignment of the real width. Restoring the old condition fails 4
  tests. The ordinary-path GUI Ir is unchanged (within 0.15 %).
- **104.C9 — A block's natural width is the sum of its code points' widths.** Surface: 104.18b
  (R2). `freminal/src/gui/shaping/block_runs.rs` adds up `codepoint_width` over the code points.
  So a flag counts as 4 columns, a ZWJ family as 6, and 😀︎ (VS15) as 2, and each is shrunk.
  Impact: emoji sequences in blocks draw at half size or smaller. Scope: `block_runs.rs` (it may
  call the `freminal-common` segmenter). Approach: measure with the cluster widths of the same
  segmenter the buffer uses. Verification: tests for a flag, a ZWJ sequence, VS15 and VS16 text
  in a block, and for plain ASCII and CJK. Scheduling: before 104.19. **Done (2026-12-19).**
  `natural_columns` calls `Segmenter::segment_scaled`, as the handler does, with no previous cell
  and the block's scale. A flag and a ZWJ family each count 2, VS15 narrows to 1, and VS16 widens
  only at `s = 1`. A test through `shaped_block_run` fails when the old sum is restored.
- **104.C16 — Glyph advances in a block still use per-code-point widths.** Surface: the
  104.C9 implementer. `block_run` builds `char_widths` from `codepoint_width` per code point,
  so a flag gets `[1, 1]`, and `shaping/placement.rs` sums those widths over a cluster. It is
  not known whether this misplaces or misfits a flag's or a ZWJ sequence's glyph inside a block.
  Impact: possibly a wrongly sized or offset emoji in a block. Scope: `shaping/block_runs.rs`
  and `shaping/placement.rs` where they serve blocks. Approach: test a flag and a ZWJ family in
  `s=2` and `w=2` blocks through the block glyph path (advance, fit, pen position). If the result
  is wrong, give block runs cluster widths from the segmenter. Verification: those tests, plus a
  pixel check of the exerciser's emoji lines. Scheduling: before 104.19, after the buffer fixes.
  **Done (2026-12-19).** The advance was wrong. A flag got a glyph cell width of 4, a ZWJ
  family 8, VS15 😀︎ 2 and VS16 ❤️ 1, against 2 for 🚀, so a flag at `s=2:w=1` was drawn half a
  cell right of centre. `block_run` now takes its `char_widths` from `Segmenter::segment_scaled`
  (`cell_char_widths`): each cell's width goes on its first code point. Text the segmenter
  cannot rebuild falls back to the per-code-point widths. Ordinary runs and their cache keys
  are unchanged.
  - Tests: the six texts at three `s`/`w` combinations, and a draw-path centring test in
    `block_glyphs.rs` (tests only, a scope widening).
  - Disabling the fix fails 3 tests. Ordinary GUI Ir is within +0.51 % (`scroll`, layout).
  - The existing pixel test is fixed to one double-size `X`. Instead, the exerciser's first
    section gains flag, ZWJ, VS16 and VS15 lines for the maintainer's visual check.
- **104.C10 — Rule 3 instead of rule 4 on the autowrap-off, last-column path.** Surface:
  104.18b (R3). `overwrite_last_columns` (`freminal-buffer/src/buffer/mod.rs`) calls
  `tear_tall_blocks` without the rule-4 check. With DECAWM reset, printing in the pending-wrap
  state on a block's lower row turns the whole block into spaces. A wide character with too
  little room at a lower-row column does the same. Impact: a block is destroyed where the spec
  says the cursor moves past it. Scope: `buffer/mod.rs`, `buffer/multicell/mod.rs` and tests.
  Approach: apply the same rule-4 decision the other insert paths use (move past the block,
  then wrap or clamp). Verification: end-to-end tests for both reproductions, with DECAWM on and
  off. Scheduling: before 104.19. **Done (2026-12-19).** The new `overwrite_meets_lower_row_block`
  checks the clusters the last-column path would draw. If they would land on a lower row of a
  block, the text wraps to the next line whatever DECAWM says, the same outcome
  `resume_past_block` already gives when there is no room after a block. The decision lives in
  `draw_over_last_columns_if_off`, called from both sites in `insert_clusters`. In freminal LF and
  CUD clamp to the last column, so the tests reach the pending-wrap state with DECSC/DECRC. Both
  reproductions are tested with DECAWM on and off, and both tests fail when the check is
  removed.
- **104.C11 — VS16 and SARA AM widen an `s=1` natural block only when they arrive in the same
  write.** Surface: 104.18b (R5). `segment_scaled` gates width effects on the scale. A later
  write goes through `attach_to_block` (`freminal-buffer/src/buffer/attach.rs`), which never
  widens a block. So the same text gives two widths depending on how the application split its
  writes. F104.7 also describes the gate as "s > 1 or explicit w", which does not match the code.
  Impact: a width that depends on write boundaries. Scope: `attach.rs`, the segmenter gate if
  needed, and tests. Approach: one rule for both paths. The rule is R104.15: only `s > 1`
  counts as scaled, so `s = 1` blocks with no explicit `w` widen, with or without a fraction. Correct F104.7 to match. Verification: tests that write the base and the
  selector in one sequence and across two, and get the same cells. Scheduling: before 104.19.
  **Done (2026-12-19).** `attach_to_block` widens a one-column, one-row block of natural width
  to two on a later VS16 or SARA AM / LAO AM, through the ordinary widening path. The next
  cell is overwritten and the cursor advances. At the last column the text wraps, or with
  autowrap off is drawn over the last two columns. The call returns `JoinedBlock`, so REP does
  not repeat it. An end-to-end test compares whole screens for one write and for two: VS16 and
  SARA AM, three fraction forms, mid-line, and the last column with autowrap on and off.
  `only_a_scale_above_one_counts_as_scaled_so_a_fraction_alone_still_widens` pins R104.15.
  Explicit-width and `s > 1` blocks never widen. Removing the fix fails 9 tests.
- **104.C12 — Vertical alignment applies without a fraction when text is shrunk.** Surface:
  104.18b (R6). The spec says alignment applies only when `n < d`. The test
  `shrinking_keeps_the_vertical_alignment` pins the opposite. Scope: `block_glyphs.rs` and its
  tests. Approach: without a fraction, shrunk text sits at the block's top, the position the
  defaults give, whatever `v` and `h` say. Verification: replace the test with one asserting
  that `v` is ignored without a fraction. Scheduling: with 104.C8. **Done (2026-12-19)** in the
  same commit: `alignment_is_ignored_without_a_fraction_even_when_text_is_shrunk`.
- **104.C13 — The CPR detection test does not send the spec's probe.** Surface: 104.18b (R7).
  `tests/text_sizing.rs` sends CR then `s=2:w=2`. Its name says the block moves "not at all",
  but it asserts that it moves. Scope: that test. Approach: send the spec's exact sequence (CR,
  CPR, OSC 66 `w=2` with a space as text, CPR, OSC 66 `s=2` with a space, CPR) and assert columns 1, 3 and 5 in the replies. Verification:
  the test fails when the `s` key is ignored. Scheduling: before 104.19. **Done (2026-12-19):**
  `the_spec_cpr_probe_reports_columns_one_three_and_five`.
- **104.C14 — A width-changing reflow that erases a block without its top row is untested.**
  Surface: 104.18b (R10). `multicell/resize.rs` blanks every block that is not sound, including
  one whose top row was evicted. That follows R104.7, but no test covers it. Scope: tests in
  `resize.rs`. Verification: a test where a block's top row is evicted, the width changes, and
  the remaining rows become default blanks. Scheduling: before 104.19. **Done (2026-12-19).**
  The test is in `resize.rs`, and it fails when `erase_unsound_blocks` returns early.
- **104.C17 — A wide character with no room beside a tall block is dropped (autowrap on).**
  Surface: the 104.C10 implementer. The first wrap lands on a block's lower row.
  `resume_past_block` then forces a second wrap with the same start column, and
  `wrap_unless_stalled` reads that as a stalled wrap and drops the glyph. Impact: lost text.
  Scope: `freminal-buffer/src/buffer/mod.rs` (`last_wrap_start` handling) and tests. Approach:
  reset the stall guard when the text moves past a block, so only a real stall drops a glyph.
  Verification: an end-to-end test where a wide character wraps onto a block's lower row and is
  drawn after the block, with the stall-guard tests still passing. Scheduling: before 104.19,
  with 104.C16. **Done (2026-12-19).** The guard is reset after a forced wrap past a block, but
  only `height + 1` times per `insert_clusters` call (`forgive_forced_wrap`). An unconditional
  reset loops forever on a row that cannot scroll, with a lower block row in the way. A call
  therefore wraps at most `text.len() + height + 2` times. That covers every legitimate case,
  because each wrap that scrolls moves the blocks up and off the screen within `height` wraps.
  Tests:
  - the reproduction;
  - 2000 wide characters beside a block in a region that does not scroll, which ends with the
    block intact.

  Disabling the forgiveness fails the reproduction. Removing the budget makes the worst-case
  test hang. Ordinary Ir is within +0.3 %.
- **104.C18 — Placing blocks can loop for a long time on crafted input.** Surface: 104.19 (R1).
  Each block in `insert_multicells` (`buffer/multicell/mod.rs`) gets its own step budget of
  `(W+1)(H+1)`. The trigger: the cursor below a scroll region, and a wall of `s=2` blocks on the
  last two rows. Then `make_room_below` cannot scroll, rule 4 walks the wall, and the wrap
  returns to the same row, so every block spends the whole budget. A 4.3 KB sequence costs
  about 4096 × (W+1)(H+1) passes: seconds of PTY-thread stall, repeatable. Scope:
  `multicell/mod.rs` and tests. Approach: one budget shared by the whole call, plus discarding a
  block at once when a pass returns to a (row, column) it already tried. Verification: a
  worst-case test (the wall, 4096 blocks) that finishes in bounded work, plus the existing
  placement tests. Scheduling: before the final review. **Done (2026-12-19).** One budget of
  `(W+1)(H+1)` passes covers the whole `insert_multicells` call, and once it runs out the
  remaining blocks are discarded. `place_multicell_block` also discards a block as soon as a
  pass returns to a (row, column) it already tried. The tried set is cleared when the screen
  scrolls: `make_room_below` and `skip_past_block` return a `ScreenMotion`. The worst-case test
  (a 200×40 wall and 4096 blocks) takes 0.018 s, against 9.1 s before.
- **104.C19 — Drawing cost grows with the length of a block's text.** Surface: 104.19 (R2). A
  `w≠0` block keeps up to 4096 bytes. Every row slice emits every glyph, and each glyph is
  rasterised at the unshrunk size. A screen of `w=1` blocks with 4096-byte text emits
  millions of instances per frame. One `s=7` block of shrunk CJK can overflow the atlas and
  clear it every frame. Scope: `renderer/vertex/block_glyphs.rs`, `shaping/block_runs.rs`.
  Approach: rasterise at the drawn size (`max(1, round(size_px × shrink))`), and drop glyphs
  narrower than one pixel. Glyphs drawn per slice are then bounded by the block's pixel width.
  Verification: a test bounding the instance count of a 4096-byte block, the fit and alignment
  tests, and ordinary-path GUI Ir. Scheduling: before the final review. **Done (2026-12-19).**
  Glyphs are rasterised at `max(1, round(size_px × shrink))`. `shaped_block_run` drops glyphs
  under one drawn pixel, together with their marks, once per line-cache miss, and keeps at most
  8 marks per base (`MAX_ATTACHED_GLYPHS`, so a stack of zero-advance marks is bounded too).
  - Bound: instances per slice are at most the block's width in pixels × 9. A 4096-byte `w=1`
    text at `s=2` draws nothing. The atlas is not cleared and holds at most 4 entries.
  - Shaping was already bounded: one template per distinct text, shared by every row.
  - Removing the filter fails 3 tests. Rasterising at the unshrunk size fails 2.
- **104.C20 — A whole block is shaped with the font of its first character.** Surface: 104.19
  (R3). `block_run` picks one face for the block. In `w=4;Hi 😀` or `w=3;A日本`, characters
  that face lacks draw as `.notdef`. Scope: `shaping/block_runs.rs` (and block drawing if a block
  carries several runs). Approach: split the block's text into one run per face, as ordinary
  rows do, all in the same block frame. Verification: mixed-script and emoji tests (each glyph
  from a face that has it), and the existing block tests. Scheduling: before the final review.
  **Done (2026-12-19).** `block_runs` splits a block's text into one run per face. As in
  ordinary rows, each cell's face comes from its first code point. All runs share one frame
  through `offset_columns` and `trailing_columns` on `BlockPlacement`, and the shrink is
  computed over the whole block. Only the last run reports the block's columns to
  `run_col_count`, so backgrounds and decorations are drawn once. `Hi 😀!` gives three runs
  (Primary, Emoji, Primary) with the emoji drawn as the colour glyph. Merging the runs back
  into one fails 3 tests.
- **104.C21 — The block-text budget is never given back.** Surface: 104.19 (R4). Every block
  text over the inline size, and every mark attached to a block, interns a new entry in the
  256 KiB multicell budget of the cluster table, and nothing frees it. After about 13 000
  updates of a 20-byte `w≠0` clock, every later long `w≠0` sequence is silently dropped for the
  session. Scope: `freminal-buffer` cluster table and its owner. Approach: reclaim unused
  entries: mark the entries live rows use (screen, scrollback, compact rows) and sweep at idle
  and on RIS and ED 3, or keep reference counts. Stop and report if this needs an
  architectural change. Verification: a test that rewrites a long block many times past the
  budget and still draws, plus the compaction round-trip tests. Scheduling: before the final
  review. **Investigated (2026-12-19); raised with the orchestrator.**
  - The cluster table is append-only by design ("never shrinks"), so ordinary clusters have the
    same limit. Their fallback is U+FFFD, while a block's text vanishes.
  - Cluster ids live in live cells, `CompactRow` bytes, LZ4-compressed scrollback, snapshots
    the GUI holds, and saved state. The table is shared with the GUI through `ClusterTableView`.
  - A correct sweep must decompress all compressed scrollback and coordinate with
    GUI-held snapshots. That is an architectural change, so it was not implemented.
  - Options:
    - (a) Reference counts or a generation mark at the idle tick, with a decompress pass and a
      GUI snapshot epoch.
    - (b) Block text in its own table, reclaimed on RIS, ED 3 or empty scrollback. This does
      not fix a long session.
    - (c) A per-pane cap with an eviction policy for `w≠0` texts.
  - **Closed (maintainer, 2026-12-19): documented; reclamation moved to Task 193.** The limit,
    including the long-running clock case, is documented in the `intern_multicell` comment,
    `KITTY_PROTOCOL_REFERENCE.md`'s differences list and `docs/kitty-protocols.md`. Task 193 is
    an enriched stub in `PLAN_VERSION_130_4.md`, listed in `MASTER_PLAN.md`.
- **104.C22 — A scroll with DECLRMM marks every row it touches as holding tall blocks.**
  Surface: 104.19 (R5). `Row::cells_mut` (`row.rs`), used only by the column-copy scroll in
  `scroll.rs`, sets the marker to `Tall` unconditionally. Those rows then take the cold block
  paths for ever. Scope: `row.rs`, `scroll.rs`. Approach: derive the marker from the copied
  cells, or from the source rows. Verification: a test that the marker stays `Absent` after a
  DECLRMM scroll of plain rows, and the block scroll tests. Scheduling: before the final review.
  **Done (2026-12-19).** `cells_mut` is replaced by `Row::put_cell`, which raises the marker only
  as far as the cell needs. There are tests for plain rows (marker stays `Absent`) and for rows
  that receive a block cell.
- **104.C23 — SU on the full screen does not move blocks into the scrollback.** Surface: 104.19
  (R6). SU is exempted as if its rows went to history, but `scroll_slice_up` drops the top
  row, so a tall block keeps only its lower rows. That state is tolerated (eviction produces
  it too), but the reference and a comment say these scrolls move blocks "partly into
  scrollback". Scope: the comment in `multicell/mod.rs`, `KITTY_PROTOCOL_REFERENCE.md`, a test.
  Approach: correct the wording and pin the behaviour. Verification: the test. Scheduling:
  before the final review. **Done (2026-12-19).** The comment is corrected. Two tests pin the
  behaviour: LF keeps a block whole, with its top row in the scrollback, and SU leaves only the
  block's lower rows.
- **104.C24 — Smaller review items (104.19 R10–R14).**
  - R10: the test helper's `split: bool` becomes a two-value enum.
  - R11: `MAX_OSC_TEXT_SIZING_BYTES` refuses a zero-padded selector with long metadata and full
    text. Give the cap slack for the selector, and add a test.
  - R12: blocks and ordinary text wrap at different columns when DECLRMM is on and the cursor
    is right of the right margin. Check xterm's rule and make both follow it. If ordinary text
    is the one that is wrong, that is pre-existing: fix it here if it is local, otherwise record
    it as its own entry.
  - R13: segment a block's text once per cache miss, not twice.
  - R14: test a block's cursor with a fold above it.

  Scheduling: before the final review. **R10–R12 done (2026-12-19):**
  - R10: `enum Writes { One, Two }`.
  - R11: the cap allows a 16-byte number (`+` and 15 digits), so it is 4370 bytes. There are
    tests for the widest accepted sequence and for padding past the allowance.
  - R12: blocks follow xterm (`charproc.c`, `dotext`/`WrapLine`). The right margin applies
    unless the cursor is right of it; then the line runs to the screen edge, and a wrap goes
    to the left margin. Three tests.

  **R13 and R14 done (2026-12-19), with the GUI fixes:**
  - R13: the text is segmented once, in `block_runs`. `natural_columns` is gone.
  - R14 found a real bug. `snapshot_cursor_block` mapped the cursor through
    `flat_window_start`, which is right only at scroll offset 0, so a scrolled-back view looked
    up the wrong block. It now uses the live window row, as `coords::cursor_buffer_row` does.
    The tests cover a fold above (0 and 3 extra rows) and scroll offsets 0 and 4.

  Ordinary GUI Ir after the GUI fixes is within 1 % (`fgwarm` +0.42 %, layout).
- **104.C25 — Ordinary text right of the right margin wraps at the margin (pre-existing).**
  Surface: 104.C24 R12. xterm's `dotext` uses the screen's last column as the right edge while
  the cursor is right of the right margin ("the right-margin is ineffective until the text
  (may) wrap and get within the margins"). `insert_clusters` (`buffer/mod.rs`) wraps at the
  margin whenever DECLRMM is on, and `writing_outside_the_margins_cannot_reach_the_screen_edge`
  (`reverse_wrap_tests.rs`) pins that. Blocks now follow xterm, so the two disagree. Impact: rare
  (DECLRMM with the cursor right of the margin), but text and blocks wrap at different columns.
  Scope: the line bounds in `insert_clusters`, and that test. Approach: use the same bounds as
  `multicell_line_bounds`, and reverse the test to xterm's behaviour. Verification: the
  reverse-wrap tests, the vttest suite, and ordinary insert Ir within 1 %. Scheduling: Task 104,
  after 104.C19–C20, so blocks and text agree before merge. **Done (2026-12-19).**
  - `Buffer::wrap_bounds_at(x)` is now the one rule for text and blocks;
    `multicell_line_bounds` is gone.
  - After a wrap, the text continues within the margins, so a wrap from right of the margin
    lands on the left margin (`WrapLine`).
  - Two expectations changed, both to xterm's behaviour:
    - `writing_outside_the_margins_cannot_reach_the_screen_edge` became
      `writing_right_of_the_right_margin_runs_to_the_screen_edge_then_wraps_to_the_left_margin`;
    - `rep_after_a_text_only_widen_repeats_a_narrow_cell` now ends in pending wrap at the
      screen edge.
  - The vttest suites are unchanged. Ignoring the cursor-right-of-margin case fails 3 tests.
    Ordinary insert Ir is within 0.01 %.
- **104.C26 — The column just after the right margin cannot be told from a pending wrap.**
  Surface: the final review (R1). freminal stores a pending wrap at the right margin as
  `x == right + 1`, and a CUP to that column gives the same state. `wrap_bounds_at` must
  therefore treat it as the margin span. With `CSI ?69h`, `CSI 4;5s`, `CSI 1;6H`, `a`, xterm
  prints at (0, 5) (`cur_col > rmargin`) and freminal wraps to (1, 3). This holds for text and
  blocks alike. Impact: rare (DECLRMM, a cursor moved to exactly that column, then printing).
  Scope: the cursor model in `freminal-buffer` — a pending-wrap flag separate from the column,
  as xterm keeps one. That touches every cursor and wrap path, so it is not local. Approach: add
  the flag, then make `wrap_bounds_at` use `x > right` for a cursor that is not pending wrap.
  Verification: the pin tests added with the final-review fixes, reversed to xterm's result,
  plus the reverse-wrap and vttest suites. Meanwhile the DECSLRM reference and the changelog say
  "two or more columns right of the margin".
  - A related gap from the same missing state: `last_wrap_column` (`attach.rs`) looks for the
    previous cell at the end of a wrapped row using the margin, because the buffer does not
    record where the previous row's write started. A line that started right of the margin,
    wrapped, then got VS16 or SARA AM as the next row's first character misses its cell. The
    same-row case is fixed (final review R2). A row-level record of the wrap column, or the
    pending-wrap flag, would close both.

  Scheduling: raised with the orchestrator for a home (a later task: it is a cursor-model
  change, not text sizing). **Closed (maintainer, 2026-12-20): moved to Task 194**, "Pending-Wrap
  Cursor State", a stub in `PLAN_VERSION_130_4.md` covering both cases and naming the pinning
  tests, and listed in `MASTER_PLAN.md`.
- **104.C27 — `ShapedRun` grew past a cache line.** Surface: the final timed gate. The block
  field took `ShapedRun` from 64 to 112 bytes. Its hot fields now straddle two cache lines, so
  `build_bg_instances_all_rows/200x50_sparse_1` is +4.8 % with ASLR off at flat Ir. That is
  under the 5 % line, but the cause is real. Impact: a few percent on background building for
  sparse frames. Scope: `freminal/src/gui/shaping.rs` (`ShapedRun`), `shaping/block_runs.rs`
  (`ShapedBlock`, `BlockPlacement`), and `renderer/vertex.rs`. Approach: bring `ShapedRun` back
  to 64 bytes. Options are narrower integer fields in `BlockPlacement`/`ShapedBlock`, block data
  moved behind a per-line side table, or reordering so the hot fields share the first line.
  Boxing `ShapedBlock` alone did not help. Verification: `size_of::<ShapedRun>()` asserted, plus
  the `bg_partial_dirty` and `bg_decorated` rows with ASLR off and environment padding varied.
  Scheduling: raised with the orchestrator. The recommendation is a follow-up inside Task 104
  before merge if the maintainer wants the last few percent; otherwise accept it as within the
  threshold. **Closed (maintainer, 2026-12-20): accepted as an explained residual.**
  `ShapedRun` went from 64 to 112 bytes, and `build_bg_instances_all_rows/200x50_sparse_1` is
  +4.8 % with ASLR off at flat Ir. That is under the 5 % line and needs no change.
- **104.C28 — PR #670 review threads.** Surface: the automated review of PR #670. Each thread
  was checked against the code. Scope and dispositions:
  - Real bugs, each fixed with a regression test that fails before the fix:
    - An atlas reset in the middle of a block run leaves the run's earlier glyphs with stale
      UVs (`atlas.rs`, `block_glyphs.rs`). The ordinary foreground path is checked for the same
      hazard.
    - A VS16 or SARA AM widening a cell over a tall block's top-left orphans the lower row
      (`attach.rs`, the `Widened::Cell` arm).
    - A block moved upward without a scroll skips the DECDWL/DECDHL check on its destination
      rows (`multicell/mod.rs`).
    - A block glyph spanning two columns takes one colour, so selecting, or putting an extra
      cursor on, only its second column does not recolour it (`block_glyphs.rs`).
  - Flaky: the 3 s wall-clock assertion in `tests/text_sizing.rs` becomes a deterministic work
    bound.
  - Test strengthening: the block pixel test compares against the same block geometry with
    blank text.
  - Declined: structured results from the new `Row` mutations. They follow the existing `Row`
    convention (`replace_cell_text`, `blank_cell` and `narrow_wide_head` return `bool` on
    `main`, and erase/insert/clear return `()`). Each sets the row's `dirty` flag, and damage
    comes from the per-row content epochs computed at flatten, not from mutation results.
  - Docs: the `s*w` width in `text-and-width.md`, the `w=0` cursor advance in `osc-66.toml`,
    the metadata delimiter and the 4370-byte body cap in the kitty reference (and the 104.4
    note), and the SD difference from kitty in section 7f of `test-scripts/text_sizing.sh`.

  Verification: the new tests, the full suite, the gl-pixel suite, and callgrind on block
  emission, the ordinary foreground and the text insert path against `main` `c4a1a6e3`.
  Scheduling: inside Task 104, before merge. **Done (2026-12-20):**
  - Atlas reset (`c716d5f7`, `2c13540c`). The hazard also hit the ordinary path and predates
    Task 104: growth, shelf eviction or a clear during a build left earlier instances with stale
    UVs. The atlas now carries a layout epoch. `build_foreground_instances` builds again, at
    most twice more, when the epoch moved. Each pane owns its atlas, and every build rewrites
    all its instances, so nothing outside one build can hold stale UVs.
  - Colour split (`2c13540c`): one instance per stretch of the same colour, one when uniform.
  - Pixel test (`f1e7450a`): fails with block glyph emission disabled.
  - Buffer (`386119ec`):
    - `place_widened` tears tall blocks for all three widen sites.
    - The DECDWL/DECDHL check covers the moved-up extent.
    - A test-only pass counter replaces the 3 s clock assertion.
  - Each new test failed before its fix. Ir: ordinary and uniform-block modes are within 0.25 %
    of `8392916c` (block emission within 0.65 %, run to run), and the buffer driver is within
    0.003 %.
- **104.C29 — PR #670 full review threads.** Surface: the automated full review of PR #670.
  Each thread was checked against the code:
  - Lower-row skipping wins over the top-row overwrite rules. The spec ranks them the other way.
  - ICH applies the deletion-end cut to blocks.
  - The column-confined scroll path skips the destination-row DECDWL/DECDHL check.
  - The final rebuild pass can still return stale atlas UVs.
  - A URL inside a block that is followed by more text goes undetected.
  - The compact width is silently clamped to `u32::MAX`.
  - Docs: the reference history note, and the `--no-clear` scroll in the exerciser.
  - Declined: underscore emphasis in this file. The repository's `lint-markdown` (MD049,
    `consistent`) rejects it, because the file's other emphasis spans use asterisks, and
    changing them all would reformat the whole plan document.

  Verification: a regression test per bug that fails before the fix, callgrind on the buffer
  and GUI drivers against `main` `c4a1a6e3`, and the full suite. Scheduling: inside Task 104,
  before merge. **Done (2026-12-20):**
  - Buffer (`4bdb7e67`):
    - A block is skipped only when it is touched below its top row and the incoming rectangle
      does not cover that top row; ordinary text already followed the same precedence.
    - ICH and IRM insertion cut only before the cursor; DCH keeps both cuts.
    - A column-confined DECLRMM scroll checks the rows the block lands on.
    - A URL match ending inside one entry takes the entry whole, which is one link for a block.
    - The compact width is capped at 65,535, the PTY's `u16` column limit: `from_bytes` rejects
      wider, `Row::compact` keeps a wider row live, and `from_row` debug-asserts the cap.
      `CompactRow` keeps its size and ordinary rows their bytes.
    - Three emulator tests that encoded the old ICH and skip behaviour now follow the spec's
      precedence.
  - Atlas (`28514dee`): the third foreground pass pins the layout. Shelves touched since the
    pin are not evicted, and growing or clearing is refused, so a glyph that cannot be placed
    is dropped. The retries are out of line, and a stable frame pays one compare.
  - Docs: the reference history note and the exerciser's `--no-clear` scroll.
- **104.C30 — Findings from the maintainer's visual run (104.18).** Surface: the maintainer ran
  `test-scripts/text_sizing.sh` under the `cdaebf4c` release build.
  - Selecting a block works only from its top row, and the highlight never spans both rows.
    Q104.10 is revised: any covered cell selects the whole block.
  - `s=2` with a VS16 heart draws at about half the rocket's size.
  - Shrunk text sits at the top of its block instead of being centred vertically.
  - Exerciser cosmetics: the page 2 labels collide, and on pages 6a and 7f the cursor is left
    over the title.

  Verification: tests for the selection copy and highlight, the block width and glyph extent,
  and the shrink centring; callgrind with the C29 gates. Scheduling: inside Task 104, before
  merge. **Done (2026-12-20):**
  - Selection (`e3618881`): the copy writes a block's text once, where the selection first
    reaches it in reading order. The GUI widens the highlight to the block's rectangle with one
    shared function, and damage covers the widened rows. Both sides stay linear in the number
    of blocks: the copy uses a set, and the highlight uses a sorted slice list searched per
    cell. A fully selected 200x60 screen of single-cell blocks costs 4.02 times the 100x30 one,
    down from 15.3 times.
  - Shrunk text is centred vertically (`863970f8`), confined to the shrink path.
  - The VS16 heart is not a bug. The spec's VS16 rule widens only "a single, unscaled cell",
    as TS30 and R104.15 record, so a heart at `s=2` is a 2x2 block drawn at half the rocket's
    size. The exerciser's page 1 expected 4x2 and is corrected, and tests pin the width and face
    (`25829dea`).
  - Exerciser: the page 2 labels are spaced, and pages 6a and 7f leave the cursor below their
    content.
  - Gate for C29 and C30 together, callgrind against `main` `c4a1a6e3` at `e3618881`:
    - Buffer driver: the same figures as before C29 (`ascii` +0.75 %, `combining` +1.07 %, ICH
      −11 %, scroll modes −41 % to −59 %).
    - GUI driver: every ordinary mode is within ±0.6 % (`fg` −0.06 %, `fgwarm` −0.20 %,
      `partial` +0.30 %, `scroll` +0.29 %, `cold` −0.29 %).
- **104.C31 — Findings from the maintainer's re-run.** Surface: the re-run of
  `test-scripts/text_sizing.sh` at `9479e2bf`.
  - A selection that starts inside a block disappears on release, though dragging from outside
    keeps it.
  - Partial selection inside an explicit-width block is not possible. That is the spec's model,
    so it is explained, not changed: with a non-zero `w`, "the resulting multicell contains all
    the text in the escape code", and the spec tells programs to "split up the text into chunks
    that fit in `w` cells and send one escape code per chunk". Kitty's documentation says
    nothing about selecting multicell characters. `docs/kitty-protocols.md` gains one sentence.
  - Stale pixels, cut-off emoji from page 1, showed for a few frames on page 8 and cleared when
    the window lost focus. Probably a damage or present-region gap; root-caused under
    `freminal-damage-model`.

  Verification: tests for drag-in-block release, a click, word and line selection on a block,
  copy-on-select and PRIMARY; a regression test reproducing the stale pixels; callgrind on the
  buffer and GUI drivers against `main` `c4a1a6e3`; the full suite. Scheduling: inside Task
  104, before merge. **Done (2026-12-20):**
  - Selection (`ccc33d75`). The cause was not the endpoints: the GUI never normalises them to
    a block, and a drag that crosses a cell inside a block survives release, sending one
    PRIMARY/copy request. A press that never left its cell is already a one-cell range, and
    the 104.C30 expansion widened it to the whole block, so it looked selected until release
    cleared it as a click. A one-cell selection now claims no block; the whole block shows
    once the drag crosses a cell. Tests cover press-only, a cross-cell drag, a click, word
    selection and line selection.
  - Stale pixels: no freminal cause was found with truthful buffer ages. A read-only audit
    and a replay of page 1, the page clears and page 8 through the damage path show the
    damage union covers every row page 1 drew a block on. A row-level model of buffer ages 2
    and 3 matches a full repaint. The likely causes are the driver's buffer age or the
    compositor. The audit's gaps are fixed:
    - A failed swap was recorded as presented, so the buffer-age union could describe a frame
      that never reached the screen. It now invalidates the history, and the next frame
      presents in full (`3a6e6517`, pre-existing, with a changelog fragment). Classified
      global: the back buffer's contents are unknown.
    - An `s=1` explicit-width block on a DECDWL row could draw past the pane, and the cursor
      damage rect was clamped only on the left and top. Both are clipped to the pane
      (`bf041fcf`).
    - A glyph the pinned atlas pass drops stays missing until its row changes. Its row is drawn
      as background that frame, so no stale pixels: the 104.C29 trade-off, unchanged.
  - Diagnostics for the maintainer's machine: a `frame-profiling` build's
    `buffer_age_histogram` (an age of 3 or more just before the glitch points at the driver),
    "swap failed" warnings in the log, whether the fragments sit at page-1 or page-8
    positions, and a screenshot taken without changing focus.
- **104.C32 — PR #670 threads on `9479e2bf`.** Surface: the automated review.
  - `Row::place_multicell_block` let an overflowing `col + columns` pass its guard;
    `place_wide_pair` had the same `col + 2`. Real input cannot reach it (the PTY caps the width
    at 65,535), but production code must not panic.
  - The test harness's `with_double_block` dropped format marks outside the block.
  - The 104.C29 atlas test passed if the pinned pass drew nothing.

  Verification: tests that fail before each fix. Scheduling: inside Task 104. **Done
  (2026-12-20):** `checked_add` in both guards, refusing before any change (`0baba520`); tags
  outside the block are kept and rebased, and each frame of the atlas test must draw
  (`bf041fcf`).
- **104.C33 — A third click on a multi-column word only dismisses the word selection.**
  Surface: the 104.C31 implementer. The second click's word selection is still active when the
  third press lands, and the press handler's "a selection exists, so clear it" branch runs
  before click counting, so line selection is reachable only after a one-column word. Ordinary
  text behaves the same, so it predates Task 104. Impact: triple-click line selection mostly
  does not work. Scope: the press handler in `freminal/src/gui/terminal/input.rs`. Approach:
  count clicks before deciding to clear. Verification: the pinning test reversed, plus the
  selection suite. Scheduling: moved to Task 203, "Triple-Click Line Selection on Wide Words"
  (v0.13.4), which cites the pinning test
  `a_third_click_on_a_block_dismisses_the_word_like_it_does_for_text`.
- **104.C34 — Artifacts under load.** Surface: the maintainer's run of `3dfbf353`. As soon as
  another process loads the machine, cursor-coloured trail slivers and stale emoji fragments
  stay on screen across pages, and any focus change clears them. So they are stale back-buffer
  content that a full repaint fixes. Impact: visible garbage during ordinary use. Scope: the
  GUI damage derivation and the windowing present region. Approach: root-cause with a seeded
  stress reproduction (skipped snapshots, buffer ages 1 to 4, cursor-only and blink frames,
  block and emoji edits, the cursor trail), tested at row and pixel level. Candidates: A, the
  cursor's drawn extent missing from its change check; B, the atlas dropping glyphs in the
  pinned pass; C, a glyph, background or cursor quad drawing outside its damage rect. No
  fallback to `Full` unless the trigger is global under the damage model. Verification: a
  reproducer that fails before the fix, run against `main` `c4a1a6e3`, `9479e2bf` and HEAD;
  callgrind against `main`; the full suite. Scheduling: inside Task 104, blocking the merge.
  **Done (2026-12-20):**
  - Root cause (pre-existing; the same code is on `main`): while echo is off (the exerciser's
    silent read at each prompt), the GL cursor was hidden and egui painted the password lock
    at the trail-interpolated cursor position, in the warning yellow, with no damage. Every
    glide step left a lock in whichever back buffer it was painted into, and later partial
    presents sliced it. The fragments' fill (`#f9e2af`, the theme yellow, not the cursor colour)
    and anti-aliased edges matched the lock in all three captures, and with the trail off they
    did not appear. The lock also ignored scrolling, folds and the cursor row leaving the view.
  - Fix (`22f584a1`): the lock is a cursor appearance. It takes the cursor's position and
    visibility rules, its painted extent (the glyph's advance and ink bounds) is the drawn
    cursor quad, and the existing cursor damage covers its old and new positions through the
    buffer-age history. Tests for the glide, a scroll offset, a fold, the cursor row off
    screen, and the ink bounds at scale 1 and 2.
  - Found on the way, each with a test that fails before its fix:
    - A frame egui laid out twice kept only the second pass's damage (`aacb1eae`,
      pre-existing; it did not fire in the captures).
    - A failed swap followed by a frame with no damage left the screen stale (`241148b6`).
    - A command-block gutter strip kept its old colour when a command finished
      (`22f584a1`), and a duration label that appeared or went away was not damaged (the
      following commit); both pre-existing.
  - Audit of the other overlays painted over the terminal surface: the bell flash, search
    overlay, link tooltip and progress bar are covered by damage, with guard tests for the
    progress bar and gutter.
  - An independent review of the round found 14 items, all fixed in the next commit:
    - the atlas retry mapped dropped screen rows to the wrong snapshot rows under folds;
    - a swap that kept failing retried at full speed (it now backs off to 1 s);
    - a repaint delay asked for in an earlier layout pass was lost;
    - the lock was placed from the pane-clamped rect (latent with the bundled font);
    - turning the gutter off fell back to a full repaint;
    - nits: allocations, comparison cost, headers and test units.
  - A seeded damage stress model (snapshot skips, buffer ages 1 to 4, failed swaps, blink and
    glide) and atlas texture tests stay as guards (`41e89926`, `22f584a1`). The
    `frame-profiling` build logs presents, pane damage, buffers, builds, paints and repaint
    needs.
- **104.C35 — PR #670 threads on `3dfbf353`.** Surface: the automated review.
  - The text-sizing copy paragraph in `docs/kitty-protocols.md` promised that any part of a
    block copies its text once, but a block whose top row has been evicted copies nothing.
  - The buffer-age damage test skipped `FrameDamage::None` frames without checking that the
    presented content still matched, so a wrongly unchanged page would pass.

  Verification: the docs state the exception; the strengthened test fails when a step wrongly
  reports no damage. Scheduling: inside Task 104. **Done (2026-12-20):** the exception is in
  the docs and the test checks frames with no damage (`41e89926`, `b507e19f`).
- **104.C36 — The glyph atlas can drop glyphs and never retry them.** Surface: candidate B of
  the 104.C34 investigation. When the atlas is out of room, an unpinned pass evicts a shelf
  before trying to grow, possibly one the same pass used, so passes can ping-pong. The final
  pinned pass then drops what it cannot place, and the row baselines advance, so the dropped
  glyphs are not drawn until their rows change. Impact: missing glyphs on a page that brings
  many large glyphs at once. The production atlas size hides it in tests, but a 64 px atlas
  drew 46 of 420 glyphs. Scope: `freminal/src/gui/atlas.rs` and the foreground build's
  baselines. Approach: grow before evicting a shelf used in the current pass, and rebuild the
  rows whose glyphs were dropped on a later frame, bounded rather than `Full`. Verification:
  the small-atlas reproducer, failing before the fix; the existing atlas tests; callgrind.
  Scheduling: inside Task 104. **Done (2026-12-20, `22f584a1`):** an unpinned pass grows before
  evicting a shelf it used, and rows the pinned pass dropped are rebuilt on the next frame
  while each retry places more glyphs; a set that can never fit stops retrying. A 64 px atlas
  now draws all 420 glyphs of the test page.
- **104.C15 — kitty master changes not tracked anywhere.** Surface: 104.18b (master delta).
  Task 191's stub (`PLAN_VERSION_130_4.md`) lists only bidi and partial draw. These are missing:
  - the rewritten IL rule, which keeps blocks partly scrolled off the screen bottom (conflicts
    with F104.9);
  - spacing marks widening a cell up to 4 columns, which conflicts with `CellWidth`'s 2-column
    limit;
  - ten precomposed letters becoming width 2;
  - a variation selector after a spacing mark having no effect;
  - Unicode 18, which belongs to the `freminal-unicode-tables` watch.

  The "fractional-scale fill" item named in this plan's activation notes is not in the master
  text, so it is struck. Partial draw would also break the model's assumption that every
  block has a `dx == 0` cell. Scope: `PLAN_VERSION_130_4.md` Task 191 (owned by the
  orchestrator). Approach: add the items there, together with the conflicts. Verification: the
  stub lists every master delta. Scheduling: Task 191, at its activation, and the orchestrator
  updates the stub when this task merges.
  Whether partial draw folds into Task 104 is Q104.14.

**Questions raised by 104.18b (for the maintainer).** All four were ruled on the same day (see
the rulings after the list).

- **Q104.12 — A combining mark leading OSC 66 text.** The spec's rule 1 says text "specified
  via this escape code" that is a combining character is added to the existing block. Kitty
  drops a leading mark (F104.5), and so does freminal. *Recommendation:* keep following kitty,
  marked "(differs from spec text)".
- **Q104.13 — A combining mark after a block's lower row.** Rule 1 takes precedence over rule 4
  and does not depend on the row. F104.7 discards the mark, as kitty does. *Recommendation:* keep
  following kitty, marked "(differs from spec text)".
- **Q104.14 — Kitty 1.0 partial draw (`x`/`y`/`c`/`r`).** Task 191's stub says it "folds into
  Task 104 if it is still open". This section says kitty 1.0 material goes to Task 191.
  Kitty 1.0 is unreleased, and partial draw changes the block model. *Recommendation:* keep
  Task 104 at 0.51.1, and correct Task 191's line.
- **Q104.15 — Does a fraction make an `s=1` block "scaled"?** The spec's VS16 and SARA AM rule
  applies to "a single, unscaled cell whose width was not set explicitly". *Recommendation:*
  only `s` counts as scaling, which is the current same-write behaviour; 104.C11 makes the
  later-write path agree.

**Maintainer rulings (Task 104, 104.18b), 2026-12-19.** Each adopts option (a), the
recommendation above.

- **R104.12:** a leading combining mark in OSC 66 text is dropped, as kitty does
  (differs from spec text). Pinned by
  `a_leading_mark_never_joins_the_block_before_the_cursor` and
  `a_leading_zero_width_code_point_never_joins_the_cell_before_the_cursor`.
- **R104.13:** a mark whose previous cell is a block's lower row is dropped, as kitty does
  (differs from spec text). Pinned by `a_mark_that_lands_on_a_lower_row_of_a_block_is_discarded`.
- **R104.14:** Task 104 stays at kitty v0.51.1, and partial draw stays in Task 191. Task 191's
  "folds into Task 104" line in `PLAN_VERSION_130_4.md` is corrected.
- **R104.15:** only `s > 1` counts as scaled, so an `s = 1` block with a fraction and no
  explicit `w` widens under VS16 and SARA AM / LAO AM. 104.C11 makes separate writes do the
  same, and its tests pin this.

## Task 102 — Kitty File Transfer (OSC 5113) (v0.13.3; decomposed 2026-12-18, complete 2026-12-20)

**Goal.** Implement the file-transfer protocol in both directions, as released in kitty 0.51.1
(`docs/file-transfer-protocol.rst` at tag `v0.51.1`, read in full on 2026-12-18; the master text
is identical). That covers regular files, directories, symlinks and hard links; `zip=zlib`;
rsync deltas in both directions; quiet levels; cancel; the `pw=` bypass; and a consent prompt
for every session.

**Activated on 2026-12-18 (maintainer: decomposed, not started).** Phase 0 (102.1–102.4) is the
foundation shared with Task 146, on `task-102/consent-and-pacing`. The rest of the task is on
`task-102/file-transfer`. See "Execution model for Tasks 104, 102 and 146". Recon against
`c48f6180` found:

- **Routing.** OSC 5113 has no `OscTarget`; it falls to `warn_unknown_osc`
  (`ansi_components/osc.rs:888`), which warns with the number and puts the bounded raw body in a
  `debug!` line. The default body cap is `MAX_OSC_BYTES` (1 MiB, `osc.rs:44`).
- **Consent (Task 133).**
  - The wire is complete on the GUI side, but nothing in the emulator emits a request.
    `TerminalEmulator::await_consent` and `receive_consent_decision` exist (`interface.rs:739`,
    `:745`). The PTY consumer discards the receipt (`let _ =`, `freminal/src/gui/pty.rs:2016`),
    and the handler has no way to receive a decision.
  - A `WithdrawConsent` dropped by `WindowCommandBudget` is only counted (133.C4).
- **Replies.**
  - `write_osc_response` (`terminal_handler/pty_writer.rs:214`) `try_send`s into a queue of 1024
    messages (`REPLY_QUEUE_CAPACITY`) with a 4 MiB byte budget (`MAX_QUEUED_REPLY_BYTES`,
    `interface.rs:246`, `:255`).
  - A reply over budget is dropped and counted, and nothing retries it. Streamed file data
    therefore needs pacing; it must never be dropped.
- **No worker threads and no clock abstraction.**
  - The handler spawns nothing, and it calls `Instant::now()` directly.
  - The PTY consumer loop (`freminal/src/gui/pty.rs:2091`) already has an idle deadline and a
    time-driven wake input (`idle_wake_delay`, `:590–617`).
- **Policy.** `[security] allow_kitty_file_transfer` (`config.rs:750`, default off) gates only
  graphics `t=f`/`t=t`/`t=s`, through `HostCapabilities::kitty_file_transmission`.
- **File helpers.** The safe-open helpers are private to `graphics_kitty.rs`:
  `open_regular_kitty_file`, `require_regular_file`, `FileIdentity` and `is_refused_kitty_path`.
  They are read-only, and nothing exists for writing.
- **Wire foundations.**
  - `key_value::tokenize` supports a `Semicolon` separator.
  - `base64::decode` (lenient), `decode_strict` and `encode_unpadded` exist; `encode_unpadded`
    has no production caller yet.
  - `BoundedChunkAssembler` buffers whole payloads, so it is not a streaming sink.
- **Dependencies.** `flate2`, `sha2` (workspace) and `tempfile` (workspace) are present. There
  is no direct `twox-hash` or `subtle`.
- **Fuzzing.** `terminal_state` keeps host file transmission refused (`HOST_CAPABILITIES`).

**Stub decisions kept and corrected.**

- **Kept:**
  - The goal covers files, directories, links, zlib, rsync in both directions, `q`, `cancel`,
    `pw` and the consent prompt.
  - "Files-only v1" stays dropped.
  - The short wire key names.
  - Integer sentinels: `-1` means unspecified. The spec now says so explicitly.
  - There is no `finished` action.
  - The send-direction prompt cannot show names. A receive prompt shows the requested paths,
    capped as `RequestedPaths` caps them (16 paths, 256 bytes each).
  - Replies go through the handler path, not `pty_write_tx`.
  - Receive-direction data needs backpressure. That is 102.3, which replaces the stub's "the
    write channel is unbounded" with the measured cause: the queue is bounded and drops.
  - The security requirements from kitty's CVE fixes and the 0.51.1 symlink fix (FX1–FX7
    below).
  - The rsync wire details (FD3–FD6).
  - The reference limits (FK1–FK3).
  - `pw` is a base64 string.
  - The dependency plan: `twox-hash` with `xxhash3_64` and `xxhash3_128`, plus a constant-time
    comparison crate (`subtle`), and `flate2`.
- **Kept, with the reason stated:**
  - The terminal's own base64 replies are unpadded. The spec says only "standard base64", and
    its own example is padded (`n=c29tZWZpbGU=`), but the stock kitten decodes with Go's
    `RawStdEncoding`, which rejects padding. That makes it a kitty tie-breaker for interop,
    re-checked in 102.5.
  - Input is accepted padded or unpadded.
- **Corrected:**
  - *"SHA-256: no crate is present today."* `sha2 = "0.11.3"` is a workspace dependency already.
    Only `freminal-terminal-emulator` lacks it.
  - *Pairs are `;`-separated.* The OSC is `5113 ; key=value ; key=value …`. `tokenize` runs
    with `KeyValueSeparator::Semicolon`, not the colon used by OSC 66, OSC 7501 and OSC 5522.
  - *The `st` (status) and `n` (name) values are base64 strings on the wire* (the spec's key
    table), so a reply reads `ac=status;id=x;st=T0s` with the value unpadded. The stub's
    examples show the prose form.
  - *"Bypass scheme: … or also kitty's `kitty-1` scheme."* That is now Q102.3. The stub left it
    open.
  - *"I/O thread model: a worker per session."* A worker thread needs a new channel into the
    PTY consumer, which is an architecture decision. The Design instead uses bounded,
    synchronous I/O on the PTY thread plus the paced reply stream, which needs no new channel
    (Q102.7).

**Design (orchestrator; the parts a question can change name the question).**

- **Module.** A new `terminal_handler/file_transfer/` directory (`mod.rs`, `session.rs`,
  `send.rs`, `receive.rs`, `rsync.rs`, `fs_write.rs`, `fs_read.rs`, `bypass.rs`), held as one
  `FileTransfers` field on `TerminalHandler`. Wire types go in a new
  `freminal-common/src/buffer_states/file_transfer.rs`, and the parser in a new
  `ansi_components/osc_file_transfer.rs`.
- **Naming.** Directions follow the spec: a *send* session writes local files that the remote
  sends; a *receive* session reads local files for the remote.
- **I/O.** Bounded and synchronous on the PTY thread (Q102.7):
  - A data command writes at most one 4096-byte chunk, after decompression in bounded steps.
  - Reads for the receive direction, signatures and deltas are produced lazily, one chunk at a
    time, by the paced reply stream (102.3).
  - Opens are non-blocking with `O_NOFOLLOW`, and a regular file is required on the opened
    handle (the `t=f` rules).
- **Consent** goes through 102.1:
  - A send session asks with `ConsentProtocol::file_send()`.
  - A receive session asks with `file_receive(paths)` once its `size` file commands have
    arrived.
  - `cancel`, idle expiry and pane close all withdraw the prompt.
- **Policy and secrets.**
  - A new `[security]` key (Q102.2) decides between refusing every session and asking.
  - The bypass password (Q102.3) reaches the PTY thread through a new `InputEvent` variant on
    the existing pane channel. That is not a new channel.
  - Its type has a redacting `Debug`, and it is never logged.
- **Writes.**
  - Each file goes to a temporary file beside its destination (`tempfile::Builder::tempfile_in`).
  - At `finish`, temporary files are renamed into place, then hard links are made, then
    symlinks last. Metadata is applied through file handles, never by path.
  - Making symlinks last is what makes FX7 hold: no data is written after any link exists.

**Requirement map (kitty 0.51.1, every normative statement, plus the stub's security and limit
requirements).**

| Req | Section           | Requirement                                                                                                      | Covered by     |
| --- | ----------------- | ---------------------------------------------------------------------------------------------------------------- | -------------- |
| FS1 | Overall design    | Every session is approved by the user before data moves, unless a pre-shared password is given                   | 102.8, 102.9   |
| FS2 | Send              | The terminal drops a session that sends any command before `OK`                                                  | 102.8          |
| FS3 | Send              | `status=OK`, or `EPERM:User refused the transfer`                                                                | 102.8          |
| FS4 | Send              | `file` replies `STARTED` (files), `OK` (directories) or an error such as `EPERM`                                 | 102.11         |
| FS5 | Send              | Data for a file that is not `STARTED` is discarded                                                               | 102.11         |
| FS6 | Send              | Data chunks are at most 4096 bytes                                                                               | 102.6, 102.11  |
| FS7 | Send              | `PROGRESS size=` after each data command; `OK size=` after `end_data`                                            | 102.11         |
| FS8 | Send              | A write error replies an error code; further commands for that file are ignored                                  | 102.11         |
| FS9 | Send              | `finish` commits: metadata, links; errors are reported                                                           | 102.12         |
| FR1 | Receive           | `receive size=N`, then N `file` commands; any further command before `OK` is an error                            | 102.8, 102.15  |
| FR2 | Receive           | `OK` or `EPERM:User refused the transfer`                                                                        | 102.8          |
| FR3 | Receive           | Recursive listing; symlinks not followed and sent as symlinks; `fid`=client id, `st`=actual id, `pr`             | 102.15         |
| FR4 | Receive           | The listing ends with `OK` carrying `n=` the home directory                                                      | 102.15         |
| FR5 | Receive           | A listing error replies per client `fid` (for example `ENOENT`)                                                  | 102.15         |
| FR6 | Receive           | Data by path; never for directories (any symlink is served, R102.40); one file at a time; 4096-byte chunks       | 102.16, C19    |
| FR7 | Receive           | A read error replies `EIO` for the file                                                                          | 102.16         |
| FR8 | Receive           | `finish` ends the session                                                                                        | 102.16         |
| FC1 | Cancel            | `cancel` drops the session at any time and replies `CANCELED`                                                    | 102.8          |
| FQ1 | Quiet             | `q=1` suppresses acknowledgements; `q=2` suppresses everything but data                                          | 102.8          |
| FM1 | Metadata          | UTF-8 POSIX paths; `~/` is HOME; absolute or `~/` only; 255-byte components, 4096 total; `/C:/` form             | 102.6, 102.10  |
| FM2 | Metadata          | mtime is nanoseconds since the epoch, with the closest approximation the filesystem allows                       | 102.12, 102.15 |
| FM3 | Metadata          | Permission bits including sticky, setgid and setuid, best effort; the Windows read-only mapping                  | 102.12, 102.15 |
| FM4 | Metadata          | `-1` means unspecified; omitted permissions and mtime are not applied                                            | 102.6, 102.12  |
| FL1 | Links (send)      | Hard link: data is the target `fid`; a target not transmitted arrives as a plain file                            | 102.12         |
| FL2 | Links (send)      | Symlink data `fid:`, `fid_abs:` or `path:`                                                                       | 102.12         |
| FL3 | Links             | A target that cannot be translated: no symlink, or a broken one                                                  | 102.12, 102.5  |
| FL4 | Links (receive)   | The listing carries the link type, and `d=` the target's id when the target is listed                            | 102.15         |
| FL5 | Links (receive)   | A symlink's data is its target as a UTF-8 path; the client does not request hard-link data                       | 102.16         |
| FD1 | rsync (send)      | `tt=rsync`: `STARTED` carries `tt=rsync` if the file exists; the terminal sends the signature; applies the delta | 102.14         |
| FD2 | rsync (receive)   | The client sends a signature; the terminal replies with the delta                                                | 102.17         |
| FD3 | rsync format      | 12-byte little-endian header; every type 0; `block_size`                                                         | 102.13         |
| FD4 | rsync format      | Block signatures: `u64` index, `u32` weak hash, `u64` strong hash                                                | 102.13         |
| FD5 | rsync format      | Delta operations `Block`, `Data`, `Hash`, `BlockRange`; the output checked against `Hash`                        | 102.13         |
| FD6 | rsync format      | Weak hash: the rsync rolling checksum; strong: XXH3-64; checksum: XXH3-128                                       | 102.13         |
| FZ1 | Compression       | `zip=zlib` (RFC 1950) per file, in both directions                                                               | 102.11, 102.16 |
| FB1 | Bypass            | `pw` = base64 of `sha256:` + SHA-256(`id;password`); only SHA-256 is defined                                     | 102.9, Q102.3  |
| FB2 | Bypass            | Prefixes starting `sha` are reserved; a terminal may add its own scheme                                          | 102.9, Q102.3  |
| FE1 | Encoding          | `OSC 5113 ; key=value ; … ST`; keys `[a-zA-Z0-9_]`; unknown keys ignored                                         | 102.6          |
| FE2 | Encoding          | The short key names and value types (enum, `safe_string`, integer, `base64_string`, `base64_bytes`)              | 102.6          |
| FX1 | Security (stub)   | `O_NOFOLLOW` on destination and signature opens                                                                  | 102.10, 102.14 |
| FX2 | Security (stub)   | Unlink an existing symlink or multi-link destination before writing                                              | 102.10         |
| FX3 | Security (stub)   | rsync only into plain regular files with `nlink == 1`                                                            | 102.14         |
| FX4 | Security (stub)   | Temporary file beside the destination, then an atomic rename                                                     | 102.10         |
| FX5 | Security (stub)   | Never bypass without a configured secret                                                                         | 102.9          |
| FX6 | Security (stub)   | Compare secrets in constant time                                                                                 | 102.9          |
| FX7 | Security (0.51.1) | No write outside the destination through symlinks sent earlier in the same session, either direction             | 102.12, 102.16 |
| FK1 | Limits (stub)     | A session idle for 10 minutes expires                                                                            | 102.9          |
| FK2 | Limits (stub)     | At most 10 concurrent sessions per direction; commands without an `id` are ignored                               | 102.8          |
| FK3 | Limits (stub)     | A duplicate `send` on an active id aborts it                                                                     | 102.8          |

Coverage: 49 requirements, every one mapped to a subtask. Recorded deviations, each pending its
question:

- FB2's kitty-specific `kitty-1` scheme is not implemented (Q102.3). The stock kitten's default
  bypass therefore prompts (differs from kitty).
- Destinations are confined to HOME (Q102.4) (differs from kitty, which writes anywhere the user
  can).

**Questions for the maintainer (Task 102).**

- **Q102.1 — 133.C4, a withdrawal dropped at the Report cap.** R133.5 admits withdrawals through
  the budget, like requests. *Recommendation:* a `WithdrawConsent` bypasses the count when its id
  matches an admitted, unanswered request from the same pane. Withdrawals are then bounded by
  admitted requests and cannot flood. *Alternative:* the consumer keeps dropped withdrawals and
  retries them when the budget frees.
- **Q102.2 — Policy and default.** *Recommendation:*
  - A new key, `[security] kitty_file_transfer = "off" | "ask"`, default `"off"`, following the
    trust-boundary rule (off or narrowest by default).
  - It is separate from `allow_kitty_file_transfer`, which keeps gating graphics host media only.
  - `"off"` replies `EPERM` to every session (subject to `q`), with no prompt and no bypass.
- **Q102.3 — Bypass.** *Recommendation:*
  - Implement only the spec's `sha256:` scheme, with the password in
    `[security] kitty_file_transfer_password`, documented as plain text in the config file.
  - Do not implement kitty's `kitty-1` public-key scheme. It is kitty-specific, needs
    `KITTY_PUBLIC_KEY` plumbing and new crypto dependencies, and the spec reserves it for kitty.
  - The bypass works only when the policy is `"ask"` and a password is configured.
- **Q102.4 — Where received files may go (send sessions).** The remote picks the destination, and
  the prompt cannot show it (FS1, the stub's FT2). *Recommendation:* confine destinations to the
  user's home directory after resolving `~/` and `..`. Refuse paths outside it and the forbidden
  prefixes (`/proc`, `/sys`, `/dev`), with `EPERM`. *Alternatives:* kitty parity (anywhere the user
  can write), or a configured root under which remote paths are re-rooted.
- **Q102.5 — Caps.** *Recommendation:*
  - 4096 bytes per data chunk (the spec).
  - At most 10,000 files per send session.
  - At most 1,024 requested paths per receive session.
  - At most 100,000 listing entries per receive session.
  - 64 MiB per rsync signature or delta stream held in memory.
  - No byte cap on streamed file data: memory stays at one chunk and the disk is the limit.
    zlib output is inflated in bounded steps.
  - Each count has a named constant and the uniform error reply.
- **Q102.6 — RIS and DECSTR.** *Recommendation:* follow kitty. RIS does not abort sessions,
  because transfers are not screen state. Closing the pane aborts them: temporary files are
  deleted and prompts dropped.
- **Q102.7 — I/O model.** *Recommendation:* bounded synchronous I/O on the PTY thread plus the
  paced reply stream (Design). There is no worker thread and no new channel. The known cost: a
  slow or network filesystem can stall that one pane for the duration of one chunk operation.
  *Alternative:* a worker thread per session with a channel back into the consumer loop. That is
  an architecture change.
- **Q102.8 — Overwriting in send sessions.** *Recommendation:* overwrite, as kitty does. rsync
  presumes updating an existing file. FX2 and FX4 make the replacement safe.
- **Q102.9 — Interop testing.** *Recommendation:* the maintainer runs `kitten transfer` (102.21)
  with their own kitty. No `flake.nix` change.
- **Q102.10 — Windows.** *Recommendation:* in scope: `/C:/` paths, the read-only bit, and hard
  links. Creating a symlink without the privilege replies an error for that file, and nothing
  else fails.

**Maintainer rulings (Task 102), 2026-12-19.** Every recommendation is accepted: R102.1–R102.10
each adopt the recommendation of Q102.1–Q102.10 above, as written. R102.1 amends R133.5: a
withdrawal that matches an admitted, unanswered request from the same pane bypasses the budget
count. R102.3 and R102.4 make the two recorded deviations final (no kitty-1 bypass scheme; writes
confined to HOME), each marked "(differs from kitty)".

**Order.**

- **Phase 0:** 102.1–102.4 run in order on `task-102/consent-and-pacing`; 102.3 and 102.4 may run
  in parallel. Merge before 146.
- **Phase A:** 102.5 (read-only), then 102.6.
- **Phase B:** 102.7 → 102.8 → 102.9.
- **Phase C (send):** 102.10 → 102.11 → 102.12. 102.13 (pure rsync code) may run in parallel
  with Phase C after 102.6. 102.14 needs both.
- **Phase D (receive):** 102.15 → 102.16 → 102.17, after 102.12.
- **Phase E:** 102.18–102.22.

### 102.1 — Consent requests and decision routing (Phase 0, shared with 146)

- **Scope:**
  - `freminal-terminal-emulator/src/terminal_handler/consent_requests.rs` (new).
  - `terminal_handler/mod.rs` (the field and one entry point).
  - `terminal_handler/reset.rs`.
  - `interface.rs` (`await_consent` and `receive_consent_decision` fold into the handler's
    registry, the single authority).
  - `freminal/src/gui/pty.rs:2016` (deliver the receipt instead of discarding it).
  - Tests.
- **What:**
  - `ConsentRequests` allocates `ConsentId`s per emulator. Its
    `request(protocol, session, owner) -> ConsentId` emits `WindowManipulation::RequestConsent`
    through the handler's window commands, and `withdraw(id)` emits `WithdrawConsent`.
  - Each id records a `ConsentOwner::{FileTransfer(SessionKey), KittyClipboard(RequestKey)}`.
  - `TerminalHandler::deliver_consent(id, decision)` routes to the owner and returns
    `ConsentReceipt`. An unknown or withdrawn id is ignored and logged without payload.
  - RIS behaviour of the registry follows Q102.6. Pane close needs nothing, because the emulator
    is dropped.
- **Tests:**
  - Ids are never reused.
  - A decision reaches its owner exactly once.
  - Withdraw, then decide: the decision is ignored.
  - The consumer delivers rather than discards, through `test_support`'s `feed_window_commands`
    and `gui_with_windows`.
  - A request refused by the budget is answered `Denied` to its owner.
- **Done (2026-12-19).** `terminal_handler/consent_requests.rs`: `ConsentRequests` (ids from 1,
  `checked_add`, never reused), `ConsentOwner` over opaque `SessionKey` / `RequestKey`, and
  `ConsentReceipt::{Delivered { owner, decision }, Ignored}`. The handler's `request_consent`,
  `withdraw_consent` and `deliver_consent` replace the emulator's awaited-id set. With no owner
  subsystem yet, routing means the receipt names the owner; 102.8 and 146.12 dispatch from
  `deliver_consent`. RIS and DECSTR keep the registry (Q102.6). The consumer arm and the budget
  refusal share `apply_consent_decision` in `gui/pty.rs`, tested headless and end to end in
  `consent/wire.rs`.

### 102.2 — Withdrawal survives a full budget (133.C4)

- **Scope:** `freminal/src/gui/pty.rs` (`WindowCommandBudget::admit`, `consent_to_refuse`), its
  tests, and 133.C4's entry in this document (mark it done).
- **What:** Q102.1 as ruled.
- **Tests:**
  - With the Report cap full, a withdrawal for an admitted request still removes the prompt (the
    test 133.C4 names).
  - A withdrawal for an id that was never admitted is still counted.
  - A flood of withdrawals cannot exceed the admitted requests.
- **Done (2026-12-19).** `gui/pty.rs`: the PTY consumer keeps `AdmittedConsents` (requests its
  budget admitted, forgotten when the decision arrives or the withdrawal passes), and
  `admit_window_command` lets a withdrawal of one of them through without the cap check. It is
  still counted, so the GUI's `release` stays symmetric; the Report counter can exceed the cap
  by at most the admitted, unanswered requests. Any other withdrawal takes the capped path.
  The cap-full case is tested at admission; that an admitted withdrawal removes the prompt is
  the existing `consent/wire.rs` test (`WindowCommandFeed` asserts admission, so it cannot
  feed through a full cap).
- **Clarification of R102.1 (maintainer, 2026-12-19).** "Bypasses the budget count" means a
  matched withdrawal skips the cap check but is still counted, and the GUI releases it like any
  other command. The Report counter may exceed `MAX_OUTSTANDING_REPORTS` by at most the
  admitted, unanswered requests. Raised as finding R7 of the Phase 0 adversarial review; no
  code change.

### 102.3 — Paced reply stream (Phase 0, shared with 146)

- **Scope:**
  - `terminal_handler/paced_replies.rs` (new).
  - `terminal_handler/pty_writer.rs` (read the free space in `reply_budget`).
  - `interface.rs` (`TerminalEmulator::pump_paced_replies`).
  - `freminal/src/gui/pty.rs` (call the pump after each batch of events and PTY reads, and arm
    the time-driven wake input of `idle_wake_delay` while work remains).
  - `reset.rs`.
  - Tests.
- **What:**
  - `PacedReplies` holds per-owner `PacedSource`s. A source's
    `next_chunk(&mut self, out: &mut String) -> PacedStep::{Emitted, Waiting, Done}` produces one
    framed body at a time.
  - The pump emits through `write_osc_response` only while the bytes in flight stay under
    `PACED_REPLY_IN_FLIGHT_BYTES = 1 MiB`. That is a quarter of `MAX_QUEUED_REPLY_BYTES`, so
    ordinary replies keep room.
  - A paced chunk is never dropped.
  - Order is kept within each owner. Ordinary replies (DA1, CPR) may overtake queued paced
    chunks, which the protocols allow; this is documented in a comment.
- **Tests:**
  - A stalled writer stops emission at the ceiling, and emission resumes when the budget frees.
  - No paced chunk is ever counted in `dropped_replies`.
  - The wake is armed only while work is pending.
  - Two owners interleave fairly.
  - Cancelling an owner drops its pending chunks.
- **Done (2026-12-19).** `terminal_handler/paced_replies.rs`: `PacedReplies` runs up to
  `MAX_PACED_SOURCES` (32) `PacedSource`s, one per `PacedOwner`, round-robin. `write_paced_osc`
  (`pty_writer.rs`) queues a chunk only within `PACED_REPLY_IN_FLIGHT_BYTES` (1 MiB) and
  `PACED_REPLY_IN_FLIGHT_MESSAGES` (256, a quarter of the queue). A chunk that does not fit is
  staged and never counted as dropped. Added on review: one pump queues at most
  `MAX_PACED_BYTES_PER_PUMP` (1 MiB) and then yields, so parsing and input interleave with a long
  stream. The consumer pumps at the top of `post_event` and on the idle arm.
  - **Retry wake:** `idle_wake_delay` takes the paced retry. The delay is 1 ms, doubling to
    100 ms while blocked, zero after a yield, and `None` when idle.
  - **Reset:** RIS and DECSTR keep the sources (Q102.6). `reset()`'s DECAWM line moved into
    `soft_reset_buffer` to stay under `too_many_lines`.
  - **Benchmarks:** new `bench_paced_replies` (`pump_idle` about 1 ns). Gate against `2986488a`,
    alternating three passes each, under 5% on every row:

    | Row                                  | Base (mean) | 102.3 (mean) | Change |
    | ------------------------------------ | ----------- | ------------ | ------ |
    | `flood_pipeline/seq_batch64`         | 4.96 ms     | 5.11 ms      | +3%    |
    | `flood_pipeline/seq_batch1`          | 83.2 µs     | 84.2 µs      | +1.2%  |
    | `parse_osc_heavy/prompts`            | —           | —            | ±1%    |
    | `handle_incoming_data` 4096 / mixed  | —           | —            | ±1%    |

### 102.4 — OSC 5113 and 5522 routing shells (Phase 0, shared with 146)

- **Scope:**
  - `freminal-common/src/buffer_states/osc.rs`: `OscTarget::KittyFileTransfer` and
    `OscTarget::KittyClipboard`.
  - The `AnsiOscType` enum: two raw-body variants, replaced by parsed ones in 102.6 and 146.10.
  - `ansi_components/osc.rs`: `OscLimit::KittyFileTransfer` with
    `MAX_OSC_FILE_TRANSFER_BYTES = 16 KiB` (a 4096-byte chunk is 5464 bytes of base64, plus a
    4096-byte path, plus keys), and `OscLimit::KittyClipboard` with
    `MAX_OSC_KITTY_CLIPBOARD_BYTES = 64 KiB` (Q146.4). Each gets its `max_bytes`, `for_body` and
    `canonical_selector` arms and a dispatch arm.
  - `terminal_handler/osc.rs`: ignore both outputs, with a payload-free debug log.
  - `fuzz/fuzz_targets/string_caps.rs`.
  - Tests.
- **What:** the two numbers no longer reach `warn_unknown_osc`, and a body over its cap is consumed
  without being buffered.
- **Tests:**
  - Each cap at its limit and one past it.
  - Neither number reaches the unknown-OSC path.
  - No body byte reaches any log line (log capture).
- **Done (2026-12-19).** `OscTarget::{KittyFileTransfer, KittyClipboard}` and
  `AnsiOscType::{KittyFileTransferRaw, KittyClipboardRaw}`. Both carry an `OscRawBody` whose
  `Debug` and `Display` show only the length. `OscLimit` caps them at
  `MAX_OSC_FILE_TRANSFER_BYTES` (16 KiB) and `MAX_OSC_KITTY_CLIPBOARD_BYTES` (64 KiB), inside
  the classify-once scheme (`LARGEST_PENDING` stays `Large`). The handler ignores both with a
  length-only `debug!`. Neither number is structural, so both stay redacted in the trace.
  - **Also updated:** the `string_caps` fuzz target (12 kinds) and the `docs/vt` entries (still
    `missing`; the description no longer says warn-logged).
  - **Benchmarks:** gate against 102.3, three alternating passes, within about 1% on every row:
    `parse_osc_heavy`, `parse_plain_text`, `parse_sgr_heavy`, `handle_incoming_data` and
    `flood_pipeline`.
  - **Changelog:** none. Phase 0 changes nothing a user can see; the pull request takes the
    `no-changelog` label.

### Phase 0 cleanup entries (from the spec-conformance review, 2026-12-19)

The maintainer asked for a spec-conformance review before the adversarial review. It compared
kitty's `file-transfer-protocol.rst` and `clipboard.rst` (master and `v0.51.1`, fetched
2026-12-19) against the Phase 0 diff. It found no blocking defect. Each finding is fixed or
listed below.

- **102.C1 — No benchmark covered the reply path.**
  - *Surface:* the orchestrator's hot-path gate for Phase 0.
  - *Impact:* a regression on the query-reply path (DA1, CPR, DSR) was unmeasurable.
  - *Fix:* group `bench_reply_path` in `buffer_benches.rs`, using only API that exists at the
    branch base so before/after can be compared.
  - *Verification:* the final gate table.
  - *Scheduling:* Phase 0.
- **102.C2 — An over-cap 5522 packet vanishes silently (review S7).**
  - *Surface:* `ansi_components/osc.rs` overflow path.
  - *Impact:* the clipboard spec requires a terminal to discard the whole write on bad data
    (`EINVAL`) and never to turn corrupted data into apparently valid data. If a dropped `wdata`
    packet's length is a multiple of 4, the rest of the concatenation still decodes and the write
    completes corrupted. A dropped `type=write` leaves the client waiting for `DONE`. Q146.4's
    statement that an over-size `wdata` "surfaces as the following EINVAL" therefore does not
    hold.
  - *Fix:* the parser emits a body-free oversize output for 5522 and 5113, which the handler
    ignores. 146.12 aborts the write on it, and Task 102 decides per S8.
  - *Verification:* parser and handler tests that an over-cap packet yields exactly one
    oversize output carrying no body byte.
  - *Scheduling:* Phase 0. **Done (2026-12-19):** `AnsiOscType::{KittyFileTransferOversize,
    KittyClipboardOversize}`, emitted once wherever an overflowed 5113/5522 sequence ends (BEL,
    `ESC \`, bare ESC, C1 ST, and a number caught at the terminator). The handler ignores them
    with a body-free `debug!`. Other numbers are unchanged. The cap comment's arithmetic is
    corrected (S16).
- **102.C10 — A 5113/5522 packet cancelled by CAN or SUB is lost silently.**
  - *Surface:* found while doing 102.C2. The parser's cancel path (`AnsiOscParserState::Cancelled`)
    is separate from the overflow path.
  - *Impact:* the same hazard as 102.C2, from a sender that aborts a packet mid-way: the rest of
    a clipboard write can still decode, and a file can still end short.
  - *Fix:* decide with the parsers whether a cancelled 5113/5522 packet emits a body-free
    "packet lost" output (sharing 102.C2's variants or a sibling), and how 146.12 / 102.11 act
    on it.
  - *Verification:* a parser test per cancel byte, in the cap and over it.
  - *Scheduling:* 102.6 (the 5113 parser) and 146.10 (the 5522 parser). Whichever lands first
    adds the parser half for both numbers.
  - *Merge note (2026-12-19):* 102.6 added the parser half for both numbers
    (`AnsiOscType::KittyFileTransferCancelled`, `KittyClipboardCancelled`), and 146.10 added the
    same variants independently with the same names. The duplicate is expected, and whichever
    pull request merges second resolves it. The names are kept as they are.
- **102.C3 — An owner could not reach its running paced source (review S10).**
  - *Surface:* `paced_replies.rs`.
  - *Impact:* 102.15–102.16 and 146.14 must add to a running stream (the next file, an `EIO`,
    the closing `OK`/`DONE`). With only `start` (refusing `OwnerBusy`) and `cancel`, every owner
    would need shared mutable state with its boxed source.
  - *Fix:* typed access to an owner's own source (`PacedSource: Any`, downcast).
  - *Verification:* a test that an owner appends to its running source and the order holds.
  - *Scheduling:* Phase 0. **Done (2026-12-19):** `PacedSource: Any + Send` and
    `TerminalHandler::paced_source_mut::<S>(owner)`. Added work follows a staged chunk, and the
    next pump picks it up.
- **102.C4 — Protocol status replies use the droppable queue (review S13).**
  - *Surface:* the reply design of 102.8, 102.11 and 146.12 (only streamed data is paced).
  - *Impact:* the specs require `PROGRESS` after each data packet, and the client "must wait for
    the canceled response". A send session with `q=0` and a client that is slow to read can pass
    `REPLY_QUEUE_CAPACITY`, after which `OK`/`CANCELED` are dropped and the client hangs.
  - *Fix:* each owner sends every one of its replies through its own paced source (enabled by
    102.C3), never through the droppable path.
  - *Verification:* a test where a stalled reader receives every status once it reads again.
  - *Scheduling:* 102.8 (file transfer) and 146.12 (clipboard) adopt it.
- **102.C5 — Ruling numbers collide with the tie-breaker records (review S15).**
  - *Surface:* 102.5 and 146.1 say "record as R102.1 / R146.1 onward", which collides with the
    maintainer rulings of 2026-12-19 on PR #663.
  - *Fix:* number the tie-breaker records after the rulings (for example R102.11+, R146.10+) and
    update the "per R102" / "per R146" citations.
  - *Verification:* `rg 'R102\.|R146\.'` shows no number used twice.
  - *Scheduling:* when `main` (with PR #663) is merged into this branch, before 102.5 starts.
  - *Resolved* in that merge: the records start at R102.11 and R146.10, and the citations name
    the 102.5 / 146.1 records.
- **102.C6 — Question: an over-cap 5113 packet cannot be attributed to a session (review S8).**
  - *Impact:* the spec bounds `data` chunks at 4096 bytes only in simple mode. It gives no chunk
    size for rsync deltas. A dropped `data` packet leaves a file silently short while `end_data`
    still replies `OK`.
  - *Options:* (1) 102.5 records the kitten's rsync chunk size (a tie-breaker), and 102.11 fails
    every send session with a file open when the oversize output of 102.C2 arrives. (2) The
    oversize output carries a bounded prefix so the `id` can be recovered.
  - *Recommendation:* (1). It is body-free and the cap has 5 KB of slack.
  - *Scheduling:* maintainer ruling before 102.6; implemented in 102.11.
  - *Maintainer ruling (2026-12-19):* option (1). 102.5 records kitten's rsync chunk size, and an
    over-cap 5113 packet fails every send session that has a file open (102.11).
- **102.C7 — Question: a budget refusal reads as the user's `Denied` (review S9).**
  - *Impact:* `refuse_dropped_command` and the GUI's eight-prompts-per-pane cap answer `Denied`,
    so 5113 would send "User refused the transfer" when nobody was asked, and 5522 cannot choose
    `EBUSY`.
  - *Options:* a `ConsentReceipt` variant for "not asked" (no change to R133.4's three decisions)
    or a fourth decision value.
  - *Recommendation:* the receipt variant.
  - *Scheduling:* maintainer ruling. It lands with 102.8 / 146.14, which first map receipts to
    replies.
  - *Maintainer ruling (2026-12-19):* add a separate refusal result, distinct from the user's
    `Denied`. *Done* in Phase 0, because both refusal sites already exist:
    - `ConsentAnswer::{Decided(ConsentDecision), NotAsked(ConsentNotAsked)}` travels on
      `InputEvent::Consent`. `InputEvent` does not grow (56 bytes).
    - `ConsentNotAsked::{ReportBudgetFull, PromptQueueFull}` covers the PTY budget drop and the
      GUI's per-pane queue cap.
    - The receipt gains `NotAsked { owner, reason }`.
    - The user's Cancel still answers `Decided(Denied)`.
    - A prompt dropped because its pane closed answers nothing, as before.
    - 102.8 / 146.14 map `NotAsked` to their protocol replies.
- **102.C8 — Question: replies are framed in 8-bit under S8C1T (review S11).**
  - *Impact:* both specs name the 7-bit `ESC ]` / `ESC \`. 102.8 and 146.12 plan S8C1T framing
    (`freminal-reply-path`) without recording "(differs from kitty)". Framing is also chosen per
    chunk, so an S8C1T change mid-stream changes it part way.
  - *Options:* record the deviation in `KITTY_PROTOCOL_REFERENCE.md`, or force 7-bit for
    5113/5522.
  - *Recommendation:* keep S8C1T framing (the repository rule) and record the deviation.
  - *Scheduling:* maintainer ruling; recorded in 102.20 / 146.19.
  - *Maintainer ruling (2026-12-19):* keep S8C1T framing and record it as a deliberate
    difference from kitty (102.20 / 146.19).
- **102.C9 — Question: a paced stream starts after a following DA1 (review S14).**
  - *Impact:* a source started while a read is processed is first pumped at the end of the
    batch, so a DA1 later in the same read is answered first. Neither spec requires the order,
    and consent makes most first replies asynchronous. The no-prompt paths are the 5522 MIME
    list `.` and a 5113 bypass.
  - *Recommendation:* the opening status of a no-prompt path goes through the owner's source and
    the handler pumps once right after starting a source, so it precedes a later DA1.
  - *Scheduling:* maintainer ruling; implemented in 146.14 and 102.9.
  - *Maintainer ruling (2026-12-19):* deferred to 102.9 / 146.14, as recommended.
- **102.C11 — Adversarial review of Phase 0 (2026-12-19).** No blocking findings. All fixed
  except R7, which the maintainer accepted as implemented.
  - **R1:** the paced retry has its own select arm (`paced_deadline_for`, `run_paced_retry`), so
    a retry no longer runs scrollback compaction. `idle_wake_delay` is back to its pre-102.3
    form.
  - **R2:** `PumpTrigger::{Activity, Timer}`. Only a timer-driven blocked pump backs off.
  - **R3:** `forward_window_command` and `run_paced_retry` are extracted and tested, so reverting
    either call site fails a test.
  - **R4:** `MAX_PENDING_CONSENTS` (32). `request` returns
    `Err(ConsentRefused::{TooManyPending, IdsExhausted})`.
  - **R5:** the docs now say the paced ceilings are judged against the whole queue.
  - **R6:** `MAX_PACED_CHUNKS_PER_PUMP` (256). A pump reaching the message ceiling now yields
    first, and the next pump blocks.
  - **R7:** see the R102.1 clarification under 102.2.
  - **R8:** `ConsentOwner` and `PacedOwner` are merged into `ProtocolOwner`
    (`terminal_handler/protocol_owner.rs`, with `SessionKey` and `RequestKey`).
  - **R9:** ten `string_caps` seeds for 5113 and 5522.
  - **R10:** tests that only restated constants became `const` assertions.
- **Phase 0 benchmark gate (2026-12-19).** `buffer_benches`, branch base `47e012cf` against
  `29be5576`. The base binary was built from a `git archive` export with `bench_reply_path`
  added; each run used a fresh `CRITERION_HOME`, with base and head interleaved and
  `/proc/loadavg` logged. Values are medians of three passes. Rows marked † are quiet passes
  4–5 of a five-pass re-run, because another lane's load spiked during the run.
  - Everything not in the table is within ±3%: `build_snapshot` (all IDs), `parse_cup_writes`,
    `parse_bursty`†, `reply_path/text_only`† and `sustained_output_at_capacity`.
  - `parse_sgr_heavy` is 18% faster (the same layout effect).
  - `bench_paced_replies/pump_idle`, the pump's cost on a pane with no stream, is 0.8 ns.

  | Row (ordinary path)                       | Base     | Head     | Change |
  | ----------------------------------------- | -------- | -------- | ------ |
  | `parse_plain_text/parser_push` †          | 16.83 µs | 17.18 µs | +2.1%  |
  | `parse_plain_text/parser_push_cjk` †      | 17.31 µs | 17.64 µs | +1.9%  |
  | `parse_plain_text/emoji_zwj_flags` †      | 18.93 µs | 19.79 µs | +4.5%  |
  | `parse_osc_heavy/hyperlinks`              | 1.319 ms | 1.305 ms | -1.0%  |
  | `parse_osc_heavy/prompts`                 | 906.9 µs | 882.3 µs | -2.7%  |
  | `parse_cursor_back/default_modes` †       | 1.053 ms | 1.116 ms | +5.9%  |
  | `handle_incoming_data_4096`               | 58.11 µs | 56.83 µs | -2.2%  |
  | `handle_incoming_data_cjk`                | 116.3 µs | 119.0 µs | +2.3%  |
  | `flood_pipeline/seq_batch1`               | 80.47 µs | 83.47 µs | +3.7%  |
  | `flood_pipeline/seq_batch64`              | 4.771 ms | 4.894 ms | +2.6%  |
  | `reply_path/queries_mixed_4096` †         | 67.54 µs | 68.68 µs | +1.7%  |

  - **The one row over 5% (`parse_cursor_back/default_modes`, +5.9%) is code layout, not new
    work.** Phase 0 changes no parser, CSI or buffer source; the only `ansi.rs` change is a test
    literal. `perf stat -e instructions:u` (deterministic to ±1k) puts one test-mode iteration
    at 20.91 M instructions at base and 21.50 M at head (+2.8%). `perf diff` shows why: at the
    base `recycle_csi_buffers` and `dispatch_csi` are inlined into `ansiparser_inner_csi`,
    while at head both are out-of-line symbols (`ansiparser_inner_csi` -1.62%,
    `recycle_csi_buffers` +1.31%, `dispatch_csi` +0.72%). The crate's codegen-unit layout
    shifted as it grew. Below the 15% stop; reported to the maintainer. Superseded by 102.C12:
    the orchestrator's pinned re-check put it at +17–21%, and the outlining is now reverted.
- **102.C12 — Restore inlining on the CSI dispatch path (2026-12-19).**
  - *Cause:* Phase 0's new modules re-partitioned the crate's codegen units. `dispatch_csi`, its
    five routing helpers (`plain`, `question`, `greater`, `dollar`, `question_dollar`) and
    `recycle_csi_buffers` became out-of-line calls, and the `format_raw_csi` closure gained a
    vtable shim. A build with one codegen unit inlines them again, which confirms the cause.
  - *Fix:* `#[inline]` on those seven functions, so they stay inlinable however the crate is
    split. No parser source changed otherwise. `ansiparser_inner_csi` is 2377 bytes (base 2384)
    and `push_to_limit` is 11105 bytes (base 11105). No CSI, parser or `handle_data` symbol now
    exists in only one of the two binaries. The OSC parser symbols are larger, from Phase 0's
    OSC additions; their benches are flat.
  - *Measurement caveat:* these parser rows are bimodal per process. The same binary runs
    `default_modes` at about 0.95 ms or about 1.09 ms depending on address layout (ASLR, and the
    stack offset set by the arguments), so min-of-N compares whichever side drew the fast mode.
    With ASLR off and identical arguments, results repeat within 0.5%:

    | Row (ASLR off, core 10)      | Base     | Before fix | Fixed    |
    | ---------------------------- | -------- | ---------- | -------- |
    | `default_modes_80x24`        | 1.087 ms | 1.116 ms   | 1.080 ms |
    | `parse_sgr_heavy`            | 53.2 µs  | 43.3 µs    | 43.1 µs  |
    | `handle_incoming_data_cjk`   | 116.2 µs | 118.3 µs   | 118.0 µs |

    In another ASLR-off run, with a longer filter argument, `default_modes` came out 12.6% faster
    than base and `parse_sgr_heavy` 6.5% slower. Every other parser, flood and snapshot row was
    within ±5% of base. The `parse_sgr_heavy` "18% faster" in the gate above is the same layout
    effect, not a gain.
- **Final Phase 0 gate (2026-12-19).** `buffer_benches`, base `47e012cf` against `833571db`.
  Runs are pinned to core 10 with ASLR off, use identical arguments, and alternate three passes;
  each starts only once PSI `some avg10` is under 2. The figures are medians of the three passes.
  - Every row is within ±5% of base: all `parse_plain_text`, `parse_osc_heavy`,
    `parse_cup_writes`, `parse_bursty`, `parse_cursor_back/default_modes`,
    `handle_incoming_data`, `flood_pipeline`, `reply_path`, `sustained_output_at_capacity` and
    `build_snapshot` IDs.
  - The largest are `handle_incoming_data_combining` (+4.4%) and `handle_incoming_data_cjk`
    (+4.3%). `build_snapshot_80x24_partial_dirty` is
    +6.3% by minimum but +2.3% by median; one fast base run sets the minimum.
  - `parse_cursor_back/reverse_wrap` (−17%) and `parse_sgr_heavy` (−13%) are faster here, by the
    layout effect described under 102.C12.
  - `paced_replies/pump_idle` is 1.2 ns.
- **102.C13 — Review of 102.C12 and 102.C7 (2026-12-19).** No blocking findings.
  - R1: the per-pane cap doc said "denied". Fixed.
  - R2: a test message said "denied". Fixed.
  - R3: `forward_window_command` is now `#[must_use]`, and its doc names when it returns `None`.
  - R4: the `apply_consent_answer` doc now names the not-asked outcome.
  - R5: a compile-time assertion keeps `InputEvent` at 56 bytes or less.
  - R6: the C12 commit also carried plan bookkeeping. It cannot be split without rewriting
    history, so future ruling records go in `docs:` commits.
- **102.C14 — PR #665 review fixes (2026-12-19).** All five review findings held, and all are
  fixed.
  - `drain_64_chunks` now builds a fresh handler and channel per run. Before, the runs shared
    one queue, and from about the fourth run the timed pump was stalled behind the paced
    ceiling.
  - `reply_path` now drops its fixture outside the timed region.
  - `note_outcome` takes `PumpQueued::{AnyChunk, NoChunk}`, and the bench helper takes
    `ReplyPayload::{QueriesMixed, TextOnly}`, instead of bool parameters.
  - The `apply_consent_answer` doc now states that the registry only clears the request and
    returns a receipt that nothing consumes yet.
  - The paced-retry test now retries with the queue still full and asserts the backoff. It fails
    if the retry pumps as `Activity`.
  - *New bench figures* (core 10, ASLR off, three interleaved passes, medians):
    - `drain_64_chunks` fell from about 12.3 µs to 8.4 µs, now that the stalled pumps are gone.
    - `reply_path` reads higher, because each batch's fixtures now stay alive until the batch
      ends. Against a base built with the same bench code, `queries_mixed_4096` is 71.4 µs
      against 72.5 µs (−1.5%) and `text_only_4096` is 60.0 µs against 62.1 µs (−3.4%).
- **S12 (fixed):** CB4 in Task 133's list is master-only text and is now labelled "(master)".
- **S16:** the 16 KiB cap comment counted the path as 4096 raw bytes; on the wire it is base64
  (5464 bytes), and the cap still holds. Fixed with 102.C2.

### 102.5 — Tie-breaker lookup (read-only)

- **Scope:** no code. The spec, plus kitty's and the kitten's observable behaviour (clean room).
- **What:** record as R102.11 onward (numbered after the maintainer rulings R102.1–R102.10):
  - Whether the kitten accepts padded base64 in replies.
  - The exact status strings for each error.
  - The reply, if any, for: an unknown action; a missing required key; a chunk over 4096 bytes; a
    relative path that does not start with `~/`; a `..` component; an invalid `safe_string`; a
    duplicate `fid`; `finish` with files unfinished; a `receive` whose file count differs from
    `size`.
  - What `tt=rsync` does when the destination is missing (`STARTED` without `tt`?).
  - zlib combined with rsync.
  - Whether `q=2` suppresses the `CANCELED` acknowledgement.
  - How often `PROGRESS` is sent.
  - The order in which metadata is applied, and the permissions of created directories.
  - A hard link to an untransmitted `fid`, and an absolute symlink target.
  - What the 10-session cap and idle expiry reply.
  - kitty's RIS behaviour (the stub says sessions survive).
  - Re-check the stub's rsync wire details (FD3–FD6) against the kitten's observable behaviour.
- **Stop:** if an answer contradicts the Design or an accepted recommendation.
- **Done (2026-12-19).** Spec at `master` and `v0.51.1` fetched and compared: identical. kitty's
  `file_transmission.py`, the kitten (`kittens/transfer/`) and `tools/rsync/` were read for
  observable behaviour only (clean room). No answer contradicts the Design or a ruling. Records
  (where spec and kitty differ, the record says which freminal follows):
  - **R102.11 — base64.** kitty's terminal emits unpadded and decodes leniently. The kitten
    decodes every field with `RawStdEncoding` and aborts on padding. freminal emits unpadded and
    accepts both.
  - **R102.12 — Never emit a key the kitten does not know.** The kitten aborts on an unknown
    key, although the spec says unknown keys are ignored. Replies carry only `ac`, `id`, `fid`,
    `st`, `sz`, `tt`, `n` and `d`.
  - **R102.13 — Status strings.** `CODE` or `CODE:text`, no space after the colon. The kitten
    matches `OK`, `STARTED`, `PROGRESS` and `CANCELED` exactly and treats anything else as an
    error to display. kitty's error texts embed local paths and OS messages; freminal's use
    fixed texts with no path or OS text (`freminal-trust-boundary`) (differs from kitty). The
    refusal is exactly `EPERM:User refused the transfer`. kitty never sends `EIO`; freminal uses
    `EIO` for read and write failures, as the spec's examples do.
  - **R102.14 — Malformed commands.** kitty replies nothing to an unknown action, a bad enum or
    integer, a missing `id`, or a command for an unknown id; freminal does the same. An invalid
    `safe_string` value is treated as absent (kitty strips the bad characters) (differs from
    kitty). The spec's encoded example has spaces around `;`, which "should be ignored", so
    ASCII spaces around a key or value are trimmed.
  - **R102.15 — Chunk over 4096 bytes.** kitty does not check. The kitten never sends more than
    4096 raw bytes per `d=` in any mode (plain, zlib, rsync delta, signature), so freminal
    enforces FS6: an over-size or undecodable `d` fails that file with `EINVAL` (differs from
    kitty). 102.C6's ruling stands: 4096 raw bytes is about 5.5 KiB of base64, inside the 16 KiB
    packet cap.
  - **R102.16 — Paths.** kitty accepts a relative path that does not start with `~/` and
    resolves it against HOME; freminal does the same (the spec's "relative to the HOME
    directory"), then applies R102.4's confinement after resolving `..` lexically. kitty
    accepts `..`, NUL and over-long paths and lets the OS fail; freminal refuses NUL and
    enforces FM1's 255/4096-byte limits (`EINVAL`).
  - **R102.17 — Duplicate `fid`** in a send session: `EINVAL` for that `fid`, the first entry
    kept.
  - **R102.18 — `finish`.** kitty replies nothing on success, in either direction, and the
    kitten quits without waiting. A commit error replies a session-level error (no `fid`),
    subject to `q`. Files still unfinished at `finish` are not committed: their temporary files
    are deleted (kitty leaves partial files in place) (differs from kitty).
  - **R102.19 — `receive` count.** Fewer `file` commands than `sz` wait until idle expiry. More
    before `OK` reply `EINVAL` and drop the session (FR1). `sz` of 0 or unspecified replies
    `ENOENT:No files found`.
  - **R102.20 — Cancel before `OK`.** kitty drops a pending session silently. The spec says a
    cancel at any time replies `CANCELED`, and the client must wait for it, so freminal replies
    `CANCELED` (subject to `q`) and withdraws the prompt (differs from kitty).
  - **R102.21 — Quiet.** kitty: `q>=1` suppresses `OK`, `STARTED`, `PROGRESS` and `CANCELED`;
    `q=2` also suppresses errors. kitty never suppresses a directory's `OK`, the listing's final
    `OK` with `n=` HOME, or `ENOENT:No files found`. freminal follows the spec for the directory
    `OK` (an acknowledgement, suppressed at `q>=1`) and for errors (suppressed at `q=2`), and
    follows kitty for the listing's `ac=file` entries and its final `OK`: they are the data of a
    receive session and are never suppressed.
  - **R102.22 — rsync, send direction.** `STARTED` carries `tt=rsync` only when the destination
    exists, is a regular file with `nlink == 1`, is not a symlink, and acknowledgements are on
    (`q=0`); otherwise `STARTED` omits `tt` and the kitten falls back to plain data. kitty
    applies the delta to a temporary file beside the destination and renames it, as the Design
    does.
  - **R102.23 — zlib with rsync.** Allowed together. Only the delta is compressed, as one zlib
    stream across all of its packets; signatures are never compressed, in either direction.
    kitty puts no cap on inflated output; freminal inflates in bounded steps.
  - **R102.24 — `PROGRESS`.** kitty sends it for each data packet that advances the bytes
    written. The spec says after each data packet, so freminal sends it for every `data`
    packet, with `sz` the cumulative bytes written; `end_data` gets `OK` instead.
  - **R102.25 — Metadata.** kitty applies permissions, then mtime (as both atime and mtime),
    each only when given. Directories are created with the default mode (umask applies), and
    their metadata is applied at `finish`, deepest first, errors ignored. Links get metadata
    without following. When `prm` is omitted, freminal keeps the replaced file's permission bits,
    or leaves a new file at the temporary file's `0600` (kitty's rsync path gives `0600`; its
    plain path is undefined) (differs from kitty).
  - **R102.26 — Links.** The kitten sends a hard link's data as `fid:<id>`, while the spec shows
    the bare id; freminal accepts both. A hard link to an untransmitted `fid` fails that file
    with `EINVAL`. `fid:` makes a relative symlink, `fid_abs:` an absolute one to that file's
    destination, and `path:` the literal target, which kitty does not check; freminal creates it
    as given (FL3: a target that cannot be represented locally is not created, `EINVAL`). Any
    other prefix is `EINVAL`. Links get `STARTED`, and `OK` with `sz` on `end_data`.
  - **R102.27 — Session caps and expiry.** 10 per direction, per window; 10 minutes idle. Neither
    replies: an over-cap session is ignored, an expired one dropped. kitty checks expiry lazily
    (on the next command or a timer).
  - **R102.28 — RIS.** kitty's reset never touches transfers (confirms R102.6).
  - **R102.29 — rsync wire.** Confirms FD3–FD6, all little-endian, with these refinements:
    - The header's four type fields must be 0; `block_size` 0 or over 1 MiB is rejected.
    - The strong hash is the XXH3-64 digest as a little-endian `u64`.
    - The `Hash` op is `u16` length 16, then the XXH3-128 digest in its canonical big-endian
      form (high 64 bits first), over the whole output; it is the last op, and a missing one is
      an error.
    - `BlockRange` carries the start index and `N` additional blocks (N+1 copied).
    - Weak hash: `a` is the byte sum, `b` the sum of `(len - i) * byte[i]`, both mod 65536,
      weak = `a + 65536 * b`; a short final block is hashed over its own length.
    - Block size: `round(sqrt(size))`, 6144 when the size is 0. A reader accepts any size from
      1 to 1 MiB.
  - **R102.30 — Receive-direction data.** The client requests data with `ac=file`, its own new
    `fid`, and `n` = an absolute path from the listing, plus `tt=rsync` / `zip=zlib`. A
    signature arrives as `data` packets and a bare `end_data`. The terminal sends one file at a
    time, in request order, as `data` packets of at most 4096 bytes, the last as `end_data` with
    the final chunk; an empty file is a bare `end_data`; a symlink's data is its target text in
    one `end_data`.
  - **R102.31 — Replies to `file` (send).** A directory gets `OK`; a regular file, symlink or
    hard link gets `STARTED`. kitty adds `n=` (the local absolute path) and `sz=` (the existing
    size) to both; the kitten does not need them, and freminal omits them so no local path
    leaks (differs from kitty).
  - **R102.32 — Listing.** Each entry carries `fid` (the client's), `st` (a counter from 0, as a
    string), `pr`, `n` (absolute), `sz`, `mod`, `prm`, and `ft` except for regular files, plus
    `d` = the target's `st` for a link whose target is listed. A failing spec replies an error
    per client `fid` before the entries; freminal uses one uniform `ENOENT:Does not exist` for
    every listing failure (kitty varies the code) (differs from kitty). The final `OK` has no
    `fid` and `n` = HOME.
  - **R102.33 — Bypass.** The `sha256:` scheme hashes `id;password`; kitty also accepts
    `kitty-1:`, and the stock kitten sends only `kitty-1` (when `KITTY_PUBLIC_KEY` is set). A
    `sha256:` value that does not match is refused without a prompt
    (`EPERM:User refused the transfer`), as kitty does. Any other prefix, or none, prompts.
  - **R102.34 — Refusals with nobody asked.** Policy `off` replies `EPERM:File transfer is
    disabled`. A consent request the budget refused (`NotAsked`, 102.C7) replies
    `EBUSY:Too many pending requests`. Neither says the user refused.

### 102.6 — Wire types, parser and reply serializer

- **Scope:**
  - `freminal-common/src/buffer_states/file_transfer.rs` (new): `FtAction`, `FtCompression`,
    `FtFileType`, `FtTransmission`, `SafeString` (validated `[0-9a-zA-Z_:./@-]`, capped at
    `MAX_FT_SAFE_STRING_BYTES = 256`), `FtCommand`, and `FtReply` with its serializer.
  - `ansi_components/osc_file_transfer.rs` (new).
  - The 102.4 `AnsiOscType` variant, which now carries `FtCommand`.
  - A new fuzz target `fuzz/fuzz_targets/file_transfer_wire.rs`, with its seeds and its
    `fuzz/Cargo.toml` entry.
  - Tests.
- **What:**
  - Tokenise with `KeyValueSeparator::Semicolon` (`MAX_FT_KEYS = 32`). Keys outside
    `[a-zA-Z0-9_]` are skipped, and unknown keys are ignored (FE1).
  - Integers are `Option<i64>`, and `-1` is `None` (FM4).
  - `base64_string` values accept padded or unpadded input, and must be UTF-8.
  - `n` follows FM1's limits.
  - `d` decodes to at most 4096 bytes (FS6).
  - `FtReply` serialises with `encode_unpadded`, per the 102.5 records on padding.
  - Errors follow R102.
- **Tests:**
  - The spec's example `ac=send;id=test;n=c29tZWZpbGU=;sz=3;d=AQID`.
  - Every key and value type.
  - Every cap at its limit and one past it.
  - Unknown and invalid keys.
  - A round trip of every `FtReply` shape.
  - The fuzz target runs in `fuzz-replay`.
- **Done (2026-12-19).** `buffer_states/file_transfer.rs` holds the caps (`MAX_FT_*`), the
  enums, `SafeString`, `FtName` / `FtData` (each with an `Invalid` arm so the handler can answer
  `EINVAL`), `FtSecret` (redacting `Debug`, `expose()` only), `FtQuiet::allows(FtReplyClass)`
  (R102.21), `FtError` with the fixed texts of R102.13 and R102.34, and `FtReply` (`Status`,
  `ListingEntry`, `ListingDone`, `Data`) serialised unpadded with only the R102.12 keys.
  `osc_file_transfer.rs` parses the body: spaces trimmed, empty values skipped, last duplicate
  wins, a bad `ac`/`zip`/`ft`/`tt` makes it `KittyFileTransferMalformed`. `parse_file_transfer`
  is `pub` because the fuzz crate calls it. 102.C10's parser half is done for both numbers:
  `KittyFileTransferCancelled` and `KittyClipboardCancelled` are emitted once for a CAN/SUB-cut
  packet, in the cap or over it. New fuzz target `file_transfer_wire` (12 seeds); its
  `nightly-plan.txt` entry is 102.19's. Callgrind against `a16fc390`: `osc` +0.03% Ir, every
  other ordinary path identical.

### 102.7 — Configuration and capability wiring

- **Scope:**
  - The full `freminal-config-options` checklist: `freminal-common/src/config.rs`
    (`SecurityConfig` keys per Q102.2 and Q102.3, the `ConfigPartial` section override, which is
    whole-section, verified by a test), `config_example.toml`, `freminal/src/gui/settings.rs`,
    `nix/home-manager-module.nix` and `nix/nixos-module.nix` if they enumerate `[security]`, and
    the doc comments exported by `site-data`.
  - `freminal-common/src/host_capabilities.rs` (`FileTransferPolicy`).
  - `freminal/src/gui/host_capabilities.rs`.
  - A new `InputEvent::FileTransferBypassChange` (`io/mod.rs`, `gui/pty.rs`) carrying the
    password, with a redacting `Debug`.
  - Tests.
- **What:** the options reach the PTY thread at spawn and on every config change, through the
  existing broadcast paths (`send_host_capabilities`, `broadcast_config_host_capabilities`).
- **Tests:**
  - Each key round-trips through TOML and `apply_partial`.
  - A config change reaches a running pane.
  - The password never appears in `Debug` output or in any log line.
  - `cargo xtask site-data` still generates.
- **Done (2026-12-19).** `[security] kitty_file_transfer` (`KittyFileTransferPolicy`, `off` /
  `ask`) and `kitty_file_transfer_password` (`FileTransferPassword`, redacted `Debug`, an empty
  string loads as unset), with the guard test, `config_example.toml`, a Settings selector and a
  masked field, and the home-manager options (`nixos-module.nix` has no `[security]` keys).
  `HostCapabilities::file_transfer` (`FileTransferPolicy::{Refused, Ask}`) carries the policy.
  The password reaches the PTY thread at spawn (`PtyTabInitialState`) and on every config apply
  (`InputEvent::FileTransferBypassChange`, sent from `broadcast_config_host_capabilities`, which
  serves both Apply and reload). The handler keeps it through RIS and DECSTR; `reset()`'s
  saved-cursor lines moved into `clear_saved_cursors` to stay under `too_many_lines`. Callgrind:
  every ordinary path within ±0.3% Ir of base.

### 102.8 — Session lifecycle, consent, cancel and quiet

- **Scope:** `terminal_handler/file_transfer/mod.rs` and `session.rs` (new), the dispatch arm in
  `terminal_handler/osc.rs`, `reset.rs` (Q102.6), and tests in
  `freminal-terminal-emulator/tests/file_transfer.rs`.
- **What:**
  - Starting a session in either direction, gated by policy.
  - FK2: ignore commands without an `id`, and cap sessions per direction.
  - FK3.
  - FS2.
  - FR1: buffer the `size` file commands, capped by Q102.5.
  - FS1 and FR2 through 102.1: `OK`, or `EPERM:User refused the transfer`.
  - FC1: `CANCELED`, with the prompt withdrawn.
  - FQ1 applied in one place, the reply writer.
  - Data, signature and listing work is stubbed for later subtasks.
- **Tests:**
  - Each path, with `q` set to 0, 1 and 2.
  - Commands before `OK` drop a send session and fail a receive session.
  - A cancel while the prompt is up withdraws it.
  - A denial replies `EPERM`.
  - The cap and duplicate rules.
  - Replies are byte-exact, framed for S8C1T, and unpadded.
- **Done (2026-12-19).** `terminal_handler/file_transfer/{mod.rs, session.rs}`: `FileTransfers`
  (sessions keyed by wire `id`, `SessionKey`s never reused, `MAX_FT_SESSIONS_PER_DIRECTION` 10,
  `MAX_FT_RECEIVE_SPECS` 1024), the `Session` state machine (`CollectingSpecs`,
  `AwaitingConsent`, `Accepted`) and `SessionReplies`, the paced source that carries every reply
  (102.C4). `FtCtx::reply` is FQ1's one place. Consent uses `SessionChoice::NotOffered` (no
  allow-list: every session is approved); `deliver_consent` routes the receipt to the session.
  `NotAsked` and a refused request answer `EBUSY` (102.C7, R102.34). A refusal that starts no
  session (policy `off`, `sz` 0 or over the cap) goes out on a one-shot closed source. `q` is the
  starting command's. 28 integration tests in `tests/file_transfer.rs`, including a stalled
  reader receiving every status. Callgrind: `default_modes` +1.03% Ir, all of it inside
  `ansiparser_inner_csi`, which this subtask does not touch (codegen layout, as in 102.C12);
  every other ordinary path within ±0.3%. Found: 102.C15.

### 102.9 — Bypass and expiry

- **Scope:** `terminal_handler/file_transfer/bypass.rs` (new), `session.rs`, and
  `freminal-terminal-emulator/Cargo.toml` (`sha2` and `subtle`, workspace-pinned per
  `rust-best-practices`), plus tests.
- **What:**
  - FB1, FX5 and FX6, per Q102.3: `pw` decodes to `sha256:<hex>`, compared in constant time with
    SHA-256(`id;password`). A match skips the prompt.
  - No configured password means no bypass.
  - Any other scheme prefix is treated as no bypass and prompts.
  - FK1: a session idle for 10 minutes expires (`FT_IDLE_EXPIRY`). Expiry is checked on every
    command and on the pump wake. It withdraws any prompt and deletes temporary files.
- **Tests:**
  - The spec's worked example (`mysession` / `mypassword`).
  - A wrong password, a missing password, and a password configured while the policy is `off`.
  - The comparison is constant-time: it goes through `subtle`, asserted by type.
  - Expiry with a test-controlled `Instant`, injected through a session constructor.
- **Done (2026-12-19).** `file_transfer/bypass.rs`: `check_bypass` hashes `id;password` with
  `sha2` and compares lowercase hex through `subtle` (`ct_eq`); `Matched` skips the prompt,
  `Mismatched` is refused (R102.33), another scheme or no password prompts. `subtle = "2.6.1"`
  joins the workspace. `FT_IDLE_EXPIRY` (10 min): every command expires idle sessions first and
  touches its own, and the pump expires them too; expiry is silent and withdraws the prompt.
  There is no timer of its own, so an idle pane with no stream expires on its next command or
  pump, as kitty checks lazily (R102.27). 102.C9: the entry point pumps once after a command
  that queued a reply, so `OK` or a refusal precedes a later DA1 in the same read. 102.C15 is
  done: a capability change to `Refused` ends every session with `EPERM:File transfer is
  disabled`. `TerminalEmulator::pump_paced_replies` now forwards the window commands a pump
  queued (a withdrawal), and the paced-retry arm publishes them, so a stale prompt does not wait
  for the next PTY read.
  - **Hot path.** The first build put the session check before the idle return and cost the idle
    pump +26% Ir; the emulator-level drain cost it +263%. Both pumps are now an `#[inline]`
    length check with the work out of line (`pump_running_sources`,
    `pump_paced_replies_busy`), which every live session's running source makes sound. Against
    `a16fc390`: handler `pump_idle` 6 Ir per call (base 19), emulator `pump_idle_emu` 8 Ir (base
    19). The other ordinary paths are within ±0.2%, except `default_modes`, which moves between
    +0% and +1.03% from build to build, all in `ansiparser_inner_csi` (codegen layout).

### 102.10 — Destinations and safe writes

- **Scope:**
  - `terminal_handler/file_transfer/fs_write.rs` (new).
  - A new shared `terminal_handler/host_fs.rs`, which receives `is_refused_kitty_path`,
    `open_regular_kitty_file`, `require_regular_file` and `FileIdentity`, moved out of
    `graphics_kitty.rs` unchanged (`freminal-module-cohesion`; graphics keeps calling them).
  - Tests.
- **What:**
  - Path mapping per FM1: `~/` to HOME; Windows `/C:/` through `classify_windows_path`, refusing
    UNC and device paths.
  - Confinement per Q102.4.
  - FX1, FX2 and FX4: directories are created without following symlinks.
  - Errors are spec codes (`EPERM`, `ENOENT`, `EISDIR`, `EIO`) with no OS message text, so
    nothing leaks.
- **Tests:**
  - Each mapping.
  - Each refusal, including `..` escapes, a symlinked final component, and a multi-link
    destination.
  - The temporary file sits beside the destination, and the rename is atomic.
  - On Windows, path classification, checked with `check-windows`.
- **Done (2026-12-19).** `terminal_handler/host_fs.rs` holds the four helpers, moved unchanged,
  with its own `HostFileError` that graphics converts (`From`), so graphics behaviour and logs
  are unchanged. `file_transfer/fs_write.rs`: `DestinationRoot` (HOME as given and canonical),
  `resolve_destination` (`~/`, HOME-relative names per R102.16, `/C:/` on Windows through
  `classify_windows_path`, lexical `..`, confinement strictly inside HOME, the forbidden
  prefixes; on Windows also `:` in a component and DOS device names), `prepare_parent` /
  `ensure_directory` (one `create_dir` per missing component, every existing directory
  canonicalised and confined before anything is created below it, the session-symlink check
  for FX7), and `StagedFile` (`.freminal-ft-` temp beside the destination, `0600`) /
  `StagedPath` (no open fd after `finish_data`; `commit` is an atomic rename that replaces a
  symlink or hard link at the destination rather than writing through it, which is how FX2
  holds; dropping either deletes the temp). Errors are `FtError` codes; logs carry the
  `ErrorKind` only.
  - **R102.35 — Pre-existing symlinked directories inside HOME.** A directory on the way that is a
    symlink made before the session is followed when its canonical target stays inside HOME,
    and refused otherwise (kitty follows any). A local process running as the user could swap a
    directory for a symlink between the check and the `create_dir`; such a process can already
    write anywhere the user can, so this is outside the remote threat the confinement answers.
    *Amended (2026-12-20, 102.C52):* the same holds for every check-then-use step of the
    protocol, not only `create_dir`: staging and the commit rename by path, directory metadata,
    the receive walk (children rebuilt from the walked path) and data reads, and the identity
    check off Unix, where no identity is available. Each needs a local process running as the
    user to swap a path component between the check and the use; the remote client cannot do
    that, and such a process already has the user's access. freminal does not use
    descriptor-relative operations for this; it compares identities where it already records
    them.
  - The module carries `expect(dead_code, reason = "TODO(102.11) ...")` until 102.11 wires it in;
    102.11 removes it.

### 102.11 — Send direction: files, directories, compression

- **Scope:** `terminal_handler/file_transfer/send.rs` (new), `fs_write.rs`, and tests.
- **What:**
  - FS4–FS8.
  - FZ1 inbound: `flate2` streaming inflate, in bounded steps per chunk.
  - Overwrite per Q102.8.
- **Tests:**
  - `STARTED` and `OK` per file type.
  - Data before `STARTED` is discarded.
  - `PROGRESS` and `OK` sizes.
  - A write error ignores the rest of that file.
  - A zlib file, and a zlib bomb inflated in bounded steps without unbounded memory.
  - Overwriting an existing file.
- **Done (2026-12-19).** `file_transfer/send.rs`: an accepted send session is
  `SessionState::Sending(SendTransfer)`. Each `file` command is resolved and confined, and its
  parent is prepared. A directory is created and acknowledged `OK`. A regular file, symlink or
  hard link replies `STARTED`. Data for an unknown or failed fid is dropped. Every data packet
  replies `PROGRESS` with the cumulative size, and `end_data` replies `OK` with the total. zlib
  is inflated in fixed 64 KiB steps (`FT_INFLATE_STEP`); a stream that has not ended at
  `end_data`, or trailing bytes, is `EINVAL`. `finish` renames the finished files in the order
  their `file` commands arrived, so a later file to the same destination wins; staged but
  unfinished files are dropped. The 10,000-file cap is enforced. 102.C6 and 102.C10 (handler half)
  are done: an oversized packet fails every open file with `EINVAL:Packet too large`, a cut
  packet with `EINVAL:Packet lost`. Receive sessions are unaffected. Link targets are only
  collected here; creating them is 102.12. Tests inject HOME through `set_file_transfer_home`
  (test-utils).
  - **R102.36 — Staging is lazy, and at most 16 files are open at once.** The temporary file is
    created on a file's first data packet, not at `STARTED`. The kitten announces every file
    before sending any data, so holding a descriptor from `STARTED` would let a 10,000-file
    transfer exhaust the descriptors the GUI process shares. A session may hold
    `MAX_FT_OPEN_STAGED_PER_SESSION = 16` staged files open at once; a data packet that would
    open a 17th fails that file with `EINVAL:Too many files`. This differs from kitty, which has
    no such cap; the kitten sends one file's data at a time, so it never reaches it.
  - **R102.37 — Setuid and setgid are never set (maintainer ruling, 2026-12-19) (differs from
    kitty).** Of a received mode only the read, write and execute bits and sticky (`0o1777`) are
    applied, to files and directories alike; setuid and setgid are dropped. The same mask applies
    when an omitted mode copies the mode of the file being replaced, so replacing a setuid file
    does not make the new content setuid. A file from a remote host made setuid to the local user
    would let anyone who can reach it run it as that user. kitty applies the low twelve bits, and
    the spec asks for setuid and setgid as best effort.
  - Callgrind against `a16fc390`: every ordinary path is within ±0.02%, except `reply` (−0.02%).
    `pump_idle` and `pump_idle_emu` are unchanged from 102.9.

### 102.12 — Send direction: commit, links and metadata

- **Scope:** `send.rs`, `fs_write.rs`, and tests.
- **What:**
  - FS9, in this order: temporary files renamed into place, then hard links (FL1), then symlinks
    (FL2, FL3), then metadata.
  - FM2–FM4 are applied through handles: `File::set_modified` and `set_permissions` on the opened
    file. Symlinks are not chmodded. On Windows, the read-only bit.
  - FX7.
- **Tests:**
  - A tree with a hard link and both kinds of symlink.
  - An untranslatable target, per the 102.5 records.
  - A symlink sent earlier in the session never redirects a later write (FX7).
  - Metadata is applied, and omitted metadata is not.
- **Done (2026-12-19).** Every entry keeps its lexical and canonical destination and its
  metadata, and links prepare their parent at `file` time. Link data is checked at `end_data`
  (hard link `fid:<id>` or a bare id naming a regular file in the session; symlink `fid:`,
  `fid_abs:` or `path:`). Every failure is `EINVAL:Unknown link target`, including a `path:`
  target that cannot be represented here (on Windows: UNC, device, drive-relative and rooted
  forms). `finish` runs in this order, and any failure is one `CommitFailed` while the other
  steps still run:
  1. renames in arrival order;
  2. hard links, created under a temporary name and renamed over the destination;
  3. symlinks the same way, refused when another entry of the session lies at or below the
     link's destination, lexically or canonically (FX7);
  4. symlink mtime with `utimensat(NoFollowSymlink)` (never chmodded);
  5. directory metadata deepest first, skipping directories under a session symlink. Each is
     re-confined to HOME and opened with `O_NOFOLLOW | O_DIRECTORY`.

  Regular-file mode and mtime are set on the temporary file's handle before it closes. An omitted
  mode keeps the replaced regular file's bits, or `0600` for a new file. Hard links take the
  target's metadata. A relative `fid:` symlink is computed between canonical paths (the link is
  made in the canonical parent); `fid_abs:` uses the target's lexical destination. On Windows the
  read-only bit is set after the rename, and directory metadata and symlink mtime are skipped.
  Replacing a read-only file on Windows fails the rename. FX7 holds structurally during the
  session, because symlinks exist only from `finish`, which ends it. Callgrind against
  `a16fc390`: within ±0.05% except `default_modes` +0.45% (`ansiparser_inner_csi` layout, as
  before). 102.C16 records the module split.

### 102.13 — rsync core (pure)

- **Scope:** `terminal_handler/file_transfer/rsync.rs` (new), and
  `freminal-terminal-emulator/Cargo.toml` (`twox-hash` with features `xxhash3_64` and
  `xxhash3_128`, workspace-pinned). A new fuzz target `fuzz/fuzz_targets/rsync_delta.rs`, plus
  tests.
- **What:**
  - FD3–FD6, written from the spec and the stub's recorded wire facts:
    - signature generation over a reader;
    - delta generation against a parsed signature;
    - delta application with the `Hash` check.
  - The default block size is `round(sqrt(size))`, or 6 KiB when the size is unknown.
  - Every count and size is capped (Q102.5): block indices are bounded by the source block
    count, and `Data` lengths by the remaining stream cap.
- **Tests:**
  - Round trips over identical, appended, prefixed, shuffled and empty files.
  - A wrong `Hash` fails.
  - Malformed headers and operations are rejected.
  - Property tests with random edits.
  - The fuzz target runs in `fuzz-replay`.
- **Done (2026-12-19).** `file_transfer/rsync.rs`, pure, written from the spec and R102.29:
  - `SignatureWriter` and `SignatureParser`: the parser takes any split and requires each entry's
    index to equal its position, which is stricter than the spec needs and keeps the table at
    20 bytes per entry.
  - `DeltaGenerator`: rolling weak hash confirmed by XXH3-64; consecutive matches become
    `BlockRange`; literal runs are capped at 64 KiB per `Data`; the final `Hash` is the XXH3-128
    digest, big-endian.
  - `DeltaApplier`: streams `Data`, checks block indices against the old file, enforces
    R102.38's copy bound, and checks `Hash` at `finish`.

  Each `fill`/`feed` stops after about 1 MiB of work, because one `BlockRange` can name the whole
  old file; the caller resumes a paused copy. `twox-hash = "2.1.5"` (`alloc`, `xxhash3_64`,
  `xxhash3_128`) was already in the graph through `lz4_flex`, so only its features change. The
  fuzz target `rsync_delta` has six seeds and runs in `fuzz-replay`. The fuzz crate now enables
  `test-utils` on the emulator to reach the module. There are 45 unit tests, including proptest
  edits and the R102.38 amplification and boundary tests. Callgrind is unchanged from 102.12.
  The module carries `expect(dead_code, reason = "TODO(102.14) ...")`.
- **R102.38 — rsync caps (maintainer ruling, 2026-12-19) (differs from kitty).** Only what is
  held in memory is capped (Q102.5): a received signature is capped at
  `MAX_FT_RSYNC_STREAM_BYTES` (64 MiB). A delta is streamed and has no total byte cap: `Data`
  payloads go to the output as they arrive. Its output is bounded instead: the bytes copied from
  the old file (`Block` and `BlockRange`) may not exceed
  `FT_RSYNC_COPY_BASIS_MULTIPLE` (16) × the old file's size + `FT_RSYNC_COPY_ALLOWANCE`
  (64 MiB) + the literal bytes received, with saturating arithmetic. A copy that would cross it
  fails that file with `EINVAL`, and the session's other files are unaffected. Plain data is
  written 1:1 with what arrives and zlib by at most about 1,000:1, but one 13-byte `BlockRange`
  can copy the whole old file, as often as it is repeated. Evidence from kitty 0.51.1:
  - the kitten never sends `sz` on a send-direction `file` command (`kittens/transfer/send.go`,
    `metadata_command`, lines 652–667), so there is no declared size to cap at;
  - kitty bounds nothing: rsync output, plain data and inflated zlib are written without a size
    check (`kitty/file_transmission.py` `DestFile.write_data` and `PatchFile.write`;
    `kittens/transfer/algorithm.c` `apply_op`), and a block past the end of the old file is not
    even rejected;
  - its generator merges only consecutive ascending indices into a `BlockRange` and repeats a
    matched block as a separate op (`tools/rsync/algorithm.go`), so a legitimate delta of
    repetitive content copies beyond the old file. A multiple of its size alone would refuse
    those, hence the multiple and the allowance.

### 102.14 — Send direction: rsync wiring

- **Scope:** `send.rs`, `rsync.rs`, and tests.
- **What:**
  - FD1: `STARTED` with `tt=rsync` only for a regular destination with `nlink == 1`, opened with
    `O_NOFOLLOW` (FX1, FX3).
  - The signature is streamed through 102.3.
  - The delta is applied into the temporary file.
- **Tests:**
  - An update of an existing file.
  - A missing destination falls back per the 102.5 records.
  - A symlink or multi-link destination is never used as the rsync basis.
  - The signature is paced under a stalled writer.
- **Done (2026-12-19).** A regular file with `tt=rsync` gets `STARTED tt=rsync` only when the
  session is `q=0` and the destination opens without following a symlink as a regular file with
  `nlink == 1` (`host_fs::open_single_link_file`). Its identity and length are recorded and the
  file is closed. Otherwise the reply is a plain `STARTED`. Windows is never offered rsync,
  because stable `std` has no link count there. `SessionReplies` is a FIFO of replies and
  signature jobs:
  - A job opens the old file when it reaches the front, re-checks its identity, length and link
    count, and emits `data` packets of at most 4096 bytes, the last as `end_data`.
  - It yields after `SIGNATURE_INPUT_PER_YIELD` (1 MiB) of input through the new
    `PacedStep::Yielded`, so a pump never hashes an unbounded amount.
  - An open or read failure is `EIO:Could not read` for that fid.

  The delta opens the old file again on its first packet and re-checks it (a change is `EIO`).
  zlib is inflated per packet (at most about 4 MiB) before it is applied. Delta errors are
  `EINVAL:Invalid delta`, and the session's other files are unaffected. `PROGRESS` is sent once a
  packet is fully applied, and `OK sz=<output>` after `finish()`. The rsync module's
  receive-only items keep a narrowed `expect(dead_code, reason = "TODO(102.17) ...")`.
  - **R102.39 — A large delta copy holds the pane's output instead of blocking it.** The core
    pauses after about 1 MiB of copying. The handler then enters `InputHold::Held`:
    - The dispatch loop stops right after the 5113 output, at any tmux depth. The rest of the
      batch, including the rest of a tmux payload, is kept in order in
      `state/deferred_outputs.rs`, with the parser modes travelling with it.
    - Reads that reach the emulator while held are kept raw and parsed after the hold, under the
      modes the deferred output set.
    - The existing paced pump advances the held copy one bounded step per pass, and
      `time_until_paced_retry` returns zero while held, so the consumer's existing retry arm
      drives it. There is no new timer, channel or thread.
    - The consumer stops taking PTY reads while held, which throttles the child; keys, Ctrl-C,
      resize and focus still go through.
    - When the copy completes, the deferred output is applied, which may hold again, and the
      consumer publishes a snapshot as after a read.
    - A session that ends (cancel, expiry, policy off, pane close) drops its held work and
      releases the hold.
    - A child exit, or a read channel that closes, finishes the held work synchronously so the
      program's last output still lands.

    kitty applies each packet synchronously.
  - Callgrind against `a16fc390`:
    - `default_modes` +1.2%. In `process_outputs_at_depth` that is 1 Ir per output for the
      5113 check, and the rest is code layout in its callees.
    - `osc` +0.06%, `reply` +0.4%, the rest within ±0.01%.
    - The idle pumps are 6 Ir (handler, base 19) and 11 Ir (emulator, base 19) per call.

### 102.15 — Receive direction: listing

- **Scope:** `terminal_handler/file_transfer/receive.rs` and `fs_read.rs` (new), and tests.
- **What:**
  - FR3–FR5 and FL4.
  - Traversal never follows symlinks (`symlink_metadata`), refuses the forbidden prefixes, and
    stops at the entry cap.
  - The listing is emitted through 102.3.
  - FM2 and FM3 are read, including the Windows mapping.
- **Tests:**
  - A tree with directories and both link kinds.
  - `fid`, `st` and `pr` values.
  - Per-request `ENOENT`.
  - The home path in the final `OK`.
  - The entry cap.
  - Pacing under a stalled writer.
- **Done (2026-12-19).** `file_transfer/fs_read.rs` resolves each requested path like the write
  side does (`~`, HOME-relative names, lexical `..`, the Windows `/C:/` mapping). Reads are not
  confined to HOME, but the forbidden prefixes and Windows UNC and device paths are refused, and
  so is a symlinked directory leading into one. The walk uses `symlink_metadata` only and never
  follows a link, the requested path included. It is depth-first in name order, resumable, and
  yields after a bounded number of filesystem calls per pump (`PacedStep::Yielded`).
  `file_transfer/receive.rs` holds `ListingJob`, queued on `SessionReplies` behind the accepting
  `OK` (after consent or a bypass). It sends:
  - a uniform `ENOENT:Does not exist` per failing spec, first;
  - the entries, with `st` from 0, `pr`, absolute `n`, `sz`, `mod`, `prm`, `ft`, and `d` for a
    link whose target is listed (a hard link is a later entry with a (device, inode) seen
    before);
  - the closing `OK` with `n` = HOME.

  The caps are `MAX_FT_LISTING_ENTRIES` (100,000) and `MAX_FT_LISTING_BYTES` (64 MiB of path
  text held until emission). Hitting either sends the gathered entries, then
  `EINVAL:Too many files` instead of `OK`. Unreadable child directories, FIFOs, sockets, devices
  and non-UTF-8 names are skipped. The listing table stays on `SessionReplies` for 102.16.
  Windows permissions follow the spec on both sides:
  - Reading: `0o444`, plus `0o222` unless the file is read-only, plus `0o111` for `exe`, `com`,
    `bat` and `cmd` files and for directories (our reading of the spec).
  - Writing (a fix to 102.12): a file is read-only when the owner's write bit (`0o200`) is
    clear.

  Callgrind against `a16fc390`: `default_modes` +1.5% (102.14 was +1.2%). This subtask does not
  touch the parse or dispatch path, so the difference is code layout. The rest are within
  ±0.06%.

### 102.16 — Receive direction: data and compression

- **Scope:** `receive.rs`, `fs_read.rs`, and tests.
- **What:**
  - FR6–FR8 and FL5.
  - A data request must name a regular file or relative symlink from this session's listing;
    anything else replies `EPERM`. That is FX7 on the receive side.
  - The file is opened without following its final component and must have the (device, inode)
    the listing recorded; otherwise `EPERM` (102.C17). An intermediate directory replaced by a
    symlink after the listing therefore cannot redirect the read.
  - Reads are lazy, 4096 bytes per chunk, through `host_fs` opens, paced.
  - FZ1 outbound.
  - FR7.
- **Tests:**
  - Data for a listed file, plain and zlib.
  - An unlisted path is refused.
  - Directories and absolute symlinks are refused.
  - One file at a time.
  - A read error replies `EIO`.
- **Done (2026-12-19).** In an accepted receive session, `ac=file` with the client's new `fid` and
  `n` naming a listed entry is a data request. Allowed are a listed regular file or a listed
  relative symlink. Anything else replies `EPERM:Path not allowed`: unlisted, a request before
  the listing completes, a directory, an absolute symlink, a hard-link entry (FL5). Other
  errors:
  - a duplicate data `fid` is `EINVAL:Duplicate file id`;
  - `MAX_FT_DATA_REQUESTS` (10,000), the send side's cap, is `EINVAL:Too many files` past it;
  - `tt=rsync` is `EINVAL:Invalid delta` until 102.17.

  Requests are served one at a time in order, by a data job on `SessionReplies`; only the job at
  the front holds a descriptor. A file is opened safely (no follow, regular) and must have the
  listing's (device, inode); otherwise `EPERM`. A stat, open or read failure is
  `EIO:Could not read` (FR7). Data goes out in packets of at most 4,096 bytes, the last as
  `end_data`, and an empty file is a bare `end_data`. With `zip=zlib`:
  - one zlib stream spans the file's packets;
  - input is bounded at about 1 MiB per pump (`Yielded`);
  - a symlink's target text is compressed too, because the client decompresses whatever it
    receives for that fid.

  A symlink is re-checked (same identity, still relative) and sent as its target text; a
  non-UTF-8 target is `EPERM`. `finish` ends the session and drops queued jobs. On Windows, std
  exposes no (device, inode): the kind is re-checked, but a swap between the check and the open
  is not caught there. Callgrind: no ordinary path above `a16fc390` (`default_modes` −2.0%,
  `osc` −0.8%, `reply` −0.9%, the rest ±0.02%).
- **Done (2026-12-19, 102.17).** A data request with `tt=rsync` for a listed regular file
  becomes a data job that collects the client's signature (`data` packets and a bare
  `end_data`, routed to the job by `fid` wherever it waits); a symlink with `tt=rsync` is
  `EPERM:Path not allowed`. Errors:
  - over the cap is `EINVAL:Signature too large`;
  - a malformed signature is `EINVAL:Invalid data`.

  The 64 MiB cap (`MAX_FT_RSYNC_STREAM_BYTES`, Q102.5) applies to all signatures a session
  holds together, so many waiting requests cannot each hold 64 MiB. A job at the front without
  its whole signature returns `Waiting`, and everything behind it waits, keeping one file at a
  time in request order. Once complete, the file is opened with the plain path's safe open and
  identity check, and the delta goes out in packets of at most 4,096 bytes. With `zip=zlib` the
  delta alone is one zlib stream (R102.23). Input is bounded at about 1 MiB per pump. Every
  `TODO(102.17)` expectation in `rsync.rs` is gone; `Signature::block_count` and
  `DeltaApplier::feed_all` are test-only, like `fill`. Fuzz replay passes. Callgrind against
  `a16fc390`: `default_modes` −2.5%, `osc` −0.9%, `reply` −1.1%, the rest ±0.02%.

### 102.17 — Receive direction: rsync wiring

- **Scope:** `receive.rs`, `rsync.rs`, and tests.
- **What:** FD2. The client's signature is capped (Q102.5), and the delta is generated from the
  local file and paced.
- **Tests:** an update round trip against a local file; an oversized signature is refused; pacing.

### 102.18 — Payload-free logs

- **Scope:** `terminal_handler/file_transfer/` (every log line), and
  `freminal-terminal-emulator/tests/` (log-capture tests).
- **What:**
  - Confirm that the merged 186.C4 rule redacts OSC 5113 bodies in the trace ring.
  - Handler logs carry the action, the session id length, counts and error codes only. Never a
    path, a status text, data or `pw`.
- **Tests:** a full-parser log capture of every session path finds no name, data or password
  bytes.
- **Done (2026-12-19).** The audit found every log line already payload-free: they carry action
  names, counts, sizes, `FtError` variants, `io::ErrorKind`, the fixed-text `RsyncError`, and
  `io::Error` displays (an OS error string without the path). `SafeString`'s `Debug` prints only
  its length. The 186.C4 rule redacts OSC 5113 bodies in the trace ring
  (`ansi_components/tracer.rs` `redact_string`, called from `ansi.rs` `redact_ended_string`,
  with 5113 in the `ansi.rs` redaction test list). One new test drives every send and receive
  path through `TerminalState::handle_incoming_data` with marked ids, fids, names, link
  targets, data and password. It finds no marker (raw or base64 at each alignment), no `pw`
  value and no HOME path in any captured line or trace-ring snapshot. A break-check that logs
  a fid fails it.

### 102.19 — Fuzz

- **Scope:** `fuzz/seeds/file_transfer_wire/`, `fuzz/seeds/rsync_delta/`,
  `fuzz/seeds/terminal_state/` (5113 sequences, refused by policy as the target's
  `HOST_CAPABILITIES` sets them), `fuzz/nightly-plan.txt`, and `fuzz/README.md` (the target
  table).
- **What:**
  - Seeds for every action, and a 300 s run of each new target and of `terminal_state`.
  - Each finding becomes a `102.CN` entry, with its reproducer committed together with its fix.
  - The two new targets touch no real filesystem; `terminal_state` refuses OSC 5113 but still
    needs the sandbox (102.C52).
- **Done (2026-12-19).** 53 seeds: 23 for `file_transfer_wire` (with the existing ones, every
  action keyword, metadata, links, `tt=rsync`, `zip=zlib`, status forms, quiet levels, padded
  and unpadded base64, an over-long value), 26 for `rsync_delta` (literal, copy, range and hash
  ops, truncations, bad headers, block sizes from zero to past the maximum), and 4 refused OSC
  5113 sequences for `terminal_state` (BEL and ST, a tmux passthrough, a split sequence).
  `nightly-plan.txt` gives each new target 4 minutes (98 in total), and the README's target
  table has the `rsync_delta` row. `file_transfer_wire.rs` and `rsync_delta.rs` are in-memory.
  `terminal_state.rs` sets the file-transfer policy `Refused`, which keeps OSC 5113 off the
  filesystem, but the target as a whole still needs the sandbox (`fuzz/README.md`; corrected by
  102.C52). 300 s runs on `67d60796` alone, no findings:

  | Target               | Executions | exec/s | Final cov / ft   |
  | -------------------- | ---------- | ------ | ---------------- |
  | `file_transfer_wire` | 18.5 M     | 61,536 | 1,192 / 4,017    |
  | `rsync_delta`        | 6.5 M      | 21,588 | 732 / 1,937      |
  | `terminal_state`     | 47,283     | 157    | 24,394 / 105,055 |

  `terminal_state` ran on a clean export of the same tree. `fuzz-replay` passes.

### 102.20 — Documentation

- **Scope:**
  - `docs/vt/sequences/osc/osc-5113.toml` (to `done`).
  - `docs/kitty-protocols.md` (lines 23 and 168–170).
  - `Documents/KITTY_PROTOCOL_REFERENCE.md`: the section moved out of "Future-version
    protocols", with the deviations (including R102.37).
  - The user docs page covering the policy, the password, where files may go, the overwrite
    rule and which permission bits are kept (R102.37: setuid and setgid are dropped)
    (`freminal-user-docs` decides which page). It also states R102.38's effect: a file whose
    delta would copy far more than the old file holds (a pathologically repetitive file sent
    with `--transmit-deltas`) fails, and sending it again without deltas works.
  - A `changelog.d/` fragment.
  - Then `vt check`, `lint-markdown`, `changelog check` and `site-data`.
- **Done (2026-12-19).** `osc-5113.toml` is `done`. `docs/kitty-protocols.md` has a "File
  transfer" section (the page that already covers the kitty protocols and the graphics file
  option): the policy, `kitten transfer` examples, where files may be written, the replace rule,
  the permission bits kept, both prompts, the `sha256:` password and why `kitten transfer -p`
  cannot use it, the delta copy cap, and other differences. `KITTY_PROTOCOL_REFERENCE.md` has
  the full section with every divergence and its reason. `changelog.d/kitty-file-transfer.toml`
  names both keys. Also fixed:
  - `esc-ris.toml` said RIS ends "any in-flight kitty … file transfer"; it means the kitty
    graphics transfer, and OSC 5113 sessions are kept. Coverage files regenerated.
  - `check-docs` failed on this task's code: the outer `///` on `pub mod file_transfer` made
    rustdoc resolve the module doc's links in the parent; the outer line is removed.

### 102.21 — Interop check (maintainer)

- **Scope:** no code.
- **What:** the maintainer runs `kitten transfer` in both directions with `--transmit-deltas`,
  compression, a directory tree with links, a refusal, a cancel, and the bypass password (the
  kitten's `sha256` option, if it has one). Differences become `102.CN` entries.
- **Steps (prepared 2026-12-19).** Build the branch (`cargo build --release`) and run
  `kitten transfer` (kitty 0.51.x) in a freminal pane, locally or over `ssh`. The kitten's
  `download` (the default) writes into this machine (freminal's send direction); `upload` reads
  from it (freminal's receive direction). Destinations on this machine must be under HOME.
  1. **Setup.** In `config.toml`, set `[security] kitty_file_transfer = "ask"` and
     `kitty_file_transfer_password = "interop-pw"`. Make a test tree on the kitten's side:
     `mkdir -p t/sub && head -c 3M /dev/urandom > t/big.bin && seq 1 200000 > t/text.txt &&
     ln -s text.txt t/rel-link && ln -s /etc/hostname t/abs-link && ln t/text.txt t/hard &&
     chmod 4755 t/text.txt && touch -d 2001-02-03 t/sub/old`.
  2. **Download a tree.** `kitten transfer --confirm-paths t ~/ft-in/` (create `~/ft-in` first).
     Approve the prompt. Expect: an identical tree (`diff -r`, `stat`), both symlinks as links
     with their targets unchanged, `hard` a hard link of `text.txt` (same inode), `sub/old`'s
     mtime kept, `text.txt` mode `0755` (setuid dropped by design).
  3. **Refusal.** Repeat step 2 and press Deny. Expect the kitten to report the refusal
     (`EPERM:User refused the transfer`) and nothing written.
  4. **Bypass.** kitty's kitten cannot send a `sha256:` bypass (its `-p` needs kitty's
     `KITTY_PUBLIC_KEY`), so `kitten transfer -p interop-pw …` is expected to fail before it
     sends anything. Send one file with the spec's bypass from the shell instead, on this
     machine, and print the replies:

     ```sh
     ftpw() { printf 'sha256:%s' "$(printf '%s;%s' "$1" "$2" | sha256sum | cut -d' ' -f1)" | base64 -w0; }
     b64() { printf '%s' "$1" | base64 -w0; }
     id=interop1
     printf '\e]5113;ac=send;id=%s;pw=%s\e\\' "$id" "$(ftpw "$id" interop-pw)"
     printf '\e]5113;ac=file;id=%s;fid=f1;n=%s\e\\' "$id" "$(b64 "$HOME/ft-in/bypass.txt")"
     printf '\e]5113;ac=end_data;id=%s;fid=f1;d=%s\e\\' "$id" "$(b64 hello)"
     printf '\e]5113;ac=finish;id=%s\e\\' "$id"
     stty -echo; timeout 1 cat -v; stty echo
     ```

     Expect no prompt, replies `OK`, `STARTED` and `OK` (with `sz=5`), and `~/ft-in/bypass.txt`
     holding `hello`. Run it again with `id=interop2` and `ftpw "$id" nope`: expect no prompt, a
     refusal for the session, and no file written.
  5. **Compression.** `kitten transfer --compress=always t/text.txt ~/ft-in/c.txt` and
     `--compress=never`; both files match.
  6. **Deltas, download.** Change a few bytes in the middle of `t/big.bin`
     (`printf 'X' | dd of=t/big.bin bs=1 seek=1500000 conv=notrunc`), then
     `kitten transfer -x t/big.bin ~/ft-in/t/big.bin` (the copy step 2 made). Expect a fast
     transfer and an identical file (`cmp t/big.bin ~/ft-in/t/big.bin`). (Corrected by 102.C52:
     the step first named `~/ft-in/big.bin`, which does not exist, so as run on 2026-12-20 it may
     have been a plain transfer rather than a delta.)
  7. **Upload (receive direction).** `kitten transfer -d upload ~/ft-in/t ./back/` (with
     `back/` existing). Expect: the prompt lists the full resolved path marked "folder, and
     everything inside it"; the copy matches; links come back as links.
  8. **Deltas, upload.** Change `~/ft-in/t/big.bin` as in step 6, then
     `kitten transfer -d upload -x ~/ft-in/t/big.bin back/t/big.bin`; `cmp` matches.
  9. **Cancel.** Start `kitten transfer t/big.bin ~/ft-in/cancel.bin` on a large file (use
     `head -c 2G /dev/zero` over ssh to slow it) and press Ctrl-C. Expect the kitten to exit,
     no `cancel.bin` and no leftover temporary file in `~/ft-in`, and the pane still usable.
  10. **Policy off.** Set `kitty_file_transfer = "off"`, reload, and repeat step 4's script with
      the right password and a new `id`. Expect `EPERM:File transfer is disabled`, no prompt and
      no file.
  11. **Outside HOME.** `kitten transfer t/text.txt /tmp/x.txt` is refused with
      `EPERM:Path not allowed`.

  What to look for besides the expectations: any kitten error text, a hang (the pane stops
  responding while a transfer is held), keys not reaching the shell during a transfer, or a
  prompt that names a path differently from what was asked. Report each difference; it becomes
  a `102.CN` entry.
- *Done (2026-12-20, maintainer):* passed in full with `kitten transfer` (kitten 0.51.1) on
  binary `8d19fd9b`. Downloads of a small file, a 5 MB file and a folder with subfolders match
  byte for byte; the upload matches; the consent prompt worked; the maintainer accepted the
  remaining cases as passed. An 84-file folder took 1.86 s in freminal and 2.49 s in kitty. A
  relative destination resolves against home, as documented. The kitten sends `CSI * x`
  (DECSACE) on exit, which freminal logs as unhandled; that is Task 143, so no new entry.

### 102.22 — Review

A `reviewer` pass over the whole task diff against this section, including Phase 0. Every finding
is fixed or becomes a scheduled `102.CN` entry.

### Task 102 cleanup entries (Phases A–E)

- **102.C15 — Turning the policy `off` leaves live sessions running.**
  - *Surface:* 102.8 review. The policy is checked only when a session starts.
  - *Impact:* a user who switches `[security] kitty_file_transfer` to `off` mid-transfer expects
    transfers to stop; an accepted session would keep writing or reading files.
  - *Fix:* when a capability change moves `file_transfer` to `Refused`, end every session through
    the one drop path (withdraw prompts, delete temporary files once 102.10 exists), replying
    `EPERM:File transfer is disabled` subject to `q`.
  - *Verification:* a test that a session accepted under `ask` is ended, with that reply, when the
    capabilities change to `Refused`, and that a later command for it is ignored.
  - *Scheduling:* 102.9, which owns the other non-command session ends (expiry).
- **102.C16 — `send.rs` and `fs_write.rs` hold more than one concept.**
  - *Surface:* 102.12 implementer report. They are about 1,300 and 1,500 lines. `send.rs` holds
    the per-file state machine and the `finish` commit (landing, links, metadata); `fs_write.rs`
    holds destination resolution, staging, link creation and metadata setting.
  - *Impact:* maintainability only; no behaviour change.
  - *Fix:* move the `finish` commit steps out of `send.rs` into `file_transfer/commit.rs`, and the
    link and metadata helpers out of `fs_write.rs` into `file_transfer/fs_links.rs` and
    `fs_metadata.rs` (`freminal-module-cohesion`), with no wider visibility than now.
  - *Verification:* the existing tests pass unchanged; `git diff --stat` shows moves only.
  - *Scheduling:* this task, after 102.14 (rsync also edits `send.rs` and `fs_write.rs`) and
    before 102.15.
  - *Done (2026-12-19):* moves only, with the same test count (5630 in the crate). There are four
    new files: `commit.rs`, `fs_links.rs`, `fs_metadata.rs`, and `send_rsync.rs` (the delta path
    and `RsyncBasis`). The items used across them are `pub(super)` within `file_transfer`;
    nothing is wider. `send.rs` is now 1,433 lines and `fs_write.rs` 1,250.
- **102.C17 — The receive prompt does not show what will be read.**
  - *Surface:* orchestrator review, 2026-12-19. Reads are not confined to HOME (R102.4 covers
    writes only), so receive-direction safety rests on the consent prompt. Checked against Task
    133's prompt (`freminal-common/src/buffer_states/consent.rs`, `freminal/src/gui/consent/`):
    - The prompt carries only the first 16 paths (`MAX_CONSENT_PATHS`), each cut at 256 bytes
      (`MAX_CONSENT_PATH_BYTES`), with the rest only counted ("… and N more"). There is no
      scrolling.
    - Paths are shown as the program sent them: `~/…` and HOME-relative names are not expanded.
    - Nothing says a directory is sent with everything inside it, so a request for `~` does not
      read as the whole home folder.
    - Control and format characters (bidi controls, zero-width) are removed, not shown. A
      path holding one therefore displays as a different path, which could be one that exists.
  - *Impact:* a user can approve reading files they were not shown, or a disguised path.
  - *Fix:*
    - The terminal resolves each spec as the listing will (`~` and HOME-relative expansion,
      lexical normalisation, the Windows mapping) and looks at it with `symlink_metadata` before
      asking. The prompt carries every requested path in full: up to the 1,024 cap (Q102.5), each
      up to `MAX_FT_PATH_BYTES`. A request holds at most 4 MiB of path text, and the ten receive
      sessions a pane allows hold at most 40 MiB.
    - Each path is marked with what it is: a folder "and everything inside it", a symbolic link
      "sent as a link, not followed", missing or refused "skipped". The list is in a scroll area
      of bounded height.
    - For paths, control and format characters are shown as visible escapes (`\u{202E}`) instead
      of being removed. Clipboard names keep today's sanitising.
    - At listing time a spec whose kind differs from what the prompt showed (a file that became a
      directory or a link, say) is refused with `ENOENT:Does not exist`.
  - *Verification:*
    - Unit tests: escaping in `consent.rs`, including bidi, zero-width and C0/C1 characters; 1,024
      paths of 4,096 bytes carried in full.
    - A `freminal/src/gui/consent` body test: each marking appears, `~` appears as the expanded
      HOME path, and the list is scrollable.
    - Integration tests: a directory spec is marked recursive; a spec whose kind changed after
      consent is refused.
  - *Scheduling:* this task, right after 102.15 and before 102.16. It touches Task 133's consent
    files (`consent.rs`, `gui/consent/protocol.rs`), which Task 146 also uses for clipboard
    prompts. The clipboard name path is left unchanged, so the overlap is confined to the
    file-receive arm.
  - *Done (2026-12-19):*
    - The specs are resolved (`fs_read::look_at_request`) and looked at with `symlink_metadata`
      before asking, and on the bypass path too.
    - `ConsentProtocol::file_receive_kinds` carries every path, up to 1,024, as a `ShownPath`
      with a `RequestedKind`: folder, file, symbolic link, other, skipped, or too long to show.
    - `ShownPath` shows control and format characters as `\u{XXXX}` and a literal backslash as
      `\\`, so the text `\u{202E}` and a real U+202E never look alike. It is at most
      `MAX_FT_PATH_BYTES` bytes. A longer escaped form is cut with "…", marked "too long to show
      in full, skipped", and never read. A request therefore holds at most
      1,024 × (`MAX_FT_PATH_BYTES` + 3) bytes; the per-pane queue's 16 MiB budget admits one
      such request into an empty budget, as for any report.
    - The prompt shows a count line, then a scroll area at most 200 points tall with each full
      path and its marker. `ClaimedText::name` and the clipboard prompt are unchanged.
    - The listing refuses, with `ENOENT`, a spec whose kind differs from the one shown,
      including a path that was missing at consent and exists later.
  - *Symlinks in a requested tree:* the listing never follows one, the top-level path included;
    a link is listed as a link and its data is its target text (102.15, FL5). The read side adds
    the guard in 102.16: a data request is served only for an entry of this session's listing,
    opened without following its final component, and only when its (device, inode) matches the
    listing's. A directory swapped for a symlink between listing and read therefore cannot
    redirect a read outside the paths shown.
- **102.C18 — The output dispatch loop pays for the hold on every output.**
  - *Surface:* orchestrator review of the `default_modes` trend (+0.45%, +1.2%, +1.5% at
    102.13–102.15). A per-function diff (`callgrind_annotate --inclusive=no`) of `a16fc390`
    against `661c335a` puts the gain in 102.14 code, not layout:
    - `TerminalState::process_outputs_at_depth`: +792,006 Ir, about 12 per output. About 4 of
      those are the file-transfer check (`matches!` on `KittyFileTransfer` plus the
      `payload_hold` test), which runs on every output.
    - The inlined `Vec` `IntoIter` in `process_tmux_passthrough_queue`: +395,994 Ir, about 6 per
      output. The queue now runs a real iterator over an empty vector so that it can save the
      leftover payloads.
    - `ansiparser_inner_csi`: +198,000 Ir. 102 did not touch it, so this is layout.
  - *Impact:* about 1.2 points of the 1.5% on ordinary output, for a hold that ordinary text can
    never cause.
  - *Fix:* the handler keeps a named state that is set only when a tmux payload is queued or a
    file-transfer hold begins. The loop reads that one field per output, and only when it is set
    runs the tmux queue and the hold check. Plain text then reaches neither.
  - *Verification:*
    - The existing hold, tmux and RIS tests pass unchanged.
    - Callgrind `default_modes` is at or below about +0.5% against `a16fc390`, with the
      per-function table before and after, and the other modes no worse.
  - *Scheduling:* this task, right after 102.C17 and before 102.16.
  - *Done (2026-12-19):*
    - `terminal_handler/batch_attention.rs` holds `BatchAttention::{None, Needed}`. It is set
      where a tmux payload is queued (`dcs.rs`, the only push) and where a 5113 command is
      handled (the only way a hold begins).
    - The loop reads that one field per output and calls the out-of-line `attend_to_batch` only
      when it is `Needed`. `attend_to_batch` runs the tmux queue and the hold check in the same
      order as before. The per-output `matches!` and the empty `IntoIter` are gone.
    - The field survives both reset kinds. In `reset.rs` a two-line `reset_wrap_modes` helper
      keeps `reset` under the line limit; Task 146 also edits that file.
    - Callgrind against `a16fc390`:

      | Mode            | Change |
      | --------------- | ------ |
      | `default_modes` | −1.16% |
      | `osc`           | −0.76% |
      | `reply`         | −0.83% |
      | Other modes     | ±0.02% |

    - Self-cost diff for `default_modes`:
      - `process_outputs_at_depth` −1,518,042 Ir;
      - `ansiparser_inner_csi` +750,000 Ir (untouched, layout);
      - the attention read about 1 Ir per output.
- **Spec-conformance review (2026-12-19).** A `reviewer` compared the spec with the branch,
  statement by statement. Every normative statement is implemented and tested, or recorded as a
  divergence, except the findings below (R1–R10). Their dispositions:
  - **R102.40 — An absolute symlink's target is sent (ruling, from the review's R1).** Spec line
    174 says the client must not request absolute symlinks; lines 331–332 say the terminal must
    send a symbolic link's target. kitty (the tie-breaker) serves any symlink, and its kitten
    requests absolute ones, then waits for `end_data` and ignores status replies, so refusing
    hangs `kitten transfer -d upload` on a tree holding one. The terminal therefore sends the
    target text of any listed symlink. Nothing is followed: only the link's own text is read,
    after the same identity re-check. FR6's "never for absolute symlinks" is withdrawn. Fixed by
    102.C19.
  - **R102.41 — Recorded divergences (from the review's R5, R7, R8, R10 and two more).** Each
    is kept, for the reason given (differs from kitty):
    - A `pw` arriving when no password is configured shows the prompt; kitty refuses without
      asking. Asking is the safer of the two and costs a legitimate client nothing.
    - A listed symlink's `d` is matched by its lexical target; kitty uses `realpath`, which
      follows links, and the listing never follows one. A chain of links, or `..` through a
      symlinked directory, gets no `d`; the client then creates the link from its target text,
      which is correct.
    - One inode reached through two requested paths is listed twice as `regular`, not once plus
      a `link`. The client receives the bytes twice; the result is the same files.
    - With HOME unknown the closing `OK` carries an empty `n`. Every HOME-relative spec has
      failed by then; there is no true value to send.
    - A capped listing ends with `EINVAL:Too many files` instead of `OK` (Q102.5); kitty has no
      cap.
  - **102.C19 — Absolute symlinks are refused in the receive direction.** *Surface:* the
    review's R1 (blocking, interop). *Impact:* `kitten transfer -d upload` hangs on a tree with
    an absolute symlink. *Fix:* serve any listed symlink's target text (R102.40), in
    `receive.rs` `plan_data` and `link_text`; the request stays refused for directories and
    hard-link entries. *Verification:* the refusal test becomes a test that an absolute symlink
    arrives as its target text, plain and zlib; a swapped link is still refused. *Scheduling:*
    this task, next. *Done (2026-12-19):* `plan_data` accepts any listed symlink with
    `tt=simple`; `link_text` refuses only a non-UTF-8 target (`EPERM`, now at serve time, with
    its own test). `LinkForm` is gone. Tests: an absolute symlink plain and zlib, a swapped
    absolute link refused, an absolute link as a delta refused, directories and hard-link
    entries still refused. Callgrind unchanged from 102.17.
  - **102.C20 — A session can expire while the terminal is streaming.** *Surface:* the review's
    R2. Only a client command refreshes a session, so a receive-direction file or a long
    signature that streams for longer than `FT_IDLE_EXPIRY` without a client command is dropped
    without a word. kitty counts its own writes as activity. *Fix:* the session's activity time
    is refreshed whenever its paced source emits a reply. *Verification:* a test (with the
    injected clock the expiry tests use) that a session streaming past `FT_IDLE_EXPIRY` is not
    dropped, and that one silent in both directions still is. *Scheduling:* this task, after
    102.C19. *Done (2026-12-19):* the pump records each owner whose source queued a chunk or
    yielded (did bounded work), and `FileTransfers::refresh` touches those sessions with the
    pump's one clock reading. A step of a held delta packet touches its session too. Waiting,
    or a chunk that found no room, does not count, so a stalled reader or a missing signature
    still expires. `Session::touch` never moves the time backwards. Tests with the injected
    clock: a file stream, a signature stream and a held delta each past `FT_IDLE_EXPIRY`
    survive; a session waiting for a signature and one with a stalled reader are dropped.
    Callgrind unchanged, idle pumps included.
  - **102.C21 — Small metadata gaps.** *Surface:* the review's R4, R6, R9 and the atime note.
    *Fix:*
    - Windows: a symlink's target text sent in the receive direction uses `/` (spec line 280),
      as the send direction already does.
    - A listed directory carries its `st_size` in `sz`, as kitty does.
    - An absolute name spelled with HOME's canonical form (HOME itself a symlink) is inside
      HOME: the HOME check accepts HOME as given or canonicalised.
    - A received regular file gets its atime set to the given mtime too, as symlinks already
      do and as kitty does.

    *Verification:* a unit test per item (the Windows mapping as a pure function on every
    platform). *Scheduling:* this task, after 102.C20.

    *Done (2026-12-19):*
    - `fs_read::wire_link_target` sends a Windows target in the inverse of the send side's
      `path:` mapping: `C:\x\y` as `/C:/x/y`, `..\a\b` as `../a/b`. UNC, verbatim,
      drive-relative and rooted targets are refused (`EPERM`), as the send side refuses them.
      A round-trip test runs both directions on every platform.
    - A listed directory's `sz` is its `st_size`.
    - `DestinationRoot::in_given_spelling` maps a name under HOME's canonical form (computed
      once with the root) onto HOME as given. Siblings, HOME itself and `..` escapes stay
      refused, and R102.35 is unchanged.
    - A received regular file's atime and mtime are both set with `File::set_times`.

    Callgrind unchanged.
  - **The review's R3 (interop steps).** kitty's kitten cannot send a `sha256:` bypass (its `-p`
    needs kitty's `KITTY_PUBLIC_KEY`), and a wrong `sha256:` value is refused without a prompt.
    Steps 4 and 10 of 102.21 are rewritten to send the bypass from a shell script.
- **Adversarial review, 102.22 (2026-12-19).** A `reviewer` attacked the branch diff
  (`a16fc390..HEAD`); findings R1–R15. Each is an entry below. Entries marked *needs a ruling*
  wait for the orchestrator and maintainer; the rest are scheduled in this task in order.
  - **102.C22 — A crafted signature makes delta generation unbounded per pump (R1, blocking).**
    *Surface:* `rsync.rs` `Signature::find` walks every entry sharing a weak hash and hashes the
    window for each; `fill` bounds only file input. A signature of 3.35M entries with one weak
    value took 4.29 s per 4 KiB in the reviewer's measurement (about 18 minutes per pump). A
    single entry with a 1 MiB block and weak 0 hashes a whole MiB at every position of a zero
    run. *Impact:* a program allowed to read one file freezes the pane's PTY thread. *Fix:*
    entries are held sorted by (weak, strong) with duplicates dropped (lowest index kept), and a
    lookup is one binary search per weak hit; every strong hash computed counts its window
    bytes toward the `fill` work bound, so one pump is bounded by hashing work as well as by
    input. *Verification:* the reviewer's two signatures as unit tests: one `fill` returns
    `Progress::More` after bounded work, with `input_read` far below the file length; the delta
    still round-trips for normal signatures; callgrind and the rsync fuzz target. *Scheduling:*
    this task, next. *Done (2026-12-19):* `Signature` holds one sorted `Vec<BlockEntry>`
    (weak, strong, index; 16 bytes an entry, as before) with duplicate (weak, strong) pairs
    dropped, keeping the lowest index, the block a match copies. A lookup is a binary search
    on weak, then, only on a hit, one strong hash and a binary search on (weak, strong). `fill`
    counts strong-hashed bytes as work and stops at `MAX_WORK_PER_FILL` (128 KiB; at 1 MiB a
    block-matching source read too little per `fill` for the sessions' 1 MiB yield, and two
    pacing tests saw 6 yields instead of 7). The reviewer's reproducer: 200,000 entries went
    from 221 ms to 190 µs per 4 KiB, and 3,350,000 entries take 238 µs. Three unit tests
    cover the colliding entries, the hashing bound and the lowest duplicate. Fuzz replay and a
    120 s `rsync_delta` run pass. A source whose every window hits a weak value still costs one
    block hash per byte; that slows only that one transfer, across many bounded pumps, and is
    accepted.
  - **102.C23 — The receive prompt shows a path through a symlinked parent (R2).** *Surface:*
    `fs_read.rs` `look_at_valid` shows the lexical path; a parent that is a symlink (one a
    send session may have created) makes the prompt show `~/Downloads/proj/id_ed25519` while
    `~/.ssh/id_ed25519` is read. *Fix:* when the canonical parent differs from the lexical one,
    the prompt marks the path "reached through a symbolic link to" followed by the canonical
    path (escaped like any path); the listing's paths are unchanged. *Verification:* a spec whose parent is a
    symlink carries the marker and the canonical path; one without does not. *Scheduling:*
    this task, after 102.C22. *Done (2026-12-19):* `RequestedPath` carries
    `through_link: Option<ShownPath>`, escaped and capped like the shown path (a cut one makes
    the entry `TooLongToShow`); a request holds at most 1,024 × 2 × (`MAX_FT_PATH_BYTES` + 3)
    bytes. The parent is canonicalised once per spec, for both the refused-prefix check and
    the marker. On Windows `\\?\X:\…` maps to `/X:/…`; a canonical path with no wire form
    (UNC, device), or a non-UTF-8 one, makes the spec `Skipped`. Only parents count: a final
    symlink is shown as a symbolic link already. When HOME itself lies under a symlink (for
    example `/home` → `/var/home`), every path carries the marker; on Windows a path typed in a
    different case than the disk's also does. Both are noisy but true. Listing paths are
    unchanged.
  - **102.C24 — A send approval discloses small files through the signature (R3,
    ruled: R102.42).** *Surface:* `send.rs` offers rsync for any existing destination; a 32-byte file
    gets 6-byte blocks with 96 bits of unkeyed hash each, brute-forceable offline, and a cancel
    leaves no trace. *Recommendation:* offer `tt=rsync` only when the existing file is at least
    64 KiB (the client then sends the file whole, which the spec allows); document in
    `docs/kitty-protocols.md` that approving a send lets the program replace any file in HOME.
  - **102.C25 — The bypass password can be guessed online and a captured `pw` replays (R4,
    ruled: R102.43).** *Surface:* `mod.rs`, `bypass.rs`: no attempt limit; an id can be reused
    after its session ends. *Recommendation:* after 3 mismatches in one emulator, `pw` is
    ignored (the prompt is shown) for that emulator's life; an id that has bypassed once cannot
    bypass again in that emulator; the doc comment claiming a captured `pw` is useless for any
    other session is corrected.
  - **102.C26 — Directory metadata loosens existing directories (R5, ruled: R102.44).**
    *Surface:* `commit.rs`, `fs_metadata.rs`: an existing `~/.ssh` named with `ft=directory`
    and `prm=511` becomes 0777 at `finish`. *Recommendation:* mode and mtime are applied only to
    directories this session created; existing directories are left as they are.
  - **102.C27 — Child exit finishes held deltas without a bound (R6, ruled: R102.45; changes
    R102.39).** *Surface:* `state/internal.rs` `finish_deferred_work` loops a held copy and
    every later deferred delta to completion on the PTY thread (up to 16 × basis + 64 MiB +
    literals each). *Recommendation:* on child exit, the held file fails as a session end does
    (staged file deleted) and every file-transfer session of the pane ends; the deferred output
    is then applied with OSC 5113 commands ignored, so nothing more can hold.
  - **102.C28 — Specs are probed before consent, unbudgeted, which can trigger automounts (R7,
    ruled: R102.46).** *Surface:* `session.rs` `resolve_specs` runs `canonicalize` and
    `symlink_metadata` on up to 1,024 specs synchronously; on an autofs `-hosts` machine,
    `/net/<host>/x` makes this machine contact a host and can stall the pane before any prompt.
    *Recommendation:* add `/net` and `/misc` (the autofs defaults) to the refused read prefixes,
    and resolve specs in the session's paced source with a step budget before the prompt is
    raised.
  - **102.C29 — Small review nits (R8, R10–R15).** *Fix:*
    - R8: each delta op counts at least 64 bytes toward the per-feed copy bound.
    - R10: `ShownPath` escapes general categories `Cf`, `Zl` and `Zp` too (U+00AD, U+2028/2029,
      U+206A–206F, U+FFF9–FFFB, tag characters), via a small table checked against
      `unicode-segmentation`'s data or the UCD files already vendored; clipboard names keep
      today's stripping list.
    - R11: the stale "ignored for now" comment in `osc.rs`.
    - R12: `osc-5113.toml` lists `EISDIR` among the reply codes.
    - R13: refused starts share one paced source per pane instead of one each.
    - R14: on Windows a component ending in `.` or a space is refused.
    - R15: signature packets find their job through a map keyed by fid.

    *Verification:* a test per item (R14 as a pure function on every platform). *Scheduling:*
    this task, after 102.C23.

    *Done (2026-12-19):*
    - R8: `MIN_COPY_COST` (64) per op; a 2-byte basis does at most 16,384 copies a feed.
    - R10: `ShownPath` escapes `Cc` and the table `INVISIBLE_FORMAT_AND_SEPARATORS` (`Cf`,
      `Zl`, `Zp`). A test checks the table against the vendored `DerivedGeneralCategory.txt`
      exactly. Clipboard names keep their stripping list.
    - R11, R12: the `osc.rs` comment is rewritten; `osc-5113.toml` lists `EISDIR`.
    - R13: `ProtocolOwner::FileTransferRefusals` with one `RefusalReplies` source per pane,
      started on demand and ended when drained, holding at most `MAX_QUEUED_REFUSALS` (1,024)
      in order; past that a refusal is dropped with a debug log, as one was before when no
      source was free.
    - R14: `windows_component_refused` (colon, device names, trailing `.` or space), tested on
      every platform.
    - R15: `SessionReplies` maps fid to queue slot (front moves counted, stale entries removed
      when found; `drop_jobs` clears it).

    Callgrind unchanged; fuzz replay passes.
  - **102.C30 — Memory caps are per session, not per pane (R9).** Ten consented sessions can
    hold about 540 MB of signatures, and as much listing text. *Fix:* the signature and listing
    byte caps become per-pane budgets shared by the pane's sessions (the session's share is
    whatever remains), and `KITTY_PROTOCOL_REFERENCE.md` states the per-pane worst case.
    *Verification:* a second session's signature is refused once the first holds the cap.
    *Scheduling:* this task, after 102.C29. *Done (2026-12-19):* `file_transfer/budget.rs`
    holds `ByteBudget` (a pool shared by the pane's sessions; an atomic only because the paced
    source must be `Send`) and `BudgetHold`, which gives back what it holds when dropped, so
    every end path releases. Signatures draw on a 64 MiB pane budget, and a job is offered the
    pane's remaining room. Listings draw on `MAX_FT_LISTING_MEMORY_BYTES` (64 MiB per pane):
    each entry charges its path bytes plus its record (`size_of::<ListedEntry>()` and an index
    slot, 136 bytes on 64-bit Linux), and the walk ends with `EINVAL:Too many files` at the
    room. `drop_jobs` also drops a finished listing, so its memory returns when the session
    ends. `KITTY_PROTOCOL_REFERENCE.md` states the per-pane worst cases. Callgrind below
    `a16fc390` on every mode.
  - **Maintainer rulings on 102.C24–C28 (2026-12-19).** Each follows the entry's
    recommendation. They are scheduled in this task in order, C24 first, one at a time:
    - **R102.42 — rsync is offered only for an existing file of at least 64 KiB (differs from
      kitty) (102.C24).** A named constant; a smaller file gets plain `STARTED` and is sent
      whole. `docs/kitty-protocols.md` says that approving a send lets the program replace any
      file in HOME. *Done (2026-12-20):* `MIN_FT_RSYNC_BASIS_BYTES` (64 KiB) in `send.rs`;
      `RsyncBasis::probe` declines a smaller basis by the opened handle's length, from the same
      fstat that checks a single link. The spec makes `STARTED` without `tt=rsync` a simple
      transfer. Tests: 1 KiB is sent whole with no signature; exactly 64 KiB is offered and
      one byte less is not. Five existing rsync tests now use 70,000-byte bases.
    - **R102.43 — Bypass attempts are limited and an id bypasses once (differs from kitty)
      (102.C25).** After 3 wrong `sha256:` values in one emulator, `pw` is ignored and the
      prompt is shown for that emulator's lifetime. A session id that has bypassed once cannot
      bypass again in that emulator. The doc comment about captured values is corrected.
      *Done (2026-12-20):* `bypass.rs` `BypassLedger` on `FileTransfers` (mismatch count,
      `BypassGate::{Open, Closed}`, used ids bounded by `MAX_FT_BYPASSED_IDS` = 1,024; a full
      list asks the user). The third mismatch is refused, then every `pw` prompts; a mismatch
      with a used id still counts. The ledger survives RIS and DECSTR with the sessions. Docs
      updated; five integration tests and two unit tests.
    - **R102.44 — Directory mode and mtime apply only to directories this session created
      (differs from kitty) (102.C26).** *Done (2026-12-20):* `DirectoryOrigin::{Created,
      Existing}` is decided by the `mkdir` itself (`AlreadyExists`, an existing or symlinked
      directory is `Existing`). The send session remembers every directory its `mkdir` made,
      intermediates included, so a directory entry sent after a child that made it still
      counts as created. Only `Created` entries reach `apply_directory_metadata`; unnamed
      intermediates still get none. Docs updated; three integration tests.
    - **R102.45 — Child exit ends file transfer (amends R102.39) (102.C27).** On child exit
      the held file fails (its staged file deleted), the pane's file-transfer sessions end, and
      the deferred output is applied with OSC 5113 ignored, so the program's last output still
      appears and nothing can hold again. *Done (2026-12-20):* `FileTransferIntake::{Open,
      Closed}` on `FileTransfers`; once closed a 5113 command is dropped with a debug log and
      no reply. `end_file_transfers_exited` closes it and ends every session through the one
      session-end path (prompts withdrawn, staged files deleted, no replies: nothing reads
      them). `finish_deferred_work` then applies the deferred output in one pass. In
      `gui/pty.rs` `finish_before_pane_ends` also runs before the 200 ms drain, so reads there
      are applied directly and `deferred.raw` cannot grow. `finish_file_transfer_hold` and
      `advance_file_transfer_holds` are gone. The exit test now asserts the held file fails
      with no temporary file left and the destination untouched; two new tests cover prompts
      withdrawn and a command after exit ignored. Callgrind unchanged.
    - **R102.46 — `/net` and `/misc` are refused for reads, and requested paths are resolved in
      bounded steps before the prompt (differs from kitty) (102.C28).** The paced source
      resolves the specs with a step budget, then raises the consent request. *Done
      (2026-12-20):* `host_fs::is_refused_read_path` adds `/net` and `/misc` (by component) to
      `/proc`, `/sys` and `/dev` for reads; destinations are unchanged. A receive with all its
      specs enters `SessionState::Resolving` and is resolved `MAX_FT_RESOLVED_PER_PUMP` (32)
      specs per pump, in `advance_file_transfer_holds_at` before the paced sources are taken
      out, so the consent queue is reachable without a new channel; `time_until_paced_retry`
      is zero while one resolves. Then `ask_for_receive` raises the prompt or begins on a
      bypass, as before. While resolving nothing is replied, other commands are a violation
      as while awaiting consent, `cancel` replies `CANCELED`, and each batch counts as
      activity. A symlink whose target lies under `/net` is refused only after
      `canonicalize` has resolved it, which can still trigger the mount; that is one bounded
      batch step, before consent, and accepted. Four new tests; the 1,024-path consent test
      now pumps until asked.
- **Focused review of the fixes (2026-12-20).** A `reviewer` attacked `df9e05e3..HEAD`
  (102.C19–C30 and the ruled C24–C28); findings R1–R7. Every other fix was found sound.
  - **102.C31 — One pump can still do unbounded hashing in a receive delta (R1, blocking;
    R4).** *Surface:* `receive.rs` `DeltaStream::next_packet` calls `fill` until 1 MiB of input
    or a packet of output; with one 1 MiB-block entry of weak 0 against zeros, each `fill`
    stops after one step but neither exit fires for about 65,536 steps, about 64 GiB of
    hashing in one pump. The C22 test of `fill` alone passes with the hole open, and its
    many-collisions test asserts wall-clock time. *Fix:* `DeltaGenerator` keeps a running work
    counter (input plus strong-hashed bytes); the delta stream (plain and zlib) yields on it
    instead of on `input_read`. *Verification:* a `DeltaStream`-level test with that signature
    and a source of at least 4 MiB asserts one `next_packet` does bounded work; the collisions
    test asserts work, not time; the send direction is checked for the same pattern.
    *Scheduling:* this task, next. *Done (2026-12-20):* `DeltaGenerator::work_done` counts
    input plus strong-hashed bytes, and `DeltaStream::next_packet` (plain and zlib) yields
    after `DELTA_WORK_PER_YIELD` (1 MiB) of it. A `DeltaStream` test with that signature over
    5 MiB of zeros asserts each call's work stays within the constant plus one step; the
    collisions test asserts work. The other paced producers were checked: the signature job
    (work equals input), receive data plain and zlib (input fed bounds deflate work), the
    listing walk (budget per filesystem call), the delta applier (bytes written, floor 64)
    and resolve batches (fixed count) do not have the mismatch.
  - **102.C32 — The listing does not check the parent the prompt showed (R2).** *Surface:*
    `receive.rs` compares only the kind at listing time; a symlinked parent retargeted between
    the prompt and the listing reads elsewhere. *Fix:* the pending spec keeps the canonical
    parent shown (or that it was not reached through a link); at listing time the spec is
    refused with `ENOENT` if the canonical parent differs. *Verification:* an integration
    test that retargets the parent after consent. *Scheduling:* after 102.C31. *Done
    (2026-12-20):* `ResolvedRequest.parent` is `ShownParent::{Direct, Through(String)}`;
    `resolve_request_as_shown` recomputes it at listing time with the C23 function and
    refuses a spec whose parent differs (or can no longer be shown) through the uniform
    `ENOENT`. Bypass sessions use the same path; the rig cannot retarget between their
    resolve and listing, so only the consented case is tested. One unit test, three
    integration tests.
  - **102.C33 — `created_directories` grows without a useful bound (R3).** *Surface:*
    `send.rs` keeps full canonical paths in a `Vec` with a linear `contains`; deep names can
    hold gigabytes and make each directory entry scan millions of paths. *Fix:* a `HashSet` of
    `FileIdentity` (device, inode), compared by identity. *Verification:* the C26 tests, and a
    unit test that a deep chain costs one identity per directory. *Scheduling:* after
    102.C32. *Done (2026-12-20):* `DirectoryKey` is `FileIdentity` (16 bytes) on unix, taken
    right after `create_dir` succeeds; a directory whose key cannot be read is treated as
    existing. `created_directories` is a `HashSet<DirectoryKey>`. `SessionState::Sending`
    boxes its `SendTransfer` (clippy `large_enum_variant` on Windows). On Windows std has no
    file identity, so the key is still the canonical path there; 102.C34 replaces it with a
    64-bit hash of that path.
  - **102.C34 — Signature memory charge and exit wording (R5, R7).** *Fix:* each signature
    entry charges the parsed memory it can occupy (`size_of::<BlockEntry>()` × 2 for vector
    growth) when that exceeds its wire size, and `KITTY_PROTOCOL_REFERENCE.md` states it; the
    child-exit docs say no new replies are sent (queued ones drain to a closed PTY). On
    Windows `DirectoryKey` becomes a 64-bit hash of the canonical path; the orchestrator
    required a randomly keyed hasher, since the client chooses the names and could craft a
    collision with an unkeyed one. *Scheduling:* after 102.C33. *Done (2026-12-20):*
    - `rsync::signature_charge`: each 20-byte entry charges 32 bytes (two `BlockEntry`s for
      vector growth), rounded up; the pane's 64 MiB budget is then at most about 40 MiB of
      stream. Reference updated; cap tests carry the arithmetic.
    - Exit wording in `state/internal.rs`, `file_transfer/mod.rs`, `interface.rs` and the
      reference.
    - Windows: `RandomState::hash_one` (one process-wide `OnceLock<RandomState>`) over the
      Unicode-lowercased canonical path; a non-UTF-8 or unreadable directory gets no key and
      is treated as existing. The pure `path_hash` is tested on every platform: distinct paths
      differ, case-only spellings agree.
  - **R6 (accepted).** `SignatureParser::finish` sorts up to about 3.35M entries once per
    signature in the command handler. It is bounded, happens once, and the code before C22
    sorted as much; per-pump work is what C22 and C31 bound.
- **R102.47 — The emulator-level idle pump costs one instruction more than `main` (maintainer
  ruling, 2026-12-20).** After merging `main` (`c4a1a6e3`, Task 146), callgrind's
  `pump_idle_emu` went from 10 to 11 Ir per idle call (+10%), over the +5% gate. Accepted.
  `TerminalEmulator::pump_paced_replies` checks two things besides running streams, and
  both are needed. Output can wait behind a held packet whose session ended outside a pump
  (for example when the policy is turned off). Window commands can be raised outside parsing
  (consent delivery, prompts from the paced resolution). Without these checks, either would
  wait until the next PTY read. The handler-level idle pump is 40% below `main` (1.8M vs
  3.0M Ir), and `default_modes` is 2.4% below.
- **Final review (2026-12-20).** A `reviewer` attacked the not-yet-reviewed parts: fixes
  102.C31–C34, the merge of `main` (`fb80ede4`) and the transfer benchmark; findings R1–R13,
  none blocking. The merge was found to lose nothing from either side.
  - **102.C36 — A shown parent can still be retargeted between gather and visit (R1).**
    *Surface:* `receive.rs` checks `ShownParent` when the spec is gathered, but the root is
    visited and walked through the written path, possibly pumps later. *Fix:* carry
    `ShownParent` into the root and check it again when the root is visited (and before its
    children are walked); a mismatch fails the spec with the uniform `ENOENT`.
    *Verification:* a test that retargets the link after gather and before the visit (a large
    first spec, or a one-step budget). *Scheduling:* this task, next. *Done (2026-12-20):*
    `Traversal` roots carry `ShownRoot { kind, parent }`; just before a shown root's identity
    is recorded, its parent is canonicalised again (one budget step) and compared by
    `parent_is_as_shown`, shared with the gather check, which now also refuses a parent that
    resolves under a refused prefix. The walk still uses the written path (a canonical walk
    would need a separate wire prefix on every entry); the remaining window is between this
    check and the visit's `symlink_metadata`. A unit test (one-step budget) and an
    integration test (a 5,000-file first spec) both fail with the check disabled.
  - **102.C37 — Directory keys: Windows case folding, a link swap, inode reuse (R2, R8,
    R9).** *Surface:* `fs_write.rs` `path_hash` lowercases with Unicode rules, which NTFS
    does not use (KELVIN SIGN lowercases to `k`), and per-directory case sensitivity exists,
    so a client can make two different folders share a key; `directory_key` follows links.
    *Fix:* hash the canonical path text unchanged (a case mismatch then falls on the safe
    side, treated as existing); take the key with `symlink_metadata` and give no key to a
    link; document inode reuse (a directory the session made, deleted and its inode reused
    by a new one, can count as created; a directory that existed before the session never
    can) next to the key. *Verification:* the `path_hash` test expects case-only spellings
    to differ; a unit test that a link gets no key. *Scheduling:* after 102.C36. *Done
    (2026-12-20):* `path_hash` hashes the canonical text unchanged under the process-wide
    `RandomState`; `directory_key` uses `symlink_metadata` on every platform, so a link swapped
    in after `canonicalize` gets no key; inode reuse is documented on `DirectoryKey`. Tests:
    case-only spellings differ; a link and a file get no key.
  - **102.C38 — One pump can fail up to 10,000 data requests in a row (R13).** *Surface:*
    `session.rs` `DataStep::Silent => continue` has no per-pump bound; at `q=2` each may be
    an `open()`. *Fix:* count silent steps in the pump and yield after a named bound.
    *Verification:* a test with many failing requests at `q=2` that counts yields.
    *Scheduling:* after 102.C37. *Done (2026-12-20):* `MAX_SILENT_STEPS_PER_PUMP` (64; each
    may open and stat the old file, so about a hundred filesystem calls per pump, as one
    listing step) ends the pump with `Yielded`; the next pump resumes from the queue. Test:
    1,000 silent failures yield 15 times. The other loops over client-supplied counts were
    checked and are bounded: listing job phases, the failure and entry skips at `q=2`
    (in-memory, capped by the listing caps), the data job's phase changes, and refusals (one
    per command). Callgrind unchanged.
  - **102.C39 — Merge and wording leftovers (R3, R10, R11, R12).** *Fix:* delete the now
    unused `OscRawBody` and its test; state the transient reallocation peak (about 48 bytes
    per entry while a signature table grows or shrinks) next to the signature worst case in
    `KITTY_PROTOCOL_REFERENCE.md`; reflow the ragged comments (`state/internal.rs`,
    `file_transfer/mod.rs`, the reference near the exit note); the `deliver_consent` doc
    names the clipboard-read settling. *Scheduling:* after 102.C38. *Done (2026-12-20):*
    `OscRawBody` and its test deleted (no other use); the reference states the transient
    peak; the three comments reflowed; `deliver_consent` names the clipboard settling.
  - **102.C40 — Benchmark robustness (R4–R7).** *Fix:* `receive_serve` builds its request in
    the wire form or is Unix-only like the rsync IDs; it asserts the served bytes equal the
    file; `chunk_parse` asserts once that the packet is accepted; `Rig::replies` pumps until
    nothing is deferred and no retry is due. *Scheduling:* after 102.C39. *Done
    (2026-12-20):* a data request must name the path as the listing reported it (absolute),
    and no Windows wire form is available to the rig, so `receive_serve` is Unix-only like
    the rsync IDs (skill row updated); it asserts the served bytes equal the file;
    `chunk_parse` checks once that the measured packet, followed by the rest and `finish`,
    commits the file; `Rig::replies` stops only on an empty drain with no immediate retry
    due (output waits only while a packet is held, which keeps the retry at zero), with a
    panicking safety cap.
- **Interaction review after merging `main` (2026-12-20).** A `reviewer` checked file transfer
  against Task 104 (OSC 66) and Task 197 (pane-close teardown) at `8d19fd9b`; findings R1–R3, none
  blocking. OSC caps, oversize and CAN/SUB signalling, handler dispatch, deferred bytes, the
  child-exit finish, 197's drain mode, the reply path and consent were found sound.
  - **102.C41 — Two interactions have no test (R1, R3).** *Surface:* closing a pane with a
    transfer in flight returns from the PTY thread without `finish_before_pane_ends`; cleanup
    then relies on drop order (staged temporary files deleted when the emulator drops, prompts
    removed by `drop_closed_pane_prompts`, the writer ending when the last sender drops). And no
    test puts OSC 66 output behind a held delta. *Fix:* tests only. A `gui/pty.rs` test that
    stages a file, holds a delta, drops the input channel, joins the PTY thread, and asserts the
    temporary file is gone and the thread returned; a `tests/file_transfer.rs` test that feeds a
    held delta, then an OSC 66 block and a combining mark, and asserts nothing is drawn while held
    and both land in order after it. *Scheduling:* this task, next. *Done (2026-12-20):* tests
    only, all passing against the merged code (20 runs each). In `gui/pty.rs`, the real consumer
    thread with the input sender dropped: one over a held large delta (whether the paced retry
    finishes the delta first varies, and the assertions hold either way since nothing commits
    without `finish`) and a deterministic one over a half-received plain file. Both assert the
    thread exits, `reader_shutdown` is raised, no temporary file is left and the destination is
    untouched. In `tests/file_transfer.rs`, an OSC 66 block and a combining mark behind a held
    delta are not drawn while held and land in order after it (rows 0 and 1 read `X` plus
    U+0301, cursor at column 2).
  - **102.C42 — A child exit with the pane set to close leaves the reader unaware (R2;
    unverified, predates 102 and 197).** *Surface:* `gui/pty.rs`, the child-exit Close branch,
    returns without storing `reader_shutdown`; a background job still writing to the terminal
    then makes the reader's send fail as `Anomalous` (an `error!` log) instead of draining.
    *Fix:* store `reader_shutdown` before both Close-policy returns; test with a child that exits
    while a background job keeps writing. *Scheduling:* Task 199 (Wakeable PTY Reader,
    v0.13.4), which owns the reader's shutdown; not a file-transfer change.
- **PR #673 CI and review (2026-12-20).**
  - **102.C43 — Tests that assumed Linux (CI: 9 on macOS, 9 on Windows).** All 18 were test
    assumptions; no production change. macOS: the temporary directory sits under the `/var`
    link (tests now use a canonical home), `/proc` is Linux only, APFS refuses non-UTF-8 names,
    the 1,024-byte path limit and the 1,023-byte link-target limit. Windows: rsync is never
    offered (no link count), so held-delta and rsync expiry tests are `cfg(unix)`; a test sent a
    native `C:\` path instead of the wire form; control characters cannot be in a name; and a
    test used `canonicalize`'s verbatim `\\?\` path, which has no wire form (production strips
    it; a portable pure-function test now pins that). Every gate carries its reason; the Linux
    assertions are unchanged. *Done (2026-12-20).*
  - **CodeRabbit review (19 threads, 3 review-body items).** Verified by a `reviewer` against
    the code, the spec and these rulings. The entries below fix them; the threads on the
    same-user race (directory swapped mid-walk, staged writes and directory metadata after a
    swap) are covered by R102.35 and answered by its amendment in 102.C52.
  - **102.C44 — A malformed packet is dropped without failing the transfer.** *Surface:* a
    5113 body with a bad enum (`zip=gzip`) becomes `KittyFileTransferMalformed`, which the
    handler only logs; with `q=2`, data `A`, a malformed data `B`, then `end_data` `C` and
    `finish` commit `AC` over the destination. *Fix:* the handler fails every open file of the
    pane, as for CAN/SUB and oversize (C6/C10: nothing is completed from the packets that
    remain). Differs from kitty, which logs and goes on; recorded in the reference. *Test:* the
    sequence leaves an existing destination untouched; a valid three-packet file still lands.
    *Scheduling:* this task. *Done (2026-12-20):* the malformed arm fails the open
    files with `EINVAL:Packet lost`; the reference lists it as differing from kitty.
  - **102.C45 — Commit ordering and duplicate hard links.** *Surface:* directory metadata is
    applied deepest-first by lexical depth, so an in-HOME alias (R102.35) can put a parent
    before its real child, and a mode of `000` then blocks the child's metadata; two hard-link
    entries to one destination leave a `.freminal-ft-*` name, because POSIX `rename` between two
    links to one inode does nothing. *Fix:* sort by canonical depth; skip a hard link whose
    canonical destination was already linked in this commit. *Tests:* the aliased pair gets the
    child's mode and mtime; two hard links to one destination leave no staged name.
    *Scheduling:* this task. *Done (2026-12-20):* both tests fail without the fix.
  - **102.C46 — Listing: drive-relative link targets, buffered names, unreadable roots.**
    *Surface:* a Windows link target `C:` (drive-relative) becomes `/C:`, the drive root;
    directory names buffered by the walk are not charged to the listing budget, so the stated
    64 MiB worst case does not hold (up to about 28 MB more per session); a requested directory
    that cannot be read is listed as empty and complete. *Fix:* refuse a bare `X:` link target;
    charge buffered names to the budget and cut the directory when the charge fails, as the
    entry cap does; fail a requested root whose `read_dir` fails (kitty refuses an unreadable
    root), keeping kitty's silence for unreadable directories inside it. *Tests:* the `C:` row
    refused and `C:\` kept; peak charge stays within a small budget during the walk; a
    `chmod 000` root fails while an empty root lists as complete. *Scheduling:* this task.
    *Done (2026-12-20):* names are charged their text plus a name-list slot; the text is
    released as each is visited and the slots when the directory ends or the walk stops.
  - **102.C47 — Two bools in `send.rs`.** `Inflater.ended` and the two bool parameters of
    `count_staged` become named enums (`freminal-state-representation`). *Scheduling:* this
    task. *Done (2026-12-20):* `InflateEnd` and `Staging`.
  - **102.C48 — Wakes after output resumed outside the output path.** *Surface:* an input that
    does not request a repaint can finish a held packet in the activity pump, which discards the
    resumed-output signal, so the GUI is not woken; a consent withdrawal forwarded after a
    policy change is not woken either; the paced retry does not re-arm the idle deadline after
    applying output, so resumed output that starts a synchronized update can leave drawing
    suppressed. *Fix:* return the pump's work to `post_event` and request a repaint when output
    resumed or commands were forwarded; recompute the idle arming after retry-driven output.
    *Tests:* both cases, and a reply-only pump stays quiet. *Scheduling:* this task.
    *Done (2026-12-20):* `PumpWork` returns the pump's work and `repaint_after_pump` upgrades
    only `NotRequested`; one `rearm_after_publish` serves the output paths and the retry arm.
  - **102.C49 — Policy and password changes as two events.** *Surface:* a config change sends
    the host capabilities and then the bypass password; a PTY read parsed between them can see
    `ask` with the old password. *Fix:* send the password first, so every interleaving refuses or
    prompts. *Test:* the order of the two events. *Scheduling:* this task. *Done (2026-12-20).*
  - **102.C50 — The Settings password editor has no tests.** Headless tests for entering,
    replacing and clearing the password, re-syncing after reload or reset, and Apply.
    *Scheduling:* this task. *Done (2026-12-20):* driven through real pointer and key events.
  - **102.C51 — Fuzz harness false positive.** *Surface:* `file_transfer_wire` asserts a name
    of 16 or more bytes is absent from the command's Debug text, but the name
    `compression: None` matches a static field. *Fix:* compare the Debug text of two commands
    that differ only in an equal-length name; commit the reproducer under `fuzz/regressions/`.
    *Scheduling:* this task. *Done (2026-12-20):* reproducer
    `fuzz/regressions/file_transfer_wire/name-text-matches-a-debug-field` fails the old harness
    and passes the new one.
  - **102.C52 — Docs, and R102.35 amended to the whole same-user race.** The remote ssh
    examples escape the tilde (`\~/`) so the remote shell does not expand it; step 6 of 102.21
    names `~/ft-in/t/big.bin` (as run, it may not have exercised download deltas); the fuzz
    claim limits "in memory" to `file_transfer_wire` and `rsync_delta` (`terminal_state` still
    needs the sandbox); the home-manager option no longer says to edit the generated read-only
    `config.toml`. R102.35 is amended (below) and stated in the reference; the doc comment of
    `apply_directory_metadata` stops overclaiming, and it compares the opened directory with the
    identity recorded when the session made it (C33), skipping metadata when they differ.
    *Scheduling:* this task. *Done (2026-12-20):* the opened directory's identity is looked up in
    the session's set of directories it created (a swap between two of them is the same-user
    race of R102.35); the walk's module doc says the shown-parent check is made at the roots.
  - **102.C53 — Cap on queued session replies (Q102.11).** *Fix:* per-session caps on queued
    `ReplyItem::Reply` items, 1,024 items and 1 MiB (named constants, as `MAX_QUEUED_REFUSALS`),
    charged at push and released at take, in both directions; consecutive `PROGRESS` replies for
    one file merge into the latest; overflow ends the session through the one drop path with no
    reply. *Tests:* a blocked reader with repeated duplicate `fid`s (send) and repeated refused
    data requests (receive) stays bounded and ends at the cap; 1,023 and 1,024 items, and the
    byte cap minus and plus one, at the boundary; ordering below the caps unchanged; `PROGRESS`
    merging. *Scheduling:* this task, after 102.C52.
    *Done (2026-12-20):* `reply_cap.rs` (`MAX_QUEUED_REPLIES`, `MAX_QUEUED_REPLY_BYTES`); bytes are
    the serialised reply, measured once at push; streamed items never enter the queue and are not
    counted; after one refusal the session's queue takes nothing more, so nothing slips in out of
    order; overflowed sessions end through `end_session` after every entry point that queues
    replies. Transfer benchmark against `4fa9ac95`, alternated on core 10: every row within
    noise (`send_plain` −0.6%, `send_zlib` +0.3% to +2.5%, `receive_serve` and `chunk_parse`
    ±1%).
  - **102.C54 — The config file's mode (Q102.12).** *Fix:* on Unix `save_config` creates a new
    file with mode `0600`; an existing file is tightened to `0600` only when the saved config
    holds `kitty_file_transfer_password`, never through a symlink (checked with
    `symlink_metadata`), and a mode change that fails is logged at debug level without the path
    and does not fail the save. Other platforms unchanged. *Tests (Unix):* a new file is `0600`;
    an existing `0644` file without a password stays `0644`; with a password it becomes `0600`;
    a config path that is a symlink keeps its target's mode and the save succeeds.
    *Scheduling:* this task, after 102.C53.
    *Done (2026-12-20):* `freminal-common/src/config_write.rs` (crate-private); the existing
    file is tightened on its open handle after an identity check against the path, before the
    text is written, so a password never sits in a file others can read. `save_config` is the
    only writer of the config file. Changelog fragment `config-file-private.toml`.
  - **102.C55 — The review fixes moved the parser's codegen (callgrind against `aefa0094`).**
    *Surface:* after C44–C47, with no parser source changed, the default release profile (16
    codegen units) put `push_to_limit` together differently: the OSC path's
    `outcome != ParserOutcome::Continue` became an out-of-line derived `eq` plus drop glue per
    byte (osc +4.9% Ir), and the ascii path gained register-allocation code with no source line
    (+1.9% Ir). With `codegen-units=1` main and HEAD are flat (ascii ±0, osc −0.5%), so this is
    partitioning, bisected to `e57d1ddd`. *Fix:* the two enum comparisons in the parser
    (`ansi.rs`, `ansi_components/osc.rs`) use `matches!`, which needs no call or temporary
    whatever the partitioning. *Result:* default-profile Ir against `aefa0094`: osc +0.7%,
    ascii +1.85%, pty_read +1.9%, cjk +0.8%, emoji +0.9%, reply +0.7%, sgr −0.5%,
    default_modes −1.4%; all under 2%. Timed on the default-feature build that ships (the
    criterion benches build the crate with `test-utils`, a different compile, and were noisy
    in both directions): raw parse +3.6%, `handle_incoming_data` ascii +0.8%, osc −3.7%, best
    of four alternated runs on core 10 at PSI 0.00; all under 5%. *Done (2026-12-20).*
  - **102.C56 — Final review of the PR #673 round (R1–R6, none blocking).** *R1:* the C48
    tests call the helpers directly, so removing either call from the consumer loop would pass
    them; move the retry arm's work and the post-event repaint decision into functions the loop
    calls, and test those (a retry that applies a deferred `?2026h` arms the idle deadline; a
    non-repainting input whose pump resumes output requests a wake). *R2:* the hard-link dedup
    claims a destination before its target is found, so a first link to a missing target blocks
    a valid second one; claim it only once the target is found. *R3:* the canonical-depth
    ordering test proves nothing as root; detect root and say so, as the unreadable-root test
    does. *R4:* the reference's same-user bullet sits under the receive direction but covers
    both; move it to the trust-boundary list and reflow the long budget line. *R5:* a file that
    appears between the check and the create is written without tightening; when saving a
    password, tighten whenever the path is not a link (the identity check stays). *R6:* the
    home-manager text adds that Settings Apply saves the whole merged config into the file it
    loaded, so a password from a `FREMINAL_CONFIG` file is copied into a writable `config.toml`
    (made owner-only). *Scheduling:* this task. *Done (2026-12-20):* R1: `BatchPublisher::publish`
    is the body of `post_event` and `after_paced_retry` the retry arm, so the loop keeps only the
    proxy call and assignments; the tests drive those functions and fail when the upgrade or the
    re-arm inside them is removed (a wake cannot be observed from a thread test, since the repaint
    proxy needs a real event loop). R2–R5 as written. R6: Settings Apply saves the merged config to
    `--config` or the user `config.toml`, not to the `FREMINAL_CONFIG` file; under the home-manager
    module Settings is read-only (`managed_by`), so no save happens, and the option text says so.
  - **CodeRabbit's second review (against `73cfab4b`).** Four new threads, two follow-ups on
    threads answered in the first round, and one outside-diff item.
  - **102.C57 — A password saved into a file that is not private is silent.** *Surface:* a
    config path that is a symlink to a `0644` file, or a mode change that fails, saves the
    password into a file others can read, as the Q102.12 ruling intends (never change a mode
    through a link, never fail the save). *Fix:* keep the ruling; after the write, when the
    config holds a password and the opened file grants group or other access, log one `warn!`
    without the path. *Test:* the link case warns, a private file does not (log capture).
    *Scheduling:* this task. *Done (2026-12-20):* tested through the decision function
    `password_is_exposed` (the crate has no log capture).
  - **102.C58 — Hard links resolve their target by path.** *Surface:* `landed.files` maps a
    `fid` to the path it landed at, and each link is made from that path when its turn comes, so
    an earlier link that replaced the path redirects a later one (`put a`, `put b`, link `h1` at
    `a` to `b`, link `h2` at `c` to `a`: `c` gets `b`'s content), and two links can rename one
    inode over another name and leave a staged name (`h1` at `a` to `b`, `h2` at `b` to `a`).
    *Fix:* keep each target's identity: first make every link as a staged name in its
    destination's directory while each landed path still names its own file, then rename them
    into place in order; a staged name whose destination already is that file is deleted
    instead of renamed. *Tests:* both reproducers (content by identity, no staged name left), and
    the existing hard-link tests unchanged. *Scheduling:* this task. *Done (2026-12-20):* `stage_hard_link` and
    `land_staged_link`; both reproducers fail on the old order. Windows renames replace, so a
    same-file destination leaves no name there either (not run on Windows).
  - **102.C59 — The overflow test does not overflow.** *Surface:* the test of the session ended
    at the cap went through the duplicate-`send` path, which removes the session itself, so it
    passes if `end_overflowed` stops withdrawing the prompt. *Fix:* push the 1,025th reply through
    the real reply path, run `end_overflowed`, assert the session ended and the prompt was
    withdrawn; keep the duplicate-start case as its own test. *Scheduling:* this task. *Done
    (2026-12-20):* both fail without the withdrawal.
  - **102.C60 — The ordering test's early return skips the metadata assertions.** *Fix:* the
    parent's and child's mode and the child's mtime are asserted unconditionally; only the
    check that the order mattered is skipped when the process can read a mode-`000` directory.
    *Scheduling:* this task. *Done (2026-12-20):* every assertion is unconditional; as root the
    test still runs and simply does not prove the order (commented).
  - **102.C61 — An iteration error in a requested directory is only logged.** *Surface:* a
    `ReadDir::next` error while listing a requested root ends its entries silently, so the
    request succeeds with entries left out. *Fix:* fail the requested root as a `read_dir`
    failure does (uniform reply); the nested case stays silent (kitty parity, accepted). *Test:*
    through a fault-injection seam on the walk's directory reader if no real error can be
    produced. *Scheduling:* this task. *Done (2026-12-20):* `DirReader` with a `cfg(test)` fault set;
    frames carry `FrameOrigin`; a failed requested root gives back its charges and is failed.
  - **102.C62 — A config parse error can print the transfer password (outside the diff).**
    *Surface:* `ConfigError::Parse` and `ConfigError::ParseStr` keep `toml::de::Error`, whose
    display includes the offending source line; a line holding `kitty_file_transfer_password`
    (an inline `[security]` table, or an invalid password value) reaches stderr at startup and
    the log and an error toast on reload. *Fix:* render parse errors with the parser's message
    and the line and column, never the source text, and make sure no deserialisation message
    echoes the password. *Test:* an invalid `kitty_file_transfer` next to a password in an
    inline table, and an invalid password value: the rendered error has the position and no
    password. *Scheduling:* this task. *Done (2026-12-20):* `ParseDetail` (message, line, column);
    the password deserialiser's error is a fixed text (serde's quoted the value). The inline-table
    test uses `allow_window_ops = "bogus"`, since a bad `kitty_file_transfer` loads leniently.
  - **102.C63 — The listing budget bounds what is charged, not all memory.** *Surface:* each
    buffered name is charged its text and one slot, but the name list can hold spare capacity,
    so the reference's "worst case is that 64 MiB budget" overstates. *Fix:* say the budget
    bounds the bytes charged (path text and fixed per-entry and per-name costs); allocator and
    spare capacity come on top. No code change unless one is trivial. *Scheduling:* this task. *Done
    (2026-12-20):* wording only.
  - **102.C64 — Final review of the second-review fixes (R1–R7, none blocking).** *R1:* the C61
    test fails the first read, when nothing is charged yet, so deleting the frame's refund still
    passes; let the fault fire after a number of successful reads and assert the held budget, no
    pending names, and the failed root. *R2:* a doc link still names `replace_with_hard_link`;
    point it at `stage_hard_link` and `land_staged_link`. *R3:* the same-file guard in
    `land_staged_link` cannot be reached from `make_hard_links` (its dedup and own-target check
    come first); say it is defensive and unit-test it directly. *R4:* test a column after
    non-ASCII text. *R5 (layouts):* `LayoutError::Parse` still keeps `toml::de::Error` with its
    source line, and a layout's `env` values can hold secrets; render it as C62 does. *R6:* a
    missing blank line between tests. *R7:* the `make_hard_links` doc gives the old reason for
    the dedup. *Scheduling:* this task. *Done (2026-12-20):* the fault fires after a count of good
    reads (`ReadFault::After`) and the test fails without either refund; `ParseDetail` is shared
    with `LayoutError::Parse`; the column test counts characters.
  - **102.C65 — Parse messages quote the failing key's own value (R5; maintainer).** serde's
    and toml's messages quote the value that failed (``unknown variant `bogus` ``), so a password
    typed into the wrong key would be shown in the error. Only the password key's own message is
    fixed (C62). *Scheduling:* decided by Q102.13. *Closed (2026-12-20): declined* under the
    maintainer's ruling on Q102.13.
  - **Q102.13 — Redact every value in config parse messages? (maintainer).** *Recommendation:*
    no. The quoted value is what makes the message useful, the message is shown only to the
    user locally (stderr, the log, a toast), and the password key itself never echoes. If the
    maintainer wants it, replace quoted values in the message with a fixed marker (C65, this
    task).
    *Ruled (2026-12-20, maintainer):* no change. The quoted value is what makes a typo findable,
    the message is shown only locally, the password key never echoes its value, and C62 already
    dropped the source line from every parse error. C65 is closed as declined.
  - **CodeRabbit's third pass (against `d4a753b0`).** Three small items.
  - **102.C66 — The listing-caps paragraph still opens with "capped at 64 MiB".** *Fix:* say the
    budget caps the bytes charged, consistent with the worst-case sentence (C63). *Scheduling:*
    this task. *Done (2026-12-20).*
  - **102.C67 — The duplicate-start test's comments describe an overflow.** *Fix:* say the
    duplicate `send` ends the session directly (no reply queued). *Scheduling:* this task. *Done
    (2026-12-20).*
  - **102.C68 — A hard link to a file replaced at its own path links to the replacement.**
    *Surface:* two regular files land at one path in order, so the later replaces the earlier
    (by design); a hard link to the earlier `fid` then links to the later file. kitty does the
    same (it resolves `fid:` to the target's current path when it links); the spec is silent.
    *Ruled (2026-12-20, orchestrator):* follow kitty. The spec is silent, kitty's observable
    behaviour breaks the tie, and there is no trust-boundary reason to differ: both files come
    from the same sender in the same consented session, so linking whatever landed at that path
    exposes nothing new. *Fix:* no behaviour change; a regression test pins it as a deliberate
    choice (two regular files to one destination, then a hard link to the first `fid` links the
    second file, no failure, no staged name). C58's staging order is unaffected and its tests
    stay. *Scheduling:* this task. *Done (2026-12-20):* test
    `a_hard_link_to_a_file_a_later_file_replaced_at_its_path_links_the_later_file`; the reference's
    hard-link bullet says so; `commit.rs` unchanged. A failed hard link of any kind is the uniform
    session-level `EIO:Failed to commit`.
  - **Q102.11 — Cap on queued session replies (CodeRabbit 4995004036; maintainer).** After
    consent, a client that stops reading and keeps sending duplicate `fid`s (send) or refused
    data requests (receive) grows `SessionReplies` without limit, about one byte per byte
    written; streamed `PROGRESS` at `q=0` grows the same way. *Recommendation:* cap queued replies
    per session at 1,024 items and 1 MiB (as `MAX_QUEUED_REFUSALS`), coalesce consecutive
    `PROGRESS` for one file, and on overflow end the session through the one drop path with no
    reply. *Scheduling:* 102.C53, this task, once answered.
    *Ruled (2026-12-20, maintainer):* accepted as recommended, with boundary tests at both caps
    and named constants.
  - **Q102.12 — The config file's mode (CodeRabbit review body; maintainer).** `save_config`
    (Settings Apply) writes the file with the default mode (often `0644`), and it can now hold
    `kitty_file_transfer_password`. *Recommendation:* create new files `0600`, and tighten an
    existing file to `0600` only when it holds a password. *Scheduling:* 102.C54, this task, once
    answered.
    *Ruled (2026-12-20, maintainer):* accepted, with one addition: changing the mode never
    follows a symlink and never fails the save. If the config path is a symlink (home-manager
    links it into the read-only store) or the mode cannot be changed, it is left as it is and
    logged at debug level, without the path. Unix only; elsewhere the mode handling does nothing.
- **Transfer benchmark (2026-12-20).** None existed. `benches/file_transfer_benches.rs`,
  group `bench_file_transfer`, drives the protocol through `handle_incoming_data` with a
  temporary home (4 MiB files, 4096-byte packets, setup untimed). First run (core 10, ASLR
  off, PSI 0.42): `send_plain` 57.1 ms (70 MiB/s), `send_zlib` 34.2 ms, `receive_serve`
  2.87 ms, `rsync_signature` 1.27 ms, `rsync_delta_apply` 2.02 ms, `rsync_delta_generate`
  5.14 ms, `chunk_parse/4096` 45.8 µs. Rows added to the `freminal-bench-table` skill.
  - **102.C35 — A send's data packets cost about 50 µs each in the general OSC parser.**
    *Surface:* callgrind of the bench puts about 60% of instructions in
    `AnsiOscParser::push`, `FreminalAnsiParser::push_to_limit` and
    `ansiparser_inner_osc` (per-byte work over the 5.5 KB base64 body), and 7% in
    `base64::decode`. File-transfer code itself is a few percent. *Impact:* sends run at
    about 70 MiB/s; every long OSC payload (graphics, OSC 52, OSC 5522) pays the same per-byte
    cost. *Fix:* in the OSC string state, scan for the terminator (BEL, ESC, the C1 ST/CAN/SUB
    the parser honours) in bulk and append the run at once, keeping the size cap and every
    abort rule. *Verification:* the parser's tests and fuzz-replay unchanged; the `osc`
    callgrind mode and `chunk_parse` improve; no other mode regresses past the gate.
    *Scheduling:* not in this task: it changes the shared hot parser, outside the file
    transfer scope, and is a performance change with its own gate. *Moved to Task 196*
    ("OSC Parser Bulk Terminator Scan", `PLAN_VERSION_130_4.md`, v0.13.4; 2026-12-20).
- **After the merge (2026-12-21).** Found through fredsystems/nixos#3405, which moved its
  freminal input to `8c39d9de` (this task's merge) and could not build the package.
  - **102.C69 — Two tests set setuid on a file, which the Nix build sandbox refuses.**
    *Surface:* the package's `doCheck` runs the test suite inside the Nix build sandbox, and
    two tests seed a file with mode `0o4755`/`0o4751`:
    `fs_read::tests::permissions_and_modification_time_are_read_from_the_file` and
    `tests/file_transfer.rs::setuid_and_setgid_are_never_set_and_sticky_is_kept`. On Linux the
    sandbox's seccomp filter answers `EPERM` to a chmod that sets setuid or setgid; on macOS the
    bit does not stay set. *Impact:* `nix build .#freminal` failed on every system, so no flake
    consumer could update. *Why CI missed it:* no job built the Nix package. The `test` matrix
    runs on the runner, where setting setuid on one's own file is allowed. *Fix:* test only.
    Each filesystem test uses a mode without setuid, setgid or sticky (`0o751`; the replaced
    setuid file is dropped from the integration test), and reading the special bits is proved
    on the mode itself. Two existing computations were named for that, with no behaviour
    change: `fs_read::unix_permissions` (the mode-to-listing mask, beside `windows_permissions`)
    and `fs_metadata::applied_bits` (the mask both a client's mode and a replaced file's mode
    pass through). New tests:
    `unix_permissions_keep_setuid_setgid_and_sticky_and_drop_the_file_type` and
    `a_replaced_files_setuid_and_setgid_are_not_passed_on_and_sticky_is`, each shown to fail
    when its mask is changed. A `--no-fail-fast` sandbox build found no other failing test.
    *CI:* a new `nix-build` job in `ci.yml` (ubuntu-latest and macos-latest) runs
    `nix build .#freminal --print-build-logs`, which includes `doCheck`, and is listed in
    `CI Success`. *Scheduling:* this task, after its merge. *Done (2026-12-21).*

## Task 146 — Kitty Clipboard (OSC 5522) (v0.13.3; decomposed 2026-12-18, complete 2026-12-20)

**Goal.** Implement OSC 5522 as released in kitty 0.51.1 (`docs/clipboard.rst` at tag
`v0.51.1`, read in full on 2026-12-18, together with master and the ancillary paste-events
specification). The task also hardens OSC 52.

**Activated on 2026-12-18 (maintainer: decomposed, not started).** Branch
`task-146/kitty-clipboard`, one pull request against `main`. It starts after 102 Phase 0 has
merged (see "Execution model for Tasks 104, 102 and 146"). Recon against `c48f6180` found:

- **No OSC 5522 code exists.** The sequence falls to `warn_unknown_osc`. DECRQM `?5522` reports
  "not recognised" (`Mode::UnknownQuery`, `mode.rs`).
- **OSC 52** (`ansi_components/osc_clipboard.rs:21`, `terminal_handler/osc.rs:211`, `:283`):
  - The selection is passed through opaquely and defaults to `c`. Every write lands on the
    regular clipboard (`ViewportEffect::CopyText`, `viewport_effects.rs:142`), and every query
    reads it (`clipboard_reads.rs:342`).
  - Data is decoded leniently and converted with `from_utf8_lossy`, so it is not binary-safe.
  - Empty data takes the "missing or invalid payload" arm, so it cannot clear the clipboard.
  - A selection of `0`–`7`, or an all-digit payload of at most 65535, tokenises as
    `AnsiOscToken::OscValue` and is lost. The selection falls back to `c`, and the payload is
    treated as missing. This is a pre-existing bug, fixed in 146.3.
  - Replies are already handler-framed (`write_gui_reply`, `pty_writer.rs:232`, Task 130).
- **`freminal-clipboard` handles text only.**
  - `Clipboard::{set_text, request_text}` take no MIME type.
  - The Wayland guest offers and reads only text types (`wayland/source.rs:37`,
    `wayland/offer.rs:35`), but it already lists an offer's MIME types internally
    (`CurrentOffer::mime_types`, `offer.rs:154`). Its read limits are 64 MiB, a 2 s stall and
    60 s in total.
  - arboard 3.7 is used for text only, with PRIMARY on Linux.
- **GUI-to-PTY reads.**
  - `GuiReply::Clipboard` carries one OSC 52 reply.
  - The reply queue (1024 messages, 4 MiB) drops on overflow, so a multi-megabyte read needs the
    paced stream from 102.3.
  - `MAX_OUTSTANDING_VIEWPORT_BYTES` (16 MiB, `gui/pty.rs:998`) would drop a large clipboard
    write on its way to the GUI.
- **Consent (Task 133).** `ConsentProtocol::Clipboard { operation, location, name }` exists. The
  prompt names the tab and pane by position, and shows the program-supplied name on a separate
  "not checked" line (133.7 R3).
- **Policies.** `[security] allow_clipboard_read: bool` (default `false`) and
  `allow_clipboard_write: ClipboardWritePolicy` (default `ActivePane`) cover OSC 52 only.
- **Logs.** The 186.C4 fix redacts OSC 52 and 5522 in the trace ring. Recon did not see it touch
  `osc_clipboard.rs`'s bounded raw-body `debug!` line, so that line is fixed here (146.3) unless
  the merged fix already removed it.

**Stub decisions kept and corrected.**

- **Kept:**
  - The goal list: `type=read|write|wdata|walias`, `mime`, `loc=primary`, `id`, `pw`/`name`;
    strict padded base64; chunks of at most 4096 raw bytes; `DONE` and the error statuses;
    listing (`.`) with no prompt; the prompt with session allow-lists.
  - The backend finding: arboard cannot carry arbitrary MIME types, so the backends are a
    dependency decision (Q146.1).
  - The protocol state machine on Task 129's foundations, and consent through Task 133.
  - The OSC 52 hardening items, including PRIMARY through `SelectionKind::Primary`.
  - The `?5522` gate. Paste events stay TENTATIVE until the maintainer signs off (Q146.2).
  - The re-audit's two unreleased requirements (CU1, CU2).
- **Corrected:**
  - *"`EFBIG` at ≥64 MB."* The spec says the terminal must accept at least 64 MB, so `EFBIG` is
    for writes over the terminal's own cap. That cap is set to 64 MiB (Q146.4).
  - *"Error statuses (`EINVAL`, `ENOSYS`, `EPERM`, `EBUSY`, `EFBIG`)."* The write side also has
    `EIO`. Reads have only `ENOSYS`, `EPERM` and `EBUSY`, and an invalid read is ignored rather
    than answered.
  - *The `?5522` gate is not only about paste events.* The spec makes DECRQM `?5522` the way
    programs detect OSC 5522 itself ("A Ps value of 0 or 4 means the mode is not supported").
    Without the mode, a conformant OSC 5522 cannot be discovered (Q146.2).
  - *"The program name shown in the permission prompt must not be program-controlled"* (CU2).
    Today's prompt already identifies the requester by tab and pane position and labels `name`
    as unchecked. Whether that meets CU2 is Q146.7.
  - *R141.1 left `?5522` out of the bare XTSAVE set* because it was unimplemented. kitty's set
    includes it, so 146.15 adds it.

**Design (orchestrator; the parts a question can change name the question).**

- **Types and parser.** Types go in a new `freminal-common/src/buffer_states/kitty_clipboard.rs`:
  `ClipboardPacketType::{Read, Write, WData, WAlias}`, `ClipboardLocation` (shared with Task
  133's type), a sanitised `RequestTag` for `id`, and `MimeType` (validated, capped at
  `MAX_MIME_TYPE_BYTES = 256`). The parser goes in a new `ansi_components/osc_kitty_clipboard.rs`.
  The handler is a new `terminal_handler/kitty_clipboard.rs`.
- **Writes are assembled on the PTY thread:**
  - Each MIME type's payload is decoded across packets by a strict streaming decoder: padding is
    allowed only at the end of the concatenation (`StreamDecoder` with a strict end check).
  - The total is capped at 64 MiB (Q146.4).
  - The whole write is handed to the GUI as one `WindowManipulation::SetClipboardContent`. That
    message is admitted outside the viewport byte budget, one per pane at a time.
  - The GUI applies the write policy (Q146.5) and replies with a typed `GuiReply`.
- **Reads.**
  - The PTY thread decides whether to prompt: the MIME list never prompts; a read allowed for the
    session, or one carrying the paste-event one-time password, does not prompt; every other read
    prompts.
  - The GUI performs the read and returns the bytes as a typed `GuiReply`.
  - The handler emits `OK`, then `DATA` chunks, then `DONE`, through the paced stream (102.3).
  - One read per pane is in flight at a time; a second one gets `EBUSY`.
- **Session allow-list.** It is per pane, held as SHA-256 digests of passwords, compared in
  constant time, and kept for the pane's life (Q146.9).
- **Backends.** `freminal-clipboard` gains a MIME layer beside the text API, which stays
  unchanged. Each backend reports its capability truthfully, as `MimeSupport::{TextOnly, AnyMime}`
  through `HostCapabilities`. A text-only backend answers reads of non-text types by omitting
  them, and refuses writes it cannot carry with `EIO` (R146 from 146.1 may refine this).

**Requirement map (kitty 0.51.1 and master, plus the ancillary paste-events spec of 2026-08-04).**

| Req  | Section          | Requirement                                                                                                | Covered by             |
| ---- | ---------------- | ---------------------------------------------------------------------------------------------------------- | ---------------------- |
| CE1  | Format           | `OSC 5522 ; metadata ; payload ST`; metadata `:`-separated `key=value`; payload base64                     | 146.10                 |
| CE2  | Encoding         | Payloads and `mime`/`name`/`pw` use standard padded base64; invalid input rejected, never skipped          | 146.10, 146.12         |
| CE3  | Encoding         | An invalid write aborts with `EINVAL`; an invalid read is ignored                                          | 146.12, 146.14         |
| CE4  | Encoding         | Split `wdata`: the concatenation is decoded; a single packet need not be a multiple of 4                   | 146.12                 |
| CR1  | Read             | `type=read` with a base64, space-separated MIME list; `loc=primary` reads the primary selection            | 146.13, 146.14         |
| CR2  | Read             | Payload `.` lists the available MIME types, with no permission prompt                                      | 146.13, 146.14         |
| CR3  | Read             | Reply `OK`, then `DATA:mime=` chunks (≤ 4096 raw, padded), one type at a time, then `DONE`                 | 146.14                 |
| CR4  | Read             | Instead of `OK`: `ENOSYS` (location unavailable), `EPERM` (denied), `EBUSY` (temporary)                    | 146.14                 |
| CR5  | Read             | Terminals should ask before a read                                                                         | 146.14, Q146.3         |
| CW1  | Write            | `type=write`, `wdata:mime=` chunks per type in sequence, an empty `wdata` to end; reply `DONE`             | 146.12                 |
| CW2  | Write            | Errors at any time: `EIO`, `EINVAL` (discard everything), `ENOSYS`, `EPERM`, `EBUSY`, `EFBIG`              | 146.12                 |
| CW3  | Write            | `EFBIG` only above the terminal's cap, which is at least 64 MB                                             | 146.12, Q146.4         |
| CW4  | Write            | After an error, ignore write packets until the next `type=write`                                           | 146.12                 |
| CW5  | Write            | `loc=primary` on the opening `type=write`                                                                  | 146.12                 |
| CW6  | Write            | `walias`: the target type plus a space-separated alias list, any time before the end                       | 146.12                 |
| CW7  | Write (master)   | A new `type=write` replaces an in-progress one silently; the old one gets no reply                         | 146.12                 |
| CP1  | Repeated prompts | `pw` plus `name`: the terminal may offer to allow future requests with that password on the same tty       | 146.14                 |
| CP2  | Repeated prompts | `pw` without `name` counts as no password                                                                  | 146.14                 |
| CM1  | Multiplexers     | `id` is echoed in every response, with characters outside `[a-zA-Z0-9-_+.]` stripped                       | 146.10, 146.12, 146.14 |
| CM2  | Multiplexers     | `EBUSY` is the abort code for contention                                                                   | 146.14                 |
| CD1  | Detection        | DECRQM `?5522` detects the protocol; `0` or `4` means unsupported                                          | 146.15, Q146.2         |
| PE1  | Paste events     | `CSI ? 5522 h` / `l` set and reset the mode; DECRQM reports it                                             | 146.15                 |
| PE2  | Paste events     | On a paste: unsolicited `OK`, `DATA:mime=Lg==` with the MIME list, `DONE`; `loc=primary` when from PRIMARY | 146.16                 |
| PE3  | Paste events     | Should carry a one-time `pw`, scoped to the location, single use, invalidated after use or a timeout       | 146.16                 |
| PE4  | Paste events     | A read with a matching one-time password (and a name) is served without a prompt                           | 146.16                 |
| PE5  | Paste events     | Mode 5522 takes precedence over 2004; never both for one paste                                             | 146.16                 |
| PE6  | Paste events     | With some requested types available, the others are ignored and the available ones returned                | 146.14                 |
| CU1  | Unreleased fix   | A write is not lost if permission is granted before all its chunks arrive                                  | 146.12, Q146.5         |
| CU2  | Unreleased fix   | The program name shown in the prompt is not program-controlled                                             | Q146.7, 146.14         |
| O52a | OSC 52 hardening | The selection parameter is honoured (`c`, `p`, `s`, `0`–`7`), including PRIMARY                            | 146.3                  |
| O52b | OSC 52 hardening | Empty data clears                                                                                          | 146.3                  |
| O52c | OSC 52 hardening | Binary-safe data                                                                                           | 146.3                  |
| O52d | OSC 52 hardening | Framed replies (done by Task 130; kept by test)                                                            | 146.3                  |

Coverage: 33 requirements, every one mapped to a subtask. PE1–PE5 and CD1 are conditional on
Q146.2. If the maintainer declines paste events, those six become recorded deviations, and
DECRQM `?5522` keeps answering 0 (differs from kitty: OSC 5522 then cannot be detected).

**Questions for the maintainer (Task 146).**

- **Q146.1 — Backends.** *Recommendation:* full multi-MIME support on every platform.
  - Wayland: extend the existing freminal-owned guest. No new crate.
  - X11: a new backend on `x11rb`, as its own selection owner, with `TARGETS` and INCR for large
    data. It replaces arboard on X11.
  - macOS: `NSPasteboard` through `objc2-app-kit`, with MIME↔UTI mapping.
  - Windows: `clipboard-win`, with registered formats, `CF_UNICODETEXT` and PNG.
  - arboard remains only as the Wayland data-control fallback, reported as `TextOnly`.

  146.2 confirms that none of these needs new `unsafe`; if one does, that comes back to you.
  *Alternative:* full support on Linux; macOS and Windows carry `text/plain` only, reported
  truthfully, with a later task.
- **Q146.2 — Paste events (`?5522`, TENTATIVE) sign-off.** *Recommendation:* sign off and
  implement them (146.15, 146.16). The ancillary spec has not changed since 2026-08-04. kitty has
  shipped the mode since 0.44.1. Without the mode, DECRQM `?5522` must answer 0, which makes OSC
  5522 itself undiscoverable (CD1).
- **Q146.3 — Read policy.** *Recommendation:*
  - A new `[security] kitty_clipboard_read = "ask" | "off"`, default `"ask"`.
  - OSC 52's `allow_clipboard_read` is unchanged.
  - OSC 5522 never reads silently, except for the MIME list (CR2), a session allow-list entry
    (CP1) and a paste-event one-time password (PE4).
- **Q146.4 — Caps.** *Recommendation:*
  - Writes: 64 MiB in total across MIME types, with `EFBIG` above it.
  - Reads: 64 MiB per read, the Wayland guest's existing limit. A type over the cap is omitted
    from the reply and logged without payload.
  - Packets: 64 KiB per OSC body (102.4). A larger packet is dropped at the parser, so an
    over-size `wdata` surfaces as the following `EINVAL` from the broken base64.
  - MIME list: 64 types per request.
- **Q146.5 — Write permission.** *Recommendation:* OSC 5522 writes follow `allow_clipboard_write`
  (default `ActivePane`), as OSC 52 does, with no prompt. The spec permits this (CB2 in Task 133).
  The policy is checked when the end packet arrives, so CU1 holds trivially. It is still tested.
- **Q146.6 — The paste guard with paste events.** *Recommendation:* the smart paste guard does not
  run when mode 5522 turns a paste into a paste event. No text is sent; the program reads the data
  itself with the one-time password. This is documented.
- **Q146.7 — CU2, the name in the prompt.** *Recommendation:* keep Task 133's prompt. The requester
  is identified by tab and pane position, never by `name`. `name` stays on its "claimed by the
  program, not checked" line, sanitised by `ClaimedText`. *Alternative:* drop `name` from the
  prompt entirely.
- **Q146.8 — A failed write while a write prompt waits.** Not applicable while Q146.5 keeps writes
  unprompted. If writes are ever prompted, CW7 and CU1 decide it. Recorded so that it is not
  re-asked.
- **Q146.9 — Lifetime of the session allow-list.** *Recommendation:* the pane's life (the "same
  tty"). It is not cleared by RIS or DECSTR, and it is never persisted.

**Maintainer rulings (Task 146), 2026-12-19.** Every recommendation is accepted: R146.1–R146.9
each adopt the recommendation of Q146.1–Q146.9 above, as written. In particular, R146.2 signs off
paste events (`?5522`), so PE1–PE5 and CD1 are in scope rather than deviations.

**Order.**

- 146.1 and 146.2 are read-only and come first.
- 146.3 (OSC 52) may run in parallel with 146.4. *Changed at 146.1 (2026-12-19):* 146.3 runs
  after 146.9, because binary-safe OSC 52 writes (R146.12) need the content API.
- The backend subtasks 146.5–146.8 each touch their own backend files after 146.4, so they may
  run in parallel worktrees.
- 146.9 follows the backends that exist.
- 146.10 (parser) may run in parallel with the backend work.
- 146.11 → 146.12 → 146.13 → 146.14 → 146.15 → 146.16 run in order.
- 146.17–146.21 close the task.

### 146.1 — Lookups (read-only)

- **Scope:** no code. xterm's `ctlseqs` and `charproc.c` (cited, never copied), the kitty spec, and
  kitty's observable behaviour (clean room).
- **What:** record as R146.10 onward (numbered after the maintainer rulings R146.1–R146.9):
  - **OSC 52 in xterm:** how each selection character maps (`c`, `p`, `q`, `s`, `0`–`7`),
    including the default when `Pc` is empty and what `s` means; whether empty data clears; what
    invalid base64 and non-UTF-8 data do; and the reply format for several selections.
  - **OSC 5522 in kitty:**
    - packets over 4096 raw bytes;
    - an unknown `type`, and malformed metadata;
    - a read naming unknown MIME types;
    - the separator kitty uses in the MIME-list payload;
    - the `text/plain` aliases kitty offers;
    - the status for PRIMARY where there is none;
    - when kitty sends `EBUSY`;
    - kitty's DECRQM `?5522` answer;
    - how kitty strips `id`;
    - how it behaves for CU1 and CU2.
- **Stop:** if an answer contradicts the Design or an accepted recommendation.
- **Done (2026-12-19).** Sources fetched that day: kitty `docs/clipboard.rst` at master and
  `v0.51.1`, kitty `v0.51.1` `kitty/clipboard.py` (and its diff to master), `screen.c`,
  `boss.py`, xterm ctlseqs (patch 413) and xterm's `misc.c` / `button.c`, and the paste-events
  spec (rockorager.dev, last changed 2026-08-04). kitty and xterm were read for behaviour only.
  No answer contradicts the Design or a ruling. Where freminal differs from kitty, the record
  says so, and 146.19 lists it in `KITTY_PROTOCOL_REFERENCE.md`.
  - **Master against 0.51.1.** The spec differs in one paragraph only: a new `type=write`
    silently replaces one in progress, and the old one gets no reply (CW7). kitty 0.51.1 already
    behaves that way. This master-only paragraph is the "CB4 (master)" text Task 133 cites.
  - **R146.10 — OSC 52 selections.** xterm: an empty `Pc` means `s0`; `c` is CLIPBOARD, `p`
    PRIMARY, `q` SECONDARY, `s` the configurable "select" target, `0`–`7` cut buffers. kitty
    (tie-breaker): each character maps on its own; `c` and `s` go to CLIPBOARD, `p` to PRIMARY,
    and every other character is dropped. Duplicates collapse. freminal follows kitty:
    - an empty `Pc` is `s0`, so it means CLIPBOARD, as today;
    - `q` and `0`–`7` are recognised and dropped, because freminal has no secondary selection
      or cut buffers (differs from xterm);
    - a write goes to every distinct location named;
    - a query is answered once per distinct location, with `c` or `p` as the `Pc` of its reply
      (kitty); `OSC 52 ; c ; ?` keeps today's reply;
    - when no supported location remains, the sequence does nothing.
  - **R146.11 — OSC 52 empty data clears.** xterm and kitty agree: data that decodes to nothing
    clears the location.
  - **R146.12 — OSC 52 binary data.** xterm and kitty store the decoded bytes unchanged.
    freminal writes them as `text/plain` bytes through the 146.4 content API, with no lossy
    conversion. A `TextOnly` backend cannot carry non-UTF-8 bytes, so that write is ignored
    with a payload-free `debug!`; it is never replaced with U+FFFD. Queries are unchanged: they
    read text.
  - **R146.13 — OSC 52 invalid base64.** xterm skips invalid characters; kitty discards the
    write. freminal keeps its existing decoder (`freminal_common::base64::decode`), unchanged:
    an invalid character, misplaced padding or a dangling single character discards the write,
    as kitty does, while trailing padding is optional (lenient only there). The strict
    padding rule belongs to OSC 5522. (Corrected 2026-12-19 while starting 146.3: the first
    wording said the decoder skips invalid characters; it does not.)
  - **R146.14 — Packet size.** kitty has no per-packet limit below its own OSC cap (about
    256 KiB). freminal accepts any packet within its 64 KiB OSC cap. It does not reject a
    `wdata` over 4096 raw bytes (the 4096 rule binds the sender). An over-cap packet (102.C2),
    or one cut by CAN or SUB (102.C10, parser half in 146.10), aborts an in-flight write with
    `EINVAL`: its data is lost, so the write cannot complete intact. With no write in flight,
    it is ignored.
  - **R146.15 — Malformed packets.**
    - An unknown `type` is ignored with no reply (kitty).
    - Unknown keys are ignored. A repeated key: the last one wins (kitty).
    - A metadata item without `=`: kitty drops the packet silently. freminal does too, unless a
      write is in flight, which it aborts with `EINVAL` (spec first: a lost `wdata` corrupts the
      write; differs from kitty).
    - Invalid base64 in `mime`, `name` or `pw`: on `wdata` or `walias` the write is aborted with
      `EINVAL` (kitty and spec); on `read` the packet is ignored (spec). On `type=write` kitty
      ignores the packet; freminal replies `EINVAL`, because the spec says a rejected write is
      aborted with `EINVAL` (differs from kitty).
    - `wdata` or `walias` with no write in flight is ignored (kitty).
    - `walias` without `mime`, and a `wdata` with data but no `mime`, abort with `EINVAL`
      (spec: "a missing MIME type").
  - **R146.16 — Unavailable types in a read** are omitted. The reply is still `OK`, the
    available types, then `DONE`. With none available it is `OK` then `DONE` (kitty, PE6).
  - **R146.17 — The MIME list** (`.`) is the distinct types joined by single spaces, with a
    trailing `\n` when the list is not empty (kitty; the spec example shows it). It is sent as
    `DATA` with `mime=Lg==`. kitty sends it as one packet; freminal chunks it at 4096 raw bytes
    like any `DATA`, which only differs for a list longer than 4096 bytes.
  - **R146.18 — `text/plain` spellings.** Listing reports `text/plain;charset=utf-8`,
    `UTF8_STRING`, `STRING` and `TEXT` as `text/plain`. A read of `text/plain` tries, in order,
    `text/plain;charset=utf-8`, `text/plain`, `UTF8_STRING`, `STRING`, `TEXT`. A `text/plain`
    write is also offered under the text spellings the backend offers today (kitty).
  - **R146.19 — No PRIMARY.** kitty answers `ENOSYS` to a read and to a `.` listing, and to a
    `type=write` at once, before any data; the rest of that write is then ignored. freminal
    does the same. OSC 52 answers a query with an empty payload and ignores a write (kitty).
  - **R146.20 — `EBUSY`.** kitty 0.51.1 never sends it; a second read while a prompt is open
    gets `EPERM`. freminal sends `EBUSY` for a second read in flight on the pane (the Design;
    the spec's "temporary problem"; differs from kitty). A consent request that was not asked
    (102.C7's `NotAsked`: report budget or prompt queue full) is also answered `EBUSY`, because
    it is temporary and nobody refused it.
  - **R146.21 — DECRQM `?5522`.** kitty answers 1 when set and 2 when reset; freminal matches.
  - **R146.22 — `id`.** kitty strips characters outside `[a-zA-Z0-9-_+.]` and then truncates to
    512 characters. freminal strips the same set and truncates to `MAX_REQUEST_TAG_BYTES`
    (256, the Design; differs from kitty).
  - **R146.23 — CU1 and CU2.** CU1: kitty 0.51.1 already commits a write whose end arrives
    before permission; under R146.5 freminal does not prompt for writes, so CU1 holds. CU2:
    kitty master only strips control codes from `name` and still shows it. R146.7 (requester by
    tab and pane, `name` on the unchecked line) is stricter.
  - **R146.24 — Reply layout.** A read reply is `type=read:status=<S>`, then `:loc=primary`
    (only on `OK`, and only for PRIMARY), then `:id=`, then `:mime=` (only on `DATA`), then
    `:pw=` (paste events), then `;<payload>` only when there is a payload. A write reply is
    `type=write:status=<S>`, then `:id=`. freminal uses the same order (kitty).
  - **R146.25 — Paste events.** kitty sends, on its paste-from-clipboard and
    paste-from-selection actions while the mode is set: `OK` (with `loc=primary` for PRIMARY),
    one `DATA` with `mime=Lg==` carrying the list, then `DONE`, with no `id`, and with the same
    `pw` in all three packets. Its `pw` is a base64 UUID4, not scoped to a location, with no
    timeout, and a read using it is not checked for `name`. Bracketed paste is not sent. freminal:
    - sends the same three packets, with `pw` in each;
    - makes every paste action a paste event while the mode is set: the paste binding, the menu,
      and the middle-click PRIMARY paste (the spec says "a paste action");
    - uses 16 random bytes for `pw`, scoped to the location, single use, expiring after
      `PASTE_TOKEN_TTL` (60 s), as the ancillary spec requires (differs from kitty);
    - serves a read carrying the token and any `name` once without a prompt (the spec: a `pw`
      without `name` counts as no password). Only a read consumes the token.
  - **R146.26 — Caps.** kitty caps writes with `clipboard_max_size` (default 512 MB) and has no
    read cap. freminal uses R146.4's 64 MiB for each (the spec's minimum). A write over the cap
    gets `EFBIG` and the rest of it is ignored. A type over the read cap is omitted.
  - **xterm OSC 52 detail kept for 146.3:** a query echoes the normalised `Pc` with the data of
    the first selection that answers. freminal follows kitty instead (R146.10).

### 146.2 — Backend capability audit (read-only)

- **Scope:** no code. `freminal-clipboard/src/`, and the candidate crates' documentation and
  licences (`cargo deny` rules).
- **What:**
  - A capability matrix for each platform: what it can offer, read and list today, and what each
    Q146.1 candidate adds.
  - Whether any candidate needs `unsafe` in freminal's code.
  - The MIME↔UTI and MIME↔Windows-format mapping.
  - How the Wayland guest's `mime_types()` would be exposed.
- **Stop:** if a recommended backend needs new `unsafe`, or a licence `cargo deny` refuses.
- **Done (2026-12-19).** No stop: no candidate needs `unsafe` in freminal's code, and every
  licence is on `deny.toml`'s allow list.
  - **Today.** The API is text only (`lib.rs`: `set_text`, `request_text`, `ReadOutcome::{Text,
    Empty, Unsupported, Failed}`). The backend is chosen by `freminal-windowing`
    (`clipboard.rs`, `choose_backend`): the Wayland guest when it starts, otherwise arboard. The
    guest offers three text spellings (`wayland/source.rs`, `OFFERED_MIME_TYPES`) and reads one
    of five (`wayland/offer.rs`, `PREFERRED_MIME_TYPES`). `CurrentOffer::mime_types` is only
    used internally. The only `unsafe` sites are `Clipboard::wayland_guest` and its
    `from_foreign_display` call (`wayland/mod.rs`), discharged in `freminal-windowing`.
  - **Capability matrix.**

    | Backend               | Today                                   | With 146.5–146.8                             |
    | --------------------- | --------------------------------------- | -------------------------------------------- |
    | Wayland guest         | text; CLIPBOARD and PRIMARY             | any MIME, listing, aliases (`AnyMime`)       |
    | Wayland arboard       | text through freminal's text-only seam  | unchanged, `TextOnly`                        |
    | X11 (arboard)         | text; CLIPBOARD and PRIMARY             | `x11rb`: any target, TARGETS, INCR, PRIMARY  |
    | macOS (arboard)       | text; CLIPBOARD                         | `NSPasteboard`: mapped types, listing        |
    | Windows (arboard)     | text; CLIPBOARD                         | `clipboard-win`: formats, listing            |

  - **Crates.** All are already in `Cargo.lock` through arboard, winit or glutin, so pinning to
    the locked version adds no new crate to the graph.
    - `x11rb` `=0.13.2`, MIT OR Apache-2.0. 0.14.0 exists, but arboard and winit stay on 0.13,
      so 0.14 would duplicate it. Use `RustConnection` only: the crate forbids `unsafe` unless
      `allow-unsafe-code` is enabled, and that feature stays off.
    - `objc2-app-kit` `=0.3.2` (Zlib OR Apache-2.0 OR MIT), with `objc2` `=0.6.5` and
      `objc2-foundation` `=0.3.2` (MIT), feature `NSPasteboard`. `generalPasteboard`, `types`,
      `clearContents`, `setData_forType`, `dataForType` and `stringForType` are safe;
      `declareTypes_owner` and `addTypes_owner` are `unsafe fn` and are not used (write with
      `clearContents` then `setData_forType` per type). 146.7 confirms that the `NSData` and
      `NSString` constructors it uses are safe; if not, that is a stop.
    - `clipboard-win` `=5.5.0`, BSL-1.0 (allowed), Windows only. `Clipboard::new_attempts`,
      `register_format`, `EnumFormats`, `format_name_big`, `formats::{RawData, Unicode}` and
      `raw::{empty, set_without_clear}` are safe, and opening needs no window handle.
  - **MIME to UTI (macOS).** `text/plain` ↔ `public.utf8-plain-text`, `image/png` ↔
    `public.png`, `text/html` ↔ `public.html`, `text/rtf` ↔ `public.rtf`, `image/tiff` ↔
    `public.tiff`, `application/pdf` ↔ `com.adobe.pdf`. Any other MIME type uses a reversible
    private type, `com.freminal.mime.<percent-encoded MIME>`. A foreign UTI with no mapping is
    listed as the UTI string itself.
  - **MIME to Windows format.** `text/plain` ↔ `CF_UNICODETEXT`, `image/png` ↔ registered
    `PNG`, `text/html` ↔ registered `HTML Format` (CF_HTML header added on write and removed on
    read), anything else ↔ a format registered under the MIME string itself. On read,
    `format_name_big` maps a registered id back; a standard id with no MIME is not listed.
  - **Wayland listing.** `request_mime_list` answers from `CurrentOffer::mime_types` on the main
    thread with no pipe, so it completes at once like `Empty`. A selection freminal owns lists
    its own entries and aliases. `request_mime` requires an offered type and reads raw bytes
    under `read_limits`. Over `READ_CAP` the type fails rather than delivering a prefix; the
    text path keeps its behaviour.
  - **X11 design.** A dedicated connection, a hidden window and an owner thread blocking on
    `wait_for_event` (arboard also runs its own server thread, so this is no regression).
    `set_content` reaches the thread over a channel, woken by a `ClientMessage` sent to the
    window. Reads ask for `TARGETS`, then the type, and handle INCR under the read limits.
    Xvfb is in the `gl-pixel` and `wayland-test` dev shells, so a live round trip needs no
    `flake.nix` change.

### 146.3 — OSC 52 hardening

- **Scope:**
  - `ansi_components/osc_clipboard.rs` and `ansi_components/osc.rs` (the numeric-token fix: OSC 52
    parameters are taken as raw bytes, not `AnsiOscToken`).
  - `terminal_handler/osc.rs`.
  - `freminal-common/src/buffer_states/window_manipulation.rs`: `SetClipboard` and
    `QueryClipboard` carry a typed `Osc52Selection`.
  - `freminal/src/gui/rendering.rs` (the drain).
  - `freminal/src/gui/viewport_effects.rs` (`CopyText` to the right `SelectionKind`).
  - `freminal/src/gui/clipboard_reads.rs` (read the right kind).
  - `docs/vt/sequences/osc/osc-52.toml`.
  - Tests.
- **What:**
  - O52a–O52d per the 146.1 records.
  - A selection with no backend support (PRIMARY off Linux): queries reply with an empty payload,
    and writes are ignored.
  - The raw-body `debug!` line goes, unless the merged 186.C4 fix already removed it.
- **Tests:**
  - Each selection character.
  - Selections `0`–`7`.
  - The all-digit payload `1234` is written.
  - Empty data per the 146.1 records.
  - Non-UTF-8 data per the 146.1 records.
  - A PRIMARY query and a PRIMARY write.
  - Framed replies.
  - No payload in any log line.
- **Done (2026-12-19).** `Osc52Selection` (four values encode CLIPBOARD, PRIMARY and first-seen
  order) parsed from the raw `Pc` per R146.10; OSC 52 parameters are taken as raw bytes, so
  `1234` is data. `SetClipboard` carries `Osc52Payload` (bytes; its `Debug` prints only the
  length). Empty data writes zero bytes (R146.11). Bytes are written unchanged as `text/plain`
  through `set_clipboard_content` on `AnyMime`, as text on `TextOnly` when UTF-8, and ignored
  otherwise (R146.12). The lossy conversion and its second cap are gone; the 1 MiB cap stays.
  - **Reply changes (all listed by R146.10/R146.11):** `s` replies as `c`; a multi-location
    query gets one framed reply per location; `q` and `0`–`7` get none; `OSC 52;c;?` is
    byte-identical (pinned by the existing tests).
  - **Deviation:** `ViewportEffect::CopyText` is removed rather than retargeted: an egui context
    cannot reach PRIMARY or the content API, so writes are carried out by
    `clipboard_reads::request_queued`, which has the `WindowHandle`. The "wrote N bytes" toast
    fires there, once per sequence and only when at least one location is written. Edits
    outside the scope list were forced by the type change (`osc.rs` in common,
    `terminal_handler/mod.rs`, `pty.rs`, `app_impl.rs`, `ansi.rs`, `tests/osc52_query_policy.rs`).
  - **Verification:** `cargo xtask test` (15,817), clippy, `check-windows`, `vt check`,
    changelog check, fuzz-replay. Callgrind: every workload identical except `osc52`
    5,961,634 → 5,166,471 Ir (−13.3%) and `pty_read` +19 Ir (+0.00006%).

### 146.4 — MIME layer in `freminal-clipboard`

- **Scope:** `freminal-clipboard/src/lib.rs` and a new `mime.rs`, the arboard backend
  (`TextOnly`), and tests.
- **What:**
  - `MimeType`.
  - `ClipboardContent { entries: Vec<(MimeType, Arc<[u8]>)>, aliases: Vec<(MimeType, MimeType)> }`.
  - `Clipboard::set_content(kind, content)`.
  - `request_mime_list(kind, ReadToken)` and `request_mime(kind, MimeType, ReadToken)`.
  - `ReadOutcome::{MimeList(Vec<MimeType>), Bytes(Arc<[u8]>)}` added beside the text outcomes.
  - `Clipboard::mime_support(kind) -> MimeSupport`.
  - arboard maps `text/plain` (and the aliases from R146) onto text, and reports `TextOnly`.
- **Tests:** the arboard mapping; `TextOnly` reporting; the text API unchanged.
- **Done (2026-12-19).** New `mime.rs`: `MimeType` (1–`MAX_MIME_TYPE_BYTES` printable ASCII),
  `TEXT_PLAIN_READ_ORDER`, `ClipboardContent` (payload-free `Debug`; `bytes_for`,
  `offered_types`, `text_plain`) and `MimeSupport`. `ReadOutcome::{MimeList, Bytes}` and
  `ClipboardError::NotRepresentable`. The facade maps the MIME API onto each backend's text API
  (a per-token `ReadShape`, converted in `take_completed`; a non-text `request_mime` completes at
  once through the shared waker), and both backends report `TextOnly` until 146.5–146.8.
  - **Deviations:** `set_content` and `request_mime` take references (clippy
    `needless_pass_by_value`). A non-text read of a selection the platform lacks answers
    `Unsupported`.
  - **Compiler-forced arms outside the listed scope:** `wayland/fallback.rs` (`NotRepresentable`
    returns the error), `freminal-windowing/src/paste.rs` and `freminal/src/gui/clipboard_reads.rs`
    (the new outcomes read as empty).
  - **Approved `unsafe` contract (maintainer approval, 2026-12-19, option A):** the facade's new
    fields required changing the body of `Clipboard::wayland_guest` (`wayland/mod.rs`). Checked
    against `a16fc390` before the commit:
    - the signature, the `# Safety` doc and the `unsafe { from_foreign_display(...) }` block:
      **identical** (lines 240–287 of `wayland/mod.rs` unchanged);
    - the call site in `freminal-windowing/src/clipboard.rs`: **identical** (no diff to the
      file);
    - `rg -n '\bunsafe\b' freminal-clipboard freminal-windowing`: **identical** set of
      occurrences (37), none new.

    Only the three lines after the `unsafe` block changed: the waker is shared through
    `share_waker`, and the clipboard is built with `Clipboard::from_backend`.
  - **Verification:** `cargo xtask test` (15,654 passed), clippy `-D warnings`,
    `check-windows`. Not on any callgrind-measured path (`freminal-terminal-emulator` does not
    depend on `freminal-clipboard`).

### 146.5 — Wayland guest: any MIME

- **Scope:** `freminal-clipboard/src/wayland/` (`source.rs`, `offer.rs`, the read path), the live
  test under `cargo xtask test-wayland`, and tests.
- **What:**
  - The source offers every entry and alias and serves the bytes.
  - Reads accept any offered type under the existing `read_limits`.
  - Listing exposes `CurrentOffer::mime_types`.
  - PRIMARY works the same way.
  - The backend reports `AnyMime`.
- **Tests:** unit tests on offer selection, plus a live round trip of `image/png` and an alias under
  headless sway.
- **Done (2026-12-19).** The guest's owned store holds `Arc<ClipboardContent>`; `set_text` is a
  one-entry content, advertised exactly as before. `set_content` offers the text spellings (when
  the content has a plain-text form) and then every entry and alias; `serve` answers any offered
  name. `request_mime_list` lists our copy or the foreign offer, folded per R146.18, completed
  at once. `request_mime` answers our copy from memory, or reads the offer on the existing read
  thread: a text spelling in `TEXT_PLAIN_READ_ORDER` (Latin-1 decoded to UTF-8), any other name
  exactly. A MIME read over `READ_CAP` fails with the new `ClipboardError::TooLarge` (the text
  read keeps its prefix). The backend reports `AnyMime`. A copy through the arboard fallback (no
  serial or focus) carries the plain-text form only, or fails `NotRepresentable` when there is
  none.
  - **Deviation:** the live `image/png` and alias round trip needs the windowing API, so it moves
    to 146.9. The existing live test passes (`cargo xtask test-wayland`).
  - **Verification:** `cargo xtask test` (15,672), clippy, `check-windows`, `test-wayland`.
    `wayland_guest` and its `unsafe` block are unchanged.

### 146.6 — X11 backend (per Q146.1)

- **Scope:** a new `freminal-clipboard/src/x11/`, the platform selection in `lib.rs`, the
  workspace `Cargo.toml` (`x11rb` with exact pinning), and tests.
- **What:**
  - Selection ownership for CLIPBOARD and PRIMARY.
  - `TARGETS` listing.
  - INCR transfers, in both directions, under the read limits.
  - Text conversions identical to today's arboard behaviour.
  - Replaces arboard on X11.
- **Tests:** an Xvfb live round trip if the dev shell has it; otherwise unit tests with the live
  test recorded as a `146.CN` entry.
- **Done (2026-12-19).** New `freminal-clipboard/src/x11/` on `x11rb` `=0.13.2` (MIT OR
  Apache-2.0; already in the graph through winit and arboard; no features, `RustConnection` only,
  so the crate's own `forbid(unsafe_code)` holds). `Clipboard::x11` and `BackendKind::X11`;
  `freminal-windowing/src/clipboard.rs` picks it for an Xlib or XCB display and falls back to
  arboard if it cannot start.
  - **Owner thread:** a hidden `InputOnly` window, woken by a `ClientMessage` from a send-only
    connection. Ownership is taken at a server timestamp and confirmed, with a 3 s bounded reply
    to the caller. It answers `TARGETS`, `TIMESTAMP` and every offered name, refuses everything
    else (including `MULTIPLE`), and sends over-chunk data as INCR (256 KiB chunks, at most 8
    concurrent, a 2 s stall abandons a requestor).
  - **Reads:** one thread each under `ThreadSlots`, with their own connection, bounded by
    `READ_STALL_TIMEOUT`/`READ_TOTAL_TIMEOUT`, incoming INCR up to `READ_CAP`. Text reads use
    arboard's target order and keep a prefix at the cap; MIME reads follow R146.18 and fail
    `TooLarge` over the cap. A selection this process owns answers from memory.
  - **Exit:** as arboard did, dropping the backend hands a CLIPBOARD copy to a running clipboard
    manager (`SAVE_TARGETS`), bounded by `HANDOFF_TIMEOUT` (500 ms; arboard uses 100 ms, but a
    manager needs several round trips). A copy marked `x-kde-passwordManagerHint` is not handed
    over. Drop waits at most 1.5 s.
  - **Shared helpers:** `formats.rs` (`fold_for_listing`, moved from the Wayland guest) and
    `fd_wait.rs` (the poll wait both backends use).
  - **Writes** offer arboard's three UTF-8 text spellings plus `text/plain`. `STRING` and `TEXT`
    are not offered, because ICCCM defines them as Latin-1, but they are read.
  - **Tests:** unit tests for the pure parts. The live test `freminal-clipboard/tests/x11_clipboard.rs`
    (skips unless `FREMINAL_X11_TEST=1`) covers text on both selections, own-copy reads,
    ownership moving, `image/png` plus an alias, listing, INCR at 256 KiB and ±1 and about
    5 MiB, 64 MiB exactly and one byte over, and the manager handoff through an in-process
    stand-in. It passed every run (7 by the implementer, 2 by the task lead).
  - **Verification:** `cargo xtask test` (15,740), clippy, machete, `cargo deny check`,
    `check-windows`, `test-wayland`. `unsafe` scan identical to `a16fc390`. Not on a
    callgrind-measured path. CI does not run the live X11 test yet: 146.C1.

### 146.7 — macOS backend (per Q146.1)

- **Scope:** a new `freminal-clipboard/src/macos/`, `Cargo.toml` (`objc2-app-kit`, target-gated),
  and tests.
- **What:** `NSPasteboard` read, write and type listing, through the 146.2 MIME↔UTI map. There is
  no PRIMARY (`ENOSYS`).
- **Tests:** mapping unit tests; a macOS CI run where available, otherwise a manual check by the
  maintainer (146.20).
- **Done (2026-12-19), compile-checked only.** New `freminal-clipboard/src/macos/` on
  `objc2-app-kit` `=0.3.2` (Zlib OR Apache-2.0 OR MIT), `objc2` `=0.6.5` and `objc2-foundation`
  `=0.3.2` (MIT), default features off; all three were already in the graph, so `Cargo.lock`
  gains only edges. `Clipboard::macos`, `BackendKind::Macos`; `freminal-windowing` picks it for
  an AppKit display and falls back to arboard. The pure rules (MIME↔UTI map, the reversible
  `com.freminal.mime.<percent-encoded>` form, listing, write planning, the 64 MiB read cap) live
  in the platform-neutral `macos_formats.rs`, tested on Linux. Only safe objc2 calls are used
  (`declareTypes_owner`, `addTypes_owner`, `NSData::as_bytes_unchecked` and the
  `NSPasteboardType*` statics are avoided); `unsafe` scan identical to `a16fc390`.
  - **Pasteboard access (maintainer decision, 2026-12-19, option 1).** `generalPasteboard` is
    declared as returning `Retained<NSPasteboard>` (`objc2-app-kit-0.3.2`,
    `src/generated/NSPasteboard.rs:326`); when the OS returns NULL, objc2's return conversion
    panics in `none_fail` (`objc2-0.6.5`, `src/__macro_helpers/retain_semantics.rs:767-795`).
    arboard 3.7 documents that NULL can happen under launchd (`src/platform/osx.rs:112-128`) and
    handles it with a `msg_send!` into an `Option`, which freminal could only copy with new
    `unsafe`; objc2 has no safe accessor or pre-check. So `Clipboard::macos` first runs
    `arboard::Clipboard::new()` as the check (failure → arboard fallback), then a dedicated
    `freminal-pasteboard` thread fetches the pasteboard exactly once and holds it for the
    backend's lifetime. Requests reach it over a bounded channel (reads complete through the
    completion queue, writes wait at most 3 s, start-up at most 3 s, drop joins within 1 s). No
    `catch_unwind`. **Residual:** a NULL in the instant between the check and the single fetch,
    at start-up only. Because the fetch is on its own thread, that would end only that thread;
    the ready channel disconnects and `Clipboard::macos` falls back to arboard.
  - **Behaviour:** `request_text` follows arboard (first pasteboard item with a plain-text
    string, no cap). MIME reads check `NSData::len` against 64 MiB before copying. Writes are
    `clearContents` then one `setData:forType:` per planned type, succeeding when one is placed.
    A foreign UTI is listed as itself and readable under that name. No PRIMARY.
  - **Not verified:** nothing has run on macOS. `cargo xtask check-macos` (clippy for
    `aarch64-apple-darwin`) is clean; the live test (skipped unless
    `FREMINAL_MACOS_CLIPBOARD_TEST=1`) only compiles. 146.20 checks it on a real machine; CI
    does not set the variable: 146.C5.
  - **Verification:** `check-macos`, `cargo xtask test` (15,839), clippy, `check-windows`,
    machete, `cargo deny check`.

### 146.8 — Windows backend (per Q146.1)

- **Scope:** a new `freminal-clipboard/src/windows/`, `Cargo.toml` (`clipboard-win`, target-gated),
  and tests.
- **What:** registered formats per MIME type, `CF_UNICODETEXT` for text, PNG for `image/png`, and
  listing. There is no PRIMARY.
- **Tests:** mapping unit tests; the `windows-latest` CI job; `cargo xtask check-windows`.
- **Done (2026-12-19).** New `freminal-clipboard/src/windows/` on `clipboard-win` `=5.5.0`
  (BSL-1.0, already in the graph through arboard), safe API only. `Clipboard::windows` and
  `BackendKind::Windows`; `freminal-windowing/src/clipboard.rs` picks it for a Windows display
  and falls back to arboard. The pure rules live in the platform-neutral `windows_formats.rs`
  (tested on Linux): text spellings → `CF_UNICODETEXT`, `image/png` → `PNG`, `text/html` →
  `HTML Format`, other names → a format registered under the name (up to 255 characters).
  - **Like arboard:** operations are synchronous, open with five retries and a null owner, and a
    text read or write uses `CF_UNICODETEXT` with no size cap.
  - **Writes** place each format once (`MAX_WRITE_FORMATS` 32); a write succeeds when at least
    one format is placed, else `NotRepresentable` (and the clipboard is not emptied). HTML is
    written with `clipboard-win`'s CF_HTML wrapper, so it reads back as the
    `StartHTML..EndHTML` document, not byte-identical.
  - **Registration budget:** registered ids are session-wide and never released, and the names
    come from programs in the terminal, so the process registers at most
    `MAX_REGISTERED_FORMAT_NAMES` (256) distinct names; a name already on the clipboard costs
    nothing. The same exhaustion exists for X11 atoms: 146.C2.
  - **Reads:** sizes are checked with `raw::size` before copying; a MIME read over 64 MiB fails
    `TooLarge`. Listing maps standard and registered ids back (`MAX_LISTED_FORMATS` 1024). No
    PRIMARY.
  - **Not verified:** nothing here has run on Windows. The live test (skipped unless
    `FREMINAL_WINDOWS_CLIPBOARD_TEST=1`) only compiles under `check-windows`. A null-owner
    write follows arboard but Microsoft documents that it can fail; 146.20 checks it on a real
    machine. CI does not set the variable: 146.C3.
  - **Verification:** `cargo xtask test` (15,767), clippy, `check-windows`, machete,
    `cargo deny check`; `unsafe` scan identical to `a16fc390`.

### 146.9 — Windowing exposure

- **Scope:** `freminal-windowing/src/lib.rs` (`WindowHandle::set_clipboard_content`,
  `request_clipboard_mime_list`, `request_clipboard_mime`; `WindowOp` variants; the `App` delivery
  callback; re-exports), and tests.
- **What:** the 146.4 API, routed through the event loop the way the text API is.
- **Tests:** the operations reach the clipboard; completions are delivered to the right window.
- **Done (2026-12-19).** `WindowHandle::{set_clipboard_content, request_clipboard_mime_list,
  request_clipboard_mime, clipboard_mime_support}` and the matching `WindowOp`s. Reads share the
  text path's token and pending bookkeeping (`ReadRequest`); a content write returns a
  `WriteToken` and its result reaches the new `App::on_clipboard_write` once, on the same turn.
  `App::on_clipboard_text` is renamed `on_clipboard_read` (the GUI's body unchanged). MIME types
  are re-exported. MIME reads use extension traits so `paste.rs`'s test doubles are untouched.
  - **Tests:** unit tests for routing, single delivery to the right window, distinct tokens and
    write results; `clipboard_mime_support` is unit-tested for the no-clipboard case and live for
    `AnyMime` (a `WindowHandle` needs a live event loop). The live Wayland test now covers the
    round trip deferred from 146.5 on both selections: the app's `image/png` plus an alias plus
    `text/plain` read byte-identical by `wl-paste`, and a `wl-copy -t image/png` listed and read
    byte-identical by the app.
  - **Verification:** `cargo xtask test` (15,781), clippy, `check-windows`, `check-docs`,
    `test-wayland` (3 runs by the implementer, 1 by the task lead), `unsafe` scan identical.

### 146.10 — Protocol types and parser

- **Scope:**
  - `freminal-common/src/buffer_states/kitty_clipboard.rs` (new).
  - `ansi_components/osc_kitty_clipboard.rs` (new).
  - The 102.4 `AnsiOscType` variant, which now carries the parsed packet.
  - A new fuzz target `fuzz/fuzz_targets/kitty_clipboard_parse.rs`, with its seeds and Cargo
    entry.
  - Tests.
- **What:**
  - CE1, CE2 and CM1.
  - Split at the first `;`; tokenise with `KeyValueSeparator::Colon`
    (`MAX_KITTY_CLIPBOARD_KEYS = 16`).
  - `mime`, `name` and `pw` are decoded with `decode_strict`.
  - The payload is kept raw for the streaming decode.
  - `id` is stripped of characters outside `[a-zA-Z0-9-_+.]` and capped at
    `MAX_REQUEST_TAG_BYTES = 256`.
- **Tests:** every packet type; strict base64 rejection, including whitespace and bad padding;
  `id` stripping; caps at the limit and one past it; the fuzz target runs in `fuzz-replay`.
- **Done (2026-12-19).** `kitty_clipboard.rs` (`KittyClipboardParse::{Packet, Unrecognised,
  TooManyKeys, BadBase64}`, `KittyClipboardPacket`, `MetadataItems::{AllPairs, BareItemDropped}`
  so the handler can apply R146.15's in-flight `EINVAL`; `ClipboardBytes` and `RequestTag` print
  only lengths) and `osc_kitty_clipboard.rs`. `AnsiOscType::KittyClipboard` carries the parse.
  Repeated keys: last wins, and only the winner is decoded. `loc`: only the exact value
  `primary` is PRIMARY, as in kitty. An `id` left empty after stripping is omitted. Empty `::`
  segments are skipped by the shared tokenizer. More than 16 keys is `TooManyKeys` (146.12
  treats it as an abort of an in-flight write, otherwise ignored). `mime=` decodes to empty
  bytes; 146.12 decides what that means.
  - **102.C10, parser half (both numbers):** CAN or SUB cutting an OSC 5113 or 5522 body emits
    the body-free `KittyFileTransferCancelled` / `KittyClipboardCancelled`, inside the cap and
    after it; the handler only logs them for now. Tests per cancel byte; other numbers unchanged.
    Task 102's 102.6 added identical variants with the same names in parallel; whichever PR
    merges second resolves the duplicate (orchestrator, 2026-12-19).
  - **Fuzz:** new target `kitty_clipboard_parse` (18 seeds, README row, nightly plan 1 min); a
    60 s run did 8.5 M executions with no crash.
  - **Verification:** `cargo xtask test` (15,871), clippy, `check-windows`, fuzz-replay (all 14
    targets), lint-markdown. Callgrind: `parse_prompts` −0.57%, `osc_prompts` −0.45%,
    `parse_links` −0.11%, `reply` −0.01%, everything else unchanged.

### 146.11 — Configuration and capability wiring

- **Scope:**
  - The `freminal-config-options` checklist for Q146.3's key: `config.rs`, `config_example.toml`,
    `gui/settings.rs`, the Nix modules if they enumerate `[security]`, and the `site-data` doc
    comments.
  - `freminal-common/src/host_capabilities.rs`: `KittyClipboardSupport`, holding the read policy,
    PRIMARY availability and `MimeSupport`.
  - `freminal/src/gui/host_capabilities.rs`.
  - Tests.
- **What:** the capability is computed from the config and the live clipboard backend, at spawn and
  on every change.
- **Tests:** a round trip through TOML and `apply_partial`; a change reaches a running pane;
  `site-data` still generates.
- **Done (2026-12-19).** `[security] kitty_clipboard_read = "ask" | "off"` (default `"ask"`,
  `KittyClipboardReadPolicy`) through the config checklist: `ConfigPartial` already carries the
  section, `config_example.toml`, a Settings Security-tab combo, the home-manager module (the
  NixOS module does not enumerate `[security]`), site-data doc comments. `HostCapabilities`
  gains `KittyClipboardSupport { read_policy, primary: PrimarySelection, mime:
  ClipboardMimeSupport }` (mirror enums; `freminal-common` does not depend on
  `freminal-clipboard`), conservative by default. The live facts come from a `WindowHandle`, so
  `FreminalGui::observe_clipboard_backend` reads them every frame (and before the first spawns),
  stores them, and broadcasts only when the capabilities change; later spawns and config or
  daemon changes reuse the stored facts. No behaviour yet. The changelog fragment lands with
  the handler in 146.14, when the option first has an effect.
  - **Outside the listed scope (forced by the new argument or field):** `app_impl.rs`, `gui/mod.rs`,
    `tab_spawning.rs`, `osc99/glue.rs`, `settings_dispatch.rs` tests, two emulator test literals,
    `fuzz/fuzz_targets/terminal_state.rs`.
  - **Verification:** `cargo xtask test` (15,887), clippy, `check-windows`, `check-macos`,
    machete, fuzz-replay, `cargo xtask site-data`. Not on a callgrind-measured path.

### 146.12 — Write path

- **Scope:**
  - `terminal_handler/kitty_clipboard.rs` (new) and its dispatch arm.
  - `reset.rs`.
  - `window_manipulation.rs` (`SetClipboardContent`).
  - `freminal/src/gui/pty.rs` (the admission class: one outstanding per pane, outside the viewport
    byte budget).
  - `freminal/src/gui/rendering.rs` (apply through 146.9 under `allow_clipboard_write`).
  - `io/gui_reply.rs` (`GuiReply::KittyClipboardWrite { tag, status }`) and its framing in
    `pty_writer.rs`.
  - Tests in `freminal-terminal-emulator/tests/kitty_clipboard.rs`.
- **What:**
  - CW1–CW7, CE3 (write), CE4 and CU1.
  - `ENOSYS` for `loc=primary` when it is unavailable, and `EIO` for a type the backend cannot
    carry. Both come from the capability.
- **Tests:**
  - The spec's write sequence and its `DONE`.
  - A payload split at offsets that are not multiples of 4.
  - Bad base64 gives `EINVAL` and the rest is ignored until the next `write`.
  - `EFBIG` one byte past the cap.
  - `walias`.
  - A new write replaces the old one, with no reply for the old one.
  - PRIMARY with and without support.
  - The write policy refuses an inactive pane (`EPERM`).
  - `id` is echoed.
  - The reply is S8C1T-framed.
- **Done (2026-12-19).** `terminal_handler/kitty_clipboard.rs` holds the per-pane write state
  machine: streaming decode per type (CE4), `walias`, CW7 replacement, CW4 discarding, and the
  R146.14/R146.15 aborts (oversize, cancelled, bare item, too many keys, bad base64, missing
  `mime`). The handler answers `EINVAL`, `EFBIG` (one byte past 64 MiB), `ENOSYS` (PRIMARY
  unavailable, at once) and `EIO` itself. A finished write becomes
  `WindowManipulation::SetClipboardContent` (`Debug` shows counts only). The GUI applies it
  under `allow_clipboard_write` with OSC 52's policy evaluation (`EPERM` when refused, `EINVAL`
  for an unusable MIME name) through `set_clipboard_content`, and `on_clipboard_write` answers
  `GuiReply::KittyClipboardWrite` with `DONE` or `EIO` only after the backend write. Replies use
  R146.24's layout and are S8C1T-framed.
  - **Task-lead decisions:**
    - A second finished write while one is outstanding at the GUI is refused with `EBUSY`
      (CW2), because the admission class holds one per pane. Replacement of a write still
      arriving (CW7) happens in the handler.
    - On a `TextOnly` backend, `EIO` is sent as soon as a non-text type arrives and the whole
      write is discarded.
    - More than 64 types or aliases in one write is `EFBIG` (the write is well formed; the cap
      is exceeded).
    - RIS drops a write in flight without a reply. DECSTR keeps it, like the other in-flight
      transfers.
    - No toast for a 5522 write.
  - **Outside the listed scope:** `terminal_handler/mod.rs` and `osc.rs` (module, field,
    dispatch), `gui/mod.rs`, `clipboard_reads.rs`, `app_impl.rs` (`on_clipboard_write`),
    `fuzz/fuzz_targets/gui_reply.rs` (exhaustive match on `GuiReply`).
  - **Verification:** `cargo xtask test` (15,944; 38 handler tests in `tests/kitty_clipboard.rs`),
    clippy, `check-windows`, `check-macos`, fuzz-replay. Callgrind against the previous commit:
    `osc52` +0.66% (still −12.8% against the base), `osc_prompts` +0.27%, `parse_prompts`
    +0.12%, the rest within ±3 Ir.
  - **Correction (2026-12-19, found during 146.C9):** 102.C4 scheduled this subtask to send every
    status reply through the owner's paced source. It did not: the write statuses (and the read
    statuses of 146.14) went through the droppable `write_osc_response`. Fixed in 146.C9 per
    R146.27.

### 146.13 — Read path, GUI side

- **Scope:**
  - `freminal/src/gui/clipboard_reads.rs` (MIME reads and listing beside `Osc52Query`).
  - `rendering.rs` (the drain arm for a new `WindowManipulation::ReadClipboardContent`).
  - `io/gui_reply.rs` (`GuiReply::KittyClipboardData { tag, outcome }`, carrying
    `Arc<[u8]>` per type, or a listing, or an error).
  - Tests.
- **What:**
  - Perform the read or the listing on the right selection and return the result.
  - Apply the Q146.4 read cap.
  - A closed pane drops the result (its `Weak` reply path).
- **Tests:** listing; one type and several types; a type over the cap is omitted; an unavailable
  location gives `ENOSYS`; a closed pane gets no send.
- **Done (2026-12-19).** `WindowManipulation::ReadClipboardContent { tag, location, request:
  KittyClipboardReadRequest::{List, Types} }` (built directly by tests until 146.14 emits it);
  the aggregation `KittyReads` in `freminal/src/gui/kitty_clipboard.rs`, routed by
  `clipboard_reads.rs`; `GuiReply::KittyClipboardData { tag, outcome:
  KittyClipboardReadOutcome::{Types, List, Error} }` (length-only `Debug`; the PTY arm only logs
  until 146.14).
  - **Decisions:**
    - Types are de-duplicated and answered in request order. Absent, invalid, per-type
      `TooLarge`, and (on `TextOnly`) non-text types are omitted.
    - The 64 MiB read cap is also a total per read: a type that would take the sum past it is
      omitted, and later types still get their turn.
    - More than 64 requested types is `EFBIG` (as on the write side).
    - A listing is not cut at 64; the GUI's defensive `MAX_LISTED_NAMES` (1024, the largest
      backend bound) is the only limit for the Wayland guest's foreign offer, which is
      unbounded: 146.C6.
    - One read per pane at the GUI; a second is `EBUSY`. An unavailable location is `ENOSYS`; a
      closed pane gets nothing.
    - The GUI does not re-check `kitty_clipboard_read`; 146.14 checks it again before emitting.
  - **Outside the listed scope:** `gui/kitty_clipboard.rs`, `window_manipulation.rs`, `io/mod.rs`,
    `pty_writer.rs`, `pty.rs`, `fuzz/fuzz_targets/gui_reply.rs`.
  - **Verification:** `cargo xtask test` (15,980), clippy, `check-windows`, `check-macos`,
    machete, fuzz-replay. Not on a callgrind-measured path.

### 146.14 — Read path, PTY side: consent, allow-list and emission

- **Scope:** `terminal_handler/kitty_clipboard.rs`, the consent owner from 102.1, the paced source
  from 102.3, and tests.
- **What:**
  - CR1–CR5, CE3 (read), CP1, CP2, CM2, PE6 and CU2.
  - Prompting follows Q146.3: `.` never prompts.
  - `pw` plus `name` with an allow-list match skips the prompt. Otherwise the request offers
    `SessionChoice::Offered` only when both are present, and `AllowedForSession` stores the
    password's SHA-256, compared in constant time with `subtle`.
  - Emission: `OK`, then the `DATA` chunks (4096 raw bytes, each padded), one type at a time, then
    `DONE`, paced.
  - `EBUSY` for a second read in flight on the pane.
- **Tests:**
  - A listing with no prompt.
  - A prompt, then allow and deny (`EPERM`).
  - A session allow, after which the next read skips the prompt.
  - `pw` without `name` prompts with no session button.
  - Chunk sizes and padding.
  - A multi-megabyte read is paced under a stalled writer with nothing dropped.
  - `EBUSY`.
  - An invalid read is ignored.
- **Done (2026-12-19).** The read half lives in `terminal_handler/kitty_clipboard_read.rs` (the
  write half stays in `kitty_clipboard.rs`).
  - **On arrival**, in order: an invalid read is ignored; a second read in flight gets `EBUSY`;
    `kitty_clipboard_read = "off"` gets `EPERM` for reads and the `.` listing alike (task-lead
    decision); PRIMARY on a host without it gets `ENOSYS`. These replies are written in stream
    order.
  - **Consent:** `.` never prompts. A types read prompts through Task 133's prompt (`name` only
    on the claimed line) unless the session allow-list matches. The session choice is offered
    only when a non-empty `pw` and `name` are both present. `Denied` → `EPERM`; `NotAsked` or a
    full registry → `EBUSY`; `AllowedForSession` stores SHA-256(`pw`), compared with `subtle`,
    at most 64 entries (oldest forgotten), kept across RIS and DECSTR. The policy is checked
    again after consent, before the read goes to the GUI.
  - **Emission:** a paced `ReadReplySource`: `OK` (`:loc=primary` for PRIMARY), `DATA` chunks of
    at most 4096 raw bytes each padded, one type at a time, `DONE`; the listing as `mime=Lg==`
    with a trailing `\n`. Every packet echoes `id`. A zero-length type gets one empty `DATA`. A
    request whose names are all unusable is answered `OK`, `DONE` without a prompt. `Lg==` is
    accepted as a listing as well as `.`.
  - **Over 64 types:** the first 64 distinct usable names are kept and the rest omitted (CR4 has
    no `EFBIG` for reads); 146.13's GUI `EFBIG` path is replaced by the same rule.
  - **Reset:** an in-flight read, like every paced stream and consent request, survives RIS and
    DECSTR (Phase 0's rule that a reset does not truncate a stream).
  - **DA1:** a reply the PTY thread writes itself (errors) is ordered before a following DA1. A
    read the GUI answers (the listing or an allowed read) can arrive after it, as OSC 52 queries
    do; ordering it would mean holding DA1, which changes an existing reply. 146.19 records it.
  - **Fixed on the way:** a command the consent owner queued after an answer stayed in the
    handler's queue until the next PTY output; `TerminalState::deliver_consent` now moves it at
    once (test in `interface.rs`).
  - **New dependency:** `subtle` `=2.6.1` (BSD-3-Clause); `sha2` was already a workspace
    dependency. Changelog fragment `changelog.d/kitty-clipboard.toml`.
  - **Outside the listed scope:** `interface.rs`, `state/internal.rs`, `terminal_handler/mod.rs`,
    `reset.rs`, `pty_writer.rs`, `gui/kitty_clipboard.rs`, `Cargo.toml`/`Cargo.lock`,
    `fuzz/Cargo.lock`.
  - **Verification:** `cargo xtask test` (16,042), clippy, `check-windows`, `check-macos`,
    `cargo deny check`, machete, changelog check, fuzz-replay; the pacing test 5× (no threads or
    timers). Callgrind against 146.13: `pty_read` +0.26%, `osc_prompts` +0.08%, the rest within
    ±0.02%.

### 146.15 — Paste-events mode (conditional on Q146.2)

- **Scope:**
  - `freminal-common/src/buffer_states/modes/` (a new `PasteEvents` mode enum).
  - `mode.rs` (set, reset and DECRQM).
  - `terminal_handler/saved_modes.rs` and `xtsave.rs` (join the bare set, R141.1).
  - `reset.rs` (RIS and DECSTR reset it).
  - The snapshot field the GUI reads.
  - `docs/vt/sequences/csi/csi-xtsave.toml`.
  - Tests.
- **What:** PE1 and CD1. DECRQM answers 1 or 2.
- **Tests:** set, reset and query; the XTSAVE round trip; RIS and DECSTR.
- **Done (2026-12-19).** `PasteEvents` (`modes/paste_events.rs`), `Mode::PasteEvents` for
  `?5522`, held on `TerminalHandler` like `?2048`; DECRQM answers 1 or 2; it joins XTSAVE's
  side-effect-free bare set; RIS and DECSTR reset it; `TerminalSnapshot::paste_events` carries it
  to the GUI. `docs/vt`: new `dec-mode-5522.toml` (`partial` until 146.16 reports pastes), the
  `kitty-paste-events` source, `csi-xtsave.toml`; COVERAGE and GAPS regenerated. Not a terminfo
  capability. `state/internal.rs` gained one exhaustive-match arm. The stale OSC 5522 status and
  user-docs lines the implementer noticed are 146.19's scope.
  - **Verification:** `cargo xtask test` (16,066), clippy, `check-windows`, `check-macos`,
    `vt check`, fuzz-replay, machete. Callgrind unchanged (`pty_read` +23 Ir).

### 146.16 — Paste events and the one-time password (conditional on Q146.2)

- **Scope:**
  - `freminal/src/gui/actions.rs` (the paste action branches on the mode).
  - `clipboard_reads.rs` (the listing for the paste).
  - `io/gui_reply.rs` (`GuiReply::KittyPasteEvent { location, token }`).
  - `terminal_handler/kitty_clipboard.rs` (issue, scope and consume the token).
  - `freminal-terminal-emulator/Cargo.toml` (`getrandom`, workspace-pinned, for the token).
  - Tests.
- **What:**
  - PE2–PE5.
  - The token is 16 random bytes, base64-encoded, scoped to the location, single use, and expires
    after `PASTE_TOKEN_TTL = 60 s`.
  - The paste guard per Q146.6.
  - Bracketed paste is not sent while the mode is set.
- **Tests:**
  - The unsolicited sequence, byte-exact, with and without `loc=primary`.
  - A read with the token and a name is served with no prompt, once.
  - The token is refused for the other location, after use, and after expiry.
  - No `?2004` wrapping while the mode is set.
- **Done (2026-12-19).** GUI: `freminal/src/gui/paste_events.rs` decides per destination pane
  (`pane_is_told_of_paste`: mode on **and** `kitty_clipboard_read` not `off`) for the binding,
  the menu, middle-click PRIMARY and the injected `Event::Paste` (context menu, Paste key,
  Cmd+V). A told pane gets no text, no paste guard and no `?2004` markers; the GUI reads the
  selection's type list and sends `GuiReply::KittyPasteEvent { location, listing }` (the
  contract's `token` field is `listing`, because the PTY side issues the password). Other panes
  of a broadcast paste get ordinary text. An empty or failed listing sends nothing.
  - **PTY:** `terminal_handler/kitty_paste_event.rs` issues 16 bytes from `getrandom` (failure →
    nothing sent), keeps at most 8 live passwords (oldest dropped), and emits `OK[:loc=primary]`,
    `DATA:mime=Lg==` with the listing, `DONE`, each with `pw` and no `id`, paced. A read with a
    live password for the same location and a `name` is served once without a prompt (constant
    time, injectable clock, `PASTE_TOKEN_TTL` 60 s). A refused read, the listing, a `pw` without
    `name` and the wrong location leave it unconsumed. RIS and DECSTR drop passwords (both turn
    the mode off). `dec-mode-5522.toml` is now `done`.
  - **Task-lead decision:** with `kitty_clipboard_read = "off"` a paste stays an ordinary text
    paste even with the mode set (the program could never read the data); the PTY side still
    answers `EPERM` to a read with a password.
  - **New dependency:** `getrandom` `=0.4.4` (MIT OR Apache-2.0, already in the graph). Two
    `gui_reply` fuzz seeds; the target now sets `?5522` before replaying.
  - **Outside the listed scope:** `kitty_paste_event.rs`, `gui/paste_events.rs`, `gui/mod.rs`,
    `terminal_handler/mod.rs`, `reset.rs`, `pty_writer.rs`, `view_state.rs`
    (`PasteOrigin`), `terminal/input.rs`, `key_vector_tests.rs`, `app_impl.rs`,
    `consent/outcome.rs`, `gui/kitty_clipboard.rs`, `fuzz/fuzz_targets/gui_reply.rs`, the
    `dec-mode-5522.toml` entry, the changelog fragment, lock files.
  - **Verification:** `cargo xtask test` (16,120), clippy, `check-windows`, `check-macos`,
    `cargo deny check`, machete, `vt check`, changelog check, fuzz-replay. Callgrind against
    146.15: `pty_read` −0.19%, the rest within noise.

### 146.17 — Payload-free logs

- **Scope:** every log line in `terminal_handler/kitty_clipboard.rs`, `osc_kitty_clipboard.rs`,
  the OSC 52 path and the GUI read path, plus log-capture tests.
- **What:** confirm the merged 186.C4 rule redacts OSC 52 and OSC 5522 in the trace ring. Lines
  carry the packet type, the MIME count, lengths and the status only. Never data, a MIME name, `pw`
  or `name`.
- **Tests:** a full-parser log capture of every path finds no payload bytes.
- **Done (2026-12-19).** Scope widened by the task lead to the read, paste-event and GUI modules
  written since, and to the clipboard backends (MIME names there come from programs in the
  terminal). The trace ring already redacts OSC 52 and OSC 5522 (only the structural numbers are
  allow-listed in `ansi_components/osc.rs`). Fixed: two Wayland `debug!` lines printed the
  requested MIME name; `MimeType`'s and `PastePlan::Receive`'s `Debug` printed it (now
  length-only). Tests: `tests/kitty_clipboard_logs.rs` drives every OSC 5522 path (writes,
  damaged writes, reads through each consent outcome, policy refusals, listing, paste event and
  token read) and OSC 52 at trace level with marker bytes, checking raw, base64, hex and decimal
  forms (mutation-checked); a drain capture in `rendering.rs`; a test-only `log_capture` helper
  in `freminal-clipboard` (no new dependency) for the Wayland lines. X11, macOS and Windows log
  lines were audited by reading. Verified: `cargo xtask test` (16,129), clippy,
  `check-windows`, `check-macos`, `test-wayland`.

### 146.18 — Fuzz

- **Scope:** `fuzz/seeds/kitty_clipboard_parse/`, `fuzz/seeds/terminal_state/` (5522 sequences;
  the target keeps reads denied), the `gui_reply` target (the new variants),
  `fuzz/nightly-plan.txt` and `fuzz/README.md`.
- **What:** a 300 s run of each affected target. Each finding becomes a `146.CN` entry, with its
  reproducer committed together with its fix.
- **Done (2026-12-19).** Seeds: 9 `terminal_state` (OSC 5522 writes with `walias` and splits at
  non-multiple-of-4 offsets, aborts by bad base64, CAN and SUB, an over-cap MIME name, reads and
  listing denied under the target's `read_policy: Off`, `?5522` set/reset/DECRQM/RIS, OSC 52
  selections, empty, binary and all-digit data) and 14 `gui_reply` (every `KittyClipboardWrite`
  status, hostile and missing tags, every `KittyClipboardData` shape). The 64 KiB packet cap is
  exercised by `string_caps` (it has an OSC 5522 case), not by a seed over `terminal_state`'s
  32 KiB `max_len`; the paste-event path runs through `gui_reply` (the `terminal_state` harness
  drops window commands). README rows for `terminal_state` and `gui_reply` updated; nightly plan
  unchanged.

  | Target                  | Execs      | exec/s  | cov    | ft      | Findings |
  | ----------------------- | ---------- | ------- | ------ | ------- | -------- |
  | `kitty_clipboard_parse` | 55,201,292 | 183,392 | 401    | 1,140   | none     |
  | `terminal_state`        | 64,080     | 212     | 24,554 | 109,879 | none     |
  | `gui_reply`             | 4,735,944  | 15,734  | 1,571  | 3,131   | none     |
  | `ansi_parser`           | 244,685    | 812     | 5,961  | 33,377  | none     |
  | `string_caps`           | 2,055      | 6       | 3,878  | 11,171  | none     |

  300 s each, no crash, timeout or OOM, so no `146.CN` entry. fuzz-replay passes (14 targets).

### 146.19 — Documentation

- **Scope:**
  - `docs/vt/sequences/osc/osc-5522.toml` (to `done`) and `osc-52.toml`.
  - A new `docs/vt/sequences/dec-mode/dec-mode-5522.toml` (if Q146.2 is signed off).
  - `csi-xtsave.toml`.
  - `docs/kitty-protocols.md` (lines 24, 172–174 and 208).
  - A new clipboard section in `Documents/KITTY_PROTOCOL_REFERENCE.md`, with the differences
    (`?5522` notes at `:1240` and `:1329` updated).
  - The user docs page for the policies.
  - A `changelog.d/` fragment.
  - Then `vt check`, `lint-markdown`, `changelog check` and `site-data`.
- **Done (2026-12-19).** `osc-5522.toml` is `done`; `dec-mode-5522.toml` and `osc-52.toml` got
  their last notes (a paste with reads off; a GUI-answered reply can follow a DA1);
  `csi-xtsave.toml` was already right. `docs/kitty-protocols.md` has a new Clipboard section (the
  three `[security]` options, the prompt and "Allow for this session", paste events,
  per-platform support, macOS and Windows marked as not yet run). There is no separate policies
  page, so the policy text lives there beside the page's other `[security]` option.
  `KITTY_PROTOCOL_REFERENCE.md` has a "Clipboard (OSC 5522 and OSC 52)" section with the limits,
  every difference from kitty and the spec, and the backend table; the roadmap row and the
  `?5522` notes are updated. The `kitty-clipboard` changelog fragment gained a platform sentence.
  Verified: `vt render` and `vt check`, `lint-markdown`, `changelog check`, `site-data`.

### 146.20 — Manual check (maintainer)

- **Scope:** no code.
- **What:** the maintainer runs `kitten clipboard` (read, write, MIME types, `--use-primary`) and a
  program that uses paste events, on Wayland, X11, macOS and Windows as available. Differences
  become `146.CN` entries.
- **Steps (prepared 2026-12-19; not yet run).** Build and start the branch:
  `cd /home/fred/GitHub/freminal-146 && nix develop . --command cargo run --release`. Get the
  kitten with `nix shell nixpkgs#kitty` and check its option spellings with
  `kitten clipboard --help` (the steps use `--get-clipboard`/`-g`, `--mime`/`-m`, `--alias`,
  `--use-primary`, `--password`, `--human-name`). In each freminal session:
  1. **Write text:** `echo hooray | kitten clipboard`. Expect no error; pasting in another app
     gives `hooray`.
  2. **Read with a prompt:** `kitten clipboard -g`. Expect freminal's prompt naming the tab and
     pane (not the program). Allow: `hooray` is printed. Run again and Deny: the kitten reports a
     permission error.
  3. **Listing without a prompt:** `kitten clipboard -g -m . /dev/stdout`. Expect the type list
     and no prompt.
  4. **Images:** `kitten clipboard picture.png`, then paste into an image editor or browser
     (Wayland: `wl-paste -l` lists `image/png`). Copy an image in a browser, then
     `kitten clipboard -g out.png`; `out.png` opens. Optionally an alias:
     `kitten clipboard --mime image/png --alias image/x-test picture.png`, then
     `wl-paste -t image/x-test | cmp - picture.png` (Wayland).
  5. **PRIMARY (Linux):** `echo sel | kitten clipboard --use-primary`, then middle-click in another
     app pastes `sel`; `kitten clipboard -g --use-primary` reads it back after the prompt. On macOS
     and Windows both report the location as unsupported (`ENOSYS`).
  6. **Session allow:** `kitten clipboard -g --password secret --human-name test /dev/stdout`.
     The prompt offers "allow for this session"; choose it. Run the same command again: no prompt.
     With `--password` but no `--human-name`, the prompt offers no session choice.
  7. **Read policy off:** set `[security] kitty_clipboard_read = "off"` (Settings, Security tab),
     then step 2 and step 3: both refused at once, no prompt. Set it back to `"ask"`.
  8. **OSC 52:** `printf '\e]52;p;%s\a' "$(printf hi | base64)"`, then middle-click pastes `hi`
     (Linux). Binary: `head -c 64 /dev/urandom > /tmp/b; printf '\e]52;c;%s\a' "$(base64 -w0 < /tmp/b)"`,
     then `wl-paste | cmp - /tmp/b` (Wayland) or `xclip -o -selection clipboard | cmp - /tmp/b`
     (X11).
  9. **Paste events:** `printf '\e[?5522h'; cat -v`, then paste (Ctrl+Shift+V, the menu, and
     middle-click). Expect `^[]5522;type=read:status=OK:pw=…`, a `DATA` packet with `mime=Lg==`
     and `DONE`, each with the same `pw` (middle-click adds `loc=primary` on `OK`), and no pasted
     text. Ctrl+C, then `printf '\e[?5522l'`; a paste is ordinary text again. With the read policy
     `off`, a paste stays ordinary text even with the mode set.
  10. **X11 only:** with a clipboard manager running, copy text in freminal (step 1), quit
      freminal, paste in another app: the text survives.
  11. **Windows:** steps 1–4 and 6–9 (Notepad and Paint for pasting); this is the first run of the
      Windows backend on a real machine (null-owner writes in particular).
  12. **macOS:** steps 1–4 and 6–9 (TextEdit and Preview); the first run of the macOS backend.

### 146.21 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or becomes
a scheduled `146.CN` entry.

- **Done (2026-12-19).** Conformance review → 146.C7; whole-branch adversarial review → 146.C8;
  focused reviews of the fixes → 146.C9 (with R146.27) and 146.C10 (with R146.28). Final gate on
  `fde6bcd6` plus 146.C11: `cargo xtask test` (16,182), `test-wayland`, `test-x11`, clippy, machete,
  `cargo deny check`, `check-docs`, `check-windows`, `check-macos`, fuzz-replay, `vt check`,
  changelog check, `lint-markdown`, `cargo fmt --check`; the unsafe scan of `freminal-clipboard` and
  `freminal-windowing` is unchanged.
  - **Callgrind (Ir, base `a16fc390` → head):** ascii 873,831 → 873,833; cjk 2,980,491 →
    2,980,493; emoji 3,235,640 → 3,235,641; parse_prompts 7,830,463 → 7,841,263 (+0.14%);
    parse_links 3,228,847 → 3,236,647 (+0.24%); osc_prompts 9,731,997 → 9,760,833 (+0.30%);
    pty_read 33,756,655 → 33,756,655; reply 1,398,080 → 1,397,234; idle_pump 190,016 → 100,016;
    osc52 5,961,634 → 5,204,964 (−12.7%); key_input 380,315 → 380,315. Exact replicas of the
    timed `handle_incoming_data` rows (fresh `TerminalState::default()` per iteration, the
    state dropped inside the timed routine): cjk +813, combining +845, emoji +815, mixed +813,
    `reply_path/text_only` +474 Ir (all ≤ 0.04%); `handle_incoming_data` itself is equal
    (2,262,659 → 2,262,660), the constant is the drop of the handler state this task added.
  - **Timed (Criterion, `taskset -c 14`, `setarch -R`, PSI `some avg10` < 2, idle ≥ 90%, two
    alternated passes of every row, then three of the rows over 5%):** within ±5% except
    `encode_key/kkp_mix` (+6.7%), `clipboard_routing/empty` (+9%, ~1 ns), `paced_replies/
    pump_idle` (+3–6%, sub-ns) and `reply_path/text_only_4096` (+6% best, noisy). None is a
    regression: key encoding and `route_clipboard_commands` have no diff in this task (layout
    only); `pump_idle` runs fewer instructions than base; `text_only` is +0.04% Ir. The rows
    first seen at +56–80% (`handle_incoming_data` emoji, mixed) were within ±1% on the re-run.
- **146.C11 — rustdoc links broken since 146.10.** *Surface:* `check-docs` in the final gate.
  *Impact:* two intra-doc links (`KittyClipboardParse` in `freminal-common`'s
  `kitty_clipboard.rs`, `MAX_REQUEST_TAG_BYTES` in `osc_kitty_clipboard.rs`) did not resolve, so
  `cargo xtask check-docs` (part of `cargo xtask ci`) failed; the per-subtask gates did not run
  it. *Fix:* fully qualified link targets. *Verification:* `check-docs` clean. *Scheduling:* this
  task; done with 146.21.

### Task 146 cleanup entries

- **146.C1 — CI does not run the live X11 clipboard test.**
  - *Surface:* 146.6 (`freminal-clipboard/tests/x11_clipboard.rs`, gated on
    `FREMINAL_X11_TEST=1`).
  - *Impact:* the owner thread, INCR, the read limits and the manager handoff are only proven
    live by hand; a regression would pass CI.
  - *Fix:* a `cargo xtask test-x11` command that runs the test under `xvfb-run` in a shell that
    has Xvfb (`wayland-test` or `gl-pixel`), and a step in the CI job that runs
    `test-wayland`.
  - *Verification:* the CI job runs it and fails when the test is broken on purpose (checked
    locally).
  - *Scheduling:* this task, before 146.21.
  - **Done (2026-12-19):** `cargo xtask test-x11` (`xtask/src/test_x11.rs`; refuses without
    `xvfb-run`, naming the shells) runs the test under `xvfb-run`; a step after `test-wayland` in
    `wayland-test.yml` runs it in `.#wayland-test` (which carries Xvfb). Locally: passes (exit 0);
    with one assertion flipped it fails (exit 1). Note: `wayland-test.yml` is
    `workflow_dispatch`-only and advisory, like the Wayland test it joins, so the X11 test runs
    when that workflow is dispatched, not on every PR.
- **146.C2 — X11 atoms are created without a bound across writes.**
  - *Surface:* 146.6 (`x11/owner.rs`, `intern_many` on every `set_content`); found while
    reviewing 146.8's registration budget.
  - *Impact:* every new name a program offers creates a permanent atom on the X server. Each
    write is capped (`MAX_OFFERED_NAMES`), but repeated writes with fresh names grow the user's
    X server without limit.
  - *Fix:* a process-lifetime budget of 256 created names, as on Windows. A name the server
    already knows (`InternAtom` with only-if-exists) costs nothing; past the budget, a new name
    is not offered.
  - *Verification:* unit tests at the cap, one past, and for a known name; the live X11 test.
  - *Scheduling:* this task, right after 146.8.
  - **Done (2026-12-19):** `x11/atom_budget.rs` (`MAX_CREATED_ATOM_NAMES` 256, one budget per
    owner thread; freminal makes one clipboard). `set_content` checks names with only-if-exists
    first; only unknown names spend budget, and only admitted ones are created. A write left
    with nothing to offer fails `NotRepresentable` without taking ownership. Unit tests at the
    cap, one past, known and repeated names; live case `atom_budget_bounds_new_names`.
    Verified: `cargo xtask test` (15,773), clippy, `check-windows`, the live X11 test, `unsafe`
    scan identical.
- **146.C3 — CI does not run the live Windows clipboard test.**
  - *Surface:* 146.8 (`windows/live_tests.rs`, gated on `FREMINAL_WINDOWS_CLIPBOARD_TEST=1`).
  - *Impact:* the Windows backend's clipboard calls are only compile-checked.
  - *Fix:* set the variable for the test step of the `windows-latest` job (the runner's
    clipboard belongs to the job), together with 146.C1.
  - *Verification:* the job runs the test and it passes.
  - *Scheduling:* this task, with 146.C1, before 146.21.
  - **Done (2026-12-19):** `ci.yml`'s `test` step sets `FREMINAL_WINDOWS_CLIPBOARD_TEST=1` on
    `windows-latest` only (empty elsewhere, which skips). Proven only by the PR's CI run.
- **146.C4 — the macOS test build does not compile.**
  - *Surface:* 146.8 (`freminal-clipboard/src/lib.rs`): `windows_formats` is compiled under
    `cfg(test)` on every platform, but the `formats` module it imports was gated off on macOS.
    Found by `cargo xtask check-macos` after main (with that command) was merged in.
  - *Impact:* the `macos-latest` CI test job would fail to build `freminal-clipboard`'s tests.
  - *Fix:* `formats` is also compiled under `cfg(test)`.
  - *Verification:* `cargo xtask check-macos`, clippy, `check-windows`, the crate's tests.
  - **Done (2026-12-19)** in its own commit, before 146.7.
- **146.C5 — CI does not run the live macOS clipboard test.**
  - *Surface:* 146.7 (`macos/live_tests.rs`, gated on `FREMINAL_MACOS_CLIPBOARD_TEST=1`).
  - *Impact:* the macOS backend's pasteboard calls, thread handshake and drop are only
    compile-checked.
  - *Fix:* set the variable for the test step of the `macos-latest` job, together with 146.C1
    and 146.C3 (a GitHub-hosted macOS runner has a login session and a general pasteboard).
  - *Verification:* the job runs the test and it passes.
  - *Scheduling:* this task, with 146.C1 and 146.C3, before 146.21.
  - **Done (2026-12-19):** `ci.yml`'s `test` step sets `FREMINAL_MACOS_CLIPBOARD_TEST=1` on
    `macos-latest` only. Proven only by the PR's CI run.
- **146.C6 — the Wayland guest records a foreign offer's MIME names without a bound.**
  - *Surface:* 146.5 (`freminal-clipboard/src/wayland/`, the offer's recorded names, listed by
    `formats()` through `fold_for_listing`); found in 146.13's review.
  - *Impact:* another Wayland client can offer any number of names; each is stored for the
    offer's life and listed. The GUI cuts the listing at 1024, but the memory is unbounded.
  - *Fix:* the names are stored by smithay-client-toolkit's data offer, not by freminal, so that
    storage stays as in every Wayland client. freminal's copies (`CurrentOffer::mime_types`,
    taken on every paste plan, MIME read and listing) stop at a named bound (1024, the other
    backends' listing bound), with a payload-free debug of the count.
  - *Verification:* a unit test at the bound and one past; `test-wayland`.
  - *Scheduling:* this task, right after 146.13.
  - **Done (2026-12-19):** `MAX_OFFER_NAMES` (1024) and the pure `bounded_names` in
    `wayland/offer.rs`; `CurrentOffer::mime_types` copies at most that many (the first ones).
    Unit test at the bound and one past; `cargo xtask test`, clippy, `check-windows`,
    `check-macos`, `test-wayland`.
- **146.C7 — spec-conformance review findings.**
  - *Surface:* the mandatory conformance review before 146.21 (2026-12-19), against kitty's
    `clipboard.rst` (master and 0.51.1) and the paste-events spec.
  - *Findings and fixes:*
    - R1: write data (`wdata`) accepted unpadded and interior-padded base64 → a strict end of
      each type (no data after a closing `=`, a finished quantum at the end), `EINVAL` otherwise.
    - R2: the `walias` and read payloads used the lenient decoder → `decode_strict` (a bad read
      is ignored, a bad `walias` is `EINVAL`). The raw `.` listing stays as an extension.
    - R3: MIME lists split on spaces only → any ASCII whitespace (paste-events spec; kitty).
    - R4: a failed listing answered a read `EIO`, which the spec does not allow for reads →
      `EBUSY`.
    - R5: an empty or failed listing sent no paste event and no text → the event is sent with an
      empty listing (the spec's MUST).
    - N2: an empty listing sent no `DATA` → one empty `DATA:mime=Lg==` (kitty, paste-events
      spec). A zero-length type keeps its one empty `DATA` (recorded).
    - N3: up to 8 paste passwords stayed live → a new paste event drops older passwords for the
      same location, so only the current one works.
    - N6: an empty write's outcome was untested → pinned by a test and recorded.
    - N1, N4, N5 and the stale statements: documentation (CW7 against the GUI `EBUSY`; the raw
      `.` as an extension; `osc-5522.toml`'s summary; strict payloads, whitespace lists and read
      statuses in the reference).
    - Requirement-map gaps (whitespace lists, the closed read-status set, the paste-event MUST,
      the current-token rule, "all available types" against the 1024 listing cap) are covered by
      the fixes and documented.
  - *Verification:* tests for each fix; the full verification suite; callgrind.
  - *Scheduling:* this task, before 146.21.
  - **Done (2026-12-19).** R1: the OSC 5522 write path uses a strict stream decoder
    (`StreamDecoder::strict()`; OSC 99 stays lenient), so an unfinished quantum or data after a
    closing `=` is `EINVAL`, while a quantum split across packets still joins. R2: `walias` and
    read payloads use `decode_strict` (the raw `.` stays an extension). R3: whitespace-separated
    lists. R4: a failed listing or an unexpected answer is `EBUSY` (`Unsupported` stays
    `ENOSYS`); an audit found no other read path answering outside ENOSYS/EPERM/EBUSY. R5 and
    N2: an empty or failed listing is still a paste event, and every empty listing carries one
    empty `DATA:mime=Lg==`. N3: a new paste event retires older passwords for its location, so
    at most one per location is live; `MAX_LIVE_PASTE_TOKENS` (8) stays as a defensive bound
    only. N6: an empty write is admitted and every backend refuses it, so it answers `EIO`
    (pinned by a GUI test). Docs: the reference, `osc-5522.toml` and `dec-mode-5522.toml`
    updated (differences 18–20, the CW7 note). Note: the killed first implementer was still
    running after the restart and edited five of these files alongside the relaunch; the
    relaunch reviewed and kept those edits (no duplicates; the task lead re-checked the diff).
    Verification: `cargo xtask test` (16,147), clippy, machete, `check-windows`, `check-macos`,
    `vt check`, `lint-markdown`, changelog check, fuzz-replay.
- **146.C8 — adversarial review findings (146.21).**
  - *Surface:* the whole-branch `reviewer` pass of 146.21 (2026-12-19).
  - *Findings and fixes:*
    - R1 (blocking): the GUI starts every requested type's read at once, but X11 allows 4
      concurrent reads and macOS queues 16; the rest fail at once with `TimedOut` and are left
      out as if absent (confirmed live under Xvfb: 8 types, 4 dropped). Fix: a read's types are
      read one after another; regression tests with a bounded fake starter and an 8-type read
      in `tests/x11_clipboard.rs`.
    - R2: the 64 MiB read cap is applied only after every type is read, so one read can hold
      up to 64 × 64 MiB. Fix: with sequential reads, stop once the budget is spent and give each
      type the budget left as its limit where the windowing API takes one.
    - R3: turning `kitty_clipboard_read` off while a read is with the GUI did not stop its
      data. Fix: re-check at the outcome; `EPERM`.
    - R4: "Allow for this session" was not tied to the location the prompt named. Fix: the
      allow-list keys on password and location.
    - R5: a stale "reads are not handled yet" comment in `osc.rs`.
    - R6: `CSI ? 5522 l` left paste passwords live. Fix: turning the mode off drops them.
    - R7: a paste event arriving while an `id`-less read reply streams was interleaved with it.
      Fix: the paste event waits until that stream ends.
    - R8: macOS places at most 32 types but the write path accepts 64 and answers `DONE`. Fix:
      the caps agree (or the GUI answers `EFBIG`), whichever the 32's reason allows.
    - R9: a paste password reads the selection as it is at read time (spec behaviour, 60 s
      bound). Fix: documented in the user docs and the reference.
  - *Verification:* tests per fix; full suite; `test-x11`, `test-wayland`; callgrind.
  - *Scheduling:* this task, before the final report.
  - **Done (2026-12-19).** R1: `KittyReads` reads a request's types one after another (each
    `finish` starts the next; a closed pane stops the chain); kitty read tokens are routed by
    `FreminalGui::finish_clipboard_read`, which has the window handle the starter needs. R2: a
    running total; once 64 MiB is kept no further type is started. The windowing API takes no
    per-read limit, so peak memory is the kept total plus one type at the backend's own cap.
    R3: the policy is re-checked when the GUI answers (`EPERM`). R4: the session allow-list
    keys on password and location. R5: comment. R6: `CSI ? 5522 l` (and XTRESTORE) drops
    passwords and a held event. R7: a paste event arriving while a read reply streams is held
    (at most one; a newer replaces it) and sent after that reply's `DONE`; symmetrically a read
    answer arriving while a paste event streams waits for it (`ReadState::AnswerHeld`, the
    policy re-checked on release); the hook is in `pump_paced_replies` (`HeldReplyRelease`).
    R8: the macOS 32-type cap had no platform reason; Windows had the same one (each type is one
    format). Both now use the shared `freminal_clipboard::MAX_WRITE_TYPES` (64), pinned to the
    handler's cap by a GUI test (the Windows history above, `MAX_WRITE_FORMATS` 32, is
    superseded). R9: documented. Follow-up from the fix review: a type whose read *failed*
    (`TimedOut`, `Unavailable`, `NoSerial`, `Backend(Occupied | Other)`, e.g. X11's
    process-wide 4 reader slots used by other panes) ends the whole read with `EBUSY` and no
    data; a type that is absent or can never be given (`Empty`, `Unsupported`, `TooLarge`,
    `NotRepresentable`, `ContentNotAvailable`, `ConversionFailure`) is still left out. Docs: the
    reference, `osc-5522.toml`, `dec-mode-5522.toml`, `docs/kitty-protocols.md`. The release
    hook first ran on every pump (`idle_pump` +179% in callgrind); it now runs only when a stream
    ended in the pump or through `cancel_paced_replies`, and the idle path is a bare emptiness
    check (`idle_pump` 100,016 Ir, below the 190,016 baseline; the other ten unchanged).
    Verification: `cargo xtask test` (16,162), clippy, machete, `check-windows`, `check-macos`,
    `test-x11`, `test-wayland`, `vt check`, `lint-markdown`, fuzz-replay.
- **146.C9 — review of the 146.C8 fixes.**
  - *Surface:* a focused `reviewer` pass over `7e9df22d` (2026-12-19).
  - *Findings and fixes:*
    - R1: a paste event arriving while another paste event streams started a second stream
      beside it (interleaved, and `paste_stream` tracked only the newer one, so a held read
      answer could be released while the older still streamed). Fix: hold it too (the newer
      replaces a held one); release only when neither a read reply nor a paste event streams.
    - R2 and the wider case: a kitty read status packet (`EPERM` on the policy re-check,
      `EBUSY` for a second read, `ENOSYS`, consent `EPERM`/`EBUSY`) is written at once and can
      land inside a streaming paste event. Fix: while a paste event streams, these wait (bounded)
      and are sent after its `DONE`, in order.
    - R3: no test for the policy switched off while an answer is held. Test added.
    - R4: the GUI's kitty token routing in `finish_clipboard_read` was untested. Fix: factor the
      routing so a test can drive it with a fake starter.
    - R5: `MAX_WRITE_TYPES`'s doc named macOS only.
    - R6: after a type is left out for passing the 64 MiB budget, later types were still read
      in full and discarded. Fix: no further type is started once one is left out for the
      budget, so a read transfers at most the budget plus one type.
    - R7: two tests built 60,000-name listings (about 9 s each). Fix: a blocked writer; three
      older slow tests of this task likewise.
    - Fix review: a status can also land inside a plain read reply's stream; and every OSC 5522
      status went through the droppable reply path, contrary to 102.C4. Fixed per R146.27.
    - **R146.27 (maintainer ruling, 2026-12-19).** One paced status source per pane carries
      every OSC 5522 status: read and write, PTY side and the GUI-answered write `DONE`
      (fulfils 102.C4). Normal case: statuses wait while a read reply or paste-event stream
      runs, then go out in order. Flood case: past 16 waiting statuses the source starts at once
      and takes turns with the stream (interleave accepted only then). Hard cap: 4,096 waiting
      statuses (a named constant); past it a status is dropped and counted like an ordinary
      reply, with a payload-free warning. The earlier "drop the newest past 16" design was
      rejected.
  - *Verification:* tests per fix; full suite; callgrind.
  - *Scheduling:* this task, before the final report.
  - **Done (2026-12-19).** R1: a paste event is held while a read reply or another paste event
    streams; a held one is released only when neither runs. R3, R4 (`route_kitty_read`), R5, R6
    (after a type left out for the budget, nothing more is read) and R7 (blocked-writer tests)
    as listed. R146.27: `terminal_handler/kitty_clipboard_status.rs` queues every OSC 5522
    status (read, PTY write, and the GUI write `DONE`, now handled in `handle_gui_reply`) and
    writes it through a paced source under `ProtocolOwner::KittyClipboardStatus`
    (`MAX_STATUSES_BEHIND_A_STREAM` 16, `MAX_QUEUED_KITTY_CLIPBOARD_STATUSES` 4,096, past which
    `note_dropped_reply` counts and warns). A refused start (`Full`) keeps the statuses and is
    retried whenever a source ends; a read reply or paste event waits while statuses drain.
    Tests: a stalled reader gets every status in order; 20 statuses during a stream, each once
    and in order; the cap at 4,096 and 4,097; RIS, DECSTR, `?5522 l` and a policy change lose
    none; no slot free. Callgrind unchanged (`idle_pump` 100,016; the rest within ±2 Ir or
    lower). Verification: `cargo xtask test` (16,178), clippy, machete, `check-windows`,
    `check-macos`, `test-x11`, `test-wayland`, `vt check`, `lint-markdown`, changelog check,
    fuzz-replay.
- **146.C10 — review of the paced status source (146.C9).**
  - *Surface:* a focused `reviewer` pass over `e27b23b3` (2026-12-19).
  - *Findings and fixes:*
    - R1 (blocking): a read whose named types are all unusable took a shortcut straight to
      streaming, skipping the hold while statuses drain, so a status could land inside its
      stream with only two waiting (probe: `EBUSY:id=b1` between `OK:id=z1` and `DONE:id=z1`).
      Fix: the shortcut goes through the same gate as a GUI answer; regression test from the
      probe.
    - R2: the 16/17 test's ordering assertion could never fail (its pattern never matched a
      paste event's `DONE`). Fix: assert the first status precedes that `DONE`.
    - R3: the docs said every later status also takes turns with the stream after an overflow;
      the source ends when empty, so later ones wait again until 17 build up. Fix: reword.
    - R4: releasing a held paste event reported `Sent` even when nothing started, which could
      leave a held read answer waiting. Fix: report `Sent` only if the event is streaming.
    - R5: a following DA1 can overtake a queued status (a running source was not pumped inline;
      paced chunks are admitted below a quarter of the queue's limits). Fix: a status not held
      behind a stream is always pumped inline, so it precedes a following DA1 as every reply
      does. Remaining cases per R146.28.
    - **R146.28 (maintainer ruling, 2026-12-19).** A status may follow a DA1 sent after it in
      two cases only, both accepted and documented: while a read reply or paste event streams in
      the pane (the status waits for it per R146.27; support is detected by DECRQM `?5522`, and
      `kitten clipboard` does not use DA1), and while the program has stopped reading its
      replies (the status waits for room; DA1 is queued directly). Holding DA1 was rejected as a
      change to existing replies.
    - R6: no test pinned that the raw `write_gui_reply` arm writes nothing for
      `KittyClipboardWrite`. Fix: a test like its siblings.
  - *Verification:* tests per fix; full suite; callgrind.
  - *Scheduling:* this task, before the final report.
  - **Done (2026-12-19).** R1: the empty-types shortcut goes through
    `receive_kitty_clipboard_read_outcome` (the only other caller of
    `stream_kitty_clipboard_read` is already past the gate); test from the probe. R2: the
    overflow test matches the paste `DONE` and asserts the first status precedes it. R3: docs
    reworded. R4: the release reports `Sent` only when the paste event streams (test with a
    failing random source). R5: inline pump; test `a_status_queued_behind_a_running_status_
    source_is_written_before_a_following_da1`; the existing reads-off `EPERM`-before-DA1 tests
    pass; the module doc, the reference and `osc-5522.toml` state R146.28's two cases. R6: test
    in `pty_writer.rs`. Verification: `cargo xtask test` (16,182), clippy, `check-windows`,
    `check-macos`, `vt check`, `lint-markdown`, fuzz-replay; callgrind unchanged.
- **146.C12 — PR #667 CI failures and review threads.**
  - *Surface:* PR #667 at `7d2cfcb3`: `Test windows-latest`, CodeQL (26 alerts), `codecov/patch`
    (82.69% against 92.75%), 31 CodeRabbit threads.
  - *CI items:*
    - **W** — `Clipboard::windows` returns `Unavailable` on the runner. Root cause: the
      reachability probe is `GetClipboardSequenceNumber() != 0`, and that number is 0 in a
      session where nothing has been copied yet (a fresh runner; a user's machine right after
      login). Fix: probe by opening the clipboard; only an access-denied open is `Unavailable`.
      `choose_backend` already falls back to arboard on `Unavailable` (`WindowsFailed`).
    - **Q1** — 24 "hard-coded cryptographic value" alerts in `kitty_clipboard_read.rs` tests;
      **Q2** — SHA-256 on the paste password (spec-mandated); **Q3** — "cleartext logging" in a
      `window_manipulation.rs` test assertion message.
    - **V** — patch coverage: 1,078 of the 1,169 missed lines are the live X11 and Wayland code,
      reached only by `test-x11` / `test-wayland`. Fix: `test-x11 --coverage`, uploaded under the
      existing carry-forward `wayland` flag by `wayland-test.yml`.
  - *Threads* (CodeRabbit comment ids): R1 `=` pins (…5564); R2 macOS read candidates (…5568);
    R3 macOS live-test sleeps (…5571); R4 macOS timed-out write applied later (…5574); R5 Wayland
    offer-test sleep (…5576); R6 `STRING` served as UTF-8 (…5578); R7 Windows empties before
    resolving formats (…5583); R8 X11 sweep before `next_command` (…5586); R9 X11 timestamp wrap
    (…5587); R10 X11 `MULTIPLE` (…5589); R11 config doc "every read prompts" (…5592); R12 config
    intra-doc link (…5594); R13 `WriteEntry` / `WriteInFlight` `Debug` (…5596); R14 log test uses
    the issued password (…5598); R15 RIS emits no reply (…5599); R16 windowing doc omits macOS
    (…5603); R17 GUI completion dropped on a full pane queue (…5626); R18 changelog wording
    (…8719); R19 `dec-mode-5522.toml` empty list (…8723); R20 reference heading (…8726); R21 DA1
    note (…8728); R22 X11 read past its total timeout (…8730); R23 LF inside OSC 5522 base64
    (…8734); R24 status at the 16-status boundary (…8739); R25 paste dropped when `?5522` turns
    on (…8743); R26 kitty and OSC 52 write order (…8748); R27 layout panes start with the
    conservative capability (…8754); R28 refused-write status dropped (…8757); R29 settings
    tooltip (…8761); R30 `gui_reply` fuzz has no pending read (…8764); R31 home-manager wording
    (…8767).
  - *Approach:* three batches, one implementer at a time: (A) `freminal-clipboard`, windowing
    doc and the pins: W, R1–R10, R16, R22; (B) emulator, GUI, docs, tests: Q1–Q3, R11–R15,
    R17–R21, R23–R31; (C) V.
  - *Verification:* tests per fix; full final gate; callgrind no regression from the 146.21
    numbers; `test-x11`, `test-wayland`.
  - *Scheduling:* this task, before the PR merges.
  - **Done (2026-12-19).** A `9ade151e`: W (open probe; access denied alone is `Unavailable`),
    R1–R10, R16, R22, plus the R4 gate reused for X11 copies (R8's stale apply). B `8e886dff`:
    Q3, R11–R15, R17–R21, R24–R31; kitty write answers never dropped, the write slot freed
    when the PTY side takes the answer (hard bound of one). C `d7f9dd80`: V. Declined: R23
    (the VT500 OSC string state ignores C0 controls for every OSC; parser-wide). Not changed:
    Q1 (test-only fixtures inside `#[cfg(test)]`), Q2 (dismissal). No regression test for R8
    (needs a live X server that withholds `PropertyNotify`) or R27 (needs a live
    `WindowHandle`). Gate: `cargo xtask test` (16,217), clippy, machete, `cargo deny check`,
    `check-docs`, `check-windows`, `check-macos`, `vt check`, changelog, `lint-markdown`, fmt,
    `test-wayland`, `test-x11`, fuzz-replay; unsafe scan unchanged. Callgrind flat against
    146.21 (largest: `ex_mixed` replica +0.46%).
- **146.C13 — PR #667 second review round.**
  - *Surface:* four CodeRabbit threads on the 146.C12 push and one CodeQL alert.
  - *Items:* S1 (…8908) the Wayland `STRING` conversion runs on the main thread before the
    send-slot check; S2 (…8915) contention on `OpenClipboard` also fails with error 5
    (clipboard-win 5.5.0 returns the last attempt's error unchanged), so the startup probe can
    pick the fallback for a whole session. Fix: no startup probe. arboard calls the same
    `OpenClipboard`, so falling back cannot help a refused window station; each operation
    reports its own failure. S3 (…8917) derived `Debug` on `Answer` / `PairAnswer` prints
    clipboard bytes, plus a sweep of `freminal-clipboard` for other payload-holding derived
    `Debug`; S4 (…8918) plain `test-x11` runs an instrumented build; S5 CodeQL
    `rust/cleartext-logging` at `window_manipulation.rs:733`.
  - *Verification:* tests per item; full gate; `test-x11` plain and `--coverage`;
    `test-wayland`; callgrind flat.
  - *Scheduling:* this task, before the PR merges.
  - **Done (2026-12-20).** S1–S5 as above; S6 (found in review): test waits in
    `freminal-clipboard` no longer poll with sleeps (`ThreadSlots` notifies a condvar on
    release; probes and socket polls elsewhere). The live Windows test still asserts
    `BackendKind::Windows`; a denied open fails each operation after five bounded attempts.
    Gate: `cargo xtask test` (16,226), clippy, machete, `cargo deny check`, `check-docs`,
    `check-windows`, `check-macos`, `vt check`, changelog, `lint-markdown`, fmt, `test-x11`
    plain and `--coverage`, `test-wayland`, fuzz-replay; unsafe scan unchanged; callgrind
    identical to 146.C12.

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
orchestrator widens Task 186. **Rescheduled (2026-12-18):** the orchestrator is fixing it now
on branch `fix/osc-payload-free-logs`. Tasks 104, 102 and 146 depend on that fix being merged
and do not duplicate it. 104.3, 102.18 and 146.17 each keep their new handler's logs within
its redaction rule, with log-capture tests.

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
same case and needs a real opener to reach, so it is covered by reading. **Closed 2026-12-19 (maintainer): covered by
reading; no test hook.**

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

## Task 197 — Closing a Pane Must Not Submit Typed Input (v0.13.3; complete 2026-12-20)

**Goal.** Closing a pane, tab or window must never run a line the user typed but did not
enter. Added and started on 2026-12-20. Branch `task-197/pane-close-teardown`, one PR
against `main`.

**Findings (recon 2026-12-20).**

- **The bug.** `impl Drop for UnixMasterWriter` (`portable-pty/src/unix.rs`) writes `\n`
  followed by the terminal's `VEOF` character when the writer is dropped. freminal's PTY
  writer thread (`run_terminal`, `freminal-terminal-emulator/src/io/pty.rs`) drops the writer
  when the pane's write channel disconnects, which is every pane, tab or window close. The
  newline completes whatever line sits in the shell's line editor, so the shell runs it; the
  `VEOF` on the now-empty line then ends the shell.
- **There is no hangup to fall back on.** Closing the master is supposed to hang up the
  terminal, but the master is not closed at teardown: the reader thread holds its own clone
  of the master fd (`try_clone_reader_termios`) and is parked in `read()`. It only returns
  when the child writes output (its `send` then fails and it exits) or every slave fd
  closes. Today the shell's reaction to the `\n` + `VEOF` is what unblocks it. Removing the
  write alone would leave the shell and the reader thread alive forever after a pane closes.
  WezTerm hit the same thing (its reader thread also holds the pty open) and its fix adds a
  `SIGHUP` to the foreground process group.
- **Upstream reference.** WezTerm PR #8490 (open, 2026-12-17) removes the `Drop` impl and,
  in its mux, also sends `SIGHUP` to the pty's foreground process group when a pane is
  killed. WezTerm is MIT; freminal writes its own fix and tests and credits #8490.
- **Windows** has no such `Drop`: the ConPTY writer is a plain pipe handle, and dropping the
  master runs `ClosePseudoConsole`, which ends the attached processes. Nothing changes there.
- **The exit log.** The child-watcher thread logs `portable-pty`'s raw `ExitStatus` with
  `{:?}`. For a signal death that type fabricates `code: 1`, which reads like an exit code
  (zsh really does exit 1 on `SIGHUP`; bash dies from the signal). It logs at `info` even when
  freminal itself ended the child by closing its pane.

**Rulings (task lead, delegated by the orchestrator, 2026-12-20).**

- **R197.1 — Freminal hangs up the child itself.** When the write channel disconnects while
  the child is still running and its output has not ended, the writer thread sends `SIGHUP`
  and `SIGCONT` to the terminal's foreground process group (when it is not the child's own)
  and to the child. On a real hangup the kernel signals only the session leader at once and
  the foreground group once the leader exits (POSIX 11.1.10; Linux
  `tty_signal_session_leader`, `disassociate_ctty`); freminal signals the group straight away
  because a leader such as `su` blocks `SIGHUP` and never exits. It then waits, on the writer
  thread, a bounded grace period (5 s) for the child to be reaped and sends `SIGKILL` to the
  child if it is still running (a shell that ignores `SIGHUP`). Nothing waits on the GUI
  thread. Peers: Alacritty sends `SIGHUP` and waits, kitty closes the master and sends `SIGHUP`
  to the child's group, xterm sends `SIGHUP` to the group; none escalates. WezTerm's
  `ChildKiller` escalates to `SIGKILL` after about 200 ms.
- **R197.2 — Natural exits are not signalled.** A child that was reaped, or whose output
  reached end of file, before the write channel disconnected is left alone; the reaper
  records it under the same lock the writer checks, so a reaped pid is never signalled by
  freminal's own bookkeeping.

### 197.1 — Plan

- **Scope:** this section, `MASTER_PLAN.md`, `PLAN_VERSION_130.md`.
- **Done (2026-12-20).** Section and index rows added.

### 197.2 — Failing tests first

- **Scope:** `portable-pty/src/unix.rs` (test module), `freminal-terminal-emulator/src/io/`
  (test module).
- **Tests:**
  - `portable-pty`: dropping the writer leaves a partly typed line untouched (no bytes reach
    the slave).
  - freminal's path: spawn an interactive `bash --norc --noprofile`, type `touch <dir>/ran`
    without Enter, wait for the echo, tear down the way the consumer thread does (shutdown
    flag, drop the read receiver and every write sender), wait for the child with a deadline,
    assert the file was never created and the child is gone.
- Both must fail on the unfixed code; evidence recorded here.
- **Done (2026-12-20), in `00dc538b` with 197.3–197.6** (a failing test cannot be committed on
  its own). Before the fix: the `portable-pty` test read `"typed\n\u{4}|end"` instead of
  `"typed|end"`. The interactive-`bash` test passed on the unfixed code: once the reader thread
  exits (its `send` fails on bash's own echo) the master really closes, and the kernel's
  `SIGHUP` usually beats bash to running the line, so that path is a race, not a guarantee. A
  second test makes it deterministic: `sh -c 'stty -echo; …; read -r line; eval "$line"'`
  writes nothing back, as `ssh` or `tmux` forwarding keystrokes would, so the reader stays
  parked and the `\n` + `VEOF` alone decide the outcome. It failed 20 of 20 runs before the
  fix. With the `Drop` removed but freminal's own hangup stubbed out, both end-to-end tests
  fail at the 10 s deadline (the shell never ends), which is the evidence for R197.1.

### 197.3 — The fix

- **Scope:** `portable-pty/src/unix.rs`, `portable-pty/src/lib.rs` (the `take_writer` doc),
  `freminal-terminal-emulator/src/io/`.
- **What:** remove the `Drop` impl; add the teardown of R197.1 and R197.2 behind a small
  shared state between the reader, writer and child-watcher threads.
- **Tests:** the 197.2 tests pass; a child that ignores `SIGHUP` is killed after the grace
  period; a child that already exited is not signalled.
- **Done (2026-12-20).** New `io/pane_teardown.rs` (`ChildTeardown`, `Hangup`,
  `HangupOutcome`, `HANGUP_GRACE` = 5 s); the writer thread calls `end_child_on_close` after its
  loop, also on the `take_writer` error path. Tests: hang-up within the grace period, `SIGKILL`
  for a child ignoring `SIGHUP`, no signal after a reap, and the foreground group (a `set -m`
  job behind a shell that defers `SIGHUP`; it fails with `Killed` if the group is not
  signalled). The macOS 20 ms sleep before `take_writer` is removed: its only stated purpose
  was the `VEOF` write.

### 197.4 — Exit log

- **Scope:** `freminal-terminal-emulator/src/io/`.
- **What:** log `ChildExitStatus::status_line()` instead of the raw `ExitStatus`; a child
  freminal hung up logs at `debug`, any other exit at `info`. The marker is a named enum.
  `portable-pty`'s `ExitStatus` is unchanged.
- **Tests:** the level choice, and the marker recorded for each kind of exit.
- **Done (2026-12-20).** `log_child_exit` logs `status_line()`; level from
  `Hangup::exit_log_level`, tested directly and through `log_capture`.

### 197.5 — `portable-pty` 0.9.4

- **Scope:** `portable-pty/Cargo.toml`, `Cargo.lock`, `portable-pty/vendored.md`.
- **What:** patch bump (a behaviour fix with no API change) and a numbered "Changes from
  upstream" entry crediting WezTerm PR #8490.
- **Done (2026-12-20).** Entry 14.

### 197.6 — Changelog

- **Scope:** one `changelog.d/` fragment, `kind = "fixed"`.
- **Done (2026-12-20).** `changelog.d/pane-close-typed-line.toml` (`tabs-and-panes`, Linux and
  macOS).

### 197.7 — Gates

`cargo xtask test`; clippy `--workspace --all-targets --all-features -D warnings`;
`cargo machete`; `cargo xtask check-windows`; `cargo xtask check-macos`;
`cargo xtask changelog check`; `cargo xtask lint-markdown`. Not a hot path: no benchmarks.

### 197.8 — Review

An adversarial `reviewer` pass over the whole diff, and a spec check of the teardown against
POSIX hangup semantics and bash and zsh `SIGHUP` handling (`huponexit`, job forwarding).
Every finding is fixed or becomes a `197.CN` entry.

- **Done (2026-12-20).** Spec check (S) and adversarial review (A), no blocking findings.
  - Fixed: the docs claimed freminal does what the kernel does on a hangup (S1, A2);
    `SIGCONT` to the foreground group, with a test of a stopped group (S2, A13); grace-period
    and pid-window wording (S10, S11, A6); the bash test wrote to the real `~/.bash_history`
    (A1, now `HISTFILE=/dev/null` and `HOME` in the tempdir); `hang_up_tests` could leave
    processes behind on failure (A4, kill-on-drop guard); the `take_writer` error path changed
    Windows (A5, now Unix only and it still applies resizes); `pane_closed` returns nothing
    (A7); the log matches on `Hangup` directly (A8, `exit_log_level` removed); bounded polls
    sleep 1 ms instead of spinning (A9); the `portable-pty` test read has a 1 s timeout (A10);
    the terminal is 400 columns so the echo is not wrapped (A11); changelog "ended" (A12).
  - Confirmed accurate: `SIGCONT` to the child, `su` rationale, `> 1` guard, bash and zsh
    behaviour (S3, S5–S7, S9); no existing behaviour depended on the EOF write (A).
  - Recorded: S4 and A3 as 197.C2. The pid window (A6) is 197.C1.
  - The brief's claim that Alacritty escalates to `SIGKILL` was refuted (S8); see R197.1.
- The stopped-group test was flaky (3 of 30) until it waited for `sh` to start `sleep` before
  stopping the group; 40 of 40 after. It is Linux only (it reads `/proc`).

### Task 197 cleanup entries

### 197.C1 — Signal sent in the window between reap and record

- **Surface:** 197.3 (`00dc538b`), task lead's own review.
- **Impact:** the child-watcher thread reaps the child with `Child::wait` and only then takes
  the teardown lock to record it. A pane closing in that window of a few instructions sends
  `SIGHUP` (and after the grace period possibly `SIGKILL`) to a pid that is already free. On
  Linux and macOS pids are handed out in sequence up to the system maximum, so reuse in that
  window is not a practical risk; on a system with random pid allocation (OpenBSD, FreeBSD with
  `kern.randompid`) it is less remote. WezTerm and Alacritty have the same window.
- **Scope of fix:** wait with `waitid(P_PID, pid, WEXITED | WNOWAIT)` (no reap), take the lock,
  then reap with `Child::wait` and record, so the pid stays a zombie, and therefore unusable,
  until the record. Needs nix's `process` feature in `freminal-terminal-emulator/Cargo.toml`,
  which is outside this task's file scope, or an equivalent wait in `portable-pty` (an API
  addition, so not a patch release).
- **Verification:** a unit test that the watcher records the exit before the pid is reaped.
- **Scheduling:** orchestrator decision at the review of this task's PR: either approve the
  one-line `Cargo.toml` feature here as a follow-up subtask, or fold it into the dependency PR
  that takes `portable-pty` to 0.10.0.
- **Ruling (maintainer, 2026-12-20):** approved inside Task 197.
- **Done (2026-12-20).** nix's `process` feature added. The child-watcher now runs
  `ChildTeardown::wait_and_reap`: `waitid(WEXITED | WNOWAIT)` waits for the exit without
  reaping, then the reap (`Child::wait`, immediate on a zombie) and its record happen under the
  teardown lock that `hang_up` signals under. A signalled pid is therefore running or a zombie,
  and a zombie's pid cannot be reused. Deterministic test
  `an_exited_child_stays_a_zombie_until_its_reap_is_recorded`: with the lock held, the watcher
  reports the exit and `kill(pid, 0)` still succeeds; it fails with the old reap-then-record
  order (forced through the fallback path). 20 of 20 runs pass. nix offers `waitid` only on
  Linux, Android and FreeBSD. macOS keeps the previous order, recorded as 197.C3; Windows needs
  nothing, since it sends no signals and its reap must stay outside the lock (the child ends
  only once the writer thread, which takes the lock, drops the master).

### 197.C2 — A process that keeps the slave open keeps a parked reader thread

- **Surface:** 197.8 review (spec S4, adversarial A3), against `00dc538b`.
- **Impact:** after the hang-up, a process outside the foreground group that ignores `SIGHUP`
  (a `nohup` or disowned job, a job under zsh `NO_HUP`) keeps the slave open. With a real
  hangup it would read end of file; here the reader thread's master clone keeps the line live,
  so the process keeps a working terminal and the reader thread stays parked until it writes.
  Not a regression: the old `\n` + `VEOF` path left the same thread and process behind.
- **Scope of fix:** `freminal-terminal-emulator/src/io/pty.rs` reader thread.
- **Approach:** make the reader wakeable (`poll` on the master and a self-pipe the writer
  signals after `hang_up`), so the reader drops its clone and the last master close is a real
  kernel hangup.
- **Verification:** a test that a `nohup` job holding the slave sees end of file or `EIO`
  after the pane closes, and that the reader thread exits.
- **Scheduling:** a new v0.13.4 task, numbered by the orchestrator at the review of this PR;
  it changes the reader's blocking model and is too large for this fix.
- **Moved to Task 199** (maintainer, 2026-12-20): "Wakeable PTY Reader", `PLAN_VERSION_130_4.md`.

### 197.C3 — macOS: the reap-and-record window stays open

- **Surface:** 197.C1 (this task), task lead.
- **Impact:** nix offers `waitid` with `WNOWAIT` only on Linux, Android and FreeBSD. On macOS
  the child-watcher still reaps before it takes the teardown lock, so a pane closing in that
  instant can signal a pid that was just freed. macOS hands out pids in sequence up to 99999,
  so reuse that fast is unlikely, but the guarantee is missing.
- **Scope of fix:** `wait_for_exit_without_reaping` in `io/pane_teardown.rs`; nix's `event`
  feature in `freminal-terminal-emulator/Cargo.toml` (not approved in this task).
- **Approach:** register `EVFILT_PROC` with `NOTE_EXIT` on a kqueue and wait for the event
  (`ESRCH` on registration means the child has already exited and is a zombie), then reap
  under the lock as on Linux.
- **Verification:** `an_exited_child_stays_a_zombie_until_its_reap_is_recorded` enabled on
  macOS, run by the macOS CI job.
- **Scheduling:** Task 199 (v0.13.4), which reworks the same teardown and may use kqueue for
  the wakeable reader on macOS as well; listed in its stub.
- **Moved to Task 199** (maintainer, 2026-12-20): carried into the stub's scope next to 102.C42,
  `PLAN_VERSION_130_4.md`.

### 197.C4 — Process-group number reuse between `tcgetpgrp` and `killpg`

- **Surface:** CodeRabbit on PR #672 (comment 4994497944, `pane_teardown.rs`), against `send_hangup`
  and the test helper `Leftovers::drop`.
- **Production (`send_hangup`): declined.** POSIX has no signal mechanism that proves a process
  group's identity (pidfds name processes, not groups). A group number cannot be reused while
  any member exists: the whole job would have to exit and be reaped, and the kernel would have
  to cycle through `pid_max` (4,194,304 on the maintainer's machine) and give that number to a
  new group leader, all in the microseconds between `tcgetpgrp` and `killpg` while the teardown
  lock is held. That is the same exposure as the kernel's own hangup of the foreground group
  and other terminals' signalling of it.
- **Tests (`Leftovers`): fixed.** `Leftovers::drop` sent `SIGKILL` to recorded group numbers
  even after a test passed, when those groups were long gone, leaving the test's whole duration
  as the window on a developer's machine. `Leftovers::disarm` now clears everything once a
  test's assertions pass, so the drop signals only on a failing or panicking path; a pid is
  still dropped from the list as soon as it is reaped.
- **Verification:** the `pane_teardown` tests pass (20 runs), clippy and `check-macos` clean.
- **Scheduling:** done in this task.

### 197.C5 — macOS CI: the foreground-group test signalled the job before it ran

- **Surface:** PR #672 CI, Test macos-latest: `the_terminals_foreground_group_is_hung_up_too`
  ended `Killed` instead of `Exited` after the full 10 s deadline.
- **Root cause (the test, not production).** The test treated "the terminal's foreground group
  is no longer the child's" as "the foreground job is running". With `set -m` the shell makes
  the job's group the foreground group while the forked child is still a copy of the shell,
  before it restores default signal handling and execs `sleep`. A `SIGHUP` sent to the group in
  that window reaches the copy's `trap 'exit 0' HUP` handler, which only records it, and the
  `exec` discards it. `sleep 600` then runs untouched, the outer shell keeps waiting for it,
  and the grace period ends in `SIGKILL`. It shows on macOS (`/bin/sh` is bash 3.2) and not
  on Linux (bash 5); 320 runs under load and 60 pinned to one busy CPU did not reproduce it
  on Linux, so the macOS CI run is the confirmation.
- **Production is unaffected.** On macOS the child-watcher reaps and then records the reap,
  which wakes `hang_up` at once: `a_child_that_exits_on_sighup_is_reaped_within_the_grace_period`
  passed there in 22 ms, as did both end-to-end pane-close tests. A pane closing in the same
  fork window would lose the job's `SIGHUP` in the same way and fall back to the child's
  `SIGKILL` after 5 s; the job left behind is the 197.C2 / Task 199 case.
- **Fix.** The foreground job is `/bin/sh -c 'echo ready; exec sleep 600'`: it prints `ready`
  only after its own `exec`, with default `SIGHUP` handling, and the test waits for that line
  on the master before it looks up the foreground group. No retry, timeout or platform skip.
- **Verification:** 20 of 20 runs on Linux; still fails (`Killed`) with the group `SIGHUP`
  removed; clippy and `check-macos` clean; macOS CI to confirm.
- **Scheduling:** done in this task.
- **Update (2026-12-20): not fixed.** The macOS CI run on `eb32d4e1` failed the same way
  (2 of 2 macOS runs; Linux never fails), so the fork-window explanation above is refuted as
  the cause. The `ready` wait passed there, so the job had been exec'd before the hang-up. The
  `ready` change stays: it removes a real ordering gap, but it is not this failure.
- **Production `send_hangup` already continues the child:** it sends `SIGHUP` then `SIGCONT`
  to the foreground group (when it is not the child's own) and then `SIGHUP` then `SIGCONT` to
  the child. A shell stopped before the hang-up is therefore continued; one that stops after
  it would not be.
- **Diagnostics added** (failure path only). The test runs `hang_up` on a thread, and if the
  child is not reaped by half the grace period it records, before the `SIGKILL`: the child pid
  and foreground group, the terminal's foreground group then, whether the child and the group
  are alive, and `ps -A -o pid,ppid,pgid,tpgid,stat,wchan,command` rows for the child, its
  children and both groups (state letter, terminal foreground group, wait channel). Everything
  goes into the panic message. Root cause and fix follow from the next macOS CI log.
- **Confirmed cause (2026-12-20, from the diagnostics on `8a924ce5`).** On macOS the outer
  shell had taken the terminal back, run its trap and begun exiting (`ps` state `E`, command
  `(bash)`, not yet a zombie) while `sleep`'s group was gone. XNU's `proc_exit` makes an
  exiting controlling process call `ttywait` before revoking the terminal
  (`bsd/kern/kern_exit.c`), and `ttywait` (`bsd/kern/tty.c`) sleeps while the output queue is
  not empty and the line is connected, until a signal or the drain timeout. The shell had
  written its job report when the job died, and the test had stopped reading the master after
  `ready`, so the exit waited for the test's `SIGKILL`. Linux does not wait for unread output
  at exit.
- **Production had the same gap, fixed in `51654db0`.** On close the consumer thread returns
  and drops the read channel (`freminal/src/gui/pty.rs`, `InputOutcome::Closed`); the writer
  thread keeps the master open through the hang-up's grace period (`end_child_on_close`); and
  the reader stopped at its first read after the close (the `send` failure in `run_terminal`'s
  reader). Anything the child wrote after that was never read: on macOS every exiting shell
  that printed anything on its way out waited 5 s and was killed, and on any platform a child
  writing more than the terminal buffer holds blocked until killed. The reader now keeps
  reading, and discarding, until the child has been reaped (`ReaderDelivery::Draining`,
  `ChildTeardown::child_reaped`). Test
  `output_written_while_the_child_exits_is_drained_after_the_close`: a child that writes
  about 400 KB from its `HUP` trap and exits 3 ends `Exited(3)` in about 0.1 s, and
  `Signalled(9)` after 5 s without the fix (deterministic on Linux).
- **Test fix.** The foreground-group test reads the master for its whole run, as freminal's
  reader does, instead of stopping at `ready`. The failure-only diagnostics stay.

## Task 195 — v0.13.3 Fuzz Coverage (v0.13.3; complete 2026-12-21)

**Goal.** Make fuzzing actually reach the three v0.13.3 protocols, with oracles beyond "does
not panic", and make "does fuzzing reach this change?" a question every change and every
release answers.

**Activated on 2026-12-20 (maintainer request).** Branch `task-195/fuzz-coverage`, one pull
request against `main`. Recon against `c4a1a6e3` found:

- **OSC 66 (Task 104)** is reached only through `terminal_state`, about 160–210 exec/s, which
  checks reply framing and crashes only. No target asserts the block-geometry invariants.
- **OSC 5522 (Task 146, merged)**: `terminal_state` runs with
  `KittyClipboardSupport::CONSERVATIVE` (read policy `Off`, PRIMARY unavailable, text only), so
  every read is refused at the gate, and it drops every window command, so no consent, read
  answer or write completion is ever answered. Consent, the session allow-list, paste
  passwords, the paced `OK`/`DATA`/`DONE` stream and the status queue run only in unit tests.
  `kitty_clipboard_parse` (1 nightly minute) covers the parser; `gui_reply` covers the reply
  serialiser.
- **OSC 5113 (Task 102, not merged)**: `terminal_state` runs with file transfer refused. The
  session state machine, path rules, writes, symlinks, held deltas, budgets and paced pumps
  are never fuzzed. 102.19 adds only the wire and `rsync_delta` targets. 102's review found an
  incomplete bounded-work fix (C22: one pump could still hash about 64 GiB) whose unit test
  checked one call; a stateful target with a work counter would have caught it.
- **Harness API.** Everything a fake GUI needs is public: `set_host_capabilities`,
  `internal.window_commands` (`RequestConsent`, `WithdrawConsent`, `ReadClipboardContent`,
  `SetClipboardContent`), `receive_consent_answer`, `write_gui_reply`
  (`KittyClipboardWrite`, `KittyClipboardData`, `KittyPasteEvent`) and
  `pump_paced_replies(PumpTrigger)`. Internal sizes (allow-list length, pending consents,
  paste tokens, write assembly) are private; the oracles observe them only through the
  written bytes and the window commands. Logs go through `tracing`;
  `freminal_terminal_emulator::log_capture` exists behind the `test-utils` feature.
- **Non-determinism.** Paste passwords come from `getrandom` and expire on `Instant` (60 s).
  Their value never changes control flow inside one execution, and expiry is out of reach in
  one run, so a reproducer still replays; the harness learns a password by parsing the paste
  event it wrote.

**Design (orchestrator).**

- **New targets are structured, not byte streams.** A stateful target decodes its input into
  operations (as `terminal_state_host_media` does) and builds each escape sequence itself, so
  the oracle knows exactly which requests were made and a corpus input stays meaningful when
  the harness changes. Each target may carry a small "raw bytes" operation so the parser's
  error paths interleave with the structured ones.
- **Oracle state lives in `fuzz/src/`**, one module per target, with unit tests that
  `fuzz-replay` runs (it lints and tests the fuzz crate first). Targets stay thin.
- **No production API changes.** If an oracle needs an internal size, the subtask stops and
  the question goes to the maintainer.
- **`test-utils` in the fuzz crate.** `fuzz/Cargo.toml` enables
  `freminal-terminal-emulator/test-utils` for `log_capture`. The fuzz crate is outside the
  workspace and never ships, so test-only helpers there do not reach a release build.
- **File-transfer confinement** extends the existing bwrap sandbox only if the target cannot be
  hermetic by construction; the preferred design is hermetic (a per-iteration directory under
  the process temp dir, as `terminal_state_host_media` does, with HOME pointed into it), so it
  is safe under `--sandbox none` in the required CI replay.

**Order and execution model.** One implementer at a time in the worktree, fuzz runs included,
pinned to cores 14 and 15 (`taskset -c 14,15`). 195.1 first. Then 195.2 → 195.3 → 195.4,
195.5, 195.6, 195.7, 195.8, 195.9 in order. 195.10–195.12 start after Task 104 merges to `main`
(the orchestrator merges `main` into this branch), and 195.13–195.15 after Task 102 merges.
195.16 runs after this pull request merges. 195.17 closes the task.

**Contract defaults** for every implementation subtask below, unless it overrides them:

- **Verification:** `cargo xtask test`, `cargo clippy --workspace --all-targets --all-features
  -- -D warnings`, and `nix develop .#fuzz --command cargo xtask fuzz-replay`, all through the
  worktree's dev shells. A new target also gets `cargo xtask fuzz <t> --time 300` under
  `taskset -c 14,15`, with exec/s, `cov` and `ft` recorded in the Done note.
- **Prohibitions:** no file outside the subtask's scope; no production code change (a finding
  is reported, not fixed in the harness); no harness `unwrap`/`expect`/panic outside the
  asserted oracles; do not proceed to the next subtask.
- **Findings:** any crash or oracle failure is a real bug. In `main` code it becomes a
  `195.CN` entry, fixed with its reproducer in `fuzz/regressions/<t>/` and a regression test
  in the owning crate. In unmerged 104 or 102 code the task lead stops and reports.
- **Stop:** report the files changed and the verification results, then wait for review.

### 195.1 — Plan bookkeeping

- **Scope:** this section, `Documents/MASTER_PLAN.md`, `Documents/PLAN_VERSION_130.md`.
- **What:** the task section, the Task Summary row (`In progress`), the v0.13.3 task lists and
  the Completion Tracking row (started 2026-12-20).
- **Verification:** `cargo xtask lint-markdown`.

### 195.2 — `kitty_clipboard_session`: operation decoder and oracle ledger

- **Scope:** new `fuzz/src/kitty_clipboard_session.rs`, `fuzz/src/lib.rs` (the `mod` line),
  `fuzz/Cargo.toml` (`features = ["test-utils"]` on `freminal-terminal-emulator`, and
  `tracing` if `Level` must be named).
- **What:**
  - `enum Op`, decoded from bytes by `fn decode_ops(&[u8]) -> Vec<Op>` with at most
    `MAX_OPS = 256` operations:
    - `Write { tag, location, entries: Vec<(mime, data)>, aliases, split_seed, abort }`:
      the opening `type=write`, `wdata` chunks split at fuzzer-chosen offsets (not multiples
      of 4), `walias`, then the empty end packet; `abort` replaces the end with bad base64,
      CAN or SUB, or stops early.
    - `Read { tag, location, types, pw, name }` and `List { tag, location }`.
    - `AnswerConsent { which, answer }` (`Allowed`, `AllowedForSession`, `Denied`,
      `NotAsked(ReportBudgetFull | PromptQueueFull)`, or a stale id).
    - `AnswerRead { which, outcome }` (types with fuzzer data, a listing, or an error status).
    - `AnswerWrite { which, status }` (each `KittyClipboardStatus`).
    - `PasteEvent { location, listing }`, `ReadWithPastePassword { tag, name }`.
    - `Mode5522(Set | Reset | Query)`, `Ris`, `Decstr`, `SetReadPolicy(Ask | Off)`.
    - `StallWriter(bool)` (stop or resume draining the write channel) and `Pump`.
    - `Raw(bytes)`, at most 256 bytes, fed as is.
  - Packet builders that produce the OSC 5522 bytes for each op, unit-tested byte-exact
    against the kitty spec examples.
  - `struct Ledger`: every request the harness issued (keyed by a harness-unique `id` tag),
    the packets parsed back from the write channel, and the documented exceptions:
    - a write in flight when RIS arrives gets no reply;
    - a write replaced by a new `type=write` gets no reply (CW7);
    - an invalid read is ignored (CE3);
    - write packets after an error are ignored until the next `type=write` (CW4);
    - a request whose tag sanitises to nothing is checked by order only.
  - Oracle functions, each returning `Result<(), OracleFailure>`:
    - `check_terminal_statuses`: after quiescence (every pending consent, read and write
      answered, and the pump `Idle` with the writer draining), every request has exactly one
      terminal status (`DONE` or an `E*` code), unless an exception above applies, and none
      has two;
    - `check_framing`: every written packet passes `check_reply_bytes` and parses as
      `OSC 5522`, with `DATA` chunks of at most 4096 raw bytes, each padded;
    - `check_caps`: at most `MAX_PENDING_CONSENTS` consent requests outstanding, at most
      `MAX_KITTY_CLIPBOARD_READ_TYPES` types in one read answer, no write larger than
      `MAX_KITTY_CLIPBOARD_WRITE_BYTES` handed to the GUI;
    - `check_no_payload`: no clipboard data, MIME name, `name` or `pw` marker in any captured
      log line (raw, base64, hex or decimal, as `tests/kitty_clipboard_logs.rs` checks) or in
      the `Debug` output of any window command;
    - `check_bounded`: bytes written are bounded by a linear function of the bytes fed plus
      the bytes the fake GUI supplied, and the window-command count per op is bounded.
- **Deliverable:** the module and its unit tests (decoder totality on arbitrary bytes, each
  builder, each oracle failing on a hand-made violation).
- **Verification:** contract defaults (fuzz-replay runs these unit tests).
- **Done (2026-12-20).** `fuzz/src/kitty_clipboard_session/` (`ops`, `packets`, `ledger`,
  `oracles`, `session`; only `Op`, `decode_ops`, `OracleFailure` and `Session` are public).
  Exceptions as listed, plus: a GUI answer to a read nobody waits for, or a consent answer for
  an unknown or answered id, must be ignored; a raw-bytes operation exempts the write left
  open and lifts the upper bound on untagged statuses; missing statuses are excused only up to
  `dropped_replies` (a full status queue). A write cancelled by CAN or SUB mid-packet is owed
  one status (`EINVAL`), as the code does. Review: the provisional exemption for the consent
  request's `name` was removed by fixing 195.C1; the overflow exemption was narrowed to the
  dropped count; the module was split by concept. 87 fuzz-crate tests; fuzz-replay,
  `cargo xtask test` and clippy pass.

### 195.3 — `kitty_clipboard_session`: the target, seeds and run

- **Scope:** new `fuzz/fuzz_targets/kitty_clipboard_session.rs`, the `[[bin]]` entry in
  `fuzz/Cargo.toml`, new `fuzz/seeds/kitty_clipboard_session/`,
  `fuzz/regressions/kitty_clipboard_session/.gitkeep`, `fuzz/README.md` (the target row).
- **What:** a headless emulator with `KittyClipboardSupport { read_policy: Ask, primary:
  Available, mime: AnyMime }`. Apply each op from 195.2; after each, take the window commands
  into the fake GUI's pending lists, drain the write channel unless stalled, pump, and run
  `check_framing`, `check_caps` and `check_no_payload`. At the end, resume draining, answer
  everything still pending in input order, pump to `Idle`, then run
  `check_terminal_statuses` and `check_bounded`. Logs are captured with `log_capture` for the
  whole execution. The target touches no files.
- **Seeds:** one per op family (each write shape, each read consent outcome, listing, session
  allow then a prompt-free read, paste event then a password read, `?5522` and RIS/DECSTR
  mid-write and mid-read, a stalled multi-megabyte read).
- **Verification:** contract defaults, with the 300 s run.
- **Done (2026-12-20).** Target, 40 seeds (a test checks each decodes to its op family and
  passes every oracle), README row. The fuzzer found three harness bugs, fixed with their
  reproducers in `fuzz/regressions/kitty_clipboard_session/`: the per-op window-command bound
  ignored one `Bell` per BEL byte, and raw bytes could spell a marker into the parser's
  recent-bytes log line (twice; raw bytes now have every marker spelling broken). No
  production finding. Speed: 8 exec/s at first; measured, then fixed in the harness. The cost
  was trace-level log capture (now on only when the first byte's low bit is set, so half the
  executions check every log level) and multi-megabyte data (now 8 KiB per input, 4 KiB with
  logs captured, plus at most one GUI-supplied item of up to 1.25 MiB, which keeps the paced
  stream's 1 MiB yield reachable); `wdata` chunking scales with length. The remaining cost
  is about 44 µs per `handle_incoming_data` call under instrumentation, with up to 256
  operations per execution, so 74 exec/s is accepted: each execution is a whole multi-request
  session (`terminal_state`, at about 210 exec/s, never answers one). `-max_len` stays at the
  default (libFuzzer settled near 600 bytes).

  | Run (300 s, cores 14–15, empty corpus + seeds) | Execs  | exec/s | cov   | ft     | Corpus | Findings |
  | ---------------------------------------------- | ------ | ------ | ----- | ------ | ------ | -------- |
  | Before the speed fixes                         | 2,491  | 8      | 5,778 | 25,213 | 727    | none     |
  | Final                                          | 22,357 | 74     | 6,656 | 31,850 | 1,532  | none     |

### 195.4 — `terminal_state` reaches kitty clipboard consent

- **Scope:** `fuzz/fuzz_targets/terminal_state.rs` (`HOST_CAPABILITIES` and its doc comment),
  `fuzz/README.md` (the row).
- **What:** set `kitty_clipboard` to `{ read_policy: Ask, primary: Available, mime: AnyMime }`.
  The target still drops window commands, so a read waits for consent forever and later reads
  get `EBUSY`; the consent-request, `EBUSY`, PRIMARY and any-MIME write paths now run. File
  transfer stays refused. Keep the change only if it adds coverage: run the current seeds and
  regressions plus a 300 s run before and after, and compare `cov`/`ft`. Every committed
  regression must still replay clean.
- **Verification:** contract defaults; the before/after figures go in the Done note.
- **Done (2026-12-20). Kept.** Every committed regression replays clean; no finding. Runs
  pinned to cores 14–15, each from seeds and regressions only (76 inputs):

  | `HOST_CAPABILITIES`            | INITED cov / ft | 300 s cov / ft   | Execs  | exec/s | Corpus |
  | ------------------------------ | --------------- | ---------------- | ------ | ------ | ------ |
  | Before (`CONSERVATIVE`)        | 18,122 / 46,430 | 24,339 / 104,594 | 43,778 | 145    | 5,208  |
  | After (ask, PRIMARY, any MIME) | 18,150 / 46,434 | 24,789 / 108,563 | 58,453 | 194    | 5,941  |

  The INITED figures over the same inputs are the fair comparison (+28 `cov`); the 300 s runs
  are noisy but agree in direction.

### 195.5 — Dictionaries

- **Scope:** `fuzz/dict/ansi.dict`, new `fuzz/dict/kitty_clipboard.dict`, new
  `fuzz/dict/file_transfer.dict`, `xtask/src/fuzz/dictionary.rs` (mapping and its tests),
  `fuzz/README.md` (dictionary list).
- **What:**
  - OSC 5522 tokens in `ansi.dict` (`\x1b]5522;`, `type=read`, `type=write`, `type=wdata`,
    `type=walias`, `loc=primary`, `mime=`, `id=`, `pw=`, `name=`, `Lg==`, `\x1b[?5522h`,
    `\x1b[?5522l`, `\x1b[?5522$p`).
  - OSC 5113 tokens in `ansi.dict` (the introducer and the action, key and status names the
    merged parser accepts, taken from its code and the kitty spec).
  - Any OSC 66 key the merged parser accepts that `ansi.dict` still lacks (`s`, `w`, `n`, `d`,
    `v`, `h`).
  - `kitty_clipboard.dict` (the metadata keys) for `kitty_clipboard_parse`, and
    `file_transfer.dict` (the 5113 keys and values) for `file_transfer_wire`. The structured
    session targets take none: their input is decoded, not parsed.
- **Verification:** contract defaults plus `cargo nextest run -p xtask`; a 120 s run of
  `kitty_clipboard_parse` and `file_transfer_wire` each with the new dictionary (pinned),
  `cov`/`ft` recorded.

*Changed after merging `main` (2026-12-20):* Task 102 merged with its wire targets but no
dictionary, so the 5113 tokens land here rather than in 195.14.

- **Done (2026-12-20).** `ansi.dict` +51 tokens (5522 and 5113; OSC 66 already had every
  key); new `kitty_clipboard.dict` (38 bare tokens: the target parses the body after
  `5522;`) and `file_transfer.dict` (73 bare tokens, plus the `0xFF` splitter its reply half
  uses); mapping and tests in `xtask`. 120 s each, pinned, no finding:
  `kitty_clipboard_parse` 401 cov / 1,118 ft at 143 k exec/s (401 / 1,129 without),
  `file_transfer_wire` 1,147 / 3,742 at 66.8 k exec/s (1,144 / 3,772 without). Both are small
  and saturate within the run either way; the dictionaries stay for longer runs.

### 195.6 — Nightly plan and README

- **Scope:** `fuzz/nightly-plan.txt`, `fuzz/README.md`.
- **What:** give `kitty_clipboard_session` real minutes (taken from plateaued targets, total
  unchanged at 90 unless the reason is recorded), raise `kitty_clipboard_parse` if its 195.5
  dictionary run still grows, and record why in the file's comments. The README target table
  lists every target.
- **Verification:** `cargo xtask lint-markdown`; the nightly-plan parser test in `xtask`.
- **Done (2026-12-20).** `kitty_clipboard_session` 14 minutes (it had no entry, so it would
  have run the 10-minute default); total back to 90 (it was 99 after Task 102, 109 with that
  default) by trimming targets that saturate or plateau: `terminal_state` 40→38,
  `terminal_state_host_media` 12→8, `frec_parse` 8→5, `config_toml` and `layout_toml` 6→3,
  `gui_reply` 2→1, `file_transfer_wire` 4→1, `rsync_delta` 4→2, `ansi_parser` and
  `sixel_parse` 2→1. Each change is commented in the file, which now says a new target takes
  its minutes from a plateaued one. `kitty_clipboard_parse` stays at 1 (no growth with its
  dictionary). README total corrected (it said 98). There is no `xtask` test of the plan
  file (the workflow checks names at run time); every name was checked by hand.

### 195.7 — Skill `freminal-fuzz-coverage`

- **Scope:** new `.opencode/skills/freminal-fuzz-coverage/SKILL.md`, `agents.md` (skill table).
- **What:** the skill that makes every change answer "does this need fuzzing, and does existing
  fuzzing actually reach it?": reachability through policy and capability gates, an oracle
  beyond panics, stateful versus parser-only targets and exec-speed expectations, seeds and
  dictionaries, nightly minutes, the reproducer-with-the-fix rule (cross-referencing
  `freminal-trust-boundary`), work bounds as counters, the sandbox rule for filesystem targets,
  and recording the decision in the PR and the subtask's Done note.
- **Verification:** `cargo xtask lint-markdown`.
- **Done (2026-12-20).** The skill, modelled on `freminal-trust-boundary`'s shape, and its
  `agents.md` row. A generic cross-repo draft went to the orchestrator in the task report.

### 195.8 — `cargo xtask fuzz-audit <base>`

- **Scope:** new `xtask/src/fuzz/audit.rs`, `xtask/src/fuzz/mod.rs`, `xtask/src/main.rs` (the
  subcommand), `fuzz/README.md` (subcommand table).
- **What:** advisory report. For `git diff --name-only <base>...HEAD`, list changed `.rs` files
  under the parser, handler, buffer and protocol paths (`freminal-terminal-emulator/src/`,
  `freminal-buffer/src/`, `freminal-common/src/buffer_states/`); for each, the fuzz targets
  whose source imports from that crate; and, per target, every `HostCapabilities` field set to
  a closed value (`Refused`, `Off`, `Denied`, `Unavailable`, `TextOnly`, `CONSERVATIVE`).
  Exit 0 always (advisory). Pure functions over strings are unit-tested; the git call is a thin
  wrapper.
- **Verification:** contract defaults plus `cargo nextest run -p xtask`.
- **Done (2026-12-20). Advisory, not a hard gate**: "reaches the crate" is not "reaches the
  path" (every target that links the emulator reaches every buffer file), so a hard failure
  would be noise; the judgement stays with the reviewer and the release gate. Targets come
  from `fuzz/Cargo.toml`; a target's sources are its file plus every `freminal_fuzz::` module
  it names; closed gates are filtered to the capability types read at run time from
  `host_capabilities.rs` (falling back, with a note, to every match). Works on stable; alias
  `fau`; 11 unit tests (572 in `xtask`). Against `c4a1a6e3` it lists the changed buffer,
  common and emulator files and five closed gates (`terminal_state`'s three, `string_caps`'s
  file transmission, and the session target's own `Off` policy choice).

### 195.9 — Release gate

- **Scope:** `.opencode/skills/freminal-release/SKILL.md`.
- **What:** a fuzzing verification step in the beta bump and in the stable release: for the
  diff since the previous release tag (`cargo xtask fuzz-audit <tag>`), every new or changed
  trust-boundary or stateful path has a target that reaches it, or a recorded reason;
  `fuzz-replay` passes; the nightly has run on the release commit's targets with no open
  findings; new seeds are in the persistent corpus. No changelog fragment (not user-visible,
  per `freminal-changelog`).
- **Verification:** `cargo xtask lint-markdown`.
- **Done (2026-12-20).** A "Fuzzing gate" section (five steps: `fuzz-audit` against the
  previous tag, reachability or a recorded reason per path, `fuzz-replay`, a nightly on the
  release's targets with no open finding, seeds in the persistent corpus), run as beta step 5
  and in stable step 5, plus a stop condition. Confirmed with `freminal-changelog`: a skill
  change needs no fragment.

### 195.10 — `multicell_ops`: buffer API audit (after Task 104 merges; read-only)

- **Scope:** no code. The merged `freminal-buffer` multicell model and its debug consistency
  checks.
- **What:** record the public `Buffer` calls a structured driver needs for each operation in
  195.11, how block geometry is stored, and which invariants are checkable through public
  accessors. If an invariant needs a non-public accessor, stop and ask.
- **Done (2026-12-20).** Every driver call is public: `Buffer::new` plus
  `with_scrollback_limit`; `insert_multicells(TextSizing, &[MulticellBlock], Irm)`;
  `insert_text`/`insert_clusters`, and for marks, VS15 and VS16 the handler's sequence
  (`previous_cell_for_attach`, `Segmenter::segment`, `apply_attach`, then the clusters);
  `insert_spaces`, `delete_chars`, `erase_chars`, `erase_line*`, `erase_*display*`,
  `erase_scrollback`, `insert_lines`, `delete_lines`, `scroll_region_up_n`/`down_n`,
  `handle_lf`, `handle_ri`, `handle_cr`; `set_scroll_region`, `set_declrmm`,
  `set_left_right_margins`, `set_wrap`, `set_cursor_line_width`, `set_cursor_pos`,
  `set_size`, `switch_to_alternate[_cleared]`, `switch_to_primary`, `full_reset`,
  `compact_idle_scrollback`. Geometry is per cell (`Cell::multicell() ->
  Option<MulticellGeometry>` with `dx`, `dy`, `columns`, `rows` and the block fields); the
  text sits on the `dx == 0` cell; there is no block id. Observation is public (`rows()`,
  `Row::cells()`/`resolve_cell`/`blocks()`, `clusters()`, `cursor()`,
  `visible_row_epochs`, `visible_multicell_spans`, the incremental and full-merge flattens).
  **No existing check covers multicell cells**: `debug_assert_invariants` (cursor, row
  counts, region, cache lengths) is crate-private and fires on its own under the fuzz build's
  debug assertions, as do `debug_verify_epochs` and the incremental-versus-full merge check
  inside the flatten; the block oracle is new harness code. Soft gap: `RowNumber` per row is
  not public, so spans are compared in visible-row order. No production change needed.

### 195.11 — `multicell_ops`: driver and oracles (after 195.10)

- **Scope:** new `fuzz/src/multicell_ops/` (`ops.rs`, `oracles.rs`, `mod.rs`), new
  `fuzz/fuzz_targets/multicell_ops.rs`, `fuzz/Cargo.toml` (the `[[bin]]`, and
  `freminal-common` `test-utils` if a constructor needs it), `fuzz/seeds/multicell_ops/`,
  `fuzz/regressions/multicell_ops/.gitkeep`, `fuzz/README.md` (the row).
- **What:** structured ops decoded from the input, applied directly to a small `Buffer`
  (widths and heights from `freminal_fuzz::grid_size`, small scrollback limits so eviction
  happens): place a block with any `s/w/n/d/v/h` and either width source; write text
  including combining marks, VS15 and VS16 (through the attach sequence above); ICH, DCH,
  ECH, EL 0/1/2, ED 0/1/2/3/22, IL, DL, SU, SD, LF, RI, CR, CUP; DECSTBM; DECLRMM and margins;
  DECAWM; IRM on block and text inserts; DECDWL/DECDHL; resize and reflow; alternate screen
  enter (both forms) and leave; idle compaction; full reset. The driver shadows the state it
  set (margins, modes) because the buffer exposes no getters for them.
- **Oracles after every op** (taken from the 104 rulings, TS11–TS28, R104.7, R104.12–R104.15):
  - every multicell cell belongs to a block whose cells all exist with the same block fields
    and the matching `dx`/`dy`, inside the row width; exempt only the rows of a block that
    crosses out of the retained rows (scrollback eviction, the alternate screen dropping a top
    row, the history rule that edits only on-screen rows);
  - the text on every `dx == 0` cell of a block is the same per row, and a cluster id
    resolves in `clusters()`;
  - `Row::blocks()` covers the row's cells (`RowBlocks::of_cells`);
  - cursor `y < rows().len()` and `x <= width`;
  - after the flatten, `visible_multicell_spans` equals the spans rebuilt from the visible
    rows' cells, in order; `visible_row_epochs` has one entry per visible row, and a row whose
    cells did not change keeps its epoch while a row whose cells changed gets a new one; the
    incremental flatten equals the full merge;
  - the crate's own debug checks pass (they panic under the fuzz build's debug assertions).
- **Verification:** contract defaults; exec/s against `terminal_state` (target: orders of
  magnitude above). An oracle failure that the rulings do not explain is a finding.
- **Done (2026-12-20).** `fuzz/src/multicell_ops/` (`ops`, `driver`, `oracles`, `tests`,
  `test_support`): 31 tags, 29 op families, the attach sequence replayed as the handler does it,
  shadowed margins and modes. Oracles: blocks whole with matching fields, offsets and per-row
  text inside the row; cluster ids resolve; marks cover cells; cursor in bounds; at a snapshot
  spacing of 1–7 ops, incremental flatten equals the full merge, spans equal the cells, a row
  that renders differently has a new epoch; compaction changes no row. Exemptions, each a
  documented buffer behaviour: top rows evicted or dropped by the alternate screen; a block
  whose top row is in history may lose lower rows from the first lost one down (edits never
  touch history); a remnant already seen in either state. A wide-glyph rule exists but ships
  `Skipped` (195.C6). 41 seeds (one per family plus combined shapes) checked by a test, 5
  regressions replayed by a test, a 64-input noise test. Findings: 195.C3 and 195.C4
  (fixed), 195.C6 (pending 195.Q3), 195.C7 (oracle). Final 300 s run, pinned, warm corpus:
  88,464 execs, about 294 exec/s (455 early, falling as inputs lengthen), cov 10,103 → 10,149,
  ft 45,144 → 46,382, corpus 3,725 units, no finding. **Exec/s misses the contract's target**
  (about 2–4× `terminal_state`, not orders of magnitude): measured in release, applying the ops
  alone runs at 8,171 inputs/s and the full oracle set at 5,687, so the oracles cost about 30%;
  the fuzz build's sanitizer instrumentation and the buffer operations dominate. Accepted.

### 195.12 — `multicell_ops`: run and nightly minutes (after 195.11)

- **Scope:** `fuzz/nightly-plan.txt`, the Done note.
- **What:** the 300 s run; nightly minutes with the reason.
- **Done (2026-12-20).** 4 minutes, coverage still growing through the last quarter of the
  run; taken from `frec_parse` 5→3, `config_toml` and `layout_toml` 3→2 (the lowest-risk,
  slowest-growing local-file parsers). Total 90.

### 195.13 — `file_transfer_session`: audit (after Task 102 merges; read-only)

- **Scope:** no code. The merged OSC 5113 handler, its destination rules, budgets and paced
  pumps.
- **What:** record how the handler chooses its root and HOME, whether every filesystem call
  can be confined to a per-iteration directory without a production change, and whether a
  work counter (bytes hashed, read, written per pump) is observable. If either needs a
  production API change, stop and ask.
- **Done (2026-12-20).**
  - **Writes are confinable without a production change.** `set_file_transfer_home(&Path)`
    (behind `test-utils`) roots every send destination, directory walk, staged file, link and
    metadata change; it needs an existing absolute directory, and silently falls back to the
    real home directory otherwise, so the harness checks that precondition itself first.
  - **Reads are not confined** (R102.4, 102.C17): a receive session reads any path outside
    `/proc`, `/sys`, `/dev` (except `/dev/shm`), `/net` and `/misc` once consent is given, and
    resolves (`canonicalize`, `stat`) the requested paths before the prompt. The prompt carries
    the resolved paths (`RequestedPaths`, `through_link`, `overflow`).
  - **Work per pump is not observable.** The rsync generator's `work_done()` is public only on
    a generator driven directly; inside the emulator it is in a private streaming job. No
    accessor sums work per pump. A deterministic work-bound oracle needs a new accessor (for
    example a `test-utils` `TerminalHandler::file_transfer_work_done() -> u64`): a production
    crate change, escalated to the orchestrator as 195.Q1.
  - Also observable: `file_transfer_session_count()` (`test-utils`), `pump_paced_replies_at`
    (injected clock, `test-utils`), `finish_deferred_output()` (child exit: sessions end and
    staged files are deleted), `has_deferred_output()`. No threads, no randomness that changes
    control flow (`tempfile` names only), mode bits masked to `0o1777`.

### 195.14a — File-transfer work counter (R195.1)

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/file_transfer/` (the streaming
  jobs that hash, read or write: rsync delta generation and apply, signature intake, data
  intake, listing) and `terminal_handler/file_transfer/mod.rs` (the accessor), plus a unit
  test there.
- **What:** each job adds the work it already measures (the generator's `work_done`, bytes
  read and written) to a per-handler counter that exists only under
  `#[cfg(any(test, feature = "test-utils"))]`, read by
  `TerminalHandler::file_transfer_work_done() -> u64`. Without the feature the code is
  identical to before: no field, no arithmetic.
- **Deliverable:** the accessor and a unit test that drives a delta over several pumps and
  checks the counter grows by at most the per-yield bound each pump.
- **Verification:** contract defaults; `cargo build --release -p freminal-terminal-emulator`
  produces the same code with the feature off (shown by `cargo asm` or by the absence of the
  field under `cfg`, reviewed); `check-windows`, `check-macos`.
- **Done (2026-12-20).** A gated `WorkMeter` (`file_transfer/work_meter.rs`, two shared
  saturating `AtomicU64` totals) in `FileTransfers.work`, cloned into every session's reply
  source and send transfer, so work survives the jobs that did it. Each job is measured by its
  own cumulative figure before and after a step: delta generation (`work_done`), file reads
  (`ChunkReader`), signature reads, delta apply (`DeltaApplier::written`). Accessors
  `file_transfer_work_done()` (bytes) and `file_transfer_listing_steps()` (filesystem calls);
  the per-pump bound is in the doc comment: per live session, its per-yield constant plus one
  step (delta 1 MiB + `2 × MAX_RSYNC_BLOCK_SIZE + 1`; signature 1 MiB + one block; listing 512
  steps; delta apply 1 MiB + one block plus the held packet's literals), sessions capped at 10
  per direction; a plain file read is bounded by the pump's 256-chunk output cap. Four
  integration tests (`test-utils` only), each counting site checked by disabling it. Every
  field, addition and accessor is under the `cfg`; the default build keeps only behaviour-free
  reshaping (the listing budget is made by the caller, a `const fn` constructor, results bound
  to locals). Checked by benchmark rather than callgrind: `file_transfer_benches` (built with
  the counter on, so an upper bound) against HEAD, pinned: all seven rows within −0.4% to
  +1.4%, five with no change detected. Feature-off clippy clean; `check-windows` and
  `check-macos` pass.

### 195.14 — `file_transfer_session`: driver, confinement and oracles (after 195.13)

- **Scope:** new `fuzz/src/file_transfer_session/` (`ops.rs`, `fixture.rs`, `oracles.rs`,
  `session.rs`, `mod.rs`), new `fuzz/fuzz_targets/file_transfer_session.rs`,
  `fuzz/Cargo.toml`, `fuzz/seeds/file_transfer_session/`,
  `fuzz/regressions/file_transfer_session/.gitkeep`, `fuzz/README.md` (the row). Not
  `xtask/src/fuzz/sandbox.rs`: the design below is hermetic.
- **Fixture (hermetic by construction):** per execution, a fresh directory under the process
  temp dir (as `terminal_state_host_media` does) holding `root/` (the file-transfer home,
  pre-populated with a few files, a nested directory, a symlink to a file inside `root/` and
  one to `outside/`) and `outside/` (sentinel files and a directory). `root/` is canonicalised
  and checked to be an existing absolute directory before `set_file_transfer_home`; if not,
  the input is skipped. The whole directory is removed at the end.
- **Driver:** a headless emulator with `FileTransferPolicy::Ask`, structured ops building
  each OSC 5113 sequence (the 102 integration tests are the model): send sessions (files,
  directories, symlinks with `path:` targets limited to names inside the fixture, `fid:` and
  `fid_abs:` links, hard links, data chunks with and without compression, metadata including
  `prm` with setuid, setgid and sticky bits and `mod` times, rsync against existing files,
  `..`, `~` and absolute names inside or outside `root/`), receive sessions over fixture
  paths, `cancel`, quiet levels, the bypass password (set and wrong), consent answers in
  fuzzer order, pumps with an injected clock (including idle expiry), RIS and DECSTR, a
  stalled writer, `finish_deferred_output`, and raw bytes with every `5113` broken (so the
  harness controls every path a session names).
- **Fake GUI rule:** a receive consent is denied unless every carried path is inside the
  fixture, `overflow()` is zero and no path has `through_link`; otherwise the fuzzer's choice
  applies. This keeps content reads inside the fixture.
- **Oracles:**
  - `outside/` (and the fixture directory outside `root/`) is byte-for-byte unchanged:
    names, types, sizes, modes, contents, symlink targets, snapshot before and after;
  - nothing anywhere in the fixture has a setuid or setgid bit;
  - no `.freminal-ft-*` staged file remains after `finish_deferred_output`, and
    `file_transfer_session_count()` is then zero;
  - every started session ends with exactly one terminal status or a documented exception
    (R102.27 silent drops past the session cap, idle expiry, RIS and DECSTR leave sessions
    alone per R102.28);
  - at most `MAX_FT_SESSIONS_PER_DIRECTION` sessions per direction;
  - every written packet is a well-framed reply; payload-free logs (ids, names, paths, data,
    passwords) as in `kitty_clipboard_session`;
  - the pump count to quiescence and the bytes written per pump are bounded
    (`MAX_PACED_BYTES_PER_PUMP` plus one packet);
  - **work per pump as a counter: pending 195.Q1.** Until ruled, the target documents the gap.
- **Verification:** contract defaults.
- **Done (2026-12-20).** `fuzz/src/file_transfer_session/` (`ops`, `fixture`, `oracles`,
  `session`): 17 op families (send and receive sessions, every `file` type, rsync with real
  deltas up to a 64× amplified copy, zlib, `prm` with setuid/setgid/sticky, `mod`, link targets
  of every form, signatures, garbage, finish, cancel, consent answers including stale and
  not-asked, pumps, clock advance to idle expiry, RIS, DECSTR, a stalled writer, child exit,
  listing limits, the signature cap, raw bytes with `5113` broken). Fixture per execution
  under the process temp dir: `root/` (small files, a 70,000-byte file so rsync is offered,
  a subdirectory, four symlinks inside the fixture) and `outside/`. The home precondition is
  checked, and a denied q=2 receive probe confirms `~` resolves to `root/` before any op, so
  the real home is never used. Fake GUI: a receive consent is denied unless every carried path
  is inside the fixture, nothing overflows and nothing is reached through a link; receive
  names are fixture paths and `/nonexistent-freminal-fuzz/...` only (bypassed receives skip
  consent, so the vocabulary is what bounds them). Oracles: `outside/` and the fixture top
  level unchanged; no setuid/setgid; no staged file and no live session after child exit; at
  most one terminal status per session and file, with the documented silent cases exempt;
  the session cap (on the combined count the handler exposes); every reply well framed with
  only the kitten's keys and no path in a status; payload-free logs and window-command `Debug`
  in four spellings; bytes per pump; work per feed and per pump within 8 MiB + 8 KiB per live
  session and 1,024 listing steps (seeds peak at 13% of the work bound: the fixture is small by
  design, so the oracle is live but not stressed). 29 seeds and 2 harness regressions, checked
  by tests. Runs under the default sandbox; the required replay runs unsandboxed, which is safe
  because seeds and regressions name only fixture paths. Host checked after the runs: `$HOME`
  unchanged, none of the vocabulary's names anywhere outside the fuzz directory. RSS is flat
  per execution (about 274 MB after 5,000 replays of one input); the 408 → 623 MB climb in the
  run is corpus growth. Found: 195.C11.

### 195.15 — `file_transfer_session`: run and nightly minutes (after 195.14)

- **Scope:** `fuzz/nightly-plan.txt`, the Done note.
- **What:** the 300 s run; nightly minutes with the reason.
- **Done (2026-12-20).** 300 s, pinned, default sandbox, from a 1,310-input corpus left by two
  earlier runs: 18,769 execs, 62–80 exec/s, cov 10,446 → 10,849, ft 41,671 → 45,036, corpus
  1,626, still growing; no finding. Nightly: 6 minutes, from `terminal_state` 38→34 and
  `terminal_state_host_media` 8→6. Total 90.

### 195.16 — Publish the new seeds to the persistent corpus (after merge)

- **Scope:** none in this repository. After this pull request merges, run
  `nix develop .#fuzz --command cargo xtask fuzz-corpus pull`, a short run of each new target,
  then `cargo xtask fuzz-corpus push` (maintainer or orchestrator; it publishes to the private
  corpus repository). The next nightly picks the targets up from `fuzz/Cargo.toml` either way.

### 195.17 — Review

A `reviewer` pass over the branch diff against this section. Every finding is fixed or becomes
a `195.CN` entry.

- **Done (2026-12-20).** `reviewer` over `8c39d9de...HEAD` against this section: no blocking
  finding; every verification passed in its own run. Findings and dispositions, all fixed in this
  task:
  - **R1** (should-fix): `multicell_ops` excused any block with a remnant's size and text. Now
    keyed by size, text and left column (vertical scrolls keep the column; reflow clears the
    set); a same-signature block elsewhere is held to whole. Accepted limit, stated in the
    source: a fresh block matching all three is still excused, since rows have no identity the
    oracle can read. `e46987b7`.
  - **R2** (should-fix): the work and listing oracles of `file_transfer_session` could not fire
    on a 70 KB fixture. A large-fixture mode (high nibble of byte 0 = `0xF`): a sparse
    `huge.bin` (12 MiB since the PR review, above the 8 MiB command bound) and a `many/`
    directory of 1,200 entries; per-window bounds (pump 6 MiB + 8 KiB and 512 listing steps
    per live session, command 8 MiB + 8 KiB and 1,024); a test that a missing yield is
    reported; three large seeds using 18–100% of the bounds; the huge file is used at most
    twice per execution so no input passes libFuzzer's timeout.
  - **R3** (should-fix): the send vocabulary named `/etc/freminal-fuzz-x` and
    `/freminal-fuzz-x`, and `path:` targets came from it. Both replaced by absolute names under
    the fixture outside `root/`, which the unchanged-outside oracle guards; tests that every
    vocabulary name and every name a seed or regression picks stays inside the fixture (the
    required replay runs unsandboxed); wording corrected.
  - **R4** (should-fix) and **R13** (nit): `fuzz-audit` stopped at the first `#[cfg(test)]` and
    treated `//` in a string as a comment. Now it skips only a `#[cfg(test)]` module
    (brace-tracked) and strips comments outside string literals; three tests. Same five gates.
  - **R5, R6, R7, R8, R9** (nits): fragment overlap removed; DECSLRM description rewrapped;
    `terminal_state.rs` doc rewrapped; skill wording on module layout and hermetic names;
    dictionary doc and test name all three structured targets.
  - **R10** (nit): the counted column shift clamps its count (overflow test). **R14** (nit): DCH
    and ICH delete placements over the whole glyph their row operation touches (two tests).
  - **R11, R12** (nits): this section's questions and entries sorted; 196 added to the v0.13.4
    row of `PLAN_VERSION_130.md`. `24710d25`.
  - Final `file_transfer_session` 300 s run after R2/R3: 11,985 execs, 39 exec/s (small inputs
    164–175 exec/s, large 0.4–34), cov 11,486 → 11,682, ft 47,516 → 48,577, no finding; host
    check clean.
- **PR #675 review (CodeRabbit, 2026-12-20).** 15 items (14 inline, 1 outside the diff), each
  checked against the code; 13 fixed, 2 declined:
  - DCH deleted no placement over the glyph straddling the right margin (blanked under R195.4):
    fixed, test. ICH/DCH on a continuation at the left margin backed up to a head outside it
    (introduced by 195.C4; DCH moved an inside cell outside the margin): the straddling glyph
    is now blanked whole and the operation runs from the cursor, per the xterm reading in
    195.C4 and R195.4; row and buffer tests, `docs/vt` ICH/DCH and the fragment cover either
    margin. Callgrind against `8c39d9de`: ICH/DCH with and without margins −1.2% to +1.5%,
    text unchanged. `8a403d39`.
  - `multicell_ops`: remnant exemptions now expire when the remnant is gone, kept per screen
    (found by the noise set: a primary remnant during the alternate screen); corpus and
    regression reads fail with the path instead of reading as empty. `8a403d39`.
  - File transfer: the test-utils read counter counts each read (bytes before a failing read
    were missed); the Debug test uses an rsync-eligible basis and asserts the delta (no new
    leak); the harness checks reply ids exactly (missing or never-started ids are faults;
    every `FtReply` carries an id) and the cap per direction (two test-utils accessors);
    harness bools became enums; an empty payload is one empty piece. The first 120 s run left
    a near-timeout input (the huge signature sent one byte per packet): `HUGE_LEN` 32 → 12 MiB
    and payloads over 64 KiB are never cut below a full packet. `87f8ff4b`.
  - Kitty clipboard: `break_spellings` loops to a fixpoint (nine markers left one, a false
    leak); cleanup answers are charged as supplied data (a 256-byte tag and 64 types wrote
    21,890 bytes against 14,736); a mode reply is framing-checked before it is recorded;
    `check_layout` takes the payload. `87f8ff4b`.
  - Second round, IRM with DECLRMM (CodeRabbit asked whether 195.C5's gate regressed insert-mode
    printing and OSC 66 blocks, which open columns through `insert_spaces`): not a regression.
    xterm (`util.c` 1.1046 and 414: `WriteText` calls `InsertChar` in insert mode, which returns
    unless `ScrnIsColInMargins`) shifts nothing outside the margins and the text overwrites;
    VT510 IRM is silent on margins. freminal already does this. Six handler tests pin it (left
    of the margin narrow, wide and block fail with the gate removed; right of the margin and the
    two inside controls hold either way); IRM `docs/vt` entry and the fragment describe it.
  - Declined: Task 205 in the v0.13.3 row is planned on `task-205/text-sizing-followups` and
    was in the row on `main` before this branch; its definition lands with that branch.
  - 120 s runs after the fixes: `multicell_ops` 287 exec/s, cov 10,299; `file_transfer_session`
    40 exec/s, cov 11,717; `kitty_clipboard_session` 102 exec/s, cov 7,437; no finding; host
    check clean.

### Task 195 questions for the orchestrator

- **195.Q1 — Work counter for file transfer.** The bounded-work oracle the task asks for needs
  a per-pump work count from the OSC 5113 handler, which no API exposes. *Recommendation:* add
  `#[cfg(any(test, feature = "test-utils"))] pub fn file_transfer_work_done(&self) -> u64` on
  `TerminalHandler`, a running sum of the source bytes examined and strong-hashed by every
  delta generator, signature bytes read and data bytes written, so the target can assert
  `delta per pump <= DELTA_WORK_PER_YIELD + one block step` across many pumps. It is
  test-only, but it is a change to production crates.
- **195.Q2 — ECH with left/right margins.** The sources do not settle ECH under DECLRMM:
  VT510 says it "works inside or outside the scrolling margins" and says nothing about the right
  margin; xterm ignores the margins (`ClearRight` erases from the cursor towards the screen
  edge). freminal clamps the count to the right margin, and with the cursor right of the right
  margin erases exactly one cell (an accident of the arithmetic). *Options:* (a) follow xterm:
  ignore the margins entirely; (b) keep the clamp, and make the right-of-margin case erase up to
  the screen edge, or nothing. *Recommendation:* (a), since xterm is the only implementation
  evidence and VT510's "works outside" points the same way. Until ruled, ECH is unchanged.
- **195.Q3 — Where the wide-glyph integrity sweep (195.C6) runs.** With a wide-glyph oracle on,
  166 of 400 `multicell_ops` noise inputs fail across ordinary text writes, attach, unlimited
  ICH, ECH, EL, ED, IL/DL and scrolls: a buffer-wide pre-existing class, not Task 104's and not
  a fuzz-coverage change. *Options:* (a) a new task of its own in v0.13.3 or v0.13.4 (audit the
  `Row` wide-pair invariant and which states are legitimate, then fix per operation, then turn
  the oracle on); (b) inside Task 195. *Recommendation:* (a): it is a correctness sweep across
  `freminal-buffer` with its own benchmark gates, and Task 195 ships the oracle gated off with
  the reason recorded, so the sweep's last step is flipping it on.
- **195.Q4 — A wide glyph straddling the right margin under ICH/DCH (195.C4).** xterm leaves an
  orphan (ICH: the outside half stays; DCH: the outside half is blanked and the head is left
  without its continuation), with no deliberate rule. freminal's rows cannot hold orphans, so
  matching xterm cell for cell is not possible. *Options:* (a) blank the whole glyph, both
  halves, including the cell outside the margin (committed in 195.C4; it is what xterm's DCH
  does to the outside cell, and what xterm does to the head outside the left margin); (b) blank
  the inside half and leave the outside half untouched as an orphan continuation, which breaks
  the row invariant; (c) leave the straddling glyph untouched and confine the shift to stop
  short of it (no cell outside the margin changes, but the shift is one column shorter than
  asked, which no source describes). *Recommendation:* (a).
- **R195.1 (orchestrator, 2026-12-20): approved.** A `#[cfg(feature = "test-utils")]`
  accessor in `freminal-terminal-emulator` (for example
  `TerminalHandler::file_transfer_work_done() -> u64`) summing the streaming jobs' work
  counters, following `file_transfer_session_count()` and `set_file_transfer_home`. No change
  to production behaviour or the default build, no new non-gated public API, zero cost with
  the feature off, a unit test of the accessor; no callgrind if the default build's code is
  confirmed unchanged. It feeds the work-per-pump oracle in 195.14. Implemented as 195.14a.
- **R195.2 (maintainer, 2026-12-20), on 195.Q2: (a), follow xterm.** With DECLRMM set, ECH
  ignores the left and right margins and erases n cells from the cursor towards the screen
  edge (clamped to the line), wherever the cursor is. Wide-glyph integrity holds at both erase
  edges. Fixed in this task as 195.C8.
- **R195.3 (maintainer, 2026-12-20), on 195.Q3: a new task.** The wide-glyph sweep is Task 207,
  "Wide-Glyph Integrity Across Buffer Operations", v0.13.4 (`PLAN_VERSION_130_4.md`). 195.C6
  moved there; `multicell_ops` ships its wide-glyph check as `WideGlyphRule::Skipped`.
- **R195.4 (maintainer, 2026-12-20), on 195.Q4: (a).** A wide glyph straddling the right margin
  under ICH/DCH with DECLRMM is blanked whole, both halves, including the cell outside the
  margin. xterm leaves an orphan there (ICH keeps the outside half, DCH blanks it and orphans the
  head), which freminal's rows cannot hold; every orphan-free outcome changes the outside cell,
  and xterm's own DCH and left-margin repair change it too. As committed in 195.C4.

### Task 195 cleanup entries

#### 195.C1 — `ClaimedText`'s `Debug` prints the program-supplied text

- **Surface:** 195.2, building `check_no_payload`. A `WindowManipulation::RequestConsent` for
  an OSC 5522 read carries `ConsentProtocol::Clipboard { name: Option<ClaimedText>, .. }`, and
  `ClaimedText` (`freminal-common/src/buffer_states/consent.rs`) derives `Debug`, so any
  `{:?}` of the command prints the program's `name` (and, for file transfer, the claimed
  paths) in full.
- **Impact:** no production log formats a consent request today (the one `{window_event:?}`
  line in `freminal/src/gui/rendering.rs` is reached only by mutating XTWINOPS), so nothing
  leaks now; but the payload-free rule (`freminal-trust-boundary`) covers `Debug` output, and
  146.17 made `MimeType`'s `Debug` length-only for the same reason.
- **Scope of fix:** `freminal-common/src/buffer_states/consent.rs` (a manual `Debug` for
  `ClaimedText` printing only its length) and a unit test there.
- **Approach:** as `MimeType` in 146.17: `ClaimedText(<n> bytes)`. Display for the prompt is
  unchanged.
- **Verification:** the unit test (a marker in the text never appears in `{:?}`), contract
  defaults; `kitty_clipboard_session` checks the `name` marker in consent requests with no
  exemption. No callgrind: `Debug` is not on any measured path.
- **Scheduling:** this task, committed before 195.2.
- **Fixed (2026-12-20).** Manual `Debug` printing `ClaimedText(<n bytes>)`; two unit tests
  (exact output, and a marker absent from clipboard and file-receive `ConsentProtocol` and
  `RequestedPaths`). No test depended on the old text. Not user-visible: no changelog fragment.
- **After merging `main` (2026-12-20):** Task 102 moved requested paths from `ClaimedText` to
  a new `ShownPath`, so the test now covers the clipboard request only; `ShownPath` is 195.C2.

#### 195.C2 — `ShownPath`'s `Debug` prints the program-supplied path

- **Surface:** merging `main` (Task 102, PR #673) into this branch. `ShownPath`
  (`freminal-common/src/buffer_states/consent.rs`) holds a file-transfer path a program sent,
  escaped for display, and derives `Debug`, so `{:?}` of a `RequestConsent` for a receive, or
  of `RequestedPaths`, prints every path.
- **Impact:** as 195.C1: no production log formats a consent request today, but the
  payload-free rule covers `Debug`, and `file_transfer_session` (195.14) checks it.
- **Scope of fix:** `consent.rs`: a manual `Debug` for `ShownPath` printing the length and
  `PathFit` only; the 195.C1 test extended to a file-receive `ConsentProtocol` and
  `RequestedPaths`.
- **Verification:** the unit test; contract defaults. No callgrind (`Debug` is off every
  measured path).
- **Scheduling:** this task, the commit after the merge.
- **Fixed (2026-12-20).** Manual `Debug`: `ShownPath(<n bytes>, Whole|Cut)`; a test covers a
  file-receive request, a path reached through a link, `RequestedPaths` and a bare `ShownPath`.
  The other consent and file-transfer types hold only these or already print lengths
  (`SafeString`, `FtName`). Not user-visible: no changelog fragment.

#### 195.C3 — A width-changing reflow can keep half of a multicell block

- **Surface:** `multicell_ops` (195.11), first noise runs. On a 2-column screen, CUP to row 1,
  then OSC 66 `s=2` with text `aZ` (two 2×2 blocks, the second wrapping), then a resize to 132
  columns. The block rows are soft-wrap-joined to their neighbours, so the reflow joins all four
  rows into one logical line; the first block's top row keeps column 0 and its bottom row is
  erased, the second block's top row is erased and its bottom row survives. The result is a
  half block and an orphan lower row (`BlockTextDiffers` at row 2). Two noise inputs fail the
  same way, one surfacing only after leaving the alternate screen (the tear is in the parked
  primary).
- **Impact:** R104.7 says a reflowed block survives only whole (every cell keeps its column,
  its rows land on consecutive new rows, it fits) and is otherwise erased on every row. A torn
  block renders a fragment of scaled text and breaks the span and copy rules that assume whole
  blocks. Task 104 is on `main`, unreleased.
- **Scope of fix:** the width-changing reflow in `freminal-buffer` (`buffer/resize_and_alt.rs`
  and its multicell resize helpers): decide survival per block, over all its rows, before any
  row of it is kept or erased; a regression test in `freminal-buffer` for the shape above and
  for the parked-primary path; the reproducer in `fuzz/regressions/multicell_ops/`.
- **Verification:** the regression tests fail before the fix; contract defaults; the
  `multicell_ops` oracles pass on the reproducer and the noise set. Reflow is
  benchmark-mandated: `buffer_resize` and `reflow_full_depth` before and after, pinned, within
  the 15% gate.
- **Scheduling:** this task, before 195.11 is committed (the target cannot run cleanly
  without it). No changelog fragment: Task 104 is unreleased, so no shipped behaviour changes.
- **Fixed (2026-12-20).** Cause: survival was judged per run of cells on the new rows, finding a
  block's other rows by new-row arithmetic and its stacking by geometry equality alone; a
  reflow joins rows, and the second block's lower row has the same geometry as the first's, so
  the first block's top row counted as stacked. Now every block cell records its old row and
  column, cells are grouped by the block's old top-left corner, and a block is kept only if all
  its cells are present, each in its old column, on consecutive rows from the top-left cell, and
  it fits; otherwise every cell is blanked. The parked primary uses the same path. Two
  regression tests (joined rows; through the alternate screen) fail before the fix. Benchmarks,
  pinned: `buffer_resize` −8.8% to +2.9%, `reflow_full_depth` −1.7% to +1.2%, all within noise
  of the gate. The two other noise failures had the same cause and pass. The reproducer is
  committed with 195.11.

#### 195.C4 — ICH and DCH with DECLRMM on split wide glyphs

- **Surface:** `multicell_ops` (195.11) noise runs. On a 10-column row holding `中文x`, with
  DECLRMM on and margins 2..9, DCH 1 at column 0 leaves
  `[WideContinuation, WideHead, WideContinuation, Narrow]`: an orphan filler, which the
  flatten drops, so the rest of the row draws one column left of its cells. Without DECLRMM
  the same DCH removes the whole glyph.
- **Cause:** `Row::delete_cells_at_with_right_limit` and `Row::insert_spaces_at_with_right_limit`
  (`freminal-buffer/src/row.rs`), the DECLRMM paths, do none of the wide-glyph cleanup their
  unlimited siblings do: nothing for a cursor on a head or a continuation, nothing for a pair
  the shift splits at the right margin.
- **Impact:** any ICH or DCH with left/right margins set can leave orphan fillers or headless
  pairs, shifting what is drawn against the cells (selection, copy and search then disagree
  with the screen). Pre-existing; not Task 104's.
- **Scope of fix:** the two `row.rs` functions: the same cleanup the unlimited versions do at
  the cursor, and a pair crossing the right limit after the shift blanked whole (to the erase
  tag); regression tests in `row.rs` (DCH and ICH, cursor on a head, on a continuation, a pair
  pushed across and pulled across the right margin); the reproducer in
  `fuzz/regressions/multicell_ops/`; then an orphan-filler oracle in `multicell_ops`.
- **Verification:** the tests fail before the fix; contract defaults; `buffer_resize` is
  unaffected, so no benchmark gate applies beyond the existing `buffer` edit benches named in
  `freminal-bench-table`, if any cover ICH/DCH.
- **Scheduling:** this task, before 195.11 is committed. Changelog fragment: yes (a shipped
  rendering bug: wide characters shifted under left/right margins).
- **Fixed (2026-12-20).** Two private helpers in `row.rs` (`head_of_continuation`,
  `blank_glyph_split_at`) used by both limited functions: a glyph straddling the limit is
  blanked whole first (reaching one cell past the margin: the glyph has room on neither side);
  a cursor on a continuation backs up to the head; DCH on a head takes its continuation, and a
  glyph the deleted range ends inside is blanked; after an ICH shift a head left in the last
  column is blanked. The unlimited functions are unchanged. Ten `row.rs` tests (eight fail
  before the fix; two are guards) and two `Buffer` tests; fragment
  `margins-insert-delete-wide-characters`. No ICH/DCH benchmark exists in
  `freminal-bench-table`; the change adds O(1) checks per call. The `Buffer` tests and the
  reproducer place the cursor left of the left margin; 195.C5 makes that a no-op and moves them
  inside the margins.
- **xterm check (2026-12-20, orchestrator request), read from `ThomasDickey/xterm-snapshots`
  `util.c` and `screen.c`, not run.** xterm has no margin-aware wide-character handling: the
  shift in `ScrnInsertChar`/`ScrnDeleteChar` moves cells blindly, and the only repairs are the
  generic `DamagedCells` (`util.c:177`) pre-clears and the `ClearCells` widening
  (`screen.c:853-859`), from the changelog entry "check for partial overwrite or deletion of
  multi-column characters ... fill the remainder ... with blanks". For a glyph straddling the
  right margin: ICH overwrites the head and leaves the half outside the margin as an orphan
  (the `kr > kl` guard at `screen.c:1361-1363` skips the clear); DCH moves the head and blanks
  the outside half through the `ClearCells` widening (`screen.c:1442`), orphaning the head. A
  head pushed into the last column inside the margin is blanked whole by both (agrees with
  freminal). At the left margin xterm's pre-clear blanks the head outside the margin (agrees
  with freminal's back-up to the head). So xterm does not settle the straddle case: its
  outcomes are orphans, which freminal's row model does not allow, and every orphan-free
  outcome has to change the cell outside the margin. Raised as 195.Q4; the committed behaviour
  (blank the whole glyph, including the outside half, which is also what xterm's DCH does to
  that cell) stands until ruled.
- **Ruled (maintainer, 2026-12-20): R195.4, option (a)**, the committed behaviour. No code
  change; the `docs/vt` ICH and DCH entries describe it (195.C5).

#### 195.C5 — ICH and DCH with the cursor outside the left/right margins

- **Surface:** the 195.C4 reproducer has the cursor left of the left margin, and freminal
  still shifts the cells from the cursor to the right margin.
- **Question:** whether ICH and DCH should act at all when the cursor is outside the margins.
  Terminal semantics: settled only by the cited sources (xterm ctlseqs and its behaviour, the
  VT510 manual), not by inference.
- **Scope:** a read-only check of the sources cited in `docs/vt/sequences/csi/csi-dch.toml`,
  `csi-ich.toml` and `csi-decslrm.toml`. If they settle it and freminal differs, fix it in
  `Buffer::insert_spaces`/`delete_chars` with tests and the `docs/vt` entries; if they do
  not, record that and leave the behaviour alone.
- **Scheduling:** this task, after 195.C4.
- **Audit (2026-12-20).** Settled for four of the five operations:
  - **ICH, DCH:** VT510 (`ICH.html`, `DCH.html`: "has no effect outside the scrolling
    margins") and xterm (`InsertChar`/`DeleteChar` return unless the cursor column is inside
    the left/right margins) agree: a no-op. freminal already no-ops right of the right margin
    (`col >= limit`) but acts from the cursor to the right margin when the cursor is left of
    the left margin, after already erasing placements and blocks.
  - **IL, DL:** VT510 (`IL.html`, `DL.html`) and xterm (`InsertLine`/`DeleteLine` return when
    the row is outside the top/bottom region or the column outside the left/right margins)
    agree: a no-op. freminal checks only top/bottom. Inside the margins, ECMA-48 (8.3.67,
    8.3.32: the active position moves to the line home position) and xterm
    (`set_cur_col(ScrnLeftMargin)`) agree that the cursor moves to the left margin; the
    handler and buffer paths are checked for whether freminal does.
  - **ECH:** not settled (VT510: "works inside or outside the scrolling margins", silent on
    clamping; xterm ignores the margins and erases to the screen edge; freminal clamps to the
    right margin and erases one cell when right of it). Escalated as 195.Q2; behaviour left
    alone until ruled.
- **Fix (this task, after 195.C4):** ICH, DCH, IL and DL do nothing (no placement, block or
  cell change) when DECLRMM is on and the cursor column is outside the margins; IL and DL
  also when the row is outside the region (already so); IL and DL move the cursor to the left
  margin if freminal does not already. Tests per case; `docs/vt` entries for ICH, DCH, IL, DL
  and DECSLRM updated with the VT510 citations (`freminal-escape-sequence-docs`); a changelog
  fragment.
- **Fixed (2026-12-20, `39e7f205`).** `Buffer::cursor_margin_column` (a pending-wrap cursor
  counts as the last column written) guards `insert_spaces`, `delete_chars`, `insert_lines` and
  `delete_lines` before any placement or block work; IL and DL move the cursor to the left
  margin (column 0 without DECLRMM) on both screens. Thirteen tests (eleven fail before; the two
  right-of-margin ICH/DCH guards already held); eight existing tests that encoded the old
  behaviour moved the cursor inside the margins, and `dl_cursor_column_unchanged_after_delete`
  became `dl_moves_cursor_to_the_left_edge`. The 195.C4 tests and reproducer now sit inside the
  margins. `docs/vt` ICH, DCH, IL, DL (VT510 references, xterm notes, R195.4 for ICH/DCH) and
  DECSLRM; coverage re-rendered; fragment `margins-ignore-edits-outside`. Found: 195.C9.

#### 195.C6 — Wide glyphs are split by many buffer operations

- **Surface:** the wide-glyph oracle added to `multicell_ops` during 195.C4 (every
  `WideContinuation` directly after its head; every head followed by its continuation unless
  it is the last stored cell). Turned on, 166 of the 400 noise inputs fail: `HeadWithoutFiller`
  after text writes (119), and orphan fillers after attach, unlimited ICH (a head pushed into
  the last column; ICH on a continuation), ECH (starting on a continuation, or ending inside a
  glyph, where the blank can pass the right margin), EL, ED, IL/DL and scrolls. ICH or DCH on a
  continuation backs up to a head that can lie left of the left margin.
- **Impact:** the drawn text shifts against the stored cells after the affected operation;
  selection, copy and search disagree with the screen. Some classes may be oracle artefacts
  (the text-write class most of all), which the audit settles first.
- **Scope of fix:** audit the `Row` wide-pair invariant (which shapes are legitimate:
  pending-wrap, trimmed trailing continuations), correct the oracle to it, then fix each
  operation with tests and its benchmark gate; then set the oracle to `Checked`.
- **Verification:** the oracle on, the 400-input noise set and a 300 s run clean.
- **Scheduling:** pending 195.Q3 (recommended: its own task). Until then the oracle ships as
  `WideGlyphRule::Skipped`, with the reason in the source.
- **Moved to Task 207** (maintainer, 2026-12-20, R195.3): "Wide-Glyph Integrity Across Buffer
  Operations", `PLAN_VERSION_130_4.md`. The check stays `Skipped` in the shipped target.

#### 195.C7 — An IRM block insert can leave a block's cells inconsistent

- **Surface:** `multicell_ops` 120 s run after 195.C4. Minimised input on a 132×8 grid: an
  `s=2` block of 30 `m`, IRM on, an `s=7` block of 30 `m`; the oracle reports
  `BlockCellDiffers` (a block cell whose fields or offsets do not match its block).
- **Impact:** Task 104 code on `main`, unreleased. A block with inconsistent cells renders or
  copies wrongly, and the rules that assume whole blocks break.
- **Scope of fix:** root-cause in `freminal-buffer` (`insert_multicells` under `Irm::Insert`,
  the shift and erase paths it calls); a regression test; the reproducer in
  `fuzz/regressions/multicell_ops/`.
- **Verification:** the test fails before the fix; contract defaults; a 300 s `multicell_ops`
  run. Benchmarks only if a hot path changes.
- **Scheduling:** this task, before 195.11 is committed. No fragment (Task 104 unreleased).
- **Resolved (2026-12-20): an oracle error, not a production bug.** Within the one `s=7`
  insert, wrapped lines scroll the first line's blocks into history, and a later line draws
  over their on-screen rows; `blank_tall_block` erases only on-screen rows and never edits
  history, as documented. The oracle only excused a block it had already seen straddle between
  operations. It now lets a block whose top row is in the scrollback lose its lower rows, as
  long as every row below a lost one is lost too; a block wholly on screen must still be whole.
  Reproducer `block_scrolled_into_history_then_torn`; no production change.

#### 195.C8 — ECH honours the left/right margins, unlike xterm

- **Surface:** the 195.C5 audit. With DECLRMM on, `Buffer::erase_chars`
  (`freminal-buffer/src/buffer/erase.rs`) clamps the count to the right margin, and with the
  cursor right of the right margin erases exactly one cell (an accident of
  `saturating_sub(..) + 1`).
- **Ruling:** R195.2. xterm's `ClearRight` (reached from `CASE_ECH` through `do_erase_char`)
  has no margin check and erases from the cursor towards the screen edge; VT510 `ECH.html`:
  "ECH works inside or outside the scrolling margins".
- **Impact:** a program erasing characters with margins set sees fewer cells erased than in
  xterm, and the right-of-margin case erases a stray single cell.
- **Scope of fix:** `erase_chars` (n cells from the cursor, clamped to the line, margins
  ignored), keeping wide glyphs whole at both erase edges as the existing unlimited ECH does at
  its edges (an edge on a continuation reaches back to its head; an edge inside a glyph blanks
  the glyph); any placement or block erase it calls widened to the same range; tests for the
  cursor inside, left of and right of the margins, each failing before the fix; the
  `docs/vt` ECH entry (and DECSLRM's "confines ECH" wording) with both citations; a changelog
  fragment.
- **Verification:** contract defaults; `cargo xtask vt check`; changelog check.
- **Scheduling:** this task, with 195.C5.
- **Fixed (2026-12-20).** `erase_chars` lost its DECLRMM clamp: `n` cells from the cursor,
  clamped by the row, for cells, placements and blocks alike; the end-cut glyph rule is the
  unlimited ECH's (the start-on-continuation orphan stays with Task 207). Six tests (all fail
  before); three tests that encoded the clamp renamed and inverted; `docs/vt` ECH (VT510 and
  xterm) and DECSLRM; fragment `ech-ignores-margins`. 120 s run clean (244 exec/s, cov 10,177);
  found 195.C10, and the pending-wrap ECH case added to 195.C9.

#### 195.C9 — ICH and DCH do nothing while a wrap is pending

- **Surface:** the 195.C5 implementer. With the cursor in a pending wrap (recorded at
  `x == right + 1`), xterm's ICH and DCH act on the last column and clear the wrap; freminal's
  row shift starts past the margin and returns.
- **Impact:** a program that inserts or deletes characters right after writing the last column
  sees no change where xterm changes the last cell. Pre-existing.
- **Also:** with DECLRMM and a pending wrap, ECH (195.C8) erases from `right + 1`; xterm erases
  from the last column written.
- **Scope of fix:** needs the pending wrap as explicit cursor state, which is Task 194's subject.
- **Scheduling:** Task 194 (v0.13.4), added to its stub.

#### 195.C10 — SU and SD with DECLRMM cost O(n × rows × columns)

- **Surface:** `multicell_ops` 120 s run during 195.C8: two slow units (about 30 s each under
  the fuzz build, 1.5 s in release), about 18 `ScrollDown(300)` with DECLRMM on.
- **Cause:** `scroll_slice_up_confined`/`scroll_slice_down_confined_n`
  (`freminal-buffer/src/buffer/scroll.rs`) repeat a one-line column shift `n` times; `n` is
  clamped to the region height, so one SU/SD with margins is quadratic in the height (about
  60 ms on a 300×120 region against 46 µs without DECLRMM, which rotates rows).
- **Impact:** terminal output (`CSI ? 69 h`, `CSI s`, then repeated `CSI 300 T`) can burn
  tens of milliseconds of PTY-thread time per sequence on a tall window: a trust-boundary cost
  (`freminal-trust-boundary`: work proportional to a sender-supplied count).
- **Scope of fix:** an `n`-line column shift that moves each cell once (O(rows × columns)) for
  SU, SD, and the IL/DL paths that use the same loop; identical results to the repeated shift
  (a test comparing both on random grids, and the existing DECLRMM scroll tests); a benchmark
  for DECLRMM SU/SD if `freminal-bench-table` has none, before and after; the two slow inputs as
  `multicell_ops` regressions.
- **Verification:** contract defaults; benchmark within the gate on the non-DECLRMM scroll
  rows; the new DECLRMM rows improve.
- **Scheduling:** this task, after 195.C8. Changelog fragment: yes (performance with margins
  set) if the summary rules allow; otherwise none.
- **Fixed (2026-12-20).** `scroll_slice_{up,down}_columns` take a count and move each cell once
  (row `r` takes the margin columns of row `r ± n`; rows with no source copy the erased edge
  row, as the chain leaves them); block marks are raised to what `n` steps would leave
  (`raised_block_marks`, `Row::raise_blocks`); every row in the band is marked dirty and its
  cache cleared as before. SU, SD, IL and DL call the counted form once; the non-DECLRMM path is
  unchanged. A 600-grid equivalence test against a copy of the old one-line shift (cells, dirty
  flags, marks, cache slots), checked by three mutations. New benchmark
  `bench_region_scroll_declrmm` (300×120): `su_n120` 57.8 ms → 393 µs, `sd_n120` 57.8 ms →
  474 µs, `n10` −90%, `n1` −2%; `bench_region_scroll` unchanged (no change detected). Two
  regressions; fragment `margins-scroll-cost`. Final `multicell_ops` 300 s run on the fixed code:
  97,942 execs, 321 exec/s at the end, cov 10,188 → 10,210, ft 46,979 → 48,092, corpus 4,072,
  no finding.

#### 195.C11 — File-transfer types holding program-supplied paths derive `Debug`

- **Surface:** the 195.14 implementer's audit of `terminal_handler/file_transfer/`. The wire
  types redact (`SafeString`, `FtName`, `FtData`, `FtSecret`, `FtCommand`, `FtReply` have
  manual `Debug`), but ten private types holding a `PathBuf` built from a program-supplied name
  derive `Debug` and would print it: `Landed`, `PreparedParent`, `MadeDirectory`, `StagedFile`,
  `StagedPath`, `Placement`, `LinkSource`, `SendTransfer`, `RsyncBasis`, `DestinationRoot`.
  `FileTransfers`, `Session`, `SessionReplies`, `FileTable`, `Entry` and `TerminalHandler`
  (all deriving `Debug`) print them transitively.
- **Impact:** as 195.C1 and 195.C2: nothing formats them today (every log prints
  `error.kind()` or a fixed code), but the payload-free rule covers `Debug`, and a future
  `{:?}` of the handler would leak paths and names a program sent.
- **Scope of fix:** a manual `Debug` for each listed type that prints lengths, kinds and
  counts only (one shared helper for a redacted path if that is cleaner); a test that formats
  a handler with a live send and receive session and finds none of the session's names or
  fixture paths in the output.
- **Verification:** the test fails before the fix; contract defaults. No benchmark (`Debug` is
  off every measured path).
- **Scheduling:** this task, after 195.14. No changelog fragment (no user-visible change).
- **Fixed (2026-12-20).** New `file_transfer/redacted.rs` (`RedactedPath`, `RedactedName`,
  `RedactedBytes`, each printing `<n bytes>`); manual `Debug` on the ten listed types and four
  more found by a second scan for client bytes (`SendFile`, `StreamStep`, `PendingDelta`,
  `SignatureParser`), printing lengths, counts and non-sensitive enums. The containers keep
  their derive: everything under them is now redacted. Test
  `the_debug_form_of_a_handler_holds_no_name_path_link_target_or_data` formats the handler with
  a send session mid-transfer (staged file, rsync delta, made directory, links) and a resolved
  receive listing; it fails before the fix. `check-windows`, `check-macos` and `fuzz-replay`
  pass.

#### 195.C12 — Text-sizing damage stress tests run near the CI timeout on Windows

- **Surface:** PR #675 CI, Test windows-latest on `f8427056`. Two Task 104 tests in
  `freminal/src/gui/terminal/widget/text_sizing_damage_stress_tests.rs` hit nextest's 120 s
  terminate-after (slow-timeout 30 s × 4):
  `a_pane_that_skips_snapshots_never_leaves_a_back_buffer_stale` and `a_blinking_gliding_bar_leaves_no_stale_pixel_on_any_back_buffer`. They ran in 90.5–93.3 s
  on the two previous runs, and `a_gliding_cursor_leaves_no_stale_pixel_at_any_buffer_age` in
  59–61 s. Linux debug: 29.3 s, 28.8 s and 21.9 s. Pre-existing (on `main` with Task 104), not
  touched by this task; a slow test that crosses the limit by chance is a flaky test.
- **Cause (callgrind, debug, 3 cases):** 54% `ShowHarness::show_frame`, of which 46% is glyph
  rasterization (skrifa hinting in a debug build): every one of 120 random cases builds a fresh
  harness and atlas and re-rasterizes every glyph at every block size. 32% is
  `Surface::first_difference`, an element-wise compare of the whole framebuffer every frame;
  8% the model's own `render`.
- **Scope of fix:** test-only. The atlas stays per case (its state is covered: the dropped-glyph
  row retry feeds damage). The full-buffer compare and coverage loops become slice operations;
  the per-case random knobs (buffer depth, byte source, swap failures; the gliding test's cell
  size and pane offset) become an enumeration with longer cases, so the warm-up is paid fewer
  times and every combination is run rather than drawn. No timeout, override, ignore or
  platform skip; no assertion weakened.
- **Verification:** before and after times; `CaseStats` totals compared; new assertions that
  each combination reaches its properties (buffer age, failed swaps, skips, blink and glide);
  mutations of the damage history, the cursor's old quad, the full present after a failed swap
  and the block row damage fail the reduced tests as they fail the original ones.
- **Scheduling:** this task (CI on PR #675).
- **Fixed (2026-12-21).** `first_difference` compares the buffers with one slice equality and
  searches only on a mismatch; `cover` and `gpu_coverage` find the covered rows and columns by
  bisection and fill slices (identical to the per-pixel versions on 200,000 random quads with
  finite, fractional, out-of-pane and infinite edges, checked against the final code). The
  sweeps enumerate buffer depth 1–4 × byte source × swap failures (16 combinations, 120 frames
  each); the gliding test enumerates depth × swap failures (8 combinations, 60 seeds each,
  walking every cell size and pane offset). `FREMINAL_DAMAGE_STRESS_CASES` is now seeds per
  combination. New per-combination assertions: exact frame count, partial repaints, a skip run of
  at least 10 snapshots, the depth's buffer age reached, failed swaps exactly where enabled,
  both blink phases and glide (blinking sweep), fractional and double-width quads (gliding).
  Linux: 28.7 → 3.7 s, 28.7 → 3.6 s, 21.5 → 0.7 s. The sweeps run 1,920 frames instead of
  8,400 (per-frame cost about 1 ms plus 0.11 s of atlas warm-up per case); the gliding test
  48,000 steps instead of 24,000. Mutations (age ignored in `redraw_region`, the cursor's previous
  quad dropped on either path, no full present owed after a failed swap, row damage cut to the
  top changed row) fail the same tests before and after.

#### 195.C13 — Release fuzzing gate: paths with no reaching target or recorded decision

- **Surface:** the v0.13.3 release fuzzing gate (`freminal-release`, "Fuzzing gate"),
  `cargo xtask fuzz-audit v0.13.2` on `release/v0.13.3` (116 changed files), 2026-12-21.
  Six changed paths had neither a target that reaches them nor a recorded no-fuzz decision.
- **Impact:** without seeds or dictionary tokens, the stateful paths are reached only by blind
  mutation of CSI and OSC bytes. Without a recorded decision, the gate cannot say why a path is
  safe to leave unfuzzed.
- **Scope of fix:** fuzz data only (`fuzz/seeds/terminal_state/`, `fuzz/dict/ansi.dict`) for the
  three stateful or output-driven paths, and a recorded decision for the other three. No
  product code.
- **Verification:** a `cargo fuzz coverage terminal_state` run over only the new seeds shows each
  handler reached; `fuzz-replay` passes.
- **Scheduling:** the v0.13.3 release pull request (maintainer ruling, 2026-12-21).
- **Closed with seeds (release PR, `eb18af87`):**
  - **Multiple cursors** (Task 103; `csi_commands/multi_cursor.rs`,
    `terminal_handler/multi_cursor.rs`): seeds `multi_cursor_shapes_colors_queries_clear_ris`
    (point, rectangle and per-cell shapes, both colors, the three queries, `CSI 2 J`, the
    harness's mid-stream resize, RIS) and `multi_cursor_small_grid_out_of_range_refit` (a 3x1
    grid resized to 132x3, out-of-range and overflowing coordinates, unknown group types, `ED 3`,
    the alternate screen); dictionary tokens for every `WHICH` form. Coverage over the new seeds:
    the parser and `handle_multi_cursor` 43 calls each, `cursors_reply_body` 12,
    `refit_multi_cursor` 14; every reply passes `check_reply_bytes`.
  - **XTSAVE / XTRESTORE** (Task 141; `csi_commands/xtsave.rs`,
    `terminal_handler/saved_modes.rs`): seed `xtsave_xtrestore_modes` (the side-effect-free set
    and listed modes, unknown and duplicate numbers, restore with nothing saved, DECSTR and RIS
    between save and restore, DECRQM replies); dictionary tokens for both forms. Coverage:
    XTSAVE 6 calls, XTRESTORE 14, `store_saved_mode` 42, `mode_to_restore` 128.
  - **OSC 9;9 working directory** (Task 188; `parse_conemu_cwd` in
    `terminal_handler/shell_integration.rs`): seed `osc9_9_conemu_working_directory` (absolute,
    quoted, relative, empty, unterminated quote, Windows-style, control characters, BEL and ST,
    inside OSC 133 marks); tokens `\x1b]9;9;` and two complete forms. Coverage:
    `parse_conemu_cwd` 22 calls.
- **Recorded decisions (no fuzzing needed):**
  - **OSC 52 read, `ClipboardRead::Allowed` arm** (Task 146.3; `handle_osc_clipboard_query` in
    `terminal_handler/osc.rs`): the arm only hands the query to the GUI as a window command,
    with no reply and no state in the emulator. `terminal_state` keeps reads `Denied`, the
    production default, so the emulator's own reply and the sanitizing of the selection name
    stay under its reply check; the reasoning is in the doc comment of
    `fuzz/fuzz_targets/terminal_state.rs`. Setting `Allowed` there would reach less.
  - **Pane teardown and spawn** (Task 197: `io/pane_teardown.rs` and the reader and teardown
    changes in `io/pty.rs` and `io/mod.rs`; Task 198: the Windows `PATH` and `PATHEXT` launch
    search in `io/pty.rs`; and the home-directory fallback there, from the unnumbered fix
    `c22978d7`): pane close, startup and the
    platform environment drive them. No byte a program writes to the terminal reaches them,
    and no target spawns a PTY. Task 206 records the same decision for the spawn error path.
  - **Kitty clipboard capability refusals** (Task 146; the PRIMARY-unavailable and text-only
    refusals in `terminal_handler/kitty_clipboard.rs` and `kitty_clipboard_read.rs`): every
    target that drives OSC 5522 (`terminal_state`, `kitty_clipboard_session`, `gui_reply`)
    reports PRIMARY available and any MIME type. These arms depend on what the platform
    clipboard can do, not on program input, and each answers with a fixed refusal status that
    the integration tests in `freminal-terminal-emulator/tests/kitty_clipboard.rs` cover. A later harness operation could toggle the capability if those arms grow
    state.

## Task 198 — Abandoned Dependencies and Vendored-Crate Hygiene (v0.13.3; complete 2026-12-21)

**Goal.** Act on the 2026-12-20 audit of the 20 crates Renovate flagged as abandoned: move
off the two that are genuinely unmaintained in our graph (`directories`, `winapi`), vendor
`filedescriptor`, bring `portable-pty` onto `windows-sys` with four upstream fixes that are
still open as pull requests upstream, and write down the vendoring rule so every vendored
crate is held to it. Added and activated on 2026-12-20 (maintainer). Branch
`task-198/abandoned-deps` from `main` `c4a1a6e3`, one PR against `main`, ahead of the
dependency-refresh PR.

**Audit summary (2026-12-20).** All 20 crates are on their latest crates.io release and have
no RUSTSEC advisory. Sixteen need nothing (build-tool only, active upstream, or finished).
`directories` is archived upstream. `winapi` has had no commit since 2021 and reaches us
four ways: `graphics_kitty.rs`, `portable-pty`, `filedescriptor` (crates.io 0.8.3; upstream
`main` moved to `windows-sys` in `1300cfb9b`) and `ntapi` via `sysinfo`'s `system` feature,
which is outside our control. `conv2` is finished but has one maintainer.

**Recon facts (2026-12-20), checked against the code.**

- `freminal-common` uses only `directories::BaseDirs` (`config_dir`, `data_dir`,
  `data_local_dir`, `home_dir`, `state_dir`) in `config.rs`, `window_state.rs` and
  `app_state.rs`; no `ProjectDirs`, so no qualifier or organisation is passed. `directories`
  6.0.0 and `dirs` 7.0.0 both build on `dirs-sys` 0.5.0 and compute each of those directories
  with the same expression. The one difference is when the answer is `None`: `BaseDirs::new()`
  is `None` without a home directory (Linux, BSD, macOS) or without any of the profile,
  roaming and local known folders (Windows), and then every path is `None`; `dirs` answers
  each directory on its own (for example `config_dir()` is `Some($XDG_CONFIG_HOME)` with no
  home). The port keeps the `BaseDirs` gate.
- `xtask`'s `LINT_PACKAGE_SCOPE` is `--workspace --exclude portable-pty`, so no gate
  (`cargo xtask test`, `check`, clippy, `check-windows`, `check-macos`) builds, lints or tests
  `portable-pty`, although it opted into `[lints] workspace = true` on 2026-11-21. It is
  clean today on Linux, Windows and macOS clippy and its tests and doctests pass on Linux. A
  new top-level member (`filedescriptor/`) falls inside the scope automatically.
- `portable-pty` is 0.9.3 on `main` (Task 197 moves it to 0.9.4). Its `nix` dependency is used
  only by unix code but is declared for every target (an unused dependency on Windows).
- Latest crates.io versions (2026-12-20): `windows-sys` 0.101.0 (already in `Cargo.lock`
  through `polling`, `dirs-sys` and others), `libc` 0.2.192 (workspace pins 0.2.191),
  `serial2` 0.2.41 (workspace pins 0.2.40), `thiserror` 2.0.21, `dirs` 7.0.0; every other
  `portable-pty` and `filedescriptor` dependency is already at latest.
- Upstream `filedescriptor/` at wezterm `main` `e832d45d` was last changed by `55770be5a`
  (2026-11-29), after `1300cfb9b`. Its manifest says 0.8.3, edition 2018, and takes
  `windows-sys` from wezterm's workspace (0.61.2).
- No benchmark in `freminal-bench-table` reaches `portable-pty` or `filedescriptor`: every
  PTY-path bench feeds bytes straight into the emulator. The PTY read and write path in
  production is `filedescriptor`'s `Read`/`Write` on the master descriptor.

**Rulings (maintainer, 2026-12-20).**

- **R198.1:** migrate `directories` to `dirs` 7.0.0.
- **R198.2:** port `freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs` from
  `winapi` to `windows-sys` and drop the direct `winapi` dependency.
- **R198.3:** vendor `filedescriptor` at WezTerm master HEAD (after `1300cfb9b`, the
  `windows-sys` port), as a top-level workspace member `filedescriptor/`, with a
  `filedescriptor/vendored.md` (source, commit, date, why, numbered changes).
- **R198.4:** port `portable-pty`'s own Windows code from `winapi` to `windows-sys`,
  following upstream `568f4ffad` as reference, and bring in upstream `55770be5a` (dropping
  the `authors` field).
- **R198.5:** also port these `portable-pty` fixes from open upstream PRs. Write our own code
  and tests; use `gh pr view/diff <n> --repo wezterm/wezterm` as reference and credit each in
  `vendored.md`:
  - **#8493/#7743:** `close_random_fds` (`portable-pty/src/unix.rs` around line 162) sets
    FD_CLOEXEC instead of closing, so a failed exec (for example a missing interpreter) makes
    `spawn_command` return `Err`. Add a test that fails before the fix. Then check how
    freminal reports a spawn error: does the pane show it, does `--hold` show it? Report what
    a user now sees.
  - **#8499/#8284 (Windows `search_path`):** split `PATHEXT` on `;` and skip empty entries
    (there's a panic today at `cmdbuilder.rs` around line 665, `&ext[1..]`); try `PATHEXT`
    extensions before the bare name; append the extension instead of replacing one; accept
    only regular files.
  - **#8200:** on Windows, start from the launching process's `PATH`, then append the
    machine and user registry entries that aren't already present (case-insensitive). Fall
    back to the registry when there's no `PATH`.
- **R198.6:** one `windows-sys` version, **0.101.0** (the latest), everywhere we control: the
  workspace dependency, `filedescriptor`, `portable-pty`, `graphics_kitty.rs`.
- **R198.7, the vendoring rule (applies to every vendored crate):** (a) bump all of the
  vendored crate's dependencies to their latest versions; (b) `[lints] workspace = true`,
  with every finding fixed. **No `#[allow]`s.** Casts go through `conv2`, every `unsafe`
  block gets a real `// SAFETY:` comment, and `unwrap`/`expect` become errors. This applies
  to `filedescriptor` (new) and is re-checked for `portable-pty`: confirm all of its
  dependencies are at latest.
- **R198.8:** `portable-pty` goes to **0.10.0**. `filedescriptor` gets its own version: bump
  from upstream's 0.8.3 to 0.9.0, since the lint fixes and error changes alter its API.
  Record that in its `vendored.md`.
- **R198.9:** write a new skill `.opencode/skills/freminal-vendored-crates/SKILL.md`, and add
  its row to the `agents.md` skills table. Match the frontmatter and style of the existing
  freminal skills. It covers: when a crate is vendored (R198.7, plus a `vendored.md` with
  source, commit, date and why); when a vendored crate changes (a logic change bumps its
  version in the same commit, 0.x: patch for fixes and internal changes, minor for a public
  API change or behaviour a caller can see; comment-, test- and format-only changes are
  exempt; update `Cargo.lock`; add a numbered `vendored.md` entry that credits any upstream
  source); ongoing (dependency refreshes include vendored crates); reviewer checks (flag a
  vendored-crate logic change without a version bump, and any `#[allow]` added inside a
  vendored crate); porting from upstream (write our own code and credit the upstream PR or
  commit).
- **R198.10:** leave `conv2` alone. Add a `Documents/FUTURE_PLANS.md` entry recording the
  vendoring contingency: if `conv2` is ever abandoned, vendoring is cheap (about 1,600 lines,
  little lint debt), and the trigger is an `unmaintained` advisory or an archived repository.

**Execution model.** Strictly sequential on the one branch, one commit per subtask (198.11 and
198.12 are two commits by design; 198.15 and 198.16 may share one `docs:` commit). Each commit
leaves `cargo xtask test` and clippy green; every commit that touches Windows code also passes
`cargo xtask check-windows` and `check-macos`. Task 197 (`freminal-197`) changes
`portable-pty/src/unix.rs` (`UnixMasterWriter` drop), bumps `portable-pty` to 0.9.4 and adds a
`vendored.md` entry; this task does not touch those lines and keeps its bump at 0.10.0. The
orchestrator merges `main` into this branch once 197 lands and resolves that conflict.

**Version bumps on this branch.** `portable-pty` moves to 0.10.0 and `filedescriptor` to
0.9.0 in the first commit that changes each one's logic; later commits on this unmerged
branch ride on that bump (R198.8 fixes the target versions for the task as a whole).

### 198.1 — Plan

- **Scope:** this section; `Documents/MASTER_PLAN.md` (Task Summary and Completion Tracking
  rows, v0.13.3 row); `Documents/PLAN_VERSION_130.md` (milestone and task tables).
- **Done (2026-12-20).**

### 198.2 — Bring `portable-pty` into the gates

- **Scope:** `xtask/src/main.rs` (`LINT_PACKAGE_SCOPE` and the doc comments that describe it).
- **What:** `LINT_PACKAGE_SCOPE` becomes `["--workspace"]`, so `check`, clippy,
  `check-windows`, `check-macos`, `test` and the default-features run cover `portable-pty`
  (and, from 198.5, `filedescriptor`). Doc comments stop calling it excluded. Justification:
  R198.7(b) holds vendored crates to the workspace lints, and the Windows changes in 198.6 and
  198.9–198.10 and the regression tests in 198.8–198.10 are only checked if a gate builds them.
- **Verification:** `cargo xtask test`, `cargo xtask check`, `check-windows`, `check-macos`.
- **Prohibitions:** no change to any other xtask behaviour. **Stop:** if `portable-pty` fails
  any gate.
- **Done (2026-12-20).** `portable-pty` passed every gate unchanged: `cargo xtask test`
  now runs its 9 tests (16,235 in all), and `check`, `check-windows` and `check-macos` are
  clean.

### 198.3 — Workspace dependency versions

- **Scope:** root `Cargo.toml` `[workspace.dependencies]`, `Cargo.lock`.
- **What:** add `windows-sys = { version = "0.101.0", default-features = false }` (R198.6);
  `libc` 0.2.191 → 0.2.192 and `serial2` 0.2.40 → 0.2.41 (R198.7(a): dependencies of the
  vendored crates); update the duplicate-versions comment.
- **Verification:** the suite, `cargo deny check`, `check-windows`, `check-macos`.
- **Done (2026-12-20).** `windows-sys` 0.101.0 added (no user yet); `libc` 0.2.192 and
  `serial2` 0.2.41 in `Cargo.lock` and `fuzz/Cargo.lock`. The duplicate-versions comment is
  unchanged: 0.101 was already in the graph. Suite, clippy, `cargo deny check`,
  `check-windows` and `check-macos` green.

### 198.4 — Vendor `filedescriptor`: plain import

- **Scope:** new `filedescriptor/` (upstream `Cargo.toml`, `LICENSE.md`, `README.md`,
  `src/lib.rs`, `src/unix.rs`, `src/windows.rs` at wezterm `e832d45d`, byte for byte), new
  `filedescriptor/vendored.md`, root `Cargo.toml` (`exclude` entry only).
- **What:** the provenance commit. The crate is not yet a member or a dependency, so the
  build is unchanged; `vendored.md` records source, commit, date, why (R198.3) and starts an
  empty numbered change list.
- **Verification:** the suite (unchanged), pre-commit, `cargo xtask lint-markdown`.
- **Prohibitions:** no edit to the upstream files in this commit. **Stop:** if a hook rejects
  an upstream file (that needs a decision, not an edit here).
- **Done (2026-12-20).** `src/*.rs` and `Cargo.toml` verbatim except the manifest's
  `readme` line; `LICENSE.md` kept byte for byte as `LICENSE` and the generated `README.md`
  left out, because markdownlint and tombi reject them. Both recorded in `vendored.md`.

### 198.5 — `filedescriptor`: workspace lints, dependencies, version 0.9.0

- **Scope:** `filedescriptor/**`, root `Cargo.toml` (member, `filedescriptor` workspace dep as
  a path dependency, `exclude` entry removed), `portable-pty/Cargo.toml` and the
  `portable-pty` call sites only as far as the new `filedescriptor` API requires,
  `portable-pty/vendored.md`, `Cargo.lock`, `fuzz/Cargo.lock`, `deny.toml` only if a licence
  clarification is needed (stop first; see below).
- **What:** edition 2024, `[lints] workspace = true`, version 0.9.0, `windows-sys` 0.101.0
  through the workspace, every other dependency at latest (R198.7(a)). Fix every clippy finding
  on Linux, Windows and macOS with no `#[allow]` (R198.7(b)): `conv2` for casts (a checked
  conversion that changes a boundary's behaviour is called out in `vendored.md`), a real
  `// SAFETY:` on every `unsafe` block (the invariant the call relies on and why it holds,
  never a restatement), `unwrap`/`expect` replaced by the crate's error type. Add unit tests
  for every behaviour change, and a pipe-throughput bench (`filedescriptor/benches/`) whose
  identical source is first measured against crates.io 0.8.3 (198.17). `portable-pty` moves
  to 0.10.0 here if its code changes (it does: the dependency source changes), with a
  `vendored.md` entry.
- **Verification:** the suite, clippy, `check-windows`, `check-macos`, `check-docs`,
  `cargo deny check`, `cargo machete`.
- **Stop:** a finding that cannot be fixed without `#[allow]` (report the exact case); a
  `windows-sys` 0.101 API gap; `cargo deny` needing an exception.
- **Done (2026-12-20).** Every finding fixed with no `allow` on Linux, Windows and macOS.
  Behaviour changes, each recorded in `filedescriptor/vendored.md` (11 entries):
  - poll timeouts saturate;
  - Windows I/O lengths clamp instead of truncating;
  - a `WSAStartup` failure is an error rather than a panic;
  - the macOS `select` path's `unwrap` became an error.
  No public signature changed, so `portable-pty` needed no call-site edit. It is now 0.10.0.
  Its `winapi` dependency gained the `processenv` and `winerror` features, which it had only
  had through the crates.io `filedescriptor`'s feature unification (removed with `winapi` in
  198.6). 13 unit tests and 6 doctests; break-check done on the timeout saturation. Suite
  (16,248), clippy, `check-windows`, `check-macos`, `check-docs`, machete and deny green.

### 198.6 — `portable-pty`: `windows-sys`, upstream `55770be5a`, dependency re-check

- **Scope:** `portable-pty/Cargo.toml`, `portable-pty/src/lib.rs`, `src/cmdbuilder.rs`
  (the `ExpandEnvironmentStringsW` import only), `src/win/*.rs`, `portable-pty/vendored.md`,
  `Cargo.lock`, `fuzz/Cargo.lock`.
- **What:** replace every `winapi` use with `windows-sys` 0.101 (upstream `568f4ffad` as
  reference, our own code); drop the `winapi` dependency; the manifest's stale "no
  `[lints]`" comment and the `authors` remark follow upstream `55770be5a`; `nix` moves under
  `cfg(unix)`; every dependency confirmed at latest (R198.7(a)). `vendored.md`: correct the
  "Version" line and add the entries for changes already made since vendoring that it lacks
  (echo-off `5ff39868`, `--hold` `69cac8f9`, home directory `c22978d7`, temp-file test retry
  `cda4ee88`), plus this subtask's entries.
- **Verification:** the suite, clippy, `check-windows`, `check-macos`.
- **Done (2026-12-20).** No `winapi` left in `portable-pty`. `STILL_ACTIVE` is a signed
  `NTSTATUS` in `windows-sys`, so it is compared through a `cast_unsigned` constant with the
  same value; every other constant keeps its `u32` type. Every dependency is at its latest
  release. `vendored.md` entries 15–19 added and the "Version" line corrected. Gates green.

### 198.7 — `graphics_kitty.rs`: `windows-sys`, drop `winapi`

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs` (the
  `cfg(windows)` production functions and Windows test helpers),
  `freminal-terminal-emulator/Cargo.toml`, root `Cargo.toml` (`winapi` workspace entry
  removed once unused), `Cargo.lock`, `fuzz/Cargo.lock`.
- **What:** each `winapi` item replaced by its `windows-sys` 0.101 equivalent with the same
  value and type width; the test that pins `FILE_ATTRIBUTE_REPARSE_POINT` pins it against
  `windows-sys`. No behaviour change.
- **Verification:** the suite, clippy, `check-windows`, `check-macos`;
  `cargo tree -i winapi --target all -e normal` shows only `ntapi` via `sysinfo` (and
  dev-only paths).
- **Done (2026-12-20).** The `winapi` dependency and its workspace entry are gone.
  - `FILE_DISPOSITION_INFO.DeleteFile` is a byte set to 1, as before.
  - `MapViewOfFile` now returns an address struct; its `Value` is null-checked and the struct
    is passed back to `UnmapViewOfFile`.
  - The local `FILE_NAME_NORMALIZED` constant is replaced by the `windows-sys` one (also 0).

  Two leftover references were fixed in the same commit: the Renovate group in `renovate.json`
  now names `windows-sys`, and a comment in `freminal/src/gui/platform.rs` no longer names
  `winapi`. Windows clippy with `--all-targets` (which compiles the Windows tests) is clean,
  and `cargo tree -i winapi` shows only `ntapi` via `sysinfo`.

### 198.8 — `close_random_fds`: close-on-exec instead of close (#8493/#7743)

- **Scope:** `portable-pty/src/unix.rs` (`close_random_fds` and a test module; not the
  `UnixMasterWriter` lines Task 197 changes), `portable-pty/vendored.md`, a `changelog.d/`
  fragment.
- **What:** set `FD_CLOEXEC` on every descriptor above 2 instead of closing it, so std's
  exec-error pipe survives and `spawn_command` returns the exec error.
- **Tests:** spawning an executable script whose interpreter does not exist returns `Err`
  with `ErrorKind::NotFound`; fails before the fix.
- **Also:** trace what freminal does with that error (`PtyInitError::Spawn` from
  `run_terminal`) for a first tab, a new tab or split, and with `--hold`, and record what the
  user sees here. A defect found is a cleanup entry, not a fix in this subtask.
- **Done (2026-12-20).** The test (`spawn_reports_error_when_script_interpreter_is_missing`)
  failed before the fix: the spawn returned `Ok`. It now gets an `io::Error` with
  `NotFound`. `vendored.md` entry 20; fragment `changelog.d/spawn-failure-reported.toml`.
  What the user sees now:
  - first window, including `-e` and positional commands: the fatal panel "Failed to start
    shell";
  - new tab, split or new window: an error toast;
  - layout pane: a toast naming the pane id, and "Failed to start session" if no window
    started.
  `--hold` does not apply, because there is no pane to hold. The message text is only "The
  shell could not be started: failed to initialize PTY", with no program and no OS error.
  That is 198.C3.

### 198.9 — Windows `search_path`: `PATHEXT` (#8499/#8284)

- **Scope:** `portable-pty/src/cmdbuilder.rs`, `portable-pty/vendored.md`, a `changelog.d/`
  fragment.
- **What:** a pure helper that splits `PATHEXT` on `;` and drops empty entries, compiled on
  every platform and called by the Windows `search_path`; in each `PATH` directory try
  `<exe><ext>` for each extension first (appended, not substituted), then the bare name;
  accept only regular files (`is_file`).
- **Tests:** the helper on every platform (empty entries, trailing `;`, lone `.`, spaces);
  a Windows-only `search_path` test with a temp directory (extensionless script beside a
  `.cmd`, `pip3.12.exe`, a directory named like a candidate, an empty `PATHEXT` entry).
- **Done (2026-12-20).** `pathext_extensions` (`cfg(any(windows, test))`), extensions tried
  first and appended, `is_file` only. 3 helper tests run everywhere; 5 Windows-only
  `search_path` tests compile clean under Windows clippy and run only on Windows CI.
  `vendored.md` entry 21; fragment `changelog.d/windows-pathext-search.toml`.

### 198.10 — Windows `PATH`: keep the launching process's (#8200)

- **Scope:** `portable-pty/src/cmdbuilder.rs` (`add_windows_registry_env` and a pure merge
  helper), `portable-pty/vendored.md`, a `changelog.d/` fragment.
- **What:** collect the machine and user registry `Path`; the result is the launching
  process's `PATH` followed by the registry entries not already present, compared
  case-insensitively, empty entries dropped; with no inherited `PATH`, the registry value.
  The merge helper works on UTF-16 units so it compiles and is tested on every platform.
- **Tests:** precedence kept, duplicates dropped case-insensitively, no-`PATH` fallback,
  empty registry value, malformed UTF-16 entries kept distinct.
- **Done (2026-12-20).** `merge_path_units` (`cfg(any(windows, test))`) with 8 tests that run
  on every platform. The registry glue is Windows-only and runs only on the Windows CI job.
  `vendored.md` entry 22; fragment `changelog.d/windows-launch-path-kept.toml`.

### 198.11 — Pin the platform directories (before the `dirs` switch)

- **Scope:** tests in `freminal-common/src/config.rs`, `window_state.rs`, `app_state.rs`.
- **What:** for every function that resolves a path from `BaseDirs` (user config, log,
  recordings, layouts, shell-integration fallback, window state, app state), a test of the
  exact path under a controlled environment: Linux and BSD with `HOME` and each `XDG_*_HOME`
  set to an absolute temp path, unset, and relative (ignored); macOS with `HOME`; Windows
  against `%APPDATA%` / `%LOCALAPPDATA%`. Passes against `directories` 6.0.0.
- **Done (2026-12-20).** All seven functions are pinned.
  - Linux/BSD: an absolute `XDG_*_HOME`, the variable unset, and a relative one (ignored).
  - macOS and Windows: tests that only compile here and run on those CI jobs.
  - One crate-wide `test_env::ENV_LOCK` and `EnvVarGuard` (`set`/`remove`), plus `with_home`
    and `with_xdg_base`. The shell-integration lock is now this lock.
  - The existing `shell_integration_dir_is_some_on_supported_platforms` no longer creates
    directories in the real home on Unix.
  - Break-check done. Passes against `directories` 6.0.0 under nextest and threaded
    `cargo test`.

### 198.12 — `directories` → `dirs` 7.0.0 (R198.1)

- **Scope:** new `freminal-common/src/base_dirs.rs` (`pub(crate)`), the three call-site files,
  `freminal-common/Cargo.toml`, root `Cargo.toml`, `Cargo.lock`, `fuzz/Cargo.lock`.
- **What:** a `BaseDirs` replacement built from `dirs` functions with the same `None` gate as
  `directories` (see recon). The 198.11 tests pass unchanged.
- **Stop:** any path differs.
- **Done (2026-12-20).** `base_dirs.rs` builds each accessor from the `dirs` function that
  computes the same expression on the same `dirs-sys` 0.5.0, and keeps the old `None` gate:
  - Linux, BSD and macOS: no home directory;
  - Windows: any of profile, roaming or local AppData missing.
  Only accessors freminal reads exist, each gated to the platforms that read them. The 198.11
  pin tests pass unchanged. `directories` is gone from both lockfiles. Gates green.
  The `None` gate has no test, and this is accepted. On Linux an unset `HOME` falls back to
  the passwd entry, and a Windows known folder cannot be removed from a test. Equivalence
  rests on reading both crates' sources, which call the same `dirs-sys` 0.5.0 functions.

### 198.13 — The `freminal-vendored-crates` skill (R198.9)

- **Scope:** new `.opencode/skills/freminal-vendored-crates/SKILL.md`, `agents.md` table row.
- **Done (2026-12-20).** The skill covers what R198.9 lists, plus the registration points
  the import missed (`flake.nix` `packageSrc`, `ATTRIBUTIONS.md`, `codecov.yml`, Renovate;
  198.C2), the verbatim-import-first rule, and the bump-once-per-branch rule. `agents.md` row
  added.

### 198.14 — `conv2` contingency (R198.10)

- **Scope:** `Documents/FUTURE_PLANS.md` (new B entry).
- **Done (2026-12-20).** B.24, "Vendor `conv2` If It Is Abandoned".

### 198.15 — Benchmark catalogue

- **Scope:** `.opencode/skills/freminal-bench-table/SKILL.md` (a row for the new
  `filedescriptor` bench).
- **Done (2026-12-20).** A `filedescriptor/benches/pipe_io.rs` section with the `pipe_io` /
  `write_read_4x4k` row.

### 198.16 — Gates and `winapi` tree

- **What:** the full gate list on the final commit, `cargo tree -i winapi --target all -e
  normal` recorded here.
- **Done (2026-12-20, on `26f4fcb3`).**
  - All gates green:
    - `cargo xtask test` (16,268 passed);
    - clippy `-D warnings`;
    - `check-windows`, `check-macos`, `check-docs`;
    - `machete`, `deny`, `fmt`, `lint-markdown`, `changelog check`;
    - `nix build .#freminal`.
  - `cargo tree -i winapi --target all -e normal`: only `winapi` ← `ntapi` ← `sysinfo` ←
    `freminal`. Before this task it was also reached through `filedescriptor` 0.8.3,
    `portable-pty` and `freminal-terminal-emulator`.
  - Including dev and build edges, `criterion`'s `page_size` and `vergen`'s `sysinfo` remain.

### 198.17 — Benchmarks

- **What:** PTY I/O before (crates.io `filedescriptor` 0.8.3, the same bench source outside
  the repository) and after (vendored 0.9.0), pinned with `taskset -c 12,13`, `setarch -R`,
  PSI `some avg10` under 2; callgrind instruction counts for the deterministic read/write
  loop. Gate 5% (`freminal-bench-table`). Results recorded here.
- **Done (2026-12-20).** The bench and callgrind driver were run identically in two scratch
  crates (crates.io 0.8.3 and the vendored 0.9.0), after 198.C4 made them interleave one
  chunk at a time.
  - Callgrind, 20,000 × 4 round trips (deterministic across repeats): 10,961,052 instructions
    before, 10,960,869 after (−0.002%).
  - Criterion `pipe_io/write_read_4x4k`, pinned to cores 12–13 with `setarch -R` and PSI
    `some avg10` between 0.05 and 0.46, three alternating rounds:

    | Round | Before (median) | After (median) |
    | ----- | --------------- | -------------- |
    | 1     | 687.19 ns       | 678.34 ns      |
    | 2     | 683.21 ns       | 684.19 ns      |
    | 3     | 682.01 ns       | 686.08 ns      |

    The means are 684.1 ns and 682.9 ns (−0.2%), within noise and inside the 5% gate.

### 198.18 — Review

A `reviewer` pass over the whole branch diff against this section, with attention to
`SAFETY:` comments that restate the code, cast replacements that change boundary behaviour,
and error paths that used to panic and now return something a caller ignores. Every finding
is fixed or becomes a `198.CN` entry.

**Done (2026-12-20).** Three passes:

- first pass: R1–R24, fixed in 198.C4, 198.C5 and 198.C6;
- second pass: S1–S4 and N1–N7, fixed in 198.C8;
- third pass: one nit, fixed in 198.C9.

198.C7 waited for the merge of Task 197 and is done (no code change; see its entry).

### Task 198 cleanup entries

#### 198.C1 — Windows `redirect_stdio` closes the process's standard handle on failure

- **Surface:** `filedescriptor/src/windows.rs`, `FileDescriptor::redirect_stdio_impl`
  (inherited from upstream, found during 198.5).
- **Impact:** the process's original standard handle is wrapped in an owning
  `FileDescriptor` before the steps that can fail. If `OwnedHandle::dup` fails, or
  `SetStdHandle` fails, that value is dropped and the handle the process still uses as
  stdin/stdout/stderr is closed. On the `SetStdHandle` failure path the duplicate already
  released with `into_raw_handle` is also leaked. Nothing in freminal calls
  `redirect_stdio` today, so this is a latent defect in a public API of the vendored crate.
- **Fix scope:** that function only. Duplicate `f` before taking ownership of the original
  handle. If `SetStdHandle` fails, take the duplicate back into an owning value so it is
  closed, and never drop the original on an error path. Record it in `vendored.md`. The Unix
  version already saves a duplicate, so it is not affected.
- **Verification:** Windows clippy (`check-windows` and per-package `--all-targets`), plus a
  Windows-only test that redirects stdout to a pipe and restores it. That test runs only on
  the Windows CI job, and the final report lists it.
- **Scheduling:** this task, after 198.15 and before the review (198.18).
- **Done (2026-12-20).** The function now duplicates first and calls `SetStdHandle` with the
  still-owned duplicate. Only after success does it release the duplicate to the slot and wrap
  the original. Two Windows-only tests: a round trip through a pipe, and a failed redirect
  (an unduplicable handle value) that leaves stdout unchanged. Both compile clean and run only
  on Windows CI. `filedescriptor/vendored.md` entry 12.

#### 198.C2 — `filedescriptor` missing from the Nix package source and from `ATTRIBUTIONS.md`

- **Surface:** `flake.nix` (`packageSrc` fileset) and `ATTRIBUTIONS.md` (found while drafting
  198.13). Both were missed when 198.4 imported the crate and 198.5 made it a workspace
  member.
- **Impact:** the fileset lists every workspace member except `./filedescriptor`, so
  `nix build .#freminal` cannot load the workspace (the member's manifest is missing from
  the source). `ATTRIBUTIONS.md`, the single source of truth for third-party attribution,
  lists `portable-pty` but not `filedescriptor` (MIT, Wez Furlong), whose licence requires
  attribution.
- **Fix scope:** add `./filedescriptor` to `packageSrc`; add a `filedescriptor` entry under
  "Vendored source code" in `ATTRIBUTIONS.md`, worded like the `portable-pty` entry.
- **Verification:** `nix build .#freminal` succeeds; `cargo xtask lint-markdown`.
- **Scheduling:** this task, right after 198.8 is committed (its own `fix:` commit).
- **Done (2026-12-20).** Both added; `nix build .#freminal` succeeds (the package sets
  `doCheck = false`, so that build compiles but runs no tests).

#### 198.C3 — Spawn errors reach the user as "failed to initialize PTY"

- **Surface:** found while tracing 198.8.
  - `freminal-terminal-emulator/src/error.rs:59-61`: `InterfaceError::PtyInit` displays
    `"failed to initialize PTY"` without its source.
  - The GUI callers format the `anyhow` error with `{e}`, which prints only the outermost
    message:
    - `freminal/src/gui/app_impl.rs:5480` (first window);
    - `app_impl.rs:1322` (new window);
    - `freminal/src/gui/tab_spawning.rs:146`, `:257` and `:423` (tab, split, layout pane).
  - `PtyInitError::Spawn(e.to_string())` (`io/pty.rs:1013-1016`) does not name the program,
    and std's `NotFound` text does not either.
- **Impact:** once 198.8 lands, a program that cannot be executed produces the fatal panel
  or a toast, as intended. But the text says "The shell could not be started: failed to
  initialize PTY", with no program and no OS error, in both the UI and the log. Separately:
  - the panel says "shell" when the program came from `-e` or a positional command;
  - the layout "Failed to start session" panel (`app_impl.rs:5744-5751`) carries no error
    detail at all.
- **Fix scope:**
  - include the source in `InterfaceError::PtyInit`'s Display, or format with `{e:#}` at
    the callers;
  - name the program in `PtyInitError::Spawn`;
  - word the panel and toasts for a command as well as a shell;
  - give the layout fatal panel the last spawn error.
- **Verification:** unit tests on the formatted messages (program name and OS error
  present); a test that a missing-interpreter `-e` program produces that text.
- **Scheduling:** a new v0.13.4 task, numbered by the orchestrator. It is GUI and emulator
  error-reporting work in files this dependency-hygiene task does not own (a stop condition
  for this task); the final report flags it so the orchestrator can choose to pull it in.
- **Moved to Task 206 (2026-12-21, orchestrator).**

#### 198.C4 — Review findings in `filedescriptor` and the changelog gate (198.18 R2–R10, R12, R16, R19, R22)

- **Surface:** the 198.18 review.
  - `filedescriptor` uses std `try_from` where the vendoring rule and
    `freminal-numeric-conversions` require `conv2` (R3).
  - `benches/pipe_io.rs` writes 16 KiB before reading, which deadlocks on the Windows
    default ~4 KiB pipe buffer (R5).
  - Unix `redirect_stdio` drops the saved original when `no_cloexec` fails after `dup2`
    (R6).
  - `dup_of_a_closed_descriptor_names_it_in_the_error` races descriptor reuse under
    threaded `cargo test`, which the nightly job runs (R7).
  - Two Windows `redirect_stdio` tests are fragile: harness output can reach the pipe
    (R8), and with no stdout the failed-redirect test passes vacuously (R9).
  - Some `SAFETY:` comments restate the call or sit on safe functions (R10).
  - `filedescriptor/src/` is not a changelog product path (R2).
  - The crate lacks `rust-version.workspace = true` (R19, together with `portable-pty`).
  - `vendored.md` wording on API impact, the cached `WSAStartup` failure and
    sub-millisecond poll timeouts (R12, R16, R22).
- **Impact:** contract mismatch (R3); a bench that cannot run on Windows (R5); a lost
  standard stream on a rare error (R6); flaky tests under threaded runs (R7, R8); a test that
  can pass without exercising the fix (R9); weak safety documentation (R10); a user-visible
  change to `filedescriptor` that could merge without a fragment (R2).
- **Fix scope:** `filedescriptor/` (src, bench, `Cargo.toml`, `vendored.md`),
  `portable-pty/Cargo.toml` (`rust-version` only), and `xtask/src/changelog/require.rs` plus
  the `freminal-changelog` skill description.
- **Verification:** suite, threaded `cargo test -p filedescriptor`, clippy on all three
  targets, `check-docs`; the 198.17 baseline is captured with the fixed bench (the "before"
  copy updated identically).
- **Scheduling:** this task, before 198.17.
- **Done (2026-12-20).** Every item fixed.
  - `conv2` replaces `try_from` throughout.
  - The bench writes and reads one chunk at a time.
  - Unix `redirect_stdio` restores the original stream. It has no test, because `fcntl`
    cannot be made to fail after a successful `dup2`.
  - Test fixes: `c_int::MAX` in place of a reused descriptor, a pipe drain, and a
    known-handle precondition.
  - `dup2` helpers are now `unsafe fn`.
  - Poll timeouts round sub-millisecond waits up.
  - `rust-version` added to both crates; `filedescriptor/src/` is a changelog product path.
  - Follow-up: `impl AsSocket for FileDescriptor` removed. It could panic (`borrow_raw` on
    `INVALID_SOCKET`) and nothing used it. That public API removal rides on the unmerged
    0.9.0 bump.
  - `vendored.md` items 13–16.

#### 198.C5 — `portable-pty` brought to the vendoring rule (198.18 R1, R4, R10, R11, R13–R15, R17, R23)

- **Surface:** the 198.18 review.
  - `win/mod.rs` `poll` hands the waiter thread a raw handle from a clone that is dropped
    as soon as the thread is spawned, so `WaitForSingleObject` waits on a closed or reused
    handle. The `SAFETY:` comment claims otherwise (R1).
  - Four pre-existing `#[allow]`s, some `unsafe` blocks without `SAFETY:` comments, and
    std `try_from` where `conv2` is required (R4).
  - Thin `SAFETY:` comments in `win/mod.rs` (R10).
  - `vendored.md` notes still needed:
    - `PATHEXT` is now tried before a name that already has an extension or is a path
      (R14);
    - `PATH` dedupe folds with lowercase rather than Windows upcase (R15);
  - The spawn-failure fragment needs `platforms` (R13).
  - The missing-interpreter test's `ETXTBSY` exposure under threaded runs (R17).
  - `serial.rs` discards `poll`'s result (R23).
  - Windows pin tests create `%APPDATA%\Freminal\shell-integration` in the real profile
    (R11).
- **Impact:**
  - an async `wait` on a Windows child can return early, then never be woken again (R1);
  - the crate breaks the rule the new skill states (R4).
- **Fix scope:**
  - `portable-pty/src/**`, `portable-pty/vendored.md`;
  - `changelog.d/spawn-failure-reported.toml`;
  - the Windows pin-test comments in `freminal-common/src/config.rs`.
  Any `allow` that cannot be removed is a stop with the exact case.
- **Verification:** suite, clippy on all three targets (Windows with `--all-targets`).
- **Scheduling:** this task, after 198.C4.
- **Done (2026-12-20).**
  - **R1:** the waiter thread owns its own duplicate handle. A failed wait clears
    `waiter_spawned` (now `Arc<AtomicBool>`) before waking, so the next poll starts a new
    waiter.
  - **R4:** all four `allow`s removed:
    - `openpty` takes a `&raw mut` window size, which coerces on every libc;
    - a `conv2` `ioctl_request` helper;
    - `passwd_home_dir` is a free function, so no `CommandBuilder` method holds `unsafe`;
    - `HPCON` comes from `windows-sys`, as `isize`, passed through `with_exposed_provenance`.
  - Every `unsafe` block has a real `SAFETY:` comment, except the one in
    `UnixMasterWriter::drop`, which is the Task 197 lane's code (198.C7).
  - `conv2` replaces `try_from` and `as`.
  - **R13:** `platforms = ["linux", "macos"]`.
  - **R14, R15:** `vendored.md` notes.
  - **R17:** the script is written by a child `sh`, so the test holds no write descriptor
    that a forked child could inherit.
  - **R23:** `serial.rs` retries `EINTR` and propagates other `poll` errors.
  - **R11:** comments.
  - `vendored.md` entries 23–25. Windows clippy is clean with default, no-default and
    `serde` features.

#### 198.C7 — `UnixMasterWriter::drop` lacks a `SAFETY:` comment

- **Surface:** `portable-pty/src/unix.rs`, the `unsafe { libc::tcgetattr(..) }` in
  `UnixMasterWriter::drop` (found by 198.C5).
- **Impact:** the only `unsafe` block in `portable-pty` without a `SAFETY:` comment, against
  the vendoring rule.
- **Fix scope:** that comment only. The lines belong to Task 197's change to the same `Drop`,
  so this branch must not edit them before Task 197 lands.
- **Verification:** `rg -n "unsafe" portable-pty/src` shows a `SAFETY:` comment on every
  block; clippy.
- **Scheduling:** this task, in the first commit after the orchestrator merges `main` (with
  Task 197) into this branch. The final report flags it so the merge brings it back here.
- **Done (2026-12-21), no code change.** Task 197 deleted the `Drop` impl of
  `UnixMasterWriter` (dropping the writer now only closes its descriptor), so the
  `tcgetattr` block this entry names no longer exists. On the merged tree every `unsafe`
  block in `portable-pty/src`, Unix and Windows, carries a `SAFETY:` comment; clippy is clean.

#### 198.C6 — Documentation findings (198.18 R18, R20, R21, R24 and skill gaps)

- **Surface:** the 198.18 review.
  - The untestable `BaseDirs` `None` gate is undocumented as accepted (R18).
  - The `agents.md` workspace tree lacks the vendored crates (R20).
  - `ATTRIBUTIONS.md` versions do not mention freminal's copies (R21).
  - The bench-table row miscounts calls (R24).
  - The new skill lacks the changelog prefix, `rust-version` and workspace-tree
    registration points (R2, R19, R20).
- **Impact:** stale or inaccurate reference documentation.
- **Fix scope:** `Documents/PLAN_VERSION_130_3.md` (198.12 note), `agents.md`,
  `ATTRIBUTIONS.md`, the `freminal-bench-table` and `freminal-vendored-crates` skills.
- **Verification:** `cargo xtask lint-markdown`.
- **Scheduling:** this task, with 198.C4 and 198.C5.
- **Done (2026-12-20).** All five fixed. The skill's import checklist now includes
  `rust-version`, the changelog product prefixes and the `agents.md` tree, and says `conv2`
  rather than `try_from`.

#### 198.C8 — Second review pass findings (198.18 S1–S4, N1–N7)

- **Surface:** the second 198.18 review pass over 198.C4–C6.
  - S1: the macOS `select` `poll_impl` returns `Error::Io`, so the new `EINTR` retry in
    `serial.rs` never matches there.
  - S2: the `getpwuid` and `strsignal` `SAFETY:` comments claim per-thread validity; POSIX
    gives neither, so concurrent spawns can race on the shared record.
  - S3: the `pre_exec` `SAFETY:` comment does not name the reliance on libc resetting malloc
    locks at fork.
  - S4: in the Windows waiter, a persistent wait failure respawns without bound, and the
    thread keeps the first poll's waker, so a later poll with another waker is never woken.
  - Nits:
    - N1: wrong claim about how cmd.exe searches, in `vendored.md` entry 21;
    - N2: a stale test name;
    - N3: the redirect test's reliance on process isolation is undocumented;
    - N4: a doc line too long;
    - N5: the R17 test needs `sh` (check the Nix `doCheck`);
    - N6: a `SAFETY:` comment placed inside its block;
    - N7: `ioctl_request` errors carry no message.
- **Impact:**
  - a macOS serial wait returns `EINTR` as an error (S1);
  - a data race on the passwd record when two panes spawn at once (S2);
  - inaccurate safety documentation (S2, S3);
  - a Windows async wait that can busy-loop, or miss its wake-up after a task migrates (S4).
- **Fix scope:** `filedescriptor/src/unix.rs` and `vendored.md`; `portable-pty/src/**`,
  `portable-pty/Cargo.toml` (a `nix` feature if needed) and `vendored.md`.
- **Verification:** threaded and nextest runs of both crates, clippy on all three targets,
  the suite, and `nix build .#freminal` (N5).
- **Scheduling:** this task, before 198.17.
- **Done (2026-12-20).** All eleven items:
  - S1: macOS `select` errors are `Error::Poll`.
  - S2: `get_shell` and `passwd_home_dir` use `nix::unistd::User::from_uid`, re-entrant,
    and lose their `unsafe`. `strsignal` is kept, because it gives the user-visible
    description, and its comment now states the residual risk.
  - S3: the `pre_exec` comment names the libc fork-handler reliance.
  - S4: a shared `ProcessWaiter`. Every poll registers its waker before the exit check, and
    a failed wait is recorded and reported instead of respawning. It runs only on Windows;
    it is tested by 198.C10 R1 on the Windows CI job.
  - N1–N4, N6, N7 fixed. N5: the Nix package sets `doCheck = false`, so no `sh` is needed
    there.

#### 198.C9 — Windows async wait pends forever after an exit `is_complete` cannot see

- **Surface:** `portable-pty/src/win/mod.rs`, `is_complete` together with the 198.C8 waiter
  (third review pass).
- **Impact:** a process that exits with code 259 (`STILL_ACTIVE`), or a failed
  `GetExitCodeProcess`, makes `is_complete` report "running". Before 198.C8 that was a
  possible hang; with no respawn it is a certain one: the waiter has finished, no failure
  is recorded, and nothing wakes the task again.
- **Fix scope:** that file. The waiter records that the wait observed the exit; `poll` then
  returns `Ready` with exit code 259 when `GetExitCodeProcess` reports 259, and `Ready(Err)`
  when it fails. `vendored.md` note.
- **Verification:** Windows clippy (`--all-targets`), `check-windows`, the suite. Runs only on
  Windows CI.
- **Scheduling:** this task, before 198.17.
- **Done (2026-12-20).** The waiter records a `WaitOutcome` (`Pending` / `Exited` / `Failed`).
  On `Exited`, `poll` reads the exit code directly, so code 259 completes; a failed read is
  `Ready(Err)`. `query_exit_code` is shared with `is_complete`, whose behaviour is unchanged.
  Windows clippy is clean on every feature set.

#### 198.C10 — PR #676 review findings (R1–R6) and the vendored bool parameters (R7)

- **Surface:** the CodeRabbit review of PR #676 at `8fe4b38a`, six threads, and one finding
  of the same class found while checking them.
  - **R1** (plan, 198.C8 note): the 198.C8/C9 Windows `ProcessWaiter` has no test: a newer
    waker replacing the stored one, a recorded failure reported without a new waiter, and
    exit code 259 completing.
  - **R2** (`filedescriptor/src/lib.rs`): `set_non_blocking(bool)` is a bool parameter on a
    public signature, against `freminal-state-representation`. The vendored-crates rule holds
    vendored code to first-party rules.
  - **R3** (`filedescriptor/src/unix.rs`): no test reaches the `redirect_stdio` rollback taken
    when clearing close-on-exec fails after `dup2`. That failure cannot be provoked on a
    descriptor `dup2` has just installed, so the clear step needs a seam.
  - **R4** (`freminal-common` Windows path tests): the expected bases come from `APPDATA` and
    `LOCALAPPDATA`. `dirs` resolves Known Folders, so a redirected variable fails a correct
    path, and a missing one panics before the check.
  - **R5** (`portable-pty/src/cmdbuilder.rs`, `merge_path_units`): `PATH` is split on every
    `;`, but `std::env::split_paths`, which `search_path` uses, keeps a `;` inside a quoted
    entry. Merging `"C:\A;X";"C:\B;X"` drops the second directory as a duplicate fragment.
    Upstream #8200 has the same split.
  - **R6** (`cmdbuilder.rs`, `search_path`): `PATHEXT` extensions are tried before the bare
    name even when the name already ends in one, so `tool.exe` runs `tool.exe.exe` if both
    exist. `CreateProcessW` appends `.exe` only "if the file name does not contain an
    extension", and `SearchPathW` adds its extension "only if the specified file name does not
    end with an extension". Upstream #8284 has the same order. R198.5's reason for
    extensions-first is extensionless scripts beside `name.cmd`, which this case is not.
  - **R7** (`cmdbuilder.rs`): `set_controlling_tty(bool)` / `get_controlling_tty() -> bool`
    and the `EnvEntry::is_from_base_env` field are bools of the same class as R2.
- **Impact:** R5 and R6 can start the wrong program, or fail to find one, on Windows. R1 and
  R3 leave new behaviour without a test that fails if it regresses. R2, R4 and R7 are rule
  and robustness findings.
- **Fix scope:**
  - R1: `#[cfg(test)]` tests in `portable-pty/src/win/mod.rs`.
  - R2: a `BlockingMode` enum in `filedescriptor`, through both platforms.
  - R3: a private seam taking the close-on-exec step, plus Unix tests.
  - R4: the Windows tests in `app_state.rs`, `window_state.rs` and `config.rs` take their
    bases from `dirs`, with production unchanged.
  - R5: a quote-aware split in `merge_path_units`.
  - R6: the exact name first when its extension is a `PATHEXT` entry.
  - R7: named enums in `CommandBuilder`.
  - `vendored.md` entries for R2, R5, R6 and R7. Both crates ride their branch bumps
    (`filedescriptor` 0.9.0, `portable-pty` 0.10.0).
- **Verification:** a regression test for each of R1, R3, R5 and R6. R1, R4 and the Windows
  half of R6 run only on the Windows CI job; locally they are compiled and linted by
  `check-windows`. Then the full gates.
- **Scheduling:** this task, before the PR merges.
- **Done (2026-12-21).**
  - R1: five Windows-only tests in `win/mod.rs`: waker replacement, the same waker once, a
    failure keeping its kind and message, a recorded failure ending the future without a new
    waiter, and exit code 259 completing (it times out without 198.C9).
  - R2: `filedescriptor::BlockingMode` (`vendored.md` 18).
  - R3: `redirect_stdio_with` takes the close-on-exec step. Two stdin-only tests; removing the
    rollback fails the first.
  - R4: expected bases from `dirs::data_dir()` and `dirs::data_local_dir()`.
  - R5: quote-aware `split_path_units`; entries compared without quotes (`vendored.md` 27).
  - R6: `has_pathext_extension` puts the exact name first (`vendored.md` 28). The Windows
    test has a competing `grunt.cmd.exe`.
  - R7: `portable_pty::ControllingTty` and the private `EnvSource` (`vendored.md` 29).
  - Gates green, including `check-windows`, `check-macos` and `fuzz-replay`. R1, R4 and the
    Windows half of R5 and R6 run on the Windows CI job only.

#### 198.C11 — Second PR #676 review (R8–R10)

- **Surface:** the CodeRabbit review of PR #676 at `e15501b0`, three threads on 198.C10's
  changes.
  - **R8** (`cmdbuilder.rs`, `merge_path_units`): an entry is emitted verbatim, so an
    inherited `"C:\Tools`, whose quote never closes, absorbs the `;` before the next merged
    entry. Windows `split_paths` then yields one directory, `C:\Tools;D:\Apps`.
  - **R9** (`cmdbuilder.rs`, `search_path`): when the name ends in a `PATHEXT` extension, a
    miss on the exact name still falls through to the appended extensions, so `C:\A\tool.exe.exe`
    wins over `C:\B\tool.exe`. `CreateProcessW` and `SearchPathW` never extend such a name.
  - **R10** (`portable-pty/vendored.md` item 21): it still describes extensions-first for every
    name.
- **Impact:** R8 and R9 can start the wrong program, or fail to find one, on Windows. R10 is
  a stale record.
- **Fix scope:**
  - R8: emit each entry in the form `std::env::join_paths` produces on Windows. That is the
    directory `split_paths` reads from the entry (quotes removed: a path cannot contain `"`),
    quoted only when it contains `;`. Each input is still split on its own, so an unterminated
    quote ends with its own input string, exactly as `split_paths` reads that string.
  - R9: the names tried in one directory become a pure helper: only the exact name when it
    ends in a `PATHEXT` extension, otherwise the appended extensions and then the name.
    `search_path` walks the directories with it.
  - R10: item 21 points to item 28.
  - `vendored.md` items 27 and 28 are amended to match. The branch bump covers this.
- **Verification:**
  - A round-trip test: the directories read back from the merged value equal the
    de-duplicated directories of the inputs, including an unterminated quote. It runs through
    `split_paths` on Windows and through the crate's splitter everywhere.
  - Helper tests for the per-directory names.
  - A two-directory Windows `search_path` test.
  - Each new test fails on `e15501b0`. Then the full gates.
- **Scheduling:** this task, before the PR merges.
- **Done (2026-12-21).**
  - R8: `merge_path_units` emits the `join_paths` form. Tests:
    `merged_path_reads_back_as_the_deduplicated_input_directories` (six cases),
    `an_unterminated_quote_does_not_swallow_the_next_input`,
    `only_a_directory_with_a_semicolon_is_quoted`, and on Windows
    `an_unterminated_quote_stays_two_directories_for_split_paths`.
  - R9: `names_to_try` gives the names tried per directory. Tests:
    `a_name_ending_in_a_pathext_entry_is_tried_only_as_written`, and on Windows
    `search_path_never_extends_a_name_that_ends_in_a_pathext_entry` (two directories).
  - R10: `vendored.md` items 21, 27 and 28 rewritten. The over-long lines in both
    `vendored.md` files were rewrapped at the same time.
  - The Linux tests failed against the `e15501b0` function bodies; the Windows-only tests run
    on the Windows CI job. Gates green.

## Task 204 — Hold Frames During Chunked Graphics Transfers (v0.13.3; complete 2026-12-21)

**Goal.** A program that retransmits an image as a chunked kitty graphics transfer must never
have a frame drawn between the transfer's first and last chunk. Added to v0.13.3 by the
maintainer's ruling of 2026-12-20. Branch `task-204/hold-frames-chunked-graphics`, one PR
against `main`; merged via PR #679 (`6bc87058`) on 2026-12-21.

**Diagnosis (2026-12-20).** A Rust terminal game flickers. Its recording (17 s, 7,505 events,
decoded with `sequence_decoder.py`) shows:

- About 41 times a second it retransmits image 1 as a chunked transfer (`m=1` … `m=0`) with
  `a=T,f=32,s=360,v=270,c=160,r=60,i=1,p=1,o=z,C=1,z=-1`, outside its `CSI ? 2026`
  synchronized updates (which wrap only its text).
- At the first chunk freminal deletes image 1 and all its placements. That is spec-correct
  ("When re-transmitting image data for a specific id, the existing image and all its
  placements must be deleted") and matches kitty (checked in Task 136). It stays.
- The defect is that a frame can be drawn while the transfer is still receiving chunks, so it
  shows the deleted-but-not-yet-replaced state. The 4 ms `PTY_COALESCE_WINDOW`
  (`freminal-windowing/src/repaint_schedule.rs`) and `drain_pty_reads`
  (`freminal/src/gui/pty.rs`) hide it for most transfers, but 9 of the 702 transfers spanned
  more than 4 ms (up to 9 ms), and any other repaint trigger (cursor blink, another pane, the
  mouse) can also land in the gap.
- Feeding the recording one PTY read per snapshot (a headless replay) shows snapshots with
  image 1 absent after it first appeared; each is a frame that can flicker.

**Ruling R204.1 (maintainer, 2026-12-20).** While a kitty graphics chunked transfer is in
progress (`KittyTransfer::Receiving`), the PTY thread holds back presenting a new frame until
the transfer completes or fails. It reuses the mechanism freminal already has for DECSET 2026
synchronized updates rather than building a parallel one. The hold is bounded by a time
limit, so a program that never sends the final chunk cannot freeze the display: the
synchronized-update timeout is reused if possible, otherwise a named constant with a
justified value. When the limit fires, freminal presents normally and logs at `debug`
without the payload. Protocol-visible state and every reply stay unchanged.

**Design (recon 2026-12-20).**

- **The mechanism being reused.** `?2026` does not stop snapshots being published: each
  snapshot carries `skip_draw` (`TerminalSnapshot::skip_draw`, computed in
  `TerminalEmulator::build_snapshot` from `SnapshotModeFields`). The GUI keeps its last drawn
  render state on a `skip_draw` frame (`widget.rs`, `CursorFrame::Skipped`; the image
  textures come from `snap_images`, which only a drawn frame refreshes), and
  `DeferredChangeFlags` carries the scroll edge across skipped frames. The hold therefore
  sets `skip_draw` while a transfer is receiving: the snapshot is still published (the GUI
  stays a pure reader of it), the frame is not redrawn from it, and every consumer of
  `skip_draw` (deferred scroll edge, cursor baselines, damage) behaves exactly as it does for
  a synchronized update. Nothing the GUI reads besides the snapshot is added.
- **What holds.** Only a `KittyTransfer::Receiving` transfer whose first chunk removed a
  stored image (`a=t`/`a=T` naming one): only that has a gap to hide. A first-time transfer,
  `a=f`, `a=p` and a chunked `a=q` delete nothing and do not hold (narrowed from "any
  display-changing action" by review finding R2 of 204.8). `Discarding` does not hold: the
  transfer has already failed and nothing is coming. A single unchunked APC (any size, any
  medium, including `t=f/t/s`, whose payload is a path) is parsed and handled in one call, so
  deletion and re-creation land in the same snapshot and nothing needs to be held. A
  `t=f/t/s` path split over chunks is an ordinary chunked transfer and holds.
- **The limit.** `GRAPHICS_TRANSFER_HOLD_LIMIT`, 200 ms, the same value as the
  synchronized-update timeout (`SYNC_UPDATES_TIMEOUT_MS`) and derived from it, so freminal
  has one figure for "the longest a program may keep the screen from updating". The
  synchronized-update timeout itself cannot be shared as-is: on expiry it resets the
  `?2026` mode (which DECRQM reports), and the graphics hold must change nothing a program
  can observe. 200 ms is more than twenty times the longest measured transfer (9 ms), so a
  real transfer is not cut short, and short enough that a stuck transfer reads as a
  brief pause rather than a freeze.
- **Bounding the total hold.** The limit is measured from the start of the current run of
  held snapshots (held for either reason), not from the start of each transfer, and the run
  ends only when a drawn snapshot is built. Back-to-back transfers therefore cannot extend a
  run past the limit. Each transfer carries a serial number; once the limit fires for a
  transfer, that transfer is not held again, so a transfer that never completes costs one
  200 ms pause and then presents normally. A run that reached the limit (released by it, or
  carried past it by a synchronized update) is followed by `GRAPHICS_TRANSFER_HOLD_COOLDOWN`
  (50 ms): a transfer that the first snapshot built in the cooldown finds in progress is not
  held (a `?2026` block begun in the cooldown still holds as usual), so unless the program
  holds them itself, drawn snapshots keep being published for longer than the GUI's frame interval
  and actually reach the screen (204.8 R1: with a single drawn snapshot, the next transfer's
  first chunk replaced it in the `ArcSwap` before the GUI loaded it). The guarantee is per
  run: every run of held snapshots ends in a drawn snapshot within 200 ms; a synchronized
  update keeps its own independent 200 ms timeout as today, so a run that mixes both is at
  most 400 ms. A run that ends inside the limit gets no cooldown, so back-to-back replacing
  transfers can keep their own pane on an old frame (accepted, R204.2). The graphics
  deadline is not armed while a synchronized update holds; the sync timeout's wake applies
  both.
- **Waking when the limit fires on a silent program.** The PTY consumer's idle arm already
  wakes for the synchronized-update deadline; it gains the hold deadline too, and a build
  that releases a hold on its limit upgrades its wake the way the sync timeout does
  (`TimeDrivenState`, via a monotonic expiry count so a transfer that completes normally adds
  no wake for a hidden pane).
- **Nesting with synchronized updates.** `skip_draw = sync_holds || graphics_holds`. Sync
  inside a transfer, a transfer inside sync, and overlapping either way all stay held until
  both have ended (or their limits fire); the sync timeout's behaviour is unchanged.
- **Replies.** Replies are written to the reply queue during parsing
  (`freminal-reply-path`), never through the snapshot, so a held frame delays none of them.
- **Panes.** Each pane's PTY thread owns its emulator and its hold, so one pane's transfer
  holds only that pane.
- **Resets and abandonment.** RIS returns the transfer to `Idle`
  (`reset_in_flight_transfers`), a different command abandons it (`Idle`), a chunk error
  moves it to `Discarding`: each ends the hold at the next snapshot, by construction of the
  predicate. DECSTR leaves the transfer alone, so the hold continues exactly as long as the
  transfer does.
- **Common path.** With no transfer in progress and no synchronized update `build_snapshot`
  adds one enum check on the transfer state and reads no clock; `handle_incoming_data` adds
  one counter increment per transfer start.

### 204.1 — Plan

- **Scope:** this section, `MASTER_PLAN.md` (Task Summary, Completion Tracking, the v0.13.3
  row), `PLAN_VERSION_130.md` (milestone and task tables).
- **Deliverable:** the plan committed. **Done (2026-12-20).**

### 204.2 — Benchmark the chunked-graphics path (bench first)

- **Action class:** IMPLEMENTATION.
- **Scope:** `freminal-terminal-emulator/benches/buffer_benches.rs`; the catalog row in
  `.opencode/skills/freminal-bench-table/SKILL.md`.
- **Deliverable:** a group `bench_kitty_chunked_retransmit` that replays one game-shaped
  retransmission (a placed image re-sent as a 4-chunk `a=T` transfer) through
  `handle_incoming_data`, building a snapshot after every chunk, as the PTY consumer does when
  reads arrive apart; and a baseline for it, `bench_handle_incoming_data`,
  `bench_build_snapshot` and `bench_flood_pipeline` captured on the pre-fix code, plus
  callgrind instruction counts of `handle_incoming_data` + `build_snapshot` for the ASCII,
  CJK and SGR-heavy payloads.
- **Prohibitions:** no production code change.
- **Stop:** the bench compiles and the baseline is recorded under this subtask.

### 204.3 — Emulator: the hold, its limit and tests

- **Action class:** IMPLEMENTATION.
- **Scope:** `freminal-terminal-emulator/src/interface.rs` (the hold state, the limit, the
  combination with `skip_draw`, a read-only `time_until_graphics_hold_expires`, the expiry
  count accessor, the test clock), `terminal_handler/mod.rs` (the transfer serial and a
  crate-visible predicate), `terminal_handler/graphics_kitty.rs` (assign the serial at
  transfer start), `terminal_handler/reset.rs` only if its exhaustive field table requires
  it, and a new `freminal-terminal-emulator/tests/graphics_transfer_hold.rs`.
- **Deliverable:** R204.1 in the emulator. Tests, each failing before the change:
  a retransmission fed one chunk per read with a snapshot after each, asserting no drawn
  snapshot (`skip_draw == false`) shows image 1 absent once it has appeared; a transfer that
  never completes is presented once the limit passes, and is not held again; back-to-back
  transfers spanning more than the limit still produce a drawn snapshot within it; sync
  inside a transfer and a transfer inside sync, both orders of ending; a DA1 sent between
  chunks is answered before the final chunk arrives; a chunked `a=q` and a `Discarding` tail
  do not hold; RIS and a different command abandoning the transfer end the hold; DECSTR
  mid-transfer leaves it in place. The existing deletion-then-recreation tests stay unchanged.
- **Prohibitions:** no change to the transfer state machine's protocol behaviour, to any
  reply, or to the `?2026` timeout; no GUI change.
- **Stop:** `cargo xtask test` and clippy green.
- **Done (2026-12-20).** The pure state machine is `draw_hold.rs` (`DrawHold::decide`, time
  injected, 11 unit tests); `KittyTransferSerial` and `kitty_transfer_awaiting_display` in
  the handler; `build_snapshot` folds both holds into `skip_draw`. 14 integration tests in
  `tests/graphics_transfer_hold.rs`; with the transfer ignored, 11 fail. The three that pass
  either way are the chunked query (a "does not hold" case) and the two nesting orders where
  `?2026` is still active at every checked snapshot. `TerminalHandler::reset` gained a table
  row and its RIS saved-cursor loop moved into `clear_saved_cursors` (same behaviour) to stay
  under `too_many_lines`.

### 204.4 — PTY thread: wake when the limit fires

- **Action class:** IMPLEMENTATION.
- **Scope:** `freminal/src/gui/pty.rs` (`idle_wake_delay` / `idle_deadline_for`, the idle
  arm's publish condition, `TimeDrivenState`) and its tests.
- **Deliverable:** a pane whose program goes silent mid-transfer publishes a drawn snapshot
  and wakes the GUI when the limit passes; a build that releases a hold on its limit asks
  for a wake; a transfer that completes normally adds no wake. Tests for each.
- **Stop:** `cargo xtask test` and clippy green.
- **Done (2026-12-20).** `idle_wake_delay` takes the graphics deadline (earliest of three),
  the idle arm publishes when the hold is due, and `TimeDrivenState` captures the expiry
  count. Seven tests, including an end-to-end one with a real child that sends a first
  chunk and goes silent (the idle arm presents within the limit). With the production
  edits reverted, the deadline, publish-upgrade and end-to-end tests fail; the over-wake
  guard and the hand-built comparison test pass either way, as expected.

### 204.5 — Performance gate

- **Deliverable:** callgrind and timed runs (cores 8,9, `setarch -R`, PSI `some avg10`
  under 2) of the 204.2 set against the baseline; the common path flat (5% gate); the
  chunked-graphics row and the recording's replay (counts of gap-showing drawn snapshots)
  before and after, recorded here.
- **Stop:** a row over the gate, confirmed on a re-run, is reported to the orchestrator.
- **Done (2026-12-20), measured on the final code (`aa767370`) against `c4a1a6e3`.**
  Callgrind (instructions, 300 iterations; the arbiter):

  | Workload | Before        | After         | Change  |
  | -------- | ------------- | ------------- | ------- |
  | ASCII    | 235,480,182   | 235,482,973   | +0.001% |
  | CJK      | 426,793,071   | 426,795,868   | +0.001% |
  | SGR      | 1,701,796,354 | 1,692,514,027 | -0.5%   |
  | Replay   | 5,858,634,110 | 5,861,469,732 | +0.05%  |

  `handle_incoming_data` is unchanged on ASCII and CJK; `build_snapshot` adds about five
  instructions per call with no transfer in progress (no clock read). Timed (best of two
  interleaved passes, cores 8,9, `setarch -R`, PSI under 2): every `bench_handle_incoming_data`,
  `bench_build_snapshot`, `flood_pipeline` and `bench_kitty_chunked_retransmit` row within
  ±5% except two faster ones (`mixed` -8.0%, `partial_dirty` -6.8%, noise); the largest
  increases are `dirty_emoji_zwj_flags` +4.5% and `seq_batch1` +4.5%, which callgrind does
  not reproduce. Recording replay (one snapshot per PTY read): drawn snapshots showing the
  gap 4,875 -> 103, visible vanish edges 698 -> 5. All remaining gaps follow one of the four
  transfers the program corrupted, or its own `a=d` on exit (`204.C1`); the rise from 72
  (before the review fixes) is the transfer after each failure, which replaces nothing and
  so no longer holds.

### 204.6 — Documentation

- **Scope:** `Documents/KITTY_PROTOCOL_REFERENCE.md` (graphics: no frame mid-transfer, the
  limit), a `changelog.d/` fragment (`fix`: images updated rapidly by a program no longer
  flicker), `docs/kitty-protocols.md` if it covers graphics behaviour of this kind.
- **Stop:** `cargo xtask changelog check` and `cargo xtask lint-markdown` clean.
- **Done (2026-12-20).** New "Frames during a chunked transfer" subsection in the graphics
  part of the reference (not listed as a difference: no kitty comparison was made), fragment
  `changelog.d/kitty-graphics-retransmit-flicker.toml` (`fixed`, `graphics`), one sentence in
  `docs/kitty-protocols.md`. `apc-kitty-graphics.toml` unchanged: what the sequence supports
  did not change, only when frames are drawn.

### 204.7 — Fuzzing

- **Deliverable:** confirm whether a fuzz target drives `build_snapshot` across a chunked
  transfer; if none does, extend the closest target so the hold path runs under fuzzing.
  `fuzz-replay` green.
- **Decision (2026-12-20).** No new target: `terminal_state` builds up to 16 snapshots per
  input between chunks, and its seeds include chunked graphics (`apc_kitty_graphics_chunked`,
  `kitty_retransmit_same_id_and_number`, `kitty_session_tiny_chunks`), so `DrawHold::decide`
  runs on every transfer state the fuzzer reaches. The transfer state machine itself only
  gained a serial. `fuzz-replay` is run in the final gate.
- **Run (2026-12-21, after merging `main` `29711d78`).** `terminal_state` leaves direct
  graphics transmission open (only `t=f/t/s` file transmission is refused), so chunked
  retransmissions reach `DrawHold::decide`. 300 s: 80,276 runs at 266 exec/s, `cov` 27,589,
  `ft` 125,214, no findings; `fuzz-replay` green. No hold-specific oracle: the hold's
  property is a wall-clock bound, which the `draw_hold` unit tests check with an injected
  clock, and it changes no protocol state a fuzz oracle could compare.

### 204.8 — Reviews

- An adversarial review of the branch (architecture invariants: lock-free transport and
  the GUI as a pure reader; starvation; the limit), and a spec-conformance review against
  the kitty graphics spec confirming nothing protocol-visible changed. Every finding is fixed
  or becomes a `204.CN` entry.
- **Done (2026-12-20).** Spec-conformance review: no protocol-visible change. Its four nits,
  all fixed in the 204.8 commit:
  - S1: the reference claimed the spec requires deletion at the first chunk; it requires
    the deletion only; reworded.
  - S2: "never shows the gap" ignored the limit; reworded.
  - S3: the user doc's wording; reworded (and the hold narrowed by R2).
  - S4: DECRQM `?2026` and `q=` reply bytes across a limit release were untested; tests
    added.

  Adversarial review dispositions:
  - R1 (blocking): back-to-back transfers could keep the screen frozen, because the single
    drawn snapshot after a release was overwritten before the GUI loaded it. Fixed: the
    50 ms cooldown, with unit and cadence tests. The remaining throttling of a benign
    back-to-back same-id stream is `204.C3`.

  Final whole-branch review dispositions (all fixed in the 204.9 commit):
  - F1 (should-fix): the cooldown started at the limit release even while `?2026` held, so
    a run a synchronized update extended could end in one short-lived drawn snapshot with
    no cooldown. Fixed: the cooldown starts at the drawn build that ends a run in which the
    limit fired (`LimitRelease`), and also after any run that held for a transfer and
    lasted the full limit (`GraphicsInRun`), including a transfer that completed under sync.
  - F2: the reference did not say the replacement is named by `i=`. Fixed.
  - F3: a transfer that starts in the cooldown is never held; now stated (made precise in
    204.10: judged by the first snapshot that finds it in progress).
  - F4: a limit release under `?2026` counted an expiry and woke the GUI for a held frame.
    Fixed: the expiry is counted at the drawn build.
  - F5: the real-pty test's child cleanup was unchecked. Checked: no `sleep 30` remains
    after the test.
  - F6: tests added for a chunked `a=t` replacement (holds) and an `I=` transmit (does not).
  - R2 (should-fix): transfers with no gap held the pane. Fixed: only a transfer whose start
    removed a stored image holds (`ReplacedImage`), with tests for first-time `a=T`, `a=f`
    and `a=p`.
  - R3 (should-fix): docs promised a bound that did not hold. Fixed with R1; the reference
    states the 200 ms limit, the cooldown and the 400 ms combined case, and the user doc and
    changelog no longer promise a fixed figure.
  - R4: a clock read on every snapshot. Fixed: `decide` takes the clock lazily; a unit test
    counts reads.
  - R5: the end-to-end test could pass for the wrong reason and depended on catching the
    held window. Fixed: a marker printed after the first chunk, `sleep 30`, drawn snapshot
    within 2 s of the marker.
  - R6: the idle arm could wake for a frame still held by `?2026`. Fixed: no graphics
    deadline while sync holds.
  - R7: the DA1 test does not fail without the change except at its setup; kept as
    documentation of reply ordering, not counted as a must-fail test.
  - R8: missing tests (combined 400 ms case, resize and alternate-screen switch mid-transfer,
    the cadence). Added.
  - R9: an orphaned comment and the lost "crashes" rationale. Fixed.
  - R10: a held frame during a drag-resize repaints the old buffers at the new size, now on
    every replacing transfer rather than only inside `?2026` blocks: `204.C2`.

### 204.9 — Final review fixes

- **Done (2026-12-20).** The final whole-branch review's findings (listed under 204.8),
  with unit tests for the mixed `?2026` sequences; each new cooldown test fails with its
  production change reverted, except the two that pin unchanged no-cooldown behaviour.

### 204.10 — PR #679 review fixes

- **Done (2026-12-21).** Four CodeRabbit threads:
  - `draw_hold.rs:171`: a transfer is judged by the snapshot that first finds it in progress,
    not by when it was parsed. That is intended (no snapshot built inside the cooldown is
    held for a transfer, which is the cooldown's purpose; a `?2026` block begun in the
    cooldown still holds); the docs claimed "starts during the cooldown".
    Doc fixed in `draw_hold.rs` and the reference; unit test
    `a_transfer_first_seen_after_the_cooldown_is_held`.
  - `draw_hold.rs:199`: "at most 200 ms in every 250 ms" was wrong: the cooldown follows only
    runs that reached the limit. Docs now state the real guarantee (every run ends in a drawn
    snapshot within 200 ms, 400 ms with `?2026`; back-to-back runs that each end inside the
    limit get no cooldown). Unit test `a_run_that_ends_inside_the_limit_gets_no_cooldown`.
    Whether to change the policy is `204.C4`.
  - `graphics_transfer_hold.rs:426` and `pty.rs:7063`: the cadence test retried when real
    time ran long, and the still-held assertion depended on real time staying under 200 ms.
    Both now run on a test-controlled frame-hold clock (`set_frame_hold_clock`,
    `advance_frame_hold_clock`, compiled only for tests and `test-utils`; release builds
    call `Instant::now` as before). No test in either file reads real elapsed time against
    the 200 ms or 50 ms windows except the real-PTY timer test, which asserts only "drawn
    within 2 s of the marker". With the cooldown disabled or the hold removed, the rewritten
    tests fail.

### Ruling R204.2 (maintainer, 2026-12-21)

204.C4 is ruled (a): the hold policy stays as documented, with no follow-up task. The hold
is per pane: `DrawHold` is a field of `TerminalEmulator`, and every tab, split pane and
window gets its own emulator, consumer thread and snapshot `ArcSwap` from `spawn_pty_tab`.
A program sending back-to-back replacing transfers can therefore keep only its own pane on
an old frame, which it can already do with `?2026` or by not writing at all; other panes,
the chrome and input are unaffected. A cooldown after every run would bring back the
flicker this task fixes.

### Task 204 cleanup entries

**204.C1 — Four of the recording's transfers fail, leaving 72 drawn gap snapshots.**

- *Surface:* the 204.5 replay of the recording after 204.3 (`fa906f33`).
- *Impact:* 72 drawn snapshots still lack image 1 (5 visible vanish edges). Four transfers
  end with `EINVAL: zlib decompression failed`; the fifth edge is the program's own `a=d`
  on exit.
- *Cause:* the program writes one of its `?2026` text frames into the middle of an APC
  payload (two writers sharing the tty). freminal ends an APC at a bare ESC and dispatches
  the body so far (`ansi_components/apc.rs`, `apc_parser_inner`; deliberate, documented in
  `docs/vt/concepts/dcs-apc-limits.md` and `osc-parsing.md`), so the chunk is truncated and
  the image fails to decode. The image is then genuinely absent in protocol state, in any
  terminal.
- *Scope of fix:* none in freminal; the corrupt stream is the program's.
- *Verification:* the replay's remaining gaps all follow an `EINVAL` reply or the `a=d`.
- *Scheduling:* closed in this task as not a freminal defect (2026-12-20).

**204.C2 — A held frame during a window resize.**

- *Surface:* 204.8 adversarial review, R10.
- *Impact:* while a frame is held, the GUI repaints its previous render state at the new
  viewport size. This already happens inside `?2026` blocks; with this task it can also
  happen during any replacing transfer (each a few milliseconds). Its look during a
  drag-resize has not been seen.
- *Scope of fix:* none expected; if the stale frame looks wrong, the resize path would draw
  through the hold (a GUI-side damage decision, `freminal-damage-model`).
- *Verification:* drag-resize a freminal window while the recorded game runs; look for
  artefacts beyond what `?2026` programs already show.
- *Scheduling:* the maintainer runs the check before merge (ruling 2026-12-20) on a release
  binary of the final branch; it opens a window on the desktop, so an agent does not run it.

**204.C4 — Back-to-back runs that each end inside the limit get no cooldown.**

- *Surface:* PR #679 review (CodeRabbit, `draw_hold.rs:199`).
- *Impact:* a program that sends replacing transfers back to back, each completing inside
  200 ms with only a moment between them, gets one drawn snapshot between runs that the
  GUI may not load before the next held snapshot replaces it, so the screen can stay on an
  old frame for as long as the program keeps it up. A program can already do the same with
  back-to-back `?2026` blocks. The recorded game (24 ms between transfers) is drawn after
  every transfer.
- *Scope of fix:* a policy change beyond R204.1. A cooldown after every held run would
  stop holding the game's next transfer and bring back the flicker this task removes; a
  workable rule would need a bound measured across runs (for example, held time in a
  sliding window).
- *Verification:* a unit test pinning the chosen rule against a stream of sub-limit runs.
- *Scheduling:* closed 2026-12-21: ruled (a) by R204.2, no change.

**204.C3 — A benign back-to-back stream of replacing transfers is throttled.**

- *Surface:* 204.8 adversarial review, R1 (remainder after the cooldown fix).
- *Impact:* a program that re-sends the same image id back to back, faster than the PTY
  drains, so every snapshot is built mid-transfer, is held for 200 ms, drawn for 50 ms,
  and so on. Before this task such a stream was drawn every snapshot but flickered. The
  game in the recording leaves 24 ms between transfers and is not affected.
- *Scope of fix:* publish a drawn snapshot at the moment a held transfer completes, which
  means splitting the PTY consumer's drain batch at a completion (a completion counter from
  the handler and a split in `drain_pty_reads`), or delaying the old image's deletion to
  the final chunk (a protocol-timing change that needs a ruling).
- *Verification:* a bench or test with a continuous same-id stream drawing at every
  completion.
- *Scheduling:* accepted as is (maintainer, 2026-12-20): no follow-up task. The cadence is
  stated in the reference's "Frames during a chunked transfer".

## Task 205 — Text Sizing Review Follow-Ups (v0.13.3; complete 2026-12-21)

**Goal.** Fix the five CodeRabbit findings left open by the final review of PR #670 (Task 104).
Branch `task-205/text-sizing-followups` from `main` `61648282`.

**Ruling (maintainer, 2026-12-20).** A small PR that lands after Task 204's PR and before the
dependency PR. Scope is exactly these five findings; anything else found becomes a `205.CN`
entry.

**Recon (2026-12-20).** All five findings were checked against `main` `61648282` and hold:

- the `present` record reads `frame_counter` before `run_frame` increments it, the
  `FrameTimes` record after (`egui_integration.rs`);
- `merge_pass_damage` treats an empty `Partial` (documented as the full-present fallback in
  `decide_partial_present`) as an ordinary contribution (`frame_paint.rs`);
- `AtlasShortfall::after_build` returns `None` on settle and the left-out rows are dropped,
  so a later bounded build that draws them does not damage them (`widget.rs`,
  `atlas_shortfall.rs`);
- the GPU model picks `Paint` from `last_frame_cursor_damage`, production from
  `is_cursor_only`, and `merge_region_damage` widens `CursorOnly(Some)` to `Region`
  (`atlas_gpu_texture_tests.rs`, `widget.rs`);
- `turning_the_gutter_off_is_a_region_not_a_full_repaint` accepts `Unchanged` and
  `CursorOnly(None)` through `damage_rects` (`overlay_paint_damage_tests.rs`).

### 205.1 — One frame id for the present and frame-times records (CodeRabbit 4994376363)

- **Scope:** `freminal-windowing/src/egui_integration.rs`.
- **What:** the `freminal_windowing::present` debug record and the `FrameTimes` record of one
  `run_frame` carry the same `frame` value. The counter still increments once per frame.
- **Deliverable:** both records name the frame through one helper or binding; a unit test pins
  that the id the present record uses equals the counter after the increment.
- **Prohibitions:** no change to what the counter counts or to the flush cadence.
- **Stop:** `frame-profiling` clippy and tests green.
- **Done (2026-12-20, `2eed13d2`).** `FrameProfile::frame_id_in_progress` names the frame in the
  `present` record; `count_frame` increments and returns the same id for `FrameTimes`.

### 205.2 — An empty `Partial` pass merges as `Full` (CodeRabbit 4994376368)

- **Scope:** `freminal-windowing/src/frame_paint.rs` (`merge_pass_damage` and its tests).
- **What:** when the passes of one frame are merged, an empty `FrameDamage::Partial` from
  either pass, in either order, makes the merged damage `Full`. Non-empty partial merging and
  `None` handling are unchanged.
- **Deliverable:** the fix and tests for both pass orders (empty-then-rects, rects-then-empty,
  empty-then-empty, empty-then-`None`), failing before the fix.
- **Prohibitions:** no change to `decide_partial_present` or `DamageHistory`.
- **Stop:** `freminal-windowing` tests green.
- **Done (2026-12-20, `2eed13d2`).** An empty `Partial` on either side merges as `Full`; the
  five-order test failed before the fix (`empty then rects` came out `Partial`).

### 205.3 — Rows a settled atlas shortfall left out are presented when drawn (CodeRabbit 4994376389)

- **Scope:** `freminal/src/gui/terminal/widget.rs` (the shortfall block of the rebuild and the
  bounded-damage spans), `widget/atlas_shortfall.rs`, `widget/atlas_shortfall_rebuild_tests.rs`,
  a `changelog.d/` fragment.
- **What:** when a build settles with rows left out, those rows are remembered by a stable
  identity (logical row, not screen row), so folds and the scroll offset cannot misplace them.
  A later build that draws one of them adds its screen rows to that build's bounded damage. No
  `Full` fallback. A settled shortfall requests no frame: an idle screen does not rebuild.
- **Deliverable:** the fix; tests that fail before it: after a settle, freeing atlas capacity
  and changing an unrelated row damages the previously left-out rows, unshifted, under a fold
  and under a scroll offset; an idle settled pane requests no repaint.
- **Prohibitions:** no `Full` damage for this case; no change to the retry rule itself.
- **Stop:** `cargo xtask test` green.
- **Done (2026-12-20, `a799691e`, review fixes `788e3b09`).** `AtlasShortfall::Settled` keeps the
  left-out rows as `LeftOutRow::{Row(RowNumber), Fold(CommandBlockId)}`, translated through the
  reflow log; a later build damages the remembered rows it draws through a `revived_rows` span.
  Tests (unshifted, fold, fold placeholder, fold with history, scroll offset, fold with scroll
  offset, partial room) failed before the fix; an idle settled pane requests no frame. The
  reflow-log gap residual is 205.C1.

### 205.4 — The GPU model paints the way production does (CodeRabbit 4994376395)

- **Scope:** `freminal/src/gui/test_support.rs` (`ShowHarness`), `widget.rs` (exposing the
  rebuild branch to the harness only), `widget/atlas_gpu_texture_tests.rs`.
- **What:** `ShowHarness` exposes whether the last frame took the cursor-only rebuild branch;
  the GPU model picks `Paint` from it, keeping the final damage only for the present decision.
  A new workload has a cursor-only rebuild coincide with overlay damage (a gutter or duration
  label change).
- **Deliverable:** the harness field, the model change, the new workload.
- **Prohibitions:** if the workload exposes a stale foreground on the cursor-only path, stop and
  report before fixing.
- **Stop:** tests green, or a reported defect.
- **Done (2026-12-20, `f40a6790`, review fix `788e3b09`).** `#[cfg(test)]`
  `PaneRenderCache::last_frame_rebuild_branch` (`RebuildBranch`), read by
  `ShowHarness::rebuild_branch`; the model paints by it. The new workload (a block finishing
  while only the cursor moves) takes the cursor-only branch with `Region` damage and passes: no
  production defect. It fails against the old damage-based paint selection.

### 205.5 — The gutter-off test asserts its region (CodeRabbit 4994376397)

- **Scope:** `freminal/src/gui/terminal/widget/overlay_paint_damage_tests.rs`.
- **What:** `turning_the_gutter_off_is_a_region_not_a_full_repaint` asserts
  `PaneFrameDamage::Region` and that its rects cover every gutter strip painted before the
  change.
- **Deliverable:** the strengthened test, shown to fail against a deliberately broken gutter
  damage (the style-change merge skipped).
- **Prohibitions:** no production change.
- **Stop:** test green.
- **Done (2026-12-20, `f40a6790`).** Asserts `Region` and strip coverage; fails with the
  style-change merge skipped (`got Unchanged`), where the old assertion passed.

### 205.6 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `205.CN` entry.

- **Done (2026-12-20, fixes in `788e3b09`).** No blocking findings.
  - R1 (fragment described only this task's piece): rewritten to the change since v0.13.2.
  - R2 (revived rows rode in `text_override_rows`): own `revived_rows` span and unit test.
  - R3 (remembered rows forgotten on any reflow; doc claimed a reflow repaints the pane):
    rows now translated through the reflow log; a log gap still forgets them (205.C1,
    accepted).
  - R4 (test branch record not reset on skipped frames): reset beside `is_cursor_only`.
  - R5 (workload could not fail against the old model): `frame()` returns its `Paint`; the
    widened frame is asserted cursor-only.
  - R6 (no fold-placeholder or partial-room coverage): both added.
  - R7 (plan bookkeeping, Task 104 still "In progress"): done notes added; Task 104 marked
    Complete in `MASTER_PLAN.md`. The v0.13.3 roadmap row is Task 197's to edit.
  - R8 (205.1 test checks the helpers, not the call sites): no change; the reviewer confirmed
    nothing returns between the two records.

### 205.7 — Fuzz coverage (2026-12-21)

- **Decision: no fuzzing needed.** Every change is GUI-side (`freminal` widget and test
  harness, `freminal-windowing` frame profiling and pass merging). No fuzz target links
  `freminal` or `freminal-windowing`; `cargo xtask fuzz-audit 61648282` finds no changed file
  under the emulator, buffer or `buffer_states`. The inputs 205.3 reads (snapshot row numbers,
  `reflow_since`) come from the emulator, which `terminal_state` exercises.
- **Run:** `terminal_state` for 300 s on cores 14 and 15 after merging `main` `6bc87058`:
  65,190 runs, about 216 exec/s, `cov` 27,016, `ft` 120,056, no findings.

### 205.8 — PR #680 review: pixel coverage for revived rows (CodeRabbit 5005388575)

- **Finding:** the `revived_rows` damage span had no pixel-harness test; the
  `freminal-damage-model` checklist asks for one on any change to what is presented. Valid.
- **Done (2026-12-21).** `atlas_shortfall_pixel_harness_tests.rs`: a grid with one glyph per
  row is drawn with a 32 px atlas (rows 6-11 left out), the atlas is swapped for a
  production-size one, one unrelated row changes, and the frame is presented through the real
  `build_bounded_damage`, one scissor per rect, on top of the first frame. The presented pixels
  equal a fresh render; a negative control without the revived rows differs. With the
  revived-row union removed from `build_bounded_damage` the positive test fails (8,736 pixels
  differ). Test support: `HeadlessRenderer::set_atlas` and `left_out_rows`,
  `GlyphPattern::OnePerRow`, and `capture_atlas_swap_damage_step`.

### 205.9 — PR #680 review: `codecov/patch` (13 lines)

- **Findings (2026-12-21).**
  - `freminal-windowing` (12 lines): `cargo xtask coverage` runs `cargo llvm-cov nextest
    --all-features` without `--workspace`, so it covers only the default members, and
    `freminal-windowing` is not one. Its own unit tests never run under coverage (Codecov shows
    the whole crate near 0%, `modifier_tracker` 1.9%). Nine of the lines are exercised by plain
    unit tests that `cargo xtask test` (`--workspace`) runs: the two `merge_pass_damage` lines and
    the two frame-profiling helpers in `egui_integration.rs`. A local `llvm-cov` with
    `-p freminal-windowing` covers them. The other three (the call sites in `run_frame`) need a
    winit window and GL surface; no harness creates one (`gl-offscreen` drives `paint_frame`, not
    `run_frame`).
  - `atlas_shortfall.rs` (1 line): the body of a "must never be called" closure in
    `the_rows_are_named_only_when_the_state_settles`.
- **Done (2026-12-21).** The test now counts calls to one closure: zero on every transition
  that does not settle, exactly one on the settle, and the settled state carries the rows. The
  line is covered (local `llvm-cov`). The coverage scope is 205.C2.

### Task 205 cleanup entries

- **205.C1 — Remembered left-out rows are lost across a reflow-log gap.** Surface: 205.6
  review (R3), against `788e3b09`. Impact: if the reflow log no longer reaches back to the
  build that settled (a reset invalidated it, or a frame followed reflows on a snapshot that
  was not rendered and the log was pruned) and the dimensions are unchanged, a row the
  settled build left out and a later build draws is presented only when its row next
  changes. That was the behaviour for every settled row before this task, so nothing
  regresses. Scope of fix: the gap arm of `AtlasShortfall::left_out`. Approach: either accept
  it, or damage the pane's own rect on the one build after a gap that has remembered rows (a
  pane-wide region, which the task's stop rule reserves for the maintainer). Verification: a
  harness test that prunes the log past the settled build. Scheduling: decided at the
  orchestrator's review of this task's PR, before merge; a fix lands as a follow-up commit on
  this branch.
- **Accepted (maintainer, 2026-12-20).** Kept as is: after a reflow-log gap the remembered rows
  are forgotten, as before this task, with no whole-pane fallback. No code change.
- **205.C2 — Coverage leaves out the non-default workspace members.** Surface: 205.9, from
  `codecov/patch` on PR #680. Impact: `freminal-windowing`, `portable-pty` and `filedescriptor`
  tests never contribute coverage, so every change to them reports as uncovered, and patch
  coverage fails on lines their unit tests do exercise. Scope of fix: `coverage()` in
  `xtask/src/main.rs` (add `--workspace --exclude xtask`, or `LINT_PACKAGE_SCOPE`, as
  `test_libs` uses), and the coverage job's duration. GL tests skip without a display, so the
  job needs no new environment. Covering `gl-offscreen` too would mean running the job in the
  `gl-pixel` Nix shell under `xvfb-run`, while today it uses a rustup nightly. `run_frame`
  stays uncovered either way, because nothing creates a real window. Verification: a coverage
  run whose report lists `freminal-windowing/src/modifier_tracker.rs` above 90%. Scheduling:
  the orchestrator, at this PR's review; the maintainer ruled that CI does not change in this
  PR.
- **Done (dependency refresh before the 0.13.3 release).** `cargo xtask coverage` now runs over
  `LINT_PACKAGE_SCOPE` (`--workspace`), like `test_libs`, so `xtask` is covered too. A local run
  lists `freminal-windowing/src/modifier_tracker.rs` at 97.9% (730 of 746 lines), plus
  `portable-pty/src/cmdbuilder.rs` at 80.8% and `filedescriptor/src/lib.rs` at 82.0%. The
  coverage job itself is unchanged; it runs `cargo xtask coverage`, so it picks up the new scope
  without a workflow edit. The job's duration was not measured: it runs more packages now, so it
  takes longer by roughly the time of those packages' tests.

## Task 206 — Spawn Error Details (v0.13.3; complete 2026-12-21)

**Goal.** When freminal cannot start a shell or a command, the fatal panel, the toasts and the
log say which program and why. Branch `task-206/spawn-error-details`, one PR against `main`.

**Origin.** Cleanup entry 198.C3, found on the Task 198 branch while tracing 198.8. Task 198
makes `portable-pty` mark inherited descriptors close-on-exec, so an exec failure reaches the
caller. When it does, the user sees "The shell could not be started: failed to initialize
PTY": no program, no OS error, and "shell" even for a `-e` command.

**Ruling (maintainer, 2026-12-20).** Its own task and PR in v0.13.3, landing after Task 205's
PR. Task 198's PR lands before this one; no Task 198 code is vendored or copied here.

**Findings (recon 2026-12-20, against `main` `61648282`).**

- `InterfaceError::PtyInit` (`freminal-terminal-emulator/src/error.rs:59-61`) displays
  "failed to initialize PTY" and returns `PtyInitError` from `source()`. The GUI callers
  format the `anyhow` error with `{e}`, which prints only that outer message:
  `app_impl.rs:1323-1326` (new window), `app_impl.rs:5498-5504` (first window),
  `tab_spawning.rs:146-151` (tab), `:257-262` (split), `:423-428` (layout pane).
- `spawn_command` failures become `PtyInitError::Spawn(e.to_string())`
  (`io/pty.rs:1013-1016`), which loses the program and `anyhow` context.
- On Unix, `portable-pty`'s `search_path` already rejects a program that does not exist,
  is a directory or is not executable before forking, so that path reaches the caller on
  `main` today. Its PATH-search message lists every PATH entry, which is environment
  content and must not reach the UI or the log. The exec-failure path (a script whose
  interpreter is missing) reaches the caller only with Task 198.
- Layout panes always start a shell (the leaf's `shell`, else the configured one); the
  leaf's `command` is typed into it afterwards. The startup pane runs the `-e` or
  positional command when there is one.
- The layout catch-all panel "Failed to start session" (`app_impl.rs:5744-5764`) carries no
  error detail.
- `docs/` does not describe startup errors, so no user-docs change.

**Design.**

- **Error formatting convention.** An error either prints its source or returns it from
  `source()`, never both, so chain formatters do not print it twice.
  `InterfaceError::PtyInit` keeps its Display and its source. Every caller that shows or
  logs a spawn error formats the chain (`{e:#}`), or words the message from the typed
  failure below.
- **`SpawnFailure`** (new module `io/spawn_failure.rs`): the program's kind, its name and
  the reason. It prints all three and has no `source()`. `PtyInitError::StartProgram` wraps it
  transparently; `InterfaceError::spawn_failure()` finds it.
- **`SpawnedProgramKind { Shell, Command }`**: a named enum per
  `freminal-state-representation`. "Shell" is the configured shell: the pane's shell
  override, `--shell`, or the default shell. "Command" is an explicit program.
- **Program name**: `argv[0]` as given, or the shell `portable-pty` resolves for the default
  program. Never the environment.
- **Reason**, in order of precedence:
  1. an `io::Error` anywhere in the `portable-pty` error chain (the OS error);
  2. on Unix, a probe of the program path (does not exist, not found in PATH, is a
     directory, not executable) that never prints the PATH;
  3. otherwise the first line of the `portable-pty` message.
- **GUI**: one helper words the fatal panel title, the panel detail and the toast detail.
  It says "shell" or "command" from the typed failure, and "terminal" when the failure was
  not starting the program (opening the pty, say). The layout catch-all panel shows the
  last layout-pane spawn error.

### 206.1 — Typed spawn failure in the emulator

- **Scope:** `freminal-terminal-emulator/src/io/spawn_failure.rs` (new),
  `freminal-terminal-emulator/src/io/mod.rs` (module and re-exports),
  `freminal-terminal-emulator/src/io/pty.rs` (`PtyInitError::StartProgram`; the
  `spawn_command` error site in `run_terminal`), `freminal-terminal-emulator/src/error.rs`
  (`InterfaceError::spawn_failure`), tests in those files.
- **What:** `SpawnedProgramKind`, `SpawnFailureReason`, `SpawnFailure` as in the design.
  The `spawn_command` failure builds a `SpawnFailure` and does not use `PtyInitError::Spawn`.
  Other `PtyInitError::Spawn` sites (opening the pty, threads, reader clone) are unchanged.
- **Deliverable:** the types, the error site, and unit tests: Display for a shell, a `-e`
  command and a layout-pane shell names the program and the reason; an `io::Error` in the
  chain is the reason and keeps its OS text; the Unix probe reports not-found, not-in-PATH,
  directory and not-executable without printing PATH; an end-to-end `run_terminal` with a
  nonexistent program returns `StartProgram` naming it with a not-found reason.
- **Prohibitions:** no change inside `portable-pty`; no environment contents in any message;
  no `anyhow` dependency in the library crate.
- **Stop condition:** suite and clippy green.
- **Done (2026-12-20).** `io/spawn_failure.rs`; `PtyInitError::StartProgram`,
  `InterfaceError::spawn_failure`. The probe mirrors `portable-pty`'s Unix `search_path`:
  only an absolute path or one starting `./` or `../` is checked directly, and other
  relative names go through PATH. End-to-end tests: a bare nonexistent command gives
  `NotInPath`, an absolute one `NoSuchFile`.

### 206.2 — GUI wording, layout panel detail, logs

- **Scope:** a new `freminal/src/gui/spawn_error.rs`, `freminal/src/gui/mod.rs` (module, a
  last-spawn-error field), `freminal/src/gui/app_impl.rs` (first window, new window, layout
  catch-all), `freminal/src/gui/tab_spawning.rs` (tab, split, layout pane), tests, and a
  `changelog.d/` fragment (`kind = "fixed"`).
- **What:** every caller words its panel or toast through the helper and logs `{e:#}`. The
  first-window title is "Failed to start shell", "Failed to start command" or "Failed to start
  terminal" to match. A layout-pane spawn failure records its message; the "Failed to start
  session" panel shows it when there is one.
- **Deliverable:** the helper with unit tests (shell, command, layout pane, non-program
  failure, no doubled text); a `spawn_pane_from_leaf` test with a nonexistent shell whose
  recorded error names the program and a not-found reason; the fragment.
- **Prohibitions:** no environment contents; no wording that says "shell" for a command.
- **Stop condition:** suite, clippy, `changelog check` green.
- **Done (2026-12-20).** `gui/spawn_error.rs` (`describe_spawn_error`,
  `session_failure_detail`); `last_layout_spawn_error` field; fragment
  `changelog.d/spawn-error-names-program.toml`.

### 206.3 — Review and gates

- **Scope:** the whole branch diff.
- **What:** adversarial review against this section; every finding fixed or recorded here;
  gates: `cargo xtask test`, clippy, `machete`, `check-windows`, `check-macos`,
  `check-docs`, `changelog check`, `lint-markdown`.
- **Stop condition:** every finding dispositioned and gates green.
- **Done (2026-12-20).** The review found nothing blocking. All findings were fixed except
  R12, which is deliberate:
  - R1: the probe uses `access(X_OK)` / `access(F_OK)` as `search_path` does, not mode bits.
  - R2: tests use `freminal_common::test_temp::tempdir()`.
  - R3: the probe's home directory falls back to the password database.
  - R4: `StartProgram` documents that setup failures before exec land there, with the OS
    error as the reason.
  - R5: the emulator log at the spawn site is `debug!`; the GUI logs at error level.
  - R6: reasons read "does not exist", "is a directory", "is not executable".
  - R7: two test docs corrected.
  - R8: `report_startup_session_failure` extracted from the startup path and tested with a
    missing layout shell.
  - R9: field doc on `last_layout_spawn_error`.
  - R10: fragment area `ui`.
  - R11: the non-program fallback omits the internal "failed to initialize PTY" link.
  - R12 (v0.13.3 roadmap row lacks 206): not changed, because the orchestrator assigned the
    version-row ranges to another branch.

### 206.4 — End-to-end exec-failure test (added after merging `main` with Task 198)

- **Scope:** `freminal-terminal-emulator/src/io/pty.rs` tests (or `spawn_failure.rs`).
- **What:** a script whose `#!` interpreter does not exist, started as a command, yields
  `StartProgram` naming the script with the OS not-found error. On `main` without Task 198
  the exec failure does not reach the caller, so this test cannot pass before that merge.
- **Scheduling:** added once `main` with Task 198 is merged into this branch (or, if this
  PR merges first, as a follow-up commit on `main` right after Task 198). The orchestrator
  owns that merge.
- **Done (2026-12-21, after merging `main` `75a8f9a8`).** The premise holds: the vendored
  `portable-pty` returns the exec failure as an `io::Error` (`NotFound`), and 206.1's chain
  lookup makes it the `Os` reason. No vendored change. The test is
  `run_terminal_reports_an_exec_failure_with_the_os_error`. It asserts kind `Command`, the
  script path as the program, `Os` with `NotFound` and "os error" in the text. It fails with
  the `io::Error` lookup disabled (the reason becomes `Other`), and before Task 198 the spawn
  returned `Ok`.
- **Fuzzing (`freminal-fuzz-coverage`):** none needed for this task. The program, shell and
  layout come from the command line, the config or a layout file, never from terminal output,
  and no input stream can steer the spawn path or its error text.

### Task 206 cleanup entries

None yet.
