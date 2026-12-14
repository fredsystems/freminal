# PLAN_VERSION_130_2.md — v0.13.2 "New Protocols: Small & Medium"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.2 tasks only.

**Status:** In progress. Activation 1 (this document's first PR) is Tasks 160–169 and 171–173:
160–164 were activated and decomposed on 2026-12-10, 165 was added the same day, and
follow-ons 166–169 and 171–173 came out of the work. Activation 1 merged into `main` on
2026-12-13 via PR #622 (`49698003`), after the R12 manual pass and the PR review.
Activation 2 (Tasks 97, 170 and 174–179) was activated on 2026-12-13 and merged into `main`
on 2026-12-14 via PR #625 (`7b512164`); Task 177 followed in PR #627 (`a5373afd`). See
"Activation 2". Tasks 103 and 141–145 remain
enriched stubs, and so does Task 180 (tab groups, added 2026-12-13), which is not part of
Activation 2. Task 182 (the changelog) was activated on its own on 2026-12-14, on branch
`task-182/changelog`, and goes to `main` in its own PR; see "Task 182".

New kitty protocols of small and medium size: the misc-protocol extensions, unscroll,
DECCARA, colour control and the colour stack, kitty shell-integration compatibility, and
multiple cursors. Those tasks are enriched stubs, decomposed at activation. Tasks 160–164
(clipboard, PRIMARY, and three performance items carried over from Task 156) are decomposed
below, under "Activation 1".

## Tasks

| #   | Task                                  | Milestone | Scope | Status   | Depends on               |
| --- | ------------------------------------- | --------- | ----- | -------- | ------------------------ |
| 97  | Dynamic Tab Width & Overflow          | v0.13.2   | S     | Complete | v0.8.0 (71.1)            |
| 103 | Multiple Cursors                      | v0.13.2   | L     | Planned  | 127, 128, 131, 132, 141  |
| 141 | Misc Protocol Extensions              | v0.13.2   | M     | Planned  | 128, 131                 |
| 142 | Unscroll (`CSI Ps + T`)               | v0.13.2   | M     | Planned  | 128                      |
| 143 | DECCARA / DECSACE                     | v0.13.2   | M     | Planned  | 128, 140                 |
| 144 | Color Control (OSC 21) & Colour Stack | v0.13.2   | L     | Planned  | 128, 129, 130, 132       |
| 145 | Kitty Shell-Integration Compatibility | v0.13.2   | M     | Planned  | 129; maintainer decision |
| 160 | Freminal-Owned Clipboard              | v0.13.2   | L     | Complete | 156 (hybrid clipboard)   |
| 161 | PRIMARY Selection                     | v0.13.2   | M     | Complete | 160                      |
| 162 | Full-Redraw Shaping Cost              | v0.13.2   | M     | Complete | 156                      |
| 163 | Output-Flood CPU Against Peers        | v0.13.2   | M     | Complete | 156                      |
| 164 | System Fallback Coverage Index        | v0.13.2   | M     | Complete | None                     |
| 165 | Fuzzing Review: Time, Load, Coverage  | v0.13.2   | M     | Complete | None                     |
| 166 | Full Present After a Font Change      | v0.13.2   | S     | Complete | 164                      |
| 167 | Font-Change Stall: Chrome Font Reuse  | v0.13.2   | S     | Complete | 164                      |
| 168 | Cursor in Scrollback After Reflow     | v0.13.2   | S     | Complete | None                     |
| 169 | CI Action Pins: Exact Tag Comments    | v0.13.2   | S     | Complete | 160, 165                 |
| 170 | Stale Input-Reporting Modes (#617)    | v0.13.2   | M     | Complete | None                     |
| 171 | Superlinear ESC-Dense String Parsing  | v0.13.2   | S     | Complete | None                     |
| 172 | Nix Package Rebuilds on Every Commit  | v0.13.2   | S     | Complete | None                     |
| 173 | Cheap Debug Buffer Consistency Check  | v0.13.2   | S     | Complete | None                     |
| 174 | Flood Comparison: CPU per Line        | v0.13.2   | S     | Complete | 163                      |
| 175 | Reverse-Wraparound Parity with xterm  | v0.13.2   | S     | Complete | 168                      |
| 176 | Clipboard Review Follow-Ups           | v0.13.2   | M     | Complete | 160, 161                 |
| 177 | Reflow and Image Review Follow-Ups    | v0.13.2   | S     | Complete | 168                      |
| 178 | Settings Picker: Non-Mono Nerd Fonts  | v0.13.2   | S     | Complete | 161                      |
| 179 | Coverage From the Live Wayland Test   | v0.13.2   | S     | Complete | 160                      |
| 180 | Tab Groups and Tab Bar Revamp         | v0.13.2   | L     | Stub     | 97                       |
| 181 | Shell Prompt After Reset Terminal     | v0.13.2   | S     | Stub     | 170                      |
| 182 | Changelog: Fragments and History      | v0.13.2   | M     | Complete | None                     |
| 183 | Escape-Sequence Reference as Data     | v0.13.2   | L     | Complete | 182                      |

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

## Task 97 — Dynamic Tab Width & Overflow (v0.13.2; moved from v0.14.0)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

Today's tab bar uses fixed-width tabs; OSC-driven titles truncate while user-set names
render full-width (an inconsistency to fix), and there is no defined overflow behaviour.
Audit current behaviour, then implement dynamic per-tab width (bounded min ~12 / max ~32
cells), equal-share shrinking, and an overflow strategy (scroll-with-chevrons, dropdown,
or hybrid), with consistent truncation.

Scope: `freminal/src/gui/menu.rs` (tab bar rendering), `freminal/src/gui/window.rs` (tab
rect computation).

Open questions (decide at activation): min/max widths (cell vs pixel); overflow strategy;
tab pinning; whether OSC titles and custom names follow the same truncation rules (the
bug report notes OSC titles truncate where custom names of the same length don't — confirm
consistency first). Triaged from `bugs.txt` Idea 4 (2026-05-17).

**Moved here (maintainer decision, 2026-12-12)** from v0.14.0 because the truncation bug is a
daily irritant. It is not part of Activation 1 (R10): it is activated with the rest of
v0.13.2's second PR.

## Task 170 — Stale input-reporting modes after a program dies (v0.13.2; issue #617)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** When a program that turned on input-reporting modes dies without turning them off
(an `ssh` drop under a TUI, a `SIGKILL`ed or crashed TUI, a vanished `docker`/`kubectl`
session, a file `cat`ed that contains the sequences), the next reader of the PTY, usually
the shell, stops receiving mouse, focus, resize and kitty-keyboard reports as garbage at
its prompt. Scheduled on 2026-12-12 (maintainer decision) from issue #617, which holds the
full investigation (code reading at `c70db3dc`).

**Finding (#617, summarised).**

- These modes are reset only by RIS, partly by DECSTR (which, per VT510, must leave mouse
  tracking, focus reporting and bracketed paste alone), and, for a pane whose own child
  exited, by the held-pane gating in `encode_modes_for_pane` / `effective_mouse_tracking`.
- In the SSH case the dead process is remote or a grandchild, the pane's shell survives, and
  freminal does not track the PTY's foreground process group (`process_group_leader()`
  in the vendored `portable-pty` has no callers).
- The modes that produce visible garbage at a shell prompt: mouse tracking and encoding,
  focus reporting `?1004`, the kitty keyboard stacks (per screen), modifyOtherKeys, in-band
  resize `?2048`, application escape key `?7727`. Lesser: bracketed paste, DECCKM/keypad,
  DECBKM. Related visual-only stale state: a stuck alternate screen (and the wheel-to-arrow
  fallback on it), hidden cursor, margins, charsets, colour overrides.
- Late or unsolicited replies (OSC 99 activation reports, query replies racing the drop)
  are the same class, lower priority.

**Candidate fixes (from #617; not mutually exclusive).**

- **A.** Prompt-hook reset in freminal's own shell integration (bash, zsh, fish), before
  the line editor sets its own modes. Must not reset DECCKM at the prompt (zsh emits `smkx`
  after `precmd`); a stale alternate screen needs `ESC 7` before `?1049l` and must be
  skipped under tmux/screen. Bumps the shell-integration version marker
  (`freminal-shell-integration`).
- **B.** Emulator-side reset of the input-reporting set on a trusted OSC 133 `D`
  (`freminal=1;fid=` gate), which covers integration-enabled shells running older scripts
  and remote shells running freminal's integration.
- **C.** Track the foreground process group on the reader thread (`tcgetpgrp` per read
  burst) and reset when it returns to the shell's group. Unix only, approximate ordering,
  blind to remote crashes, and overrides a mode set deliberately by an external command.
- **D.** A bindable "Reset terminal" `KeyAction` (RIS), through the `BindingMap` ritual.
- **E.** Save and restore around `ssh` in SSH integration: belongs to Task 86 (v0.15.0),
  recorded here only.

Any of A–C reuses one mode set shared with the held-pane path, so the two cannot drift.

**Open questions (decide at activation).**

- Which of A–D to take (E stays with Task 86), and their order.
- The exact reset set: a new `ResetKind` row or a separate input-reporting reset set; the
  kitty stack on both screens or only the active one; whether bracketed paste,
  DECCKM/keypad and DECBKM are included.
- Whether a stale alternate screen is left (A only, with the `ESC 7` caveat) or not touched.
- Escape-sequence documentation (`freminal-escape-sequence-docs`) if behaviour changes, and
  the `freminal-reply-path` / `freminal-trust-boundary` implications of resetting on an
  in-band marker.

Not part of Activation 1 (R10): it is activated with the rest of v0.13.2's second PR.

---

## Task 174 — Flood comparison: CPU per line (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** Measure freminal against WezTerm and Ghostty under an output flood in CPU per unit
of work, not CPU per second. Added on 2026-12-12 from 163.7, which found that the
`throughput` comparison saturates every terminal, so task-clock ms/s measures occupancy and
cannot show an efficiency change or a real gap.

**Scope (decide details at activation).**

- The `throughput` workload records its own line count (for example a counter file
  written after each `seq 1 100000`), read at the start and end of the measured interval,
  so the runner reports lines per second and CPU per million lines for every terminal.
- Per-thread task clock for freminal (reader, consumer, GUI) and the consumer's average
  read size, to show which thread saturates.
- A paced flood workload at a fixed line rate below every terminal's ceiling, where ms/s is
  CPU per unit of work directly.
- A re-run of the four-terminal comparison (HEAD, v0.13.1, WezTerm, Ghostty) with these
  metrics, and a fresh look at the 163.6e candidates if the consumer is saturated.

Not part of Activation 1 (R10).

---

## Task 175 — Reverse-wraparound parity with xterm (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** Reverse-wraparound (modes 45 and 1045) and cursor-back behave as xterm's
`CursorBack` does. Added on 2026-12-12 (maintainer decision: defer) from 168.9's review;
both gaps predate this work and have no crash or data-loss path (168.9 already keeps the
cursor out of scrollback).

- **168.C14:** CUB (`CSI Ps D`) never reverse-wraps; xterm runs it through the same
  `CursorBack` as backspace, so it wraps when mode 45 or 1045 is set.
- **168.C15:** mode 45 alone differs from xterm in four ways: xterm needs DECAWM, wraps
  only into a soft-wrapped row above, only clears a pending wrap, and honours DECLRMM
  margins. The same gap lets 45 + 1045 with DECAWM off wrap where xterm would not.
- **From the PR #622 review:** the reverse wrap's right margin ignores a double-width
  (DECDWL/DECDHL) target row (`freminal-buffer/src/buffer/lines.rs`, `margin_right`). With
  DECLRMM off it should be that row's wrap column, not the full width.

Follow xterm's source (describe, don't copy), failing tests first, the escape-sequence
docs, and vttest goldens. Not part of Activation 1 (R10).

---

## Task 176 — Clipboard review follow-ups (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** Close the clipboard findings from the PR #622 review that were too large for a
review fix. Added on 2026-12-13 (maintainer ruling: schedule as tasks).

- **160.C24:** key the guest's owned copies by seat and selection kind, so a multi-seat
  read is never answered from another seat's copy.
- **160.C25:** a text-field paste (bound or middle-click) records egui's target widget and
  is dropped if focus or the target has changed by the time the asynchronous read
  completes, as pane pastes are bound to their pane (160.C13).
- **160.C26:** verify on GNOME and KDE that a silently rejected `set_selection` clears the
  guest's local copy (wlroots destroys the source, which sends `cancelled`); fix if not.

Failing tests first; `test-wayland` for anything the headless compositor can show. Not part
of Activation 1 (R10).

---

## Task 177 — Reflow and image review follow-ups (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** Close the buffer and view findings from the PR #622 review that predate Task 168
or extend past it. Added on 2026-12-13 (maintainer ruling: schedule as tasks).

- **168.C16:** the resize blank-row drop must see virtual-placement children (resolved
  through placeholder cells), so a row holding only such a child is never dropped as blank.
- **168.C17:** a view scrolled into history keeps its place across a reflow that drops
  rows: translate the GUI-owned scroll offset through the reflow, with the Task 159 anchor
  work as the model (`freminal-row-addressing`).

Failing tests first. Not part of Activation 1 (R10).

---

## Task 178 — Settings family picker omits non-Mono Nerd Fonts (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** The Settings font-family picker lists every family a user can usefully select as
the terminal font. Added on 2026-12-13 (maintainer ruling) from 161.C13.

- `enumerate_monospace_families` keeps only faces fontdb marks as monospaced. fontdb marks
  none of the bundled CaskaydiaCove Nerd Font faces that way (the non-Mono Nerd Font
  variants have wider icon glyphs), so families like `Caskaydia Cove Nerd Font`, which users
  set by name, are probably missing from the picker. Confirm in a running window first.
- Decide the rule at activation (for example: a family whose ASCII advances are uniform
  counts as monospace for the picker), with a test font database covering both kinds.

Failing tests first. Not part of Activation 1 (R10).

---

## Task 179 — Coverage from the live Wayland test (v0.13.2; second PR)

**Activated on 2026-12-13.** The rulings and subtasks are under "Activation 2" below; this
section keeps the original stub text.

**Goal.** Code that only the live headless-sway test can reach counts toward coverage.
Added on 2026-12-13 (maintainer ruling) from PR #622, whose advisory `codecov/patch` check
reported 80.2% because the Wayland guest (`freminal-clipboard/src/wayland/state.rs` and
`mod.rs`, `freminal-windowing/src/clipboard.rs` and `app_reads.rs`; about 720 lines) showed
as 0%: `cargo xtask test-wayland` uploads no coverage.

- Run the `wayland-test` job's live test under `cargo llvm-cov` (it already runs in the
  flake's `wayland-test` dev shell) and upload the report to Codecov with its own flag.
- Codecov merges flags per commit, so the unit-test and live-test reports combine.
- Check that the instrumented binary still passes the live test's timeouts.

Not part of Activation 1 (R10).

---

## Task 180 — Tab groups and tab bar visual revamp (stub, v0.13.2; not in Activation 2)

**Goal.** Chromium-style tab groups, and a complete visual revamp of the tab bar. Added on
2026-12-13 (maintainer request) while testing Task 97. It builds on Task 97's bounded
widths, overflow dropdown and browser-style drag (97.6), so it starts after Task 97 is
merged. It is assigned to v0.13.2 but is **not** part of Activation 2's integration
branch: it is activated in its own session, against the code as it then exists.

**Scope (maintainer request).**

- **Tab groups, as in Chromium and Brave.** Create a group from a tab; add tabs to and
  remove tabs from a group (context menu and drag); a named, coloured group chip in the
  strip ahead of its tabs; collapse and expand a group (as Chromium does; confirm at
  activation); groups move as a unit when dragged.
- **Group colours, probably anchored to the terminal theme.** The likely source is the
  theme's palette (`ThemePalette` in `freminal-common/src/themes.rs`), so groups follow a
  theme change; the exact mapping is decided at activation.
- **Tab groups in saved layouts.** Groups, their names, colours, membership and collapsed
  state are saved and restored (`Documents/LAYOUT_FORMAT.md`, "Tab Properties"; today a tab
  has `title`, `custom_name`, `active` and `panes`). Layouts written before groups existed
  must still load unchanged.
- **Visual revamp of the tab bar.** At least for a "modern" look, Chromium or Brave's
  floating pill tabs, and a slightly shorter tab bar: today there is a lot of empty space
  above and below the tab text. The chrome styling rules in `DESIGN_DECISIONS.md` ("UI
  Chrome Styling and Bundled Assets") apply.

**Seams known now.**

- The tab bar is `show_tab_bar` / `show_single_tab` in `freminal/src/gui/menu.rs`, with
  Task 97's pure layout in `freminal/src/gui/tab_strip_layout.rs`; tab state is `Tab` in
  `freminal/src/gui/tabs.rs`.
- `ChromeDamage`'s `TabBarSample` samples tab ids, titles and badges; groups, colours and
  collapsed state must be sampled too, or changes will not repaint
  (`freminal-damage-model`).
- Saved layouts round-trip through the layout module and its fuzz target (`layout_toml`,
  with the deterministic key order from 165.6); the new fields need both.
- A theme or style option that changes appearance needs a `VisualPreview` field
  (`freminal-pending-visual-preview`) and the config wiring checklist
  (`freminal-config-options`).

**Open questions (decide at activation).**

- Is "modern" a selectable style next to the current look (a config option), or does it
  replace the current look?
- How group colours map to the theme: fixed palette slots (for example the ANSI colours),
  derived tints of the background, or a per-theme list; and whether users can pick a
  custom colour.
- Collapse behaviour, and how a collapsed group interacts with Task 97's overflow dropdown.
- Whether groups are per window only, and what happens when a grouped tab moves to another
  window (if tab moving between windows exists by then).
- Keyboard bindings for group actions (`BindingMap` ritual).
- The new tab bar height and pill geometry, in chrome points (R97.1).

---

## Task 181 — Shell prompt after Reset Terminal (stub, v0.13.2; not in Activation 2)

**Goal.** After "Reset Terminal" (Task 170.4), the shell redraws its prompt at once. Added on
2026-12-13 (maintainer request) from the manual check of Task 170: today the action is a
plain RIS, so the screen is cleared with the cursor at the top left and the shell does not
know; the prompt only reappears after the next command finishes. WezTerm's
`ResetTerminal` behaves the same way.

**Scope (decide details at activation).**

- Research how kitty and Ghostty bring the prompt back after their reset actions (for
  example a window-size notification to the child after the reset, or a shell-integration
  hook), describing behaviour only (clean room).
- Choose the mechanism; it must not inject input the user did not type, and must keep the
  reset itself a plain RIS in stream order.
- Tests for whatever the PTY or shell-integration side does, and the docs.

---

## Task 182 — Changelog: fragments and a retroactive history (v0.13.2)

**Goal.** freminal has a changelog: one entry per user-visible change, grouped by released
version, kept in sync by the same PRs that change the code, and used as the release notes.
The 20 stable releases to date (v0.1.0–v0.13.1) get a retroactive history in the same
format. Added on 2026-12-14 (maintainer request) from the website discussion: the website
(Task 19, `PLAN_19_UPDATE_SERVICE_AND_WEBSITE.md`) shows the changelog, so this task comes
first. Activated the same day, on its own, against `main` at `1716eb70`.

**Why the release notes are not enough today.** Every GitHub release uses GitHub's generated
"What's Changed" list. It is mostly Renovate, flake and CI PRs, and the feature PRs are named
after plan tasks. With 4,077 commits and about 520 merged PRs, many of them fixing work that
never shipped in a tag, the commit history is not a changelog and cannot be turned into one
mechanically.

### Rulings (maintainer, 2026-12-13 and 2026-12-14)

- **R182.1 — One structured source, the same for past and future.** Unreleased changes are
  fragments, `changelog.d/<slug>.toml`, one per change, so parallel worktrees never conflict
  on a shared file. At release time the fragments are folded into one file per version,
  `changelog/vX.Y.Z.toml`, and deleted. The retroactive history is written directly as
  per-version files in that format; it does not create fragments for released versions.
- **R182.2 — Versions are the real tags.** The history covers the 20 stable GitHub releases,
  not the plan versions. Nightlies are not versions. A version file's `roadmap` field records
  the plan versions it delivered where they differ: v0.11.0 and v0.11.1 were never tagged,
  and v0.11.2 delivered both.
- **R182.3 — The filter is the user's view between two tags.** An entry describes a
  difference a user of the previous tag would notice in this one. Included: features,
  behaviour changes, fixes to behaviour that shipped in an earlier tag, performance a user can
  notice (with the measured figure when the PR has one), security fixes (with their
  advisories), removals, and breaking changes with what to do about them. Excluded: dependency,
  flake, CI and tooling changes; plan, skill and internal-document changes; refactors with no
  observable effect; and anything that fixes work that never shipped in a tag (it is part of
  the feature's own entry, not a separate fix).
- **R182.4 — No internal references in published text.** No task or subtask numbers, no plan
  document names. PR, issue and advisory links are allowed; they are public. The checker
  enforces the patterns it can (182.1).
- **R182.5 — `CHANGELOG.md` is generated and committed.** It sits at the repository root, is
  rendered from `changelog/` and `changelog.d/`, and the checker fails when the committed file
  differs from a fresh render.
- **R182.6 — The changelog is the release notes.** A tagged release's GitHub body is that
  version's section; a nightly's body is the Unreleased section. GitHub's generated notes are
  turned off.
- **R182.7 — PRs that change the product carry a fragment.** A PR that changes a product path
  (182.4) adds at least one fragment, or carries the `no-changelog` label. The check is a job
  inside the required `CI Success` check. It reads the PR's labels from the API when it runs,
  so after adding the label the failed job is re-run; label events do not re-run the whole CI.
- **R182.8 — Tooling lives in `xtask`.** No git-cliff, changie or towncrier: those work from
  commit messages, which are exactly the noise this task filters out, or add a tool to the
  dev shell for something a few hundred lines of Rust does.
- **R182.9 — Outward-facing steps need the maintainer's go-ahead at the time.** Deleting
  remote branches and tags (182.9), creating the GitHub label (182.4) and rewriting the bodies
  of published releases (182.13).
- **R182.10 — The escape-sequence "Last updated" log stays for now.** The 570-line log at the
  top of `ESCAPE_SEQUENCE_COVERAGE.md` is changelog history in the wrong place, but it moves
  out when that file becomes generated from structured data (Task 19, phase B). Until then
  `freminal-escape-sequence-docs` keeps its procedure and gains one step: an
  escape-sequence change also adds a fragment (182.6d).
- **R182.11 — Procedures are skills (maintainer, 2026-12-14).** How and when to write an
  entry is the `freminal-changelog` skill; cutting a beta or a release is the
  `freminal-release` skill, which today exists only as habit. Existing checklists that end in
  a user-visible change point at the changelog skill rather than restating it. Skills for the
  website's data and docs are scoped in Task 19 (`PLAN_19_UPDATE_SERVICE_AND_WEBSITE.md`,
  "Skills").

### Data format

Every file is TOML. Unknown keys are errors. Lists default to empty.

**An entry** (a fragment file is one entry at the top level; a version file holds them as
`[[entry]]` tables):

| Key          | Type             | Required | Meaning                                                    |
| ------------ | ---------------- | -------- | ---------------------------------------------------------- |
| `kind`       | string (enum)    | yes      | One of the kinds below                                     |
| `area`       | string (enum)    | yes      | One of the areas below                                     |
| `summary`    | string           | yes      | One line, a sentence ending in `.`, at most 160 characters |
| `details`    | string           | no       | Markdown, shown under the summary                          |
| `migration`  | string           | no       | Markdown. Present only on a breaking change: what to do    |
| `platforms`  | list of strings  | no       | `linux`, `macos`, `windows`. Empty means every platform    |
| `prs`        | list of integers | no       | PR numbers in `fredsystems/freminal`                       |
| `issues`     | list of integers | no       | Issue numbers                                              |
| `advisories` | list of strings  | no       | GHSA ids                                                   |

**Kinds**, in the order they render: `added`, `changed`, `performance`, `fixed`,
`security`, `deprecated`, `removed`.

**Areas** (slug: display name): `terminal`: Terminal emulation, `graphics`: Graphics,
`keyboard`: Keyboard, `mouse`: Mouse, `clipboard`: Clipboard, `selection`: Selection,
`search`: Search, `scrollback`: Scrollback, `rendering`: Rendering, `fonts`: Fonts,
`themes`: Themes, `ui`: Interface, `tabs-and-panes`: Tabs and panes, `windows`: Window management,
`layouts`: Layouts, `recording`: Recording, `shell-integration`: Shell integration,
`notifications`: Notifications, `config`: Configuration, `cli`: Command line,
`packaging`: Packaging. Adding an area is a deliberate change to the enum, not an escape
hatch.

**A version file** `changelog/vX.Y.Z.toml`:

| Key          | Type            | Required | Meaning                                                      |
| ------------ | --------------- | -------- | ------------------------------------------------------------ |
| `version`    | string          | yes      | SemVer without the `v`; must match the file name             |
| `date`       | string          | yes      | `YYYY-MM-DD`, the GitHub release's publication date (UTC)    |
| `roadmap`    | list of strings | no       | Plan versions delivered, when they differ from `version`     |
| `highlights` | string          | yes      | Markdown, two to four sentences on what the release is about |
| `entry`      | array of tables | yes      | At least one entry                                           |

Example fragment, `changelog.d/reverse-wrap-xterm.toml`:

```toml
kind = "fixed"
area = "terminal"
summary = "Backspace at the left margin with reverse wraparound now matches xterm."
details = """
With `?45` set, a backspace in column 1 moves to the last column of the row above, as xterm
does, and never into scrollback.
"""
prs = [625]
```

### Rendered layout

`CHANGELOG.md`, newest first:

```markdown
# Changelog

<!-- markdownlint-configure-file { "MD024": { "siblings_only": true } } -->

All notable changes to freminal, by release. This file is generated by
`cargo xtask changelog render` from `changelog/` and `changelog.d/`. Edit those, not this file.

## Unreleased

### Added

- **Graphics:** Summary text. ([#625](https://github.com/fredsystems/freminal/pull/625))

## 0.13.1 — 2026-12-10

Highlights paragraph.

### Breaking changes

- **Configuration:** Summary text.

  Migration text.

### Added

- **Keyboard:** Summary text. (macOS only) ([#604](https://github.com/fredsystems/freminal/pull/604))

  Details text.
```

- Section order: Breaking changes (every entry with `migration`, which also appears under
  its kind), then Added, Changed, Performance, Fixed, Security, Deprecated, Removed. Empty
  sections are omitted; the Unreleased section is omitted when there are no fragments.
- Within a section, entries keep file order (version files) or sorted file-name order
  (fragments).
- Platforms render as `(macOS only)` for one, `(Linux and Windows)` for two.
- Links: `pull/N`, `issues/N` and `security/advisories/GHSA-…` under
  `https://github.com/fredsystems/freminal/`.
- The `markdownlint-configure-file` comment is how repeated `### Added` headings pass MD024
  under the repo's stricter `.markdownlint-cli2.yaml`; it sits after the H1 so MD041 still
  sees the heading first.

### Recon

- `xtask` (`xtask/src/main.rs`, clap `Command` enum) has no serde, toml or regex dependency
  yet; all three are workspace dependencies (`serde` 1.0.230, `toml` 1.2.3, `regex` 1.13.2).
  xtask's tests run in `cargo xtask test` (`LINT_PACKAGE_SCOPE` includes it).
- The pre-commit configuration runs `cargo xtask precommit` (`rust_options.xtaskCheck = "pc"`
  in `flake.nix`), which today is `test()` and `machete()`. CI's `build-and-check` job runs
  the hooks, so a check added to `precommit()` runs locally and in CI.
- `deploy.yaml`'s `release` job (tags `v*`) and `nightly.yml`'s release step both use
  `softprops/action-gh-release` with `generate_release_notes: true`. Neither job installs a
  Rust toolchain today; the build jobs use `dtolnay/rust-toolchain` and `Swatinem/rust-cache`.
- `ci.yml`'s `CI Success` job aggregates `skip-if-clean`, `build-and-check`, `coverage`,
  `check`, `test`, `deny` and `fuzz-replay`, with a merge-queue fast path.
- Tags: `v0.1.0` (2026-03-17) to `v0.13.1` (2026-12-10), 20 stable releases. There is no
  `v0.11.0` or `v0.11.1`. `v0.11.2` is both a lightweight tag and a branch, so
  `git log v0.10.2..v0.11.2` warns and scripts must use `refs/tags/v0.11.2`. The branches
  `v0.11.0-kitty`, `v0.11.1` and `v0.11.2` are fully merged into `main`, and so is a stray tag
  named `push` (`5628d227`).
- `v0.1.0` has 1,164 commits of history behind it, back to 2024-06-23; its entry is a
  baseline, not a history of that period.
- Range sizes (merged PRs): v0.1.x 8, v0.2.0 26, v0.3.0 7, v0.4.x 10, v0.5.0 19, v0.6.0 9,
  v0.7.0 7, v0.8.0 2 (70 commits), v0.9.0 33, v0.10.x 16, v0.11.2 6 (128 commits), v0.12.0
  105, v0.13.0 37, v0.13.1 15, and 17 since v0.13.1.

### Branch and verification

- **Branch:** `task-182/changelog`, worktree `/home/fred/GitHub/freminal-182`, cut from `main`
  at `1716eb70`. It reaches `main` in its own PR; it is not part of an integration branch.
- **Verification (every tooling subtask),** from inside the worktree through its dev shell:

  ```text
  cargo xtask test
  cargo clippy --all-targets --all-features -- -D warnings
  cargo machete
  cargo xtask lint-markdown
  ```

  Workflow subtasks also run `actionlint` (through the pre-commit hooks). Drafting subtasks
  run `cargo xtask changelog check`.
- Standing prohibitions: touch only the files in scope; do not commit (the task lead
  commits); do not start the next subtask; a problem found outside scope is reported and
  becomes a `182.CN` entry. Source comments follow `freminal-source-comments`.

### Execution model

- **Tooling, in order:** 182.1 → 182.2 → 182.3 (one module, one editor), then 182.4 and
  182.5 (disjoint files; either order), then the skills (182.6a, then 182.6b → 182.6c, then
  182.6d and 182.6e), then the 182.7 review. 182.6b is read-only and can start at once.
- **History, in parallel with the tooling:** 182.8 can start at once. The drafting subtasks
  (182.10a–k) need only 182.1's checker, then run concurrently in the same worktree: each
  writes only its own version files, and none commits. 182.11 waits for all of them and
  for 182.2.
- 182.9 and 182.13 are outward-facing and wait for the maintainer's go-ahead (R182.9).
- 182.12 is the stop point before the PR: the maintainer reads the rendered history.

#### 182.1 — Schema and `cargo xtask changelog check`

- **Scope:** `xtask/Cargo.toml` (add `serde`, `toml`, `regex` from the workspace),
  `xtask/src/changelog/mod.rs`, `xtask/src/changelog/schema.rs`, `xtask/src/main.rs` (a
  `Changelog` subcommand with a `check` action).
- **What:** the types `Entry`, `Fragment` (an `Entry` read from `changelog.d/`),
  `ReleasedVersion` (a version file), and the enums `Kind`, `Area` and `Platform`, exactly
  as in "Data format", deserialised with `#[serde(deny_unknown_fields)]` and kebab-case enum
  values. `changelog check` loads every file in `changelog/` and `changelog.d/` (a missing
  directory is empty, not an error), validates, and prints every error with its file path
  before exiting non-zero. Rules:
  - File names: fragments match `^[a-z0-9][a-z0-9-]*\.toml$`; version files are
    `v<version>.toml` and the name matches `version`, which parses as SemVer.
  - `summary`: non-empty, one line, at most 160 characters, ends with `.`.
  - `date`: `YYYY-MM-DD` and a real calendar date (validated by hand; no date crate).
  - `highlights` non-empty; at least one entry; versions unique; sorting by version also
    sorts by date (non-decreasing).
  - `prs` and `issues` are positive; `advisories` match
    `^GHSA(-[23456789cfghjmpqrvwx]{4}){3}$`.
  - Internal references (R182.4), checked in `summary`, `details`, `migration` and
    `highlights`: the patterns `\bTask\s+\d`, `\b[1-9]\d{1,2}\.C?\d+[a-z]?\b` (subtask and
    cleanup numbers such as `148.4` or `126.C1`), `PLAN_` and `MASTER_PLAN`, as named
    constants in `schema.rs`.
- **Deliverable:** the command, and unit tests for each rule from inline TOML (one passing
  and one failing case per rule), plus a test that the repository's own directories pass.
- **Prohibitions:** no rendering (182.2), no release folding (182.3), no gate wiring (182.4).

**Done (2026-12-14).** `xtask/src/changelog/{mod,schema}.rs`, 52 tests. Review fix: the
subtask-number pattern also matched the `13.2` inside a version such as `0.13.2`, so a match
preceded by a digit or `.`, or followed by `.` and a digit, is treated as part of a version.
`Area::display_name` and `Platform::display_name` are `#[cfg(test)]` until 182.2 renders
them; 182.2 removes the gate. A file in either directory that is not a valid changelog file
(a `.gitkeep`, a README) is an error, so neither directory carries placeholder files.

#### 182.2 — Render `CHANGELOG.md`; `changelog render` and `changelog notes`

- **Scope:** `xtask/src/changelog/render.rs`, `xtask/src/changelog/mod.rs`,
  `xtask/src/main.rs`, `CHANGELOG.md` (new, generated), test fixtures under
  `xtask/src/changelog/fixtures/`.
- **What:** a pure `render_changelog(&[ReleasedVersion], &[Fragment]) -> String` producing
  exactly the "Rendered layout". `changelog render` writes `CHANGELOG.md`; `changelog check`
  also fails when the committed file differs from a fresh render, naming
  `cargo xtask changelog render` as the fix. `changelog notes <version|unreleased>` prints one
  section's body (no `##` heading) to stdout, for the release workflows, and fails when the
  version has no file.
- **Deliverable:** golden tests against the fixtures (a version with every section, a
  breaking entry, each platform form, an empty Unreleased); the rendered `CHANGELOG.md` for
  the empty repository state passes `cargo xtask lint-markdown`.
- **Prohibitions:** no change to the schema or rules from 182.1 without the lead.

**Done (2026-12-14).** `xtask/src/changelog/render.rs`; the whole file is assembled from the
same per-section functions `notes` prints. Links sit in one parenthesis per entry, PRs then
issues then advisories, separated by commas. Under "Breaking changes" an entry shows its
migration only; its details stay under its kind. `render` and `notes` need the files to parse
but do not apply the validation rules, so `release` can re-render with empty highlights.
`roadmap` is not rendered. The notes goldens are `.txt`, since a body without an H1 fails
MD041.

#### 182.3 — `changelog release`: fold fragments into a version

- **Scope:** `xtask/src/changelog/release.rs`, `xtask/src/changelog/mod.rs`,
  `xtask/src/main.rs`.
- **What:** `cargo xtask changelog release <version> --date <YYYY-MM-DD> [--roadmap <v>]…`
  writes `changelog/v<version>.toml` with the fragments as `[[entry]]` tables (kind order,
  then file-name order), `highlights = ""`, deletes the fragments and re-renders
  `CHANGELOG.md`. It refuses when the version file exists, when there are no fragments, or
  when the version is not greater than every released version. The empty `highlights` makes
  `check` fail on purpose until a person writes them. The file is emitted by a small
  hand-written TOML writer so multi-line strings stay readable (`'''` literal strings, or
  `"""` with escapes when the text contains `'''`), not by the `toml` serializer.
- **Deliverable:** tests in a temporary directory: the happy path, each refusal, and a
  round trip (write, parse, compare) with text containing quotes, backslashes and `'''`.

**Done (2026-12-14).** `xtask/src/changelog/release.rs`, 24 tests; `slug()` on `Kind`,
`Area` and `Platform`. All refusal reasons are reported together and leave the tree
untouched. The version file is written with `create_new`, read back and compared before any
fragment is deleted. Single-line text is written as a basic string; only text with a newline
uses `'''` (or `"""` with escapes). A date earlier than the previous release is not refused
here; `check` reports it.

#### 182.4 — Gates: pre-commit and the PR fragment check

- **Scope:** `xtask/src/main.rs` (`precommit()` calls the changelog check),
  `xtask/src/changelog/require.rs`, `xtask/src/changelog/mod.rs`,
  `.github/workflows/ci.yml`.
- **What:**
  - `precommit()` runs `changelog check` first (it is fast).
  - `cargo xtask changelog require-fragment --base <rev>` lists
    `git diff --name-status --no-renames <rev>...HEAD` and fails when a product path changed
    and no file under `changelog.d/` was added. Product paths are a named constant:
    `freminal/src/`, `freminal-buffer/src/`, `freminal-clipboard/src/`,
    `freminal-common/src/`, `freminal-notify/src/`, `freminal-terminal-emulator/src/`,
    `freminal-windowing/src/`, `portable-pty/src/`, `res/`, `shell-integration/`,
    `config_example.toml`, `nix/home-manager-module.nix`, `nix/nixos-module.nix`. The
    decision is a pure function over the `(status, path)` list.
  - A `changelog` job in `ci.yml`, `if: github.event_name == 'pull_request'`: checkout with
    `fetch-depth: 0`; read the labels with `gh pr view` (PR number passed through `env:`) and
    pass when `no-changelog` is present; otherwise install the toolchain as the `test` job
    does and run `require-fragment --base` with the PR's base SHA. The job joins `CI Success`'s
    `needs`, and `CI Success` accepts `success` or `skipped` for it (merge-group runs skip it).
  - Create the `no-changelog` label (`gh label create`), after the maintainer's go-ahead.
- **Deliverable:** unit tests for the decision function (product change with and without a
  fragment, non-product change, a fragment that was only modified or deleted, renames);
  `actionlint` clean.

**Done (2026-12-14), except the label.** `xtask/src/changelog/require.rs`, 22 tests;
`precommit()` runs the changelog check first. The CI job reads the labels with `gh pr view`
(a failing call fails the step, so it never skips by accident), runs
`require-fragment --base` on the PR's base SHA, and is in `CI Success`'s `needs`, which
accepts `success` or `skipped` for it. The git call uses `-c core.quotepath=off` so non-ASCII
paths still match; an unknown status or malformed line is an error. The `no-changelog` label
is not created yet (R182.9). Pre-existing problem found: 182.C1. The label was created on
2026-12-14 with the maintainer's go-ahead.

#### 182.5 — Release workflows use the changelog

- **Scope:** `.github/workflows/deploy.yaml`, `.github/workflows/nightly.yml`.
- **What:** `deploy.yaml`'s `release` job installs the toolchain (the pins the build jobs
  use), runs `cargo xtask changelog notes "${GITHUB_REF_NAME#v}" > release-notes.md` (a tag
  with no version file fails the release, on purpose), and passes `body_path:
  release-notes.md` with `generate_release_notes` removed. `nightly.yml` keeps its two
  existing lines and appends a "Changes since the last release" heading and the output of
  `changelog notes unreleased`, also without generated notes.
- **Deliverable:** `actionlint` clean; both commands run locally against the real data with
  their output inspected. A real tag or nightly run is not part of this subtask.

**Done (2026-12-14).** Both release jobs install the toolchain as their build jobs do and
pass `body_path: release-notes.md`; generated notes are off. The nightly body keeps its two
lines and adds "Changes since the last release", falling back to "No user-visible changes
recorded since the last release." when there are no fragments. Local runs: a tag with no
version file fails the step; the nightly fallback renders. Review fix: xtask's logs went to
stdout, where a log line from `notes` would land in the release body; they now go to stderr.

#### 182.6a — Skill: `freminal-changelog` (when and how to write an entry)

- **Scope:** `.opencode/skills/freminal-changelog/SKILL.md` (new).
- **What:** the skill an agent loads before finishing any change a user could notice. Its
  description fires on: a change to a product path (182.4's list), writing or reviewing a
  fragment, the PR fragment check failing, and deciding whether a change needs an entry at
  all. It carries:
  - **When:** the R182.3 filter as a decision list, with worked examples: a fix to behaviour
    that shipped in a tag (entry), a fix to a feature not yet in any tag (no entry; amend that
    feature's fragment instead), a refactor or test-only change (no entry, `no-changelog`
    label), a dependency bump that changes behaviour (entry) or does not (no entry).
  - **How:** the file location and naming, every field with the choice rules (which `kind`,
    which `area`, when `platforms`, when `migration`), how to write a `summary` (one sentence,
    what the user sees, not what the code does) and when `details` are worth adding, one
    fragment per change rather than per commit, and editing an existing unreleased fragment
    when follow-up work changes what it describes.
  - **Rules:** no internal references (R182.4), `cargo xtask changelog check` before
    committing, never edit `CHANGELOG.md` by hand, never edit a released version file except to
    correct an error.
- **Deliverable:** `cargo xtask lint-markdown` and the pre-commit hooks clean; every example
  fragment in the skill passes `changelog check` (paste each into `changelog.d/`, check,
  remove).

**Done (2026-12-14).** Review fixes: plan ruling and subtask numbers removed (they go stale
when the plan retires), "when in doubt" now says ask first, and two invented examples (with
made-up PR numbers) replaced by real entries (PRIMARY selection, the Ctrl+V change).

#### 182.6b — Audit: how releases are cut today (read-only)

- **What:** reconstruct the current release flow from git history and the workflows: the
  `chore: bump version to X-beta.N` and `X` commits (`cargo xtask bump-version`), where and
  when tags are created and pushed, how `nightly.yml` derives its version and tag, what
  `deploy.yaml` publishes, and the release-time duties other skills already define
  (`freminal-plan-status-lifecycle` for version rows, `freminal-retire-plan` after a tag,
  `freminal-terminfo` for `bump-version` refreshing the terminfo tarball). Report the flow as
  observed, and every step that exists only as habit.
- **Deliverable:** a findings note in this section, the brief for 182.6c. Any question the
  audit cannot answer from history goes to the maintainer before 182.6c starts.

**Done (2026-12-14).** Observed flow, from the v0.12.0–v0.13.2-beta.2 history:

- **Beta bump.** `cargo xtask bump-version X.Y.Z-beta.N` rewrites the workspace version in
  `Cargo.toml`, every occurrence in `flake.nix`, the RPM version in `freminal/Cargo.toml`
  (`-` becomes `~`), and refreshes `fuzz/Cargo.lock`; `Cargo.lock` needs a manual
  `cargo check` (the command only reminds). The commit is `chore: bump version to …` on a
  task or integration branch, never straight on `main`. Betas are not tagged; only nightlies
  carry the beta version. There is no fixed cadence, and once (0.13.0-beta.3) the bump rode
  along in a dependency commit.
- **Stable release.** Plan docs marked complete; a dependency refresh (often so `cargo deny`
  passes); the stable bump commit; the PR merges to `main`; a lightweight tag `vX.Y.Z` on the
  merge commit on `main` that holds the final state (for v0.13.1 that was a later fix PR,
  #608, not the bump PR #604); the tag push runs `deploy.yaml` (about 15 minutes, 12 assets,
  generated notes); then the next version's beta bump, and plan retirement.
- **Nightly.** `nightly.yml` is `workflow_dispatch` only; the daily dispatch comes from the
  scheduler in the maintainer's `nixos` repo. It tags `nightly-YYYYMMDD[.N]` when `main` moved,
  derives `X.Y.Z-beta.N.nightly.DATE` or `X.Y.Z-nightly.DATE` from `Cargo.toml`, runs a CI
  gate, builds everything, and publishes a prerelease with generated notes.
- **Duties owned elsewhere.** Status at merge (`freminal-plan-status-lifecycle`), retirement
  after the tag (`freminal-retire-plan`), terminfo regeneration only when the entry changes
  (`freminal-terminfo`), `cargo xtask check-windows` before the PR
  (`freminal-windows-crosscheck`).
- **Habit only:** the order of those stable steps, the manual `Cargo.lock` refresh, which
  commit is tagged, lightweight tags, checking the Deploy run afterwards, the post-release
  beta bump, and `chore/deps-X.Y.Z` branches for the release PR.

**Maintainer rulings for 182.6c (2026-12-14).**

- **R182.12 — The tag goes on the final merge commit on `main`,** once everything for the
  release has landed; the bump may be in an earlier PR.
- **R182.13 — Release tags are annotated** (`git tag -a vX.Y.Z -m "freminal X.Y.Z"`).
- **R182.14 — An agent may create and push the tag only when the maintainer says so in that
  session;** otherwise it prepares everything and stops.
- **R182.15 — Betas are bumped on the maintainer's request** (typically when an integration
  branch merges), are never tagged, and reach users only through nightlies.
- **R182.16 — The stable release has its own PR,** on a `release/vX.Y.Z` branch from `main`:
  the changelog fold and highlights, a dependency refresh if needed, and the bump. It merges
  last; then the tag.
- **R182.17 — The procedure ends with the next version's beta bump** in a small PR right
  after the tag.

#### 182.6c — Skill: `freminal-release` (cutting betas and releases)

- **Scope:** `.opencode/skills/freminal-release/SKILL.md` (new).
- **What:** the ordered procedure for a beta bump and for a release, from 182.6b's findings
  with the new changelog steps in place: `cargo xtask bump-version`, `cargo xtask changelog
  release <version> --date … [--roadmap …]`, writing the highlights, the full verification,
  the version commit and its PR, the plan-status updates, the tag (irreversible and
  outward-facing: only on the maintainer's instruction), confirming the release run used the
  changelog section as its body, and then plan retirement. It points to the owning skill for
  each step rather than restating it.
- **Deliverable:** `cargo xtask lint-markdown` and the pre-commit hooks clean.

**Done (2026-12-14).** Review fixes: a "Deploy failed: no version file" recovery that could
not work (Deploy builds from the tag's tree) now stops and asks the maintainer to move the tag
or release the next patch; a plan ruling reference replaced by `autonomy-boundaries`.

#### 182.6d — Existing checklists point at the changelog

- **Scope:** `.opencode/skills/freminal-escape-sequence-docs/SKILL.md`,
  `.opencode/skills/freminal-config-options/SKILL.md`,
  `.opencode/skills/freminal-plan-status-lifecycle/SKILL.md`,
  `.opencode/skills/freminal-retire-plan/SKILL.md`.
- **What:** one step each, no restated rules. The escape-sequence and config-option
  checklists gain "add a changelog fragment (`freminal-changelog`)" (R182.10 keeps the
  escape-sequence "Last updated" log for now). The status-lifecycle and retire-plan skills
  point at `freminal-release` where they mention tagging a release.
- **Deliverable:** `cargo xtask lint-markdown` and the pre-commit hooks clean.

**Done (2026-12-14).** Step 7 in the escape-sequence checklist, step 7 in the config-option
checklist, and one pointer each in the status-lifecycle and retire-plan skills.

#### 182.6e — `agents.md` and README

- **Scope:** `agents.md`, `README.md`.
- **What:** `agents.md` gains rows for `freminal-changelog` and `freminal-release` in the
  skills table, a "Branch & Commit Workflow" bullet saying a user-visible change adds a
  fragment, and `cargo xtask changelog check` in the build and test command table. The
  README gains a one-line pointer to `CHANGELOG.md` near "Roadmap".
- **Deliverable:** `cargo xtask lint-markdown` and the pre-commit hooks clean.

**Done (2026-12-14).**

#### 182.7 — Tooling review

A `reviewer` pass over 182.1–182.6e against this section. Every finding is fixed or becomes a
`182.CN` entry.

**Done (2026-12-14).** 2 blocking, 7 should-fix, 7 nits; all fixed, none deferred:

- **R182.18 (orchestrator ruling, replaces part of R182.5):** the committed `CHANGELOG.md`
  lists released versions only. With an Unreleased section, every two PRs that each add a
  fragment conflicted on it, which defeated R182.1. Unreleased fragments are published through
  `changelog notes unreleased` (nightly release notes) and, later, the website.
- Line endings forced to LF for the changelog data, `CHANGELOG.md` and the test fixtures (the
  Windows CI checkout would otherwise break the golden tests and the staleness check).
- The internal-reference check also catches "Tasks NNN", and no longer rejects figures such
  as "Unicode 15.1" or "18.4 ms" (subtask numbers are three digits, cleanup ids `NN.CM`).
- `require-fragment` reads `git diff -z`, so paths with quotes or tabs cannot slip past.
- Text fields reject an HTML-tag start outside code; a present `details` or `migration` must
  not be blank.
- `release` checks the fragments can be deleted before writing, and names any left behind.
- The new CI job runs the toolchain it installs (the other jobs stay 182.C1).
- Skills: `bump-version` refreshes `fuzz/Cargo.lock`; the schema lives in `schema.rs`; the
  performance example is a real entry.
- **PR #629 review round (2026-12-14).** CI: rustdoc rejected an ambiguous intra-doc link
  (`release` is a function and a module), which local verification missed because it did
  not run `cargo xtask check-docs`; the real-git tests had no identity on CI because duct's
  `full_env` discards `.env` calls chained after it (now one environment map). CodeRabbit,
  all fixed: a file left behind when a new file's write or sync fails; `trim` stripping the
  first line's indentation; "Task 5.1" escaping through the version-number exemption (now
  only the numeric patterns are exempt); fence detection (at most three leading spaces, no
  backtick in a backtick fence's info string); the release skill renders after editing
  highlights or the date, and folds fragments merged after the release PR before tagging;
  two markdown nits. The fuzz smoke finding is pre-existing: 182.C2.
- **Incident while committing these fixes (2026-12-14).** The new `require-fragment` tests ran
  `git init` in a temporary directory. Under the commit hook git exports `GIT_DIR` and
  `GIT_INDEX_FILE`, so `git init` re-initialised the shared repository as bare
  (`core.bare = true` in `.git/config`); the dev shell's hook installer then rewrote
  `core.hooksPath` as `home/fred/GitHub/freminal/.git/hooks`. Every checkout and worktree was
  unusable for a few minutes. Restored by hand (`core.bare = false`,
  `core.hooksPath = .git/hooks`; no refs, index or objects of the real repository were
  changed). Fix: the test helper drops every inherited `GIT_*` variable, and
  `require_fragment` drops the repository-selecting ones (`git_environment`, tested), since it
  is given its repository root explicitly. Verified by running the tests with `GIT_DIR` and
  `GIT_INDEX_FILE` pointing at a decoy repository, which stayed untouched.

#### 182.8 — Audit: tags, dates and roadmap versions (read-only)

- **What:** for each of the 20 tags, confirm the release date (`gh release list`), the plan
  tasks whose merges fall in the tag's range (Completion Tracking in `MASTER_PLAN.md`, checked
  against `git log --merges`), and the `roadmap` value.

**Done (2026-12-14).** Confirmed by the tag ranges' merge history. This table is the brief
for 182.10; `date` is the publication date, `roadmap` is set where the last column says so.

| Tag     | Published  | Roadmap              | Content                                                                         |
| ------- | ---------- | -------------------- | ------------------------------------------------------------------------------- |
| v0.1.0  | 2026-03-17 | (none)               | Baseline: Tasks 1–17 (last merge PR #231)                                       |
| v0.1.1  | 2026-03-17 | (none)               | Windows temp dir, child exit, terminfo symlink; `hide_menu_bar`; `managed_by`   |
| v0.1.2  | 2026-03-17 | (none)               | Windows console window suppressed; early warnings go to tracing                 |
| v0.1.3  | 2026-03-26 | (none)               | `TERMINFO_DIRS`, egui 0.34, Apply text fix, tmux passthrough, kitty image fixes |
| v0.2.0  | 2026-04-06 | `v0.2.0`             | Tasks 20–35; OSC 12, modifyOtherKeys, mode 7727, font picker                    |
| v0.3.0  | 2026-04-08 | `v0.3.0`             | Tasks 36–44 (PRs #272–#278)                                                     |
| v0.4.0  | 2026-04-09 | `v0.4.0`             | Tasks 45–52                                                                     |
| v0.4.1  | 2026-04-09 | `v0.5.0` (part)      | Task 57, render-loop optimisation (PR #288)                                     |
| v0.5.0  | 2026-04-16 | `v0.5.0`             | Tasks 53, 54, 55, 58                                                            |
| v0.6.0  | 2026-04-19 | `v0.6.0`             | Tasks 62–67; MSRV bump (PR #308)                                                |
| v0.7.0  | 2026-04-21 | `v0.7.0`             | Tasks 59, 61, 68, 69 (PRs #317–#321); settings-window geometry                  |
| v0.8.0  | 2026-05-17 | `v0.8.0`             | Tasks 70 (PR #324), 71 (PR #325)                                                |
| v0.9.0  | 2026-06-15 | `v0.9.0`             | Tasks 72–77, 94, 95, 98, 106–110                                                |
| v0.10.0 | 2026-06-19 | `v0.10.0`            | Tasks 111–113 (PRs #361–#363)                                                   |
| v0.10.1 | 2026-06-28 | (none)               | `last_session.toml` hardened against corruption; egui 0.35                      |
| v0.10.2 | 2026-06-29 | (none)               | Packaging: deb/rpm dependencies, hicolor icons, icon refresh (PR #376)          |
| v0.11.2 | 2026-07-13 | `v0.11.0`, `v0.11.1` | Tasks 99–101, 114 (PR #382); 115–117 (PR #383); together PR #384                |
| v0.12.0 | 2026-10-08 | `v0.12.0`            | Tasks 118–125; issue-numbered work (#433, #436, #502, #509, #510, others)       |
| v0.13.0 | 2026-11-21 | `v0.13.0`            | Tasks 126–132, 138–140, 147–151; harfrust migration (PR #574)                   |
| v0.13.1 | 2026-12-10 | `v0.13.1`            | Tasks 134–137, 152–159 (PR #604 and task PRs); fallback faces (PR #608)         |

Corrections to the expected mapping:

- v0.4.1 is a feature release: it carries Task 57 from the v0.5.0 plan, so v0.5.0 holds only
  53, 54, 55 and 58.
- Task 118 merged the day after the v0.11.2 tag and is in v0.12.0.
- Tasks 68 and 69 merged after the v0.6.0 tag and are in v0.7.0.
- Task 20 merged on 2026-03-31 (PR #248) and is in v0.2.0, although Completion Tracking dates
  it 2026-03-17.
- Some v0.12.0 and v0.13.0 work has an issue or PR number and no task number; its entries
  cite the PR.
- Tasks 97 and 160–179 (PR #622 onward) are in no tag: they belong to 182.10k.

#### 182.9 — Remove the stale release branches and the stray tag

After the maintainer's go-ahead (R182.9): delete the branches `v0.11.0-kitty`, `v0.11.1` and
`v0.11.2`, and the tag `push`, locally and on `origin`. All four are merged into `main`
(checked with `git branch -r --merged origin/main` and `git merge-base --is-ancestor`). After
this `v0.11.2` names only the tag.

**Done (2026-12-14),** with the maintainer's go-ahead. The remote branches had to be deleted as
`:refs/heads/<name>`: a plain `v0.11.2` refspec is refused because it also matches the tag,
which is untouched.

#### 182.10 — Retroactive history, one subtask per tag group

Each subtask writes only its own `changelog/vX.Y.Z.toml` files and runs
`cargo xtask changelog check`. Sources, in the order to use them:

1. The merged PRs in the range (`git log --merges <prev>..<tag>`, then `gh pr view N` for the
   bodies of the feature PRs; the large ones describe their work well).
2. What a user saw change: `git diff <prev> <tag> -- README.md config_example.toml` and
   `git show <tag>:README.md`.
3. Intent and detail: `Documents/DESIGN_DECISIONS.md`, the retired plan documents as of the
   tag (`git show <tag>:Documents/<plan>.md`), `KITTY_PROTOCOL_REFERENCE.md`, and the
   "Last updated" log in `ESCAPE_SEQUENCE_COVERAGE.md` for terminal behaviour.
4. For security entries, the published advisories
   (`gh api repos/fredsystems/freminal/security-advisories`).

Apply R182.3 and R182.4. Every entry cites a PR when one exists. Size follows the release:
a patch has a few entries; the large releases have as many as they need, without listing
fixes to their own unreleased work. Highlights say what the release is about, in two to four
sentences, for a reader deciding whether to upgrade.

| Subtask | Versions                           | Notes                                                       |
| ------- | ---------------------------------- | ----------------------------------------------------------- |
| 182.10a | v0.1.0                             | Baseline: what the first release could do, from its README  |
| 182.10b | v0.1.1, v0.1.2, v0.1.3             |                                                             |
| 182.10c | v0.2.0                             | Large: Tasks 20–35                                          |
| 182.10d | v0.3.0, v0.4.0, v0.4.1             |                                                             |
| 182.10e | v0.5.0, v0.6.0, v0.7.0             |                                                             |
| 182.10f | v0.8.0, v0.9.0                     |                                                             |
| 182.10g | v0.10.0, v0.10.1, v0.10.2, v0.11.2 | v0.11.2 has `roadmap = ["v0.11.0", "v0.11.1"]`              |
| 182.10h | v0.12.0                            | Large: 105 PRs                                              |
| 182.10i | v0.13.0                            | Security: the published advisories; TERM change is breaking |
| 182.10j | v0.13.1                            |                                                             |
| 182.10k | Unreleased                         | Fragments for everything merged since v0.13.1               |

182.10k is a fragment set, not a version file: v0.13.2 is folded from it at release time
(182.3), like every later version.

#### 182.11 — Consistency pass and render

One pass over every version file and fragment: one voice, consistent areas, no duplicates
across versions (a fix in version N+1 to a feature from N is listed only if N shipped the
bug), every breaking change has a migration, no internal references. Then
`cargo xtask changelog render`, `cargo xtask lint-markdown`, and the full verification.

**Done (2026-12-14).** 182.10a–k drafted 20 version files and 15 fragments on
`task-182/history` (worktree `/home/fred/GitHub/freminal-182-history`). Every cited PR was
checked mechanically: merged, and its merge commit inside the version's tag range. A
`reviewer` pass found 35 problems (six factual: an optimisation that never shipped, a missing
playback removal, a setting that never existed, fixes to features new in the same release, a
security fix misnamed, an unsupported performance claim); all were applied. Redundant
`roadmap` values (equal to the version) were dropped. Two fragments were deleted (fixes to
unreleased work, a build-system change), leaving 13. The history merged into
`task-182/changelog`; the stricter rules from 182.7 found one more problem (a `<name>`
placeholder outside backticks), fixed. The `windows` area now renders as "Window management",
since "Windows" read as the operating system. `CHANGELOG.md`: 20 releases, lint-clean.

#### 182.12 — Maintainer review (stop)

The maintainer reads the rendered `CHANGELOG.md`. Corrections are applied, then the PR is
opened.

**Done (2026-12-14).** Approved without corrections; 182.9, the label and 182.13 approved.

#### 182.13 — Rewrite the published release notes (optional)

After the maintainer's go-ahead (R182.9), and after the PR merges: for each of the 20
releases, `gh release edit <tag> --notes-file` with the output of `changelog notes`. The
old generated lists are lost, but every PR they named is still on GitHub.

**Done (2026-12-14),** after PR #629 merged (`030542da`): all 20 release bodies now hold their
version's section from `cargo xtask changelog notes`; v0.13.1 is still marked Latest.

### Task 182 cleanup entries

#### 182.C1 — CI installs one Rust patch release and runs another

- **Surfaced:** 182.4, on `task-182/changelog`.
- **Impact:** the `test` and `deny` jobs in `ci.yml` (and now the `changelog` job, which copies
  them) install `1.100.1` with `dtolnay/rust-toolchain` but set `RUSTUP_TOOLCHAIN: "1.100.0"`,
  so rustup runs, and may download, a different toolchain from the one installed. Builds are
  slower and the version tested is not the one named.
- **Fix:** make the two values agree in every job (one value, ideally from one place), under
  `toolchain-ownership` and `ci-workflow-setup`.
- **Verification:** `actionlint`; a CI run whose log shows a single toolchain install.
- **Scheduling:** independent; not part of Task 182's scope.

**Resolved (2026-12-14), in PR #629 at the maintainer's request.** The cause was two copies
of the version: Renovate updates `dtolnay/rust-toolchain`'s `toolchain:` input (it moved all
three to `1.100.1` in `00163f68`) but not the job-level `RUSTUP_TOOLCHAIN`. `security-audit.yml`
had the same split. Each affected job (`test`, `deny`, `changelog`, and `security-audit.yml`'s
`audit`) now gives the install step `id: toolchain` and exports
`RUSTUP_TOOLCHAIN=${{ steps.toolchain.outputs.name }}` to `$GITHUB_ENV` right after it, so the
version exists only in `toolchain:`. Safe because the action's own `rustc` calls use
`+toolchain` and `rustup toolchain install` / `rustup default` ignore directory overrides.

#### 182.C2 — OSC 52 write cap is checked before lossy UTF-8 conversion

- **Surfaced:** PR #629's `Fuzz smoke (advisory)` job (run 49318865391), `string_caps`:
  "clipboard write of 1714227 bytes". Pre-existing; Task 182 changes no product code.
- **Impact:** `handle_osc_clipboard` (`freminal-terminal-emulator/src/ansi_components/osc_clipboard.rs`)
  drops a payload whose decoded bytes exceed `MAX_OSC52_WRITE_BYTES` (1 MiB), then converts
  the bytes with `String::from_utf8_lossy`. Each invalid byte becomes U+FFFD (three bytes), so
  terminal output can push up to about 3 MiB into `SetClipboard`: a bounded (3x) bypass of the
  cap the security remediation set.
- **Fix:** apply the cap to the converted content too (or refuse invalid UTF-8), so the
  clipboard write never exceeds `MAX_OSC52_WRITE_BYTES`; per `freminal-trust-boundary`, a
  boundary test and the fuzz reproducer committed under `fuzz/regressions/` with the fix.
- **Reproducer:** the run's `fuzz-smoke-artifacts` (`string_caps` crash input).
- **Scheduling:** its own small fix PR; not part of Task 182.

**Resolved (2026-12-14)** by PR #630 (`9c16af1a`): the converted text is held to the same cap
and an oversized write is dropped like an oversized payload; two tests that failed on the old
code, boundary tests, and the reproducer under `fuzz/regressions/string_caps/`.

---

## Task 183 — Escape-sequence reference as structured data (v0.13.2)

**Status:** Complete. Decomposed, implemented and merged on 2026-12-14 (PR #632, `463ecdd0`).

**Goal.** One structured data set describes every escape sequence, control code, mode and SGR
code freminal handles or knows it does not: what it is, whether freminal supports it, what a
user should know, internal notes, and where the behaviour is defined. The four hand-written
documents that describe this today are generated from the data or retired. Every entry cites
its source. The data is what the website's terminal reference (Task 19) renders, so this task
comes first. Moved out of Task 19's Phase B on 2026-12-14 (maintainer); it runs after Task 182
and before the remaining v0.13.2 protocol tasks (103, 141–145), so every protocol task after
it writes data instead of markdown.

### Rulings (maintainer, 2026-12-14)

- **R183.1 — One source for all four documents.** The data replaces
  `ESCAPE_SEQUENCE_COVERAGE.md`, `ESCAPE_SEQUENCE_GAPS.md`, `SUPPORTED_CONTROL_CODES.md` and
  `SGR.md`. Each entry also carries the gap fields (importance, planned). COVERAGE and GAPS
  are generated; `SUPPORTED_CONTROL_CODES.md` (a drifted duplicate) is retired; SGR codes
  become entries. Where the documents disagree, the code decides.
- **R183.2 — Prose becomes concept pages.** The non-tabular sections (OSC parsing rules, OSC
  99 behaviour, the OSC 133 freminal extension, DCS/APC caps, C0 mid-sequence handling, text
  and width) move to hand-written `docs/vt/concepts/*.md` pages, linked from the entries,
  with internal references removed.
- **R183.3 — The "Last updated" logs are retired** to git history; the changelog records
  user-visible behaviour changes from now on.
- **R183.4 — Every entry cites at least one source,** in this order of preference: a
  published specification with its section (ECMA-48, DEC STD 070 / the VT510 manual, an RFC);
  else the de-facto reference (xterm's control sequences, the kitty protocol pages, the iTerm2
  documentation, the OSC 8 hyperlink specification); else, for freminal's own extensions, a
  freminal document. Sources live in one registry with canonical URLs; entries cite a source
  and a section or anchor. Only what was verified in the source is cited; a section number is
  never guessed. `Documents/reference/` holds ECMA-48 and xterm's control sequences.
- **R183.5 — One file per sequence.** Rows that cover several sequences are split; a range of
  identical meaning (SGR 30–37) may stay one entry with a range key. Modes are keyed by their
  number.

### Recon (2026-12-14)

- **COVERAGE:** 251 table rows in 12 tables, 205 of them per-sequence (C0/C1 14, text and
  width 4, ESC 29, C1 6, CSI 66, OSC 34, DCS/APC 8, DEC modes 35, standard modes 4, OSC 133 5),
  plus a Known Bugs table (8) and a Specification Coverage Summary (38 category rows with a
  second "common in VT/xterm" axis). Status words: `done` 162, `missing` 29, `partial` 9,
  `stub` 5. A 50-entry "Last updated" log (lines 3–637) and long prose sections (OSC parsing,
  OSC 99, OSC 133 extension, DCS/APC caps, C0 mid-sequence).
- **GAPS:** 34 rows in 9 tables with differing columns (Importance `low`/`medium`/`not
  planned`, Type, Planned), two roadmap tables, a 42-entry log. No shared key with COVERAGE;
  several non-done COVERAGE rows have no GAPS row and several GAPS rows have no COVERAGE row.
- **SUPPORTED_CONTROL_CODES:** 179 rows largely duplicating COVERAGE, with drift (DEC modes
  `?42 ?80 ?1046 ?1070 ?2027 ?2048 ?7727` only here, `?2031` only in COVERAGE; APC `_G`
  `partial` here and `done` there). **SGR.md:** 49 codes, keys include ranges.
- **Sources today:** no table row cites ECMA-48 or DEC STD 070; 13 cite xterm source lines, 1
  xterm's ctlseqs, 1 the VT510 manual, 1 a URL. About 138 of 205 rows cite nothing external;
  134 cite internal task numbers. Most references are new research.
- **Identity:** rows have no stable key; the first column is free text (raw syntax, `?N` for
  modes); about 20 rows cover several sequences; OSC 133 appears twice.
- **Consumers:** `freminal-escape-sequence-docs` (the dual-doc checklist), five other skills,
  `agents.md`, `.coderabbit.yaml` (two review rules), a comment in `res/freminal.ti`, and plan
  documents. No code, xtask or CI reads the files.
- **Code seams for a cross-check:** DEC and ANSI modes are enumerated in
  `freminal-common/src/buffer_states/mode.rs` and `modes/`.

### Data layout

```text
docs/vt/
  sources.toml                  # the source registry
  sequences/<family>/<id>.toml  # one entry per sequence
  concepts/<slug>.md            # hand-written concept pages (R183.2)
```

Families: `c0`, `c1`, `esc`, `csi`, `sgr`, `osc`, `dcs`, `apc`, `dec-mode`, `ansi-mode`. The
file stem is the entry's id (`csi-cup`, `dec-mode-1049`, `sgr-30-37`), unique across families.

**A source** in `sources.toml`:

```toml
[[source]]
id = "ecma-48"
title = "ECMA-48, 5th edition (June 1991)"
kind = "specification"          # specification | de-facto | freminal
url = "https://ecma-international.org/publications-and-standards/standards/ecma-48/"
```

**An entry:**

```toml
family = "csi"
mnemonic = "CUP"                # optional
name = "Cursor Position"
syntax = "CSI Pl ; Pc H"
status = "done"                 # done | partial | stub | missing
summary = "Moves the cursor to row Pl, column Pc."
description = """Optional user-facing markdown."""
example = 'printf "\e[5;10H"'   # optional
concepts = ["c0-in-sequences"]  # optional, concept page slugs
internal_notes = """Implementation detail, code paths, task history. Never published."""

[[reference]]
source = "ecma-48"
section = "8.3.21"              # or anchor = "…" for a web page; one of the two

[gap]                           # only when status is not done
importance = "low"              # low | medium | not-planned
planned = "v0.13.3"             # optional release; no task numbers
```

Modes add `number` and use `syntax` for the set form; SGR ranges add `codes = "30-37"`. Unknown
keys are errors. Published fields (`name`, `summary`, `description`, `syntax`, `example`) obey
the changelog's published-text rules (no internal references, no stray HTML).

### Execution model

- **Branch:** `task-183/escape-sequence-data`, worktree `/home/fred/GitHub/freminal-183`.
  One PR to `main`.
- **Data worktree (added 2026-12-14):** the conversion lanes work on branch
  `task-183/data` in `/home/fred/GitHub/freminal-183-data`, so their `vt check` runs never
  compile the renderer (183.2) mid-edit; it merges back before 183.8.
- **No other lane edits the four documents while this runs.** A protocol task that would
  change one waits, or records its change in the new data once 183.1 has landed.
- **Order:** 183.1 → 183.2 → 183.3 (tooling, one editor), with 183.4 (sources, read-mostly)
  and 183.5 (conflict audit, read-only) in parallel from the start. The conversion lanes
  183.6a–h run in parallel after 183.1 and 183.4, each writing only its own family directory.
  Then 183.7 (concepts), 183.8 (cut-over), 183.9 (skills), 183.10 (review), 183.11 (sign-off).
- **Verification (tooling subtasks):** `cargo xtask test`, clippy `-D warnings`,
  `cargo machete`, `cargo xtask check-docs`, `cargo xtask lint-markdown`, and the pre-commit
  hooks on the changed files. **Data subtasks:** `cargo xtask vt check`.
- Standing prohibitions as in Activation 2. Any test that runs git builds its environment
  through one `full_env` map (182.7 incident).

#### 183.1 — Shared published-text checks; schema and `cargo xtask vt check`

- **Scope:** `xtask/src/published_text.rs` (new, moved from `changelog/schema.rs`: the
  internal-reference patterns, the version-number exemption, the HTML-tag check);
  `xtask/src/changelog/schema.rs` (uses it); `xtask/src/vt/{mod,schema}.rs` (new);
  `xtask/src/main.rs`.
- **What:** the types for a source and an entry exactly as in "Data layout", with
  `deny_unknown_fields`. `cargo xtask vt check` validates: file location matches `family`, id
  unique, every entry has at least one reference, every reference names a known source and
  exactly one of `section` / `anchor`, every concept slug has a page, `gap` present if and
  only if status is not `done`, published fields pass the published-text checks, `example`
  and `syntax` are one line. Missing directories are empty.
- **Tests:** a passing and failing case per rule; the changelog tests still pass unchanged.

**Done (2026-12-14).** `xtask/src/published_text.rs` (`PublishedText`, moved with its tests),
`xtask/src/vt/{mod,schema}.rs`, `cargo xtask vt check`; 384 xtask tests. Open points the
contract left to the implementer: `name` and `syntax` must be non-empty; `planned` accepts a
pre-release (`v0.14.0-beta.1`); `Problem` is duplicated in `vt` rather than shared.

#### 183.2 — Generate `ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md`

- **Scope:** `xtask/src/vt/render.rs` (new), `xtask/src/vt/mod.rs`, fixtures.
- **What:** `cargo xtask vt render` writes both documents from the data: COVERAGE has one
  table per family (columns Sequence, Name, Status, Notes, Sources; Notes is the summary,
  Sources the reference links); GAPS has one table of every entry with a `gap`, sorted by
  importance then family (columns Sequence, Name, Status, Importance, Planned). Both start
  with a generated-from note and link the concept pages. `vt check` fails when either file
  is stale. Column padding as the repo's markdown lint requires.
- **Tests:** golden fixtures; the output passes `cargo xtask lint-markdown`.

**Done (2026-12-14).** `xtask/src/vt/render.rs`; `vt render [--out DIR]`; a generated file is
recognised by a marker comment on line 3, so the hand-written documents are not reported
stale before the cut-over. Summary table of counts per family and status; GAPS sorted by
importance, then family, then id. Concept pages are linked from the intro only.

#### 183.3 — Gates

- **Scope:** `xtask/src/main.rs` (`precommit()` runs `vt check`).
- **What:** `cargo xtask precommit` runs the check, so pre-commit and CI's `build-and-check`
  enforce it. No new CI job.

**Done (2026-12-14).**

#### 183.4 — The source registry

- **Scope:** `docs/vt/sources.toml`.
- **What:** one entry per source the conversion cites, each URL opened and confirmed:
  ECMA-48, DEC STD 070 and the VT510 manual (vt100.net), xterm's control sequences
  (invisible-island), the xterm source where cited by file, the kitty protocol pages (one
  per protocol), the iTerm2 escape codes, the OSC 8 hyperlink specification, the ConEmu
  documentation, and the freminal documents (`KITTY_PROTOCOL_REFERENCE.md` and the concept
  pages). Each with `kind` per R183.4.
- **Deliverable:** the file passes `vt check`; a list of sources that could not be confirmed
  goes to the orchestrator, not into the file.

**Done (2026-12-14).** 28 sources, every URL opened: ECMA-48, DEC STD 070 (bitsavers), the
VT510 and VT220 manuals (vt100.net), xterm's control sequences and source, 15 kitty protocol
pages, iTerm2, the OSC 8 hyperlink specification, the semantic-prompts (OSC 133) proposal,
WezTerm's shell integration (OSC 7), the ConEmu progress page as COVERAGE already cites it
(ghostty.org), and two freminal documents. The FinalTerm `preexec.md` link now redirects to a
directory listing and is not used.

#### 183.5 — Audit: conflicts between the four documents (read-only)

- **What:** every sequence on which the documents disagree (status, presence, naming), each
  resolved against the code (parser and handler), with the file and function that decides it.
  Includes the SCC-only DEC modes, `?2031`, APC `_G`, OSC 21/72, and the non-done COVERAGE
  rows with no GAPS row.
- **Deliverable:** a findings table recorded in this section; it is the conversion lanes'
  ruling list. A conflict the code cannot settle is a maintainer question.

**Done (2026-12-14).** Findings (resolved against the parser and handler; each lane prompt
carries the items for its family):

- **Rows to add** (in no document, or only in SUPPORTED_CONTROL_CODES): ENQ (`done`, empty
  answerback as xterm's default), ST `ESC \` (`done`), `ESC SP L/M/N` (`stub`), `ESC ( A`
  (`done`), DEC modes `?9` (`done`), `?42` (`partial`: stored and reported, not applied),
  `?80`, `?1046`, `?1070`, `?2027`, `?2048`, `?7727` (`done`), `?1005` (`partial`).
- **Status corrections:** ANSI-mode `ESC Z` (DECID) `partial` (answered only in VT52 mode;
  183.C1); `?2031` `partial` (183.C4); `?1035` `done`; APC `_G` `done`; OSC 133 UI `done`
  (the GAPS row goes); OSC 0 and 1 `partial` (183.C2), OSC 2 `done`; `ESC % @/G` `stub`; TBC
  notes gain Ps 5 and the accepted no-op Ps 1, 2, 4.
- **The plan's starting points were partly wrong:** OSC 21 and 72 are in all four documents
  (`missing`), DECSCA has a COVERAGE row, and the GR, multi-byte-designator and 8-bit C1 gaps
  all have COVERAGE rows.
- **CSI split:** lane 183.6c takes the 32 cursor and editing rows; lane 183.6d the reports and
  other rows, without the four `CSI … m` SGR rows (to 183.6e) and the `CSI Ps h/l`,
  `CSI ? Pm h/l` rows (to 183.6h).

**Rulings from the audit (2026-12-14).**

- **R183.6 (maintainer) — Status follows the code.** `stub`: recognised, no effect.
  `missing`: not recognised. A sequence deliberately ignored is `stub` with gap importance
  `not-planned` (the HP escapes, KAM, SRM, `?1001`, `?1034`, XTSMTITLE, the ignored SGR codes).
- **R183.7 (maintainer) — Behaviour the documents got wrong is documented truthfully** and
  fixed separately: cleanup entries 183.C1–183.C4, each its own small PR. Task 183 changes
  no product code.
- **R183.8 (maintainer) — Gap importance:** `not-planned` if any document says so, else
  `low`. The maintainer may raise items to `medium` later.
- **R183.9 (orchestrator) — Placement.** A C1 control is one `c1` entry covering its 7-bit
  and 8-bit forms (IND is `ESC D` and `0x84`). SM, RM, DECSET and DECRST are `done` entries;
  each mode carries its own status. The kitty keyboard gaps (lock-state bits,
  ISO_Level5_Shift, MEDIA_REVERSE, IME) go in the kitty keyboard entries' `gap`, which makes
  them `partial`. OSC 133 is one set of entries in `osc`.

#### 183.6 — Conversion, one lane per family

Each lane writes only `docs/vt/sequences/<family>/`, converts every row of its family from
all four documents, and follows 183.5's rulings. Per entry: split multi-sequence rows (R183.5);
write `summary` (and `description` when needed) for a user, moving implementation detail,
code paths and task history to `internal_notes`; set `gap` from GAPS (`Planned` becomes a
release, never a task number); add references per R183.4, verified in the source (the PDFs in
`Documents/reference/` for ECMA-48 and xterm, the registry URLs otherwise). An entry whose
behaviour no source defines cites the de-facto implementation it matches, or a freminal
document; an entry for which none can be found is reported, not guessed.

| Lane   | Family                  | Rows today (approx.)                         |
| ------ | ----------------------- | -------------------------------------------- |
| 183.6a | `c0`, `c1`              | 14 + 6                                       |
| 183.6b | `esc`                   | 29 (several split)                           |
| 183.6c | `csi` (cursor, editing) | first half of 66                             |
| 183.6d | `csi` (reports, other)  | second half of 66; the halves split in 183.5 |
| 183.6e | `sgr`                   | 49 in SGR.md plus the CSI SGR rows           |
| 183.6f | `osc` (with OSC 133)    | 34 + 5                                       |
| 183.6g | `dcs`, `apc`            | 8                                            |
| 183.6h | `dec-mode`, `ansi-mode` | 35 + SCC extras, 4                           |

**Done (2026-12-14).** 284 entries: C0 16, C1 16, ESC 32, CSI 69, SGR 49, OSC 46, DCS 6, APC 2,
DEC modes 44, ANSI modes 4. The first run of the lanes stopped part-way when the API balance
ran out; the 91 files it left had top-level keys after a table (TOML scoping) and were repaired
mechanically, then the lanes resumed. Statuses the lanes corrected against the code include
the HP escapes, the 96-character designators, KAM, SRM, `?1001`, `?1034`, SGR 51–55 and 73–75
(all `stub`), SOS, SPA and EPA (split from one merged row, `missing`), DECID (`partial`), and a
DECRQSS query (`" p`) the documents omitted. A fix-up pass added `page` to references (the
VT510 manual is one page per function), repaired 55 anchors that did not exist on their page
(every anchor and page now resolves on a live check), added nine sources the lanes needed
(contour's synchronized output, palette notifications and Unicode core, the in-band resize
proposal, mintty's control sequences and tips, tmux's manual and FAQ, iTerm2's images page),
and linked entries to their concept pages. `rin` (a terminfo capability) joined the codespell
dictionary.

#### 183.7 — Concept pages

- **Scope:** `docs/vt/concepts/*.md` (new): `osc-parsing`, `osc-99`, `osc-133-freminal`,
  `dcs-apc-limits`, `c0-in-sequences`, `text-and-width`; from COVERAGE's prose (R183.2),
  written for users, internal references removed, sources cited inline.

**Done (2026-12-14).** Six pages; claims checked against the code and `config_example.toml`.

#### 183.8 — Cut-over

- **What:** render the two documents; delete `SUPPORTED_CONTROL_CODES.md` and `SGR.md`; drop
  the Known Bugs table and the "Last updated" logs (R183.3); the coverage summary's category
  table becomes a per-family count in the generated COVERAGE (the "common in VT/xterm" axis is
  dropped). Repoint every inbound reference found in recon: the `res/freminal.ti` comment,
  `DESIGN_DECISIONS.md`, `KITTY_PROTOCOL_REFERENCE.md`, and `.coderabbit.yaml`'s two rules (now:
  a change to a sequence edits its data file).

**Done (2026-12-14).** COVERAGE (364 lines) and GAPS (105 lines) are generated; the
summary is 189 done, 16 partial, 56 stub, 23 missing of 284. `SUPPORTED_CONTROL_CODES.md` and
`SGR.md` are deleted; `.coderabbit.yaml`'s two rules and the `res/freminal.ti` comment point at
the data (`cargo xtask terminfo` leaves the compiled entry unchanged). `DESIGN_DECISIONS.md`,
`KITTY_PROTOCOL_REFERENCE.md` and the README needed no change.

#### 183.9 — Skills

- **Scope:** `.opencode/skills/freminal-escape-sequence-docs/SKILL.md` (rewritten: edit or add
  the entry, cite a source, `cargo xtask vt render`, a changelog fragment; the dual-doc and
  "Last updated" steps are gone), and the pointers in `freminal-kitty-protocol-work`,
  `freminal-shell-integration`, `freminal-source-comments`, `freminal-terminfo`,
  `freminal-version-activation`, `freminal-trust-boundary`, `freminal-retire-plan`, and
  `agents.md`.

**Done (2026-12-14).** `freminal-escape-sequence-docs` is rewritten around the data;
`freminal-kitty-protocol-work`, `freminal-source-comments`, `freminal-terminfo`,
`freminal-version-activation` and `agents.md` point at it. The other named skills already
spoke of "the escape-sequence docs" generically and needed no change.

#### 183.10 — Review

A `reviewer` pass over the tooling and a sampled audit of the data: for at least 10% of
entries per family, the cited section is opened and checked against the claim. Every finding
is fixed or becomes a `183.CN` entry.

#### 183.11 — Maintainer review (stop)

The maintainer reads the generated documents and a sample of entries before the PR.

**Done (2026-12-14).** Approved without corrections.

---

#### 183.10 — Review: findings and rulings (2026-12-14)

Two reviewers. **Tooling and skills:** nothing blocking; 15 findings, all fixed: the stale
check no longer exempts missing or unmarked generated documents; a mode's id is its family
and number; SGR entries need `codes`, the id matches it, and ranges may not overlap; a `page`
reference needs a source URL ending in `/`; anchors reject whitespace and brackets and
percent-encode parentheses when rendered; COVERAGE links each concept page and `vt check`
runs the published-text rules over the concept pages; CodeRabbit loads the skill for
`docs/vt/**`; skill corrections (importance wording, triggers, concept pages, a real anchor
example). **Data audit:** every ECMA-48 citation (113) checked mechanically and every anchor
resolves; six families clean in the sample. Findings: three SGR entries cite an ECMA-48
clause that does not define them; inconsistent CSI statuses; partial DEC modes and kitty
keyboard entries whose user text hides the gap; stub/missing summaries written as spec
descriptions in some lanes; two concept pages with claims the code contradicts.

- **R183.10 (maintainer) — Unrouted CSI is `missing`.** `stub` only when freminal has code
  for that specific sequence that ignores it (XTSMTITLE, the HP escapes); a CSI the dispatcher
  logs as unhandled is `missing`, as unknown ESC and OSC already are.
- **R183.11 (maintainer) — DECSCLM (`?4`) is `stub`, gap `not-planned`:** it can never be set
  and DECRQM reports it permanently reset; smooth scroll is deliberately not implemented.

**Data fixes applied (2026-12-14):** SGR 73–75 no longer cite ECMA-48; CSI statuses follow
R183.10 (SL, DECLL, DECSMBV and the `CSI > SP c` form become `missing`); the kitty keyboard
entries name what is not reported; DECSCLM, DECNRCM (`?42`) and `?1039` are `stub` (stored and
reported, never used); every non-done summary says what freminal does; 31 broad xterm
citations became per-sequence anchors; two concept pages corrected (a `0x9C` completing a UTF-8
character is body text; C0 inside DCS/APC bodies is kept, DEL invalidates a CSI) and their
unsupported citation removed. Final: 189 done, 13 partial, 55 stub, 27 missing of 284; every
anchor and page resolves on a live check.

### Task 183 cleanup entries

Product behaviour that differs from what the documents claimed (R183.7). Each is fixed in its
own PR, with tests, after which its entry's status in the data is updated.

#### 183.C1 — ANSI-mode DECID (`ESC Z`) is not answered

- **Surfaced:** 183.5. **Impact:** COVERAGE and SUPPORTED_CONTROL_CODES said `done`; in ANSI
  mode `Z` is not a final byte of the standard-escape table (`ansi_components/standard.rs`),
  so `ESC Z` is `Invalid`; only VT52 mode answers. xterm answers DECID like DA1.
- **Fix:** route ANSI-mode `ESC Z` to the DA1 reply (`freminal-reply-path`); test; the data
  entry becomes `done`.

**Resolved (2026-12-14)** on `fix/183-c1-decid-ansi`: `Z` is a standard-escape final, and the
8-bit `0x9A` joins the other 8-bit C1 controls (S8C1T, ANSI mode, character boundary); both
answer like DA1 (xterm: "Obsolete form of `CSI c`"). VT52 is unchanged. The `c1-decid` entry is
`done`.

#### 183.C2 — OSC 1 overwrites the window title

- **Surfaced:** 183.5. **Impact:** OSC 0, 1 and 2 all emit `SetTitleBar`; the icon name is
  never stored, so OSC 1 (icon name only, in xterm) replaces the window title.
- **Fix:** decide with the maintainer: store the icon name separately, or ignore OSC 1;
  OSC 0 sets both.
- **Done (2026-12-14, branch `fix/183-c2-osc1-icon-name`).** Maintainer chose to store the
  icon name on the GUI side next to the title (per-pane `icon_name`, no snapshot field, no new
  reply path or policy). OSC 1 sets the icon name only, OSC 2 the title only, OSC 0 both;
  `CSI 20 t` answers the icon name; `CSI 22/23 ; Ps t` carry `TitleStackTarget` and the stack
  entry holds both labels, popping per xterm's `xtermPopTitle` (missing label from the nearest
  older entry). RIS changes neither label, as xterm's `ReallyReset` does not. Surfaced 183.C8
  and 183.C9.

#### 183.C3 — `?1005` encodes mouse reports as SGR

- **Surfaced:** 183.5. **Impact:** with `?1005` set, reports use the SGR encoding rather than
  xterm's UTF-8 coordinates (`freminal/src/gui/mouse.rs`).
- **Fix:** implement the UTF-8 encoding (coordinates above 95 as UTF-8), or document the
  choice with the maintainer.
- **Resolved (2026-12-14)** on `fix/183-c3-utf8-mouse` (`5dffb805`): `?1005` sends
  `CSI M Cb Cx Cy` with each value a UTF-8 code point, per xterm ctlseqs ("Extended
  coordinates") and `button.c` (`EmitButtonCode`, `EmitMousePosition`). Positions clamp to
  2015 (`EXT_MOUSE_LIMIT`, 0x7FF - 32) and the limit is written as the past-end byte 0x00;
  release stays button 3. The encoding is one `MouseEncoding` value, so the last of
  `?1005`/`?1006`/`?1016` set wins, as in xterm.

#### 183.C4 — `?2031` sends no unsolicited theme report; `DSR ?996` always answers dark

- **Surfaced:** 183.5. **Impact:** with `?2031` set, a theme change should send
  `CSI ? 997 ; Ps n`; none is sent, and `CSI ? 996 n` answers `?997;2n` (dark) regardless of
  the theme (`terminal_handler/reports.rs`, `state/internal.rs`).
- **Fix:** report the actual light/dark state and push on change (`freminal-reply-path`).
- **Done** (branch `fix/183-c4-theme-report`). Per contour, `Ps = 1` is dark and `Ps = 2`
  light, so the old `?997;2n` actually said light. `?2031` became a plain set/reset reporting
  flag (the old DECSET-picks-the-scheme model and its 1-4 DECRQM answers were removed); the GUI
  pushes the effective `ColorScheme` over the input channel (`InputEvent::ColorSchemeUpdate`,
  seeded at spawn); the PTY thread answers `?996` from it and reports an actual change once.

#### 183.C5 — X11 mouse coordinates past column or row 222 are mis-encoded

- **Surfaced:** 183.C3 (`fix/183-c3-utf8-mouse`). **Impact:** in the default mouse encoding,
  positions whose encoded value exceeds 255 are saturated or wrapped (columns 224 and 225
  become bytes 0 and 1) instead of xterm's clamp with a 0x00 past-end byte, so clicks on wide
  terminals are misreported.
- **Fix:** follow xterm's rule (`button.c`), shared with the `?1005` path.
- **Resolved (2026-12-14)** on `fix/183-c3-utf8-mouse`: the default encoding clamps positions
  to 223 (`MOUSE_LIMIT`, 0xFF - 32) and writes the limit as 0x00, so 222 is the last
  representable position (0xFF). The default encoding and `?1005` share one clamp and
  past-end rule (`CsiMCoding` in `freminal/src/gui/mouse.rs`) that differs only in its limit
  and its byte coding.

#### 183.C6 — Drags past the coordinate limit repeat identical mouse reports

- **Surfaced:** 183.C5. **Impact:** with the default or `?1005` encoding, moving between
  positions beyond the limit sends one identical report per cell, because the change check
  uses the unclamped position; xterm compares after clamping.
- **Fix:** compare the position as encoded for the active encoding.
- **Resolved (2026-12-14)** on `fix/183-c3-utf8-mouse`: `motion_position_changed` compares the
  cell position clamped to the encoding's limit for the default encoding and `?1005`, as
  xterm's `EditorButton` does, and unclamped for SGR; SGR-pixels still compares pixels.

#### 183.C7 — Layout panes start with the light palette in `auto` mode

- **Surfaced:** 183.C4. **Impact:** `spawn_pane_from_leaf` (`freminal/src/gui/tab_spawning.rs`)
  picks the pane palette with `active_slug(false)`, so with `[theme] mode = "auto"` and a dark
  OS, panes built from a saved layout get the light theme, and nothing corrects them: the
  window's OS-change check sees no change. (Their colour scheme is corrected by the window's
  push since 183.C4; the palette is not.)
- **Scope:** the layout spawn path only (`spawn_pane_from_leaf` and its callers in
  `layout_ops.rs`). **Approach:** pass the window's OS preference into the layout spawn (or
  send `ThemeChange` with the window's active palette once the window holds the panes, as
  183.C4 does for the scheme). **Verification:** a GUI test that a layout window in `auto` mode
  with a dark OS gives every pane the dark palette.
- **Scheduling:** its own small PR in the Task 183 cleanup series, like C1-C4.
- **Resolved (2026-12-14)** on `fix/183-c4-theme-report`: once a window holds a layout's
  panes (a window built from a pending layout, or a layout loaded into a running window), it
  sends every pane its effective palette and then its colour scheme
  (`PerWindowState::send_effective_theme`), the same `ThemeChange` the OS-change path sends.
  Tests build layout windows in every mode/OS combination and wait for each pane's published
  palette. Follow-up: layout panes are now seeded at spawn with the window's effective palette
  and scheme (`LayoutPaneSpawn` carries an `EffectiveTheme` into `PtyTabInitialState`), so a
  pane's first published snapshot already has the right palette; `send_effective_theme` stays
  as the correction for a running window.

#### 183.C8 — `CSI 24 t` clears the title; an empty `CSI t` parameter is rejected

- **Surfaced:** 183.C2. **Impact:** `WindowManipulation::try_from` maps `(24, 0..=2, _)` to
  `SetTitleBarText("")`, so `CSI 24 t` (xterm: resize to 24 lines, DECSLPP, under
  `allowWindowOps`) blanks the window title. And `decslpp.rs` defaults an empty parameter to
  `usize::MAX`, so `CSI 22 ; t` is rejected where xterm (`zero_if_default`) reads it as 0.
- **Scope:** `freminal-common/src/buffer_states/window_manipulation.rs`,
  `freminal-terminal-emulator/src/ansi_components/csi_commands/decslpp.rs`.
- **Fix:** make `CSI Ps t` with Ps ≥ 24 a lines resize (or an accepted no-op, maintainer's
  call) behind the window-ops policy, never a title change; default empty parameters as xterm
  does. **Verification:** parser tests for `CSI 24 t` and `CSI 22 ; t`; data entry
  `csi-window-manipulation.toml` updated.
- **Scheduling:** its own small PR, like 183.C1–183.C4.
- **Resolved (2026-12-14):** Ps ≥ 24 parses to `ResizeWindowToLines`, which the PTY thread
  turns into `ResizeWindowToLinesAndColumns(lines, current columns)`: the same GUI resize path,
  split-pane suppression and `allow_window_ops` gate as `CSI 8 t`. Omitted parameters read as
  0, except an explicitly empty size of `CSI 4 t` / `CSI 8 t`, which keeps its `usize::MAX`
  default (xterm keeps the current size there; reported to the orchestrator).

#### 183.C9 — Restoring the title from an empty title stack resets it

- **Surfaced:** 183.C2. **Impact:** `CSI 23 ; 0 t` or `CSI 23 ; 2 t` on an empty stack clears
  the tab title (and, for the active pane, sets the window title to "Freminal"); xterm's
  `xtermPopTitle` returns false and changes nothing. Kept as-is in 183.C2 to stay in scope.
- **Scope:** `freminal/src/gui/rendering.rs` (`handle_window_manipulation`, the `None` arms of
  the restore match).
- **Fix:** leave both labels unchanged on an empty-stack pop. **Verification:** update
  `background_pane_title_stack_is_bounded_and_restores_newest_first` and add an active-pane
  case. **Scheduling:** its own small PR, like 183.C1–183.C4.
- **Resolved (2026-12-14):** both restore arms ignore an empty-stack pop; the tab title, icon
  name and window title are unchanged and no shell-set title is reported, for every `Ps` and
  for active and background panes.

#### 183.C10 — Omitted sizes in `CSI 4 t` / `CSI 8 t` do not keep the current size

- **Surfaced:** 183.C8. **Impact:** an explicitly empty size reads as the maximum (clamped to
  the monitor) and a missing trailing one as 0, where xterm keeps the current size.
- **Fix:** model "keep current" explicitly and resolve it in the GUI, under the window-ops
  policy.
- **Resolved (2026-12-14):** sizes are `ResizeExtent::{KeepCurrent, Display, Exact}` on named
  `ResizeWindow { height, width }` / `ResizeWindowToLinesAndColumns { rows, columns }` fields,
  parsed by `WindowManipulation::from_params` (omitted keeps, 0 is the display, per xterm
  `optional_param` / `RequestResize`) and resolved in the GUI against the current inner size
  and the monitor. DECSLPP now parses straight to `rows: Exact, columns: KeepCurrent` (the
  PTY-side translation and `ResizeWindowToLines` are gone). The named fields also fixed
  `CSI 4 ; height ; width t`, whose height had been applied as the width. PR review follow-up:
  queued resizes resolve an omitted axis from the latest `InnerSize` already queued in the
  drain, so a width-only then a height-only resize no longer undo each other.

#### 183.C11 — `CSI 4 t` sizes are applied as logical points

- **Surfaced:** 183.C10. **Impact:** on a scaled display the window is sized by the scale
  factor too large or small, inconsistent with the physical-pixel `CSI 14 ; 2 t` report.
- **Fix:** treat the sizes as physical pixels and convert with the window's scale factor.
- **Resolved (2026-12-14):** exact `CSI 4 t` sizes are divided by the window's scale factor
  (`physical_to_points`, treating an unusable factor as 1) before the logical `InnerSize`
  request; kept and display sizes were already in points. At scale 2, `CSI 4 ; 400 ; 600 t`
  requests 300x200 points, and a `CSI 14 ; 2 t` report fed back requests the current size.

#### 183.C12 — A resize after a maximise in the same frame keeps the pre-maximise size

- **Surfaced:** PR #636 review follow-up (183.C10). **Impact:** when one frame's
  window-manipulation drain holds a maximise or fullscreen request followed by a resize that
  omits an axis, the omitted axis resolves from the last queued resize, not from the maximised
  size, which xterm would use.
- **Why deferred:** freminal learns the maximised size only after the window manager applies
  it, a frame later; matching xterm means deferring the later resize until then, a design change
  for an unlikely sequence (both operations are behind `allow_window_ops`, off by default).
- **Fix when taken up:** hold a resize with an omitted axis that follows a maximise or
  fullscreen in the same drain until the next frame's measured size, then resolve it.
- **Scheduling:** not scheduled; low priority.

#### 183.C13 — The OS dark-mode preference is a bool across the GUI and config

- **Surfaced:** PR #635 review (183.C7). **Impact:** `ThemeConfig::active_slug(os_is_dark: bool)`
  (31 uses), `PerWindowState.os_dark_mode`, `SettingsModal.os_dark_mode` and its public
  methods, and `VisualPreview::from_config` carry the OS preference as a bool, contrary to
  `freminal-state-representation`; 183.C4/C7 code converts to and from `ColorScheme` at the
  seams.
- **Fix when taken up:** read the preference once as `ColorScheme` from `ctx.theme()` in
  `app_impl.rs`, and change every stored or passed value and `active_slug` to take it (about
  110 lines in 10 GUI files plus `freminal-common/src/config.rs` and its tests).
- **Scheduling:** not scheduled; a self-contained refactor.

---

## Activation 2 — Tasks 97, 170, 174–179 (2026-12-13)

Tasks 97, 170 and 174–179 were activated together on 2026-12-13, after Activation 1 merged
(PR #622). Tasks 103 and 141–145 stay enriched stubs; they are not part of this activation.
Recon was seven read-only passes over the code at `8fff5199` (six per-task passes and one
peer survey for Task 170). The seams below come from those passes.

### Branch topology

- **Integration branch:** `v0.13.2-followups`, in worktree
  `/home/fred/GitHub/freminal-v0132b`. It starts at `8fff5199`, "chore: bump version to
  0.13.2-beta.2", on top of `main` at `3bb82186`.
- **Task branches** are cut from the integration branch, each in its own worktree
  (`agents.md`, "Worktrees"), and merge back with `--no-ff` after review. The integration
  branch reaches `main` by one PR.
- **PR scope (maintainer ruling, 2026-12-13):** the PR does not wait for Task 177. Tasks
  97, 170, 174, 175, 176, 178 and 179 go to `main` in the `v0.13.2-followups` PR; Task 177
  continues on `task-177/reflow-image-review` and reaches `main` in a small follow-up PR.
  Tasks 180 and 181 (added during this activation) are stubs and in neither PR.
- Activation 1's rulings R8 (wins must pay for their complexity), R9 (disk stewardship),
  R11 (fuzz findings are fixed in the PR) and R12 (manual testing comes last) carry over
  unchanged.
- **R6 is replaced for Activation 2 (maintainer, 2026-12-13): measurements are taken on the
  desktop.** All baselines come from `maranello`, a Ryzen 9 9950X (32 threads). Each gate
  takes its base and head on this machine in the same session; figures from the laptop
  (Activation 1) must not be compared with them. Every capture records the power profile,
  governor and any frequency cap.

| Lane | Branch                         | Worktree                         | Runs                    |
| ---- | ------------------------------ | -------------------------------- | ----------------------- |
| A    | `task-97/tab-width-overflow`   | `/home/fred/GitHub/freminal-97`  | Now                     |
| B    | `task-170/stale-input-modes`   | `/home/fred/GitHub/freminal-170` | Now                     |
| C    | `task-174/flood-cpu-per-line`  | `/home/fred/GitHub/freminal-174` | Now                     |
| D    | `task-175/reverse-wrap-parity` | `/home/fred/GitHub/freminal-175` | Now                     |
| D    | `task-177/reflow-image-review` | `/home/fred/GitHub/freminal-177` | After 175 merges        |
| E    | `task-176/clipboard-review`    | `/home/fred/GitHub/freminal-176` | Now                     |
| F    | `task-178/nerd-font-picker`    | `/home/fred/GitHub/freminal-178` | Now                     |
| G    | `task-179/wayland-coverage`    | `/home/fred/GitHub/freminal-179` | After 176 merges        |

How the lanes avoid each other:

- **Tasks 175 and 177 share lane D**: both edit `freminal-buffer` and the emulator's
  resize and handler paths. Task 170 also edits `terminal_handler/` (`reset.rs`, `osc.rs`)
  and `state/internal.rs`; Task 175 edits the parser's CUB path and `terminal_handler/mod.rs`
  dispatch. Whichever lands second rebases; the hunks are in different functions.
- **Tasks 97 and 170 both touch `freminal/src/gui/menu.rs`**: 97 owns `show_tab_bar`,
  `show_single_tab`, `tab_frame` and `show_tab_rename_editor`; 170 adds one Edit-menu entry
  only.
- **Task 179 runs after 176**: both may touch `freminal-windowing/tests/wayland_clipboard.rs`.
- **Task 178** owns `font_fallback_index.rs` and `enumerate_monospace_families`; nothing
  else in this activation touches them.

### Verification (every implementation subtask)

Run from inside the task's worktree, through its dev shell (`nix develop . --command …`):

```text
cargo xtask test
cargo clippy --all-targets --all-features -- -D warnings
cargo machete
```

Also, when they apply: `cargo xtask check-windows` (windowing, clipboard, threads, paths),
`cargo xtask lint-markdown` (any `.md`), `cargo deny check` (any dependency change),
`nix develop .#fuzz --command cargo xtask fuzz-replay` (parser, handler or buffer changes).

Standing prohibitions for every implementation subtask: touch only the files in scope; do
not commit (the task lead commits); do not start the next subtask; a bug found outside
scope is reported, not fixed, and becomes a `NNN.CM` entry. Source comments follow
`freminal-source-comments` (no task numbers).

---

### Task 97 — decomposition

**Recon corrections to the stub.**

- Tabs are not fixed width: each tab is as wide as its label, icons, close button and 8 px
  margins (`menu.rs:909` `show_single_tab`, inside `ui.horizontal` at `menu.rs:671`). The
  label is the 13 pt proportional chrome font, not the terminal font.
- Neither OSC titles nor custom names are truncated. Both reach the label through
  `Tab::display_name_for` (`tabs.rs:153`) and egui never elides text in a horizontal layout.
  The bug report's "truncation" is most likely a long title pushing later tabs, their close
  buttons and the `+` button past the panel edge, where they are clipped and unreachable.
- Nothing defines overflow: the row is clipped, and keyboard tab switching does not bring
  the active tab into view.
- Drag-reorder uses `win.last_tab_rects` and assumes every tab is on screen
  (`menu.rs:645`).
- No test renders the real tab bar; the chrome benches use a synthetic one.

**Maintainer rulings (2026-12-13).**

- **R97.1:** widths are in chrome points, scaled by DPI as egui scales everything; terminal
  zoom does not change them.
- **R97.2:** overflow uses a dropdown: tabs that do not fit at the minimum width are listed
  in an "all tabs" menu.
- **R97.3:** the bounds and the overflow behaviour are fixed constants, not config options.
- **R97.4:** long titles are cut at the end with an ellipsis, the same for both title
  kinds, and hovering the tab shows the full title.

**Design (decided at activation).**

- Named constants: `TAB_MIN_WIDTH` and `TAB_MAX_WIDTH`, in points, chosen so the minimum
  shows about 12 and the maximum about 32 average characters of the 13 pt chrome font (the
  exact values are measured from the font in 97.1 and recorded with the constants).
- `available = bar width − "+" button − overflow button (when shown) − separators`.
  Each visible tab gets `clamp(available / n, min, max)`. When `n × min > available`, as
  many tabs as fit at the minimum are shown, always including the active tab, and the rest
  go into the dropdown.
- The tab's icons, close button and margins are reserved inside its width; the label gets
  what is left and is truncated with an ellipsis.
- The `+` button and the overflow button stay outside the tab strip, so they are always
  reachable.
- The rename editor uses the tab's width (never below the minimum).
- Drag-reorder considers only the visible tabs; a tab in the dropdown is reordered by
  dragging after it is selected (it then becomes visible).

#### 97.1 — Pure tab-strip layout

- **Scope:** a new module `freminal/src/gui/tab_strip_layout.rs` (declared in
  `freminal/src/gui/mod.rs`) and its tests.
- **What:** a pure function, for example
  `fn layout_tab_strip(available: f32, tab_count: usize, active: usize, min: f32, max: f32)
  -> TabStripLayout`, returning the per-tab width, which tab indices are visible (a
  contiguous run that contains the active tab), and which are overflowed. Measure the
  constants from the chrome font (the average advance of the 13 pt proportional font) and
  record the measurement in the constants' doc comments.
- **Tests:** equal share between the bounds; clamped at max with few tabs; overflow starts
  exactly when `n × min > available`; the active tab is always visible, at either end and in
  the middle; zero and one tab; a width smaller than one minimum tab.
- **Done (2026-12-13).** `tab_strip_layout.rs` with `layout_tab_strip` and `TabStripLayout`.
  The constants are whole-tab widths: `TAB_MIN_WIDTH` 125 pt and `TAB_MAX_WIDTH` 245 pt.
  They were measured from egui's Ubuntu-Light at 13 pt (5.97 pt average advance), with
  53.6 pt reserved for the frame, the spacing and the close button. That leaves room for
  about 12 and 32 characters. A guard test re-measures the font under both chrome profiles.
  An overflowing strip shows `max(1, floor(available / min))` tabs. The run starts at the
  first tab, or ends at the active tab when the active tab lies past that run.
  18 tests; suite 13770 passed.

#### 97.2 — Render with bounded widths, truncation and tooltip

- **Scope:** `freminal/src/gui/menu.rs` (`show_tab_bar`, `show_single_tab`,
  `show_tab_rename_editor`), `freminal/src/gui/window.rs` if the tab-rect state needs a
  field for overflow, and tests.
- **What:** use 97.1's layout. Each visible tab is allocated its width; the label is a
  truncating label with an end ellipsis; hovering the tab shows the full display name; the
  close button stays visible inside the width. The rename editor takes the tab's width.
  Drag-reorder uses only the visible tabs' rects.
- **Tests:** `ctx.run_ui`-driven tests of the real `show_tab_bar` (the `menu.rs` test
  pattern): a very long OSC title and a very long custom name both produce a tab of the
  same bounded width; the `+` button rect stays inside the panel with many tabs; the close
  button is clickable on a truncated tab.
- **Done (2026-12-13).** The strip is drawn from `tab_strip_plan`, which measures the `+`
  button and the gaps from the live `ui`. The `+` width comes from a hidden sizing pass, and
  each gap is three item spacings because the separator is now drawn one item-spacing wide.
  The layout bounds include the gap. Every tab's outer width equals the layout width in every
  state. The close button is pinned at the right of the tab. The label is a frameless,
  truncating `Button` that fills the room left, and its tooltip always shows the full name.
  The rename editor takes the tab's content width. `last_tab_rects` now pairs each rect with
  its whole-list index. The pure `preview_tab_order` reorders only the visible run.
  Overflowed tabs are not drawn until 97.3. Every input the layout reads is already sampled
  by `TabBarSample` and chrome `size_changed`. 13 new `ctx.run_ui` tests; suite 13784
  passed. One pre-existing drag quirk was found: 97.C1.

#### 97.3 — Overflow dropdown

- **Scope:** `freminal/src/gui/menu.rs` (a new overflow button and its menu, modelled on
  `show_tab_menu`), `freminal/src/gui/actions.rs` if a new `TabBarAction` is needed, and
  tests.
- **What:** when 97.1 reports overflowed tabs, show a button (a chrome icon) at the end of
  the strip, before `+`. Its menu lists every tab with its display name (truncated), the
  active and bell markers, and selecting one switches to it. Keyboard tab switching to an
  overflowed tab makes it visible (97.1 always includes the active tab). Check that opening
  and using the menu requests a frame (`TabBarAction` already does; a new path must too) and
  that `ChromeDamage` sees the change (overflow depends only on tab count and window size,
  which are already sampled).
- **Tests:** the button appears exactly when tabs overflow; selecting an entry switches tab;
  the switched-to tab becomes visible; no overflow button with few tabs.
- **Done (2026-12-13).** Built on 97.C2.
  - The strip is planned with no reserve first. When tabs overflow it is planned again,
    reserving the overflow button (measured in a sizing pass) and one gap. Draw order: tabs,
    overflow button, `+`.
  - The overflow button is a `menu_button` with a new `ChromeIcon::ChevronDown` (`U+F078`)
    and the hover text "All tabs".
  - The menu lists every tab in tab order. Names are truncated at `TAB_MAX_WIDTH`. The active
    entry is drawn selected (`Button::selectable`), and a belled background tab shows the
    bell icon.
  - Choosing a background tab returns `SwitchTo`, which requests a follow-up frame.
  - An open menu ORs into `TabBarPopup`.
  - In review, `TabStripLayout::is_visible` and `overflowed` were removed: they were left
    test-only once the menu lists every tab.
  - Tests: 9 new `ctx.run_ui` tests. Suite: 13798 passed. Commit `1c6a10d6`.

#### 97.4 — Documentation and manual checklist

- **Scope:** `Documents/DESIGN_DECISIONS.md` (a short "Tab Width and Overflow (Task 97)"
  entry: points not cells, the bounds, the dropdown, why constants), and the checklist
  below in this section.
- **Checklist (maintainer, R12):** long OSC title and long custom name truncate alike with
  a tooltip; many tabs overflow into the dropdown; the active tab is always visible; drag
  reorder still works; `+` and close are always clickable; tab bar at the bottom.
- **Done (2026-12-13).** "Tab Width and Overflow (Task 97)" added to `DESIGN_DECISIONS.md`.
  The checklist above is for the maintainer's manual run (R12); it has not been run.

#### 97.5 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `97.CN` entry.

#### 97.6 — Browser-style tab drag (maintainer feedback, 2026-12-13)

- **Why:** on a preview build (`c4009d24`), a drag gave no feedback: you click, drag, and at
  some point two tabs swap. That felt "more right" on `main` before 97.C1, but the maintainer
  ruled that neither is right. The drag should behave like a modern browser's.
- **Scope:** the drag parts of `show_tab_bar`, `show_single_tab` and `show_tab_label`, plus
  new pure helpers (a small module if it carries the gap/slot model); `window.rs` drag state;
  tests.
- **What:**
  - When a drag starts, the dragged tab floats and follows the pointer horizontally. It is
    drawn above the strip and clamped to it.
  - Its original slot is shown as an empty gap.
  - When the pointer crosses into a neighbouring slot, that neighbour moves into the gap,
    with a short slide (`animate_value`), so the gap is always under the pointer.
  - Releasing drops the tab into the gap with one `Reorder`.
  - The behaviour for Escape and for a release outside the strip is decided in the
    implementation, recorded here and tested.
  - Overflow, the dropdown, close and `+` stay reachable. Every frame of a drag repaints
    (`freminal-damage-model`). The cursor is the grabbing hand while dragging
    (`freminal-cursor-affordances`). The 97.C2 popup tracking is kept.
  - Check again whether 97.C1's crossing rule still applies and record the answer here.
- **Tests:** pure functions for the gap position and the slot offsets, given the pointer x and
  the slot rects; `ctx.run_ui` tests for start, cross, release and cancel. The existing
  reorder tests stay green.
- **Done (2026-12-13).**
  - The pure model lives in `tab_drag.rs`: `Slots`, `floating_left`, `gap_slot` and
    `slot_of`. `TabDrag` freezes the run and the slot geometry at pickup.
  - The floating tab's centre decides the gap, which moves at the midpoint between two slot
    centres. 97.C1's pointer-versus-centre rule is superseded, and `preview_tab_order` and
    `last_tab_rects` are gone.
  - Neighbours slide into place with `animate_value_with_time` (0.1 s), snapped at pickup.
  - A release anywhere drops the tab into the gap: one `Reorder` with whole-list indices.
    Escape cancels. A stale drag cancels when the button is no longer held or the strip
    changed.
  - Damage: `TabBarDragState::Dragging` is ORed into `ui_overlay_open`. That forces `Full`
    and suppresses terminal input during the drag. It also takes part in `PopupPresence`
    (`OpenPopup::TabBarDrag`), so the frame after the drag is presented.
  - Cursor: `Grabbing` through `HoverAffordance::draggable()`. The terminal pane's cursor
    write now abstains while `ui_overlay_open`, in `terminal/widget.rs`, a one-condition
    scope extension that was accepted. The pane suppresses its input then, so its own icon
    would be untruthful.
  - Tests: 15 pure, 14 `ctx.run_ui`, and damage tests. The five `preview_order_*` tests were
    removed together with the function. Suite: 13854 passed; `check-windows` clean.

#### 97.7 — Dropdown entries truncate too early (maintainer feedback, 2026-12-13)

- **Why:** the overflow dropdown cuts names off even when there is plenty of room to their
  right.
- **Scope:** `show_overflow_menu` / `show_overflow_entries` in `menu.rs`, a named constant, and
  tests.
- **What:** entries use the menu's full width and truncate only at the menu's maximum width.
  That maximum is a named constant wider than `TAB_MAX_WIDTH`, bounded by the window width.
  The full name shows on hover when an entry is truncated.
- **Tests:** a name narrower than the menu is not truncated; a name wider than the maximum is
  truncated, and hovering it shows the full name.
- **Done (2026-12-13).**
  - Cause: the menu content was fixed at `TAB_MAX_WIDTH`, which is a whole-tab width, so names
    were cut at about 35 characters.
  - The menu is now as wide as its widest uncut entry, measured in a sizing pass. The width is
    held between `TAB_MAX_WIDTH` and `OVERFLOW_MENU_MAX_WIDTH` (415 pt, re-measured to 400 pt in the final review; about 64 characters,
    with a guard test that measures it again), and limited by the screen.
  - Entries fill the menu. Only a cut entry gets the full-name tooltip, which reports
    `TabBarTooltip::MayShow`.
  - Tests: 5 new `ctx.run_ui` tests and the guard test. Suite: 13827 passed.

#### 97.8 — Tab bar per-frame cost (maintainer ruling, 2026-12-13)

- **Why:** first-review finding R14. `show_tab_bar` now runs 1–3 hidden sizing passes every
  frame, and nobody has measured what that costs. The chrome benches draw a synthetic tab bar
  because the real one was out of their reach.
- **Scope:** a benchmark that drives the real `show_tab_bar`, through the smallest seam that
  keeps production visibility unchanged (the `#[doc(hidden)]` `window_bench` fixture). Also
  its registration in the `freminal-bench-table` skill.
- **Rows:** few tabs; many tabs overflowing; long titles; a frame mid-drag. Drag inputs are
  synthetic pointer events, so the same bench also drives the drag that predates this task.
- **Gate:** the orchestrator captures in a quiet slot, against base `4fb68b9b` with only the
  seam applied if the bench cannot compile on the base itself. The task lead stops at "ready
  for gate".
- **Done (2026-12-13).**
  - Seam: a new `#[doc(hidden)] pub mod tab_bar_bench` (`TabBarFixture`) under `gui`. It
    drives the real `show_tab_bar` in a top panel and drops its return value, so the same
    bench text compiles on the base with only the seam applied.
  - Bench: `freminal/benches/tab_bar_bench.rs`, group `tab_bar`, registered in
    `freminal-bench-table`. One iteration is `run_ui` plus `tessellate`.
  - Gate: run by the orchestrator on maranello (9950X, performance profile, quiet checks,
    two interleaved passes). Base was `4fb68b9b` plus the seam and bench only; head was
    `38a10fc9` plus 97.8. The head runs varied between passes, so the numbers are ranges:

    | Bench ID                | Base (µs)   | Head (µs)   | Change           |
    | ----------------------- | ----------- | ----------- | ---------------- |
    | `tab_bar/few_tabs/4`    | 18.1–18.3   | 24.2–24.3   | +32.4% / +33.7%  |
    | `tab_bar/overflow/40`   | 105.0–106.1 | 45.8–67.8   | −36.1% / −56.4%  |
    | `tab_bar/long_titles/8` | 24.0–24.6   | 43.4–63.1   | +80.5% / +156.5% |
    | `tab_bar/mid_drag/8`    | 32.3–33.3   | 42.2–62.0   | +30.6% / +86.3%  |

  - The increase is over the gate. The maintainer accepted it (2026-12-13): the worst case is
    about 60 µs per drawn chrome frame, under 1% of a 144 Hz frame. Overflow got faster
    because only the shown tabs are drawn.

#### Task 97 final review (2026-12-13)

A second `reviewer` pass over `4fb68b9b..HEAD`, after 97.6 and 97.7. Every finding is fixed:

- **R1, blocking.** The drop frame reported `Idle` although it still drew the drag. Any frame
  that drew the drag now reports `Dragging`, so the frame after a release presents.
- **R2.** `TabDrag` records the run's `TabId`s, and the drag cancels when they change.
- **R3.** The overflow menu's scroll room is measured from the button's rect, so it also works
  with a bottom bar.
- **R4.** `DESIGN_DECISIONS.md` now covers the sticky run, the menu width, tooltip damage and
  the drop frame.
- **R5.** The damage tests model the real release sequence.
- **R6.** The cut tolerance is a named constant.
- **R7.** The menu-max guard measures the production entry. The constant was re-picked as
  400 pt (63.7 characters).
- **R8 and R9.** The test helpers and the menu-width test are exact.
- **R10.** The module doc is in the past tense.
- **R11.** This plan's 97.C4 note marks R6 as superseded.
- **R12.** The `TabBarTooltip` doc states the cost of the whole hover.

Suite: 13857 passed; `check-windows` clean.

#### Task 97 third review (2026-12-13)

A third `reviewer` pass over `93ce998a` and how it interacts with `c68a22d7` found nothing
blocking. Every finding is fixed:

- **R1.** A cancelled drag now keeps the pointer until the button comes up
  (`CancelledPress::Held`). The bar keeps reporting `Dragging`, so the rest of the press never
  reaches the terminal.
- **R2.** `Grabbing` is written in one place, on every frame that drew a live drag, the drop
  frame included.
- **R3.** The overflow menu's height leaves a one-pixel margin.
- **R4.** The cancel wording is corrected in the code and in `DESIGN_DECISIONS.md`.
- **R5.** A comment pins egui's rule that a drag never starts on a release frame.
- **R6.** The test fixture is consistent.
- **R7.** The bottom-bar test state resets through a guard.

Suite: 13857 passed; `check-windows` clean.

#### Task 97 cleanup entries

- **97.C1 — a drag moves the tab before the pointer leaves it.**
  - _Found:_ during 97.2. The behaviour is older than this task.
  - _Impact:_ the drop-slot rule in `preview_tab_order`, inherited from the old
    `show_tab_bar`, counts the dragged tab's own rect. Dragging a tab right past its own
    centre already previews it one slot to the right, while the pointer is still over the
    tab itself.
  - _Fix:_ leave the dragged tab's rect out of the slot hit-test, so that crossing a
    neighbour's centre decides the slot.
  - _Verification:_ a `preview_tab_order` unit test in which the pointer is on the right half
    of the dragged tab and the order does not change, plus the existing drag tests.
  - _Scheduled:_ this task, after 97.3 and before 97.5.
  - _Done (2026-12-13):_ `preview_tab_order` leaves the dragged tab's rect out; the slot is the
    number of other shown tabs whose centre is left of the pointer. Two new unit tests; suite
    13800 passed.
- **97.C2 — popups opened from the tab bar are not tracked as chrome popups.**
  - _Found:_ during 97.3 recon, while checking the "a new path must request a frame and be
    seen by `ChromeDamage`" requirement. The behaviour is older than this task: the tab
    label's right-click `context_menu` already has it.
  - _Impact:_
    - Menu-bar dropdowns report `any_menu_open`. That feeds `MenuDropdown` /
      `PopupPresence`, which makes the closing frame present in full. It also feeds
      `ui_overlay_open`, which forces a `Full` present and suppresses terminal input under
      the popup.
    - `show_tab_bar` reports nothing. A popup from the tab bar (the context menu today, the
      overflow menu in 97.3) can therefore present only partially while hovered. It can stay
      on screen after it closes, and the terminal under it stays interactive.
  - _Fix:_ `show_tab_bar` reports whether one of its popups is open, alongside its
    `TabBarAction`. A new `OpenPopup` variant for the tab bar's popup is fed into
    `PopupPresence`, and the same signal is ORed into `ui_overlay_open`, following the
    `MenuDropdown` pattern. Scope: `menu.rs` (the tab-bar functions), `chrome_damage.rs`,
    `app_impl.rs` (the tab-bar call site, the popup and overlay inputs) and `mod.rs`.
  - _Verification:_
    - `show_tab_bar` reports the context menu as open while it is open.
    - The popup-presence change is seen on the frames that open and close it.
    - The existing chrome-damage tests still pass.
  - _Scheduled:_ this task, before 97.3, which builds on it.
  - _Done (2026-12-13):_
    - `show_tab_bar` returns `TabBarOutput { action, popup }`, with
      `TabBarPopup::{Open, Closed}` and an `either` fold.
    - `OpenPopup::TabBarMenu` feeds `PopupPresence` (`refill` / `still_open` / `sample`), and
      the same value is ORed into `ui_overlay_open`.
    - `window_bench.rs` gained the new field in its `ChromeSignalInputs` literal. It had to:
      the literal would not compile without it.
    - Tests:
      - a real `show_tab_bar` secondary-click test;
      - three `chrome_damage` tests;
      - the close-frame-presents test in `app_impl`;
      - the extended shortcut and agreement tests.
    - Suite: 13789 passed.
- **97.C3 — tab-bar tooltips are not classified for damage.**
  - _Found:_ in the 97.5 review (R1).
  - _Impact:_
    - 97.2 added the tab label's full-name tooltip and 97.3 added the overflow button's "All
      tabs" tooltip. Both paint outside the tab bar's rect, over the terminal band.
    - egui shows a tooltip only once the pointer has been still for a moment. At that point
      nothing in `ChromeSignals` or `FrameDamageInputs` has changed, so the tooltip can fail
      to reach the screen, or leave a stale fragment behind when it goes.
    - The pane URL tooltip (`hover_tooltip_active`) and the search overlay
      (`SearchOverlaySafety::TooltipMayEscape`) already handle this hazard.
  - _Fix:_
    - The tab bar reports a hover that can raise a tooltip as a named state alongside
      `TabBarPopup`.
    - That state forces a `Full` present while the tooltip may be up (classification
      BOUNDABLE-WITH-WORK: the tooltip's rect is not recorded). It also takes part in
      `PopupPresence`, so the frame that removes the tooltip is presented.
    - Scope: the tab-bar functions in `menu.rs`, `chrome_damage.rs`, `app_impl.rs` (the
      tab-bar call site and the chrome inputs), and `mod.rs` for `TabBarOutput`.
  - _Verification:_ a test in `chrome_damage` / `app_impl` that the hover state forces a
    present, plus the closing frame; a `ctx.run_ui` test that hovering a tab label reports
    it.
  - _Scheduled:_ this task, as a fix of the 97.5 review.
  - _Done (2026-12-13):_ added `TabBarTooltip::{MayShow, Idle}`, reported by `show_tab_bar`
    while a label or the overflow button is hovered.
    - Like the pane URL tooltip, it ORs into `foreground_overlay_open`, which forces `Full`.
    - Its end is presented through `PopupPresence` (`OpenPopup::TabBarTooltip`).
    - It is left out of `ui_overlay_open`: a tooltip takes no input.
    - `window_bench.rs` gained the field in its literal; it had to.
    - 6 new or extended tests. Suite: 13821 passed.
- **97.C4 — clicking within an offset run moves the strip.**
  - _Found:_ in the 97.5 review (R2).
  - _Impact:_
    - `layout_tab_strip` keeps no memory of the previous run: when the active tab lies past
      the first run, the run ends at it. So clicking a shown tab inside an offset run moves
      the strip under the pointer.
    - A double-click on a background tab in such a run renames a different tab, because the
      second click lands on whichever tab took the slot.
  - _Fix:_ the run is sticky. `layout_tab_strip` takes the previous run's start as a hint,
    kept in `PerWindowState`. It keeps the hint while the run still contains the active tab
    and fits. Otherwise it scrolls the run by the smallest amount that brings the active tab
    in. This stays within R97.2 and the Design ("a contiguous run that always contains the
    active tab").
  - _Verification:_ pure tests that the run stays put when the active tab moves inside it, and
    scrolls minimally when the active tab leaves it; a `ctx.run_ui` double-click test on a
    background tab in an offset run returning `BeginRename` for that tab.
  - _Scheduled:_ this task, as a fix of the 97.5 review.
  - _Done (2026-12-13):_ committed with the other review fixes (R2–R12).
    - The layout takes `start_hint`, with `PerWindowState::tab_strip_start` as the hint. The
      start is frozen during a drag.
    - Six pure tests and three `ctx.run_ui` tests. The double-click test alone cannot tell the
      old behaviour from the new: tab widget ids are now stable, so egui sends the second click
      to the same tab either way. The single-click and least-move tests catch a regression.
    - The same commit carries the other review fixes:
      - R3: the overflow menu scrolls.
      - R4: the icon and label rows are clipped to the tab, which fixes a real overgrowth.
      - R5: a stale drag is cancelled.
      - R6: `TabDragEnd` replaces the drag bool (superseded by 97.6, which removed the type).
      - R7: `TabFacts`, `TabEditState` and `TabLabelStyle`, so the `#[allow]` is gone.
      - R8, R9: the docs.
      - R10: each tab draws under a stable scope id.
      - R11: no panicking slices.
      - R12: `fits` is clamped below the tab count.
    - Scope deviation: a one-line field initialiser in `app_impl.rs` (accepted).
    - Suite: 13815 passed.

- **97.C5 — the first tab's close button is not vertically centred.**
  - _Found:_ the maintainer, testing the `93ce998a` preview.
  - _Impact:_ on the first tab in the row, the close "x" sits near the top-right of the tab.
    On every other tab it is centred.
  - _Fix:_ find why the first tab's layout differs: row height or vertical alignment not yet
    known when it is laid out, or a different inner rect. Lay every tab out the same way.
  - _Verification:_ a `ctx.run_ui` test, written failing first, that the close button's rect is
    vertically centred in the tab rect, for the first tab and a later one, over at least two
    frames.
  - _Scheduled:_ this task, after the third review's fixes and before 97.8.
  - _Done (2026-12-13):_
    - Cause: in the horizontal row the first tab is laid out before the row has grown to a
      tab's height. Its right-to-left, centre-aligned content row therefore centred the close
      button in a shorter area, 2.5 pt above where it sits on the other tabs.
    - Fix: `set_min_height(interact_size.y)` on the tab's content area. Tab geometry is
      unchanged.
    - Tests: two `ctx.run_ui` tests over three frames, both chrome profiles and top, top-panel
      and bottom bars. The cross-tab test failed before the fix; the drag-frame test is a guard.
    - Suite: 13859 passed.
- **97.C6 — the floating tab's look (maintainer ruling, 2026-12-13).**
  - _Found:_ the maintainer, testing the `93ce998a` preview.
  - _Impact:_ the dragged tab is drawn translucent, so an inactive tab dragged over the bar has
    the wrong contrast. Its hover fill also changes or disappears once the drag starts.
  - _Fix:_ the floating tab is drawn fully opaque. An inactive tab keeps the hovered-inactive
    fill for the whole drag. The active tab keeps its active look.
  - _Verification:_ across the drag frames, the floating tab's fill is opaque. For an inactive
    tab it equals the hovered-inactive fill, and for the active tab the active fill.
  - _Scheduled:_ this task, with 97.C5, before the next preview stop.
  - _Done (2026-12-13):_
    - The translucent ghost is gone. `tab_frame` takes a named `TabLook::{Active, Hovered,
      Idle}` and a `TabBellDot`, and its bool allow is removed.
    - The floating tab is `Hovered` for a background tab and `Active` for the active one, on
      every drag frame, with no bell tint.
    - Tests: three `ctx.run_ui` tests over four drag frames, on and off the bar. They failed
      before the fix.
    - Suite: 13862 passed.

- **97.C7 — the tooltip stays up during a drag.**
  - _Found:_ the maintainer, testing the `38a10fc9` preview.
  - _Impact:_ if you hover a tab until its full-name tooltip appears and then start dragging
    it, the tooltip stays on screen for the whole drag.
  - _Fix:_ the tooltip goes as soon as a drag starts and does not come back while dragging.
    The frame on which it disappears still presents (the 97.C3 path).
  - _Verification:_ a `ctx.run_ui` test, failing first: the tooltip is shown, then the drag
    starts, and no drag frame paints a tooltip.
  - _Scheduled:_ this task, before the next preview stop.
  - _Done (2026-12-13):_
    - Cause: egui keeps an open tooltip while the pointer stays inside the widget's rect,
      and during a drag that rect follows the floating tab.
    - Fix: the label attaches no tooltip, and reports no `MayShow`, while it is dragged or on
      the frame its drag stops. egui then closes the tooltip.
    - The frame it disappears on is a `Dragging` frame, so it presents in full.
    - Test: one `ctx.run_ui` test, which failed first. Suite: 13868 passed.
- **97.C8 — a neighbour takes the hover look during a drag.**
  - _Found:_ the maintainer, testing the `38a10fc9` preview.
  - _Impact:_ while dragging, the tab under the floating tab (the neighbour about to slide)
    takes the hovered fill.
  - _Fix:_ during a drag, no tab other than the floating one shows a hover look. Neighbours
    keep their inactive or active look while they slide.
  - _Verification:_ a `ctx.run_ui` test, failing first: during a drag, the fill of the tab
    under the pointer equals its non-hovered fill.
  - _Scheduled:_ this task, before the next preview stop.
  - _Done (2026-12-13):_
    - Cause: each tab took its hover look from `rect_contains_pointer`, which also holds for
      the neighbour under the floating tab.
    - Fix: `TabEditState` carries `TabHover::{Allowed, Withheld}`. It is `Withheld` in the
      dragged strip, and while a cancelled press is held. The floating tab keeps its 97.C6
      look.
    - Tests: three `ctx.run_ui` tests, two of which failed first. Suite: 13871 passed.
- **97.C9 — a release is reported without its press (found in the PR #625 review round).**
  - _Where:_ `freminal/src/gui/terminal/input.rs` (about 1781–1841) and the encoder in
    `freminal/src/gui/mouse.rs` (about 277–318).
  - _Impact:_ a press on chrome that opens no overlay (a toast, an empty part of the menu
    bar), released inside the terminal, sends the application a mouse release with no press
    before it. This predates Task 97; tab drags are covered because they open an overlay.
  - _Fix (candidate):_ track, per pane, which presses were reported, and report a release only
    for one of them.
  - _Scheduled:_ next session, maintainer to rule.
- **97.C10 — SGR encoding of motion with no button held (unverified).**
  - _Where:_ `encode_x11_mouse_button` in `freminal/src/gui/mouse.rs` (about 588–623).
  - _Impact:_ under all-motion tracking with SGR encoding, motion with no button held may be
    sent as `CSI < 32 ; x ; y m`, where xterm sends `CSI < 35 ; x ; y M` (button 3 plus the
    motion bit, final `M`). Not yet checked against xterm's source or ctlseqs, and no test
    pins the bytes. Predates this work.
  - _Fix:_ check xterm first, then a failing test and the fix if it differs.
  - _Scheduled:_ next session.

---

### Task 170 — decomposition

**Recon (current code).**

- Input-reporting state is split: `TerminalModes` (`freminal-common/src/buffer_states/mode.rs`,
  owned by `TerminalState`) holds mouse tracking and encoding, focus reporting, bracketed
  paste, DECCKM, keypad and DECBKM; `TerminalHandler` holds `modify_other_keys_level`,
  `application_escape_key` (`?7727`), `in_band_resize_enabled` (`?2048`) and the per-screen
  `kitty_keyboard_stack`.
- RIS resets both halves (`reset.rs`, `state/internal.rs` `apply_state_reset`). DECSTR
  leaves mouse, focus and bracketed paste alone, per VT510.
- The held-pane gate (`encode_modes_for_pane`, `effective_mouse_tracking`) covers only the
  kitty flags and mouse tracking. No shared "input-reporting mode set" exists.
- Trusted OSC 133 D is parsed only with `freminal=1;fid=` and handled in
  `handle_osc_ftcs`; `buffer.finish_command_block(code, fid)` returns `None` when no open
  block has that fid. Nothing replies to the application on D or on RIS.
- There is no "Reset terminal" `KeyAction`.

**Peer survey (2026-12-13).** WezTerm, Ghostty and kitty reset no modes on any shell
marker, and their bundled shell integrations emit no reset at the prompt. Ghostty and kitty
closed the same bug as expected behaviour and point to a reset keybind (kitty's default is
`ctrl+shift+delete`); kitty's `kitten ssh` saves and restores modes around `ssh`. None of
them resets bracketed paste, DECBKM or alternate scroll short of a full reset. Fix B
therefore goes beyond the peers, which is why it is a toggle.

**Maintainer rulings (2026-12-13).**

- **R170.1:** take B (emulator-side reset on a trusted OSC 133 D) and D (a "Reset terminal"
  action). A (prompt-hook reset in the scripts) and C (foreground process group tracking)
  are not taken; E stays with Task 86.
- **R170.2:** the reset set is the core six only: mouse tracking and mouse encoding, focus
  reporting `?1004`, both kitty keyboard stacks, modifyOtherKeys, in-band resize `?2048`,
  and application escape key `?7727`. Not bracketed paste, DECCKM, keypad, DECBKM or
  alternate scroll.
- **R170.3:** B fires only on a trusted D that closes an open command block
  (`finish_command_block` returned `Some`).
- **R170.4:** the same named set drives the held-pane GUI gate, so the two cannot drift.
- **R170.5:** B is a user option, on by default; off keeps today's behaviour.
- **R170.6:** "Reset terminal" defaults to `Ctrl+Shift+Delete` and also gets a menu entry.

**Design (decided at activation).**

- The option: `[shell_integration] reset_input_modes_on_command_end = true` (a TOML bool,
  which `freminal-state-representation` allows). It reaches the PTY thread as a named enum,
  `CommandEndModeReset::{Enabled, Disabled}`, on `HostCapabilities`, exactly as
  `ClipboardRead` does, so hot-apply reuses the existing capabilities path.
- One named operation, `InputReportingReset`, with two halves that are always called
  together: a handler half (modifyOtherKeys, `?7727`, `?2048`, both kitty stacks) and a
  `TerminalState` half (mouse tracking, mouse encoding, `?1004`). B calls it from
  `TerminalState::sync_mode_flags` on the `Ftcs(CommandFinished)` output, after the handler
  reported that the D closed a block, and only when the capability is `Enabled`. The hook
  runs at every tmux passthrough depth, as `sync_mode_flags` already does.
- The reset writes nothing back to the application (`freminal-reply-path` is not engaged).
  Trust (`freminal-trust-boundary`): the `fid` filters foreign emitters but does not
  authenticate; a spoofed D can only move modes toward their defaults, which any program can
  already do with `?1000l`. That reasoning goes in the code comment.
- D: `KeyAction::ResetTerminal`, which sends a new `InputEvent::ResetTerminal`; the PTY
  consumer feeds `ESC c` through `handle_incoming_data`, so it is exactly RIS (both halves,
  in stream order) with no new reset entry point.

#### 170.1 — The shared input-reporting reset set

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/reset.rs` (or a new sibling
  module if `reset.rs` would mix concepts; `freminal-module-cohesion`),
  `freminal-terminal-emulator/src/state/internal.rs`, `freminal/src/gui/terminal/key_input.rs`
  (`encode_modes_for_pane`), `freminal/src/gui/terminal/input.rs`
  (`effective_mouse_tracking`), and tests.
- **What:** the two halves of `InputReportingReset`, each covering exactly the R170.2 set,
  plus one public description of the set the GUI gate uses, so a held pane encodes with
  modifyOtherKeys 0, `?7727` off, no kitty flags and no mouse tracking or encoding. No
  caller of the emulator halves yet (170.3 adds it); the GUI gate change lands here.
- **Tests:** each half resets exactly its fields and nothing else (bracketed paste, DECCKM,
  keypad, DECBKM and alternate scroll survive); both kitty stacks are cleared; the held-pane
  encoder now zeroes modifyOtherKeys and `?7727`; the existing held-pane tests stay green.
- **Done (2026-12-13), committed together with 170.3** (deviation, accepted: alone, the
  emulator halves would have no caller and fail `-D warnings`). The set lives in
  `terminal_handler/input_reporting_reset.rs`: the public `InputReportingReset` description
  (mouse consts, `neutralise_encode_modes`) that the held-pane gate in
  `encode_modes_for_pane` and `effective_mouse_tracking` now reads, the `TerminalModes` half
  and the handler half. `TerminalState::reset_input_reporting` is the only caller of both.
  The held-pane mouse branch has no direct unit test (a local in a very long function); it
  reads the same tested constant.

#### 170.2 — Config option and capability

- **Scope:** `freminal-common/src/config.rs` (`ShellIntegrationConfig`, `ConfigPartial`,
  `apply_partial`, the partial-merge guard test), `freminal-common/src/host_capabilities.rs`
  (`CommandEndModeReset`), the code that builds `HostCapabilities` from the config,
  `config_example.toml`, `nix/home-manager-module.nix`, `freminal/src/gui/settings.rs` (a
  checkbox on the shell-integration settings), and tests.
- **What:** follow `freminal-config-options` item by item. The option is not visual, so no
  `VisualPreview` field.
- **Tests:** round trip, defaults (on), partial merge, and the config-to-capability wiring
  including hot-apply.
- **Done (2026-12-13).** `reset_input_modes_on_command_end` (default on) on
  `ShellIntegrationConfig`, `CommandEndModeReset` (default `Disabled`, the conservative
  `HostCapabilities` answer) resolved in `gui/host_capabilities.rs`, the example config, the
  Nix module and a Settings checkbox. Hot-apply reuses `broadcast_config_host_capabilities`.
  Two test-only `HostCapabilities` literals (`tests/osc99_query.rs`, the `terminal_state` fuzz
  target) gained the field. Landed before 170.1 (no dependency). 13760 tests pass.

#### 170.3 — Reset on a trusted D that closes a block

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/osc.rs` (`handle_osc_ftcs`
  reports whether the D closed a block), `freminal-terminal-emulator/src/state/internal.rs`
  (`sync_mode_flags`), and tests (`freminal-terminal-emulator/tests/reset_table.rs` is the
  natural home for the end-to-end cases).
- **What:** the B hook described above.
- **Tests:** after `?1003h ?1006h ?1004h CSI > 1 u CSI > 4;2 m ?2048h ?7727h`, a trusted D
  that closes an open block resets all six; bracketed paste and DECCKM survive; an untagged
  D, a D with an unknown fid and the first-prompt D (no open block) reset nothing; with the
  capability `Disabled` nothing resets; the same through tmux passthrough; no bytes are
  written to the PTY.
- **Done (2026-12-13), with 170.1.** `handle_osc_ftcs` records a `CommandBlockClosure` on
  every D; the new `Ftcs(CommandFinished)` arm of `sync_mode_flags` takes it and resets the
  set when it is `Closed` and the capability is `Enabled`, at every tmux depth, writing
  nothing. 12 end-to-end tests in `tests/command_end_mode_reset.rs` (7 failed before the
  hook). 13788 tests pass; fuzz-replay ok. Benchmark gate passed (9950X, two interleaved
  passes, base `146ad14a`, no row over 5% in both): `seq_200_burst` +3.2%/+3.8%,
  `flood_pipeline/seq_batch64` +1.0%/+0.9%, `seq_batch1` +1.6%/−0.0%,
  `bench_handle_incoming_data` −3.2%..+0.5%, `bench_parse_bursty` −0.9%/−0.6%,
  `bench_parse_cup_writes` −1.9%/−0.5%, `render_terminal_text` −5.0%..+3.7% (single pass),
  `render_terminal_text_bursty` −0.5%/+0.8% (direct runs).
- **R170.3 refined (2026-12-13, PR #625 review):** scrollback eviction prunes an open block
  whose prompt row left the scrollback, so a command whose output outgrew the scrollback had
  no block for its D and skipped the reset. A D now also counts as closing when its `fid` is
  the running command's (remembered from its trusted C, cleared by A, by that D and by RIS).
  The first-prompt D and a D with any other `fid` still reset nothing.

#### 170.4 — "Reset terminal" action

- **Scope:** `freminal-common/src/keybindings.rs` (variant, name, label, `ALL`, `FromStr`,
  default `Ctrl+Shift+Delete`, the binding-count test), the `InputEvent` definition,
  `freminal/src/gui/terminal/input.rs` (`dispatch_binding_action`), `freminal/src/gui/pty.rs`
  (consumer handling and `input_event_needs_repaint`), `freminal/src/gui/actions.rs` (the
  deferred-action lists and their test), `freminal/src/gui/menu.rs` (one Edit-menu entry
  only), `config_example.toml`, and tests.
- **What:** the BindingMap ritual (`freminal-architecture`). First check that
  `Ctrl+Shift+Delete` collides with no existing default; stop and report if it does.
- **Tests:** the binding parses and dispatches; the consumer resets every mode RIS resets
  (both halves); the menu entry sends the same event; the count test updated.
- **Done (2026-12-13).** `KeyAction::ResetTerminal` (`reset_terminal`, `Ctrl+Shift+Delete`,
  no collision), `InputEvent::ResetTerminal`, one sender `request_terminal_reset` shared by
  the key and the Edit-menu entry, and the consumer feeding `ESC c` through
  `handle_incoming_data`. Review addition: a held pane (child ended) ignores the request,
  because RIS would erase its exit notice and its modes are already gated off. The request
  arms the idle tick (RIS can discard scrollback). Found in review: 170.C1, 170.C2.
  13768 tests pass.

#### 170.5 — Documentation

- **Scope:** `Documents/ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md` (the
  OSC 133 D row and headers; `freminal-escape-sequence-docs`),
  `Documents/SUPPORTED_CONTROL_CODES.md` (OSC 133 rows), `Documents/DESIGN_DECISIONS.md`
  (the "Shell Integration Architecture" entry: the reset on D, why the set, the peer survey,
  the toggle), `shell-integration/README.md` (one line on the emulator-side reset), and
  `cargo xtask lint-markdown`.
- **Done (2026-12-13).** OSC 133 D rows and a reset paragraph in the coverage and supported
  docs, header bumps in both escape-sequence docs (no gap row changed), a "Input-reporting
  reset on command end" subsection under "Shell Integration Architecture", and a short
  README paragraph. The shell-integration version marker is not bumped: no script behaviour
  changed (the README is documentation only).

#### 170.6 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `170.CN` entry.

- **Done (2026-12-13).** No blocking findings; dispositions:
  - R1 (should-fix): Reset Terminal did nothing in VT52 mode and dispatched a truncated
    OSC/DCS/APC (a cut-off OSC 52 wrote the clipboard). Fixed: the consumer now feeds
    `CAN CAN ESC < ESC c` (still one RIS path through the stream; a deviation from the design's
    bare `ESC c`, documented in `DESIGN_DECISIONS.md`), with tests per parser state that fail
    on the old bytes. Found while fixing: 170.C3.
  - R2 (should-fix): the `terminal_state` fuzz target ran with the reset `Disabled`. Fixed:
    `Enabled`, as the default config has it.
  - R3 (nit): comment on why an ignored request still repaints. Fixed.
  - R4 (nit): no visible feedback when a held pane ignores the request. 170.C4.
  - R5 (nit): `InputReportingReset` is now `struct InputReportingReset(Infallible)` (an empty
    enum fails `clippy::empty_enums`).
  - R6 (nit): the held-pane mouse branch has no direct test. The mouse-encoding half is
    unobservable (no tracking means no report); the tracking half is covered by the existing
    held-pane input tests and the shared, tested constant. No change.
  - R7 (nit): stale "command-block UI not yet implemented" in `ESCAPE_SEQUENCE_COVERAGE.md`:
    fixed there, and in its summary row and "Remaining Gaps" list.
  13792 tests pass; fuzz-replay ok.
- **170.C3 — CSI does not cancel on CAN/SUB.** Surface: 170.6 R1 fix. freminal's CSI state
  executes CAN/SUB as C0 controls and continues the sequence; the DEC VT100/VT500 behaviour
  (and xterm's) is that CAN/SUB abort a control sequence in progress. Impact: a CAN inside a
  CSI does not cancel it (the reset is unaffected: its next ESC aborts the CSI). Scope: the CSI
  states of the ANSI parser, tests, escape-sequence docs. Approach: confirm the exact semantics
  in the VT510 / DEC STD 070 text (including whether SUB displays the error character), then
  abort and return to ground. Verification: parser tests, fuzz-replay, the parser benchmark
  gate. Scheduling: a later version (v0.13.3 activation), as a parser-conformance change that
  needs its own spec check and benchmark gate.
- **170.C4 — no feedback when a held pane ignores Reset Terminal.** Surface: 170.6 R4. Only a
  debug log. Approach: a freminal toast (`freminal-toast-options`), if wanted. Scheduling:
  v0.14.0 activation, with the other UX polish.

#### Task 170 cleanup entries

- **170.C1 — GUI-originated emulator changes are not in FREC recordings.** Surface: 170.4
  review. `InputEvent::ResetTerminal` (new) and `InputEvent::ClearScrollback` (existing)
  change emulator state on the PTY thread without any FREC event, so a recording that spans
  either no longer explains the screen that follows. Scope of fix: a FREC event for each (or
  one "user action" event), `Documents/FREC_FORMAT.md`, `sequence_decoder.py`. Approach: emit
  at the consumer arms in `freminal/src/gui/pty.rs`, as `PaneResize` is emitted. Verification:
  a recording test that the event appears, and the decoder prints it. Scheduling: a later
  version (v0.14.0 activation), because it is a recording-format change that needs its own
  decision and is pre-existing for `ClearScrollback`, not part of the stale-modes fix.
- **170.C2 — the config fuzz dictionary lacks `reset_terminal`.** Surface: 170.4.
  `fuzz/dict/config_toml.dict` lists keybinding action names; the new one is missing. Scope:
  that file only. Verification: `fuzz-replay`. Scheduling: this task, after 170.4.
  **Done (2026-12-13):** `reset_terminal` and the 170.2 key `reset_input_modes_on_command_end`
  (also missing) added.

---

### Task 174 — decomposition

**Recon.** The runner (`assets/profiling/parity/`) starts the workload before warm-up and
measures exactly `capture_collectors` (`run-matrix.sh:453`). The sample CSV
(`SAMPLE_CSV_HEADER`) has a nominal `wall_seconds`; `summarize.py` reduces every sample to
task-clock ms/s with a 0.5 ms/s materiality floor. Thread names are `freminal-pty-re…`,
`freminal-pty-co…` and the GUI main thread (15-character `comm`). Nothing reports read
sizes today; the reader reads at most 4096 bytes and the consumer drains up to 65 chunks.

**Maintainer rulings (2026-12-13).**

- **R174.1:** the count advances once per `seq 1 100000` chunk, so the `throughput`
  workload's write pattern stays comparable with earlier runs.
- **R174.2:** no source change in freminal: the reader's average read size comes from a
  `sudo perf stat` read-syscall count on the reader thread and the bytes counted; the
  consumer batch size is not measured.
- **R174.3:** two paced rates, light and heavy, at about 25% and 60% of the slowest
  terminal's ceiling measured by a first unpaced run, then fixed in the workload.
- **R174.4:** per-thread CPU (unprivileged, `/proc/<pid>/task/<tid>/schedstat`) for all
  three terminals, in a separate threads CSV.
- **R174.5:** the measured interval is recorded only for the new per-line figures;
  `wall_seconds` and every existing ms/s figure stay as they are.

#### 174.1 — Line counter and per-line figures

- **Scope:** `assets/profiling/parity/workloads.sh`, `run-matrix.sh`, `summarize.py`, their
  tests (`test_workloads.py`, `test_series.py`, `test_terminals.py`, `test_unattended.py`,
  `test_summarize.py`), and `Documents/PROFILING.md`.
- **What:** the `throughput` script appends one byte to `${HOME}/lines` after each
  `seq 1 100000` with a builtin (no fork, no pipe on `seq`). `capture_collectors` reads the
  file size and `EPOCHREALTIME` just before and just after the measured interval. Two new
  trailing CSV columns, `lines` and `lines_wall_seconds`, blank for workloads without a
  counter. `summarize.py` derives lines/s and CPU ms per million lines, pairs them like
  ms/s but reports the CI without the ms/s floor, and adds both to the steady table.
- **Tests:** counter growth under the real script; columns written and blank when absent;
  old CSVs without the columns still read; the per-line paired delta and its formatting.
- **Done (2026-12-13):** `throughput` appends one byte to `~/lines` per chunk;
  `parity_workload_counter_unit` holds the lines per byte and `parity_seq_bytes` the
  bytes of `seq 1 N`. The sample CSV ends `lines,lines_wall_seconds`. `summarize.py`
  prints a "per-line paired deltas" section (CPU ms per million lines and lines/s, per
  `pair_order` pair, no floor) after the ms/s report, and the steady table gains
  `lines/s` and `ms/Mlines` only when line data exists; output without line data is
  unchanged. Parity suite 626 -> 672 tests.

#### 174.2 — Per-thread CPU and reader read size

- **Scope:** as 174.1.
- **What:** `schedstat` read for every thread of the terminal's process before and after
  the interval, written to `LABEL-threads.csv` (`workload, terminal, repeat, tid, comm,
  cpu_ms`); a `sudo perf stat -e syscalls:sys_enter_read -t <reader tid>` collector for
  freminal only (the reader thread is identified by its `comm` prefix), giving reads per
  second and, with the line counter, the average read size. Add a per-thread summary to
  the report.
- **Tests:** schedstat parsing and the threads CSV (stubbed `/proc`); reader-thread lookup;
  the read-size derivation.
- **Done (2026-12-13):** `parity_thread_snapshot` reads every thread's `schedstat` and
  `comm` next to the line counter; `LABEL-threads.csv` gets a row per thread present at
  both ends. Freminal builds need exactly one `freminal-pty-re*` thread, which gets a
  `sudo perf stat -t` read-syscall collector (probed in `collector_preflight`). The
  sample CSV adds `bytes` (688,895 per throughput chunk, assuming ONLCR) and
  `reader_reads`. `summarize.py --threads` prints a per-thread table (ms/s against
  `wall_seconds`, ms per million lines), and a reader table (reads/s, bytes/read)
  appears whenever reader data exists. Parity suite 672 -> 723 tests.

#### 174.3 — Paced flood workloads

- **Scope:** as 174.1.
- **What:** `throughput-paced-light` and `throughput-paced-heavy`: a fixed block of
  incrementing lines emitted on absolute `EPOCHREALTIME` deadlines with no fork per tick,
  writing the same line counter so the runner can check the achieved rate. The two rate
  constants are placeholders until 174.4 sets them.
- **Tests:** the script emits at the target rate within tolerance over a short real run;
  the workloads are wired into every list the runner checks.
- **Done (2026-12-13):** both workloads write a `seq 1 BLOCK` block at 100 Hz on absolute
  `EPOCHREALTIME` deadlines (the wait is `read -t` on an idle descriptor, no fork per
  tick) and append to `~/lines`. Placeholder rates 100,000 and 250,000 lines/s. A paced
  sample outside ±5% of its target is invalid (`paced-rate-missed`). Parity suite
  723 -> 753 tests.

#### 174.4 — Comparison run (needs go-ahead, R12)

- **Scope:** no source change except the two rate constants.
- **What:** one unpaced `throughput` confirm run (HEAD, v0.13.1, WezTerm, Ghostty) to
  measure each terminal's ceiling; set the rates (R174.3); then the paced and unpaced
  comparison with the new metrics. Report CPU per million lines per terminal and per
  thread, and revisit the 163.6e candidates if freminal's consumer saturates.
- **Done (2026-12-13, desktop `maranello`, Ryzen 9 9950X, power profile `performance`,
  Hyprland, 124×31 grid, 7 paired repeats per workload).** HEAD `7e135ec3`
  (`v0.13.2-followups` with Task 97 merged) against `v0.13.1`, WezTerm and Ghostty.
  Artifacts were in `/tmp/opencode/p174/` (scratch). The rates are committed in
  `f90e7bbe`.
  - **Run conditions.** lan-mouse was stopped and 1Password quit for each stage and both
    were restored afterwards: an idle 1Password stops reading its X11 socket, and twice
    pushed Xwayland's queue for it past the desktop guard's 65,536 bytes, aborting the
    run. The guard was not overridden.
  - **Unpaced ceilings (`throughput`).** Median lines per second: freminal HEAD 3.70 M,
    v0.13.1 3.71 M, WezTerm 3.53 M, Ghostty 3.16 M. Every terminal is saturated
    (1.58–1.82 cores), so CPU per second is occupancy. CPU per million lines: HEAD −1.1
    against v0.13.1 (CI [−5.4, 1.0]), +20.4 against WezTerm (CI [13.7, 22.0]), −8.3
    against Ghostty (CI [−16.3, −4.9]). The consumer (946 ms/s) and the reader
    (749 ms/s) are each close to a core; the reader makes about 841,000 reads a second
    at about 30 bytes each.
  - **Rates set (R174.3):** light 800,000 lines/s and heavy 1,900,000 lines/s, about 25%
    and 60% of Ghostty's ceiling.
  - **Paced, CPU per million lines (paired deltas, 95% CI):**

    | Workload | HEAD − v0.13.1       | HEAD − WezTerm       | HEAD − Ghostty       |
    | -------- | -------------------- | -------------------- | -------------------- |
    | light    | −16.0 [−18.2, −11.3] | −93.9 [−95.3, −92.8] | −76.1 [−78.4, −74.2] |
    | heavy    | −5.0 [−7.4, −3.6]    | −69.7 [−73.5, −68.6] | −75.8 [−78.9, −72.6] |

    Every terminal held the target rate (achieved-rate deltas within ±250 lines/s).
  - **Conclusion.** At equal work freminal uses the least CPU per line of the four,
    and HEAD improves on v0.13.1; the flood gap seen in 163.3 and 163.7 was saturation,
    not inefficiency. The consumer does not saturate at either paced rate (444 ms/s at
    heavy), so the 163.6e candidates are not revisited. One small observation, not
    acted on: HEAD's GUI thread uses more than v0.13.1's under flood (31–62 ms/s
    against 22–43 ms/s); a later profiling pass can attribute it.

#### 174.5 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `174.CN` entry.

**Done (2026-12-13):** one blocking, three should-fix and seven nits, all fixed in the
review-fix commit; no cleanup entries.

- R1 (blocking), R4: the paced loops have no child process, so `assert_workload_live`
  rejected every paced sample; their liveness is now counter growth, tested with the
  real script.
- R2: CPU per million lines and bytes per read are ratios of rates (task clock and reads
  over perf's window, lines and bytes over the measured one).
- R3: per-thread ms/s keeps `wall_seconds`; the doc states the snapshots include
  collector start-up, and ms/Mlines divides by lines over the same bracket.
- R5: paced tolerance 5% -> 2%, timing tests over 3 s. R6: thread snapshot, counter
  and clock read in the same order at both ends. R7: a zero-line sample prints a
  "skipped" line instead of vanishing. R8: `LC_NUMERIC=C` in the paced script. R9: the
  append test polls. R10: the subset notice names the threads CSV. R11: the threads
  join no longer uses `NR == FNR`.

Parity suite 753 -> 767 tests. 174.4 (the desktop comparison run) is not done: it needs
the maintainer's go-ahead.

---

### Task 175 — decomposition

**Recon.** `handle_backspace` (`freminal-buffer/src/buffer/lines.rs:70`) has three paths:
mode 1045 with DECAWM (`backspace_extended_reverse_wrap`, already xterm-shaped), mode 45
(`reverse_wrap_up`, which ignores DECAWM, margins, soft wrap and double width), and a plain
step. CUB never reaches any of it: it is `SetCursorPosRel { x: Some(-n) }` to
`move_cursor_relative` (`cursor.rs:400`). Soft-wrap state is the row's `join`
(`RowJoin::ContinueLogicalLine`).

xterm's `CursorBack` (`cursor.c`, described not copied) is shared by BS (count 1) and CUB
(count n): modes 45 and 1045 count only with DECAWM; a pending wrap only consumes the flag;
margins are the DECLRMM margins or the full width (never the double-width wrap column);
with 1045 the top margin row wraps to the bottom margin row; with 45 alone the cursor wraps
only into a row above that is soft-wrapped, otherwise it stops at the left margin; with
neither it clamps at the left margin.

**Maintainer rulings (2026-12-13).**

- **R175.1:** on a double-width target row, match xterm (the full right margin). The PR
  #622 review item is closed as "matches xterm".
- **R175.2:** fold in the three further deltas recon found: BS at the DECLRMM left margin
  stops at the margin; CUB from a pending wrap lands on `width − 1 − n` (a default-mode
  change); CUB from right of the right margin clamps to the left margin, not column 0.
- **R175.3:** VT52 `ESC D` follows xterm; trace xterm's VT52 handling first and stop if it
  is unclear.
- Carried over from 168.C12: the cursor never enters scrollback; mode 45 alone on the top
  screen row stays put.

#### 175.1 — `Buffer::cursor_back` (failing tests first)

- **Scope:** `freminal-buffer/src/buffer/lines.rs`, `cursor.rs`, and tests
  (`reverse_wrap_tests.rs`, `backspace_tests`, buffer `mod.rs` tests).
- **What:** one routine, `cursor_back(n, ReverseWrapAround, XtRevWrap2)`, implementing the
  xterm rules above for any count, with a closed form or modulo for large counts (no
  per-step loop over a sender-supplied count; `freminal-trust-boundary`). BS calls it with
  1. Tests for each rule, written first and shown failing: DECAWM off disables both modes;
  45 alone into a hard-wrapped row stops at the left margin; 45 with DECLRMM; pending wrap;
  double-width target row at the full margin; BS at the DECLRMM left margin; a huge count.
  Update the tests that pinned the old mode-45 behaviour (`reverse_wrap_tests.rs:378`,
  `decrpm_integration.rs:167`) with the reason.

**Done (2026-12-13).** `Buffer::cursor_back` (`lines.rs`) replaces `reverse_wrap_up` and
`backspace_extended_reverse_wrap`; BS calls it with 1. The column is closed-form and the 1045
cycle through the scroll region is reduced modulo its height, so the row walk is bounded by the
screen height (a count of `usize::MAX` is instant). `save_cursor` and `cursor_back` share a new
`is_pending_wrap_at` predicate (`cursor.rs`). Soft wrap is the continuation row's
`RowJoin::ContinueLogicalLine`.

- **Deviation:** on a failed mode-45 wrap below a DECSTBM region, xterm skips restoring the
  row and leaves the cursor one row up; freminal keeps it on the last row reached, as the
  recon above states the rule.
- **Tests:** 38 new tests in `reverse_wrap_tests.rs`, 15 of which failed on the old behaviour;
  the old mode-45 test and the two `decrpm_integration.rs` tests now write a soft-wrapped row
  (xterm's mode 45 wraps only into one).
- **Found:** 175.C1.
- **Verification:** `cargo xtask test` 13787/13787 (vttest goldens unchanged); clippy, fmt,
  machete and fuzz-replay clean. BS is not on a benchmarked path.

#### 175.2 — CUB (and VT52 `ESC D`) through `cursor_back`

- **Scope:** the CUB parser output (`csi_commands/cub.rs`) and VT52 `ESC D` (`ansi.rs`),
  `TerminalOutput` (a named `CursorBackward(usize)` variant), the handler dispatch in
  `terminal_handler/mod.rs`, and tests.
- **What:** CUB and, per R175.3, VT52 `ESC D` go through `cursor_back` with the handler's
  modes. The modes-off path stays cheap.
- **Tests:** CUB wraps with 45 and with 1045; CUB from a pending wrap; CUB right of the
  right margin; VT52 per the trace; the vttest suites (`vttest_cursor`,
  `vttest_insert_delete`, `vttest_vt52`) and `tests/golden/` unchanged. A golden that
  changes is a stop, not an update.
- **Gate:** `bench_move_cursor_relative` and the parser rows touched, 5%, quiet slot.

**Done (2026-12-13).** CUB emits a new `TerminalOutput::CursorBackward(usize)` (the accepted
parameters are unchanged; a negative count, unreachable in practice, now counts as 1), and the
handler's `handle_cursor_backward` runs it through `Buffer::cursor_back` with its `?45` and
`?1045` state. VT52 `ESC D` emits `CursorBackward(1)` (xterm maps it to `CASE_CUB`, which is
`CursorBack(1)`), with the handler's modes, as ruled (option C); xterm also clears those modes
on VT52 entry, which is 175.C2.

- **Tests:** 16 end-to-end tests in `tests/cub_reverse_wrap.rs` (4 for VT52), 9 of which failed
  on the old code; parser and dispatch tests updated for the new variant. vttest goldens
  (`vttest_vt52` included) unchanged.
- **Benchmark:** a new group `bench_parse_cursor_back` (`buffer_benches.rs`), added to the
  `freminal-bench-table` skill.
- **Gate (passed, maranello 9950X, two interleaved passes, base `3c53a47c` plus the new bench):**
  `bench_parse_cursor_back/default_modes_80x24` −11.3% / −12.5%;
  `reverse_wrap_45_soft_wrapped_80x24` −1.4% / +0.0% (cost only: the base never wrapped);
  `bench_move_cursor_relative/alternating_dx_dy_80x24` −1.2% / −0.3%; `bench_parse_cup_writes`
  −0.7% / −1.6%.
- **Verification:** `cargo xtask test` 13808/13808; clippy, fmt, machete, fuzz-replay and
  `cargo bench --no-run` clean.

#### 175.3 — Documentation

- **Scope:** `ESCAPE_SEQUENCE_COVERAGE.md`, `ESCAPE_SEQUENCE_GAPS.md` header,
  `SUPPORTED_CONTROL_CODES.md` (the CUB, BS, `?45` and `?1045` rows), `lint-markdown`.

**Done (2026-12-13).** The BS, CUB, `?45` and `?1045` rows in `ESCAPE_SEQUENCE_COVERAGE.md` and
`SUPPORTED_CONTROL_CODES.md` describe the shared routine; the coverage rows record both
deviations from xterm (the failed `?45` wrap below a region, and VT52 entry not yet clearing the
modes, 175.C2) and 175.C1. The C0 table's last column was widened to fit the BS row. No gap row
existed for these differences, so `ESCAPE_SEQUENCE_GAPS.md` changes only in its header.
`lint-markdown` clean.

#### 175.4 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `175.CN` entry.

**Review (2026-12-13), over `4fb68b9b..926d2543`:** nothing blocking.

- **R1 (should-fix, fixed):** after a wrap onto a double-width row at the full right margin,
  the next BS saw a pending wrap (the row's halved edge) and jumped to mid-row. The pending
  predicate is now `pending_wrap_column`: only `x == wrap column`, or `x >= width`. Shared with
  `save_cursor`; 6 tests, 5 failed before.
- **R2 (should-fix):** a count from a pending wrap with a reverse-wrap mode moves `n − 1` where
  xterm moves `n − 2`. Became 175.C8 (ruling needed).
- **R3 (should-fix):** two notes understated xterm. Corrected; the gaps became 175.C6 (the
  other flags xterm clears on VT52 entry) and 175.C7 (DECRC under origin mode does not clamp).
- **R4 (nit, fixed):** `walk_rows_up` takes a private `RowsAbove` enum instead of a bool.
- **R5 (nit, fixed):** the coverage CPR row notes the column clamp for a cursor left of the
  margin (xterm reports 0 or less).
- **R6 (nit, fixed):** `vt52_saved_modes.rs` docs corrected (margins at entry; xterm clears
  all of `xw->flags`).
- **R7 (nit, fixed):** the non-wrapping return in `cursor_back` asserts the invariants.
- **R8 (nit, fixed):** `SUPPORTED_CONTROL_CODES.md` `?6` and DSR rows updated.
- **R9 (nit, fixed):** a pending wrap at the screen edge right of the DECLRMM margins is
  reachable after a VT52 round trip; `x >= width` now counts as pending (2 tests, 1 failed
  before). Its DECRC half is folded into 175.C7.
- **Verification:** `cargo xtask test` 13867/13867, goldens unchanged; clippy, fmt, machete,
  fuzz-replay and `lint-markdown` clean. The CUB path does the same work as before (one
  `wrap_column_for_row` lookup), so no new gate.

#### Task 175 cleanup entries

- **175.C1 — an autowrap at the bottom of a DECSTBM region does not mark the row as
  soft-wrapped.**
  - **Surface:** found in 175.1. When autowrap rotates a partial scroll region
    (`advance_row_for_wrap`, `at_region_bottom`; `scroll_region_up_for_wrap` and
    `scroll_slice_up`/`scroll_slice_up_confined` in `scroll.rs`), the exposed bottom row keeps
    `RowJoin::NewLogicalLine`. Pre-existing.
  - **Impact:** mode 45 alone does not reverse-wrap into a row that autowrap continued at a
    region bottom (xterm marks that line wrapped). Other join consumers (reflow, URL and
    selection grouping) may also treat the line as two; not yet checked.
  - **Fix and approach:** mark the exposed row as a continuation (`ContinueLogicalLine`,
    origin `SoftWrap`) on that path, after checking what reflow does with a soft-wrapped row
    inside a region.
  - **Verification:** a DECSTBM region, text that autowraps at its bottom row, then mode-45 BS
    from the continuation row's left margin wraps to the row above's last column; reflow tests
    for a region-bottom wrap; vttest goldens unchanged; the text-insert benchmarks.
  - **Scheduling:** Task 177 (reflow and image review follow-ups, same lane, runs after this
    task merges), because the fix changes the join that reflow consumes.
  - **Resolved:** 177.4 (2026-12-13), with the region-edge join fix from the 177.3 review (R1).
- **175.C2 — freminal keeps the ANSI-mode wrap and margin modes in VT52 mode; xterm clears
  them.**
  - **Surface:** found tracing xterm's VT52 handling for 175.2. On DECANM reset xterm saves
    `xw->flags` and sets it to 0 (`charproc.c`, `srm_DECANM`), restoring it when VT52 mode is
    left. Among others that clears DECAWM, `?45`, `?1045`, DECLRMM and DECOM (it clears every
    flag in `xw->flags`; the rest is 175.C6). freminal's DECANM handler keeps them all.
    Pre-existing.
  - **Impact:** in VT52 mode BS and `ESC D` can reverse-wrap, text can autowrap, and the
    DECSLRM margins and origin mode still apply, where xterm would do none of these.
  - **Fix and approach (maintainer ruling, 2026-12-13):** on entering VT52 save and clear
    DECAWM, `?45`, `?1045`, DECLRMM and DECOM, and restore them on leaving, as xterm does. This
    fixes BS and `ESC D` together.
  - **Verification:** failing tests first (BS and `ESC D` with `?45` or `?1045` set before
    entry, autowrap in VT52, the margins, the restore on exit); `vttest_vt52` goldens
    unchanged (a change is a stop).
  - **Scheduling:** this task, after 175.3, as its own commit.
  - **Done (2026-12-13).** A new `terminal_handler/vt52_saved_modes.rs` holds the saved
    state (DECAWM, `?45`, `?1045`, DECLRMM with the margin values, DECOM). Entering VT52 from
    ANSI saves and clears them; `ESC <` restores them; neither moves the cursor. DECLRMM is
    turned off through `set_declrmm` (margins go to full width) and the margins come back
    through a new non-homing `Buffer::restore_left_right_margins`; DECOM uses a new
    `Buffer::set_decom_without_homing`. RIS drops the save; DECSTR keeps it (a CSI never
    reaches the handler in VT52 mode). 13 end-to-end tests in `tests/vt52_mode_save.rs` (9
    failed before), 5 handler and 5 buffer tests; the 175.2 VT52 `?45` test now pins no wrap.
    `vttest_vt52` and the goldens unchanged; `cargo xtask test` 13831/13831, clippy, fmt,
    machete, fuzz-replay and `lint-markdown` clean. Not on a benchmarked path. The `?2` row
    in `ESCAPE_SEQUENCE_COVERAGE.md` has no room in its column; the detail is in the `?45`,
    `?1045` and VT52 summary rows. Found: 175.C3.
- **175.C3 — under DECOM, cursor addressing ignores the DECSLRM left margin.**
  - **Surface:** noticed in 175.C2. `Buffer::set_cursor_pos` (`cursor.rs`) makes the row
    relative to the scroll region under DECOM but leaves the column absolute, and `set_decom`
    homes to column 0. xterm's `CursorSet` (`cursor.c`) adds the left margin to the column
    and clamps to the right margin when origin mode is on (DEC STD 070 defines origin mode
    against both margins). Pre-existing.
  - **Impact:** with DECLRMM margins and DECOM, CUP, HVP, CHA, HPA and the DECOM home land
    outside the margins. Applications that use DECSLRM with origin mode (rare; vttest's
    DECLRMM screens) are affected.
  - **Fix and approach:** investigate first with a test (DECSLRM 3..6, DECOM on, CUP 1;1
    lands on column 2; CUP 1;9 clamps to the right margin); if it reproduces, make the column
    margin-relative in `set_cursor_pos` under DECOM with DECLRMM on, and check the DECOM home
    and the cursor-position report (CPR under DECOM reports margin-relative columns in xterm).
  - **Verification:** those tests; the vttest goldens unchanged (a change is a stop);
    `bench_cursor_ops` and `bench_parse_cup_writes` gate it (CUP is a hot path).
  - **Scheduling:** this task, after 175.C2, as its own commit, with its own benchmark gate.
  - **Done (2026-12-13).** Reproduced (11 of 14 new end-to-end tests in
    `tests/decom_left_right_margins.rs` failed). `Buffer::set_cursor_pos` takes the column
    relative to the left margin and clamps it to the right margin when DECOM and DECLRMM are
    both on (the DECOM, DECSLRM and DECSTBM homes follow); CPR (`handle_cursor_report`)
    subtracts the left margin under the same condition. 4 buffer tests; one 175.C2 test that
    pinned the old column updated. DECSC/DECRC store absolute positions, as xterm, but
    xterm's restore clamps them into the origin-mode margins (175.C7).
    Found: 175.C4. Gate passed (maranello 9950X, two interleaved passes, base `7993e77e`):
    `bench_cursor_ops/cup_then_data_24x80` +1.8% / +1.1%;
    `bench_move_cursor_relative/alternating_dx_dy_80x24` +0.7% / +0.6%;
    `bench_parse_cup_writes/parse_and_handle_80x24` −7.4% / +1.3% (the first base run was
    slow). `cargo xtask test` 13849/13849, goldens unchanged; clippy, fmt, machete,
    fuzz-replay and `lint-markdown` clean.
- **175.C4 — DECXCPR (`CSI ? 6 n`) replies in the CPR form.**
  - **Surface:** found in 175.C3. `dsr.rs` maps both `CSI 6 n` and `CSI ? 6 n` to
    `TerminalOutput::CursorReport`, so the reply is always `CSI r ; c R`. xterm (`charproc.c`,
    the `6` case of the DSR handling) answers the private form as DECXCPR,
    `CSI ? r ; c ; 1 R` (page 1). Pre-existing; `ESCAPE_SEQUENCE_COVERAGE.md` claims DECXCPR.
  - **Impact:** an application that sends DECXCPR and parses the `?`/page form (to tell it
    apart from a key report such as F3 with modifiers, `CSI 1 ; 2 R`) misreads or ignores the
    reply.
  - **Fix and approach:** carry the request form from the parser to the handler (a named
    enum on the report output, not a bool) and frame the DECXCPR reply with `?` and the page
    parameter through the existing reply path (`freminal-reply-path`). Check the other private
    DSR replies the same `case` covers while there, and record any further gap as its own entry.
  - **Verification:** parser and handler tests for both forms, with and without DECOM; the
    reply-path tests; the escape-sequence docs.
  - **Scheduling:** this task, after 175.C3, as its own commit.
  - **Done (2026-12-13).** `TerminalOutput::CursorReport` carries a `CursorReportForm`
    (`Cpr` / `Decxcpr`, next to `TabClearMode` in `terminal_output.rs`); `dsr.rs` sets it from
    the `?`, and `handle_cursor_report` answers DECXCPR with `?{row};{col};1R` through
    `write_csi_response` (S8C1T framing applies). Values are the CPR values, origin-relative as
    in 175.C3. Tests: a new `tests/decxcpr_reply.rs` (both forms, DECOM with margins, S8C1T,
    ordering before a following DA1) and parser/handler tests; 6 failed before the fix.
    `vttest_reports::cpr_dec_private_variant` pinned the old reply and now expects
    `ESC[?3;7;1R` (a test assertion, not a golden file; the goldens are unchanged). Found:
    175.C5. `cargo xtask test` 13858/13858; clippy, fmt, machete, fuzz-replay and
    `lint-markdown` clean. A reply, not a benchmarked path.
- **175.C5 — the other private DSR replies.**
  - **Surface:** found in 175.C4 (`dsr.rs`, `reports.rs` `handle_device_status_report`).
    `CSI ? 5 n` replies `CSI 0 n`; xterm puts the `?` introducer on every private DSR reply
    (`CSI ? 0 n`). Every other private Ps (15 printer, 25 UDK, 26 keyboard, 53/55/56 locator,
    62, 63, 75, 85 and so on) gets `TerminalOutput::Invalid` and no reply, where xterm answers
    them at its VT level. `CSI ? 996 n` is already correct.
    `vttest_reports::dsr_status_dec_private_variant` pins the current `?5n` reply.
  - **Impact:** an application that waits for a DECDSR answer (printer, UDK or keyboard status)
    gets none; one that parses the `?0n` form misreads the `?5n` reply.
  - **Fix and approach:** carry the request form on `DeviceStatusReport` as 175.C4 did for the
    cursor report and add `?` to the private reply; for the unanswered queries a ruling is
    needed on which ones freminal answers (xterm's VT-level answers, per `charproc.c`) before
    adding them through the reply path.
  - **Verification:** parser and reply tests per Ps; `vttest_reports` updated with the reason;
    the escape-sequence docs.
  - **Scheduling:** proposed for this task as one more cleanup commit (the `?5n` form is the
    same change as 175.C4), with the set of DECDSR queries to answer left to the
    orchestrator's ruling; reported 2026-12-13.
  - **Ruling (2026-12-13):** fix `?5n` and answer the other DEC private status queries exactly
    as xterm does, with truthful values for freminal; never answer a query xterm does not.
  - **Done (2026-12-13), except `?25`:** `DeviceStatusReport` carries a `DeviceStatusForm`
    (`?5n` → `CSI ? 0 n`), and a new `DecStatusReport(DecStatusQuery)` answers, through the
    reply helpers, `?15` → `CSI ? 13 n` (no printer), `?26` → `CSI ? 27 ; 1 ; 0 ; 0 n`, `?55` →
    `CSI ? 53 n` and `?56` → `CSI ? 57 ; 0 n` (xterm's answers without a DEC locator; freminal
    has none), `?62` → `CSI 0000 * {` (no macro space), `?63 ; Pid` → `DCS Pid ! ~ 0000 ST`
    (an omitted Pid echoes 0, ECMA-48's default; a Pid too large for `usize` rejects the
    sequence like any oversized parameter), `?75` → `CSI ? 70 n`, `?85` → `CSI ? 83 n`. `?53`,
    plain forms of these Ps and unknown private Ps get no reply, as in xterm. A private DSR now
    ignores extra parameters, as xterm does (`?6;1n` used to fail to parse). No terminfo
    capability or XTGETTCAP arm describes these. 17 end-to-end tests in
    `tests/dec_private_dsr.rs` (13 failed before) plus parser and handler tests;
    `vttest_reports::dsr_status_dec_private_variant` now expects `ESC[?0n` (a test assertion,
    not a golden). `cargo xtask test` 13928/13928; clippy, fmt, machete, fuzz-replay and
    `lint-markdown` clean. Replies are not a benchmarked path.
  - **Open, needs a ruling:** `?25` (UDK status). xterm answers `CSI ? 20 n` ("unlocked")
    because it implements DECUDK; freminal does not implement DECUDK and does not claim it in
    DA1. DEC defines only 20 (unlocked) and 21 (locked). Left unanswered until ruled.
  - **Ruling and done (2026-12-13):** `?25` answers `CSI ? 21 n` (UDKs locked), truthful
    because freminal does not implement DECUDK; a deliberate difference from xterm's 20,
    recorded in the coverage row and the handler's doc. New `DecStatusQuery::UserDefinedKeys`;
    parser, handler (with S8C1T) and end-to-end tests; the plain `CSI 25 n` still gets no reply.
- **Review of 175.C5–C8 (2026-12-13, over `6775668f..8463f46f`):**
  - **R1 (blocking, needs a ruling):** xterm's VT52 entry clears the `REVERSE_VIDEO` flag
    without calling `ReverseVideo()`, so its screen stays visibly reversed in VT52 mode;
    freminal's 175.C6 clears `invert_screen`, which the snapshot and renderer read, so the
    screen visibly switches to normal video until `ESC <`. The ruling ("clear DECSCNM") and
    xterm's visible behaviour disagree. **Ruling (2026-12-13): option (a).** VT52 entry and
    exit leave DECSCNM as it is, matching what xterm shows; IRM, LNM and SGR stay in the
    save. `Vt52SavedInputModes` keeps only the input-side LNM copy; the reverse-video test now
    pins that it stays on through the round trip (it failed before).
  - **R2 (fixed):** `CSI ? n` (no Ps) no longer answers; xterm's Ps is DEFAULT and falls to
    no reply.
  - **R3, R8 (fixed):** the private DSR reads only its first two parameters, each capped at
    65535 like xterm's `MAX_I_PARAM`, and never rejects the query for a large later
    parameter. DECCKSR echoes the Pid as xterm does: `?63n` → 0, `?63;n` → 65535 (xterm's
    DEFAULT printed as an unsigned 16-bit value), oversized → 65535.
  - **R4, R5 (fixed):** `SUPPORTED_CONTROL_CODES.md` `?2` row and header; IRM and LNM
    coverage rows cross-reference the VT52 save (the coverage `?2` row has no room).
  - **R6 (fixed):** a misnamed VT52 test renamed.
  - **R7 (fixed, deviation recorded):** DECRC restores a pending wrap only where a pending
    cursor can sit; xterm restores the flag at any column (doc comment and `ESC 8` row).
  - **R9 (fixed):** this note.
  - **R10 (fixed):** the keyboard answer is documented as xterm's fixed answer; the hex
    constant renamed.
  - **Found:** 175.C9.
- **175.C9 — the plain DSR (`CSI n`) parameter handling differs from xterm.**
  - **Surface:** found by the review of 175.C5. `CSI n` with no Ps answers `CSI 0 n`, where
    xterm's Ps is DEFAULT and gets no reply; an oversized plain Ps is rejected where xterm
    caps it at 65535. Pre-existing. Also, `DecStatusQuery::MemoryChecksum { pid: usize }` can
    now be `u16`, since the Pid is capped at 65535.
  - **Impact:** small: an application sending a bare `CSI n` gets a reply xterm would not
    send.
  - **Fix and approach:** route the plain form through the same capped two-parameter reading
    and give no reply without a Ps; narrow the Pid to `u16`.
  - **Verification:** parser and end-to-end tests; `vttest_reports` unchanged or updated with
    the reason.
  - **Scheduling:** reported 2026-12-13; proposed for this task with the R1 ruling round (a
    change to an existing ANSI reply, so it waits for the orchestrator's go-ahead).
  - **Ruling and done (2026-12-13):** do it here. The plain and private forms share one
    parameter reader (first two fields, each saturating at 65535 in `u16`, the rest ignored);
    `CSI n` and `CSI ; n` get no reply, an oversized Ps is capped and gets none; `CSI 5 n` and
    `CSI 6 n` are unchanged. The DECCKSR Pid is `u16`. Tests in `dsr.rs`,
    `tests/csi_commands_dsr.rs`, `tests/dec_private_dsr.rs`; the `vttest_reports` test that
    pinned `CSI n` → `CSI 0 n` now expects no reply (a test assertion; goldens unchanged).
- **Final review of the ruled changes (2026-12-13, `ba521866..6f58748c`):** no blocking or
  should-fix findings. Three wording nits fixed in a docs commit: the `vt52_mode_save.rs`
  module doc no longer lists DECSCNM among the saved flags, a long doc line in `reports.rs`
  re-wrapped, and the UDK sentences in the coverage and gaps changelogs re-wrapped.
- **175.C6 — xterm's VT52 entry clears more than the five modes freminal now saves.**
  - **Surface:** found by the 175.4 review (R3). `srm_DECANM` sets all of `xw->flags` to 0,
    which besides the five 175.C2 modes clears IRM (`INSERT`), LNM (`LINEFEED`), DECSCNM
    (`REVERSE_VIDEO`) and the current SGR attributes (`BOLD`, `INVERSE`, and so on), all
    restored on `ESC <`. freminal keeps them in VT52 mode.
  - **Impact:** in VT52 mode insert mode still inserts, LF still acts as CR LF under LNM, and
    the SGR rendition from ANSI mode still colours text, where xterm does none of these.
  - **Fix and approach:** a ruling is needed on which further flags to save and clear (the
    175.C2 ruling named five); then extend `Vt52SavedModes` and its tests.
  - **Verification:** a test per flag through `handle_incoming_data`; `vttest_vt52` goldens
    unchanged.
  - **Scheduling:** reported 2026-12-13 for a ruling; proposed for this task as one cleanup
    commit once ruled.
  - **Ruling and done (2026-12-13): match xterm.** (DECSCNM was later dropped from the set by
    the review's R1 ruling: xterm's display stays reversed.) `Vt52SavedModes` also saves and
    clears insert mode (to replace), LNM and the SGR rendition (to the default; the OSC 8 hyperlink
    is kept, as xterm keeps it outside its flags), restored by `ESC <`. DECSCNM and the input
    side's LNM copy live in `TerminalModes`, so `state/internal.rs` gains a small
    `Vt52SavedInputModes` save in its DECANM arm, dropped on RIS (one self-contained hunk;
    Task 170 also edits that file). Clearing the input-side LNM copy is a step beyond the
    literal ruling: it makes Enter send CR, not CR LF, in VT52 mode, as in xterm. 9 end-to-end
    tests in `tests/vt52_mode_save.rs` and handler/state unit tests; 5 failed before.
    `vttest_vt52` and the goldens unchanged; `cargo xtask test`, clippy, fmt, machete,
    fuzz-replay and `lint-markdown` clean. Not on a benchmarked path.
- **175.C7 — DECRC under origin mode does not clamp into the margins.**
  - **Surface:** found by the 175.4 review (R3). xterm's `CursorRestoreFlags` (`cursor.c`)
    restores through `CursorSet` with the restored `ORIGIN` flag, which clamps the cursor into
    the scroll region and, with DECLRMM, the left/right margins. `Buffer::restore_cursor`
    (`cursor.rs`) restores the saved screen position unclamped. The row half predates this
    task; the column half matters since 175.C3.
  - **Impact:** DECSC outside the margins, then DECOM and DECRC, leaves the cursor outside the
    region or margins, where xterm puts it inside.
  - **Fix and approach:** when the restored DECOM is on, clamp the restored row into the
    scroll region and (DECLRMM on) the column into the margins, as `CursorSet` does with
    origin-relative coordinates; keep the pending-wrap restore intact. Also key the restored
    pending wrap on the same predicate as `save_cursor` (`pending_wrap_column`): today
    `restore_cursor` keys it on `x + 1 == edge`, so a pending wrap saved at the screen edge
    right of the DECLRMM margins (reachable after a VT52 round trip) comes back settled.
  - **Verification:** tests for the row and the column, with and without DECLRMM; the vttest
    goldens unchanged. DECRC is not on a benchmarked path.
  - **Scheduling:** reported 2026-12-13; proposed for this task as one cleanup commit.
  - **Done (2026-12-13).** With the restored DECOM on, `Buffer::restore_cursor` caps the row
    at the scroll region's bottom and, with DECLRMM on, the column at the right margin. These
    are upper bounds only: xterm makes the saved position origin-relative and `CursorSet` adds
    the margins back before flooring at 0, so a position above or left of the margins comes
    back unchanged. A saved pending wrap restores when the column is the one before the row's
    wrap column or the last screen column. 10 buffer tests (`screen_switch_tests.rs`) and
    end-to-end tests in `tests/decom_left_right_margins.rs`; 7 failed on the old body.
    `cargo xtask test` 13882/13882, goldens unchanged; clippy, fmt, machete, fuzz-replay and
    `lint-markdown` clean. DECRC is not on a benchmarked path.
- **175.C8 — a count from a pending wrap with a reverse-wrap mode moves one column less in
  xterm.**
  - **Surface:** found by the 175.4 review (R2). In xterm's `CursorBack` a pending wrap with
    `?45` or `?1045` takes one off the count before the loop, and the loop's first decrement
    also passes without moving, so `n = 1` only clears the wrap and `n >= 2` moves `n − 2`
    columns. `Buffer::cursor_back` moves `n − 1` (the tests in `reverse_wrap_tests.rs` and
    `cub_reverse_wrap.rs` pin that). BS (`n = 1`) is the same in both.
  - **Impact:** CUB with a count from a pending wrap, with a reverse-wrap mode set, lands one
    column further left than in xterm. Probably an xterm off-by-one, but parity is the goal.
  - **Fix and approach:** a ruling: match xterm (`n − 2` moves for `n >= 2`) or record the
    difference as a deviation in the coverage rows.
  - **Verification:** the pinned tests updated with the reason, or the deviation documented.
  - **Scheduling:** reported 2026-12-13 for a ruling; either outcome is one small commit in
    this task.
  - **Ruling and done (2026-12-13):** keep `n − 1`, a deliberate deviation from xterm (likely
    an xterm off-by-one). Recorded in the CUB row of `ESCAPE_SEQUENCE_COVERAGE.md` and its
    header; the tests that pin `n − 1` stay. Docs only.

The next five entries came from the PR #625 review round (2026-12-13). That round tried to
separate a cursor placed on its row's wrap column by addressing from a real pending wrap; the
attempt was not merged (its benchmark gate failed) and the fix stays deferred as 175.C14.
175.C10–C13 are xterm differences found next to it, and all predate this work.

- **175.C10 — printing with the cursor right of the DECSLRM right margin wraps.**
  - **Where:** `Buffer::insert_clusters` (`freminal-buffer/src/buffer/mod.rs`), the pre-wrap
    `col >= wrap_col` check, with `wrap_col` set to the right margin + 1 under DECLRMM.
  - **xterm (verified in `charproc.c`, `dotext`):** when the cursor is right of the right
    margin, the right limit for the print is the line's last column (`LineMaxCol`), not the
    margin. Text prints up to the screen edge there and only wraps at the edge.
  - **Impact:** with DECLRMM margins, a print right of the right margin wraps at once to the
    next row's left margin, where xterm writes in place.
  - **Scheduled:** next session, maintainer to rule.
- **175.C11 — HT goes past the right margin under DECLRMM.**
  - **Where:** `Buffer::advance_to_next_tab_stop` (`freminal-buffer/src/buffer/tabs.rs`)
    clamps the next stop to the last screen column.
  - **xterm (`tabs.c`, `TabToNextStop`):** with left/right mode on, the limit is always the
    right margin. From right of it, HT moves the cursor back to the margin. HT also leaves
    the wrap flag alone.
  - **Impact:** HT and CHT inside or right of the margins can land right of the right margin.
    The end-to-end test reaches the wrap column with CBT so that this behaviour is not pinned.
  - **Scheduled:** next session, maintainer to rule.
- **175.C12 — CUF from a real pending wrap at a margin moves past the margin.**
  - **Where:** `Buffer::move_cursor_relative` (`freminal-buffer/src/buffer/cursor.rs`). A
    pending cursor sits at the right margin + 1, which the margin-zone check treats as outside
    the margins, so it gets the full-width clamp.
  - **xterm (`cursor.c`, `CursorForward`):** the pending cursor is on the margin column (inside
    the margins), so CUF clamps at the right margin.
  - **Impact:** CUF after printing up to a DECSLRM right margin leaves the margins.
  - **Scheduled:** next session, maintainer to rule.
- **175.C13 — a vertical move from a real pending wrap keeps it pending.**
  - **Where:** `set_cursor_pos` with only a row (VPA) and `move_cursor_relative` with `dx == 0`
    (`cursor.rs`), plus LF/IND/RI (`lines.rs`) where a margin keeps the column.
  - **xterm (`cursor.c`, `CursorUp`/`CursorDown`/`CursorSet`):** all of these reset the wrap
    flag, which leaves the cursor on the last column of the margin, not pending.
  - **Impact:** after printing up to a margin and moving vertically, the next print wraps
    where xterm would overwrite the margin column. BS/CUB end up the same.
  - **Scheduled:** next session, maintainer to rule; the pinning test changes with the fix.
- **175.C14 — an addressed cursor on the wrap column reads as a pending wrap (PR #625
  review, CodeRabbit comment 4908624360).**
  - **Where:** `Buffer::pending_wrap_column` (`cursor.rs`) infers a pending wrap from the
    cursor's column alone (`x` at the row's wrap column). With DECLRMM margins (2,5), CUP to
    column 6 then CUB 1 lands on column 4; xterm lands on 5, because `CursorSet` resets its
    wrap flag. DECSC there also saves a pending wrap.
  - **Attempted fix, not merged:** a "placed cursor" mark recorded by every non-printing mover
    and checked where a pending wrap is consumed (local branch `wip/pr625-settled-cursor`,
    head `dc29073d`, with about 40 tests). Its benchmark gate (desktop `maranello`, quiet,
    three interleaved passes against `736b9d71`) showed
    `bench_move_cursor_relative/alternating_dx_dy_80x24` at +25.1% / +25.2% / +25.3%
    (28.9 → 36.2 µs), from the per-move check and store; every other row was within ±3%
    (`bench_parse_cursor_back` noise: +20.6% / +4.9% / −1.2%). Over the 5% gate, so it was
    left out of the PR rather than optimised around.
  - **Candidate design:** an explicit pending-wrap flag set only by a print that leaves the
    cursor on the wrap column and cleared by every mover, as xterm's wrap flag is, which
    makes the movers a single store and removes the inference. That also covers 175.C13.
  - **Scheduled:** next session, maintainer to rule.

---

### Task 176 — decomposition

**Recon.** The guest keeps one owned copy per selection kind (`OwnedSelections`,
`source.rs`), read in `request_text` before any seat is resolved. A copy on seat B also
destroys seat A's source. Text-field pastes are delivered to whatever egui widget has focus
when the read completes (`paste.rs` `deliver`), including the terminal. The guest ignores
incoming `selection` events. Mutter drops a `set_selection` with a stale serial silently,
with no `cancelled`, so the guest would keep answering from a copy it no longer owns.

**Maintainer rulings (2026-12-13).**

- **R176.1:** implement the C26 fix: after `set_selection`, a non-blocking `wl_display.sync`
  on the guest queue; if it completes with no `selection` event for that seat and kind, the
  set was rejected and the copy is released. A keyboard `Leave` in that window is
  inconclusive and keeps the copy.
- **R176.2:** a text-field paste whose target is no longer focused is dropped silently, with
  a payload-free `debug` log.
- **R176.3:** a middle-click paste's target is the text field under the pointer at the
  press, taken from egui's interaction snapshot (one frame old).
- **R176.4:** after an arboard fallback copy, that selection kind's copy is released on
  every seat.

#### 176.1 — Owned copies per seat (160.C24)

- **Scope:** `freminal-clipboard/src/wayland/` (`source.rs`, `state.rs`, `fallback.rs`,
  `mod.rs`) and tests.
- **What:** key owned copies by `(seat, kind)`; a pure `reading_seat` (the authority seat,
  else the lowest seat with an owned copy or an offer) used by both the own-copy short cut
  and `current_offer`; `cancel` and `text_if_current` search all seats; a seat's copies are
  dropped when the seat or its keyboard goes; R176.4 in `resolve_copy`.
- **Tests:** cross-seat isolation; a copy on B leaves A's source alive; reading-seat
  resolution; the fallback release on all seats.
- **Done (2026-12-13):** `OwnedSelections<Seat, S>` holds one copy per seat and kind;
  `reading_seat` (pure, in `seat.rs`) picks the read's seat for both the own copy and the
  offer; seat or keyboard removal drops that seat's copies; a successful arboard fallback
  releases the kind on every seat. 17 new unit tests (ported tests kept); suite 13767 passed.

#### 176.2 — Text-field paste bound to its target (160.C25)

- **Scope:** `freminal-windowing/src/paste.rs`, `event_loop.rs`, `egui_integration.rs`, and
  tests.
- **What:** `PasteWindow` gains the focused text-edit id; each pending paste carries a
  named guard (`Unbound` for terminal pastes, unchanged per 160.C13; `TextField(Id)` for
  keyboard text-field pastes; `UnderPointer(Id)` for middle-click pastes, R176.3). Delivery
  drops on a mismatch (R176.2).
- **Tests (the `FakeWindow` seam):** same field delivers; another field drops; focus moved
  to the terminal drops; a terminal paste still defers; the middle-click variant.
- **Done (2026-12-13):** `PasteGuard { Unbound, TextField, UnderPointer }` in `paste.rs`,
  checked at delivery; `PasteWindow` gains `focused_text_edit` and `text_edit_under_pointer`
  (the latter from egui's interaction snapshot, `None` when zero or several fields contain
  the pointer). A new `request_text_field` carries the text-field guard; `request` stays the
  unbound terminal path (also `RequestPaste`). The middle-click read still needs a focused
  text field (the PRIMARY-selection decision in `DESIGN_DECISIONS.md`) and now also a field
  under the pointer, to which it is bound; a first version dropped the focus gate and was
  corrected in a follow-up commit. 12 new tests; suite 13779 passed. The routing bench covers
  copies only and is untouched.

#### 176.3 — Rejected selection confirmation (160.C26)

- **Scope:** `freminal-clipboard/src/wayland/` (`state.rs` and a pure confirmation state
  machine beside the owned copies), and tests; `freminal-windowing/tests/wayland_clipboard.rs`
  only to assert the confirmation does not misfire.
- **What:** R176.1. Check first that the primary-selection device exposes its seat; stop and
  report if the seat of a primary `selection` event cannot be determined.
- **Tests:** accepted (selection event before `done`), rejected (no event; copy released),
  `Leave` inconclusive, a stale callback after a newer copy; `cargo xtask test-wayland`
  passes three runs in a row.
- **Done (2026-12-13):** both devices expose their seat (sctk 0.19.2 `DataDeviceData::seat`,
  `PrimarySelectionDeviceData::seat`). New pure `confirm.rs` (`PendingConfirmations`,
  `Verdict { Accepted, Rejected, Inconclusive, Stale }`); `copy_text` follows each
  `set_selection` with a non-blocking `wl_display.sync` on the guest queue, and a `Rejected`
  verdict releases that seat's copy of that kind. The live test now also pastes in freminal
  after each focused copy, so a misfire fails it; with `selection_seen` disabled it failed on
  sway, so the confirmation runs live. 14 new unit tests; suite 13793 passed; `test-wayland`
  passed three runs in a row, plus one by the lead.

#### 176.4 — Documentation and review

- **Scope:** the `DESIGN_DECISIONS.md` "Freminal-Owned Clipboard" entry (per-seat copies,
  target-bound text-field pastes, the confirmation), the 160.C24–C26 entries closed here,
  `lint-markdown`. Then a `reviewer` pass; findings fixed or `176.CN` entries. The GNOME and
  KDE manual check stays deferred (R7 of Activation 1).
- **Done (2026-12-13):** `DESIGN_DECISIONS.md` gains "Copies per seat, bound text-field pastes,
  confirmed selections"; 160.C24–C26 marked fixed. The reviewer found nothing blocking; all
  seven findings were fixed, none needed a cleanup entry:
  - R1 (should-fix): a `selection` event sent before the copy but still queued counted as
    acceptance. A barrier sync now goes before `set_selection`, only events between the
    barrier and the confirming sync count, and `set_text` drains the guest queue first.
  - R2 (should-fix): the ordering is documented as observed compositor behaviour, not a
    protocol guarantee, and a release is logged at `info` only when a copy was released.
  - R3: the middle-click lookups run only for a middle press.
  - R4: the `PasteGuard` doc and `DESIGN_DECISIONS.md` say the guard narrows the window to
    one frame.
  - R5: a `DESIGN_DECISIONS.md` paragraph re-wrapped.
  - R6: a primary `selection` with no offer no longer counts as acceptance.
  - R7: the live test's comment says what each check catches.
  Suite 13799 passed; `test-wayland` passed three runs in a row (implementer) plus one by the
  lead.

---

### Task 177 — decomposition

**Recon.** The blank-row drop's placement floor (`last_row_touched_by_a_placement`,
`images.rs:1013`) resolves placements with no placeholder lookup, so a `RelativeToVirtual`
child is unresolved and its rows are unprotected; `resolve_placements_on_live_screen`
(`images.rs:632`) already resolves them for draw and delete. The GUI's scroll offset is a
mirror of the emulator's `requested_scroll_offset`; no resize shifts the real offset today
(the 168.2 R5 adjustment inside `set_size` is discarded by the handler).

**Maintainer ruling (2026-12-13).** **R177.1:** the scrolled-back view is translated on the
emulator side, when the resize is applied on the PTY thread.

#### 177.1 — Virtual-placement children protect their rows (168.C16)

- **Scope:** `freminal-buffer/src/buffer/images.rs`, `resize_and_alt.rs` if needed, tests
  (model on `resize_blank_row_tests.rs`).
- **What:** the placement floor uses the live-screen resolution, so children resolved
  through placeholder cells count. A child whose parent has no placeholder on the live
  screen stays unprotected, matching delete semantics.
- **Tests (failing first):** a child below the placeholder survives a shrink and a
  narrowing; a chained child survives; an unresolvable parent still allows the drop.
- **Gate:** the resize rows in `freminal-bench-table`, 5%, quiet slot.
- **Maintainer ruling (2026-12-13), R177.2:** the floor is computed after the reflow, while
  the window is still the bottom `height` rows, and the drop only runs when the cursor's line
  starts above that window, so a parent's placeholder is nearly always above it and the
  literal "live screen" resolution protected nothing in practice. The floor therefore
  resolves virtual children against the window extended upward by the drop limit: every row
  that could be on screen after the drop (a read of one window plus the drop limit, which is
  at most the rows below the cursor; only when a virtual-placement child exists). This is slightly
  conservative: a child can be protected by a placeholder that stays just off the final
  screen when fewer rows are dropped, where a delete would not see it.

**Done (2026-12-13).** `last_row_touched_by_a_placement` takes the drop limit and resolves
through `resolve_placements_on_live_screen_extended` (placeholder runs over the window plus
that many rows above it); deletes keep the unextended window. 10 tests in
`resize_virtual_child_tests.rs` (7 failed before: a child surviving a shrink and a narrowing,
chained children, the exact floor, and the two placeholder-above-the-window cases; the
unresolvable-parent and beyond-the-limit cases guard the drop). Suite 14071/14071; clippy, fmt,
machete, fuzz-replay clean.

- **Gate (passed, maranello 9950X, two interleaved passes, base `1ac7f008`):** no row over 5% in
  both passes. `buffer_resize`: `reflow_width/40` −0.4%/−3.5%, `shrink_height/20` −2.9%/−8.7%,
  `reflow_width_cjk` −4.1%/−5.6%, `reflow_width_combining` −8.9%/−7.2%,
  `reflow_width_emoji_zwj_flags` +15.7%/−8.0% (single-pass noise), `reflow_width_mixed`
  +2.8%/−2.8%, `grow_height/200` +3.8%/−5.0%. `reflow_full_depth`: `live/widen` +0.9%/−49.3%
  and `live/narrow` +9.0%/−37.2% (slow base in pass 2), `live/one_col` +2.5%/−4.6%,
  `compacted/widen` +1.4%/−5.9%, `compacted/narrow` −3.8%/−4.9%, `compacted/one_col`
  −3.5%/−3.1%, `compressed/*` −1.0%/−1.3%, −1.0%/−1.5%, −0.6%/−1.4% (re-run after one head run
  was killed by an unidentified signal, not OOM). `bench_build_snapshot_images`: `clean/0`
  +0.4%/+9.5% (single-pass), `text_change/0` +5.4%/+1.0%, `clean/8` +0.5%/+5.4%,
  `text_change/8` +1.9%/+1.2%, `clean/64` +0.4%/+1.5%, `text_change/64` +3.9%/+3.0%,
  `placeholder/1x10x5` +1.0%/−0.4%.

#### 177.2 — The scrolled-back view keeps its place (168.C17)

- **Scope:** `freminal-terminal-emulator` (`interface.rs` `handle_resize_event`, the
  handler's resize path and remap access), the stale comment at `scroll_ops.rs:290`, and
  tests.
- **What:** before the resize, take the row number of the view's top row; after the remap is
  recorded, map it with `follow_cell` and set `requested_scroll_offset` so that row is again
  at the top, clamped to the maximum; an evicted or dropped top row clamps. Not scrolled
  back: nothing changes.
- **Tests:** scrolled to a known line, narrow and widen, the same text is at the top; a
  cut-only drop; the evicted case; offset 0 stays 0.
- **Gate:** as 177.1.

**Done (2026-12-13).** `handle_resize_event` notes the view's top row by number
(`TerminalHandler::scrolled_view_top_row`) and the reflow generation before the resize, only
when the offset is above 0 on the primary screen, and afterwards sets
`requested_scroll_offset` from `scroll_offset_for_top_row`, which follows the row through the
log entries this resize recorded (`follow_cell`, column 0) and recomputes the offset from the
new `row_base` and height. A row that is gone (evicted, dropped, or behind a log gap) goes to
the oldest retained row. The stale "the GUI owns the offset" comments in `scroll_ops.rs` are
corrected. The GUI only sends `ScrollOffset` from user actions and adopts the snapshot's offset
each frame, so nothing undoes the translation. DECCOLM needs nothing: output resets the offset
to 0. 8 tests in `tests/resize_scrolled_view.rs`; 4 failed before (narrow/widen, a wrapped top
line, a height-only change, the evicted case); the cut-only drop and offset-0 cases passed
before and stay as guards. Suite 14079/14079; clippy, fmt, machete, check-windows, fuzz-replay
clean.

- **Gate (passed, maranello 9950X, two interleaved passes, base `68471c1e`):** no row over 5%.
  `buffer_resize`: `reflow_width/40` +0.4%/+1.6%, `shrink_height/20` +1.7%/−1.6%,
  `reflow_width_cjk` −3.9%/−2.8%, `reflow_width_combining` −1.8%/+2.9%,
  `reflow_width_emoji_zwj_flags` +0.8%/+4.9%, `reflow_width_mixed` −1.0%/−0.5%,
  `grow_height/200` −0.4%/+4.6%. `reflow_full_depth`: every row −2.4%..+1.0%.

#### 177.4 — An autowrap at a region bottom marks the line wrapped (175.C1)

Scheduled into this task by the orchestrator (2026-12-13).

- **Recon (xterm).** `WrapLine` (`charproc.c`) sets `LINEWRAPPED` on the line it leaves, then
  `xtermIndex` scrolls. When the scroll shifts whole lines (`xtermScroll` with full-width
  margins, `ScrnDeleteLine`), the line data moves with its flag, so the line above the new
  bottom is marked wrapped and a mode-45 BS from the bottom row's left margin reverse-wraps
  into it. freminal records the wrap on the continuation row, so the equivalent is the exposed
  bottom row getting `RowOrigin::SoftWrap` / `RowJoin::ContinueLogicalLine`. When the scroll is
  confined to the DECSLRM columns (`scrollInMargins`), xterm moves cells, not lines: the flag
  stays on the bottom row itself, which says the row below the region continues it.
  freminal has no way to say that without marking a row outside the region, so that case and
  the one-row region (the line wraps onto itself) keep `NewLogicalLine`, recorded as a
  deviation in the coverage document.
- **Scope:** `freminal-buffer/src/buffer/mod.rs` (`advance_row_for_wrap`) and
  `scroll.rs` if needed, tests, the `?45` / DECAWM rows of `ESCAPE_SEQUENCE_COVERAGE.md`.
- **What:** when an autowrap at the region bottom scrolls whole rows (the
  `scrolls_whole_row` case of `wrap_landing_row`, both screens), the exposed bottom row is a
  soft-wrap continuation.
- **Tests (failing first):** a DECSTBM region, text autowrapping at its bottom row, then a
  mode-45 BS from the continuation row's left margin lands on the row above's last column;
  the same on the alternate screen; the DECSLRM-confined and one-row cases keep
  `NewLogicalLine`; reflow of a region-bottom wrap joins the line; vttest goldens unchanged.
- **Gate:** `buffer_insert_large_line`, `buffer_insert_chunks`, `softwrap_heavy`,
  `bench_lf_heavy`, `bench_flood_pipeline` (both IDs), 5%, quiet slot.

**Done (2026-12-13).** `Buffer::region_wrap_scrolls_whole_rows` (`scroll.rs`) holds the one rule
`wrap_landing_row` and `advance_row_for_wrap` share; after a region-bottom wrap scroll that
shifts whole rows, `advance_row_for_wrap` marks the exposed row with `reuse_row_as_softwrap`
(no row scan). Any region on the alternate screen, the full screen included, is covered too:
it scrolls whole rows and did not mark either. Reflow works only from `join`, so a widen joins
the two rows and a narrow splits them back. 15 buffer tests in `region_wrap_join_tests.rs`
(7 failed before) and 4 parser-driven tests in `tests/region_bottom_wrap.rs` (2 failed before);
the confined, one-row, LF, SU and below-the-region cases are guards. The `?7` and `?45`
coverage rows and both document headers are updated. vttest goldens unchanged. Found: 177.C1.

- **Gate (passed, maranello 9950X, two interleaved passes, base `7dc5e49d`):**
  `buffer_insert_large_line` −7.6%/−1.6%; `insert_chunks_1000` −1.6%/+5.4% (single pass);
  `insert_chunks_1000_cjk` +43.8%/+31.5% in the gate but bimodal on this machine (base alone
  4.58–7.47 ms), so re-run as five alternated pairs: −4.3%, +1.1%, +4.0%, −4.3%, +0.3% (noise);
  combining +1.0%/−1.5%; emoji_zwj_flags −1.8%/−1.2%; mixed −0.8%/+4.5%; `softwrap_heavy`
  +0.3%/+1.7%; `bench_lf_heavy` −4.2%/−4.8%; `bench_lf_heavy_bce` −5.1%/−6.3%;
  `flood_pipeline/seq_batch64` +0.3%/−0.3%, `seq_batch1` +1.3%/+0.9%.

#### 177.3 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `177.CN` entry.

**Review (2026-12-14), over `1ac7f008..4de1684d`:**

- **R1 (blocking, fixed):** a whole-row region scroll moved a row's `join` into the region's
  top slot, so a continuation pushed there claimed to continue the row above the region; 177.4
  made that common. The scroll paths now keep the top slot's own join (xterm keeps the wrap
  flag on the line that wraps), and a row pushed down below an inserted blank starts a new
  line. IL/DL share those primitives and are fixed with them (177.C2).
- **R2 (should-fix, fixed):** the extended placeholder read skipped compressed scrollback rows;
  the drop now restores that range first when a virtual-placement child exists.
- **R3 (should-fix):** the translated offset is reset by the shell's SIGWINCH redraw: 177.C3.
- **R4 (should-fix, fixed):** a dropped top row or a log gap (both unreachable) now goes to the
  live bottom; only an evicted top row goes to the oldest retained row. This settles the
  question left open in 177.2.
- **R5, R6, R10 (nits, fixed):** doc wording. **R7 (nit):** visibility of the two new handler
  methods. **R8 (nit, fixed):** the 168.C16, 168.C17 and 175.C1 entries name their fix.
  **R9 (nit, fixed):** IND, compressed-row and region-top tests added.
- **New benchmark:** `bench_region_scroll` (`buffer_row_bench.rs`; scrolls inside a partial
  DECSTBM region), added to the `freminal-bench-table` skill.
- **Gate (passed, maranello 9950X, two interleaved passes, base `4de1684d` plus the new bench):**
  no row over 5% in both passes after re-runs. `bench_region_scroll`: `lf_at_region_bottom`
  +2.0/+2.5%, `alt_lf_at_region_bottom` −0.9/−0.0%, `wrap_at_region_bottom` +1.9/+1.6%, `su`
  +1.1/+3.2%, `sd` +2.4/+3.5%, `il` +1.1/+1.4%, `dl` +2.9/+0.2%. `bench_lf_heavy` −0.9/+3.4%,
  `bench_lf_heavy_bce` −1.7/+1.4%, `softwrap_heavy` +1.8/+1.4%. `buffer_resize`: `reflow_width`
  −0.3/+0.9, cjk −4.9/−2.7, combining −8.6/−8.2, emoji_zwj_flags +1.1/+8.5 (single pass), mixed
  +2.9/+4.2, `shrink_height` +9.6/+16.2 in the gate but −1.9/−1.8/−4.1 on three alternated
  re-runs (noise), `grow_height` −10.9/−10.9 (re-run −7.1/−6.8/−2.3). `reflow_full_depth`
  −3.0..+4.6 except `compressed/widen` +7.5/+0.0 (single pass). `flood_pipeline` `seq_batch64`
  +1.2/−3.2, `seq_batch1` +1.5/−3.8. Suite 14123/14123; clippy, fmt, machete, fuzz-replay clean.
- **PR #627 review (2026-12-14, fixed):** the parked-screen resize built its throwaway buffer
  with an empty cluster table, so with the primary parked a placeholder stored as a cluster
  (text past the inline limit) was invisible to the placement floor and the drop could remove
  rows its virtual child covers. The parked resize now borrows the buffer's own table (moved
  in and back, no copy). No gate: the live-screen path is unchanged, and the parked-screen
  path has no benchmark in `freminal-bench-table` (it runs once per resize while the
  alternate screen is up), while the change itself adds only two moves of an owned table and
  no work per row. One test, failing before; `cargo xtask ci`, `check-windows` and
  fuzz-replay clean.

#### Task 177 cleanup entries

- **177.C1 — with DECLRMM on and full-width margins, the primary screen's region scroll is
  treated as column-confined.**
  - **Surface:** found in 177.4. `region_wrap_scrolls_whole_rows` (and the primary region
    scroll it describes) confines the primary screen's scroll whenever DECLRMM is enabled;
    the alternate screen confines only when the margins are narrower than the screen.
    Pre-existing.
  - **Impact:** xterm's `xtermScroll` scrolls whole lines whenever the margins are the full
    width (`scroll_full_line`), whatever DECLRMM is. With DECLRMM on and full margins, a
    region-bottom autowrap on the primary screen does not mark the continuation, and row
    metadata (line width, join) stays on its row instead of moving with the line.
  - **Fix and approach:** use the partial-margins test on the primary screen as on the
    alternate one, for the wrap and for the region scroll it predicts; check IND/LF/SU use
    the same predicate and that DECDWL rows move with their line as in xterm.
  - **Verification:** failing tests first (DECLRMM on, full margins, region-bottom wrap marks
    the continuation; a DECDWL row moves with its line); vttest goldens unchanged; the 177.4
    gate rows.
  - **Scheduling:** this task, after 177.4, as its own commit with its own gate.
  - **Deferred (2026-12-13, orchestrator decision with the maintainer away):** to a later
    session after PR #625 merges, because the fix needs `lines.rs`, which that PR changes.
    The attempt moved `scroll_slice_up_confined`, `scroll_slice_down_confined_n` and
    `region_wrap_scrolls_whole_rows` to `declrmm_margins_are_partial()` on both screens (SU,
    SD, LF/IND/NEL and RI at the region edges, IL/DL, the wrap scroll). 16 new tests, 9 of
    which failed before; vttest goldens unchanged. The scratch patch is
    `/tmp/opencode/t177-c1-wip.patch` (not durable; the description here is enough to redo
    it). Open decisions:
    - `freminal-buffer/tests/wide_glyph_wider_than_line.rs`,
      `primary_declrmm_column_scroll_keeps_the_double_width_row`, asserts the old rule with
      full-width margins; switch it to partial margins (`set_left_right_margins(1, 2)`) so it
      guards the confined case again.
    - `shift_placements_for_lines` (`lines.rs`) returns early whenever DECLRMM is on; it must
      use `declrmm_margins_are_partial()`, or IL/DL with full-width margins neither move nor
      delete sixel and iTerm2 placements.
    - The exposed blank row's background: the confined fill uses the current background
      (BCE, as xterm always does), the whole-row path uses default attributes (freminal's
      documented kitty-parity rule). With DECLRMM on, full margins and a non-default
      background, the fix changes it from BCE to default. Maintainer to rule.
    - Once done, the coverage rows that state the confinement rule (SU, SD, IL, DL, DECSLRM,
      `?69`, the SU/SD and DECSLRM summary rows, BCE if it changes, and `?7` / `?45`) say
      "margins narrower than the screen".
- **177.C2 — IL and DL leave a stale join at the region edges.**
  - **Surface:** 177.3 review (R1). IL/DL (`lines.rs`) shift whole rows with their `join`, so
    the row that lands next to an unchanged neighbour, or next to an inserted blank, can claim
    to continue a row it does not follow. Pre-existing; the same defect in the scroll paths
    (SU, SD, LF/IND/RI, the wrap scroll) is fixed in the 177.3 review fixes.
  - **Impact:** reflow, `?45` and wrapped-URL grouping can join across an IL/DL boundary.
  - **Fix and approach:** the rule the scroll paths use (xterm keeps the wrap flag on the
    line that wraps): the first slot keeps its pre-shift join, a row that now follows an
    inserted blank becomes a new logical line, rows that move together keep their joins.
  - **Verification:** failing tests first for IL and DL inside a region with a wrapped pair
    and a line straddling the region top; vttest goldens unchanged; `bench_cursor_ops`.
  - **Scheduling:** with 177.C1, in the later session after PR #625 merges (`lines.rs`).
  - **Resolved (2026-12-14) by the R1 fix:** IL and DL scroll through the same
    `scroll_slice_up` / `scroll_slice_down` primitives, so the top-slot rule reaches them
    without a `lines.rs` change; IL and DL tests are in `region_edge_join_tests.rs`.
- **177.C3 — a scrolled-back view does not survive the shell's redraw after a resize.**
  - **Surface:** 177.3 review (R3). `handle_incoming_data` resets the scroll offset to 0 on any
    output, and bash (readline) and zsh (zle) redraw the prompt on SIGWINCH, so at an
    interactive prompt 177.2's translated offset lasts one PTY read.
  - **Impact:** the 168.C17 symptom is fixed only while the foreground program prints nothing
    after the resize.
  - **Fix and approach:** a maintainer decision about auto-scroll on output (for example,
    keep a scrolled-back view while output arrives, as some terminals do); then the
    implementation and a manual check in a real shell.
  - **Verification:** per the decision; a manual check needs the desktop.
  - **Scheduling:** with 177.C1 and 177.C2, in the later session after PR #625 merges; the
    maintainer rules first.

---

### Task 178 — decomposition

**Recon.** `enumerate_monospace_families` (`font_manager.rs:1304`) keeps faces whose fontdb
`monospaced` flag (the `post` table's `isFixedPitch`) is set. The bundled CaskaydiaCove
faces have `isFixedPitch` 0, so an installed non-Mono Nerd Font is missing from the
picker; loading it by name already works. The list comes from the system database only;
the bundled font is always the first entry. The picker is built on the GUI thread when
Settings opens.

**Maintainer rulings (2026-12-13).**

- **R178.1:** a family is listed if fontdb flags it monospaced, or if a face maps at least
  90 printable ASCII characters (U+0020–U+007E) that all have the same non-zero advance.
- **R178.2:** the check runs on the existing per-process fallback-index build thread; the
  picker uses fontdb's flag until the index is ready.
- **R178.3:** the test uses a small OFL proportional subset font added to
  `freminal/tests/data/fonts`.

#### 178.1 — Uniform-ASCII detection in the fallback index

- **Scope:** `freminal/src/gui/font_fallback_index.rs` and tests; the new fixture font and
  its licence note.
- **What:** a pure function over a face's data deciding R178.1 (early exit on the first
  differing advance), and a per-family "uniform ASCII" set recorded while the index is
  built, exposed by the index.
- **Tests:** the bundled CaskaydiaCove Regular counts; the proportional subset does not; a
  face with fewer than 90 mapped ASCII characters does not; the index exposes the family.
- **Gate:** `fallback_index/build/200_faces`, 5%, quiet slot.
- **Done (2026-12-13):** `has_uniform_ascii_advances` (unscaled advances, exact compare,
  stops at the first difference) runs on the parsed face inside the index build; the index
  records indexed faces' family names and exposes `FallbackIndex::has_uniform_ascii`. Seven
  new tests (25 in the module). Fixtures: a Noto Sans `NotoSans-v2.015` printable-ASCII
  subset (proportional), plus two subsets of the bundled CaskaydiaCove Regular mapping 89 and
  90 ASCII characters, which pin the threshold exactly (added beyond R178.3's one fixture);
  provenance and regeneration commands in `ATTRIBUTIONS.md`.
- **Gate (2026-12-13, 9950X, two interleaved quiet passes, base `4fb68b9b`):**
  `build/200_faces` 0.699 → 0.897 ms (+28.3%) and 0.670 → 0.926 ms (+38.1%);
  `lookup/hit` −1.0% / +0.0%; `lookup/miss` −4.9% / +0.4%. Over the 5% gate; **accepted by
  the maintainer** (2026-12-13): about 1 µs per face, roughly +5 ms on ~4,770 system faces,
  paid once per session on the background index thread, never on the GUI thread.

#### 178.2 — The picker uses it

- **Scope:** `freminal/src/gui/font_manager.rs` (`enumerate_monospace_families`) and its
  test (161.C8).
- **What:** union of fontdb's flag and the index's set once the index is ready.
- **Tests:** with a ready index the non-Mono family is listed; before it is ready, today's
  list; the sort, dedup and filter guards from 161.C8 still fail when removed.
- **Done (2026-12-13):** a face of the manager's own database is listed if fontdb flags it
  monospaced or, once the index is ready, one of its family names is in the index's set
  (so only families the manager can load appear). A qualifying face lists all its names, as
  before, so CaskaydiaCove appears as both `CaskaydiaCove NF` and `CaskaydiaCove Nerd Font`.
  Two new tests (ready index lists it once and keeps a proportional family out; a ready
  index without the family adds nothing) beside the unchanged not-ready test; removing the
  index branch, the sort, the dedup or the flag filter each fails a test.

#### 178.3 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `178.CN` entry.
Manual check (R12): Settings lists `Caskaydia Cove Nerd Font` on a machine with it
installed.

- **Done (2026-12-13):** one reviewer pass, no blocking findings. Fixed: R1 (stop as soon
  as more than five printable ASCII characters are unmapped; same result, cheaper for the
  many faces with little ASCII), R3 (the index test checks every family name of the face),
  R4 (`ATTRIBUTIONS.md` says "no layout features": the subsets keep empty GSUB/GPOS/GDEF),
  R5 (module doc), R6 (doc comments of the picker callers in `terminal/widget.rs` and
  `settings.rs`, outside the subtask scopes, doc-only), R7 (test import), R8 (the list grows
  the next time Settings opens). R2 became 178.C1. The manual check is the maintainer's.

#### 178.C1 — Symbol-encoded fonts can count as uniform ASCII

- **Where:** `has_uniform_ascii_advances` in `freminal/src/gui/font_fallback_index.rs`
  (found by the 178.3 review).
- **Impact:** for a symbol (platform 3, encoding 0) cmap, swash's `Charmap::map` falls back
  from U+0020–U+007E to U+F020–U+F07E, so a symbol or dingbat font whose glyphs share one
  advance would count as mapping printable ASCII and be offered in the picker, though it
  draws no text. Rare (symbol fonts are almost always proportional), and harmless beyond a
  useless picker entry.
- **Decision needed:** whether R178.1's "maps" includes swash's symbol aliasing.
  (a) Keep it: the index's coverage lookup already treats those faces as covering ASCII,
  and the rule stays exactly `map`-based. (b) Exclude it: pass `false` for a face whose
  build recorded any symbol aliases; test with a hand-patched symbol cmap of the Ascii90
  fixture (the existing `with_symbol_cmap` helper's pattern).
- **Scheduling:** Task 178, before its merge, once the orchestrator or maintainer picks
  (a) or (b); (a) closes it with no code change.
- **Ruling (2026-12-13):** (b), exclude them.
- **Done (2026-12-13):** a printable-ASCII character counts as mapped only if the cmap's
  `enumerate` lists it directly (swash's symbol alias never appears there); the index build
  records those code points in a 128-bit set during its existing enumeration, and the check
  skips the `map` call for any character not in it. Coverage lookups keep the alias. Two
  tests, failing first: a copy of the Ascii90 fixture with its cmap replaced by a symbol
  subtable over U+F020–U+F079 (built in the test, no new fixture) no longer qualifies, and
  an index over it records no family while `lookup('A')` still finds it.

#### 178.C2 — Lookup miss slower after the final Task 178 commits (record measurement)

- **Where:** `fallback_index/lookup/miss` in `freminal/benches/font_fallback_bench.rs`.
- **Measured (2026-12-13, desktop `maranello`, power profile `performance`, quiet checks
  before every run, two interleaved passes; base `4fb68b9b`, head `f90e7bbe`):**
  `build/200_faces` +9.2% / +8.5% (down from the +28.3% / +38.1% accepted at the 178.1
  gate, as R1 and 178.C1 predicted); `lookup/hit` +0.5% / +0.3%; `lookup/miss`
  +12.1% / +8.2% (about 185 → 205 ns), against −4.9% / +0.4% at the 178.1 gate.
- **Likely cause (not confirmed):** the lookup code and `IndexedFace` are unchanged since
  the gate; the later commits add only build-time state (the family set and the direct
  ASCII bitmap). A miss binary-searches every face's ranges, so a different allocation
  layout of those ranges after a busier build would show up there. Confirm with
  instruction counts (equal counts mean layout) before changing anything.
- **Impact:** about 20 ns per lookup of a codepoint no font covers, which is paid once:
  the result is cached (`system_fallback_cache`).
- **Scheduling:** reported to the maintainer (over the 5% gate, so not optimised around);
  disposition at the next session.

---

### Task 179 — decomposition

**Recon.** CI coverage is one job (`ci.yml`, `cargo xtask coverage`, uploaded with no
flags; `codecov.yml` has only an ignore list). `cargo-llvm-cov` is in every dev shell
through `ciRustTools`, including `wayland-test` (confirm when the task starts; if missing,
`flake-dev-shell-discipline` applies). `cargo xtask test-wayland` builds then runs the
`harness = false` test under sway; the focus-thief client is the same binary and inherits
`LLVM_PROFILE_FILE`. The workflow is dispatch-only.

**Maintainer ruling (2026-12-13).** **R179.1:** a `--coverage` switch on
`cargo xtask test-wayland` (off by default), a Codecov `wayland` flag with carryforward, and
a job timeout raised above 30 minutes for the cold instrumented build.

#### 179.1 — `test-wayland --coverage`

- **Scope:** `xtask/src/wayland_test.rs`, `xtask/src/main.rs` (the switch), tests.
- **What:** with the switch, the build and run steps go through `cargo llvm-cov --no-report`
  (with `--no-clean` on the run step if the build step's artifacts would otherwise be
  cleaned; verify by experiment), then a bounded `cargo llvm-cov report --lcov` to
  `target/lcov-wayland.info`. Without the switch nothing changes.
- **Tests:** the command lines built with and without the switch; a local run with the
  switch passes three times in a row within the existing test timeouts (no timeout is
  widened; `flaky-tests-are-bugs`) and the report covers the Wayland guest files.

**Done (2026-12-13).** `--coverage` maps to `CoverageMode::On`. Experiment findings:

- `cargo llvm-cov test` rejects `--no-run`, so the coverage build step runs the binary
  without the gate (it skips and exits 0). The build step now strips the gate and every
  foreign session variable in both modes, so it can never reach a session.
- `--no-report` implies `--no-clean` (and rejects it), so no rebuild happens. Profiles
  accumulate across runs, so `cargo llvm-cov clean --profraw-only` runs after the build.
- The bounded report (`REPORT_TIMEOUT`, 5 min) runs after sway is stopped.

No timeout was changed. Three consecutive `--coverage` runs passed (6–7 s warm; pastes
10–31 ms). Lines hit / found: `wayland/state.rs` 321/428, `wayland/mod.rs` 90/127,
`freminal-windowing/src/clipboard.rs` 178/213, `freminal-windowing/src/app_reads.rs` 50/63.
13805 tests pass.

#### 179.2 — Workflow and Codecov flag

- **Scope:** `.github/workflows/wayland-test.yml`, `codecov.yml`.
- **What:** run with `--coverage`, upload `target/lcov-wayland.info` with the pinned
  `codecov/codecov-action` (exact-tag comment, `ci-workflow-setup`) and `flags: wayland`;
  `flag_management` with carryforward for `wayland`; job timeout raised.
- **Verification:** `actionlint` and the pre-commit hooks. A dispatch needs the
  maintainer's go-ahead.

**Done (2026-12-13).** The workflow runs `cargo xtask test-wayland --coverage` and uploads
`target/lcov-wayland.info`. The upload uses the pin from `ci.yml` (`v7.1.1`) with
`flags: wayland`, `disable_search: true` and `fail_ci_if_error: false`. The job timeout is
now 75 minutes: the xtask's 45-minute build bound plus Nix setup and the run.
`codecov.yml` gains `flag_management` with `wayland` set to carryforward. Codecov's
validate endpoint accepts it. `actionlint` and the pre-commit hooks pass. Nothing was
dispatched; the first flagged upload needs a dispatch with the maintainer's go-ahead.
Carried-forward hits are reused as uploaded, not moved to follow edits. A PR that changes the
Wayland guest files should therefore have the workflow dispatched on its head before
`codecov/patch` is read. The workflow and `codecov.yml` comments say so.

#### 179.3 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `179.CN` entry.

**Done (2026-12-13).** No blocking findings. All six were fixed, so no `179.CN` entries:

- **R1:** carryforward reuses hits as uploaded. The workflow, `codecov.yml` and the 179.2
  note now say to dispatch on the head of a PR that changes the guest files.
- **R2:** a previous `target/lcov-wayland.info` is deleted before a `--coverage` build.
- **R3:** the report path is anchored at the workspace root. The lead's own check then found
  that `--coverage` run from `xtask/` wrote an empty report: `cargo llvm-cov report` picks
  its package from the working directory. Every spawned cargo command now starts in the
  workspace root, and an empty report or one with no `SF:` record fails the run.
- **R4:** the unused `Default` on `CoverageMode` is gone; a clap-parse test replaces it.
- **R5:** the step order is a pure `phases()` function, and a test pins it.
- **R6:** the note paths are fixed.

13812 tests pass. `--coverage` passes from the root and from `xtask/`, each with 27 `SF:`
records.

---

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
  (a bug found along the way, a cleanup entry scheduled into this batch); in the event those
  follow-ons were Tasks 168, 169 and 171–173. Tasks 103 and 141–145, Tasks 97 and 170
  (scheduled into v0.13.2 on 2026-12-12), and Tasks 174 and 175 (deferred from 163.7 and
  168.9), and Tasks 176–179 (from the PR #622 review) are a separate, later PR on their own integration branch, cut from `main` after
  this one merges.
- **R11 — Every fuzz finding is fixed in this PR (2026-12-11).** A crash, OOM, timeout or
  leak that a fuzz target finds during this work (a harness change in Task 165, a short
  local run, or the 165.6 verification run) is fixed before the PR lands, with its
  reproducer in `fuzz/regressions/` and a regression test in the owning crate
  (`freminal-trust-boundary`). The bar for the PR: `cargo xtask fuzz-smoke` (every target,
  the CI smoke length) passes three runs in a row with nothing new, so the nightly keeps
  exploring instead of rediscovering the same crash. Longer runs in CI catch the rest.
  A finding outside a lane's scope becomes its own follow-on task (as 165.C3 became Task
  168), not a deferred entry.
- **R12 — Manual testing comes last (2026-12-12).** Every manual check and desktop run
  (162.8, 163.7, 160.12, 160.13, 166.3, 167.3 and Task 161's checklist) runs once all of
  Activation 1 is merged into the integration branch, against the integration build. A task
  merges when its code, gates and review are done; its manual check is no longer a merge
  condition. Findings from that pass are fixed afterwards, on short follow-on branches, in
  this PR. The only exception is a desktop run needed to decide what work to do (as the
  Task 166 repro was).

### Durable decisions to carry over at retirement

When this plan is retired (`freminal-retire-plan`), these Activation 1 decisions move to
`DESIGN_DECISIONS.md` (160 and 161 already have entries):

- 162: the forward tag cursor, the borrowed run-cache key and the inline-entry run cache; the
  R8 rulings on 162.6, 162.7 and 162.10.
- 163: the append-without-blank fast path, the single spare cell vector (capped at 512 cells),
  the boxed cache slot; why 163.6c, 163.6d-2 and 163.C5 were dropped; why the flood
  comparison measures occupancy (Task 174).
- 164: the per-session background coverage index, the walk fallback while it builds, the
  bounded system-fallback cache.
- 166, 167: the pending-shader-clear handling; chrome fonts resolved once per process and
  skipped on size-only changes.
- 168: the resize rule (content-blank rows below the cursor, image rows never dropped, only
  as many as keep the cursor's line on screen), the reflow-log cut, reverse index above the
  region, mode 1045 per xterm.
- 172, 173: the Nix fileset and version-only describe; the O(1) debug consistency check.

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
| H    | `task-169/ci-pin-comments`     | `/home/fred/GitHub/freminal-169` | After 160 and 165 merge                      |
| I    | `task-171/esc-dense-strings`   | `/home/fred/GitHub/freminal-171` | Now (follow-on from 165.C5)                  |
| J    | `task-172/nix-stable-drv`      | `/home/fred/GitHub/freminal-172` | Now (maintainer request)                     |
| K    | `task-173/cheap-debug-check`   | `/home/fred/GitHub/freminal-173` | Now (follow-on from 165.C6)                  |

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

**Done (2026-12-12, desktop session 2).** AC, power-saver, 2.0 GHz cap, 60 Hz Hyprland;
BASE `c70db3dc` (v0.13.1, the hybrid clipboard) against HEAD `ad85b8ee`. Wakes per update:

| Workload | BASE  | HEAD  | Main thread (BASE → HEAD) |
| -------- | ----- | ----- | ------------------------- |
| spinner  | 9.56  | 8.53  | 6.62 → 5.60               |
| btop     | 31.40 | 29.67 | 20.73 → 18.77             |

- The whole drop is main-thread timer wakes (spinner 1.89 → 0.95, btop 4.93 → 2.93);
  Hyprland socket wakes and frames per update are unchanged.
- No `smithay-clipboard` thread on either build, and no clipboard thread alive at idle.
- The planned third comparison (the hybrid forced off) cannot be built any more: HEAD has
  no smithay clipboard and BASE has no switch for it.
- Artifacts: `/tmp/opencode/desktop-2/` (scratch).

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

The unfocused-copy row needs `[security] allow_clipboard_write = "all"`: the default,
`"active_pane"`, drops an OSC 52 write from an unfocused window by design.

**Results (2026-12-13, maintainer, Hyprland, desktop, release build of `6de19b2a`).**
Every Hyprland row passed. The OSC 52 query reply was checked with
`allow_clipboard_read` both off (an empty reply) and on.

- **Unfocused copy:** the first try dropped the write. The debug log showed the
  `ActivePane` policy refusing it, which is correct. With `"all"` the copy landed through
  the fallback. The row's missing setting is now noted here and in `PROFILING.md`.
- **macOS and Windows:** deferred by maintainer ruling. They are not a gate for this PR.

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
- **Ruling (maintainer, 2026-12-12):** keep the deferred delivery. The paste lands in the
  pane that asked, through the paste guard, when the user returns to it. Nothing goes
  where the user did not aim it. Closed.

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

#### 160.C14 (from the R12 manual pass) — The unfocused-copy fallback has no live test

- **Where:** `freminal-windowing/tests/wayland_clipboard.rs`.
- **Impact:** a copy made without keyboard focus (an OSC 52 write under
  `allow_clipboard_write = "all"`) goes through the data-control fallback, and only the
  manual checklist exercised it. Its first manual run looked like a failure; the debug log
  showed the default `"active_pane"` policy dropping the write, by design.
- **Fix:** the live headless-sway test starts a second client whose window takes keyboard
  focus, copies to CLIPBOARD and PRIMARY, reads both back with `wl-paste`, then repeats the
  focused round trips. No production change.
- **Fixed (2026-12-13)** in `ad8cceae`; `test-wayland` passed three runs in a row.

#### 160.C15–160.C23 (PR #622 review) — Clipboard and windowing findings

Fixed on `task-160/pr-review-clipboard` (merge `422572e9`), each with tests unless noted:

- **160.C15 (review #6):** wake-count assertions could fail at random, because the queue
  publishes a read before it calls the waker. A test-only waker now signals a channel, and
  the tests wait for it before asserting. No timeout was lengthened. `aea38642`.
- **160.C16 (#9):** the trickle test runs on an injected clock that advances only after a
  read returns data. `aea38642`.
- **160.C17, 160.C18 (#10, #11):** the pipe comments in `source.rs` are corrected; the
  slow-reader test gates its reader until the pipe is full instead of relying on a sleep.
  `57547028`.
- **160.C19 (#13):** `remove_seat` releases the seat's objects. Not unit-tested: it needs
  live Wayland objects. `35b66ea7`.
- **160.C20 (#14):** completed reads no longer count toward the 16-read limit. `083eafe1`.
- **160.C21 (#15):** when the answer rounds run out, the loop posts a `ClipboardReadReady`
  wake so the remainder is not stranded. `1d5ce9db`.
- **160.C22 (#17):** on Windows, Shift+Insert pastes whenever Ctrl is not held, as
  egui-winit 0.38 does. `89e79342`.
- **160.C23 (#20):** both test fakes report the kind that was requested. `083eafe1`,
  `89e79342`.

#### 160.C24 (PR #622 review #8) — The local copy is kept per selection kind, not per seat

- **Impact:** on a multi-seat session, a read on one seat could be answered from the copy
  made on another. Single-seat systems (virtually all) are unaffected.
- **Fix:** key the owned copies by seat and kind, and resolve the reading seat first.
- **Scheduling:** Task 176 (v0.13.2, second PR).
- **Fixed (2026-12-13)** in 176.1 (`22af3272`).

#### 160.C25 (PR #622 review #18, #19) — A text-field paste lands where focus is on arrival

- **Impact:** since reads became asynchronous, moving focus from one Settings text field to
  another while a foreign read is pending (at most the 2 s stall timeout) pastes into the
  second field. The middle-click form follows the pointer instead.
- **Fix:** record egui's focused (or targeted) widget id with the request and drop the
  paste if it has changed, as the terminal path does for panes (160.C13).
- **Scheduling:** Task 176 (v0.13.2, second PR).
- **Fixed (2026-12-13)** in 176.2 (`4941619d`, plus the focus-gate follow-up).

#### 160.C26 (PR #622 review #12) — Own-copy answers after a silently rejected selection

- **Impact:** if a compositor silently rejects freminal's `set_selection` (for example
  because a data-control client set a newer selection) without destroying freminal's
  source, the guest would keep answering pastes from its local copy. wlroots destroys a
  rejected source, which sends `cancelled` and clears the copy; other compositors are
  unverified.
- **Scheduling:** Task 176 (v0.13.2, second PR).
- **Fixed (2026-12-13)** in 176.3 (`b017c320`): a sync-confirmed copy (R176.1). The GNOME and KDE
  manual check stays deferred (R7 of Activation 1).

---

## Task 161 — PRIMARY selection (v0.13.2)

**Goal.** freminal takes part in the PRIMARY selection, as other Linux terminals do. A
settled terminal selection becomes PRIMARY, and a middle click pastes PRIMARY through the
normal paste path. A Shift override lets the user select and middle-click paste while an
application has mouse reporting on (R4). Added on 2026-12-08 from 156.C8.

**Built on Task 160.** It sets PRIMARY with `WindowHandle::set_clipboard_text(Primary, …)`
and reads it with `WindowHandle::request_clipboard_text(window, Primary)`, which returns its
own `ReadToken`; the answer arrives in `App::on_clipboard_text`. egui-winit no longer
produces `MiddleClickPaste` (160 turned its clipboard off), so freminal handles the middle
button itself. On macOS and Windows PRIMARY is not supported, and the feature is inert
there.

**Decisions taken at activation.**

- **Triggers.** PRIMARY is set when a selection settles:
  - a drag release (`finalize_selection_drag`, `freminal/src/gui/terminal/input.rs`);
  - a double- or triple-click word or line selection (these settle through the same
    release path: the press sets anchor and end, the release finalises);
  - an interrupted drag being finalised (`finalize_interrupted_drag`, in `widget.rs`'s
    `show`);
  - select-all (`PerWindowState::select_all_in_active_pane` in `actions.rs`, used by the
    menu and the binding, and the context menu's `ContextMenuAction::SelectAll` in
    `widget.rs`).
- **Clearing.** A cleared selection leaves PRIMARY as it is, as kitty and most peers do.
  Ownership is not released.
- **Middle click on an inactive pane** focuses that pane and pastes into it.
- **No size cap** is added for PRIMARY. The selection is the user's own, and an explicit
  Copy has no cap either.
- **Config:** a new `[selection]` section with `primary_on_select = true` and
  `middle_click_paste = true`. These are TOML toggles, so `bool` is correct
  (`freminal-state-representation`). Values passed into the input code are named enums:
  `PrimaryOnSelect::{Enabled, Disabled}` and `MiddleClickPaste::{Enabled, Disabled}`.
- **Guard mode of a middle-click paste.** It is `PasteGuardMode::Enforced`, recorded with
  the read's token (see the reconciliation below; this replaces the activation-time
  `PasteOrigin` design).
- **Not in scope:** OSC 52's `p` selector.

**Reconciliation against Task 160 as built (2026-12-12, task lead).** Task 161 was written
before 160's API settled. Read against the code at `63a544b6`:

- **The app cannot ask whether PRIMARY is supported.** `Clipboard::supports` exists only
  inside `freminal-windowing`, and on the Wayland guest it depends on the compositor
  (`has_primary_selection`), not only on the platform. 161.3 therefore adds
  `WindowHandle::clipboard_supports(kind) -> bool`, answered from the clipboard host when
  the handle is built (false before the clipboard exists). The terminal widget caches it
  per frame as a named enum, `PrimarySupport::{Available, Unavailable}`.
- **`PasteRequest` and `PasteGuardMode::resolve` no longer exist** (160.C1 deleted them).
  The guard mode travels with the read's token in `ClipboardReads::track_paste(token, pane,
  mode)`, and `complete_clipboard_read` stashes the pane's `PendingPaste` with it. A stale
  request can no longer change another paste's guard, so `PasteOrigin` is not needed. A
  middle-click paste is tracked with `PasteGuardMode::Enforced`, and an empty or
  unsupported answer is already dropped there (`pasted_text`). The 160.C13 ruling (deferred
  delivery to the asking pane) applies unchanged; the pane has just been focused.
- **The copy tracker matches replies by count.** `CopyTracker` keeps one counter of
  outstanding `ExtractSelection` replies and a single in-flight slot. Two destinations need
  a FIFO of outstanding requests, each tagged with its destination, because the PTY thread
  answers in order on one channel.
- **Middle-click into egui text fields (160.C4) belongs in `freminal-windowing`.** The app
  cannot add events to egui's raw input; the windowing layer already intercepts text-field
  pastes (160.8, `PendingPastes`, `inject_paste`). So 161.5 adds the text-field half there.
- **Shift+drag also needs the out-of-frame motion report gated.** Motion reports are sent by
  `terminal/pty_mouse_report.rs` (`maybe_send_immediate_motion_report`), not only by
  `write_input_to_terminal`. 161.4's scope adds it.
- **Pane focus from a click** is returned by `write_input_to_terminal`
  (`WriteInputResult::left_mouse_button_pressed`) through `FreminalTerminalWidget::show`'s
  return value to the pane loop in `app_impl.rs`, which holds the `WindowHandle`. A middle
  click travels the same way.
- **Benchmarks:** none of `freminal-bench-table`'s groups covers `input.rs`,
  `copy_request.rs`, `clipboard_reads.rs` or the windowing middle-press path, so no subtask
  is gated.

### 161.1 — Config: `[selection]` section

**Done (2026-12-12).** The enums live in `freminal-common/src/selection_policy.rs` and
convert from `&SelectionConfig`. The checkboxes are on the UI tab; Settings Apply already
reaches both widget apply paths, so `settings_dispatch.rs` is unchanged.

- **Scope:**
  - `freminal-common/src/config.rs`: `SelectionConfig`, `Default`, `ConfigPartial`,
    `apply_partial`, and the `every_config_section_survives_partial_merge` assertion and
    destructure;
  - the two enums `PrimaryOnSelect` and `MiddleClickPaste`, in `freminal-common` beside the
    config (each with `from_config`-style conversion from the TOML `bool`);
  - `config_example.toml`;
  - `nix/home-manager-module.nix`;
  - `freminal/src/gui/settings.rs`: two checkboxes, each with a hint noting that the
    feature is inert on macOS and Windows;
  - `freminal/src/gui/settings_dispatch.rs`: hot-apply, if the existing apply path needs an
    arm;
  - `freminal/src/gui/terminal/widget.rs`: two new `FreminalTerminalWidget` fields,
    `primary_on_select: PrimaryOnSelect` and `middle_click_paste: MiddleClickPaste`, set at
    construction and in both `apply_config_changes` and `apply_config_changes_no_ctx`
    (as `macos_option_as_alt` is). Nothing reads them yet.
- **What:** follow `freminal-config-options` item by item.
- **Tests:** round trip, partial merge (the guard test), defaults, and the widget fields
  following construction and both apply paths.

### 161.2 — Copy tracker: a destination per in-flight copy

**Done (2026-12-12).** `poll` returns `CopyPolls { clipboard, primary }`; a reply with no
request outstanding is discarded.

- **Scope:** `freminal/src/gui/panes/copy_request.rs` and its tests; the callers of
  `CopyTracker::begin` and of the poll (`actions.rs`, `terminal/input.rs`,
  `terminal/widget.rs`, `panes/reflow_anchors.rs` tests); `freminal/src/gui/app_impl.rs`
  (the completion after `poll_all_panes`, in `update`).
- **What:**
  - `CopyDestination::{Clipboard, Primary}`.
  - `CopyTracker` keeps one in-flight slot per destination, so a PRIMARY extraction never
    replaces an explicit Copy, or the reverse.
  - The outstanding-reply counter becomes a FIFO of the destinations of requests sent and
    not yet answered. A reply answers the front entry, and is that destination's answer only
    when no later request for the same destination is still outstanding (the rule the
    counter implemented, per destination). Each slot keeps its own deadline.
  - `begin` takes the destination.
  - `poll` reports each destination's outcome on its own (one frame can complete both), and
    `CopyPoll::Copied` and `CopyPoll::TimedOut` carry the destination. `poll_all_panes`
    yields one `PaneCopyOutcome` per non-quiet outcome. `earliest_copy_deadline` covers both
    slots.
  - `remap_held_selection` applies to the slot that holds a selection (only a Clipboard copy
    with `ClearIfUnchanged` does).
  - Completion in `update`:
    - `Clipboard` keeps today's behaviour (`ctx.copy_text`, the "Copied" toast, and the
      "Copy failed" toast on timeout);
    - `Primary` calls `handle.set_clipboard_text(SelectionKind::Primary, text)`, raises no
      toast on success or timeout (a timeout is logged at `debug`, no payload), and applies
      no `SelectionAfterCopy` clearing (it is begun with `SelectionAfterCopy::Keep`).
  - No caller begins a Primary copy yet; 161.3 does.
- **Tests:** both slots in flight at once; replies interleaved across destinations (a
  superseded request's reply discarded per destination); a timeout in one slot leaves the
  other; no toast for Primary; the existing tests unchanged in substance.

### 161.3 — Set PRIMARY when a selection settles

**Done (2026-12-12).** `WindowHandle::clipboard_supports` reads a `SelectionSupport`
snapshot of the host. An interrupted drag publishes only on the frame that ends it. The
context menu's dispatch gained one parameter under its existing `too_many_arguments` allow.

- **Scope:**
  - `freminal-windowing/src/lib.rs` and `freminal-windowing/src/event_loop.rs`:
    `WindowHandle::clipboard_supports(kind: SelectionKind) -> SelectionAvailability` (a `bool`
    until the final review), answered from the
    clipboard host at handle construction (all four construction sites), false before the
    clipboard exists; with a test;
  - `freminal/src/gui/terminal/input.rs` (`finalize_selection_drag` and its two callers);
  - `freminal/src/gui/terminal/widget.rs` (the interrupted drag, the context menu's
    select-all, a `primary_support: PrimarySupport` field and the parameter plumbing into
    `write_input_to_terminal`);
  - `freminal/src/gui/actions.rs` (select-all);
  - `freminal/src/gui/app_impl.rs` (set the widget's `PrimarySupport` from
    `handle.clipboard_supports(SelectionKind::Primary)` in `update`, before the panes);
  - a new helper module, `freminal/src/gui/terminal/primary_selection.rs`, which issues the
    `InputEvent::ExtractSelection` for the settled selection and calls
    `copy_request.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, now)`;
  - tests.
- **What:**
  - At each trigger, and only when `PrimaryOnSelect::Enabled` and
    `PrimarySupport::Available`, send `ExtractSelection` for the settled selection with
    destination `Primary`.
  - A selection that collapses to nothing sends nothing.
- **Tests:**
  - every trigger sends exactly one extraction;
  - the config off sends none; PRIMARY unavailable sends none;
  - a collapsed selection sends none;
  - a drag still in progress sends none.

### 161.4 — Shift override while mouse reporting is on

**Done (2026-12-12).** The decision lives in `terminal/shift_override.rs`. `ViewState`
carries `override_presses: OverridePresses` (left and middle tracked separately, so
overlapping presses pair) rather than one `Option`. The window's held-button state became
`HeldPress`, which records whether Shift was down at the press, so the out-of-frame motion
hook is silent for a Shift-started press before the frame records it, without silencing an
ordinary drag that Shift joined later (scope widened to `window.rs` for this). "Reporting
on" means the four tracking levels; `MouseTrack::Query` does not count.

- **Scope:** `freminal/src/gui/terminal/input.rs` (the `PointerButton` and `PointerMoved`
  arms, and the `effective_mouse_tracking` gate), `freminal/src/gui/mouse.rs`
  (`handle_pointer_button`) if it needs to change, `freminal/src/gui/view_state.rs` (a
  field naming the press the override took), and
  `freminal/src/gui/terminal/pty_mouse_report.rs` (`maybe_send_immediate_motion_report`),
  with their tests.
- **What:**
  - While mouse reporting is on, a Shift+left press, the drag after it, and its release do
    terminal selection exactly as with reporting off, and nothing is reported: no button
    report, no frame-time motion report and no immediate motion report while that selection
    is in progress.
  - `ViewState` records the press the override took, as
    `override_press: Option<egui::PointerButton>`. The release of that button is handled
    as the override's (the selection ends, or nothing for the middle button) and is not
    reported, whether or not Shift is still held.
  - A Shift+middle press is taken by the override (recorded the same way) and not reported;
    161.5 makes it paste.
  - Wheel events, and buttons without Shift, are reported as today.
  - Shift+right (the context menu) is unchanged.
  - The selection settles through the same path as without reporting, so 161.3's trigger
    fires for it.
- **Tests:**
  - with reporting on, Shift+left drag selects and reports nothing (button and motion,
    including the immediate-report hook);
  - without Shift, it reports as before;
  - a release without Shift after a Shift press still ends the selection, and is not
    reported;
  - a Shift+middle press and its release are not reported;
  - the existing mouse-report vector tests stay green.

### 161.5 — Middle-click paste

**Done (2026-12-12).** The gate is `terminal/middle_click.rs`
(`MiddleClickPolicy::request_for`); `clipboard_reads::begin_middle_click_paste` focuses the
pane and tracks the read `Enforced`. The windowing half is `paste::middle_click_read` plus a
`Delivery` on each `PendingPastes` entry; the press position comes from the window's pointer
history (logical points, valid while egui zoom stays unused). An inactive pane whose
application would receive the press is neither focused nor pasted into. `test-wayland` passes.

- **Scope:**
  - `freminal/src/gui/terminal/input.rs`: a middle-press branch, including inactive panes
    (which today detect only a left press), and a new `WriteInputResult` field
    `middle_click_paste: MiddleClickPasteRequest::{NotRequested, Requested}`;
  - `freminal/src/gui/terminal/widget.rs`: carry it out of `show` beside
    `left_mouse_button_pressed`;
  - `freminal/src/gui/app_impl.rs`: in the pane loop, focus the pane if inactive, then
    request the read and track it;
  - `freminal/src/gui/clipboard_reads.rs` (and `actions.rs` if the request helper is shared
    with `request_paste`);
  - `freminal-windowing/src/event_loop.rs`, `freminal-windowing/src/paste.rs` and
    `freminal-windowing/src/egui_integration.rs`: the egui text-field half (160.C4);
  - tests.
- **What:**
  - A middle press inside a pane's terminal rect requests a paste when:
    - mouse reporting is off for that pane, or Shift is held (161.4); and
    - `MiddleClickPaste::Enabled`; and
    - `PrimarySupport::Available`.
  - If the pane is inactive it is focused first, as a left click does.
  - The request is `handle.request_clipboard_text(window_id, SelectionKind::Primary)`, and
    the token is recorded with `ClipboardReads::track_paste(token, pane, PasteGuardMode::Enforced)`.
    Completion then stashes that pane's `PendingPaste` through the existing
    `complete_clipboard_read`; bracketed paste, the paste guard, broadcast and the
    held-pane gate apply unchanged.
  - Empty or unsupported completions do nothing (already true of `complete_clipboard_read`).
  - **160.C4 (windowing):** a middle press in a window whose focused egui widget is a text
    field (`FocusedWidget::TextField`), when the clipboard supports PRIMARY, reads PRIMARY
    through the windowing layer's own paste reads (`PendingPastes`, so the in-flight cap
    applies) and, on completion with text, injects
    `egui::Event::MiddleClickPaste { pos, text }` at the press position into that window if
    it still exists. `TextEdit` consumes it when the pointer is over it. The press itself
    still reaches egui as before. No read is made for any other middle press.
- **Tests:**
  - the gating matrix (reporting × Shift × config × supported);
  - an inactive pane is focused, then pasted into;
  - the guard applies to a PRIMARY paste (it is tracked `Enforced`);
  - an empty completion does nothing;
  - the windowing decision function for the text-field read (focused widget × supported ×
    button), and injection on completion into an existing window only.
  - Use the `key_vector_tests` driver and the `clipboard_reads.rs` test harness.

### 161.6 — Documentation and manual checklist

**Docs done (2026-12-12).** The entry and the checklist (with a row added for the
160.C4 text-field paste) are written. The checklist itself is run after Activation 1
merges (R12), not in this task.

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
| Settings text field (focused): middle click pastes PRIMARY  | yes      | deferred | deferred |
| Both config toggles off: neither happens                    | yes      | deferred | deferred |
| macOS and Windows: middle click does nothing; no error      | —        | —        | —        |

(The macOS and Windows row is checked on those machines.)

**Results (2026-12-13, maintainer, Hyprland, desktop, release build of `6de19b2a`).**
Every Hyprland row passed except as noted:

- **Middle click on an inactive pane:** the paste landed in the clicked pane (focus follows
  the mouse in the maintainer's config, so hovering had already activated it). Pasting a
  starship prompt this way mangled each Nerd Font Private Use Area glyph to a single byte
  (U+E0B0 arrived as `0xB0`) in zsh. **Not a freminal bug:** `wl-paste --primary` returned
  correct UTF-8, and a middle click into `od -c` delivered every glyph intact
  (`356 202 260`). Plain `zsh -f` in a bare pseudo-terminal, with no freminal involved, shows
  U+E0B0 and U+E0B4 as `<b0>` and `<b4>` from the same bytes, with or without bracketed
  paste. The reverse-video background is zsh's own `zle_highlight` (`paste` and `special`,
  both standout by default). The row passes. Investigating this found a real, separate
  defect: freminal offered `STRING` and `TEXT` but served UTF-8 for them (161.C2).
- **Brave:** for part of the session, Brave neither published nor accepted PRIMARY. Middle
  click into Brave from freminal still failed at the end, while `wl-paste --primary`,
  Discord (also Chromium-based) and other apps worked in both directions. Recorded as
  Brave's own behaviour, not freminal's.
- **macOS and Windows:** deferred by maintainer ruling; not a gate for this PR.

### 161.7 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `161.CN` entry.

**Review (2026-12-12, reviewer, at `c78af2eb`).** Nothing blocking; three should-fix and five
nits. Dispositions:

- **R1** (fix): an inactive pane's Shift+middle release in the same frame was not routed.
- **R2** (fix): an inactive pane's Shift+left focus click leaked an unpaired release.
- **R3** (fix): a suppressed frame or focus loss left an override record; both now clear it.
- **R4** (fix): one override record silenced another button's drag reports; suppression is
  now per held button.
- **R5** (accepted as designed): Shift+middle is the terminal's even with
  `middle_click_paste = false`; recorded in the design entry.
- **R6** (fix): the "binding" Select All test now drives the binding.
- **R7** (accepted at the time; superseded): `clipboard_supports` returned `bool`. The final
  whole-branch review (R9) replaced it with `SelectionAvailability { Available, Unavailable }`
  (`82c6ea35`); the GUI maps it into `PrimarySupport`.
- **R8** (accepted): the handle method's four construction sites are a thin pass-through;
  `SelectionSupport` itself is tested.

### Task 161 cleanup entries

#### 161.C1 — A focus click's release is reported unpaired

- **Where:** `freminal/src/gui/terminal/input.rs`, the inactive-pane branch of
  `write_input_to_terminal`. Found while fixing review finding R2.
- **Impact:** this predates Task 161. A plain left click on an inactive pane focuses it
  and is not reported, but its release, and any drag after it, reach the now-active pane
  and are reported to an application with mouse reporting on: a release with no press.
- **Fix:** the inactive branch records the left press as the terminal's
  (`override_presses`), so the release pairs as the terminal's and the held drag's motion
  is not reported.
- **Verification:** a plain left press while inactive, then a drag and release while
  active, under any-event tracking, reports nothing; the next ordinary click is reported.
- **Schedule:** this task, with the 161.7 review fixes. **Fixed (2026-12-12)**, in the
  review-fix commit; each review fix and this one were break-checked against a failing test.

#### 161.C2 (from the R12 manual pass) — `STRING` and `TEXT` were served as UTF-8

- **Where:** `freminal-clipboard/src/wayland/source.rs` (the offered types and `serve`)
  and `offer.rs` (reads).
- **Impact:** freminal offered `STRING` and `TEXT` and served UTF-8 bytes for both. ICCCM
  §2.6.2 defines `STRING` as ISO-8859-1, so an X11 client asking for it through XWayland got
  the wrong encoding. Found while investigating the 161.6 middle-click glyph report, which
  turned out to be zsh's own display; this defect is real but did not cause that report.
- **Ruling (maintainer, 2026-12-13):** stop offering `STRING` and `TEXT` rather than encode
  Latin-1.
- **Fix:** freminal offers only `text/plain;charset=utf-8`, `UTF8_STRING` and `text/plain`.
  A read whose offer carries only `STRING` decodes it as ISO-8859-1; `TEXT` stays UTF-8
  (ICCCM leaves its encoding to the owner, and a Wayland pipe carries no type). The arboard
  fallback's upstream `wl-clipboard-rs` still offers `STRING` and `TEXT` as UTF-8; that is
  upstream and left alone. The live test asserts the offered types for both selections.
- **Fixed (2026-12-13)** in `732555a6`.
- **Manual check (2026-12-13, maintainer, Hyprland, `0f351121`):** after a selection in a
  freshly started instance, `wl-paste --primary --list-types` lists only
  `text/plain;charset=utf-8`, `UTF8_STRING` and `text/plain`. A live check of the `STRING`
  read is not possible with `wl-copy`, which adds every text type to its offer; the unit
  tests cover the Latin-1 decode.

#### 161.C3–161.C12 (PR #622 review) — GUI findings

Fixed on `task-161/pr-review-gui` (merge `74c68eb5`). Each fix has a test, and the tests for
161.C4 and 161.C6 were shown to fail on the old code:

- **161.C3 (review #4, Copilot):** a pane held one pending paste, so two reads completing for
  it before its next frame lost the first. Each pane now has a FIFO of at most 8 pastes, each
  with its own guard mode; a paste arriving at a full queue is dropped and only its length
  is logged. The queue drains in order for the active pane only (160.C13 holds), and waits
  while the paste-confirm dialog is open. `99fcd541`.
- **161.C4 (#2):** PRIMARY and CLIPBOARD copies were ordered only within a pane, so a late
  copy from one pane could overwrite a newer one from another. Every copy request takes a
  number from one process-wide counter, and a completion older than the last one delivered
  to its destination is dropped, with no write and no toast. `69065251`.
- **161.C5 (#42):** the source comments now say the Settings font sample is drawn in egui's
  default monospace face, not the drafted family (maintainer ruling; the fix is
  `FUTURE_PLANS.md` B.21). `046ed4a9`.
- **161.C6 (#34):** Select All follows pending reflows first; without that the selection was
  translated twice. `d7936006`.
- **161.C7 (#35):** an OSC 52 read checks `allow_clipboard_read` again when it completes; if
  the setting was turned off meanwhile, the reply is the empty denial. `0fac0c6a`.
- **161.C8 (#38):** the monospace-family test builds its own font database and asserts the
  exact list; removing the sort, the dedup or the monospace filter each fails it. `ad79bec5`.
- **161.C9 (#39, #40):** a font file that fails to read is no longer cached as "no such
  family", and the chrome fonts are retried for an unchanged family after such a failure.
  `09af525e`.
- **161.C10 (#36):** the fallback index includes the U+00xx codepoints that a symbol font's
  cmap aliases onto U+F0xx. `dbcc2b61`.
- **161.C11 (#27):** a saved cursor on a dropped row settles a pending wrap by the same rule
  as one on a kept row. `2ffa990b`.
- **161.C12 (#31, #32):** the clipboard-routing and index-build benchmarks keep drops out of
  the timed section. `build/200_faces` needs a fresh baseline before it is compared with
  older numbers. `f181f999`.

#### 161.C13 (from the GUI review lane) — The Settings family picker may omit non-Mono Nerd Fonts

- **Where:** `enumerate_monospace_families` (the Settings font-family list).
- **Impact:** fontdb marks none of the bundled CaskaydiaCove Nerd Font faces as monospaced
  (the non-Mono Nerd Font variants have wider icon glyphs), so the picker probably leaves
  out families like `Caskaydia Cove Nerd Font` that users do set by name. This predates
  Activation 1, and is not yet confirmed in a running window.
- **Scheduling:** Task 178 (v0.13.2, second PR; maintainer ruling).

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

**Done (2026-12-12, desktop session 2).** `btop-default`, 3 × 90 s per side, 124 × 31, AC,
power-saver, 2.0 GHz cap; BASE `c70db3dc` against HEAD `ad85b8ee`:

| Build | Shaping median / p99 / max (ms) | Total median / p99 / max (ms) | Frames > 4 ms |
| ----- | ------------------------------- | ----------------------------- | ------------- |
| BASE  | 0.294 / 2.564 / 2.683           | 1.783 / 4.085 / 4.899         | 8             |
| HEAD  | 0.223 / 1.628 / 1.704           | 1.706 / 3.146 / 4.085         | 1             |

HEAD meets both targets (shaping p99 under 2 ms, total p99 under 4 ms); no frame on either
side exceeded the 6.94 ms budget.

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

**Done (2026-12-12, desktop session 2): the metric cannot answer the question.**
AC, power-saver, 2.0 GHz cap, 60 Hz, 124 × 31; 7 paired repeats on `throughput`:

| Terminal                   | Task clock (ms/s) | User instr. (G/s) | IPC  |
| -------------------------- | ----------------- | ----------------- | ---- |
| freminal HEAD (`ad85b8ee`) | 1876              | 5.03              | 2.44 |
| freminal BASE (`c70db3dc`) | 1875              | 4.56              | 2.21 |
| WezTerm                    | 1612              | 5.92              | 3.11 |
| Ghostty                    | 1575              | 1.02              | 1.64 |

- HEAD − BASE is −0.7 ms/s (CI [−1.1, 0.5]); HEAD − WezTerm +263.9, HEAD − Ghostty +300.6.
- `throughput` is an unthrottled flood, so every terminal saturates and task-clock ms/s
  measures occupancy (1.6–1.9 cores), not CPU per line. The runner records no line count,
  so CPU per line cannot be computed for any terminal.
- HEAD retires about 9% more user instructions per second than BASE in the same cycles,
  consistent with the benchmark's 11–20% fewer instructions per line turning into more
  lines per second; the opposite reading cannot be excluded without a line count. Whether a
  real gap to the peers exists is therefore unknown.
- Steady series, HEAD − BASE (n = 3): btop −0.25, htop −0.31, spinner −0.64, status-line
  −0.14, watch −0.10 ms/s; idle-steady +0.014 ms/s (noise in absolute terms); htop wakeups
  18.8/s against 15.0/s with lower CPU. No regression to act on.
- Window profile (HEAD, consumer thread, 53 × 95): the two 163.6e candidates measure 7.0%
  and 8.7%, inflated because the consumer was input-starved in this run (86% busy, smaller
  drains); 163.6e's decline stands.
- **Maintainer ruling (2026-12-12): record and defer.** A lines-consumed metric, per-thread
  CPU and a paced workload in the parity harness, and a re-run, go to Task 174 in
  v0.13.2's second PR.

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

### Cleanup entries (Task 163)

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
  - **Dropped (no measurable gain; R8).** It was implemented on `task-163/box-reuse` and
    reverted, so no code landed.
  - **Allocation probe:** `seq_batch1` mirror, one `build_snapshot` per 4 KiB chunk.
    - Allocations were identical before and after: 204.78 per chunk, 0.372 per line.
    - In a flood every visible row is newly written in each chunk, so its cache slot is
      empty and there is no box to reuse. A counter saw 0 reuses and 8,959 fresh boxes.
    - The reuse helps only when the same visible row is re-flattened in consecutive
      snapshots (typing, in-place repaints). At 64-byte chunks it saved about 0.65
      allocations per chunk.
  - **Gate:** quiet slot 8, base `63a544b6`, logs in `/tmp/opencode/quiet-slot-8/`
    (`G163C5*`).
    - No row regressed, and no row gained in both passes.
    - The closest was `build_snapshot_80x24_dirty`, at −5.15% / −4.15%.
    - The flood rows were flat, and `render_terminal_text_bursty` moved +0.9% / +3.1%.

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
  - _Machine (R6):_ on battery, `power-saver` profile (`low-power`), governor
    `powersave`, EPP `power`, a 2.0 GHz frequency cap. Criterion data is saved as
    `after_164` in this worktree.

    | Row                                     | Time      |
    | --------------------------------------- | --------- |
    | `fallback_index/build/200_faces`        | 1.4996 ms |
    | `fallback_index/lookup/hit`             | 12.190 ns |
    | `fallback_index/lookup/miss`            | 528.28 ns |
    | `fallback_lookup/uncovered/walk` (old)  | 5.1624 ms |
    | `fallback_lookup/uncovered/index` (new) | 832.21 ns |

  - _Gate:_ `index` is about 6,200× faster than `walk`, well past the 100× gate. **Passed.**
  - _Shaping regression gate:_ the `render_loop_bench` shaping groups were run in two
    interleaved passes. The base was the `task-162` tree at `48dce4a8`, which is
    integration plus a bench-only commit; the head was this branch.
    - 11 of 12 rows passed or improved.
    - `shaping_ligatures/shape_visible_partial_dirty_200x50` was flagged: +8.58%
      (p = 0.08, not significant) in pass 1 and +16.69% (significant) in pass 2.
    - The same base binary read 39.17, 37.57 and 48.35 µs across three runs, so the flag
      may be noise. See 164.C2.
  - _Real system index build time and face count:_ deferred to 164.5. They come from the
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
  - _Machine:_ on AC, `power-saver`, 2.0 GHz cap.
  - _Builds:_ the frame-times builds of `7e7e61bd` (before) and `b326a969` (after).
  - _Artifacts:_ `/tmp/opencode/desktop-1/w164.5-{before,after}-*`, from the runbook
    `RUNBOOK.md` and the analyser `analyze-164.5.py`.

  | Step                           | Before slowest frame          | After slowest frame          |
  | ------------------------------ | ----------------------------- | ---------------------------- |
  | First use of U+13000           | 115.7 ms (shaping 108.4)      | 8.8 ms (shaping 0.6)         |
  | Screen of Nerd icons and CJK   | 147.7 ms (shaping 142.0)      | 42.8 ms (shaping 36.7)       |
  | Each settings Apply or preview | 223–236 ms (shaping 0.2)      | 222–238 ms (shaping 0.2)     |

  - The Apply and preview frames are spent in `egui_other`, not shaping, and they are the
    same in both builds. They are outside Task 164's code path; see 164.C5.
  - _Real system index:_ built in 438.6 ms over 4770 faces, under the 2 s stop, so the
    `read-fonts` question does not arise.
  - _Maintainer's observations:_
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

### Cleanup entries (Task 164)

- **164.C1 — Index build cost on a malformed format-12 `cmap`.**
  - _Surface:_ review of 164.1. `FallbackIndex::build` uses swash's `Charmap::enumerate`,
    which walks every codepoint of each format-12 group, `start..=end`. Codepoints above
    U+10FFFF are dropped, but they are still iterated.
  - _Impact:_ a malformed installed font with a group spanning up to 2^32 codepoints makes
    the background build take a very long time. It never blocks the GUI, because lookups
    use the walk until the index is ready. Only installed system fonts are indexed, never
    bytes from terminal output.
  - _Fix and approach:_ clamp each group to U+10FFFF before iterating. That needs either
    our own format-12 group reader or `read-fonts`, which is the same question the 164.4
    build-time gate raises.
  - _Verification:_ a synthetic font with an oversized group builds in bounded time.
  - _Scheduling:_ decided together with the 164.4 build-time gate (the `read-fonts`
    question goes to the maintainer there). Until then, record the measured build time.
  - **Closed (2026-12-11):** the real build took 438.6 ms over 4770 faces, about 92 µs per
    face on average.
    - The `info` log has no per-face timings, but one pathological format-12 group would add
      seconds, and the total rules that out on this machine.
    - The residual risk is a single malformed font installed later. It costs only
      background-thread time; until the index is ready, lookups use the walk.
    - That risk is accepted; reopen the entry if a slow build is ever reported.
- **164.C2 — `partial_dirty_200x50` gate flag.**
  - _Surface:_ the 164.4 quiet slot (2026-12-10). In pass 2,
    `shaping_ligatures/shape_visible_partial_dirty_200x50` read +16.69% (significant); in
    pass 1 it read +8.58% (p = 0.08). The same base binary read 39.17, 37.57 and
    48.35 µs across three runs.
  - _Impact:_ none known.
    - The timed routine reshapes one edited ASCII row. The Task 164 code it can reach is
      the one-line `SystemFace` indirection in `loaded_face`.
    - `try_system_fallback` runs only in the untimed setup: there, `FontManager::new` has an
      empty handle, so the walk runs exactly as on base.
    - A layout shift from the new `FontManager` field is the only other candidate.
  - _Approach:_ decide whether the flag is noise or real by two checks.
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
  - _Verdict rule:_ if instructions differ by under 1% and the alternated medians overlap,
    it is noise and the entry closes. Otherwise it is real: attribute it (`perf record` on
    the probe) and report to the orchestrator. Do not fix it without the orchestrator's
    decision.
  - _Instruction counts (2026-12-11), done:_
    - `perf stat -e instructions:u`, K = 200, two rounds (`-r 5`, then `-r 10`).
    - The scratch sources are in `/tmp/opencode/c2/{base,head}` and the probe main in
      `/tmp/opencode/c2/probe.rs`.
    - Per routine, base then head: 367k then 282k in round 1, and 240k then 243k in
      round 2.
    - The whole setup-plus-routine total agrees within 0.01% in both rounds (13.770e9
      against 13.768e9, then 13.762e9 against 13.761e9).
    - Resolution is about ±15% per routine, because setup noise (±0.05% of 13.7e9) is
      divided by 200. Within that, head executes no more instructions than base.
    - _Verdict:_ no instruction-count evidence of a regression. The alternated timing half
      gives the final verdict.
  - _Alternated timing (quiet slot 2, 2026-12-11):_
    - _Settings:_ on AC with `power-saver`. The probe sha256 sums matched those above.
    - _Medians over five runs:_ base 48.20, 45.36, 43.00, 46.63 and 45.54 µs; head 41.91,
      56.94, 50.23, 48.24 and 47.11 µs.
    - Head is typically +5.9%, but the ranges overlap and head is more erratic.
  - **Closed (2026-12-11): noise, borderline.** The instruction counts show no extra work,
    and the timing ranges overlap. The scratch directory `/tmp/opencode/c2` was deleted.
- **164.C3 — `freminal-bench-table` does not list `font_fallback_bench`.**
  - _Surface:_ the 164.6 review.
  - _Impact:_ an agent changing system font fallback is not pointed at
    `freminal/benches/font_fallback_bench.rs` or its rows.
  - _Fix:_ add the file and its five rows, `fallback_index/build/200_faces`,
    `fallback_index/lookup/{hit,miss}` and `fallback_lookup/uncovered/{walk,index}`, to
    `.opencode/skills/freminal-bench-table/SKILL.md`, under font fallback.
  - _Verification:_ `cargo xtask lint-markdown`.
  - _Scheduling:_ this branch; the orchestrator approved editing the skill file.
  - **Fixed (2026-12-11)** in the 164.6 review-fix commit.
- **164.C4 — Grid text not shown until the pointer moves (164.5 observation).**
  - _Surface:_ the 164.5 after run. The maintainer could not say at which step it
    happened. The evidence comes from the frame-times logs, read only, with the main window
    and the settings window separated by `window_id`.
  - _Evidence 1 — output bursts:_ every burst got a frame that rebuilt the terminal
    promptly.
    - The U+13000 frame came 14 ms after its marker, and the icons/CJK frame 50 ms after.
    - The main-window frames that followed until the next burst have `vertex_us = 0`: the
      snapshot did not change, so no output arrived after the drawn frame.
    - So there is no lost PTY wake for the output steps.
  - _Evidence 2 — font changes:_
    - Every font change (preview or Apply) is drawn by a 222–238 ms main-window frame with
      `present = "partial"` that rebuilds every instance (`vertex_us` about 5 ms).
    - A second `partial` frame follows 5 ms later.
    - Then, 1–3 s later, comes a `present = "full"` frame with no content change
      (`vertex_us` about 40 µs, `shaping_us` 2–3). That is the pattern of a pointer move.
    - **The same sequence is in the before build** (frames 175–177, 207–209, 236–238,
      261–263, 296–298).
  - _Interpretation, not confirmed:_
    - A frame that changes every glyph is presented as partial, and the screen is only fully
      updated by the next full present, which a pointer move triggers.
    - That matches "new text does not show until the pointer is over the grid".
    - A font metrics change is a global damage trigger (`freminal-damage-model`), so a
      partial present there is suspect.
    - The logs record only partial or full, not the present region, so whether the region
      left rows stale is unproven.
  - _Task 164's paths:_ none of them touches repaint or damage.
    - `FallbackIndexHandle` publishes once, before the first frame (log 20:47:42.279; first
      frame 42.329).
    - `try_system_fallback` returns glyph choices only.
    - `new_terminal_widget_or_exit` and `StartupState` affect only construction.
  - _Verdict:_ not attributable to Task 164 on this evidence. The most likely cause is a
    pre-existing damage or present-region gap on the font-change frame, present in both
    builds.
  - _Next step:_ reproduce headless, if the damage or present-region decision for a
    font-size rebuild can be driven by a test, and assert that it is `Full`. Otherwise
    take a desktop run with damage-region logging.
  - Do not fix without the orchestrator's decision.
  - **Scheduled (2026-12-11, maintainer decision):** Task 166, v0.13.2.
- **164.C5 — Font size applied twice, and a ~230 ms `egui_other` stall on each change
  (pre-existing).**
  - _Surface:_ 164.5. Both builds resize the text twice for one change: once while the
    size is typed (the Settings preview) and again on Apply.
  - _The stall:_ each resize costs 222–238 ms in `egui_other` with shaping at 0.2 ms, the
    same in both builds.
  - _Confirmed by reading code:_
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
  - _Fix options:_
    - Resolve the chrome emoji and named-font data once per process, or reuse the cached
      `FontDefinitions` data when only the size changes. A size change does not alter
      which faces egui needs.
    - Separately, decide whether the preview should resize the grid at all, or only Apply
      should.
  - _Verification:_ the Apply and preview frames fall well below 50 ms in a `--frame-times`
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
- Case: the mainboard-ambient sensor (the ChromeOS embedded-controller hwmon, `temp3`).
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

- **165.C1 — `freminal-terminal-emulator` rebuilds on every cargo invocation in CI. Fixed by 165.5a.**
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
- **165.C2 — `terminal_state` header width never exceeds 256. Fixed by 165.5i.**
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
  - **Resolved:** 160.C11 landed (`checked_clipboard_payload`), and `gui_reply` passes raw bytes (165.5p).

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

#### 165.5p — Final-review fixes, and the post-merge compile fix (2026-12-12)

- **Done.** The final reviewer's R1–R5 and nits R6, R7 and R9–R11 are fixed. R8 is recorded below, and R12 is a deviation: 165.5i also edited `xtask/src/fuzz/mod.rs`, a one-line pass-through.
- **Compile fix:** the merge added `HostCapabilities::clipboard_read`. `terminal_state` sets `Denied` because only the denied path writes a reply that the reply check covers; the doc says why.
- **R1:** `string_caps` asserts the ground state only for blocks free of ESC, CAN, SUB and C1, plus a seed for the reviewer's counter-example.
- **R2:** `fuzz-report` finds the pull and push steps by the echoed `fuzz-corpus pull|push` command inside the `Run` group (the new multi-line step header). Tests cover the new and old forms.
- **R3:** an input whose first two bytes are `FF FF` takes a legacy path. It restores the old decode (`1 + b % 300` × `1 + b % 120`, default host capabilities, a snapshot every 4 chunks) and skips the later harness steps.
  - The 22 older `terminal_state` regressions were re-headered `FF FF <seed> <cols> <rows>`, so each replays on its committed grid. Each has an owning-crate unit test.
  - The Task 168 reproducer was re-headered to the current format (`06 05`, 10x8 then 8x10). It crashes on a pre-168 export (`row.rs:242`) and passes on the merged tree.
  - Not verified: the 22 legacy inputs were not re-run against their own pre-fix code.
- **R4:** a reply must be one well-framed sequence. ESC and BEL may appear only as framing, and the body must be valid UTF-8 with no C0 or DEL. `gui_reply` additionally rejects any Unicode `Cc`. No handler writes a reply of several sequences.
- **R5, R10:** `gui_reply` passes the clipboard payload raw, since 160.C11 landed and 165.C4 is resolved. Its variant table is checked exhaustively at compile time.
- **R8 (plan text):** 165.C1 was fixed by 165.5a and 165.C2 by 165.5i. 165.1 used eight runs, not seven; the 165.6 baseline is the eight runs. The seed count in 165.5i was 55, of which 52 changed and no regressions; R3 corrects the regressions.
- **Verification:** `fuzz-replay` passes (13 targets), and so do the fuzz crate tests (28), `nextest -p xtask` (162) with clippy, and `lint-markdown`. 120 s runs of `terminal_state` and `gui_reply` found nothing. The `string_caps` run found 165.C6.

- **165.C6 — a `string_caps` input times out: line feeds after a closed OSC 1337 (2026-12-12). Routed to Task 173 (lane K); the root cause, the debug consistency scan, is to be fixed there. The harness bound below was not taken (ruling 2026-12-12).**
  - **Found by:** the 165.5p `string_caps` 120 s run. Input `/tmp/opencode/t165-findings/string-caps-timeout/original`, 13 bytes, hex `f4feff3f0b0b0b0b5c07030b07`. It was not minimised: nothing is removable, and each trial takes 40–60 s.
  - **Decode:** OSC 1337, BEL terminator, 524,256 body bytes fed, from the 8-byte block `0b 0b 0b 5c 07 03 0b 07`. The BEL inside the block closes the OSC, so the rest is ground text in which half the bytes are VT (`0x0b`), a line feed.
  - **Cost:** linear. `perf stat -e instructions:u` on the fuzz build gave:
    - 117.97 G at 131 KB, 250.28 G at 262 KB, 514.90 G at 524 KB, 1,044.13 G at 1 MiB;
    - successive ratios 2.12, 2.06, 2.03;
    - about 1.93 M instructions, about 160 µs, per line feed.
  - **Time:** 52–63 s wall at load 6–9, and about 43 s at quiet speed. It crosses the 25 s timeout on any machine, not only under load.
  - **Controls:** the same block with `A` in place of `0x0b` costs 8.8 G, and the same line feeds inside an open string cost 2.4 G.
  - **Where the time goes:** `perf record` attributes it to `Buffer::debug_assert_live_rows_consistent`, a debug-assertion scan of every row (about 10k) on each line feed, multiplied by the sanitizer-coverage instrumentation (60% `__sanitizer_cov_trace_const_cmp1`, 24% `__popcountdi2`, 11% the scan itself). Release builds do not run it. Debug builds of freminal (`cargo run`) pay the uninstrumented share of the scan.
  - **Classification:** (a), a linear constant cost in debug and fuzz builds. It is not a release-build trust-boundary issue.
  - **Proposed harness bound (lane E, not implemented):** when the block can leave the opened string (it contains ESC, CAN, SUB or C1, or BEL for an OSC kind) and contains line-advancing bytes (`0x0a`–`0x0c`, ESC), cap the fed body so those bytes number at most 20,000.
    - The worst case is then about 39 G instructions: about 3.2 s quiet, about 10 s at 3x load.
    - Blocks that never leave the string keep the full feed, which is what reaches the size caps.
  - **Production fix, now Task 173:** make the debug-only consistency scan incremental or sampled, so fuzz and debug builds do not pay O(rows) per line feed. That would also speed up every `terminal_state` input that scrolls.

- **165.C7 — a text write lands on a compressed scrollback row after a narrowing resize plus a scroll region and reverse index (2026-12-12). Fixed by 168.8; the reproducer is committed as `fuzz/regressions/terminal_state/reverse-index-above-region-writes-compressed-row`.**
  - **Found by:** the final 5-minute sweep, `terminal_state`, on the tree with Tasks 168 and 173 merged.
  - **Symptom:** the same `debug_assert` as 165.C3 (`row.rs:242`, a mutable access to a row evicted to a compressed block), but by a path Task 168's fix does not cover. The 168 reproducer still passes.
  - **Reproducer:** `/tmp/opencode/t165-findings/ts-evicted-row-2/`: the original (6,154 B) and minimised files of 280 B and 127 B. The 127-byte hex is `1d2020204d4d34ffffff054b1b5c1b5b353b3132721b5b35633d0af4cc926d616c746f63203134350a00203134360a3d004d5700470000000a4d1b4d1b004d1b0a31481b4d1b4d01ca9a3b747400000a4d1b4d1b004d1b0a1b4d1b4d1b001b747470004d1b0a4d5700470000000a4d1b4d1b004d1b0a31481b4d1b4d1b004d`.
  - **Decode:** a 300x120 grid, resized before chunk 5 of 10 to 3x24. `CSI 5;12 r` sets a scroll region, and `CSI 5 c` is a DA1 query. Lines of text follow, mixed with bursts of `ESC M` (reverse index) and LF.
  - **Top frames:** `Row::cells_vec_mut` (`row.rs:242`) ← `ensure_live` ← `insert_clusters_with_limit` ← `Buffer::insert_clusters` ← `insert_clusters_irm_aware` ← `insert_ascii_run` ← `handle_data`.
  - **Hypothesis (unchecked):** after the narrowing, the scroll region and reverse index move the write target onto a row the idle tick had already compressed.
  - **Scope of fix:** `freminal-buffer` and the handler, outside lane E.
  - **Scheduling:** routed to **168.8** (lane G). After it merges, lane E adds this reproducer under `fuzz/regressions/terminal_state/`, framed for the current harness.

- **165.C8 — `string_caps` slow-unit files would show up as nightly "findings" (2026-12-12).**
  - **What:** the smoke runs wrote two `slow-unit-*` files for `string_caps`:
    - `060100f0fb841b5b396d`, a 1 MiB DCS-tmux body;
    - `abaaaaaa3c9a1b5caa2aaa0a41`, a 1 MiB APC body.
  - **Cost:** 3.7 and 5.5 s at load about 1.4. These are legitimate 1 MiB feeds, well inside the 25 s timeout. xtask does not count slow units as a failure.
  - **Impact:** the nightly workflow counts `slow-unit-*` files as findings (`fuzz-nightly.yml`, the per-target find) and reports them to the tracking issue. `string_caps` would therefore produce issue noise every night.
  - **Proposed fix (lane E, small):** stop counting `slow-unit-*` as findings in the workflow, since timeouts are already caught at 25 s.
    - Alternative: pass a per-target `-report_slow_units` above the expected worst case (about 10–15 s) for `string_caps`, in `xtask/src/fuzz/args.rs`.
  - **Fixed (option 2, orchestrator ruling):** `string_caps` alone runs with `-report_slow_units=12` (`xtask/src/fuzz/args.rs`). libFuzzer's default of 10 s stays for every other target. A 120 s nightly-equivalent run wrote no `slow-unit` file.

#### 165.6 prep — final sweep and smoke runs (2026-12-12)

- **Tree:** `task-165/fuzz-review` with the integration branch merged, including Tasks 168 (with 168.8), 169, 171 and 173.
- **Verification:** `cargo xtask test` (13,673 passed), clippy, machete and `fuzz-replay` (13 targets) all pass. All three 165.C7 inputs pass.
- **165.C6 input:** now 3.1–7.4 s and 29.8 G instructions (it was 515 G), so it is inside the 25 s timeout.
- **Sweep, 300 s per target, keep-going, 8 jobs, default sandbox.** Eleven targets ran before the 165.C7 stop, at load 16–20; the two `terminal_state` targets re-ran after 168.8, at load 5–8.

  | Target                      | cov    | ft      | runs/s  | Findings |
  | --------------------------- | ------ | ------- | ------- | -------- |
  | `ansi_parser`               | 5,255  | 26,608  | 8,403   | 0        |
  | `base64`                    | 296    | 918     | 43,148  | 0        |
  | `compact_row`               | 1,167  | 5,242   | 90,866  | 0        |
  | `config_toml`               | 4,485  | 17,369  | 34,649  | 0        |
  | `frec_parse`                | 11,984 | 17,407  | 115,990 | 0        |
  | `gui_reply`                 | 914    | 1,981   | 48,225  | 0        |
  | `kitty_graphics_parse`      | 602    | 1,675   | 278,798 | 0        |
  | `layout_toml`               | 4,719  | 21,364  | 17,470  | 0        |
  | `osc99_parse`               | 704    | 3,127   | 153,013 | 0        |
  | `sixel_parse`               | 363    | 1,898   | 3,902   | 0        |
  | `string_caps`               | 4,003  | 12,787  | 13      | 0        |
  | `terminal_state`            | 23,086 | 109,559 | 69      | 0        |
  | `terminal_state_host_media` | 4,055  | 9,942   | 2,203   | 0        |

- **`fuzz-smoke --time 30`, three consecutive runs:** each passed with rc 0 and all 13 targets `ok`, taking 800, 932 and 897 s.
  - Two `string_caps` `slow-unit` files appeared: 1 MiB DCS-tmux and APC bodies taking 3.7–5.5 s each.
  - They are not failures, but see 165.C8.

### 165.6 — Verification run (needs go-ahead)

- **What:** one `fuzz-nightly.yml` dispatch with the new plan, using `window: none`, at a
  time the maintainer chooses.
- **Deliverable:** the 165.1 metrics for that run, compared with the eight-run baseline,
  and whether the drive-temperature alert fired.

**Run 1 (2026-12-13, run 49109782293, `54ef91e6`, 8 workers).** It started at 12:30 UTC and
finished at 14:10 UTC, and succeeded. Results:

- **Findings:** one, in `layout_toml`; the other 12 targets found nothing. The run opened
  issue #621.
- **The `layout_toml` finding** was a false failure in the harness's round-trip check, not
  a crash in freminal. It reproduced only intermittently (reliably at `-runs=2000`).
  - Layout `env` and `[layout.variables]` were `HashMap`s, so their key order was random.
    The harness compensated by grouping lines into tables at each line starting with `[`
    and sorting within each group.
  - The input has a multi-line `'''` string whose lines start with `[`, so the grouping
    split inside the string. Depending on key order, a key landed in a different group.
  - **Fixed** (maintainer ruling: deterministic output) on
    `task-165/layout-deterministic-keys`, merged as `6a5bf752`. `c6c91f30` makes both
    maps `BTreeMap`s, so saved layouts always list keys sorted. `9c344748` makes the
    harness compare the two documents exactly and drops its `canonical()` workaround. The
    reproducer is `fuzz/regressions/layout_toml/multiline-string-bracket-lines-key-order`,
    and the tests are `env_and_variables_serialize_in_sorted_key_order` and
    `multiline_variable_with_bracket_lines_round_trips_byte_identically`.
  - #621 is closed by the v0.13.2 PR, not earlier: the scheduled nightly runs on `main`,
    and closing the issue before the fix reaches `main` would let it open a duplicate.
- **Heat:** the drive-temperature alert fired at about 13:02 UTC, roughly 30 minutes into
  fuzzing with 8 workers. Under the 165.4 ruling, a second dispatch with 4 workers
  (run 49123492322, `6a5bf752`) tests whether 4 workers keep the drive under the alert.

**Run 2 (2026-12-13, run 49123492322, `6a5bf752`, 4 workers): heat.** The alert fired again,
about 55 min into fuzzing. Prometheus on corehub, `hostname="fredhub"`, 1-min steps:

| Workers | Drive median | Drive peak | Crossed 50 °C | Ambient median |
| ------- | ------------ | ---------- | ------------- | -------------- |
| 8       | 57 °C        | 67 °C      | +1 min        | 64 °C          |
| 4       | 54 °C        | 56 °C      | +13 min       | 59 °C          |

"Crossed 50 °C" counts from the start of the fuzz step. Run 1's setup build had already
warmed the drive, and run 2 started at 42 °C, warm from run 1.

- **Result:** halving the workers takes about 3 °C off the drive and 5 °C off the case, but
  the drive still sits above the 50 °C threshold and the alert still fires. This confirms
  the 165.2 verdict: the heat comes from the case and CPU cooling, not from the worker count
  or the disk writes.
- **Ruling (maintainer, 2026-12-13):** keep 8 workers as the default. Halving them would halve
  each night's fuzzing and still not stop the alert. The fix is fredhub's cooling, or a
  fredhub-specific threshold or nightly-window silence in the nixos alert rules. Both are
  outside this repository and this PR.

**Run 2 findings.** None: all 13 targets clean (the run finished at 16:26 UTC), so the
`layout_toml` fix holds on fredhub and #621 received nothing new.

**R11 bar on the final tree (2026-12-13, `6a5bf752`).** `cargo xtask fuzz-smoke --time 30`,
three consecutive local runs: each passed with rc 0 and all 13 targets `ok`, taking 481, 408
and 409 s.

### 165.7 — Review

A `reviewer` pass over the whole task diff against this section. Every finding is fixed or
becomes a `165.CN` entry.

**Done (2026-12-12).** The final review is recorded under 165.5 (165.5p: R1–R5 and the nits
fixed); 165.C1–C8 are each fixed, routed (Tasks 160, 168, 173) or refuted (Task 171).

#### 165 PR #622 review fixes and 165.C9

Fixed on `task-165/pr-review-fuzz` (merge `b060c198`):

- **Review #44:** the fuzz reply check rejects a CSI that is not parameters, then
  intermediates, then one final byte; every emulator CSI reply writer already met it.
  `de9d29cd`, `21087a39`. Then a 300 s `terminal_state` run, a 300 s `gui_reply` run and
  three consecutive `fuzz-smoke --time 30` runs, all clean (R11).
- **Review #45:** a `test-wayland` timeout kills the whole cargo/test process group.
  `95f325d4`.
- **Review #1, #21, #22, #23, #46 (parity scripts):** an empty `key_latency` table, an empty
  capture with named terminals, base-binary checks before session work, `preflight` needing
  freminal only when selected, and tests isolated from the caller's `FREMINAL_BASE_*`.
  `012106a9`, `9154db3b`, `ad4785b7`.
- **165.C9 (a regression from the #45 fix):** with cargo in its own process group, Ctrl-C
  stopped xtask but left cargo and the test binary running. xtask now catches SIGINT and
  SIGTERM (`signal-hook`, Unix only, no `unsafe`) and kills the group; tested, and checked
  by hand with `pgrep`. `bc48b44d`.
- **165.C10 (CI failure on PR #622):** the group kill ran `sh -c 'kill -KILL -- -pgid'`. On
  Debian and Ubuntu `/bin/sh` is dash, which rejects that form ("Illegal number: -"), so
  the group was never signalled and both process-group tests failed on CI's Ubuntu runners
  (NixOS's `sh` is bash, which accepts it). Now the POSIX `kill -s KILL -- -pgid`. Shown by
  running the tests with `sh` resolving to dash: the old code fails both, the fix passes.
  `6350b66b`.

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

- Apply always queues a window-shader _clear_ when no shader is configured.
- On the next frame:
  - the pre-pane callback creates the window FBO for that pending clear;
  - the panes therefore draw into the FBO;
  - the post callback then destroys the FBO without compositing it.
- The grid's pixels for that frame are lost, and nothing redraws them until a later
  full repaint (for example, focus returning when the pointer enters).

The details are in 166.1, pass 3.

**Finding (164.C4, from the 164.5 frame logs).**

- After a font-size change through Settings (the preview while typing, or Apply), the
  frame that rebuilds every glyph is presented as a _partial_ update. A full present follows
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
  - An Apply while a shader _is_ active loses the same frame: the panes draw into the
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

### 166.3 — Manual check (maintainer; R12 final pass)

On Hyprland, with the pointer outside the main window: press Apply in Settings (with and
without a font-size change), and set then remove a window shader. The grid stays drawn
after every Apply, without moving the pointer.

**Passed (2026-12-13, maintainer, Hyprland, desktop, release build of `6de19b2a`).**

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
  - _Surface:_
    - On the first compile, the pre-pane callback creates the FBO before the post
      callback's lazy `init()`. `init()` calls `release_gl_objects`, which deletes the FBO
      the panes just drew into, so the post pass composites an empty FBO. One frame is
      lost, including at startup when a shader is configured.
    - With init latched as failed, a pending compile still makes the pre-pane callback
      create an FBO that is never composited. The grid stays blank while the window
      repaints every 16 ms.
  - _Fix:_ run the lazy init inside `prepare_for_pane_draws`, before any `ensure_fbo`.
    Never create the FBO for a renderer whose init failed.
  - _Verification:_ recording-GL tests for both cases.
  - _Scheduling:_ this task, in the 166.4 review-fix commit.
  - **Fixed (2026-12-11)** in the 166.4 review-fix commit. The lazy init moved into
    `prepare_for_pane_draws` (`init_if_needed`). A latched failure drops the pending
    compile and creates no FBO. Tests: `the_first_compile_keeps_the_fbo_the_panes_drew_into`,
    `a_compile_with_init_latched_failed_creates_no_fbo_and_is_dropped` and
    `an_init_failure_found_before_the_panes_draw_is_reported_once`.
- **166.C2 — A failed compile leaves the window in passthrough "active" mode.** This
  existed before Task 166.
  - _Surface:_ when `update_shader` fails on a window that had no user shader, the FBO
    created for the attempt stays. The grid shows through passthrough, but the window
    repaints every 16 ms until a later clear.
  - _Fix:_ after the post pass of a failed compile on a window with no user shader
    before, remove the FBO. That frame's grid still shows.
  - _Verification:_ a recording-GL test, if a compile failure can be injected.
  - _Scheduling:_ this task, in the 166.4 review-fix commit.
  - **Fixed (2026-12-11)** in the 166.4 review-fix commit. `WindowPostRenderer::post_pass`
    records the installed program in a `PostProgram` enum. After compositing through the
    passthrough program, it releases the FBO. Tests:
    `a_failed_first_compile_shows_this_frame_then_releases_the_fbo` and
    `a_failed_recompile_keeps_the_user_shader_and_its_fbo`.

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
- **Done (2026-12-11), headless.** A temporary `#[ignore]` test module appended to
  `fonts.rs` (never committed; kept as `/tmp/opencode/t167/probe_before.rs` until the gate
  is recorded) timed each piece in a release build with a windowless `egui::Context`.
  The machine was busy (load average about 26 on 16 threads), so the figures are medians of
  9 runs and are good for the split, not as a baseline. Three runs: default font, then a
  named family of `JetBrains Mono` and of `DejaVu Sans Mono`.

  | Piece (ms, median of 9)                                                  | Default | Named   |
  | ------------------------------------------------------------------------ | ------- | ------- |
  | `Database::new` + `load_system_fonts` alone                              | 171     | 153–164 |
  | `add_emoji_fallback` (scan + candidate reads + colour checks)            | 269     | 242–266 |
  | `find_system_font_by_name` (second scan + read)                          | n/a     | 148–177 |
  | `add_last_resort_system_fonts` (no listed path exists on NixOS)          | 0.0     | 0.0     |
  | Whole `setup_font_files` + next pass, size-only change                   | 260     | 417–579 |
  | `set_fonts` with equal defs in fresh buffers (byte compare of ~28 MB)    | 12      | 14–20   |
  | `set_fonts` with different defs + next pass (egui atlas rebuild, lazy)   | 3.6     | 2.8–5.8 |

  **Split:** the system font resolution is at least 95% of the stall: each
  `load_system_fonts` costs about 150–170 ms and runs once (default) or twice (named
  family) per change, and the emoji candidate reads add about 90 ms. egui's side,
  `set_fonts` plus the atlas rebuild on the next pass, is 3–6 ms, and the
  equal-definitions compare is 12–20 ms. `setup_font_files` never reads `FontConfig::size`
  and egui 0.38's `FontDefinitions` carry no size (`FontData` is bytes, a face index and a
  `FontTweak`), so a size-only change produces identical definitions.

  **Shape of 167.2 (R8):** a size-only change does not touch the chrome fonts at all
  (removes the whole stall from every size change, preview and Apply). A family change
  reuses a once-per-process system scan and a per-family cache of resolved bytes, shared
  as `Arc` blobs so `set_fonts` compares by pointer.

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
- **Implemented (2026-12-11), committed after the gate passed (`e302dbe9`).** `fonts::ChromeFonts` owns a
  window's chrome definitions keyed by family; `update` with the family already in place
  does nothing, so a size change (preview or Apply) never calls `setup_font_files` or
  `set_fonts`. `fonts::FontConfig` lost its unused `size` field. One `fontdb::Database` is
  scanned per process; the emoji choice, the last-resort reads and each named family's
  bytes are resolved once and shared as `Arc` blobs. Indicative busy-machine probe (not the
  gate): size-only change 0.01 ms, family change with warm caches 2.4–3.5 ms, first
  construction in a process 170–250 ms (paid at startup before and after).
- **Gate procedure (quiet slot, headless, no window).** The probes were throwaway test
  modules in `/tmp/opencode/t167`, deleted after the gate (R9); the block below records how
  they were run, not something to re-run. Each was appended to `freminal/src/gui/fonts.rs` temporarily and removed afterwards. Run
  each command once with `T167_FAMILY` unset and once with `T167_FAMILY="JetBrains Mono"`:

  ```text
  cd /home/fred/GitHub/freminal-167
  git diff > /tmp/opencode/t167/167_2.patch
  # before: the committed code (HEAD) with the 167.1 probe
  git apply -R /tmp/opencode/t167/167_2.patch
  cp freminal/src/gui/fonts.rs /tmp/opencode/t167/fonts_head.rs
  cat /tmp/opencode/t167/probe_before.rs >> freminal/src/gui/fonts.rs
  nix develop . --command cargo test -p freminal --release --lib probe_t167 \
    -- --ignored --nocapture        # read the "setup_font_files+pass(same defs)" figure
  cp /tmp/opencode/t167/fonts_head.rs freminal/src/gui/fonts.rs
  # after: the 167.2 code with its probe
  git apply /tmp/opencode/t167/167_2.patch
  cp freminal/src/gui/fonts.rs /tmp/opencode/t167/fonts_167_2.rs
  cat /tmp/opencode/t167/probe_after.rs >> freminal/src/gui/fonts.rs
  nix develop . --command cargo test -p freminal --release --lib probe_t167 \
    -- --ignored --nocapture        # read "size_only" and "family_change_warm"
  cp /tmp/opencode/t167/fonts_167_2.rs freminal/src/gui/fonts.rs
  git diff --stat                   # must equal the held 167.2 diff
  ```

  Before is the whole per-change cost (the size-only figure, which the old code paid on
  every change). After is `size_only` for a size change and `family_change_warm` for a
  family change. Record the governor, platform profile and AC state (R6).
- **Gate passed (2026-12-11, quiet slot 5, battery, power-saver; headless probe, medians of
  9, two runs each, base HEAD `4c099997`).** Target met.

  | Case (ms)                       | Before        | After         |
  | ------------------------------- | ------------- | ------------- |
  | Size change, default font       | 143.2 / 140.9 | 0.007 / 0.007 |
  | Size change, `JetBrains Mono`   | 234.0 / 235.9 | 0.007 / 0.007 |
  | Family change (warm), default   | n/a           | 0.5 / 0.7     |
  | Family change (warm), named     | n/a           | 2.2 / 2.2     |
  | First construction, default     | 188.8 / 185.0 | 187.9 / 199.0 |
  | First construction, named       | 284.8 / 301.1 | 184.2 / 183.3 |

  Base breakdown: system scan about 102–106 ms, emoji fallback about 145–149 ms, named
  lookup about 91–94 ms. **Done.**

### 167.3 — Manual check (maintainer)

Change the font size through Settings several times, with the default font and with a named
system family: no visible stall at the preview or at Apply.

**Passed (2026-12-13, maintainer, Hyprland, desktop, release build of `6de19b2a`).**

### 167.4 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `167.CN` entry.

- **Done (2026-12-11).** Nothing blocking. R1 became 167.C3 and R2 became 167.C4, both fixed.
  The other findings were fixed in the same commit:
  - R3: the host-dependent sharing test is replaced by a hermetic one.
  - R4: `ChromeFontsUpdate` is dropped. `ChromeFonts` now holds only the family, and the
    tests read egui's registered definitions after a headless pass.
  - R5: a manual `Debug` for `ResolvedFont` prints no bytes.
  - R6: a lock comment.
  - R7, R8: plan wording.
  - R9: checked, no change.

### Task 167 cleanup entries

- **167.C1 — System font face index dropped (pre-existing).**
  - _Surface:_ 167.1, reading `fonts.rs`.
  - _Impact:_ `find_system_font_by_name` and the emoji `find_candidate` hand egui
    `FontData::from_owned(bytes)`, which is face index 0, even when the matching face is
    face N of a `.ttc` collection. The chrome can then render a different face from the
    one matched, and `find_candidate` checks `is_color_font` against `face.index` while
    egui gets face 0, so a colour face 0 can slip past the check.
  - _Scope of fix:_ `fonts.rs` only: carry `face.index` with the resolved bytes and build
    the `FontData` with that index.
  - _Verification:_ a unit test with a two-face collection, or a fontdb database built from
    a test file, showing the matched index reaches the `FontData`.
  - _Scheduled:_ Task 167, after 167.2's gate and before 167.4.
  - **Done (2026-12-11):** `ResolvedFont` carries `face.index` through both lookups; tests
    build a two-face collection and check face 1 reaches the `FontData`.

- **167.C2 — Named-family byte cache is unbounded (introduced by 167.2).**
  - _Surface:_ 167.2 review.
  - _Impact:_ every family the chrome is ever built for keeps its file bytes for the life
    of the process. The Settings font preview builds the chrome for each family the user
    previews, so browsing families in Settings keeps each one's file (several MB each, tens
    of MB for a CJK family). The process-wide `fontdb::Database` is also kept, a small fixed
    cost.
  - _Scope of fix:_ `fonts.rs` only. Keep just the most recent resolution in
    `FamilyCache` (one entry), which keeps the multi-window and repeat-flush reuse and
    bounds the retention to one family.
  - _Verification:_ a unit test resolving two families in turn and showing only the
    latest is retained; the 167.2 tests stay green.
  - _Scheduled:_ Task 167, with 167.C1, after 167.2's gate and before 167.4.
  - **Done (2026-12-11):** `FamilyCache` keeps one entry (latest name and its
    resolution, a miss included); a test shows an evicted family is re-read.

- **167.C3 — Stale chrome-font comments outside 167.2's scope (167.4 review R1).**
  - _Surface:_ 167.4 review.
  - _Impact:_ `visual_preview.rs` (`FontPreview::write_into`) and `settings_dispatch.rs`
    (`write_font_preview_into_config`) still say the size drives the chrome fonts and that
    Apply would otherwise see no change; both are false since 167.2. Misleading only.
  - _Scope of fix:_ reword both comments; rename `write_into`'s `chrome_changed` local to
    say what it now means (it still marks windows on a size-only preview, which is a no-op
    flush).
  - _Verification:_ the standard suite.
  - _Scheduled:_ Task 167, fixed with the 167.4 review fixes.
  - **Done (2026-12-11)** with the 167.4 review fixes.

- **167.C4 — Dead Settings preview-font path (pre-existing; 167.4 review R2).**
  - _Surface:_ 167.4 review.
  - _Impact:_ `SettingsModal::register_preview_font`, `restore_base_fonts`,
    `needed_preview_family`, `set_base_font_defs` and the `base_font_defs` /
    `preview_registered` fields have no callers that matter: nothing registers a preview
    font, so the font tab always draws its sample in `Monospace`, and `actions.rs`,
    `menu.rs` and `app_impl.rs` copy the widget's definitions into a field nothing reads.
    Since 167.2 the chrome `Monospace` follows the previewed family anyway, so the sample
    already shows it. **Corrected (2026-12-13, PR #622 review):** that last sentence is wrong.
    The Settings window runs in its own egui context, which never receives the chrome fonts,
    so its sample does not show the drafted family. The source comment is corrected; giving
    that window the chrome fonts is a follow-on (maintainer ruling: correct the claim now,
    fix later; recorded in `FUTURE_PLANS.md`). Reviving the path as it stands would be wrong: a family flush calls
    `set_fonts` and would wipe the registered preview face.
  - _Scope of fix:_ delete the dead path, the always-false branch in the font tab, the
    `"settings-preview"` placeholder family in `setup_font_files`, the three
    `set_base_font_defs` call sites and the widget's then-unused `base_font_defs()`
    accessor. Also the uncalled `FreminalTerminalWidget::load_font_bytes` and
    `FontManager::load_font_bytes_for_family` it wrapped. No behaviour change.
  - _Verification:_ the standard suite.
  - _Scheduled:_ Task 167, fixed with the 167.4 review fixes.
  - **Done (2026-12-11)** with the 167.4 review fixes.

- **167.C5 — Slow, non-hermetic `font_manager` test (pre-existing; from lane A's 160.C7).**
  - _Surface:_ lane A saw a `font_manager` test take about 30 s alone and once time out at
    120 s under load (it passed on re-run). Scheduled into Task 167 by the orchestrator
    (2026-12-11), under `flaky-tests-are-bugs`.
  - _Cause:_ `cell_size_at_equals_the_cell_size_after_switching_to_that_size` (42 s
    here, against 4–6 s for the next slowest) builds 32 `FontManager`s, and each
    `FontManager::new` scans every installed system font (`load_system_fonts`) although the
    default config never consults the database. The test's speed and inputs therefore
    depend on the host's font set.
  - _Scope of fix:_ `freminal/src/gui/font_manager.rs`: a constructor that takes the font
    database (production `new` scans and delegates), and the test (and its helper) built on
    an empty database. The assertions are unchanged; no timeout changes.
  - _Verification:_ the test alone, and repeated runs of it under parallel load.
  - _Scheduled:_ Task 167, after 167.4.
  - **Done (2026-12-11):** `load_system_fonts` was about 763 ms of a roughly 800 ms
    `FontManager::new`. A private `FontManager::with_font_database` takes the database, and
    `new` scans and delegates to it. The test and its helper use an empty database. The test
    now takes 0.36 s alone (was 42 s). Twenty runs alongside full `freminal` suite runs
    (load about 27) took 0.59–1.30 s.

- **167.C6 — Other `font_manager` tests still scan the host's fonts (found by 167.C5).**
  - _Surface:_ 167.C5.
  - _Impact:_ 51 other tests build managers through `FontManager::new`, 43 of them via
    `default_manager()`, each paying a system scan of about 0.8 s (1.9–2.5 s under load).
    They are slow and depend on the host, but no timeout has been seen.
  - _Scope of fix:_ `font_manager.rs` tests. Switch `default_manager()` to
    `with_font_database` with an empty database. Keep the real scan only in tests that
    need host fonts, and name them as such.
  - _Verification:_ the suite, and `font_manager` timings before and after.
  - _Scheduled (orchestrator, 2026-12-11):_ a lane-B follow-on in this PR (R10), on branch
    `task-167/hermetic-font-tests` cut from the integration branch after Task 167 merged.
  - **Done (2026-12-11, `9f3445a0`):** `default_manager()` and the 8 direct constructions
    now use `with_font_database` with an empty database. On reading, no test needed the
    host's fonts. `unknown_codepoint_resolves_without_panic` accepted tofu or a system
    face, so it no longer reaches the `System` arm by chance. After review it is renamed
    `unknown_codepoint_resolves_to_primary_tofu` and asserts the now certain
    `PrimaryRegular`/glyph 0 result; the fixture-database tests cover the `System` arm. `font_manager::` tests, 72 in both runs:
    - before (load 18–22): wall 4.29 s, per-test sum 63.0 s, median 1.04 s, max 1.98 s;
    - after (load 8.6–9.8): wall 0.58 s, sum 5.87 s, median 0.072 s, max 0.575 s.

- **167.C7 — Host-scanning `FontManager::new` in other modules' tests (167.C6 review R2).**
  - _Surface:_ 167.C6 review.
  - _Impact:_ the same slow, host-dependent construction (about 0.8 s per manager) remains
    in tests outside `font_manager.rs`. The sites are `gui/test_support.rs`,
    `renderer/vertex.rs` (four sites), `renderer/toast_text_pass.rs`, `toast/layout.rs`,
    `shaping.rs` and `renderer/headless.rs`. No timeout has been seen.
  - _Scope of fix:_ expose the empty-database constructor to tests crate-wide
    (`#[cfg(test)] pub(crate)`) and use it at those sites. Keep one named test on
    production `FontManager::new`, so that the scan path stays covered.
  - _Verification:_ the suite, and the timings of the affected tests before and after.
  - _Scheduled:_ the next lane-B follow-on in v0.13.2, to be placed by the orchestrator.
    It was outside 167.C6's scope, which covered `font_manager.rs` only.
  - **Rescheduled (orchestrator, 2026-12-11):** this branch, after 167.C6.
  - **Done (2026-12-11):** `#[cfg(test)] pub(crate) FontManager::new_for_tests` builds the
    manager over an empty database; production visibility is unchanged. It replaces
    `FontManager::new` at the listed test sites, and also in `atlas.rs` and one
    `terminal/widget.rs` test. None of the sites needed host fonts.
    `new_scans_the_system_fonts_and_builds_the_bundled_default` is the one test kept on
    the real `FontManager::new`. Three groups still reach `FontManager::new`. The widget
    tests do so through the production `FreminalTerminalWidget::new`, and the
    `gl-recording` tests through `HeadlessRenderer::new`; both are now 167.C8. The benches
    measure real behaviour and keep the scan on purpose. In the affected modules (533 tests; the two runs overlapped on a loaded
    machine, so the figures are indicative):
    - before: wall 26.7 s, sum 412 s, max 13.2 s (load 21–31);
    - after: wall 5.7 s, sum 80 s, max 2.9 s (load 16–22).
  - Review: no blocking findings. R1–R3 led to 167.C8 and the corrected wording above. R4,
    the doc-comment wording for `new_for_tests`, is fixed. R5, the bench comments, is
    folded into 167.C8.

- **167.C8 — Widget and headless-renderer tests still scan the host's fonts (167.C7 review).**
  - _Surface:_ 167.C7 review R1, R2 and R5.
  - _Impact:_ about 26 widget tests construct `FreminalTerminalWidget::new`, which calls the
    production `FontManager::new`. They do so through `ShowHarness::new`
    (`test_support.rs`), the `widget()` helper and five direct sites in
    `terminal/widget.rs`. About 7 `gl-recording` tests reach the same constructor through
    `HeadlessRenderer::new` (`renderer/headless.rs`), and `cargo xtask test` runs them with
    `--all-features`. Each pays a scan of about 0.8 s and depends on the host's fonts. No
    timeout has been seen.
  - _Scope of fix:_
    - a `#[cfg(test)]` widget constructor that takes a `FontManager` (or builds one with
      `new_for_tests`), used by those helpers and sites;
    - a test path for `HeadlessRenderer` that does the same, without widening its
      non-test API;
    - a comment in the startup-construction benches saying the scan is included
      deliberately.
  - _Verification:_ the suite (`--all-features`), timings of the affected tests before and
    after, and `cargo xtask check-windows`.
  - _Scheduled:_ the next lane-B follow-on in v0.13.2, to be placed by the orchestrator.
  - **Rescheduled (orchestrator, 2026-12-11):** branch `task-167/hermetic-widget-tests`.
  - **Done (2026-12-12):** test-only seams, with no production visibility widened:
    - `FreminalTerminalWidget::new_for_tests` and `HeadlessRenderer::new_for_tests` take a
      manager from `FontManager::new_for_tests`.
    - The harness entry points build their driver through `HeadlessRenderer::for_harness`,
      which uses the test constructor in test builds and `new` otherwise.
    - `ChromeFonts` keeps its `FontConfig`, and `ChromeFonts::without_system_fonts` turns
      off the emoji and last-resort scans for widget tests.
    - The one widget test that named a family now uses a temp-file path.

    - The `window_bench` `WindowFixture` uses the widget's test constructor in test builds
      and `new` in bench builds.

    Production constructors are unchanged. The benches keep the scan, with comments at
    representative setup sites; every bench construction is in untimed setup. Affected tests (91 of a 399-test filter,
    `--all-features`, load 12–30 throughout, so the figures are indicative):
    - before: per-test sum 259.1 s, median 2.55 s, max 10.4 s, filter wall 28.6 s;
    - after: sum 69.3 s, median 0.72 s, max 2.10 s, filter wall 23.7 s.
  - Review: no blocking findings.
    - R1: 15 `window_bench` fixture tests still scanned; now fixed. Their per-test sum fell
      from 12.1 s to 0.68 s and the max from 2.30 s to 0.10 s (load 12–16).
    - R2: two `ChromeFonts` tests now use `without_system_fonts`.
    - R3: bench comments; the wording above is corrected.
    - R4: `for_harness` keeping `new` in non-test builds is accepted.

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

### 168.7 — Prompt-line anchor and saved-cursor clamp (168.C9, 168.C10)

Follow-on after Task 168 merged (`c37792e2`). Branch `task-168/prompt-line-anchor`,
worktree `/home/fred/GitHub/freminal-168b`.

**Maintainer ruling on 168.C9 (2026-12-12): option 1.** The rows needed are counted from the
first row of the cursor's logical line, so after `clear` the prompt stays at the top, even
when it wraps or a long command is typed after it. This implements the stated intent of the
168.C5 rule (a). 168.C10 is done in the same change: a saved cursor on a dropped row is
clamped into the new height.

- **Tests first:**
  - `clear`, then a narrowing that wraps the prompt line: the prompt's first row stays on
    screen row 0.
  - The same with a long typed command.
  - A logical line taller than the screen.
  - DECSC on a dropped row: the slot is in range.
- **Gate:** the resize benchmarks, one quiet slot.
- **Gate (passed):** quiet slot 10 (AC, power-saver profile), base `c37792e2`.
  - No row over 5% on both passes. Single-pass rows: `shrink_height/20` +5.46/−5.92%
    (sign flip), `scaling/50000` +8.47/+1.49%, `command_blocks` text_change/10000
    −1.7/+5.43%.
  - Several rows were faster (`partial_dirty` −5.4/−11.2%).
  - The maintainer accepted 168.C10's clamp at resize time.
- **Done (2026-12-12).**
  - **Line-start count:** `cursor_line_start` walks up from the cursor while the row's
    `join` is `ContinueLogicalLine`. It reads only row metadata, so no row is decompressed.
    It is bounded by the line length and by how many rows could be dropped.
  - **Saved cursor:** a new `SavedCursorPin::Dropped` makes `settle_saved_cursor` clamp the
    slot's y into the new height.
  - **Tests:** six failed before the fix. Three existing tests were revised to the new rule.
    One of them no longer restores the original row after a later grow, because the slot is
    clamped at resize time rather than at DECRC.
  - **Verification:** `cargo xtask test` 13507/13507 (vttest goldens unchanged); clippy,
    fmt, machete, check-windows and fuzz-replay clean.

### 168.8 — Reverse index above the scroll region stepped into scrollback (165.C7)

Follow-on routed from Task 165 (165.C7, R11). Branch `task-168/compressed-row-write`,
worktree `/home/fred/GitHub/freminal-168c`, from `cd334c1a`.

- **Finding (165.C7):** the same `row.rs:242` debug assertion as 165.C3 (a write into a
  scrollback row the idle tick had compressed), reached by a narrowing (300x120 → 3x24),
  then `CSI 5;12 r` and bursts of `ESC M` and line feeds.
- **Root cause:** `Buffer::handle_ri` (`freminal-buffer/src/buffer/lines.rs`), primary
  screen, the arm for a cursor outside the scroll region. It tested `cursor.pos.y > 0`, but
  `cursor.pos.y` indexes every stored row, scrollback included. RI on the top screen row,
  above the region, therefore stepped the cursor onto the last scrollback row. The broken
  invariant is that the primary cursor stays in the visible window. The in-region arm and
  the alternate-screen arm already worked in screen rows.
  - Without compression the text was silently written into scrollback, so this was
    corruption, not only the assertion.
- **Fix:** test the cursor's screen row (`sy > 0`) instead. That restores the existing rule
  that RI outside the region stops at the top of the screen; no new terminal semantics.
- **Tests:**
  - `freminal-buffer/tests/reverse_index_outside_region.rs`, four tests. Two failed before
    the fix (`left: 14 right: 15`, and the `row.rs:242` panic). Two guard that RI elsewhere
    still moves up.
  - `freminal-terminal-emulator/tests/ri_outside_region_compressed_scrollback.rs` replays
    the decoded 127-byte reproducer (chunks, resize before chunk 5, idle ticks, snapshots).
    It panicked before the fix.
  - All three reproducers run clean on a scratch build of the 165 fuzz harness against
    this branch. Lane E adds the fuzz file, framed for the current harness, after merge.
- **Verification:** `cargo xtask test` 13661/13661 (vttest goldens unchanged); clippy, fmt,
  machete, check-windows and fuzz-replay clean.
- **Gate:** none. `handle_ri`'s outside-region arm is not on a benchmarked hot path.
- **Done (2026-12-12).**
- **Review:** nothing blocking.
  - **R1:** both tests now also assert the cursor's absolute row, so they fail without the
    fix in a release build, not only through the debug assertion (shown with `--release`).
  - **R2:** became 168.C13.
  - The reviewer listed the other places that compare cursor y with 0; none can step into
    scrollback except the deliberate mode 1045 step (168.C12).

### 168.9 — Scrollback cursor paths (168.C12, 168.C13)

Branch `task-168/scrollback-cursor-paths`, worktree `/home/fred/GitHub/freminal-168d`.

**168.C12 research (2026-12-12, read-only). xterm keeps the cursor on screen, so this
stopped for a maintainer ruling.**

- **xterm** (`cursor.c`, `CursorBack`, and the comment above it; `ctlseqs.txt`: "Ps = 1045
  → Extended Reverse-wraparound mode (XTREVWRAP2)"):
  - with mode 1045 a backspace past the left margin wraps to the right margin of the row
    above;
  - on the top margin row it wraps to the bottom margin row of the screen (the scroll
    region's bottom), not into the saved lines;
  - the row is looked up among the screen's rows only;
  - the comment says the 2023 revision uses mode 45 for movement within the current
    wrapped line, and mode 1045 for movement to "any" line.
- **Ghostty** (`src/terminal/Terminal.zig`, `cursorLeft`, `reverse_extended`): on the top
  margin it moves to (right margin, bottom margin) and continues. It stays on screen,
  matching xterm.
- **WezTerm** implements mode 45 only (`reverse_wraparound_mode`); I found no mode 1045.
- **kitty:** not checked further; its mode table carries no 1045 that I am aware of.
- **freminal** (`Buffer::reverse_wrap_up`): with 1045 at the top screen row it moves into
  scrollback (`cursor.pos.y - 1`). That differs from xterm and Ghostty, which wrap to the
  bottom of the scroll region.
- **Consequence:** option 1 (decompress before writing into scrollback) would preserve
  behaviour that differs from xterm. The consistent fix is to make 1045 wrap within the
  screen as xterm does, which also removes the only path that deliberately puts the
  cursor in scrollback. That is a terminal-semantics change, so it waits for the
  maintainer.

**Maintainer ruling on 168.C12 (2026-12-12): match xterm and Ghostty.** With mode 1045, a
backspace at the top-left wraps to the bottom row of the scroll region, at the right margin
(xterm's `CursorBack`), never into scrollback.

- **Tests first:** mode 1045 at the top-left with and without a scroll region, and with
  DECLRMM margins as xterm's source defines.
- **Docs:** update the escape-sequence documents if 1045's documented behaviour changes
  (`freminal-escape-sequence-docs`).
- **Order:** implemented after 168.C13.

**168.C13 outcome (2026-12-12): not reachable. Pinned by tests, no behaviour change.**

- **kitty `C=1`** maps to `PlacementCursor::Unmoved`: it makes no room, evicts nothing and
  never restores the cursor.
- **iTerm2 `doNotMoveCursor`** goes through `restore_cursor_to_cell`. That finds the origin
  by `RowNumber` after any eviction and clamps it to `visible_window_start(0)`, so the
  restored row is always on screen, even over compressed scrollback.
- **Tests:** five tests in `image_cursor_rule_tests.rs`: a tall image and full scrollback
  over compressed scrollback, a small scroll that follows the text row, and two `C=1`
  cases. Dropping the clamp temporarily makes four tests fail (two new, two existing).
- **Doc fix:** `set_cursor_pos_raw`'s doc comment, which wrongly named kitty `C=1` as a
  caller, is corrected.

**168.C12 done (2026-12-12).**

- **Behaviour:** `Buffer::backspace_extended_reverse_wrap` (`lines.rs`) follows xterm's
  `CursorBack`:
  - mode 1045 works without mode 45, and needs DECAWM;
  - a pending wrap only clears;
  - at the left margin (column 0 if the cursor was already left of it) the cursor goes to
    the right margin of the row above (the DECLRMM right margin, or the last column);
  - from the top row of the scroll region it goes to the region's bottom row; below the
    region, one row up;
  - above the region on the top screen row it stays put (xterm leaves this undefined, and
    Ghostty also stops at the top-left);
  - it never enters scrollback.

  Mode 45 alone never entered scrollback. The only mode-45 case that changes is 45 plus
  1045 with DECAWM off, which used to step into scrollback and now stays put (that
  combination falls through to the mode-45 path, which ignores DECAWM; xterm would not
  wrap at all).
- **Review (2026-12-12):** nothing blocking.
  - **R1, R2, R4:** inaccurate doc text, fixed (docs and comments only).
  - **R3:** mode 45 alone differs from xterm in several ways (pre-existing). Recorded as
    168.C15.
  - **R5:** wrapping into a double-width row sets the last column, as the mode-45 path and
    xterm do. Folded into 168.C15's tests.
  - **R6:** stopping above the region on the top row is a documented choice for a case
    xterm leaves undefined.
- **Tests:** `reverse_wrap_tests.rs` (new) plus revised `backspace_tests` and two handler
  integration tests. 18 buffer tests and 1 integration test failed on the old code.
- **Docs:** `ESCAPE_SEQUENCE_COVERAGE.md` (a new `?1045` row and a corrected `?45` row),
  `ESCAPE_SEQUENCE_GAPS.md` (header), and `SUPPORTED_CONTROL_CODES.md`, whose `?1045` row
  still said "into scrollback".
- **Verification:** `cargo xtask test` 13692/13692 (vttest goldens unchanged); clippy, fmt,
  machete, check-windows, fuzz-replay and lint-markdown clean. Backspace is not on a
  benchmarked path, so there is no gate.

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
- **168.C12 — extended reverse-wraparound can write into a compressed scrollback row.**
  - **Surface:** `Buffer::reverse_wrap_up` (`freminal-buffer/src/buffer/lines.rs`). With
    `XtRevWrap2::Enabled` (DEC private mode 1045), a backspace at column 0 of the top
    screen row deliberately moves the cursor into scrollback. A write that follows then
    hits the `row.rs:242` assertion if the idle tick has compressed that row. In release the
    write is presumably lost when the block is restored. Reproduced with a throwaway test
    in the 168.8 run.
  - **Impact:** needs mode 1045 set, the cursor at the top-left, scrollback already
    compressed, and then a write. Rare, but it is the same corruption class as 165.C3 and
    165.C7.
  - **Fix:** a maintainer decision. Either decompress the target row before writing
    wherever the cursor may legitimately be in scrollback, or stop extended reverse-wrap at
    the top of the screen (a terminal-semantics change; check xterm's mode 1045 behaviour
    first).
  - **Approach once decided:** a failing buffer test first (the throwaway test's sequence),
    then the chosen fix.
  - **Verification:** that test, plus the vttest goldens unchanged.
  - **Scheduling:** reported 2026-12-12 for a ruling. It becomes 168.9 on a follow-on
    branch once ruled.
- **168.C15 — reverse-wraparound mode 45 alone differs from xterm.**
  - **Surface:** `Buffer::handle_backspace` / `reverse_wrap_up` (`lines.rs`). xterm's mode
    45 (`CursorBack`):
    - needs DECAWM;
    - reverse-wraps only into a row above that is soft-wrapped (otherwise it puts the
      cursor at the left margin);
    - with a pending wrap only clears it;
    - honours DECLRMM margins.

    freminal's mode 45 does none of these. It wraps into any row above, ignores DECAWM and
    the margins, and moves to `width-2` from a pending wrap. It also lets 45 plus 1045 with
    DECAWM off wrap through the mode-45 path.
  - **Impact:** applications that rely on xterm's mode 45 (readline-style line editing over
    wrapped lines) can see the cursor land on the wrong row or column. This is
    pre-existing; found by the 168.9 review (R3). `ESCAPE_SEQUENCE_COVERAGE.md` now lists
    the differences.
  - **Fix:** a maintainer decision on matching xterm's mode 45, a terminal-semantics change.
  - **Approach if yes:** fold mode 45 into the same `CursorBack`-shaped routine as 1045
    (soft-wrap check, DECAWM gate, margins, pending wrap). Include a double-width row test
    (the 168.9 review's R5).
  - **Verification:** unit tests per case; the vttest goldens unchanged.
  - **Scheduling:** reported 2026-12-12 for a ruling, together with 168.C14 (CUB shares
    xterm's `CursorBack`). Both become 168.10 if ruled in.
- **168.C14 — CUB (`CSI Ps D`) never reverse-wraps; xterm's does.**
  - **Surface:** `handle_cursor_backward` → `Buffer::move_cursor_relative(-n, 0)` clamps to
    column 0, or to the margins under DECLRMM, and never changes row. xterm drives CUB
    through the same `CursorBack` as BS, so with mode 45 or 1045 set it wraps.
  - **Impact:** an application that relies on CUB reverse-wrapping (rare; readline uses BS)
    gets a clamped cursor. This is pre-existing, and found in the 168.C12 run.
    `ESCAPE_SEQUENCE_COVERAGE.md` now says CUB does not wrap.
  - **Fix:** a maintainer decision on whether CUB should share the backspace
    reverse-wrap rules, as xterm does.
  - **Approach if yes:** route CUB with modes 45 and 1045 through the backspace wrap logic
    with a count; tests per mode, with margins.
  - **Verification:** unit tests; the vttest goldens unchanged.
  - **Scheduling:** reported 2026-12-12 for a ruling; it becomes 168.10 if ruled in.
- **168.C13 — restoring the cursor after an image placement may land in scrollback.**
  - **Surface:** `Buffer::set_cursor_pos_raw` (`freminal-buffer/src/buffer/cursor.rs`)
    clamps only to `rows.len()`. It restores an absolute row after a kitty `C=1` or iTerm2
    `doNotMoveCursor` placement. If `place_image` scrolled in between, the saved index can
    now name a scrollback row, and a following write would go there (and could hit
    `row.rs:242` once that row is compressed).
  - **Impact:** not verified as reachable. Found by the 168.8 review (R2).
  - **Approach:** first a test that places a cursor-preserving image tall enough to scroll,
    with scrollback present, then writes. If it reproduces, keep the restored position in
    screen rows (or a `RowNumber`, per `freminal-row-addressing`) rather than an absolute
    index. The kitty spec defines `C=1` as "do not move the cursor", so this is not a
    semantics choice.
  - **Verification:** that test; the vttest goldens unchanged.
  - **Scheduling:** 168.9, with 168.C12, on the next follow-on branch (investigate first;
    close it as "not reachable" with the test if it does not reproduce).
- **168.C11 — a height grow drops blank rows when the cursor's line already started above
  the window.**
  - **Surface:** `drop_blank_rows_the_cursor_needs` counts from the first row of the
    cursor's line (168.C9), so the count includes any distance that row was already above the
    window before the resize. With that row in scrollback and blank rows below the cursor,
    even a height grow drops rows. The 168.7 review reproduced it: a 4→5 grow went from 12
    rows to 11.
  - **Impact:** this is the ruling taken literally ("keep the line on screen"). It was
    flagged in the 168.7 hold report, and the gate was then accepted without a separate
    ruling. Only blank rows below the cursor go, and no content is lost. Found by the 168.7
    review (R1).
  - **Fix:** a maintainer confirmation. Either keep it (it is now pinned by a test, with the
    comments made truthful), or count only the rows the resize itself moved (a gated
    change).
  - **Verification:** the pinning test exists. If the alternative is chosen, the test flips
    and the resize benchmarks gate it.
  - **Scheduling:** confirmation requested in the 168.7 report (2026-12-12). If the
    alternative is chosen it becomes 168.8 on this branch; otherwise this entry closes as
    "kept".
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

- **168.C16 — Virtual-placement children are skipped when rows are dropped (PR #622
  review).**
  - _Where:_ `freminal-buffer/src/buffer/images.rs`, the image-row check used by the resize
    drop. Children of virtual placements resolve through placeholder cells and are not
    seen, a limitation stated in the function's doc comment.
  - _Impact:_ a row holding only a virtual-placement child could be dropped as blank.
  - _Scheduling:_ Task 177 (v0.13.2, second PR).
  - _Resolved:_ 177.1 (2026-12-13), with ruling R177.2 and the 177.3 review fix R2.
- **168.C17 — A scrolled-back view drifts when a reflow drops rows (PR #622 review).**
  - _Where:_ the GUI-owned scroll offset; `reflow_anchors.rs` translates selection and
    other anchors through a reflow but never the offset.
  - _Impact:_ a view scrolled into history moves by the number of dropped rows. This
    predates Task 168, which only made the drop possible on more resizes.
  - _Scheduling:_ Task 177 (v0.13.2, second PR).
  - _Resolved:_ 177.2 (2026-12-13), translated on the emulator side (R177.1); the shell's
    redraw after a resize still resets it (177.C3).

---

## Task 169 — CI action pins: exact tag comments (v0.13.2)

**Goal.** Every pinned `uses:` in the workflows carries a comment naming the exact tag of its
SHA (for example `# v7.0.1`, not `# v7`), as the `ci-workflow-setup` skill requires. Added on
2026-12-11 (maintainer decision) after lane A noticed major-only comments while adding
`wayland-test.yml`. It runs after Tasks 160 and 165 merge, because both add or edit
workflows, so one pass covers every file.

### 169.1 — Correct the pin comments

- **Scope:** `.github/workflows/*.yml` and `*.yaml`, and any composite action under
  `.github/actions/`; `renovate.json` only if its pinning configuration must change for
  Renovate to keep the exact-tag comments up to date (check what it does today first).
- **What:** for each `uses: owner/repo@<sha>`, find the exact tag that points at that SHA
  (`gh api repos/<owner>/<repo>/git/matching-refs/tags`, or the release list) and set the
  comment to it. A SHA that no tag points at is reported, not guessed. An action pinned by
  tag instead of SHA is pinned to the SHA of that exact tag. Nothing else in the workflows
  changes.
- **Verification:** `actionlint` (if in the dev shell; otherwise the pre-commit hooks), the
  pre-commit hooks, and a list in the plan of every pin with its SHA and tag.
- **Done (2026-12-12).** Tags resolved with `git ls-remote --tags`, taking the most specific
  tag at each SHA. Every action was already pinned by SHA. 40 comments changed, only the
  comment text. `actionlint` is clean. Renovate needs no change: its `github-actions`
  manager matches `.github/workflows/` and any `action.yaml`, so it covers the skipper
  action, and it rewrites a version comment with the full new tag.

  | Action                                      | SHA        | Tag     | Files                                               |
  | ------------------------------------------- | ---------- | ------- | --------------------------------------------------- |
  | `actions/cache`                             | `55cc8345` | v6.1.0  | bench                                               |
  | `actions/checkout`                          | `3d3c42e5` | v7.0.1  | all workflows, skipper                              |
  | `actions/download-artifact`                 | `9000827c` | v8.0.2  | deploy, nightly                                     |
  | `actions/github-script`                     | `3a2844b7` | v9.0.0  | skipper                                             |
  | `actions/upload-artifact`                   | `cf430e03` | v7.0.2  | bench, ci, deploy, fuzz-nightly, nightly            |
  | `apple-actions/import-codesign-certs`       | `288b8ec9` | v7.2.0  | deploy, nightly                                     |
  | `codecov/codecov-action`                    | `303a32d7` | v7.1.1  | ci                                                  |
  | `DeterminateSystems/determinate-nix-action` | `4b040423` | v3.24.3 | ci, gl-pixel, nightly, wayland-test                 |
  | `DeterminateSystems/magic-nix-cache-action` | `84c0677f` | v15     | ci, gl-pixel, nightly, wayland-test                 |
  | `DeterminateSystems/nix-installer-action`   | `3138316d` | v23     | update-flakes                                       |
  | `dtolnay/rust-toolchain`                    | `39008827` | none    | deploy, nightly (comment `# stable`, see 169.C1)    |
  | `dtolnay/rust-toolchain`                    | `df2a88e9` | none    | bench, ci, security-audit (`# master`, see 169.C1)  |
  | `fredsystems/flake-update-action`           | `76d4f6b1` | v3.0.4  | update-flakes                                       |
  | `softprops/action-gh-release`               | `8a0cd651` | v3.0.4  | deploy, nightly                                     |
  | `Swatinem/rust-cache`                       | `d1527c8f` | v2.9.3  | bench, ci, deploy, nightly                          |
  | `taiki-e/install-action`                    | `25f51f6b` | v2.90.7 | ci, security-audit                                  |

  Full SHAs are in the workflow files. `determinate-nix-action`'s old `# v3` comment was
  wrong as well as vague: the `v3` tag points at a different commit.

- **169.C1 — `dtolnay/rust-toolchain` SHAs have no tag.** The action is published by
  branch (`stable`, `master`, one toolchain per branch); its only tag is `v1`, on neither
  pinned SHA, and neither SHA is the current head of its branch. The comments were left
  as they are, as the contract requires. Impact: the comment names a branch, not a
  release, so a reader cannot tell how old the pin is. Fix options (maintainer decision):
  keep branch comments, or replace the action with a `rustup` step. **Ruling (maintainer,
  2026-12-12): keep the branch comments.** It is the action's documented model, the SHA is
  pinned and Renovate keeps it current; this is the one exception to exact-tag comments.

### 169.3 — README CI badge reflects the merge queue

- **Why:** the badge (`ci.yml/badge.svg`, no filter) shows the latest `ci.yml` run on
  `main`. `ci.yml` triggers only on `pull_request` and `merge_group`, and the merge queue
  runs on `gh-readonly-queue/main/pr-…` branches, so the last run recorded on `main` is a
  failed `push` run from 2026-04-15 (run 24477467928), from before the push trigger was
  removed. The badge has shown "failing" ever since (checked 2026-12-12: no filter and
  `?branch=main` give failing; `?event=merge_group` gives passing).
- **What (maintainer decision, 2026-12-12):** point the badge at `?event=merge_group`
  (image and link), so it reflects the gate that protects `main`. No `push` trigger is
  added.
- **Verification:** the badge URL returns "passing"; markdown lint.
- **Done (2026-12-12).** The image has `?event=merge_group` and the link goes to the run
  list filtered by `event:merge_group`; the image URL returned "passing".

### 169.2 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `169.CN` entry.

**Done (2026-12-12).** The reviewer re-resolved every tag with `git ls-remote`, checked
that only comment text changed, the pin table, 169.C1, the Renovate coverage and the badge.
No findings.

---

## Task 171 — Superlinear parsing of ESC-dense strings (v0.13.2)

**Goal.** Parsing stays linear in input size for any byte stream, including control
strings dense with `ESC`, so terminal output cannot make the PTY thread do superlinear
work (`freminal-trust-boundary`). Added on 2026-12-12 as a follow-on of Task 165 (R10,
R11): the new `string_caps` target found it within 120 s (165.C5).

**Finding (165.C5).**

- A DCS body that repeats a block containing `ESC ESC`: the first `ESC ESC` aborts the
  plain DCS, and the rest goes through the general parser.
- Measured on the instrumented fuzz build under load (25–34): about 2.9 s for 1 MiB, 11 s
  for 1.5 MiB and 14.9 s for 2 MiB, so cost grows faster than input size. A release build
  is not yet measured.
- Reproducer: 14 bytes, hex `0506017e3b0010041b1b03ad6111` (165.C5 entry);
  `/tmp/opencode/t165-findings/slow-esc-dense-string/original`.

**Decided at activation.** The parse result (which sequences are recognised, where a DCS
aborts) does not change; only the cost does. No terminal semantics are altered; if the fix
seems to require changing what a byte sequence means, stop and report.

**Outcome (2026-12-12): closed as refuted.** Instruction counts show parsing this input
is linear in input size. No benchmark row, test or code change was made; 171.1 and 171.2
are not run.

Counts are `perf stat -e instructions:u`, with the reproducer's 9-byte block fed in 64 KiB
pieces as `string_caps` feeds it:

| Build and path                        | Small size         | Large size         | Ratio (size ratio) |
| ------------------------------------- | ------------------ | ------------------ | ------------------ |
| Release, parser only                  | 0.233 G at 1 MiB   | 3.70 G at 16 MiB   | 15.9x (16x)        |
| Release, `handle_incoming_data`       | 0.665 G at 1 MiB   | 10.59 G at 16 MiB  | 15.9x (16x)        |
| Debug, `handle_incoming_data`         | 0.896 G at 256 KiB | 3.577 G at 1 MiB   | 4.0x (4x)          |
| Fuzz build, `string_caps` (unchanged) | 1.41 G at 64 KiB   | 20.63 G at 1 MiB   | 14.6x (16x)        |

- The release build costs about 221 instructions per byte in the parser and about 631
  through the emulator, at every size measured. At 4 MiB and above the emulator run is
  evicting scrollback, and the cost is still linear.
- The release profile is flat: `push_to_limit` 9%, `Row::insert_clusters_with_limit` 7%,
  grapheme segmentation 6%, then UTF-8 decoding, allocation and Unicode width at 2–4% each.
- Why 165.C5 looked superlinear: its figures are wall-clock times taken under load average
  25–34, on an instrumented build (sanitizer and coverage, about 20,000 instructions per
  byte here). With the machine otherwise idle, the original reproducer runs in 2.4 s. The
  unmodified target feeds a DCS string at most 1 MiB (`LARGE_CAP_FED`), so the 1.5 MiB and
  2 MiB points cannot have come from it.
- The constant factor is real: the block inserts two characters of text every 9 bytes,
  with many small allocations. It is not taken (R8): it has no clear share of any
  workload, and the profile names no single step to fix.

### 171.1 — Profile, fix, test

- **Scope:** `freminal-terminal-emulator/src/ansi.rs` and the ANSI parser modules the
  profile names, their tests, `freminal-terminal-emulator/benches/buffer_benches.rs` (one
  new benchmark row) and `fuzz/regressions/string_caps/`.
- **What:**
  1. A benchmark row that parses an ESC-dense string at two sizes (for example 256 KiB
     and 1 MiB), so the growth is visible; baseline it.
  2. Profile the ESC path (instruction counts and call stacks), name the superlinear step.
  3. Make it linear, keeping every parse result identical.
  4. A test that parses the same pattern at two sizes and asserts the work (or the parser's
     own step count) scales linearly, without a wall-clock bound.
  5. The reproducer under `fuzz/regressions/string_caps/`; `fuzz-replay`; a sandboxed
     120–300 s `string_caps` run.
- **Gate:** the parser rows in `freminal-bench-table`, including the non-ASCII
  `parse_plain_text` rows (the 163.C4 code-layout sensitivity), in a quiet slot.

### 171.2 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `171.CN` entry.

**Not needed (2026-12-12).** Task 171 was closed as refuted with no code change; there was no
diff to review.

---

## Task 172 — Nix package rebuilds on every commit (v0.13.2)

**Goal.** The flake's `freminal` package derivation changes only when something the build
uses changes: code, `Cargo.*`, build resources or the version. A commit that touches only
the README, the plans, the workflows or the profiling assets leaves the derivation
unchanged, so the nixos automation (which bumps the flake input only on a derivation
change) stops rebuilding for them. Added on 2026-12-12 (maintainer request) after a README
commit and an action-pin bump each triggered a rebuild.

**Cause (2026-12-12).**

1. `src = pkgs.lib.cleanSource ./.;` (`flake.nix`, the `freminal` package) puts the whole
   repository into the source hash: `README.md`, `Documents/`, `.github/`, `assets/` and
   so on.
2. `env.VERGEN_GIT_DESCRIBE = "v${version}-${self.shortRev or self.dirtyShortRev or "nix"}"`
   puts the commit hash into the build environment, so every commit changes the
   derivation, whatever it touches.

**Maintainer rulings (2026-12-12).**

- Cause 1: build `src` with `lib.fileset`, from exactly what the package build needs.
- Cause 2: option (a). Nix builds embed the version only (for example
  `v0.13.2-beta.1`), with no commit hash. Cargo and CI builds keep the commit through
  `build.rs`'s own `git describe`.

### 172.1 — Filtered source and a version-only describe

**Done (2026-12-12).** `packageSrc` fileset (manifests, eight members, xtask's manifest
and `main.rs` only, `res`, four `assets/` paths, `shell-integration`,
`config_example.toml`, `fuzz/regressions/frec_parse`); describe `v${version}`;
`nix build .#freminal` passes. drvPath unchanged by README-only, `Documents/`+`.github/`
and xtask-only commits; changed by a `.rs` commit (scratch clone).

- **Scope:** `flake.nix`; `freminal-terminal-emulator/build.rs` and the About text in
  `freminal/src/gui/menu.rs` only if a version-only describe needs handling there;
  `Documents/DESIGN_DECISIONS.md` (the Task 107 "Build Version Embedding" entry: record the
  Nix exception and why).
- **What:**
  - Replace `cleanSource ./.` with a `lib.fileset.toSource` union of what the build
    reads: the workspace `Cargo.toml` and `Cargo.lock`, every workspace member crate
    directory (`freminal*`, `portable-pty`, `xtask`, whichever `cargo build` needs to
    resolve the workspace), and the resources the build or `postInstall` reads (`res/` and
    anything `include_bytes!`/`include_str!` or `build.rs` reference). Find the set from
    the code (grep the `include_*!` macros and `build.rs` paths); do not guess.
  - Set `VERGEN_GIT_DESCRIBE` to `v${version}` with no commit, and make sure the About
    dialog shows it sensibly (no dangling separator).
  - Check every other derivation in the flake that uses `./.` as source (the `terminfo`
    package already uses a fileset) and apply the same filter where it is a package
    output; dev shells and checks may keep the full tree.
- **Verification:**
  - `nix build .#freminal` succeeds, and the app reports the version-only describe.
  - Derivation stability, shown by `nix eval --raw .#packages.x86_64-linux.freminal.drvPath`:
    identical before and after a commit that touches only `README.md` (and one touching
    only `.github/` and `Documents/`), and different after a commit that touches a `.rs`
    file. Use throwaway commits in a scratch clone, never on the task branch.
  - `nixfmt`, `statix`, `deadnix` (pre-commit) and `cargo xtask test`.
  - No `flake.nix` change outside the package source and its describe; lane E's and the
    `wayland-test` hunks stay untouched.

### 172.2 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `172.CN` entry.

**Done (2026-12-12).** Four findings, all fixed: R1 xtask narrowed to its manifest and
`main.rs`; R2 `.cargo` dropped; R3 DESIGN_DECISIONS wording on the About and
`TERM_PROGRAM_VERSION` strings; R4 the fileset comment notes why bench fixtures are out.

---

## Task 173 — Cheap debug buffer consistency check (v0.13.2)

**Goal.** The debug-build buffer consistency check costs amortised O(1) per line feed
instead of a walk over every row, so fuzz and debug builds stop paying about 1.9 M
instructions per line feed, while the check keeps catching the invariant violations it
exists for (it is how fuzzing exposes buffer bugs such as 165.C3). Added on 2026-12-12 as a
follow-on of Task 165 (R10, R11): it is the root cause of the `string_caps` timeout 165.C6.

**Finding (165.C6).**

- A 13-byte `string_caps` input (hex `f4feff3f0b0b0b0b5c07030b07`) prints about 524 KB of
  ordinary text, half of it line feeds. It costs a linear ~1.93 M instructions per line
  feed and takes ~43 s on a quiet machine, over libFuzzer's 25 s limit.
- `perf record` puts the time in `Buffer::debug_assert_live_rows_consistent`
  (`freminal-buffer/src/buffer/lifecycle.rs`), a `cfg(debug_assertions)` check that walks
  all ~10k rows' block references on every line feed, multiplied by coverage
  instrumentation. Release builds never run it.

**Decided at activation (orchestrator).** Fix the root cause rather than bounding the
harness: the harness bound proposed in 165.C6 is not taken. The check's coverage must not
drop where the invariant can actually change.

### 173.1 — Make the check cheap, keep its power

- **Scope:** `freminal-buffer/src/buffer/lifecycle.rs` and wherever the check is called and
  the block reference counts change (compression, eviction, decompression, reflow); their
  tests.
- **What:** first establish when `live_rows` versus the row store's block references can
  change. Then run the full check only after the operations that can change them (or keep
  an incremental count that is checked in O(1)), and keep the full walk under `cfg(test)`
  after each such operation so the unit tests keep full coverage. No `debug_assert` is
  removed outright. Record the reasoning in the code.
- **Verification:**
  - the 165.C6 input: instruction counts before and after (expect a large drop), and it
    runs well inside 25 s;
  - a deliberately broken `live_rows` update (a temporary edit, reverted) is still caught
    by the check in a unit test;
  - `cargo xtask test`, clippy, `check-windows`, `fuzz-replay`.
- No benchmark gate: the change is debug-only. Confirm release code is byte-for-byte
  unaffected by checking that no non-`cfg(debug_assertions)` code changed.

- **Done (2026-12-12).**
  - **When the invariant changes:**
    - block-map entries and `live_rows` change only at `compress_scrollback_block`,
      `ensure_decompressed`, `evict_front_rows` (the only per-line-feed path, through
      `release_block_rows`), `replace_all`/`take_rows` (reflow, after the table is emptied),
      `full_reset`, and park/unpark or a parked resize (which move rows and table
      together);
    - `pop` only discards rows with no block reference;
    - the parked-screen row walks guard state that changes only at `set_size` and at
      park/unpark.
  - **Scheme:**
    - a debug-only `BlockTally { refs, live }` in `RowStore`, compared in O(1) by
      `debug_assert_invariants`;
    - `release_block_rows` asserts its block falls by exactly the rows released
      (O(evicted));
    - the full recount (`debug_assert_block_walk`) runs after compression,
      decompression and ED 3;
    - `debug_assert_full_scan` (block walk plus the parked width and namespace walks) runs
      at the end of `set_size`, `enter_alternate`, `switch_to_primary` and `full_reset`;
    - under `cfg(test)` the full scan runs on every invariants call;
    - the tally cannot see offsetting errors or a wrong block id; the walk can, and a test
      pins that.
  - **Before and after,** 165.C6 input, scratch `string_caps` fuzz build against this
    branch:
    - `original`: 514.9 G → 29.8 G instructions, 43–46 s → 3.2 s;
    - `quarter`: 118.0 G → 7.47 G instructions, 10 s → 0.9 s.
  - **Deliberate breaks (reverted), each caught:**
    - a skipped decrement, by the release assert in the unit tests and in the new
      non-`cfg(test)` integration test `tests/compressed_scrollback_bookkeeping.rs`;
    - a block not freed at zero, by the O(1) tally in the integration test;
    - doubled `live_rows`, by the tally (and 48 unit tests).
  - **Release unaffected:** every added line is under `cfg(debug_assertions)` or
    `cfg(test)`. The release `--emit=asm` of `freminal-buffer` differs only in 22 panic
    `Location` line-number constants, with zero instruction differences.
  - **Verification:** `cargo xtask test` 13651/13651; clippy, fmt, machete, check-windows
    and fuzz-replay clean. `check-docs` fails on a pre-existing link (173.C1).

### 173.2 — Review

A `reviewer` pass over the task diff. Every finding is fixed or becomes a `173.CN` entry.

- **Done (2026-12-12).** Nothing blocking or should-fix. The reviewer confirmed:
  - the audit of block-map and `live_rows` writes is complete;
  - the parked-screen sampling misses nothing between full scans;
  - release clippy is clean;
  - a deliberate break fires in the non-`cfg(test)` integration test.

  Its three nits are fixed:
  - **R1:** the tally subtractions assert on underflow; the tests that plant references
    re-tally.
  - **R2:** an idle compression run recounts once at its end, through a debug-only
    `BlockWalk` mode on `RowStore`; a direct `compress_scrollback_block` still walks.
  - **R3:** a redundant `cfg` was dropped.

  The 165.C6 input re-measured at 29.84 G instructions (3.6 s), unchanged. `cargo xtask
  test` 13656/13656; clippy (debug and release), fmt, check-windows and fuzz-replay clean.

### Task 173 cleanup entries

- **173.C1 — `cargo xtask check-docs` fails on the integration branch.**
  - **Surface:** `freminal/src/gui/terminal/widget.rs:3386`: the public doc of `show` links
    to the private `MiddleClickPasteRequest::Requested`. It came in with `d4277561`
    (161.5).
  - **Impact:** `cargo xtask ci` (which runs `check-docs`) fails on `v0.13.2-protocols`.
    It does not block the test suite.
  - **Fix:** write the variant in backticks without the link, or make the link target
    visible to rustdoc.
  - **Verification:** `cargo xtask check-docs`.
  - **Scheduling:** the orchestrator's integration-branch fix-up after Task 161 (the file
    is lane A's, outside Task 173's scope). Reported 2026-12-12.
