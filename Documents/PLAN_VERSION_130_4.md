# PLAN_VERSION_130_4.md — v0.13.4 "Drag & Drop"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.4 tasks only.

**Status:** Planned.

The kitty drag-and-drop protocol (OSC 72), blocked locally by winit's drag-and-drop API.
Tasks 142–145 (unscroll, DECCARA/DECSACE, colour control and the colour stack, kitty
shell-integration compatibility), 180 (tab groups) and 181 (shell prompt after Reset
Terminal) moved here from v0.13.2 on 2026-12-14, when v0.13.2 was re-scoped. Task 189 and the
kitty 1.0 watch (Tasks 190–192, TENTATIVE) were added on 2026-12-18 from the kitty re-audit.
Task 193 (cluster-table reclamation) was added on 2026-12-19 from Task 104's review, and Task
194 (pending-wrap cursor state) on 2026-12-20 from its final review.
Task 199 (wakeable PTY reader) was added on 2026-12-20 from Task 197's review (197.C2).
Task 200 (SGR decoration completion) was added on 2026-12-20 by the maintainer.
Task 201 (program-status attention) was added on 2026-12-20 by the maintainer.
Task 202 (kitty file transmission consent) was added on 2026-12-20 by the maintainer.
Task 203 (triple-click line selection on wide words) was added on 2026-12-20 by the maintainer.
Task 196 (OSC parser bulk terminator scan) was added on 2026-12-20 from Task 102's transfer
benchmark (cleanup entry 102.C35).
Task 207 (wide-glyph integrity across buffer operations) was added on 2026-12-20 by the
maintainer from Task 195's `multicell_ops` findings (cleanup entry 195.C6, question 195.Q3).
On 2026-12-21 the maintainer ruled the version's scope and lanes, ruled Task 145's open
questions (R145.1, R145.2), confirmed Tasks 105 and 189 as blocked, and added Tasks 208 (Nix
binary cache, issue #677), 209 (website configuration reference, issue #671), 210 (FREC
compression, issue #674) and 211 (click-to-move-cursor-at-prompt, split out of Task 145).
Also on 2026-12-21, while the v0.13.x plans were being retired, the maintainer added Tasks 212
(macOS Option-as-Alt check, from v0.13.1 entries 152.C2 and 137.C17), 213 (DECLRMM full-width
region scroll, from v0.13.2 entry 177.C1), 214 (OS dark-mode preference as an enum, from v0.13.2
entry 183.C13) and 215 (keep a scrolled-back view through output, from v0.13.2 entry 177.C3).
Every task is an enriched stub, decomposed at activation.

## Scope (maintainer, 2026-12-21)

- v0.13.4 is every task in this document **except the kitty 1.0 watch (Tasks 190–192)**. The
  maintainer decides those after the rest of v0.13.4 is done.
- Kitty work not finished in v0.13.4 is pulled out afterwards and scheduled then. Today that
  means Tasks 105 and 189, which are blocked on the windowing stack.
- Unicode 18 (issue #626) and `unicode-segmentation` 1.14 stay out; see "Unicode 18 (out of
  scope)" below.

## Execution model (lanes)

Lanes run in parallel worktrees (`parallel-work-isolation`). Tasks within a lane run in the
order given, one after another. Each task is decomposed when its lane reaches it, against the
code as it then exists.

| Lane | Area               | Order                                   | Note                                               |
| ---- | ------------------ | --------------------------------------- | -------------------------------------------------- |
| A    | Buffer correctness | 207 → 213 → 194 → 142 → 143 → 193 → 220 | Strictly sequential                                |
| B    | PTY                | 199                                     | Also closes 197.C3 and 102.C42                     |
| C    | Parser and render  | 196 → 144 → 200                         | 200 waits for Lane A's 194                         |
| D    | GUI and policy     | 203 → 202 → 201 → 214 → 215 → 180       | 180 last: it rewrites the strip                    |
| E    | Shell integration  | 145 → 181 → 211                         | One editor for the shell scripts                   |
| F    | Infrastructure     | 208, 209, 210                           | 209 before Lane D reaches 202; 208 with maintainer |
| —    | Maintainer         | 212                                     | macOS run by the maintainer; no lane               |
| —    | Blocked            | 105, 189                                | Windowing stack; see the stubs                     |

Why each lane is ordered as it is:

- **Lane A.** Task 207 turns on the `multicell_ops` fuzz target's wide-glyph check, so every
  later buffer change is tested against it. Task 194's ICH and DCH work (195.C9) overlaps
  207's ICH and DCH fixes. Tasks 142 and 143 add new buffer operations, so they should obey
  207's and 194's invariants from the start rather than be retrofitted. Task 193 sweeps every
  place a cluster id can live, including anything the earlier tasks add, so it goes last.
  Task 213 changes the region-scroll predicate in `scroll.rs` and `lines.rs`; it follows 207
  so its tests run under the wide-glyph check, and precedes 194, whose cursor-model change
  touches the same scroll and wrap paths.
- **Lane B.** Task 199 is self-contained in the PTY reader and teardown. It also closes
  197.C3 (macOS reap without `WNOWAIT`) and 102.C42 (the child-exit Close branch).
- **Lane C.** Task 196 changes the OSC string path before Task 144 adds OSC 21 traffic to it.
  Task 200 may widen `FontDecorationFlags`, and any `Cell` or `Row` growth is a maintainer
  stop, so its size check runs only once `Cell` is settled. Tasks 207 and 194 are the Lane A
  tasks that change `Cell`; 142, 143 and 193 do not. So 200 waits for Lane A's 194, not for
  the whole of Lane A.
- **Lane D.** Task 201 changes the tab strip's badge layout (`tab_strip_layout.rs`), and Task
  180 rewrites the tab strip, so 180 comes after 201. Tasks 203 and 202 are smaller and
  independent of the strip. Task 202 waits for Task 209 (Lane F), so its new config keys carry
  the Settings-location and "since" data from the start; 201 follows 202, so it does too.
  Tasks 214 and 215 are independent of the strip and of each other; they run before 180 so
  the strip rewrite comes last.
- **Lane E.** Task 181's mechanism may be a shell-integration hook. Running it after Task 145
  keeps the shell scripts with one editor. Task 211 builds on the command-block model Task 145
  changes.
- **Lane F.** The three tasks share no code and may run in any order, except that Task 209
  lands before Lane D reaches Task 202. Task 208 runs in a dedicated session with the
  maintainer, who owns the cache and its secret.
- **Across lanes.** Tasks 203 (Lane D) and 211 (Lane E) both edit
  `freminal/src/gui/terminal/input.rs`: expect a merge conflict in the file, not in the logic.
- **Blocked.** Tasks 105 and 189 wait on winit; neither has an approved FFI route.
- **Maintainer.** Task 212 is a manual macOS run; any code fix it leads to is scheduled from
  its result.

## Tasks

| #   | Task                                      | Milestone | Scope | Status      | Depends on                         |
| --- | ----------------------------------------- | --------- | ----- | ----------- | ---------------------------------- |
| 142 | Unscroll (`CSI Ps + T`)                   | v0.13.4   | M     | Planned     | 128                                |
| 143 | DECCARA / DECSACE                         | v0.13.4   | M     | Planned     | 128, 140                           |
| 144 | Color Control (OSC 21) & Colour Stack     | v0.13.4   | L     | Planned     | 128, 129, 130, 132                 |
| 145 | Kitty Shell-Integration Compatibility     | v0.13.4   | M     | Planned     | 129; R145.1, R145.2 ruled          |
| 180 | Tab Groups and Tab Bar Revamp             | v0.13.4   | L     | Stub        | 97                                 |
| 181 | Shell Prompt After Reset Terminal         | v0.13.4   | S     | Stub        | 170                                |
| 105 | Kitty Drag & Drop (OSC 72)                | v0.13.4   | XL    | Planned     | 102, 133; windowing DnD capability |
| 189 | Kitty Keyboard: Lock-State Bits           | v0.13.4   | S     | Stub        | 137; winit lock state              |
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | Stub        | 197                                |
| 200 | SGR Decoration Completion                 | v0.13.4   | L     | Stub        | 104, 140                           |
| 201 | Program-Status Attention                  | v0.13.4   | M     | Stub        | 76, 186                            |
| 202 | Kitty File Transmission Consent           | v0.13.4   | M     | Stub        | 133, 146, 148, 187                 |
| 203 | Triple-Click Line Selection on Wide Words | v0.13.4   | S     | Stub        | 104                                |
| 207 | Wide-Glyph Integrity Across Buffer Ops    | v0.13.4   | L     | Complete    | 104, 195                           |
| 190 | Kitty 1.0 Input Protocols                 | v0.13.4   | L     | Tentative   | kitty 1.0; 128–130, 141            |
| 191 | Kitty 1.0 Text and Rendering              | v0.13.4   | XL    | Tentative   | kitty 1.0; 104                     |
| 192 | Kitty 1.0 Small Additions                 | v0.13.4   | M     | Tentative   | kitty 1.0; 105, 135                |
| 193 | Cluster and Block-Text Reclamation        | v0.13.4   | L     | Stub        | 104                                |
| 194 | Pending-Wrap Cursor State                 | v0.13.4   | M     | In progress | 104                                |
| 196 | OSC Parser Bulk Terminator Scan           | v0.13.4   | M     | Stub        | 102                                |
| 208 | Nix Binary Cache (Cachix)                 | v0.13.4   | S     | Stub        | None                               |
| 209 | Website Config Reference (freminal side)  | v0.13.4   | M     | Stub        | 19                                 |
| 210 | FREC Compression                          | v0.13.4   | M     | Stub        | 59                                 |
| 211 | Click to Move the Cursor at a Prompt      | v0.13.4   | M     | Stub        | 145                                |
| 212 | macOS Option-as-Alt Check (137.C17)       | v0.13.4   | S     | Stub        | 137, 152; maintainer macOS run     |
| 213 | DECLRMM Full-Width Region Scroll          | v0.13.4   | M     | In progress | 117, 177; Lane A after 207         |
| 214 | OS Dark-Mode Preference as an Enum        | v0.13.4   | S     | Stub        | 52, 183                            |
| 215 | Keep a Scrolled-Back View Through Output  | v0.13.4   | M     | Stub        | 159, 177; R215.1 ruled             |
| 220 | Line-Size Controls With L/R Margins       | v0.13.4   | M     | Stub        | 194; Lane A after 193              |

---

## Task 105 — Kitty Drag & Drop (OSC 72) (stub, v0.13.4)

**Goal.** Implement the drag-and-drop protocol: accepting drops (including remote machines
and remote directory reading), starting drags (including to remote machines), the `t=q`
detection query, multiplexer behaviour and the machine-id.

**Status change (2026-10-08).** The spec was marked stable upstream on 2026-06-12 (commit
`8be4ea67`, "Mark dnd protocol as stable", kitty #9984 closed). Later edits are
security-driven (0.49.0: data requests before a drop must fail with `EPERM`; session data
is discarded on leave) or informational. The protocol therefore meets the "current, stable"
criterion and moved here from the retired `PLAN_VERSION_DND.md`.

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

---

## Task 142 — Unscroll `CSI Ps + T` (stub, v0.13.4)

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

## Task 143 — DECCARA / DECSACE (stub, v0.13.4)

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

## Task 144 — Color Control (OSC 21) & Colour Stack (stub, v0.13.4)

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

**Absorbs 136 D4 follow-up (user ruling 2026-12-06).** Task 136 made freminal follow
kitty's `background_opacity` rule: below full opacity only default-background cells are
translucent and every other background is opaque, with the base fill drawn only under
default-background cells and outside the grid. kitty's exception list,
`transparent_background_colors` (each colour translucent at its own `@alpha`, settable through
OSC 21 `transparent_background_colorN`), is added here, on top of Task 136's per-cell base fill.
Re-check the R18 note above against Task 136's per-cell fill before deciding on `blend_func`.

**Re-audit additions (2026-12-18).**

- The spec table names `transparent_background_color1..7`, but kitty 0.51.1's
  implementation accepts `1..8` (`kitty/window.py`, the OSC 21 key parser). The question is
  not settled by the table: spec and reference implementation disagree, so record the
  choice as a decision at activation (accepting 8 keeps parity with kitty).
- kitty master reworked OSC 10–19, 21 and 110–119 for correctness; re-read the spec at
  activation.

## Task 145 — Kitty Shell-Integration Compatibility (stub, v0.13.4; ruled 2026-12-21)

**Goal.** Accept the shell-integration escape codes that kitty's own scripts, fish 3.8+ and
nushell emit.

**Audit findings.**

- **`kitty-shell-cwd://host/path` OSC 7 is rejected**, with a warn on every prompt
  (`shell_integration.rs:25`). Kitty accepts both schemes.
- **`OSC 133;k;…`** (bash-kitty integration, six per prompt) warns on every prompt.
- **Untagged OSC 133 A/C/D is dropped by design.** The same goes for `k=s` secondary
  prompts, `cmdline=`/`cmdline_url=`, `redraw=`, `special_key=` and `click_events=`. The
  `freminal=1; fid=` gate is recorded in `DESIGN_DECISIONS.md:837-848`.
- **Click-to-move-cursor-at-prompt is missing.** Moved out to Task 211 (below).

**Rulings (maintainer, 2026-12-21).** These replace the former gate: accepting untagged OSC 133
reverses a recorded design decision, so it waited on the maintainer.

- **R145.1: foreign and untagged OSC 133 markers drive command blocks** in panes where
  freminal's own shell integration is not active. This reverses the `DESIGN_DECISIONS.md`
  section "The `freminal=1; fid=<id>` marker convention".
  - freminal's scripts move to canonical OSC 133 carrying the semantic-prompts spec's `aid=`
    parameter. `aid`'s semantics are recalled, not yet re-read: verify them against the
    semantic-prompts spec at activation before relying on them.
  - The old `freminal=1;fid=` form is still accepted for one version, and the
    shell-integration version marker is bumped (`freminal-shell-integration`).
  - Once freminal's own markers have appeared in a pane, untagged markers are ignored in that
    pane, so a foreign emitter inside freminal's integration cannot split or close its blocks.
  - The command-block state machine treats a repeated A, C or D as a no-op, since foreign
    emitters (and two integrations at once) repeat them.
- **R145.2: Task 170's `InputReportingReset` fires on any D that closes a block**, tagged or
  not.

**Still in this task (decision-free).**

- Accept `kitty-shell-cwd://` in OSC 7 alongside `file://`, through the OSC 7 sink Task 188
  already shares with OSC 9;9.
- Consume `OSC 133;k;…` silently.

**Activation checklist (what changes when this lands).**

- Rewrite the `DESIGN_DECISIONS.md` section "The `freminal=1; fid=<id>` marker convention" to
  the R145.1 rule. It is deliberately left unchanged until then.
- The `freminal-shell-integration` skill: the `freminal=1;fid=` gate, the marker format, and
  the one-version acceptance of the old form.
- The `docs/vt` OSC 133 entries (`docs/vt/sequences/osc/osc-133-*.toml`) and the
  `docs/vt/concepts/osc-133-freminal.md` concept page (`freminal-escape-sequence-docs`).
- The tests that pin the drop, which are reversed rather than deleted. Found on 2026-12-21
  (re-check at activation):
  - `foreign_osc_133_markers_produce_no_command_blocks` and
    `plain_osc_133_markers_without_freminal_tag_produce_no_blocks`
    (`freminal-terminal-emulator/src/interface.rs`);
  - `foreign_marker_rejection_is_handled_at_parse_layer`
    (`terminal_handler/shell_integration.rs`);
  - the `parse_*_without_freminal_tag_returns_none` tests
    (`freminal-common/src/buffer_states/ftcs.rs`);
  - `osc133_ftcs_foreign_marker_silently_consumed` and
    `osc133_known_foreign_marker_consumed_without_output` (`ansi_components/osc.rs`);
  - for R145.2, `an_untagged_d_resets_nothing` and
    `a_d_through_tmux_passthrough_that_is_untagged_resets_nothing`
    (`freminal-terminal-emulator/tests/command_end_mode_reset.rs`).
- Task 186's program-status tests that describe what an untagged prompt start does
  (`freminal-terminal-emulator/tests/program_status.rs`, for example
  `an_untagged_prompt_start_changes_nothing_else_about_osc_133`) are re-read against R145.1:
  a tagged-only assumption there changes too.
- The shell scripts under `shell-integration/` (all three shells), with their tests.

**Re-audit additions (2026-12-18).** OSC 9;9 is a second working-directory path (Task 188
routes it through the OSC 7 sink); reuse that sink here rather than adding another.

## Task 180 — Tab groups and tab bar visual revamp (stub, v0.13.4)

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

## Task 181 — Shell prompt after Reset Terminal (stub, v0.13.4)

**Goal.** After "Reset Terminal" (Task 170.4), the shell redraws its prompt at once. Added on
2026-12-13 (maintainer request) from the manual check of Task 170: today the action is a
plain RIS, so the screen is cleared with the cursor at the top left and the shell does not
know; the prompt only reappears after the next command finishes. WezTerm's
`ResetTerminal` behaves the same way.

**Sequencing (2026-12-21).** Lane E, after Task 145: its mechanism may be a shell-integration
hook, and running it after 145 keeps the shell scripts with one editor.

**Scope (decide details at activation).**

- Research how kitty and Ghostty bring the prompt back after their reset actions (for
  example a window-size notification to the child after the reset, or a shell-integration
  hook), describing behaviour only (clean room).
- Choose the mechanism; it must not inject input the user did not type, and must keep the
  reset itself a plain RIS in stream order.
- Tests for whatever the PTY or shell-integration side does, and the docs.

---

## Task 189 — Kitty Keyboard: Lock-State Bits (stub, v0.13.4; blocked on winit)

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

## Task 193 — Cluster and Block-Text Table Reclamation (stub, v0.13.4)

**Goal.** Free the entries of a pane's cluster table that no row uses any more, so a
long session never runs out of room for grapheme clusters or text sizing block text. Added on
2026-12-19 by maintainer ruling, from Task 104's review (104.19, finding R4; entry 104.C21).

**Problem.**

- The cluster table (`freminal-common/src/buffer_states/cluster_table.rs`) is append-only and
  deduplicated by design: it never shrinks.
- Every distinct multi-code-point cluster, and every distinct block text longer than an inline
  cluster, stays counted for the life of the pane. Block text has its own 256 KiB budget
  (`MAX_MULTICELL_TABLE_BYTES`), and the entry count is shared.
- When the table is full the two kinds fail differently:
  - an ordinary cluster falls back to U+FFFD;
  - a block's text is dropped and the block vanishes.
- A realistic trigger: a program that redraws a 20-byte `w≠0` clock every second runs out after
  about 13 000 distinct texts (a few hours). Every mark attached to a long block also interns a
  whole new copy of its text.
- Task 104 documents the limit (the code comment on `intern_multicell`,
  `KITTY_PROTOCOL_REFERENCE.md`'s text-sizing differences list, `docs/kitty-protocols.md`).

**Where ids live** (any sweep has to see all of them):

- live cells;
- `CompactRow` bytes;
- LZ4-compressed scrollback blocks;
- `Arc` snapshots the GUI holds, which read the table through `ClusterTableView`;
- saved cursor and other saved state.

**Likely design: option (a), reference counts or a generation mark at the idle tick.**

- Mark every id that a row on screen or in the scrollback uses, and free the rest.
- Costs:
  - A pass that decompresses all compressed scrollback (or a per-block id summary, written at
    compression time, so the pass can skip decompression).
  - A GUI snapshot epoch, so an id is not reused while a snapshot that names it is still
    held.
  - Id reuse must not change the meaning of a cell that survives the sweep.
- It runs on the PTY thread's existing idle tick, and must add no per-cell cost to the
  ordinary write path.

**Recorded alternatives.**

- (b) Block text in its own table, freed on RIS, ED 3 or empty scrollback. Simple, but it does
  not help a long session, and it leaves ordinary clusters unchanged.
- (c) A per-pane cap with an eviction policy for `w≠0` texts. This needs a decision on what an
  evicted block shows.

**Open questions (decide at activation).**

- Whether the sweep frees ids eagerly or only when the table is near full.
- Whether block text should fall back to something visible, as U+FFFD does for clusters, while
  the budget is exhausted.
- Benchmarks: the idle compaction and compression ticks (`freminal-bench-table`) gate the sweep.

---

## Task 194 — Pending-Wrap Cursor State (v0.13.4; activated 2026-12-22)

**Goal.** Keep "a wrap is pending" as cursor state of its own, separate from the cursor column,
as xterm does, so freminal can tell a pending wrap at the right margin from a cursor moved to
the column after it. Added on 2026-12-20 by maintainer ruling, from Task 104's final review
(entry 104.C26).

**Problem.** freminal stores a pending wrap as a column one past the line end: `x == width` at
the screen edge, and `x == right + 1` at the right margin when DECLRMM is on. With DECLRMM on,
`right + 1` is also an ordinary column that CUP, CHA and HPA can reach, so the two states
collide. Two cases follow.

1. **The column just after the right margin.** `Buffer::wrap_bounds_at`
   (`freminal-buffer/src/buffer/attach.rs`) treats a cursor right of the right margin as
   printing to the screen edge, following xterm's `dotext`
   (`right = cur_col > rmargin ? last_col : rmargin`). At `x == right + 1` it must assume a
   pending wrap and use the margin span. So `CSI ?69h`, `CSI 4;5s`, `CSI 1;6H`, `a` prints at
   (1, 3) in freminal and at (0, 5) in xterm. The same holds for text sizing blocks.
2. **VS16 or SARA AM at the start of a wrapped row.** `last_wrap_column` (`attach.rs`) finds
   the previous cell at the end of a wrapped row by assuming the row's write ran to the
   margin, because the buffer does not record where that write started. If a line started
   right of the margin and ran to the screen edge before wrapping, a VS16 or SARA AM arriving
   as the next row's first character misses its cell. The one-write path handles the same text.
   The same-row case was fixed in Task 104.

**Tests that pin the current behaviour** (reverse them when this lands):

- `text_written_in_the_column_after_the_right_margin_wraps_as_a_pending_wrap_does` and
  `a_block_written_in_the_column_after_the_right_margin_wraps_as_a_pending_wrap_does`
  (`freminal-terminal-emulator/tests/text_sizing.rs`), for case 1.
- `rep_after_a_text_only_widen_repeats_a_narrow_cell`
  (`freminal-terminal-emulator/tests/unicode_cells_split_chunks.rs`), for case 1. A heart at
  `right + 1` stays text-only under a later VS16.
- Case 2 has no pinning test. This task adds a one-write against two-write test for it.
- Related tests that must keep passing:
  - `writing_right_of_the_right_margin_runs_to_the_screen_edge_then_wraps_to_the_left_margin`
    (`freminal-buffer/src/buffer/reverse_wrap_tests.rs`);
  - `a_variation_selector_right_of_the_right_margin_widens_the_cell_in_one_write_or_two`
    (`unicode_cells_split_chunks.rs`).

**Likely approach.**

- A pending-wrap state on the cursor, as a named enum (not a `bool`, per
  `freminal-state-representation`), set by a write that fills the line and cleared by every
  cursor movement, as xterm's `do_wrap` flag is.
- With the state, `wrap_bounds_at` uses `x > right` for a cursor that is not pending wrap.
- For case 2, either a per-row record of the column a wrapped row ended at, or the pending-wrap
  state carried to the continuation row's first write.
- It touches every cursor and wrap path (CUP and friends, DECSC/DECRC, reverse wrap, DECAWM,
  REP, resize and reflow, the alternate screen), so it is a cursor-model change, not text
  sizing.

**Also (from v0.13.3, entry 195.C9, scheduled here 2026-12-20).** With a wrap pending at
the right margin, xterm's ICH and DCH act on the last column and clear the pending wrap;
freminal's do nothing, because the cursor is recorded one column past the margin (Task 195's
outside-margin guard deliberately treats a pending-wrap cursor as on the last column for IL and
DL, but the row shift for ICH and DCH still starts at `x == right + 1` and returns). With the
explicit state, ICH and DCH act on the last column and clear the pending wrap; tests at the
screen edge and at a DECLRMM right margin. ECH with DECLRMM and a pending wrap likewise erases
from `right + 1` where xterm erases from the last column written.

**Also (from v0.13.2, entries 175.C10–175.C14, moved here 2026-12-21).** Five xterm differences
found in the v0.13.2 reverse-wraparound review, all pre-existing and all in the cursor and wrap
paths this task changes. 175.C10–C12 need a ruling at activation; C13 and C14 are the
explicit-state change itself.

- **175.C10 — printing right of the DECSLRM right margin wraps at once.**
  `Buffer::insert_clusters` (`freminal-buffer/src/buffer/mod.rs`) wraps when `col >= wrap_col`,
  with `wrap_col` the right margin + 1 under DECLRMM. xterm's `dotext` (`charproc.c`) uses the
  line's last column as the limit when the cursor is right of the right margin, so text prints in
  place up to the screen edge and wraps only there. Ruling at activation (this is case 1 above,
  seen from the print path).
- **175.C11 — HT goes past the right margin under DECLRMM.** `Buffer::advance_to_next_tab_stop`
  (`freminal-buffer/src/buffer/tabs.rs`) clamps to the last screen column. xterm's
  `TabToNextStop` (`tabs.c`) limits to the right margin whenever left/right mode is on, moves a
  cursor right of the margin back to it, and leaves the wrap flag alone. HT and CHT can land right
  of the margin today. Ruling at activation.
- **175.C12 — CUF from a real pending wrap at a margin leaves the margins.**
  `Buffer::move_cursor_relative` (`cursor.rs`) sees a pending cursor at right margin + 1 as
  outside the margins and applies the full-width clamp. xterm's `CursorForward` (`cursor.c`) has
  the pending cursor on the margin column, inside the margins, so CUF clamps at the margin.
  Ruling at activation.
- **175.C13 — a vertical move from a real pending wrap keeps it pending.** VPA, CUU/CUD
  (`move_cursor_relative` with `dx == 0`) and LF/IND/RI where a margin keeps the column do not
  clear the pending wrap. xterm's `CursorUp`, `CursorDown` and `CursorSet` reset the wrap flag,
  leaving the cursor on the margin's last column, so the next print overwrites it rather than
  wrapping. The pinning test changes with the fix; the explicit state covers it.
- **175.C14 — an addressed cursor on the wrap column reads as a pending wrap.**
  `Buffer::pending_wrap_column` (`cursor.rs`) infers a pending wrap from the column alone. With
  DECLRMM margins (2,5), CUP to column 6 then CUB 1 lands on column 4 where xterm lands on 5,
  and DECSC there saves a pending wrap. **Failed attempt (2026-12-13, not merged):** a "placed
  cursor" mark recorded by every non-printing mover and checked where a pending wrap is consumed
  (about 40 tests). Its benchmark gate (quiet desktop, three interleaved passes) put
  `bench_move_cursor_relative/alternating_dx_dy_80x24` at +25.1% / +25.2% / +25.3%
  (28.9 → 36.2 µs) from the per-move check and store, every other row within ±3%; over the 5%
  gate, so it was dropped rather than optimised around. **Candidate design:** the explicit
  pending-wrap state above, set only by a print that leaves the cursor on the wrap column and
  cleared by every mover, which makes each mover a single store and removes the inference; it
  also covers 175.C13. Possible exception: xterm's HT leaves the wrap flag alone (175.C11
  above), so whether HT clears the state is decided with the 175.C11 ruling at activation. Re-run
  that benchmark row as this task's gate.

**Open questions (decide at activation).**

- Rulings on 175.C10, 175.C11 and 175.C12 above.
- Whether saved-cursor state (DECSC) carries the pending wrap, as xterm's does.
- Whether the reverse-wrap modes (`?45`, `?1045`) need changes once the state is explicit.
- Benchmarks: the text insert path and the cursor ops rows (`freminal-bench-table`).

### Task 194 — activation findings (2026-12-22, against `b796084d`)

The stub's premises hold against the code. What the recon adds:

- **Three encodings, not two.** `Buffer::pending_wrap_column` (`buffer/cursor.rs`) infers a
  pending wrap from `x >= width`, or from `x` equal to the row's wrap column (`right + 1`
  under DECLRMM, halved on a DECDWL/DECDHL row). A cursor at `x > right + 1` under DECLRMM is
  a third state, "no right margin until the text wraps" (`wrap_bounds_at`,
  `wrap_starts_outside_margins`). The column `right + 1` is shared by a pending wrap and by a
  cursor addressed there; that is cases 1, 175.C10 and 175.C14.
- **The only explicit form today is the saved cursor.** `SavedCursor { cursor, decom, wrap:
  SavedWrapState }` stores the last real column plus `Settled | Pending`. DECRC re-creates the
  pending wrap only while that column is still the line's last one (documented deviation in
  the `restore_cursor` doc; xterm restores the flag unconditionally).
- **Clearing is inconsistent.** LF, IND, RI and CUU/CUD clamp `x >= width` back to
  `width − 1`, which clears a pending wrap at the screen edge but keeps one at a DECLRMM
  `right + 1` (175.C13). Turning DECLRMM off, or `restore_left_right_margins`, leaves
  `x == right + 1` as a plain column. DECSTR clears it through `set_cursor_pos`'s clamp. CUF
  and CUB from `right + 1` compute from `right + 1` (175.C12).
- **CPR and DECXCPR report column `width + 1`** at a pending wrap
  (`terminal_handler/cursor_ops.rs`, `handle_cursor_report`). xterm's cursor never leaves the
  last column, so it reports `width`. No test pins this.
- **The GUI draws the cursor one cell past the grid** at a pending wrap
  (`gui/terminal/frame_dirty.rs`, `vertex.rs`), where the viewport clips it, so it is
  invisible. xterm draws it on the last column. `cursor_block_extent`
  (`gui/renderer/vertex/cursor_block.rs`) documents and relies on `x == width`.
- **Resize loses a live pending wrap** (`resize_and_alt.rs`, `clamp_cursor_after_resize` and
  the reflow clamp). The reflow's `cursor_flat_offset = row_start + x` treats `x == width` as
  the cell after the last one, which on a soft-wrapped row may be the next row's first cell
  (inferred, not run).
- **Case 2** needs `last_wrap_column` to know where a wrapped row's write ended. It assumes the
  right margin; a line that started right of the margin ran to the screen edge. `Row` is under
  its 128-byte test bound (`compact_row.rs`); whether a column fits in its padding is measured
  in 194.6.
- **No snapshot change is needed.** The snapshot carries `CursorPos` only. With the cursor kept
  on the last column (Q194.1), a pending wrap changes nothing drawn, so neither the snapshot nor
  frame damage needs the state.
- **Entries carried in, checked:**
  - **207.C1:** kitty's overwrite path (`nuke_in_line`, `screen.c`) replaces the displaced
    cell's character and clears its multicell flag; the attributes are untouched, as in
    xterm's `ScrnWriteText`. kitty agrees with xterm, so the entry's approach stands with no
    question.
  - **195.C9:** follows from Q194.1. xterm's `InsertChar`, `DeleteChar` and `ClearRight` (ECH,
    EL 0) act at `cur_col`, the last column, and call `ResetWrap` (`util.c`).
  - **213.C6:** xterm's `dotext` (`charproc.c`) halves the right margin on a double-width line
    (`real_rmargin = rmargin / 2`) and runs text to `last_col = LineMaxCol(...)` when the
    cursor is right of it.
  - **213.C7:** a benchmark defect; root-caused in 194.1 before any timed gate uses the ID.
- **Bench and callgrind coverage.** `bench_move_cursor_relative/alternating_dx_dy_80x24` is the
  gate the 2026-12-13 attempt failed (+25%). `bench_cursor_ops`, `softwrap_heavy`,
  `buffer_insert_chunks` and `bench_parse_cursor_back` cover the other movers and the print
  path. The 213 callgrind driver has no mode for cursor movement; 194.2 adds them.

### xterm's wrap flag, per operation (`cursor.c`, `tabs.c`, `util.c`, `charproc.c`)

xterm keeps the cursor on the last column written and a separate `do_wrap` flag. `ResetWrap`
clears it. What the task implements (Q194.2):

- **Clear it:** CUP, HVP, CHA, HPA, HPR, VPA, VPR (`CursorSet`); CUU, CUD (`CursorUp`,
  `CursorDown`); CUF (`CursorForward`); CUB and BS (`CursorBack`); CR (`CarriageReturn`); LF,
  IND, NEL, RI (`xtermIndex`, `RevIndex`); ICH, DCH, IL, DL; ECH and EL 0 (`ClearRight`), ED 0
  (`ClearBelow`), ED 2 (`ClearScreen`); DECALN; RIS.
- **Keep it:** HT and CHT (`TabToNextStop`, which under DECLRMM stops at the right margin, and
  moves a cursor right of it back to it), CBT (`TabToPrevStop`); EL 1 (`ClearLeft`), EL 2
  (`ClearLine`), ED 1 (`ClearAbove`); SU (`xtermScroll`), SD (`RevScroll`); DECSTR (the soft
  `ReallyReset`), which then saves the home position with the live flag.
- **Save and restore it:** DECSC saves it; DECRC restores it unconditionally, after
  positioning.
- **Set it:** a print that reaches the line's last column, with DECAWM on or off. With DECAWM
  off the next print clears it and overwrites the last column.

freminal today, at the screen edge: CUP and friends, CUU/CUD, CUF, CUB, CR, LF/IND/RI, IL/DL,
HT, CHT, CBT, DECSTR clear it (by clamping); ICH, DCH, ECH do nothing; erases and scrolls keep
it. At a DECLRMM `right + 1`: VPA, VPR, CUU, CUD, LF, IND, RI keep it; CUF leaves the margins;
HT passes the right margin (175.C11). DECRC restores only while the column is the line end.

### Rulings (orchestrator, 2026-12-22, under the maintainer's delegation; Task 194)

- **R194.1 (Q194.1):** (a), xterm's model. The cursor stays on the last column with a named
  `WrapState`; the visible cursor on the last column at a pending wrap is accepted (xterm and
  kitty both draw it there).
- **R194.2 (Q194.2):** xterm's set of operations that keep and that clear the state, as listed.
- **R194.3 (Q194.3):** as xterm's `dotext` and `CursorForward`.
- **R194.4 (Q194.4):** DECRC restores the saved state unconditionally, as xterm. kitty differs
  (its DECRC of a pending wrap leaves the cursor on the last column, settled; probe below); xterm
  is explicit here, so xterm stands.
- **R194.5 (Q194.5):** keep the live pending wrap; the saved slot is the home position,
  `Settled`. kitty, checked first as the tie-breaker, does exactly this: a pending wrap, DECSTR,
  then a print wraps; DECSTR then DECRC then a print writes at (0, 0).
- **R194.6 (Q194.6):** follow kitty, whose behaviour is clear: a resize always clears a live
  pending wrap. The cursor goes to the reflowed position of the column after the last cell
  written, clamped to the new last column, so if the line now fills the width the next print
  overwrites its last character. Probed results (10 columns, then a print of `Z`):
  `abcdefghij` widened to 15 gives `abcdefghijZ`; narrowed to 6 gives `abcdef` / `ghijZ`; a
  20-character wrapped line widened to 20 gives `abcdefghijKLMNOPQRSZ`; narrowed to 5 gives
  `… PQRSZ`. The saved cursor keeps its existing resize rule (`settle_saved_cursor`).
- **R194.7 (Q194.7):** (a), the wrap column in `Row`'s padding; stop if `size_of::<Row>()` or
  `size_of::<Cell>()` would grow.
- **R194.9 (maintainer, 2026-12-22), on 194.C5.** The cursor move of xterm's `repaint_line`
  goes into this task: a line made double moves a cursor past its halved end back onto it.
  The DECLRMM half (the controls do nothing under left/right margins) is Task 220.
- **R194.8 (maintainer, 2026-12-22): accepted exception to the +5% gate on
  `bench_move_cursor_relative`.** The CUF clamp of xterm's `CursorForward` (`LineMaxCol`, halved
  on a double-width row; 194.10 item D) needs the cursor row's line width, a row-store lookup of
  about 13 instructions per forward move. Measured without a shortcut: timed 29.87 → 32.68 µs
  (+9.41%, five interleaved rounds), callgrind `moves` +5.50% against `base-a7f8`; without the
  halving `moves` was 0.5% below the 213 tip, so the lookup is the whole cost. Ruling: accept it,
  and skip the lookup when the target column is at or below the halved last column (exact: the
  clamp cannot change such a target). The benchmark is not changed; its moves land on column 41
  of 80, past the half, so it still pays. With the shortcut: timed 29.88 → 31.85 µs (+6.58%),
  callgrind `moves` +6.88% (one more compare on its path). Stop again if the timed figure passes
  +9.4% or anything else passes +5%.
  Final, after 194.10–194.12 and the 213 merge (`f2571127`, five interleaved rounds each
  closing at CPU PSI `avg10` below 2): 29.59 → 31.36 µs (+5.97%); within the ruling.

**How kitty was established.** kitty 0.51.1 was run headless: `kitty +runpy` building
`kitty.fast_data_types.Screen` (4 lines, 10 columns) and feeding bytes through its own parser
(`test_create_write_buffer`, `test_commit_write_buffer`, `test_parse_written_data`), then
`Screen.resize`. Only behaviour was observed; no kitty source was read.

### Questions for the maintainer (Task 194)

- **Q194.1 — Representation.** (a) xterm's model: the cursor column never passes the line's
  last column; a separate named state (`WrapState::{Settled, Pending}`, one enum shared with
  the saved cursor) says a wrap is pending. (b) Keep `x` one past the end and add the state only
  to tell `right + 1` apart. **Recommend (a).** It removes the inference and the third
  encoding, fixes CPR (`width + 1`) and the invisible cursor for free (xterm draws it on the
  last column), and makes every mover one store. (b) keeps two sources of truth that can
  disagree and leaves CPR and the cursor to fix separately. Settled by xterm; not a maintainer
  choice unless the visible cursor position is one.
- **Q194.2 — Which operations clear the state.** Follow xterm's list above exactly, including
  that HT, CHT, CBT, EL 1, EL 2, ED 1, SU and SD keep it, and that HT and CHT stop at the right
  margin under DECLRMM (175.C11). **Recommend: the list as written.** Settled by xterm's source;
  kitty has no margins and no separate flag.
- **Q194.3 — 175.C10 and 175.C12.** With (a), a cursor addressed to `right + 1` is right of the
  margin, so text runs to the screen edge (`dotext`: `right = cur_col > rmargin ? last_col :
  rmargin`), and CUF from a pending wrap at the margin starts on the margin column and clamps
  there (`CursorForward`). **Recommend: as xterm**; the three pinning tests are reversed.
- **Q194.4 — DECRC.** xterm restores the saved flag unconditionally (`CursorRestoreFlags`: "after
  CursorSet/ResetWrap"), even when the margins changed so the column is no longer the last.
  **Recommend: as xterm**, dropping freminal's documented deviation.
- **Q194.5 — DECSTR.** xterm keeps the live flag, and the saved slot gets the home position with
  the live flag (`CursorSave` then `sc.row = sc.col = 0`), so DECRC after DECSTR from a pending
  wrap would make the next print wrap from home. **Recommend:** keep the live flag (xterm), and
  save the home slot as `Settled`, recording the difference in the DECSTR entry: a pending wrap
  at column 0 is an artefact of xterm's ordering, and DEC STD 070 resets the saved cursor to
  home with no mention of the flag. Orchestrator's call.
- **Q194.6 — Resize and reflow. MAINTAINER.** xterm does not reflow; it clamps the cursor and
  keeps the flag. freminal reflows and clears a live pending wrap today. Options: (a) keep the
  state only while the cursor's cell is still the last column of its line after the resize,
  otherwise clear it (the rule `settle_saved_cursor` already applies to the saved cursor);
  (b) always clear (today's behaviour); (c) always keep, as xterm. **Recommend (a):** it keeps
  the live and saved cursors under one rule, and after a widening reflow the next print
  continues on the same line instead of wrapping early. (c) would wrap from mid-line after a
  widen.
- **Q194.7 — Case 2, the end of a wrapped row.** The kitty text-sizing spec has no margins, so
  this is freminal's rule (Task 104). (a) Record on a row the column its write wrapped at, kept
  in `Row`'s padding; (b) derive it from content (unreliable: cells right of the margin may hold
  older text); (c) document the limitation. **Recommend (a)** if `size_of::<Row>()` does not
  grow; if it would, (c), and 194.6 stops for a ruling. The stub already commits to a fix.

### Execution model (Task 194)

One implementer session per subtask in plan order; each commit leaves the suite green.
194.3 adds the state with no behaviour change so the inventory of writers and movers is
reviewed on its own; 194.4 switches the representation in one commit, because tests in three
crates assert `x == width`. Callgrind against the orchestrator's base (`base-a7f8` until 213
merges, then a fresh `main`): above +2% explain, above +5% stop. Timed runs with
`taskset -c 10`, `setarch -R`, CPU PSI `avg10` below 2, interleaved base/HEAD rounds.

### Subtasks (Task 194)

#### 194.1 — `bench_lf_heavy` is bimodal (213.C7)

**Done (2026-12-22).** Cause: glibc gives the freed heap top back to the OS. Each iteration
grows about 25 MB of rows and drops them inside the timed routine; whether glibc trims them
depends on its dynamic trim threshold (raised to twice the largest freed mmapped block, capped
at 32 MiB), so on what ran earlier in the process. When it trims, the next iteration faults
every page back (about 6.3 k faults per iteration): the 3.4 ms mode. Proof: with
`GLIBC_TUNABLES=glibc.malloc.trim_threshold=1073741824` every run was 0.84 ms (0.84 M faults
per run), without it 3.4 ms (7.6 M). Not a code cost: the benchmark's allocator state. Fix
(benchmark only): `settle_heap_trim_threshold()` frees one 31 MiB block once per process
before `bench_lf_heavy` and `bench_lf_heavy_bce`, the state a long-running process reaches.
After: six solo runs 769–798 µs, three runs with the BCE twin 776–797 µs and 818–862 µs, all at
125–145 k faults per run, PSI below 2. 213.C7 fixed.

- **Scope:** `freminal-buffer/benches/buffer_row_bench.rs` (`bench_lf_heavy`), and the code it
  exercises only if the cause is there.
- **What:** find why a run lands at about 0.82 ms or about 3.4 ms on unchanged code while
  `bench_lf_heavy_bce` is stable. Measure first (`perf stat` page faults, THP state, allocator
  growth of the row store across `iter_batched` setups; compare with the BCE twin). Fix the
  cause: a benchmark setup defect is fixed in the benchmark; a real cost difference in the code
  (for example a growth path the default-colour rows take) is a code fix or a cleanup entry.
- **Tests:** none new unless the cause is in code (then a test of the fixed behaviour).
- **Verification:** ten alternating runs land in one mode, on base and HEAD; the finding and
  numbers go in the Done note.
- **Stop:** the cause is in code outside `freminal-buffer`, or needs a design change.

#### 194.2 — Callgrind modes for cursor movement and pending wraps (driver only)

**Done (2026-12-22).** Driver `/tmp/opencode/irdrv194` (copied from 213's), three sides:
`base-a7f8` (the gate of record), the 213 tip (the worktree's binary at `6c6fb9f6`, whose
library code equals `b796084d`; used to attribute each subtask) and the worktree. New modes:
`moves` (100,000 alternating relative moves on `Buffer`), `cup_print`, `pend_moves` (a row filled
to the edge, then one of 24 movers, then a print), `tabs`, `bs_rev`, `cup_rm1` (DECLRMM 4–50, CUP
to column 51, print), `attach_wrap` (VS16 after CR on a margin-wrapped row). Base Ir: `moves`
10.90 M (equal on all three sides), `cup_print` 110.66 M, `pend_moves` 34.63 M, `tabs` 153.79 M,
`bs_rev` 181.27 M, `cup_rm1` 167.48 M (344.93 M at the 213 tip: its bottom-row wraps take the
column-confined scroll, B.40), `attach_wrap` 126.36 M (132.21 M at the 213 tip). The text and
line modes equal 213's final numbers.

- **Scope:** the out-of-tree driver (`/tmp/opencode/irdrv213`, copied to a 194 driver).
- **What:** modes `moves` (the `alternating_dx_dy` pattern), `cup_print` (CUP then text, 80×24),
  `pend_moves` (fill a row, then each mover of the list, then print), `tabs`, `bs_rev`
  (BS from pending with `?45`), `cup_rm1` (DECLRMM, CUP to `right + 1`, print), `attach_wrap`
  (VS16 at the start of a wrapped row). Record base Ir for them and for the text and line modes
  already there.
- **Verification:** base and the unchanged worktree agree exactly.

#### 194.3 — The state, set and cleared, with no behaviour change

**Done (2026-12-22).** `SavedWrapState` became `WrapState { Settled, Pending }` (`cursor.rs`,
public, one enum for the live and saved cursor) and `Buffer` gained a `wrap_state` field with a
`wrap_state()` accessor. Writers set it through `leave_cursor_after_write` /
`pend_wrap_after_write` (Pending exactly when the column is the line's wrap column); placing
movers settle it; movers that keep the column (VPA, CUU/CUD, the exits of LF/IND/RI/NEL, SU, SD,
the alternate-screen switch, the resize clamp, DECLRMM off, margin restore, a row's width
change) keep a pending wrap only while the column still reads as one. A cursor addressed to
`right + 1` is `Settled`. No existing test changed (one import renamed). A debug check
(`debug_assert_wrap_state`) runs from `debug_assert_invariants` outside this crate's unit tests,
which place the cursor by writing its fields; the emulator tests and fuzz targets run it, and it
found one missed mover (SU/SD change the row under the cursor), fixed with a test. 20 new tests
(`wrap_state_tests.rs`). Review: accepted; the unit-test carve-out of the check is temporary and
goes with the inference in 194.4. Sizes: `Buffer` 2848, `Row` 128, `Cell` 64, unchanged.
Callgrind against `base-a7f8` (against the 213 tip in brackets): `moves` +4.59% (+4.59%; about
five instructions per move for the keep-or-settle branch, which 194.4 replaces with one store,
xterm clearing the state on every relative move); `tabs` +1.17% (+1.10%); `bs_rev` +0.61%
(+1.13%); `cup_print` +0.76% (+0.61%); `ascii` +0.64% (+0.14%); `lf_full` +0.92% (+0.57%);
`decdwl` +0.69% (+0.61%); `wrap_full` +0.75% (+0.56%); `il` +2.07% (+0.50%, the rest is
213's); every other mode within +0.4% of the 213 tip.

- **Scope:** `freminal-buffer/src/buffer/{cursor,lines,tabs,erase,scroll,attach,mod,resize_and_alt,lifecycle,images}.rs`,
  `multicell/mod.rs`; tests there.
- **What:** add `WrapState::{Settled, Pending}` (rename and reuse `SavedWrapState`; one enum)
  as a `Buffer` field next to `cursor`, per screen like the cursor. Every writer that leaves the
  cursor on the wrap column sets `Pending`; every mover sets the value the list gives. Nothing
  reads it yet except a debug consistency check: `Pending` iff `pending_wrap_column()` says so,
  for the cases where the old inference is right (it is wrong at `right + 1` after a CUP, which
  the check excludes).
- **Tests:** for each operation in the list, the state after the operation from a pending wrap at the
  screen edge and at a right margin (list-driven, both screens).
- **Verification:** suite green with no test changed; callgrind `moves`, `cup_print`, `ascii`
  within the gate (this is the per-move store the 2026-12-13 attempt paid for twice).
- **Stop:** a mover the list does not cover (add it to the list first, with xterm's source).

#### 194.4 — Switch the representation (Q194.1 (a); 175.C10, C12–C14, 195.C9, case 1)

**Done (2026-12-22).** The cursor column never passes the line's last column: a print that
fills the line leaves `x` on the last column written with `WrapState::Pending`
(`leave_cursor_after_write`), and `pending_wrap_column` is gone. A pending print wraps first
(DECAWM on) or overwrites the last column (DECAWM off). `wrap_bounds_at` treats `x > right` as
right of the margin (175.C10, case 1). `previous_cell_for_attach` takes the cell at `x` when
pending. Every relative and absolute move, CR, LF/IND/NEL/RI, BS, IL/DL, DECALN and the image
paths settle (175.C12, C13); a cursor addressed to `right + 1` is an ordinary column (175.C14).
ICH, DCH and ECH act on the last column and settle (195.C9). DECSC saves the state; DECRC
restores it unconditionally (R194.4). A live resize settles, with the cursor on the reflowed
column after the last cell, clamped (R194.6; the four kitty cases are tests). CPR reports column
`width` at a pending wrap. Interim until 194.5: HT, CHT and CBT start from the column after a
pending cursor and settle, as before; EL/ED/SU/SD leave the state alone. EL and ED at a pending
wrap now act on the last column (the cursor is on it, as in xterm). The three pinning tests are
reversed and renamed; every `x == width` assertion became (last column, pending); no vttest
golden changed. Debug check: `x < width`, and pending ⇒ `x < width` (DECRC can restore a pending
wrap on an inner column, as xterm does); the unit-test carve-out is gone. Sizes unchanged
(`Buffer` 2848, `Row` 128, `Cell` 64). Callgrind against `base-a7f8` (213 tip in brackets):
`moves` +0.92% (+0.92%, one store per move), `cup_print` −0.12%, `pend_moves` −0.82%, `bs_rev`
−1.40%, text modes −0.12% to +0.08%, line and erase modes within ±0.2% of the 213 tip;
`cup_rm1` −4.93% (−53.8%: text addressed right of the margin now prints there instead of
wrapping into a confined scroll). Timed (five alternating rounds, PSI below 2, base `base-a7f8`
with this branch's benchmark file): `bench_move_cursor_relative/alternating_dx_dy_80x24` +1.8%
(29.89 → 30.42 µs; the gate the 2026-12-13 attempt failed at +25%), `bench_cursor_ops` +1.5%,
`bench_lf_heavy` +1.6%, `softwrap_heavy` +1.3%, `bench_parse_cursor_back` −0.8% / −0.4%,
`buffer_insert_chunks` −8.8% to +1.6%.

- **Scope:** the 194.3 files; `freminal-terminal-emulator/src/terminal_handler/{cursor_ops,reset}.rs`;
  `freminal/src/gui/renderer/vertex/cursor_block.rs` (doc and test only); tests in all three
  crates, including the pinning tests the stub names.
- **What:** the cursor column stays on the last column; consumers read `WrapState`: the
  pre-wrap test in `insert_clusters`, `overwrite_last_columns`, `widen_attached`,
  `narrow_attached_cell`, `attach_to_block`, `previous_cell_for_attach` (the cell at `x` when
  pending), `draw_block`/`fit_block_top`/`resume_past_block`, `cursor_back` (reverse wrap
  consumes the pending state as xterm's `CursorBack` does), ICH/DCH/ECH (act on the last
  column, then clear), `cursor_margin_column`, `wrap_bounds_at` (`x > right` is right of the
  margin), DECSC/DECRC (Q194.4), resize (Q194.6). `pending_wrap_column` is deleted. CPR follows.
  The `lifecycle.rs` invariant tightens to `x < width`.
- **Tests:** reverse `text_written_in_the_column_after_the_right_margin_…`,
  `a_block_written_in_the_column_after_the_right_margin_…`,
  `rep_after_a_text_only_widen_repeats_a_narrow_cell` to xterm's result; CPR at a pending wrap
  reports `width` (and the margin-relative column under DECOM); ICH, DCH, ECH at a pending wrap
  on the screen edge and at a right margin act on the last column and clear it (195.C9); CUB 1
  from a CUP to `right + 1` lands on `right` (175.C14); CUF from a pending wrap at the margin
  stays on it (175.C12); a vertical move from a pending wrap then a print overwrites the last
  column (175.C13). Every `x == width` assertion becomes column plus state, not deleted.
- **Verification:** suite; vttest goldens unchanged (or each change explained against xterm);
  callgrind all text, line and 194.2 modes; timed `bench_move_cursor_relative`,
  `bench_cursor_ops`, `softwrap_heavy`, `buffer_insert_chunks`, `bench_lf_heavy`,
  `bench_parse_cursor_back`.
- **Stop:** a golden changes in a way xterm's source does not explain; the gate trips.

#### 194.5 — The xterm differences in the list (Q194.2, Q194.5; 175.C11, 213.C6)

**Done (2026-12-22).** HT and CHT (`TabToNextStop`, `TabNext`, `CASE_CHT`): the next stop is
searched after the cursor's own column, the limit is the DECLRMM right margin always (a cursor
right of it moves back) or the line's last column (halved on a DECDWL/DECDHL row), and the wrap
state is untouched; CHT repeats only while the cursor moves (175.C11). CBT (`TabToPrevStop`):
searched before the cursor's column, clamped to the left margin under DECOM with DECLRMM
(`ScrnLeftMargin`), state untouched. Erases: ECH, EL 0, ED 0, ED 2 settle; EL 1, EL 2, ED 1 and
ED 3 keep the state, except that ED 1 at the bottom-right corner settles because
`do_erase_display` turns it into `ClearScreen`. ED 22 (kitty's, no xterm counterpart) settles
like ED 2. DECSED/DECSEL have no handler in freminal. DECSTR keeps the live position and wrap
state; the saved slot is home, settled (R194.5). 213.C6: `line_bounds` replaces `wrap_bounds_at`
and `row_wrap_bounds` with `dotext`'s formula (`real_rmargin = rmargin / 2`, `last_col =
max_col / 2` on a double-width row, the line ending at `last_col` when the cursor is right of
`real_rmargin`), and the scroll test at the wrap compares the halved column with the unhalved
margins (`xtermIndex`); a 3-column DECDWL row now holds 2 cells, as `LineMaxCol` gives. Review
found that a wrap onto a line with no room (`width_available <= 0`, a DECDWL row whose halved
edge is left of the left margin) left the cursor pending; xterm takes the wrap, drops the text
and leaves the cursor on the landing row's left margin, settled; fixed for text and blocks,
three tests that fail first. Each new behaviour test fails on the old code; guards noted in the
tests. No vttest golden changed. Callgrind against `base-a7f8` (213 tip in brackets): `tabs`
+1.25% (+1.18%, the limit and margin tests `TabToNextStop` adds), `wrap_full` +0.69% (+0.50%),
`lf_full` +0.47% (+0.12%), `moves` +0.92%, text modes within +0.30%, erase modes within +0.15%,
`decdwl` +0.01%.

- **Scope:** `tabs.rs`, `erase.rs`, `scroll.rs`, `reset.rs`, the DECDWL wrap column in
  `attach.rs`/`mod.rs`; tests.
- **What:** HT and CHT stop at the right margin under DECLRMM and keep the state; CBT keeps it;
  EL 1, EL 2, ED 1, SU, SD keep it, ECH, EL 0, ED 0, ED 2 clear it; DECSTR per Q194.5; on a
  double-width row the margin test uses the halved right margin and a cursor right of it runs to
  the halved line end (213.C6).
- **Tests:** each operation, from a pending wrap, then a print: wraps or overwrites as xterm; the
  213.C6 DECDWL bottom-row case.
- **Verification:** suite; callgrind `tabs`, `decdwl`, `pend_moves`.

#### 194.6 — The end of a wrapped row (case 2, Q194.7)

**Done (2026-12-22).** `Row` records where its write wrapped: `wrap_column:
Option<NonZeroU16>` (the column plus one; a column that does not fit in `u16` is unknown and
falls back), in two bytes of existing padding (`Row` 128, `Cell` 64, `CompactRow` 88, unchanged;
an `Option<u16>` made `Row` 136 and was dropped). A column, not a `Margin`/`LineEnd` flag,
because the margins can change after the write (pinned by a test). `advance_row_for_wrap` sets
it on the row the line wrapped off; reflow sets the new width's last column on each row it
wraps; `Row::clear`, `clear_with_tag` and `set_slot_join` (on the row above a slot whose join
changes) drop it; compaction keeps it (it is outside `RowStorage`). `last_wrap_column` reads it
first and falls back to the margins. Tests: the one-write against two-write form for a
combining mark, SARA AM and VS16 at the left margin of a row whose line started right of the
margin (12 columns, margins 3–8, cursor on column 10), each failing without the record; record
tests for a margin wrap, a margin change, ED 2, IL, DL and a reflow. Callgrind against the 213
tip: `wrap_full` +0.75% (one store per wrap), `wrap_region` +0.59%, `reflow` +0.04%, `compress`
0.00%, text modes within ±0.05%; `attach_wrap` −9.5% (behaviour change: the mark now lands on
the cell the line ended on).

- **Scope:** `row.rs`, `buffer/attach.rs`, the writers that wrap (`advance_row_for_wrap`),
  reflow if the record must survive it; tests.
- **What:** per Q194.7. A one-write against two-write test for VS16 and SARA AM arriving at the
  start of a row whose line started right of the margin.
- **Verification:** `size_of::<Row>()` unchanged (stop otherwise); callgrind `attach_wrap`,
  `wrap_full`, `ascii`.

#### 194.7 — Displaced glyph halves keep their attributes (207.C1)

**Done (2026-12-22).** `Row::cleanup_wide_overwrite_in` blanks a displaced half with
`Cell::blank_with_tag` of that cell's own tag (xterm `ScrnWriteText`; kitty's overwrite keeps the
attributes), so narrow writes, wide writes over either half, block writes and the paired wide
write all keep it. Audit of other blanking sites: the shrink trim, `narrow_wide_head` and
`blank_block_around` already keep the cell's tag; ECH and the ICH/DCH straddler blanks use the
erase tag under R207.1 (xterm's `ClearInLine` / `ScrnInsertChar` / `ScrnDeleteChar` path),
unchanged; the cell a widening mark vacates when its cell wraps (`attach.rs`) takes the default
tag, which kitty does too (run headless: red background, `❤` on the last column, then VS16: the
vacated cell has the default background), unchanged. Four tests, each failing before; one
existing test converted (`append_then_gap_then_wide_then_overwrite_writes_the_exact_cells`).
Callgrind against the 213 tip: `cjk_over` +0.73% (the tag clone), `ascii`, `cjk`, `emoji`,
`combining` within ±0.05%.

- **Scope:** `Row::cleanup_wide_overwrite_in` (`row.rs`); tests.
- **What:** the displaced half becomes a narrow space and keeps its own tag (xterm
  `ScrnWriteText`, kitty `nuke_in_line`).
- **Tests:** on a coloured row, narrow and wide writes over either half; each fails first.
- **Verification:** callgrind `ascii`, `cjk`, `cjk_over`, `emoji`, `combining`.

#### 194.8 — Reference entries, changelog, fuzzing

**Done (2026-12-22).** 50 entries under `docs/vt/sequences/` state whether the operation clears
or keeps a pending wrap, with the xterm function in `internal_notes` and the deliberate kitty
choices (DECSTR's saved slot, resize, the wider-than-line glyph; DECRC follows xterm, kitty
differs); `csi-decslrm` lost its old-encoding sentence ("the column just after the right margin
is where a pending wrap waits"); CPR entries say the last column. Fragment
`changelog.d/pending-wrap-xterm.toml` (fixed, terminal). Fuzz decision: `terminal_state` reaches
every changed path through the parser, and the buffer's `x < width` check is compiled into the
fuzz build; nine seeds in `fuzz/seeds/terminal_state/` (a pending wrap then every mover, tabs,
erases and edits, scrolls, save and reset, at the screen edge and at a DECLRMM margin; tabs from
each side of the margins; CUP after the right margin; a DECDWL row with margins; marks after a
line run to the edge; a resize landing on a pending wrap). `multicell_ops` lacked the tab and
reverse-wrap operations this task changed: 194.C2. `vt check`, `changelog check`,
`lint-markdown`, `site-data` and `fuzz-replay` pass.

- **Scope:** `docs/vt/sequences/` entries for CUP, CHA, HPA, VPA, CUU, CUD, CUF, CUB, BS, HT,
  CHT, CBT, LF, IND, NEL, RI, ICH, DCH, ECH, EL, ED, SU, SD, DECSC, DECRC, DECSTR, CPR, DECAWM,
  `?45`, `?1045`; a `changelog.d/` fragment; the fuzz decision.
- **What:** each entry states whether the operation clears a pending wrap. The fuzz decision:
  the parser and `multicell_ops` targets reach every changed path; add the `x < width` and
  state consistency check to the oracle if the targets' checks do not already call it; seeds
  for a pending wrap followed by each mover.
- **Verification:** `vt check`, `changelog check`, `lint-markdown`; 300 s `multicell_ops`;
  `fuzz-replay`.

#### 194.9 — Reviews and full gates

Spec-conformance review against xterm's sources and the list; adversarial review; every
finding fixed or a numbered cleanup entry; the activation brief's full gates.

**Done (2026-12-22).** Spec-conformance and adversarial reviews (findings fixed in 194.10;
spec R6 ruled in 175.C8; 194.C4 ruled no change), a re-review of 194.10 and the 213 merge
(N1, N2 and the `check-docs` failure fixed in 194.11; the DECDWL cursor difference found while
checking N1 is 194.C5, fixed in 194.12 and Task 220). Gates on `f2571127`: `cargo xtask test`
(17944 passed), clippy, fmt, machete, `cargo deny check`, `check-windows`, `check-macos`,
`check-docs`, `lint-markdown`, `changelog check`, `vt check`, `site-data`,
`nix build .#freminal`, `fuzz-replay`; 300 s fuzz runs clean (`multicell_ops` 144,461 runs,
`terminal_state` 53,882). Timed against `base-a7f8`, five interleaved rounds under
`taskset -c 10` and `setarch -R`, each closing at CPU PSI `avg10` below 2:
`move_cursor_relative` +5.97% (R194.8), `cup_then_data` +4.26%, `insert_chunks_1000` +2.60%,
`wrap_long_line_to_width_10` +3.25%, `insert_chunks_1000_mixed` +1.20%,
`insert_chunks_1000_cjk` +0.70%, `lf_4100_times` −2.91%, `parse_cursor_back` −0.92% and −0.71%,
combining and emoji within −0.4%.
Attribution of the three above +2% (callgrind, exact copies of each bench as driver modes,
`base-a7f8` against `f2571127`, self cost per function, plus `--branch-sim --cache-sim`):

- `cup_then_data` (+4.26%): Ir +0.75%: `has_no_room_at_cursor` (new in 194.10, about 46 Ir per
  `insert_text`) and `insert_clusters` (+38 Ir per call: `first_insert_column`, the wrap-state
  branch); simulated conditional mispredicts +6.5% and indirect +12.4% (about 43 more per
  iteration, roughly 1% of its time). Together about 2%; the rest is not attributable from
  instruction, branch or cache counts.
- `wrap_long_line_to_width_10` (+3.25%): Ir +0.43%: `set_size` (+4.5k Ir per call:
  `move_cursor_past_pending_wrap` and the wrap-column clear in the clip), `reflow_rows` (the
  per-row wrap-column record, 194.6), `take_wrap`; I1 misses +941 over 20 iterations,
  negligible. Most of the timed change is not attributable from those counts.
- `insert_chunks_1000` (+2.60%): Ir +0.91%: `take_wrap` and `advance_row_for_wrap` (the
  `WrappedOff` row and the wrap-column record at each wrap, 194.6 and 194.10; 213.8 also touched
  this path), `insert_clusters` (`first_insert_column`); branch and cache counts flat. About a
  third attributed; the rest is not attributable from those counts.

The pre-merge run measured the same three (+4.79%, n/a, +2.76%), so the residue is stable,
not noise; code layout is a plausible cause but was not verified.

#### 194.10 — Review fixes

**Done (2026-12-22).** From the two 194.9 reviews (spec R1–R13, adversarial R1–R11):
`?1049h` and `?1047l` clear a pending wrap (`ClearScreen` calls `ResetWrap`; `?1049h` saves
first, so `?1049l` restores it), `?47`/`?1047h`/`?47l` keep it; with DECAWM off a pending wrap on
an inner column writes at the cursor (`dotext` without `WrapLine`), for text and blocks; a
settled cursor at or past its line's end has no room and drops the text without wrapping
(`width_available <= 0`); CUF follows `CursorForward` (right margin under DECLRMM unless right
of it, else `LineMaxCol`, halved on a double-width row; R194.8); CR, NEL and LNM's CR go to the
left margin under DECOM with DECLRMM (194.C3); the wrap's source column is the cursor's while a
wrap is pending, for the scroll test and the row record; `advance_row_for_wrap` returns the row
the line wrapped off (`WrappedOff`), so the stay-on-row branches record nothing; a record at or
past the width is ignored and cleared by the clip; an alternate-screen resize settles a pending
wrap after the last cell, as the primary does (kitty, run headless, does the same for a
height-only resize on both screens); iTerm2 `doNotMoveCursor` restores the column and wrap state
exactly. Entries for `?47`/`?1047`/`?1049`, CUF, CUP, CR, DECOM, DECAWM and DECDWL (with the
deliberate per-row difference from `dotext`) and the changelog updated; converted asserts carry
the wrap state again; the dead wrap-state debug assert and stale comments removed. 26 tests in
`pending_wrap_xterm.rs` and `wrap_state_xterm_tests.rs` plus three CUF boundary guards for the
shortcut, each behaviour test failing first; no vttest golden changed. Spec R6 (CUB `n − 2`) was
ruled in 175.C8; spec R13 is 194.C4. Callgrind against the 213 tip: `moves` +6.88% (R194.8),
`tabs` +1.79%, `pend_moves` +1.45%, text and erase modes within +1.3%.

#### 194.11 — Re-review fixes

**Done (2026-12-22).** From the re-review of 194.10 (N1, N2) and the gates (D1).
N1: a write that starts at the cursor's own column (a settled cursor, or a pending wrap with
DECAWM off) at or past the end of its line is dropped, and the pending wrap is cleared; text and
blocks. Source: xterm `dotext` (`charproc.c`): with `do_wrap` set and `WRAPAROUND` off it clears
`do_wrap` without calling `WrapLine`; `right` is `last_col` (`LineMaxCol`, halved on a
double-size line) when `cur_col > real_rmargin`, so `width_available = right + 1 - cur_col` is
at most 0 and the `if (width_available <= 0) break;` leaves the loop (`chars_chomped == 0`,
`do_wrap` false): nothing is written and the cursor does not move. Test stream (independent of
DECDWL's own cursor handling, 194.C5): 10 columns, `ESC[?7l`, `abcdefghij`, `ESC7`, `ESC#6`,
`ESC8` (`CursorRestore` restores column 9, 0-based, and the wrap flag), `Z`: row unchanged,
cursor at column 9, settled. Two tests fail first (text, block); guards for DECAWM on (wraps)
and for the last column of a normal line (overwrites). N2: the read-side filter in
`last_wrap_column` was unreachable (every width change without reflow clips and clears the
record) and is removed. D1: `restore_cursor`'s doc no longer links to a private item
(`check-docs`).

#### 194.12 — Line-size controls move the cursor onto the halved line (R194.9, 194.C5)

**Done (2026-12-22).** `Buffer::set_cursor_line_width`: when a row's size actually changes to
double width or double height and DECLRMM is off, the cursor column becomes
`min(x, width / 2)`. Source: xterm `repaint_line` (`doublechr.c`), called by `xterm_DECDHL`,
`xterm_DECSWL` and `xterm_DECDWL`: only `if (oldChrSet != newChrSet)` and only
`if (!IsLeftRightMode(xw))`; for a double size `width = MaxCols(screen) / 2; if (curcol > width)
curcol = width;`, then `set_cur_col`. The wrap flag is kept: `set_cur_col` is a plain assignment
(`xterm.h`) and `repaint_line`'s callees (`HideCursor`, `ClearCurBackground`, `ScrnUpdate`) do
not touch `do_wrap`. On an even width the column is one past the halved last column, so a
settled write there is dropped (194.11) and a pending wrap wraps. Single width, a repeated size,
the saved cursor and DECLRMM (Task 220) are left alone. Four tests fail first (a settled cursor
past the half, a pending wrap kept at the moved column, both double-height halves, an odd width
landing on the halved last column); four guards (at or left of the half, a repeated size, single
width, DECLRMM). `attach_cells.rs`'s
`a_cell_past_the_end_of_a_double_width_row_takes_the_text_and_keeps_its_width` now places the
cursor on column 9 after the size change, which it relied on before. Entries `esc-decdwl`,
`esc-decdhl-top`, `esc-decdhl-bottom`; one changelog bullet. No vttest golden or seed changed.
Callgrind against the 213 tip: `decdwl` +0.96%, `moves` and text modes unchanged.

### Cleanup entries (Task 194)

Carried in: 175.C10–C14 (194.4, 194.5), 104.C26 (cases 1 and 2: 194.4, 194.6), 195.C9 (194.4),
207.C1 (194.7), 213.C6 (194.5), 213.C7 (194.1). New entries are numbered from 194.C1.

- **194.C1 — a glyph wider than the line, arriving on a pending wrap.**
  - **Surface:** 194.5 review. `Buffer::insert_clusters` discards a double-width glyph that no
    line can hold without moving the cursor or wrapping, the rule
    `freminal-buffer/tests/wide_glyph_wider_than_line.rs` records.
  - **Impact:** from a pending wrap, xterm's `dotext` takes the wrap (`WrapLine`) before it gives
    up on the glyph ("give up - it is too big"), so the cursor ends on the next line; kitty keeps
    the cursor where it is (run headless: one column, `a`, then `中`: the cursor stays at
    (1, 0) and the next `b` wraps). freminal does what kitty does.
  - **Scope of fix:** none: the recorded rule follows kitty, which breaks ties where the two
    disagree and the case concerns kitty's own width model; xterm agrees from a settled cursor.
  - **Approach:** the comment in that test file claimed xterm agreed outright; it now states the
    pending-wrap difference.
  - **Verification:** the existing tests in that file.
  - **Status:** fixed in 194.5 (comment corrected); no behaviour change.

- **194.C2 — `multicell_ops` does not drive tabs or reverse-wrap backspace.**
  - **Surface:** 194.8's fuzz decision. The `Buffer`-level target with the invariant oracle
    (wide glyphs whole, blocks whole, epochs, compaction) has no HT, CHT, CBT, tab-stop set or
    clear, or BS/CUB with `?45`/`?1045` operations; this task changed all of them.
  - **Impact:** those paths are fuzzed only through `terminal_state`, which checks framing and
    cursor bounds but not the buffer invariants.
  - **Scope of fix:** `fuzz/src/multicell_ops/` (the op enum, its decoder and driver); seeds.
  - **Approach:** add the operations with bounded counts, as the existing ops are.
  - **Verification:** `cargo test --lib` in `fuzz/`, `fuzz-replay`, a 300 s run.
  - **Scheduling:** this task, before 194.9's fuzz runs.
  - **Status:** fixed (2026-12-22). Ten operations (HT, CHT, CBT, tab set, clear at cursor,
    clear all, CUB with `?45` and `?1045` shadowed in the session, DECOM) appended as op tags
    31–40, so tags 0–30 and the committed seeds keep their meaning (a corpus input relying on
    `byte % 31` above 30 now decodes differently: coverage only). Two seeds. The cursor oracle
    is now `x < width` (it allowed one column past the edge, the old encoding). 60 s smoke:
    108,697 runs, cov 10374, no finding.

- **194.C3 — CR under origin mode goes to column 0.**
  - **Surface:** 194.9 spec review (R7). xterm's `CarriageReturn` (`cursor.c`) sends the
    cursor to the left margin when DECOM is set (`if (xw->flags & ORIGIN) col = left`);
    freminal always goes to column 0. Predates this task.
  - **Impact:** with DECLRMM margins and DECOM, text after CR (and NEL, LNM's implied CR)
    starts left of the margin, and CPR reports a column outside the origin region.
  - **Scope of fix:** the buffer's carriage return and every caller of it.
  - **Approach:** use the left margin under DECOM, as `CarriageReturn` does.
  - **Verification:** `\e[?69h\e[3;6s\e[?6h\e[1;1Habcd\rX` puts `X` on column 3 (1-based), a
    test that fails first; NEL and LNM checked.
  - **Status:** fixed in 194.10 (`7883eae5`): CR, NEL and LNM's CR go to the left margin
    under DECOM with DECLRMM.
- **194.C4 — an image placed at a pending wrap gets no columns.**
  - **Surface:** 194.9 spec review (R13). `images.rs` starts a placement at
    `next_write_column()`, so at a pending wrap the image starts one column past the line and
    is cut to nothing. xterm's sixel starts at `cur_col`, the last column. Unchanged by this
    task (the old encoding put the cursor at `width`, with the same result).
  - **Impact:** an inline image (iTerm2, kitty graphics) sent right after a full line is not
    shown where xterm would show its first column.
  - **Scope of fix:** the placement start column in `freminal-buffer/src/buffer/images.rs`;
    kitty's behaviour decides for kitty graphics (headless probe), xterm's for sixel and iTerm2.
  - **Approach:** probe kitty headless (`a=T` after a full line), then start at the cursor's
    column or keep today's start, per the probe.
  - **Verification:** the probe; the existing placement tests.
  - **Status:** ruled no change (2026-12-22). kitty, run headless (10 columns, `abcdefghij`,
    then `a=T` with a two-cell image), places the image with its left edge on column 11
    (1-based), one past the line, as freminal does; from column 10 (1-based) it starts there.
    freminal implements no sixel, the case xterm governs, and iTerm2's own behaviour cannot be
    run here, so freminal keeps kitty's origin for both protocols.
- **194.C5 — DECDWL/DECDHL leave the cursor past the halved line and apply under DECLRMM.**
  - **Surface:** checking 194.11 (N1) against xterm. xterm's `xterm_DECDWL`, `xterm_DECDHL` and
    `xterm_DECSWL` all call `repaint_line` (`doublechr.c`). Switching to a double-size line
    clamps the cursor to `MaxCols / 2` when it is past it, leaving `do_wrap` alone, and the whole
    operation is skipped when DECLRMM is set (`if (!IsLeftRightMode(xw) && ...)`).
    `Buffer::set_cursor_line_width` does neither. Predates this task.
  - **Impact:** after `ESC#6` the cursor can sit on a column past the halved line, where xterm's
    is on column `MaxCols / 2` (0-based); text printed there differs (with DECAWM on xterm wraps
    from that column, freminal from the old one). Under DECLRMM freminal changes the line's
    width where xterm ignores the control; the double-width-with-margins behaviour this task
    ported from `dotext` (213.C6, 194.5) is then reached only by a line made double before
    DECLRMM was set.
  - **Scope of fix:** `set_cursor_line_width` (`freminal-buffer/src/buffer/cursor.rs`) and the
    handler arm for `ESC#3`–`ESC#6`; the `esc-decdwl`/`esc-decdhl-*`/`esc-decswl` entries; tests
    and fuzz seeds that make a line double under DECLRMM.
  - **Approach:** clamp the cursor as `repaint_line` does; make the controls a no-op under
    DECLRMM. The second half changes behaviour existing tests and seeds rely on.
  - **Verification:** a test per half, each failing first; vttest goldens (DECDWL screens) must
    not change, or the change is explained.
  - **Status:** ruled (R194.9, 2026-12-22): the cursor move is fixed in this task (194.12); the
    DECLRMM half is Task 220, Lane A after 193.
- **194.C6 — The v0.13.4 roadmap row in `MASTER_PLAN.md` does not list Task 220.**
  - **Surface:** final review (P1). The Task Summary, the References line and both version plans
    list 220; the Version Roadmap row's task cell still ends at `207–215`.
  - **Impact:** bookkeeping only; the roadmap row under-counts v0.13.4's tasks.
  - **Scope of fix:** that one cell.
  - **Approach:** adding `, 220` overruns the column, so the whole roadmap table would be
    re-padded. Task 218 rewrites the same cell (adding 216–219), so the change is made there.
  - **Verification:** `cargo xtask lint-markdown`; the cell lists 216–220.
  - **Status:** scheduled to the merge of Task 218's branch (orchestrator), which edits the
    same cell.
- **194.C7 — `esc-decswl` says nothing about the cursor or DECLRMM.**
  - **Surface:** final review (P4). The DECDWL and DECDHL entries now say single width leaves
    the cursor alone and that the line-size controls differ from xterm under DECLRMM;
    `docs/vt/sequences/esc/esc-decswl.toml` does not.
  - **Impact:** reference data only; DECSWL's behaviour is unchanged and correct apart from the
    DECLRMM difference.
  - **Scope of fix:** that entry.
  - **Approach:** state that the cursor does not move, and the DECLRMM behaviour once Task 220
    has made it match xterm.
  - **Verification:** `cargo xtask vt check`.
  - **Status:** scheduled to Task 220, whose scope already names `esc-decswl`.

### Cross-lane notes (Task 194)

- **Task 142 (Lane A, next):** unscroll moves no cursor in kitty; it starts from this task's
  cursor model and keeps the state as SU does.
- **Other lanes:** the GUI change is a doc comment and a test in `cursor_block.rs`. `row.rs`
  (194.6, 194.7) is shared with any lane touching row storage; none is active there now.

---

## Task 199 — Wakeable PTY Reader (stub, v0.13.4)

**Goal.** Closing a pane really hangs its terminal up, so nothing that holds the slave open
outlives the pane with a working terminal, and the pane's reader thread always exits. Added on
2026-12-20 (maintainer) from Task 197's review entry 197.C2. Depends on Task 197, whose
teardown it completes.

**The problem (found in Task 197).** Each pane's PTY reader thread
(`run_terminal`, `freminal-terminal-emulator/src/io/pty.rs`) holds its own clone of the master
descriptor and blocks in `read()`. It returns only when the child writes or every slave
descriptor closes. So when the pane closes and the writer thread drops its master, the last
master descriptor is still open and the kernel performs no hangup. Task 197 works around this by
signalling: `SIGHUP` and `SIGCONT` to the foreground process group and the child, `SIGKILL` to
the child after 5 s (`io/pane_teardown.rs`). A process outside the foreground group that
ignores `SIGHUP` (a `nohup` or disowned job, a job under zsh `NO_HUP`) is not reached: it keeps
a working terminal, where a real hangup would give it end of file or `EIO`, and the reader
thread stays parked until it writes. Not a regression: the old newline-and-`VEOF` teardown left
the same thread and process behind.

**Design direction (decide details at activation).**

- Make the reader wakeable: wait with `poll` on the master descriptor and a self-pipe (or an
  equivalent such as an `eventfd`) that the writer thread signals at teardown. On the wake the
  reader drops its clone, so the writer's drop of the master is the last close and the kernel
  hangs the line up.
- Keep the reader event-driven: an idle pane must stay at zero CPU (no timeout loop).
- Decide whether Task 197's explicit signals stay. The foreground-group `SIGHUP` is still needed
  for a leader that blocks `SIGHUP` (`su`); the `SIGKILL` escalation may become unnecessary.
- Windows (ConPTY) is unaffected: closing the pseudoconsole already ends the child.
- On macOS, also close 197.C3 here: wait for the child's exit without reaping it, which nix
  offers there only through kqueue (`EVFILT_PROC`, `NOTE_EXIT`; nix's `event` feature).
- Tests: a `nohup` job holding the slave sees end of file or `EIO` after the pane closes, and
  the reader thread exits.
- Also fix 102.C42 (from v0.13.3): the child-exit Close branch in `gui/pty.rs`
  returns without storing `reader_shutdown`, so a background job still writing makes the
  reader's send fail as `Anomalous` (an `error!` log) instead of draining. Store it before both
  Close-policy returns; test with a child that exits while a background job keeps writing.
- Also fix 197.C3 (from v0.13.3, moved here by the maintainer on 2026-12-20). *Surface:*
  Task 197's 197.C1 fix. *Impact:* nix offers `waitid` with `WNOWAIT` only on Linux, Android
  and FreeBSD, so on macOS the child-watcher still reaps before it takes the teardown lock, and
  a pane closing in that instant can signal a pid that was just freed (unlikely: macOS hands
  out pids in sequence up to 99999, but the guarantee is missing). *Fix:* in
  `wait_for_exit_without_reaping` (`io/pane_teardown.rs`), register `EVFILT_PROC` with
  `NOTE_EXIT` on a kqueue and wait for the event (`ESRCH` on registration means the child is
  already a zombie), then reap under the lock as on Linux; this needs nix's `event` feature in
  `freminal-terminal-emulator/Cargo.toml`. *Verification:*
  `an_exited_child_stays_a_zombie_until_its_reap_is_recorded` enabled on macOS, run by the
  macOS CI job.

---

## Task 200 — SGR Decoration Completion (stub, v0.13.4)

**Goal.** Implement every SGR attribute in 50–65 and 73–75 that `docs/vt/sequences/sgr/` still
lists as a stub: 53/55 overline; 51/52/54 framed, encircled, neither; 60–65 ideogram lines and
stress marking; 73/74/75 superscript, subscript, neither (mintty). Added on 2026-12-20
(maintainer). Depends on Task 104 (fractional-scale rendering) and Task 140 (underline and SGR
parity).

**Sequencing (2026-12-21).** Lane C; starts only after Lane A's Task 194 lands. Tasks 207 and
194 are the ones that change `Cell`, so the `Cell`/`Row` size check below runs against the
settled layout. Lane A's later tasks (142, 143, 193) do not change `Cell` and are not waited for.

**Spec status.**

- ECMA-48 8.3.117 defines 50–65. The semantics are settled; only the drawing geometry is a
  freminal decision.
- 73–75 are mintty extensions, documented only in mintty's Tips wiki. mintty's source is GPLv3:
  clean room, documentation only, no reading of its code.

**Durable decisions (already made).**

- **SGR 50** (disable proportional spacing) stays a no-op: freminal is a monospace terminal and
  SGR 26 is not implemented. No work beyond keeping its entry accurate.
- **No mintty private forms.** `CSI ? 4 m` / `CSI ? 5 m` are not implemented: `CSI ? Ps m` is
  xterm's XTQMODKEYS.
- **Superscript and subscript** reuse Task 104's fractional-scale drawing within a single cell,
  not multicell blocks. Recommended: half size, top- or bottom-aligned, matching kitty's own
  `n=1:d=2:w=1` superscript example. Needs a maintainer ruling at activation.
- **Overline** uses the underline decoration path (`freminal/src/gui/renderer/decorations.rs`).
- **Storage.** `FontDecorationFlags` (`freminal-common/src/buffer_states/fonts.rs`) is a `u8`
  with only bits 6–7 free; the full set needs more. At activation, check whether widening to
  `u16` grows `Cell` or `Row`. Any growth is a stop for the maintainer.
- **State representation.** Each attribute is a named enum carried through the snapshot, never
  a `bool`.
- **Completion steps.** `docs/vt` entries (status and gaps), changelog fragment, an XTGETTCAP and
  terminfo check, and callgrind on the ordinary foreground build.

**Activation plan.**

1. Read-only survey: which terminals implement each code (from their documentation), the
   storage layout and its size impact, and the geometry rulings to put to the maintainer
   (frame, circle, ideogram lines, stress mark, super/subscript size).
2. Decompose, cheapest first: superscript, subscript and overline, then framed, encircled and
   the ideogram attributes.

---

## Task 201 — Program-Status Attention (stub, v0.13.4)

**Goal.** A program that reports itself `blocked` over OSC 7501 (waiting on the user) can reach
a user who is in another tab, window or workspace. Added on 2026-12-20 (maintainer). Depends on
Task 186 (program status, complete) and Task 76's notification routing.

**Sequencing (2026-12-21).** Lane D, after Task 202, and therefore after Task 209 (Lane F) has
landed: the new config keys carry their Settings location and "since" version from the start.

**The problem.** Task 186's ruling R186.1 limited OSC 7501 presentation to a tab badge and
tooltip, with no desktop notifications, so a `blocked` program cannot get the attention of a
user looking elsewhere. The case that prompted this: opencode reports `state=blocked` with
`kind=question` and `kind=permission`, as well as `done` and `working`, and today the only sign
is the tab badge.

**Scope.**

1. **Notification on transition.** When a record becomes `blocked`, and optionally `done` or
   `error`, in a pane the user is not looking at (defined at activation: tab not visible,
   window unfocused, or both), route it through the full `NotificationRouting` (Toast / System
   / Both / SystemWhenUnfocused / Disabled). It is terminal-application-driven, so per
   `freminal-toast-options` it does not use the restricted `FreminalToastRouting`.
   - One config key per state, wired per `freminal-config-options`; defaults ruled at
     activation.
   - Rate-limited, per spec PS26 ("SHOULD rate-limit effects outside the terminal"), which
     R186.1 marked n/a.
   - The notification says which terminal and tab it came from (PS24). `title` and `msg` are
     shown only after the existing `sanitize_for_display`
     (`freminal/src/gui/program_status_badge.rs`).
2. **Window urgency hint.** Optionally ask the window manager for attention (winit
   `request_user_attention`, already reachable through `freminal/src/gui/viewport_effects.rs`):
   a taskbar flash, or the urgent workspace on Hyprland and other Wayland compositors through
   xdg-activation where supported. A config toggle; the hint clears when the user focuses the
   window. Document the behaviour per platform.
3. **An icon per kind of `blocked`.** `question`: question mark (`ChromeIcon::Question`, already
   in `freminal/src/gui/icons.rs`); `permission` and `auth`: icons chosen at activation; no
   kind: the hand (`ChromeIcon::Hand`), as today. Changes `ProgramStatusBadge::icon()` in
   `program_status_badge.rs` (today every `blocked` maps to `Hand`) and any badge-width layout
   in `freminal/src/gui/tab_strip_layout.rs`.

**Durable decisions (already made).**

- OSC 9;4 stays separate; R186.2 is unchanged.
- Nothing reaches the desktop for `working`.
- All program-supplied text is untrusted (`freminal-trust-boundary`).
- No sound, unless ruled otherwise at activation.
- R186.3's acknowledgement model decides when a `done` or `error` notification is stale.

**Docs at activation.** The user docs in `docs/` on program status and notifications,
`config_example.toml`, and the "Program status (OSC 7501)" section of
`KITTY_PROTOCOL_REFERENCE.md`, whose PS24 and PS26 entries change.

---

## Task 202 — Kitty File Transmission Consent (stub, v0.13.4)

**Goal.** Images sent with kitty graphics file transmission (`t=f`, `t=t`, `t=s`) work after a
user's consent instead of failing silently, and a refusal is visible to the user. Added on
2026-12-20 (maintainer). Depends on Tasks 133 (shared consent prompt), 146 (the first `ask`
policy), 148 (the security default) and 187 (`t=s` non-blocking open).

**Sequencing (2026-12-21).** Lane D; starts only after Task 209 (Lane F) has landed, so the
reshaped `allow_kitty_file_transfer` option and the new toast key carry their Settings location
and "since" version from the start.

**The problem (found 2026-12-20 from a maintainer recording).**

- nvim's image plugin sends kitty graphics with `t=f` (a PNG file path, here under
  `/nix/store`), `f=100`, `q=2`.
- freminal refuses `t=f`, `t=t` and `t=s` by default (`[security] allow_kitty_file_transfer =
  false`, Task 148's trust-boundary default), and `q=2` suppresses the failure reply, so the
  plugin never falls back to `t=d` and the images silently do not show.
- WezTerm and Ghostty allow file transmission by default, so the same nvim setup works there.
  Expect this to be a common first-run complaint.

**Scope.**

1. **Tri-state policy.** `allow_kitty_file_transfer` (a `bool`) becomes `allow` / `ask` /
   `deny`, using Task 133's shared consent prompt as Task 146's `[security]
   kitty_clipboard_read` does (that one is `ask` / `off`, default `ask`).
   - Consent scope (per pane, per session or per program; how long a grant lasts) is ruled at
     activation.
   - The old `bool` stays accepted (`true` -> `allow`, `false` -> `deny`). Wired per
     `freminal-config-options`: `ConfigPartial` and `apply_partial`, the Settings UI,
     `config_example.toml`, the home-manager module (which declares the option today) and the
     NixOS module if it carries `[security]` by then (it does not today).
   - The GUI reports the policy to the emulator as a host capability
     (`kitty_file_transmission` in `freminal/src/gui/host_capabilities.rs`, today `Allowed` /
     `Refused`); that type gains the `ask` case or an equivalent.
   - Default ruled at activation; the orchestrator recommends `ask`.
   - The prompt does not reveal file contents, and shows the path as untrusted text
     (`freminal-trust-boundary`: payload-free logs, sanitised display).
   - Under `ask`, a transmission waiting on the prompt never blocks the PTY thread. Design the
     pending state, how many requests may wait at once and what happens past that limit, and
     the behaviour on timeout and on denial.
2. **Visible refusal.** When a file transmission is refused (`deny`, or `ask` denied or timed
   out), show a freminal toast once per pane, even under `q=2`, saying why and naming the
   setting. It is a freminal-derived toast, so per `freminal-toast-options` it uses
   `FreminalToastRouting` with its own category and config key. The reply to the program stays
   exactly what the spec and Task 148 require.
3. **Docs.** User docs in `docs/`: a note on images in editors and viewers that use file
   transmission, and how to allow it. The graphics section of `KITTY_PROTOCOL_REFERENCE.md`,
   `config_example.toml`, and a changelog fragment.

**Durable decisions (already made).**

- `t=d` is unaffected.
- `t=s` stays always refused on OpenBSD.
- The existing path rules (regular files only, sensitive locations refused, uniform failure
  replies) still bound whatever `allow` permits.
- Nothing in this task changes what a program can learn from replies.

---

## Task 203 — Triple-Click Line Selection on Wide Words (stub, v0.13.4)

**Goal.** A triple-click selects the line on a word more than one column wide, as it does on a
single-column word. Scheduled on 2026-12-20 (maintainer). Depends on Task 104, whose pinning
test this replaces.

**The problem.** Found by a Task 104 implementer on 2026-12-20. On a word more than one column
wide, ordinary text or a Task 104 multicell block, the third click only dismisses the word
selection, so line selection cannot be reached there. Pre-existing behaviour, not Task 104's.
The Task 104 branch pins it with
`a_third_click_on_a_block_dismisses_the_word_like_it_does_for_text`
(`freminal/src/gui/terminal/input.rs`). Recorded as v0.13.3 entry 104.C33, which named the
likely cause: the second click's word selection is still active when the third press
lands, and the press handler clears an existing selection before it counts clicks.

**Scope.**

- Find where the click counter (`ViewState::click_count`, `freminal/src/gui/view_state.rs`) or
  the word-to-line transition (the `click_count >= 3` branches in `input.rs`) loses the third
  click for multi-column words.
- Make the triple-click select the line, matching single-column words.
- Change the pinning test to assert the fixed behaviour, and add tests for ordinary wide words,
  CJK, and a multicell block.

**Expected merge conflict.** Task 211 (Lane E) also edits `freminal/src/gui/terminal/input.rs`.
The conflict is in the file, not in the logic; whichever lands second resolves it.

---

## Task 207 — Wide-Glyph Integrity Across Buffer Operations (v0.13.4; activated 2026-12-21)

**Goal.** No buffer operation leaves half of a wide glyph behind: every continuation cell
directly follows its head and every head keeps its continuation, so what is drawn matches the
stored cells (and selection, copy and search match the screen). Added on 2026-12-20
(maintainer) from Task 195's question 195.Q3. Depends on Task 104 (the multicell buffer model
the fixes must respect) and Task 195 (the `multicell_ops` target and its wide-glyph check).

**Evidence (from v0.13.3, entry 195.C6).** Task 195 added a wide-glyph check to the
`multicell_ops` fuzz target (an orphan continuation, or a head without its continuation unless
it is the row's last stored cell). Turned on, 166 of 400 deterministic noise inputs fail:

- `HeadWithoutFiller` after ordinary text writes: 119 (possibly partly a check artefact; settled
  first);
- orphan continuations after attaching marks or selectors to a cell;
- unlimited ICH: a head pushed into the last column keeps no continuation, and ICH on a
  continuation leaves an orphan;
- ECH starting on a continuation (`A中B`, ECH at column 2, leaves an orphan head), or ending
  inside a glyph;
- EL, ED, IL/DL and scrolls leaving orphan continuations;
- ICH or DCH on a continuation backing up to a head that lies left of the left margin.

Task 195 fixed the DECLRMM-limited ICH and DCH (195.C4, with the right-margin straddle rule
R195.4: blank the whole glyph, both halves) and ECH under margins (195.C8); those set the
conventions the rest should follow.

**Order (from the stub).**

1. Settle which shapes are legitimate in a stored row (trimmed trailing continuations,
   pending-wrap at the last column, a wide glyph at the last column with autowrap off) against
   the `Row` model and xterm's behaviour, and correct the check to that rule.
2. Fix each operation class above, with a regression test each and its benchmark gate from
   `freminal-bench-table` (text writes are the hottest path).
3. Switch `multicell_ops`'s wide-glyph check from `WideGlyphRule::Skipped` to `Checked`; the
   400-input noise set and a 300 s run must be clean.

### Task 207 — activation findings (2026-12-21, against `60bc2fd2`)

**Method.** The 400 inputs are `noise(seed * 7919 + 1, 600)` for seeds 0–399, the generator
`deterministic_noise_passes_every_oracle` uses for seeds 0–63. Each runs through
`Session::with_wide_glyph_rule(header, WideGlyphRule::Checked)`. An input counts only when it
also passes with the rule skipped. A run stops at its first failure, so the counts are first
failures: a later class can hide behind an earlier one (the direct probes below cover that).
The scratch harness was not committed.

**Count today: 169 of 400** (Task 195 counted 166; the three extra follow from 195.17's review
fixes, which changed what earlier operations leave). By the operation the check failed after:

| Failure             | After                              | Count |
| ------------------- | ---------------------------------- | ----- |
| `HeadWithoutFiller` | Text (head then a narrow cell)     | 120   |
| `HeadWithoutFiller` | Text (head then another head)      | 2     |
| `HeadWithoutFiller` | Block (head then a narrow cell)    | 28    |
| `HeadWithoutFiller` | Block (head then another head)     | 1     |
| `HeadWithoutFiller` | ScrollUp, ScrollDown, ReverseIndex | 8     |
| `HeadWithoutFiller` | InsertLines, DeleteLines           | 2     |
| `OrphanFiller`      | EraseLine (6), EraseDisplay (1)    | 7     |
| `OrphanFiller`      | InsertLines                        | 1     |

**Root cause 1, 152 of the 169: trimming drops a trailing continuation.**
`trim_trailing_blanks` (`freminal-buffer/src/row.rs`) pops every trailing cell whose text is a
space with a default tag, and a `WideContinuation` is one. Six callers run it: ICH (both
paths), DCH (both), ECH and EL 0. A row ending in `中` is stored as a bare head. The check
allowed that shape ("a head may be the last stored cell"), but nothing else in the buffer
does. The next write to the right finds no cell to clean up and pads the gap with a narrow
blank. In insert mode, `中文` on a fresh row is ICH 2, `中`, ICH 2 (which trims the first
continuation), `文`, and the row stores `W.W~`. The head draws two columns, the blank a third,
and `文` lands one column right of where it is stored. With DECAWM off, the overflow is drawn at
`limit - 2` over the trimmed column, so it misses the old head and stores `xWW~`. The margin
scrolls and IL/DL pad the destination rows to the margin with narrow blanks, which gives the
same shape. Making the trim stop at a continuation (an experiment, reverted) takes the count
from 169 to 17, adds no failure under the other oracles, and breaks one existing test:
`ich_that_leaves_the_glyph_room_keeps_it`, which asserts the trimmed shape.

**The other 17 (with that experiment applied), three classes:**

| Class                                                          | Inputs                               | Count |
| -------------------------------------------------------------- | ------------------------------------ | ----- |
| EL 1 / ED 1 ending on a head leaves its continuation           | 1, 112, 133, 147, 230, 291, 323, 379 | 8     |
| Unlimited ICH on a continuation, or pushing a head to the edge | 49, 127, 186, 264, 300               | 5     |
| DECLRMM line moves split a glyph straddling a margin           | 5, 232, 271, 273                     | 4     |

Seeds 49 (an insert-mode block opening its columns with ICH), 127 (insert-mode text with the
cursor on a continuation) and 264 (insert-mode text on a DECDHL row) are the ICH class
reached through IRM.

**Direct probes** (10×4 buffer, the rule checked, trim experiment applied), for classes a
first failure can hide:

- **ECH** starting on a continuation (`a中b`, ECH 1 at column 2) leaves an orphan head. ECH
  ending inside a glyph is already handled.
- **EL 0 / ED 0** starting on a continuation leaves the head as the last stored cell. That
  passed only through the "may be trimmed" exemption, and it is a real bug: the head still
  draws over the erased column.
- **EL 1 / ED 1** ending on a head leave its continuation.
- **ICH (unlimited)** on a continuation splits the glyph.
- **Text:** a wide cluster whose second column lands on another glyph's head (`ab中`, CUP to
  column 1, `文`) orphans that glyph's continuation (`xW~~`). The write's continuation loop
  cleans up a block under its second column but not a wide head. **This is the text-write hot
  path.**
- **SU, SD, IL, DL** with DECLRMM orphan the inside half of a glyph straddling either margin.
- **Already correct:** DCH (both paths; see Q207.1 for the semantics), attach (VS16 widening
  before a head and at the last column, VS15 narrowing), a narrow write over either half, a
  resize that cuts a glyph on the alternate screen, a width-changing reflow, a DECDWL row, and
  DECAWM-off overflow.

**Stored-row shapes settled.** None of the stub's candidate shapes is legitimate:

- **Trimmed trailing continuation:** not legitimate (Q207.2). It is the source of root cause 1.
- **Pending wrap at the last column:** the cursor is at `x == width` (or `right + 1`), and the
  row holds its last glyph whole. No special shape is stored.
- **Wide glyph at the last column with DECAWM off:** it is drawn at `limit - 2`, whole
  (`insert_text_no_auto_wrap_wide_with_one_column_left_covers_last_two`).
- **Head in the last column:** never legitimate. A cluster that does not fit is left over or
  drawn at `limit - 2`, a non-reflowing resize blanks a glyph it cuts, and a glyph that ICH
  pushes there is blanked (R195.4).

So the check's rule becomes: every continuation directly follows a head and every head is
directly followed by its continuation, with no exception. The "last stored cell" exemption was
the artefact the stub suspected: it hid the EL 0 / ED 0 bug and the trimmed shape that
root cause 1 turns into `W.W~`.

**Not reproduced:** orphan continuations after attaching marks or selectors (the stub's second
class). None remains once the trim keeps continuations, and the attach probes pass. 207.3 keeps
two attach cases as guards.

**Semantics sources read (2026-12-21).** xterm (`ThomasDickey/xterm-snapshots`, master):
`util.c` `DamagedCells`, `ClearRight` (ECH, EL 0, and ED 0 through `ClearBelow`), `ClearLeft`
(EL 1, and ED 1 through `ClearAbove`), `InsertChar` (`RepairInsertChar`), `DeleteChar` and
`scrollInMargins`; `screen.c`, the rectangle-fill straddle repair. kitty (`kovidgoyal/kitty`,
master), `kitty/screen.c` `screen_insert_characters`, `remove_characters`,
`screen_erase_characters` and `screen_erase_in_line`, read only as a tie-breaker (clean room,
`freminal-kitty-protocol-work`). What they say:

- **ECH, EL 0, ED 0:** `ClearRight` widens the erase to whole glyphs at both ends. A cursor on a
  continuation blanks its head too.
- **EL 1, ED 1:** `ClearLeft` blanks the continuation of a head under the cursor.
- **ICH:** with the cursor on a continuation, xterm blanks the glyph from its head through the
  cursor column, then inserts at the cursor column. A glyph the shift cuts at the edge is
  blanked. kitty's `nuke_split_multicell_char_at_left_boundary` does the same.
- **DCH:** xterm blanks the glyph the cursor is inside and any glyph the deleted range ends
  inside, then deletes exactly `n` columns from the cursor column. kitty blanks the incomplete
  characters the shift leaves, with the same result.
- **Margin scrolls:** `scrollInMargins` blanks a glyph straddling the left or right margin
  (both halves) before the cells move, on the rows it reads from.

### Rulings (maintainer, 2026-12-21)

All four questions below were ruled as recommended:

- **R207.1 (Q207.1 = (a)):** ICH and DCH follow xterm and kitty: the cut glyph is blanked and
  exactly `n` columns shift from the cursor column; the eight listed tests are reversed.
- **R207.2 (Q207.2 = (a)):** glyph pairs are always stored whole; the trim never drops a
  continuation and the check has no exemption.
- **R207.3 (Q207.3 = (a)):** a margin-confined line move blanks straddlers on every row it
  touches, with the erase tag.
- **R207.4 (Q207.4 = (a)):** `WideGlyphRule` and its constructors are deleted; the rule is always
  checked.

### Questions for the maintainer (Task 207)

- **Q207.1 — ICH and DCH at a glyph they cut.** Today freminal "backs up" when the cursor is on
  a continuation. ICH inserts before the head and the glyph moves whole. DCH deletes the whole
  glyph, and DCH on a head takes its continuation with it, so DCH `n` can remove `n + 1`
  columns. This is in both the margin-limited path (195.C4) and the unlimited DCH. xterm and
  kitty agree on something else: blank the glyph that is cut, then shift exactly `n` columns at
  the cursor column. On `a中b` (columns 0–3):

  - DCH 1 at column 2: xterm and kitty give `a b`; freminal gives `ab`.
  - DCH 1 at column 1: xterm and kitty give `a b`; freminal gives `ab`.
  - ICH 1 at column 2: xterm and kitty blank `中`, then insert at column 2; freminal inserts
    before `中` and moves it whole.

  The options:

  - *(a)* Follow xterm and kitty in both paths, and in the unlimited ICH, which today splits
    the glyph. This reverses the 195.C4 behaviour and these tests:
    - `row.rs`: `ich_on_a_continuation_inserts_before_the_glyph`,
      `dch_on_a_continuation_deletes_the_whole_glyph`,
      `dch_on_a_head_takes_the_continuation_with_it`,
      `delete_cells_at_on_continuation_backs_up_to_head`,
      `delete_cells_at_on_head_deletes_full_wide_char`;
    - `buffer/lines.rs`: `ich_on_a_continuation_with_margins_keeps_the_glyph_whole`,
      `dch_on_a_wide_head_with_margins_removes_the_whole_glyph`;
    - `buffer/mod.rs`: `dch_wide_head`.

    The `csi-ich` and `csi-dch` notes change too.
  - *(b)* Keep freminal's back-up, and give the unlimited ICH the limited path's back-up so
    the two agree. 207.7 is then withdrawn.

  **Recommendation: (a).** Both reference implementations agree, and an application tracks
  columns: DCH `n` removing `n + 1` columns leaves the rest of its line one column away from
  where it thinks it is. R195.4 (blank a straddler whole) is already this rule at the margins,
  and the left-margin case (`dch_on_a_filler_at_the_left_margin_blanks_the_head_outside_it`)
  already behaves like xterm.
- **Q207.2 — The stored-row invariant.**
  - *(a)* Strict pairs: `trim_trailing_blanks` never pops a `WideContinuation`, and the check
    drops the "head may be the last stored cell" exemption.
  - *(b)* Keep a trimmed continuation legal, and make every path that extends a row past a
    bare head store the continuation again. That is the text write's pad, the blank
    `resize`s in ICH, ECH and `place_multicell_block`, the margin-scroll destination pad, and
    more.

  **Recommendation: (a).** It is one condition in one helper that the text path never calls.
  It removes 152 of the 169 failures, and it makes the invariant checkable without exceptions.
  The cost is one more stored cell on a row that ends in a wide glyph. `Cell` and `Row` do not
  change size.
- **Q207.3 — Margin-confined line moves and a glyph straddling a margin.** xterm's
  `scrollInMargins` blanks the straddler whole, but only on the rows it copies from. A
  destination row that is never a source (the top `n` rows of a scroll up) keeps the outside
  half while its inside half is overwritten, so xterm itself can show a split glyph there.
  - *(a)* Blank every straddler on every row of the region the move writes or reads, before the
    cells move, with the erase tag (as R195.4 does for ICH and DCH).
  - *(b)* Copy xterm exactly: source rows only.

  **Recommendation: (a).** It is the only option that meets the task's goal. It differs from
  xterm only where xterm leaves a broken glyph.
- **Q207.4 — `WideGlyphRule` once the rule is on.**
  - *(a)* Delete the enum, `Oracles::with_wide_glyph_rule` and `Session::with_wide_glyph_rule`,
    and check the rule always, like every other oracle.
  - *(b)* Keep it, defaulting to `Checked`.

  **Recommendation: (a).** A `Skipped` variant nothing uses is dead configuration in a test
  harness.

### Execution model (Task 207)

Strictly sequential, one implementer at a time, in `/home/fred/GitHub/freminal-207` on
`task-207/wide-glyph-integrity`. Each subtask is committed with the suite green before the
next starts, and each gets its own benchmark gate (`freminal-bench-table`, "Gate rules"). 207.3
goes first because it removes most of the noise, so every later count measures one class.

Every fix subtask's Done note records the 400-input first-failure count after it. That count
comes from a scratch harness that is not committed; 207.9 commits the 400 set as a test.

**Benchmark base.** An archive of `60bc2fd2` (the branch point).

- **Callgrind:** the driver at `/tmp/opencode/irdrv195b` (binary `irdrv104`) has its `base`
  crate repointed to that archive when Phase 2 starts. Its edit modes run on an all-`x` screen
  and never reach a wide-glyph branch, so before 207.3 the driver gains `*_w` modes. These are
  driver-only and never committed. They fill the screen with `中` (a glyph at every even
  column) before the same operations: `ich_w`, `dch_w`, `ech_w`, `el0_w`, `el1_w`, `ed0_w`,
  `ed1_w`, `cjk_over` (CJK text written one column off over a CJK screen), and `su_mw`,
  `sd_mw`, `il_mw`, `dl_mw`. The four margin modes use `?69h` with `CSI 2;99 s` on 100
  columns, so a glyph straddles both margins.
- **Ir gate against base:** above +2% is explained in the Done note; above +5% is a stop.
- **Timed runs:** pinned with `taskset -c 10` and `setarch -R`, with PSI `some avg10` below 2.

**Fuzzing decision.** `multicell_ops` reaches every operation here directly through
`Buffer`. Text writes and insert mode go through the driver as the handler does. No capability
gate applies. The oracle is the wide-glyph rule, checked after every operation from 207.9 on.

### Subtasks (Task 207)

#### 207.1 — Audit: legitimate row shapes and failure classes (READ-ONLY)

**Done (2026-12-21, at activation).** See "activation findings" above: the counts, the root
cause, the three remaining classes, the probes, the settled shapes and the sources read. The
rule for the check is R207.2: strict pairs, no exemption.

#### 207.2 — Benchmark for line edits over wide glyphs

**Done (2026-12-21).** Group `bench_wide_line_edits` (8 IDs) and its catalog row. Base
`before_207` captured on an archive of `60bc2fd2` with the file copied in (machine under load,
CPU PSI `avg60` about 15: timed gates use interleaved base/HEAD runs, callgrind is primary).

- **Scope:** `freminal-buffer/benches/buffer_row_bench.rs`;
  `.opencode/skills/freminal-bench-table/SKILL.md` (one row in the `buffer_row_bench.rs`
  table).
- **What:** a new group, `bench_wide_line_edits`, defined by `bench_wide_line_edits`.
  - **Fixture:** a 120×40 `Buffer`, every row filled with 60 `中` (each row with one
    `insert_text` and a CR LF), built in untimed setup (`iter_batched`, `LargeInput`).
  - **Timed unit:** the operation applied once at a fixed odd column (on a continuation) of
    each of the 40 rows.
  - **IDs:** `ich_on_continuation` (ICH 3), `dch_on_continuation` (DCH 3),
    `ech_from_continuation` (ECH 5), `el0_from_continuation`, `el1_to_head` (cursor on a
    head), `text_over_offset` (`文文文文` written at an odd column), `su_margins_straddle` and
    `sd_margins_straddle` (DECLRMM on, margins 2–119 one-based, SU or SD by 1 over the whole
    screen).
  - **API:** public `Buffer` API that exists on `60bc2fd2` only (`set_cursor_pos`,
    `insert_spaces`, `delete_chars`, `erase_chars`, `erase_line_to_end`,
    `erase_line_to_beginning`, `insert_text`, `set_declrmm`, `set_left_right_margins`,
    `scroll_region_up_n`, `scroll_region_down_n`), so the same file runs on base and on HEAD.
- **Deliverable:** the group and its catalog row. A base capture is saved as `before_207` from
  the archive with the file copied in.
- **Verification:** `cargo bench -p freminal-buffer --bench buffer_row_bench -- bench_wide_line_edits`
  on base and HEAD; `cargo xtask test`;
  `cargo clippy --workspace --all-targets --all-features -- -D warnings`.
- **Prohibitions:** no production code; do not touch other benchmark groups; do not start
  207.3.
- **Stop:** report the files changed and the base numbers.

#### 207.3 — Rows keep a trailing continuation

**Done (2026-12-21).** The trim stops at a continuation; nine tests that fail first, two
guards, the reproducer `insert_mode_wide_pair_continuation` and the changelog fragment.
400-input count: **17** (as predicted). Callgrind against base: every gated mode within
±0.4% except `el0` +3.07% and `el0_w` +3.50% (explained: the one role test per trailing blank
EL 0 pops, about 2.7 Ir per popped cell inside `Row::clear_from`, which now inlines the trim)
and `dch_w` −2.90%, `il_mw` −5.38% (fewer cells re-padded). Criterion runs were taken at CPU
PSI `avg10` 20–35 (other lanes building) and are not usable as a gate; Ir is the gate of record.

- **Scope:** `freminal-buffer/src/row.rs` (`trim_trailing_blanks` and tests),
  `freminal-buffer/src/buffer/mod.rs` (tests only), `fuzz/regressions/multicell_ops/` (one new
  input), `fuzz/src/multicell_ops/tests.rs` (one test),
  `changelog.d/wide-characters-kept-whole.toml` (new).
- **What (Q207.2 (a)):** `trim_trailing_blanks` stops at a cell whose role is
  `CellRole::WideContinuation`, whatever its text and tag. The doc comment says why: a
  continuation is half of the glyph before it, not a blank. Nothing else changes.
- **Tests (each fails before the change):**
  - A trailing `中` keeps its continuation after each of the six trimming callers:
    `insert_spaces_at`, `insert_spaces_at_with_right_limit`, `erase_cells_at`, `clear_from`,
    `delete_cells_at` and `delete_cells_at_with_right_limit`, each acting right of the glyph.
  - `ich_that_leaves_the_glyph_room_keeps_it` reversed: the shape is `__AW~` and the
    continuation is stored.
  - `Buffer`: insert mode (ICH by the cluster's width, then the cluster, as the handler does)
    writing `中文` on an empty row stores `中`, continuation, `文`, continuation.
  - The same with DECAWM off on a 4-column row and `a👩🇺👩` stores only whole pairs.
  - Two guards that pass before and after: VS16 widening a cell before a head, and at the last
    column.
- **Fuzz:** a minimised input that decodes to insert mode then `Text("中文")` goes in
  `fuzz/regressions/multicell_ops/`, with a `tests.rs` test that runs it with the rule checked
  (the pattern of `the_wide_glyph_rule_holds_after_dch_with_margins_on_a_wide_glyph`).
- **Changelog:** a new `fixed` fragment in area `terminal`. Wide characters written after an
  insert, or in insert mode, are no longer drawn a column away from where they are stored.
  207.4–207.8 extend its `details`.
- **Gates:**
  - Callgrind: `ich`, `dch`, `ech`, `el0`, `ed0`, `ich_m`, `dch_m`, `ech_m` and every `*_w`
    mode.
  - Criterion: `bench_wide_line_edits`, `bench_erase_display`, `bench_erase_display_full`,
    `bench_cursor_ops`.
  - Memory per row grows by at most one cell, for a row ending in a wide glyph.
    `size_of::<Cell>()` and `size_of::<Row>()` do not change.
- **Verification:** `cargo xtask test`; clippy as above; `cargo fmt --all -- --check`;
  `nix develop .#fuzz --command cargo xtask fuzz-replay`.
- **Prohibitions:** do not touch the oracle's rule or `WideGlyphRule` (207.9); fix no other
  class; do not start 207.4.
- **Stop:** report the files changed, the gate numbers and the 400-input count (17 expected).

#### 207.4 — A wide glyph written over another glyph's head

**Done (2026-12-21).** The continuation loop sends a `WideHead` (and, as before, a block) at
the new glyph's second column through `cleanup_wide_overwrite_in`; four tests (three fail
first, one guard) and the reproducer `wide_write_over_second_column_head`. 400-input count:
**17** (this class is never a first failure in the set; the direct probe found it). Callgrind:
`ascii` +0.00%, `cjk` +0.30%, `emoji` +0.07%, `combining` +0.00%, `decdwl` −0.27%, `cjk_over`
+0.11%. Criterion and `render_terminal_text_bursty` not usable as gates (CPU PSI `avg10` 15–30);
Ir is the gate of record.

- **Scope:** `freminal-buffer/src/row.rs` (`insert_clusters_with_limit`, its continuation
  loop, tests), `freminal-buffer/src/buffer/mod.rs` (tests), `fuzz/regressions/multicell_ops/`
  and `fuzz/src/multicell_ops/tests.rs` (one input and its test), the 207.3 changelog
  fragment.
- **What:** in the loop that writes a wide cluster's continuation, a `WideHead` at `idx` has its
  trailing continuations blanked to default blanks before the continuation is written, as the
  `WideHead` arm of `cleanup_wide_overwrite_in` does. The `Multicell` handling there is
  unchanged. Only a cluster wider than one column reaches the loop, so the narrow fast path
  pays nothing.
- **Tests (each fails first):**
  - Row: `ab中`, then `文` at column 1, stores `a`, `文`, its continuation and a blank, with no
    continuation at column 3.
  - `Buffer`: the same through `insert_clusters` after `set_cursor_pos`.
  - DECAWM off: a wide overflow drawn at `limit - 2` whose second column is the head of a
    glyph that straddles `limit` is checked whole (a guard if R195.4 already blanks it).
- **Gates (text writes are the hottest path):**
  - Callgrind: `ascii`, `cjk`, `emoji`, `combining`, `decdwl`, `cjk_over`.
  - Criterion, `buffer_row_bench`: `buffer_insert_large_line`, `buffer_insert_chunks`,
    `bench_insert_with_color_changes`, `softwrap_heavy`, `bench_cursor_ops`,
    `bench_wide_line_edits/text_over_offset`.
  - Criterion, `buffer_benches`: `bench_parse_plain_text`, `bench_parse_cup_writes`,
    `bench_insert_text_over_images`, and `bench_flood_pipeline` on both IDs.
  - `render_terminal_text_bursty`, read from alternated direct runs of the bench binary.
- **Verification:** as 207.3.
- **Prohibitions:** no change to the narrow fast path; do not start 207.5.
- **Stop:** report the files changed, the gate numbers and the 400-input count.

#### 207.5 — ECH, EL and ED blank whole glyphs at their edges

**Done (2026-12-21).** ECH, EL 0 and ED 0 starting on a continuation blank its head; EL 1 and
ED 1 ending on a head blank its continuation; the placement spans go through
`Buffer::glyph_aligned_span` (now shared with `erase.rs`). Row and `Buffer` tests (13 fail
first, one guard) and reproducers `el_1_through_wide_head` and `ech_from_wide_continuation`;
EL 0 from a continuation passes the oracle before the fix (the exemption 207.9 removes), so it
is covered by the unit tests. 400-input count: **9**. Callgrind against base: `el0` +3.62%
cumulative (+0.55% over 207.3: the O(1) head check and the span), `el0_w` +2.56%, every other
erase mode within +0.8%.

- **Scope:** `freminal-buffer/src/row.rs` (`erase_cells_at`, `clear_from`, `clear_to`, tests),
  `freminal-buffer/src/buffer/erase.rs` (placement spans, tests), fuzz regression and test,
  the changelog fragment.
- **What (xterm `ClearRight` and `ClearLeft`; no open semantics):**
  - ECH, EL 0, and ED 0's cursor row: a cursor on a continuation blanks that glyph's head too,
    with the same erase tag. ECH's existing extension at its far end is kept.
  - EL 1, and ED 1's cursor row: a cursor on a head blanks its continuation too, with the erase
    tag.
  - The span each passes to `clear_images_overwritten_by_text` or
    `delete_overwritten_placements` widens to the cells it blanks (`Buffer::glyph_aligned_span`,
    as ICH and DCH use). EL 1 and ED 1 already pass whole rows.
  - R195.2 stands: ECH ignores the margins.
  - A pending-wrap cursor (`x == width` or `right + 1`) is not touched: that is Task 194
    (195.C9).
- **Tests (each fails first):** each of the five cases on `a中b`, at the row and `Buffer`
  levels. A widened blank carries the erase tag's background (BCE). A sixel or iTerm2
  placement over the blanked head is deleted.
- **Gates:** callgrind `ech`, `ech_m`, `el0`, `el1`, `ed0`, `ed1` and their `*_w`; criterion
  `bench_erase_display`, `bench_erase_display_full`, `bench_erase_display_bce`, and
  `bench_wide_line_edits` (`ech_from_continuation`, `el0_from_continuation`, `el1_to_head`).
- **Verification:** as 207.3.
- **Prohibitions:** no pending-wrap handling; do not start 207.6.
- **Stop:** report the files changed, the gate numbers and the 400-input count.

#### 207.6 — ICH at a glyph it cuts

**Done (2026-12-21).** Both ICH paths share `blank_glyphs_cut_before_insert` (the glyph the
cursor is inside and the limit straddler) and `blank_head_cut_off_at_limit` (a head the shift
leaves in the last column); the blanks go in at the cursor column. The limited path no longer
reads a left limit, so its parameter is removed. Three tests reversed, eleven new (two guards),
reproducers `ich_on_wide_continuation` and `ich_pushes_wide_head_to_last_column`. 400-input
count: **4** (only the margin-scroll class). Callgrind: `ich` +0.59%, `ich_m` +0.08%, `ich_w`
+1.16%.

- **Scope:** `freminal-buffer/src/row.rs` (`insert_spaces_at`,
  `insert_spaces_at_with_right_limit`, the shared helpers `glyph_start_within_margin`,
  `blank_glyph_split_at` and `head_of_continuation`, tests),
  `freminal-buffer/src/buffer/lines.rs` (`insert_spaces` placement span, tests),
  `freminal-buffer/src/buffer/mod.rs` (ICH placement tests), fuzz regression and test, the
  changelog fragment.
- **What, under Q207.1 (a):**
  - A cursor on a continuation blanks that glyph (head and continuation, erase tag); the blanks
    then go in at the cursor column.
  - A glyph the shift cuts at the right edge or limit (head left in the last column,
    continuation discarded) is blanked, and so is one straddling the limit before the shift
    (R195.4, unchanged).
  - The left-margin straddler keeps its current rule, which is already this one.
  - The unlimited and limited paths share one helper for the cut-glyph step.
  - **Under (b) instead:** the unlimited path backs up to the head as the limited path does.
- **Tests:**
  - Reverse the ICH tests Q207.1 lists.
  - New: unlimited ICH on a continuation; unlimited ICH pushing a head into the last column; an
    insert-mode wide write after a cut (seed 127's shape); and an insert-mode block whose
    opening pushes a head into the last column (seed 49's shape).
  - The placement over a blanked head is deleted.
- **Gates:** callgrind `ich`, `ich_m`, `ich_w`; criterion
  `bench_wide_line_edits/ich_on_continuation`.
- **Verification:** as 207.3.
- **Prohibitions:** no pending-wrap handling (Task 194); do not start 207.7.
- **Stop:** report the files changed, the gate numbers and the 400-input count.

#### 207.7 — DCH at a glyph it cuts

**Done (2026-12-21).** Both DCH paths blank the glyph the cursor is inside
(`blank_glyph_containing`) and one the range ends inside, then delete exactly `n` columns;
`glyph_start_within_margin` and the limited path's left limit are removed. Six tests reversed
(plus one each in `tests/erase_bce_tests.rs` and `tests/stored_widths.rs` that asserted the old
column count), new row, `Buffer` and placement tests; reproducer `dch_on_wide_head` (passes the
structural oracle either way; the column count is pinned by the unit tests). 400-input count:
**4**. Callgrind: `dch` −0.61%, `dch_m` −0.80%, `dch_w` −1.27%.

- **Scope:** `freminal-buffer/src/row.rs` (`delete_cells_at`,
  `delete_cells_at_with_right_limit`, tests), `freminal-buffer/src/buffer/lines.rs` (tests),
  `freminal-buffer/src/buffer/mod.rs` (tests), the changelog fragment.
- **What, under Q207.1 (a):** the glyph the cursor is inside (on its head or its continuation)
  and a glyph the deleted range ends inside are blanked with the erase tag, then exactly `n`
  columns are deleted from the cursor column. The right-limit straddler (R195.4) and the
  left-margin straddler keep their rules. The placement span stays glyph-aligned. **Under (b)
  instead:** withdrawn (the number is kept).
- **Tests:** reverse the DCH tests Q207.1 lists. `a中b`: DCH 1 at column 1 gives `a b`, DCH 1
  at column 2 gives `a b`, DCH 2 at column 0 gives a blank then `b`; the same with margins.
- **Gates:** callgrind `dch`, `dch_m`, `dch_w`; criterion
  `bench_wide_line_edits/dch_on_continuation`.
- **Verification:** as 207.3.
- **Prohibitions:** no pending-wrap handling (Task 194); do not start 207.8.
- **Stop:** report the files changed, the gate numbers and the 400-input count.

#### 207.8 — Margin-confined line moves blank straddling glyphs

**Done (2026-12-21).** `Buffer::blank_margin_straddlers` runs before any cell moves in both
column-confined scrolls (the only DECLRMM line-move paths: SU, SD, IL, DL, LF/IND/RI/NEL at a
margin, the autowrap scroll) and in the equivalence tests' reference shifts. It blanks a glyph
across either margin with the erase tag and deletes placements over exactly the outside cell it
blanked (a first version widened the band for every row and deleted untouched placements;
fixed in review with a test). Ten tests in `buffer/margin_scroll_wide_tests.rs` (seven fail
first, three guards), reproducers `margin_su_through_left_straddler` and
`margin_ri_through_right_straddler`. 400-input count: **0**. Callgrind: `su_m`, `sd_m`, `il_m`,
`dl_m` +0.25%; `*_mw` +0.57% to +0.85%; `lf_region`, `ri_region` +0.01%.

- **Scope:** `freminal-buffer/src/buffer/scroll.rs` (`scroll_slice_up_columns`,
  `scroll_slice_down_columns`), a new test module
  `freminal-buffer/src/buffer/margin_scroll_wide_tests.rs` (registered in `buffer/mod.rs`),
  fuzz regression and test, the changelog fragment.
- **What, under Q207.3 (a):**
  - Before the cells move, on every row from `first` to `last`, a glyph straddling the left
    margin (continuation at `left`) or the right margin (continuation at `right + 1`) is
    blanked whole with the erase tag.
  - Placements over a blanked straddler are deleted, as DCH deletes the one over its right
    straddler.
  - Every DECLRMM line move goes through these two functions: SU, SD, IL, DL, and
    LF/IND/RI/NEL at a margin, including the autowrap scroll.
- **Tests (each fails first):** SU, SD, IL, DL and RI, each with a left and a right straddler,
  on a source row and on a destination-only row; the erase tag's background; block marks
  unchanged.
- **Gates:**
  - Callgrind: `su_m`, `sd_m`, `il_m`, `dl_m` and their `*_mw`.
  - Criterion: `bench_region_scroll_declrmm`, `bench_region_scroll`, and
    `bench_wide_line_edits` (`su_margins_straddle`, `sd_margins_straddle`).
- **Verification:** as 207.3.
- **Prohibitions:** no change to the scroll without DECLRMM; do not start 207.9.
- **Stop:** report the files changed, the gate numbers and the 400-input count (0 expected).

#### 207.9 — The wide-glyph rule on in `multicell_ops`

**Done (2026-12-21).** `WideGlyphRule` and both constructors are deleted; `check_wide_glyphs`
has no exemption and runs after every operation; the noise test runs all 400 seeds (about 4 s);
the ten per-reproducer tests fold into one that checks each input's decoded operations (the
replay of every regression input under every oracle already covers the rule); the README's
oracle column names the rule. `fuzz-replay`: every target ok (`multicell_ops` 57 inputs).
300 s run pinned to one core: 252,440 runs, `cov` 10240, `ft` 43624, exec/s 2,427 at its peak
and 838 at the end (the corpus grew to 4,072 inputs), **no findings**.

- **Scope:** `fuzz/src/multicell_ops/oracles.rs`, `driver.rs`, `mod.rs`, `tests.rs`; and
  `fuzz/README.md` if it names the rule.
- **What:**
  - `check_wide_glyphs` drops the `may_be_trimmed` exemption.
  - Under Q207.4 (a): delete `WideGlyphRule`, `Oracles::with_wide_glyph_rule` and
    `Session::with_wide_glyph_rule`, and check the rule after every operation. Under (b): make
    `Checked` the default.
  - The module and oracle doc comments state the strict rule.
  - `deterministic_noise_passes_every_oracle` runs seeds 0–399.
  - The per-reproducer `Checked` tests from 207.3–207.8 fold into
    `every_regression_input_passes_every_oracle`.
- **Tests:** "a head as the last stored cell fails" (reversing the second half of
  `a_filler_after_its_head_passes_and_a_trimmed_filler_does_too`); the existing oracle unit
  tests.
- **Verification:**
  - `nix develop .#fuzz --command cargo xtask fuzz-replay`.
  - A 300 s pinned run (`nix develop .#fuzz --command cargo xtask fuzz multicell_ops --time 300`)
    is clean. The Done note records exec/s, `cov`, `ft` and findings.
  - A finding is a new `207.CN` entry, fixed with its reproducer before this subtask is
    committed.
- **Prohibitions:** no production change beyond a finding's own cleanup entry.
- **Stop:** report the run figures.

#### 207.10 — Escape-sequence reference data

**Done (2026-12-21).** The nine CSI entries, IND, RI and NEL, and `concepts/text-and-width.md`
state what happens to a cut wide character, with the xterm (and agreeing kitty) functions in
`internal_notes` and the deliberate difference from `scrollInMargins` recorded. `vt check`,
`lint-markdown` and `site-data` pass; the generated coverage and gaps files are unchanged.

- **Scope:**
  - `docs/vt/sequences/csi/`: `csi-ich.toml`, `csi-dch.toml`, `csi-ech.toml`, `csi-el.toml`,
    `csi-ed.toml`, `csi-su.toml`, `csi-sd.toml`, `csi-il.toml`, `csi-dl.toml`.
  - `docs/vt/sequences/c1/`: `c1-ind.toml`, `c1-ri.toml`, `c1-nel.toml`.
  - `docs/vt/concepts/text-and-width.md`, and the generated files `cargo xtask vt` writes.
- **What (`freminal-escape-sequence-docs`):** each entry's `description` states what happens
  to a wide character the operation cuts. Its `internal_notes` cite the xterm function, and
  kitty where it agrees. Notes this task makes untrue are corrected: the ICH note's "the glyph
  moves whole" and "xterm leaves an orphan half" under Q207.1 (a).
- **Verification:** `cargo xtask vt check`; `cargo xtask lint-markdown`.
- **Stop:** report the files changed.

#### 207.11 — Final gates and reviews

**Done (2026-12-21).** Every gate above passes on `dea4662d` and again after the review fixes.
Two reviews: spec conformance (R1–R4) and adversarial (R1–R8). The fixes are in `d7eb711b`.
Three cleanup entries came out of them: 207.C1 goes to Task 194, 207.C2 is fixed here, and
207.C3 goes to Task 213.

- **Gates:** every Phase 2 gate in the activation brief: `cargo xtask test`, clippy, fmt,
  machete, `cargo deny check`, `check-windows`, `check-macos`, `check-docs`, `lint-markdown`,
  `changelog check`, `vt check`, `nix build .#freminal -L --no-link`, `fuzz-replay`.
- **Reviews:** a spec-conformance `reviewer` (the sources above against each changed
  operation) and an adversarial `reviewer` over the whole branch diff. Every finding is fixed
  or becomes a numbered `207.CN` entry. Then the PR body, which records the fuzzing decision.

### Cleanup entries (Task 207)

- **207.C1 — The attributes of a displaced glyph half.**
  - **Surface:** `Row::cleanup_wide_overwrite_in` (`freminal-buffer/src/row.rs`), the `WideHead`
    and `WideContinuation` arms. A write over one half of a wide glyph blanks the other half with
    `FormatTag::default()`. That covers narrow writes over either half and, since 207.4, a wide
    write whose second column lands on a head.
  - **Impact:** xterm's `ScrnWriteText` (`screen.c`) turns the displaced half into a space and
    keeps that cell's attributes. In freminal the cell loses its background, so a coloured row
    shows a default-background gap where xterm shows the row's colour. Which cells are blanked
    already matches xterm; only the attributes differ. Found in the 207.11 spec review (R4).
    The behaviour predates the task: 207.4 only reuses the existing rule.
  - **Scope of fix:** the two arms, plus tests on a coloured row for narrow and wide writes over
    either half.
  - **Approach:** first read kitty's overwrite path (`screen.c`, `nuke_multicell_char_at` and
    the code around it) as a tie-breaker. If kitty agrees with xterm, keep the displaced cell's
    tag and replace only its text and role. If kitty disagrees, raise it as a question.
  - **Verification:** the new tests fail first. The text-write callgrind modes `ascii`, `cjk`,
    `emoji`, `combining` and `cjk_over` stay within the gate, because this arm is on the narrow
    path.
  - **Scheduling:** Task 194, next in Lane A. It works on the same text-write path at the last
    column, and this needs a semantics check this task's rulings do not cover.
  - **Status:** fixed in 194.7 (kitty agrees with xterm).
- **207.C2 — Timed benchmark gates on a quiet machine.**
  - **Surface:** the Criterion gates listed for 207.3, 207.4, 207.5, 207.6 and 207.8, and
    `render_terminal_text_bursty`.
  - **Impact:** every timed run in this task was at CPU PSI `avg10` 15–40, with other lanes
    building, so none is usable. Callgrind Ir is the gate of record: the text path is within
    ±0.30% and line edits within +3.62% (`el0`, explained in 207.3).
  - **Approach:** interleaved base/HEAD runs of the two bench binaries (base: an archive of
    `60bc2fd2` with this branch's `buffer_row_bench.rs` copied in), pinned with
    `taskset -c 10 setarch -R`, at PSI `some avg10` below 2. Cover `bench_wide_line_edits`,
    the 207.4 list and the erase and region-scroll groups.
  - **Verification:** no group regresses by more than 15% (`performance-benchmarks`).
  - **Status: fixed in this task (2026-12-21).**
    - **First pass:** three alternating rounds of the gated groups. Half the base rounds ran at
      PSI 40–46. Using the fastest run per ID, five IDs showed +17% to +37%.
    - **Re-run of those IDs:** five alternating rounds, each started only at PSI `avg10` below 2
      (0.4–1.9 measured). Median changes against base:
      - `erase_display_to_scrollback`: +0.7%, −8.7% and +6.6%;
      - `insert_chunks_1000_mixed`: +0.9%;
      - `insert_chunks_1000_emoji_zwj_flags`: +8.0% (fastest run +2.6%; callgrind `emoji`
        +0.07%);
      - `ech_from_continuation`: +12.3%, and `el0_from_continuation`: +8.8%. These two are the
        fixed operations on the case they fix: they blank one more cell and keep a continuation
        they used to drop.
    - Callgrind for `edsb` and `edsb80` is −0.00% and +0.01%.
    - In the first pass, every other gated ID was between −11% and +5%.
    - No ID regresses past 15%.
- **207.C3 — IL and DL on the bottom row of the scroll region do nothing.**
  - **Surface:** the `first >= last` early return in `scroll_slice_up`, `scroll_slice_down`,
    `scroll_slice_up_columns` and `scroll_slice_down_columns`
    (`freminal-buffer/src/buffer/scroll.rs`). `column_scroll_up_invalid_range_is_noop`
    (`buffer/mod.rs`) pins that no-op.
  - **Impact:** with the cursor on the region's bottom row, IL 1 and DL 1 leave that row
    unchanged, with or without DECLRMM. xterm's `InsertLine` and `DeleteLine` (`util.c`) clamp
    `amount` to `bot_marg - cur_row + 1` (1 there), and `ScrnInsertLine` / `ScrnDeleteLine`
    then clear that line, within the margins when they are set. Found in the 207.11
    adversarial review (R4), and confirmed against xterm's source. It predates the task.
  - **Scope of fix:** the four functions, or their IL/DL callers when `first == last`. Other
    callers (SU, SD, the region-confined LF) must keep their behaviour on a one-row region.
    Check that too against xterm's `xtermScroll` and `scrollInMargins` before changing it.
  - **Verification:** IL and DL at the bottom row, with and without margins, clear the row with
    the erase tag (tests fail first). The `il`, `dl`, `il_m` and `dl_m` callgrind modes stay
    within the gate. `multicell_ops` still passes.
  - **Scheduling:** Task 213 (DECLRMM full-width region scroll), next in Lane A, which reworks
    the same IL/DL and region-scroll paths (`scroll.rs`, `lines.rs`). It is outside 207's
    subject, which is wide glyphs.

### Cross-lane notes (Task 207)

- **Task 194 (next in Lane A).** 207 owns what happens to a glyph that ICH, DCH or ECH cut:
  the `Row` functions and the placement spans the `Buffer` callers pass. 207 touches no case
  where the cursor holds a pending wrap (`x == width` or `x == right + 1`), adds no test there,
  and leaves `wrap_bounds_at` and `last_wrap_column` alone. 194 maps a pending-wrap cursor to
  the last column and calls the same `Row` functions, so it inherits 207's glyph rule without
  touching it. In particular, under Q207.1 (a), DCH at the last column on a continuation
  blanks the head and deletes one column. 195.C9's ECH case (erase from the last column
  written) is 194's.
- **Task 143 (DECCARA).** xterm's rectangle fill repairs a glyph the rectangle's edge cuts
  (`screen.c`). DECCARA changes only attributes, but a rectangle edge through a glyph still
  needs a rule: both halves or neither. 143 decides it at activation.
- **Task 142 (unscroll).** It moves rows through the scroll paths 207.8 fixes, and is checked
  by the rule from 207.9 on.
- **Task 200 (Lane C)** waits for Lane A's `Cell` changes. 207 changes neither `Cell` nor `Row`
  in size or layout.
- **Task 203 (Lane D)** reads the rows 207 fixes (selection on wide words). There is no file
  overlap.

---

## Task 196 — OSC Parser Bulk Terminator Scan (stub, v0.13.4)

**Goal.** Make long OSC payloads cheap to parse. Added on 2026-12-20 from cleanup entry
102.C35 (from v0.13.3, Task 102, "Transfer benchmark"): the parser does per-byte
work for every byte of an OSC string, so every protocol that carries a large OSC body (file
transfer OSC 5113, clipboard OSC 52 and OSC 5522, iTerm2 images OSC 1337) pays it.

**Finding.** Callgrind of the `bench_file_transfer` send benchmark (4 MiB in 4096-byte
packets, each about 5.5 KB of base64) puts about 60% of instructions in the OSC per-byte path
(`AnsiOscParser::push`, `FreminalAnsiParser::push_to_limit`, `ansiparser_inner_osc`) and about
7% in `freminal_common::base64::decode`; the file-transfer code itself is a few percent.
`send_plain/4MiB` takes 57.1 ms (about 70 MiB/s) and `chunk_parse/4096` 45.8 µs per packet.

**Approach (decide details at activation).** In the OSC string state, scan ahead for the
next byte that ends or aborts the string (BEL, ESC, and the C1 bytes the parser honours,
including CAN and SUB) in bulk, and append the run in one step. Whether base64 decoding also
needs work is measured after the parser change, not assumed.

**Constraints.**

- No behaviour change: the same OSC size cap and oversize handling, the same CAN/SUB abort
  rules, the same terminators in 7-bit and 8-bit forms, the same split-across-reads
  behaviour. The parser's tests and `cargo xtask fuzz-replay` pass unchanged.
- Gated by `freminal-bench-table` and `performance-benchmarks`. Bench IDs:
  `bench_file_transfer/send_plain/4MiB`, `send_zlib/4MiB` and `chunk_parse/4096`
  (`benches/file_transfer_benches.rs`); `bench_parse_osc_heavy` (`hyperlinks`, `prompts`);
  and `bench_parse_kitty_apc_chunks` as a control (kitty graphics is APC, so check at
  activation whether it shares the path). Plain-text and flood benches must not regress past
  the gate.

---

## Task 208 — Nix Binary Cache (stub, v0.13.4)

**Goal.** Users who install freminal from the flake download prebuilt binaries instead of
building it. Added on 2026-12-21 (maintainer) from issue #677.

**Ruled (maintainer, 2026-12-21).**

- A dedicated `freminal` Cachix cache, separate from the `fredsystems` cache the repositories
  use today (`ci-workflow-setup`).
- The task runs in a dedicated session with the maintainer, who creates the cache and adds
  the `CACHIX_AUTH_TOKEN` repository secret. An agent does neither.

**Facts to design against (Cachix retention).**

- Garbage collection works against the **account's** storage limit, not a per-cache one, and
  removes the least recently used paths first.
- Pinned paths are exempt. A pin keeps its root and the root's runtime closure, and pins are
  kept by age or by revision count.
- A dedicated cache under the same account shares that storage limit with `fredsystems`, so
  freminal's pushes can push `fredsystems` paths out and the reverse.

**Recommendation.** Pin release builds; leave nightly builds unpinned, so least-recently-used
collection takes old nightlies first.

**Seams known now.**

- The flake's package output, and the release and nightly workflows that would push to the
  cache (`ci-workflow-setup`: SHA-pinned actions, builds through the flake).
- The user docs that describe installing from the flake (`freminal-user-docs`), and the
  substituter and trusted public key users add.

**Open questions (decide in the session).**

- Whether aarch64-linux is built and pushed, and on which runner.
- Retention numbers: how many release pins, and for how long.
- The secret's name and scope (the maintainer adds it).

Decomposed at activation, in the session with the maintainer.

---

## Task 209 — Website Configuration Reference, freminal Side (stub, v0.13.4)

**Goal.** The website's configuration reference tells a user, for every option, where to set
it in the Settings window, what the Home Manager and NixOS modules call it, and in which version
it appeared. Added on 2026-12-21 (maintainer) from issue #671. Depends on Task 19 (the
`site-data` bundle).

**Sequencing (2026-12-21).** Lane F; lands before Lane D reaches Task 202, so the config keys
Tasks 202 and 201 add carry the new data from the start.

**What exists.** `cargo xtask site-data` already exports `config.json` from the config schema
(`xtask/src/site_data/config.rs`): each option's key, type, default, description and allowed
values (`freminal-site-data`).

**Missing (this task).**

- The Settings window location of each option (tab and group), or that it has none.
- The Home Manager and NixOS module equivalents of each option (`nix/home-manager-module.nix`,
  `nix/nixos-module.nix`).
- A "since" version: the first nightly that carried a pre-release option, and the release for
  one that has shipped.
- The `freminal-config-options` and `freminal-site-data` skills updated so a new option carries
  the new data from the start.

**Durable decisions.**

- Rendering the reference is website-repository work, outside this repository's scope.
- Exported types stay separate from internal ones, and internal fields are never exported
  (`freminal-site-data`); new fields bump the bundle's schema version.

**Open questions (decide at activation).**

- Whether to generate the Home Manager module from the same data instead of keeping it by
  hand, which would also keep the two from drifting.
- Where the Settings location is declared: next to the option in `config.rs`, or derived from
  the Settings UI code.
- How the "since" version is derived (changelog fragments, git history, or a declared field).

Decomposed at activation.

---

## Task 210 — FREC Compression (stub, v0.13.4)

**Goal.** Recordings made with `--recording-path` are compressed, so they stay small enough to
keep and to attach to a bug report. Added on 2026-12-21 (maintainer) from issue #674.

**Motivation.** A short nvim session records about 3 MB. Image data sent through the PTY grows a
recording fast. Recordings are expected to become bug-report attachments.

**Ruled (maintainer, 2026-12-21): option 3 from the issue.**

- Compress the event stream in blocks of about one second of recording time, aligned with the
  seek index's entries (`FREC_FORMAT.md`, "every ~1 second of recording time"), so a reader can
  still seek without decompressing the whole file.
- Deflate through `flate2`, already a workspace dependency. Python's standard library reads
  deflate (`zlib`), so `sequence_decoder.py` needs no new dependency.
- Signal compression in the header's reserved `Flags` field, and bump the format version.
- Flush the block in progress on a normal exit and from the panic hook, so a crash recording
  keeps its last second.

**Durable documents to update.** `Documents/FREC_FORMAT.md`, the `freminal-frec-decoder` skill
and `sequence_decoder.py`.

**Seams known now.**

- The recorder in the emulator crate and its writer thread; the seek index and footer written
  at finalisation.
- The `frec_parse` fuzz target (`fuzz/fuzz_targets/frec_parse.rs`): compressed input is new
  parser surface, with a decompressed-size bound (`freminal-fuzz-coverage`,
  `freminal-trust-boundary`).

**Open questions (decide at activation).**

- Whether older, uncompressed recordings stay readable by `sequence_decoder.py`.
- The compression level, measured against the recorder's cost on the PTY thread.

Decomposed at activation.

---

## Task 211 — Click to Move the Cursor at a Prompt (stub, v0.13.4)

**Goal.** Clicking within the shell's prompt line moves the shell's cursor to the clicked
position. Added on 2026-12-21 (maintainer), split out of Task 145's audit. Depends on Task 145,
whose command-block model it uses to know where the prompt and its input are.

**Seams known now.**

- GUI pointer input (`freminal/src/gui/terminal/input.rs`) and the command-block marks that
  locate the prompt's input region.
- Moving the cursor means generating input for the shell: it goes through the input channel
  and `freminal-reply-path`'s rules for generated key sequences.
- Gated by shell integration being active in the pane; a click elsewhere keeps today's
  selection behaviour.
- **Expected merge conflict.** Task 203 (Lane D) also edits `freminal/src/gui/terminal/input.rs`.
  The conflict is in the file, not in the logic; whichever lands second resolves it.

**Open questions (decide at activation).**

- How kitty describes the feature (the `click_events=` option in its OSC 133 markers): read its
  documentation for the behaviour only, under the clean-room rule
  (`freminal-kitty-protocol-work`).
- Which key sequences move the cursor, and how multi-line and wide-character input is handled.

Decomposed at activation.

---

## Task 212 — macOS Option-as-Alt Check and Ctrl/Cmd+Option (stub, v0.13.4)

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

## Task 213 — DECLRMM Full-Width Region Scroll on the Primary Screen (v0.13.4; activated 2026-12-22)

**Goal.** With DECLRMM on and the left/right margins at full width, scroll whole lines on the
primary screen as xterm does, rather than confining the scroll to columns. Added on 2026-12-21
(maintainer) from v0.13.2 entry 177.C1. Lane A, after Task 207. At activation it also took
207.C3 (IL and DL do nothing on the region's bottom row) and 213.C1 (partial margins ignored
by a full-screen region's scroll), which live in the same functions.

**Evidence.** `Buffer::region_wrap_scrolls_whole_rows` (`freminal-buffer/src/buffer/scroll.rs`)
treats the primary screen's region scroll as column-confined whenever DECLRMM is enabled; the
alternate screen confines only when `declrmm_margins_are_partial()`, that is, when the margins
are narrower than the screen. xterm's `xtermScroll` scrolls whole lines whenever the margins are
the full width (`scroll_full_line`), whatever DECLRMM is. So with DECLRMM on and full margins, a
region-bottom autowrap on the primary screen does not mark the continuation, and row metadata
(line width, join) stays on its row instead of moving with its line. Pre-existing.

**Approach (from a 2026-12-13 attempt, not merged because it needed `lines.rs` while another PR
changed it).** Use `declrmm_margins_are_partial()` on both screens for the wrap and for the
region scroll it predicts: `scroll_slice_up_confined`, `scroll_slice_down_confined_n` and
`region_wrap_scrolls_whole_rows`, which covers SU, SD, LF/IND/NEL and RI at the region edges,
IL/DL and the wrap scroll. The attempt had 16 new tests, 9 of which failed before the change;
vttest goldens were unchanged. Check DECDWL rows move with their line as in xterm.

### Task 213 — activation findings (2026-12-22, against `a7f8e091`)

Every premise in the stub holds. Probes were run as a throwaway integration test (deleted) on a
10×3 primary buffer with rows `A…`, `B…`, `C…`:

- **177.C1 confirmed.** DECLRMM on, margins 1–10 (full), region rows 1–2, `xyz` written to the
  last columns of row 2 and then `w`: the region scrolls by moving cells, and the row `w` lands
  on stays `NewLogicalLine`. xterm moves whole lines there, and freminal's own whole-row wrap
  marks the row `ContinueLogicalLine`.
- **207.C3 confirmed.** IL 1 and DL 1 with the cursor on the region's bottom row leave the row
  unchanged, with DECLRMM off and with it on. xterm clears it (below).
- **The confinement rule is wider than the stub says.** On the alternate screen only the wrap
  uses the partial-margins test (`scroll_region_up_for_wrap`); its LF/IND, RI, SU, SD, IL and
  DL go through `scroll_slice_{up,down}_confined{,_n}`, which confine whenever DECLRMM is on.
  Moving those two functions to `declrmm_margins_are_partial()` therefore changes both screens,
  as the approach already says. Every caller is listed in 213.3.
- **New: 213.C1.** With partial margins (columns 3–5) and a full-screen region, LF at the
  bottom and an autowrap at the bottom push a whole row into scrollback: every column scrolls
  and `max_scroll_offset` becomes 1. xterm's `xtermScroll` calls `scrollInMargins` whenever
  `scroll_full_line` is false, whatever the region, so nothing enters scrollback and only the
  margin columns move. The full-screen fast path is chosen in five places with no margin test:
  `handle_lf` (`lines.rs`), `wrap_landing_row` and `advance_row_for_wrap` (`buffer/mod.rs`),
  `can_line_feed_from_cursor_row` (`attach.rs`) and `scroll_keeps_row_widths`
  (`multicell/mod.rs`, which encodes the "whole-screen push" exception on purpose).
- **Already on the partial-margins test:** `scroll_placements` (`images.rs`),
  `scroll_covers_whole_screen` (`multicell/mod.rs`) and the alternate wrap. The placement scroll
  and the cell scroll disagree today with full margins; after 213.3 they agree.
- **A one-row region cannot be set.** `set_scroll_region` resets to full screen when
  `top >= bottom`, as xterm does, so `first == last` reaches the scroll primitives only from IL
  and DL on the bottom row, or on a one-row screen (213.C2).
- **Emulator side.** `freminal-terminal-emulator` only forwards; the decisions are all in
  `freminal-buffer`.

**Sources read.** xterm `util.c`: `xtermScroll` (`scroll_full_line = left == 0 && right ==
max_col`; `scrollInMargins` when false, else `ScrnDeleteLine`, into the save buffer when
`scroll_all_lines`), `scrollInMargins` (the margin fill is `ClearCells`, which takes the
current background), `InsertLine` and `DeleteLine` (amount clamped to `bot_marg - cur_row + 1`,
so 1 on the bottom row; `scroll_full_line` picks `ScrnInsertLine` / `ScrnDeleteLine` or
`scrollInMargins`). xterm `screen.c`: `ScrnInsertLine` and `ScrnDeleteLine` clear `n` lines
with `ScrnClearLines` before moving `last - where` lines, so with `n == 1` on the bottom row the
row is cleared and nothing moves; `ScrnClearLines` fills with the current colours
(`TERM_COLOR_FLAGS`). `DESIGN_DECISIONS.md`, "Background Color Erase (BCE)" (Task 140): whole-row
IL, DL, SU, SD and line-feed scrolls fill with default attributes (kitty parity); only the
DECLRMM column-confined fill takes the background.

### Rulings (orchestrator, 2026-12-22, under the maintainer's delegation)

All as recommended below; logged for the maintainer's review.

- **R213.1:** the pinned test gets partial margins, plus a full-margin twin (Q213.1 (a)).
- **R213.2:** `shift_placements_for_lines` uses `declrmm_margins_are_partial()` (Q213.2 (a)).
- **R213.3:** a full-margin scroll's exposed rows take default attributes, per Task 140's BCE
  ruling (Q213.3 (a)).
- **R213.4:** IL and DL on the bottom row clear it with the fill of the path they take
  (Q213.4).
- **R213.5:** 213.C1 is fixed in this task, as 213.4 (Q213.5).

### Questions for the maintainer (Task 213)

None needs a new maintainer decision: xterm or an earlier ruling settles each. They are
recorded so the orchestrator can confirm them.

- **Q213.1 — the test that pins the old rule.**
  `primary_declrmm_column_scroll_keeps_the_double_width_row`
  (`freminal-buffer/tests/wide_glyph_wider_than_line.rs`) asserts the confined wrap with full
  margins (a width-3 buffer, no margins set).
  - *(a)* Give it partial margins (`set_left_right_margins(1, 2)`) so it keeps guarding the
    confined case, and add a full-margin twin that asserts the row moves with its line.
  - *(b)* Delete it.
  - **Recommendation: (a).** The confined case still exists and still needs a guard.
- **Q213.2 — placements on IL and DL.** `shift_placements_for_lines` (`lines.rs`) returns
  whenever DECLRMM is on.
  - *(a)* Use `declrmm_margins_are_partial()`, as `scroll_placements` already does.
  - *(b)* Leave it.
  - **Recommendation: (a).** Under (b), IL and DL with full margins would move whole rows and
    leave sixel and iTerm2 placements behind over other text.
- **Q213.3 — the exposed blank row's background with full margins.** Today the confined fill
  takes the current background; the whole-row path takes default attributes. xterm uses the
  current background on both paths (`ClearCells`, `ScrnClearLines`).
  - *(a)* Default attributes, as every other whole-row scroll in freminal.
  - *(b)* The current background on this path only.
  - **Recommendation: (a).** The Task 140 ruling in `DESIGN_DECISIONS.md` ("Background Color
    Erase (BCE)") already decides that whole-row scrolls fill with default attributes and that
    only the column-confined fill takes the background. With full margins the scroll is a
    whole-row scroll, so (a) is that ruling applied, and DECLRMM on with full margins looks the
    same as DECLRMM off. The visible change: an application that sets `?69` and a background
    colour and then scrolls with full margins gets default-coloured blank rows, as it already
    does without `?69`.
- **Q213.4 — the fill for 207.C3.** IL or DL on the bottom row clears that row.
  - **Recommendation:** the fill of the path the operation takes: default attributes for a
    whole-row IL/DL, the erase tag within the margins (with straddlers blanked) for a confined
    one. That is xterm's choice of path (`scroll_full_line`) with Q213.3's fill.
- **Q213.5 — 213.C1 in this task.**
  - **Recommendation: fix it here (213.4).** It is the same predicate in the same functions,
    xterm settles the behaviour, and leaving it would keep the partial-margins case wrong on
    the commonest region, the full screen.

### Execution model (Task 213)

Strictly sequential, one implementer at a time, in `/home/fred/GitHub/freminal-213` on
`task-213/declrmm-fullwidth-scroll`. Each subtask is committed with the suite green before the
next starts, and each has its own benchmark gate.

**Benchmark base.** `/tmp/opencode/base-a7f8`, an archive of `a7f8e091` (`main` with Task 207).

- **Callgrind:** the driver at `/tmp/opencode/irdrv213` (binary `irdrv104`, copied from the 207
  driver with its `base` crate pointed at `base-a7f8` and `new` at this worktree). A sanity run
  at activation gave 0.00% on `il`, `dl`, `su_m`, `lf_region`, `lf_full` and `ascii`. 213.2
  adds the modes this task needs; they are driver-only and never committed.
- **Ir gate against base:** above +2% is explained in the Done note; above +5% is a stop. The
  modes whose behaviour the task changes on purpose (full margins, partial margins on a
  full-screen region) are reported, not gated: they now do different work.
- **Timed runs:** `bench_region_scroll`, `bench_region_scroll_declrmm`, `bench_lf_heavy`,
  `bench_lf_heavy_bce` and `bench_cursor_ops` (`freminal-bench-table`), pinned with
  `taskset -c 10` and `setarch -R`, CPU PSI `some avg10` below 2, interleaved base/HEAD rounds.
  15% regression threshold. `bench_region_scroll_declrmm` uses partial margins (11–290 on 300
  columns), so its behaviour does not change.

**Fuzzing decision.** `multicell_ops` drives `Buffer` directly, including DECLRMM, DECSLRM,
DECSTBM, the scrolls and IL/DL; no capability gate applies. Its oracles (the buffer invariants
and the wide-glyph rule) catch a scroll that breaks a pair or the row store. They do not
compare against xterm, so the behaviour itself is pinned by unit tests. 213.6 replays the
seeds and runs the target for 300 s; a seed is added only if a fixed path is not already in
the corpus.

### Subtasks (Task 213)

#### 213.1 — Audit (READ-ONLY)

**Done (2026-12-22, at activation).** See "activation findings" above.

#### 213.2 — Callgrind modes for the changed paths (driver only)

**Done (2026-12-22).** 15 modes added to both driver crates (`su_mf`, `sd_mf`, `il_mf`,
`dl_mf`, `lf_region_mf`, `ri_region_mf`, `wrap_region_mf`, `wrap_region`, `lf_full_m`,
`wrap_full_m`, `wrap_full`, `il_bot`, `dl_bot`, `il_bot_m`, `dl_bot_m`). Before any change HEAD
equals base on all of them and on the existing modes (0.00%). Base Ir: `su_mf` 1,976.8 M,
`sd_mf` 1,977.1 M, `il_mf` 749.7 M, `dl_mf` 736.0 M, `lf_region_mf` 5,892.1 M, `ri_region_mf`
3,944.4 M, `wrap_region_mf` 2,003.6 M (the confined path, about 30× the whole-row `su` 53.8 M,
`lf_region` 68.8 M, `wrap_region` 74.4 M); `lf_full_m` 40.7 M against `lf_full` 40.8 M (213.C1:
partial margins still take the whole-screen push); `il_bot` 39.0 M, `dl_bot` 39.1 M.

- **Scope:** `/tmp/opencode/irdrv213/{base,new}/src` only. Nothing in the repository.
- **What:** modes that reach the changed branches, the same source in both crates:
  - full margins (`?69h`, `CSI 1;<width> s`) with a partial region (`CSI 5;25 r`): `su_mf`,
    `sd_mf`, `il_mf`, `dl_mf`, `lf_region_mf`, `ri_region_mf`, `wrap_region_mf` (autowrap at
    the region bottom);
  - partial margins (`CSI 2;99 s`) with a full-screen region: `lf_full_m`, `wrap_full_m`;
  - the bottom row: `il_bot`, `dl_bot` (`CSI 25;1H`, IL 1 / DL 1, region 5–25, with and
    without margins).
- **Deliverable:** base numbers for every new mode and the existing `il`, `dl`, `su`, `sd`,
  `*_m`, `lf_region`, `ri_region`, `lf_full`, `ascii` modes; recorded in 213.3's Done note.
- **Stop:** report the base numbers.

#### 213.3 — One confinement rule: margins narrower than the screen (177.C1)

**Done (2026-12-22).** The two slice scrolls, `region_wrap_scrolls_whole_rows`,
`shift_placements_for_lines` and `scroll_keeps_row_widths` ask `declrmm_margins_are_partial()`;
the alternate wrap uses the shared slice scroll. New module `declrmm_confinement_tests`
(`lines.rs`): seven tests over both screens and both full-margin forms (unset, `1;width`), all
failing before, and three guards with partial margins. R213.1: the pinned test uses margins
`(1, 2)` with a full-margin twin; `primary_declrmm_column_scroll_keeps_the_cursor_row_width`
(`buffer/mod.rs`) pinned the same old rule and got margins `(1, 4)` and a twin too. Review:
the IL/DL placement test asserted only "moved"; it now asserts the exact row. Callgrind against
`base-a7f8`: the full-margin modes take the whole-row path (`su_mf` −97.5%, `lf_region_mf`
−98.9%, `wrap_region_mf` −96.4%); partial-margin modes within +0.15%; DECLRMM-off modes 0% to
−9.0% (`lf_region`, `su`, `dl`; same behaviour, deterministic Ir, from the simpler predicate);
`ascii`, `lf_full` 0.00%. Timed runs are taken once for the branch in 213.7.

- **Scope:** `freminal-buffer/src/buffer/scroll.rs` (`scroll_slice_up_confined_n`,
  `scroll_slice_down_confined_n`, `region_wrap_scrolls_whole_rows`, the alternate branch of
  `scroll_region_up_for_wrap` and the doc comments of all four), `freminal-buffer/src/buffer/lines.rs`
  (`shift_placements_for_lines`, Q213.2 (a); the comments in `handle_lf` and `handle_ri`'s
  alternate branches that say "when DECLRMM is active"), `freminal-buffer/src/buffer/multicell/mod.rs`
  (`scroll_keeps_row_widths`: confined iff `declrmm_margins_are_partial()`, keeping the
  whole-screen-push exception until 213.4), tests in those files and in
  `freminal-buffer/tests/wide_glyph_wider_than_line.rs` (Q213.1 (a)).
- **What:** every scroll that asks "confined to columns?" asks
  `declrmm_margins_are_partial()`, on both screens. With full margins the scroll is the
  whole-row scroll, with its default-attribute fill (Q213.3 (a)), its join rule and its
  `line_width` moving with the row. The alternate wrap's own `if` collapses into the shared
  function.
- **Tests (each fails before the change, DECLRMM on with full margins unless stated):**
  - primary, region 2–3 of 4 rows: an autowrap at the region bottom marks the landing row
    `ContinueLogicalLine`;
  - primary: LF at the region bottom moves a DECDWL row up with its line, and SU moves it;
  - alternate: LF at the region bottom moves a DECDWL row (the alternate wrap already did);
  - primary and alternate: IL and DL move a sixel placement with the rows;
  - primary, red background set: SU's exposed row has default attributes;
  - guard (passes before and after): the same cases with margins 2–(width−1) stay confined and
    take the erase tag;
  - Q213.1: the existing test with `set_left_right_margins(1, 2)`, plus its full-margin twin.
- **Verification:** `cargo xtask test`; clippy `-D warnings`; vttest goldens unchanged (they run
  in `cargo xtask test`); callgrind against base for every 213.2 mode; the timed set.
- **Prohibitions:** no change to the full-screen fast path (213.4) or to IL/DL on the bottom
  row (213.5); no docs/vt edits (213.6).
- **Stop:** report the hunks, each test and whether it failed before, and the numbers.

#### 213.4 — A full-screen region honours partial margins (213.C1)

**Done (2026-12-22).** New `Buffer::bottom_scroll_feeds_scrollback` (primary, whole-screen
region, margins not partial) replaces the five full-screen tests (`handle_lf`,
`wrap_landing_row`, `advance_row_for_wrap`, `can_line_feed_from_cursor_row`);
`scroll_keeps_row_widths` is `declrmm_margins_are_partial()`. Four tests fail before (LF and
autowrap at the bottom with margins 3–5 on 10×3 against an explicit screen and
`max_scroll_offset() == 0`; two multicell block-scroll cases) and two guards (DECLRMM off,
margins unset, margins full) still push to scrollback. No existing test changed. Callgrind
against `base-a7f8`: `ascii`, `cjk`, `emoji`, `lf_full`, `wrap_full` within ±0.04%;
`lf_full_m` 40.7 M → 8,099.7 M and `wrap_full_m` 61.9 M → 2,737.1 M, by design: those modes now
take the column-confined scroll (`copy_margin_columns`, about 180 Ir per cell, the same per-cell
cost as `su_m` on base) instead of pushing a row. See 213.C3.

- **Scope:** `freminal-buffer/src/buffer/scroll.rs` (one new predicate),
  `freminal-buffer/src/buffer/lines.rs` (`handle_lf`), `freminal-buffer/src/buffer/mod.rs`
  (`wrap_landing_row`, `advance_row_for_wrap`), `freminal-buffer/src/buffer/attach.rs`
  (`can_line_feed_from_cursor_row`), `freminal-buffer/src/buffer/multicell/mod.rs`
  (`scroll_keeps_row_widths`), and their tests.
- **What:** one predicate on `Buffer`, "a scroll at the bottom of this region pushes the top
  row into scrollback": primary screen, full-screen region, and margins not partial. All five
  sites use it instead of their own full-screen test. With partial margins the full-screen
  region takes the region path (`scroll_region_up_primary`, confined), as xterm's
  `scrollInMargins` does: nothing enters scrollback, only the margin columns move, and the
  straddlers are blanked (Task 207's `blank_margin_straddlers`). `scroll_keeps_row_widths`
  becomes `declrmm_margins_are_partial()`.
- **Tests (each fails before):** partial margins 3–5 on a 10×3 primary screen with the full
  region: LF at the bottom row moves only columns 3–5 and leaves `max_scroll_offset` at 0; an
  autowrap at the bottom row does the same and lands at the left margin; a multicell block
  scroll keeps row widths. Guards: full margins, and DECLRMM off, still push to scrollback.
- **Verification:** as 213.3; `lf_full`, `ascii` and `bench_lf_heavy*` are the hot-path gates
  (one more comparison per bottom-row LF).
- **Stop:** as 213.3.

#### 213.5 — IL and DL on the region's bottom row (207.C3)

**Done (2026-12-22).** The four slice primitives clear a one-row slice (`first == last`)
instead of skipping it, so IL and DL on the bottom row clear it with the path's fill (R213.4)
with no change in `insert_lines` / `delete_lines`. 213.C2 checked against xterm `charproc.c`
(`CASE_SU` → `xtermScroll`, `CASE_SD` → `RevScroll`, IND/RI/`WrapLine` → `xtermIndex`): with
`limit == 1` the one row is cleared; freminal skipped it. Fixed here: SU/SD (`t > b`),
`scroll_region_{up,down}_primary` (`t <= b`), the alternate wrap, `wrap_landing_row` and
`can_line_feed_from_cursor_row`; `region_wrap_scrolls_whole_rows` keeps `top < bottom` (it
decides only whether the landing row continues a line, and a cleared one-row region has no row
to continue). The primary one-row LF and wrap with margins unset or full still push to
scrollback. The cleared row keeps its slot's join (`restore_top_slot_join`): xterm keeps the
wrap flag on the line above, which IL/DL on the bottom row do not touch. Eleven new tests (seven
fail before, four guards) plus, in review, `column_scroll_of_a_one_row_slice_clears_its_margin_columns`
(a comment cited it before it existed). Modified: `column_scroll_up_invalid_range_is_noop`
(now `first > last`), `single_row_region_keeps_the_cursor_row_width` (renamed; the row is now
cleared), and the reference helpers of the two n-line equivalence tests. Callgrind against
`base-a7f8`: `il_bot` +3.64%, `dl_bot` +3.35%, `il_bot_m` +53.98%, `dl_bot_m` +53.93% (behaviour
change: these used to do nothing; reported, not gated); `il`, `il_m`, `dl_m`, `sd`, `su_m`,
`sd_m`, `ri_region`, `lf_full`, `wrap_full`, `ascii`, `cjk` within +0.29%; `dl`, `su`,
`lf_region`, `wrap_region` lower. 213.C2 is fixed.

- **Scope:** `freminal-buffer/src/buffer/lines.rs` (`insert_lines`, `delete_lines`) and, if the
  clear is cleaner there, the `first >= last` handling of `scroll_slice_up`, `scroll_slice_down`,
  `scroll_slice_up_columns` and `scroll_slice_down_columns` (`scroll.rs`); tests; the
  `column_scroll_up_invalid_range_is_noop` test (`buffer/mod.rs`) is updated only if the
  primitive changes.
- **What:** IL n and DL n with the cursor on the bottom row clear that row with the path's fill
  (Q213.4): whole row with default attributes, or the margin columns with the erase tag and
  the straddlers blanked. Placements over the cleared cells are deleted, blocks torn by it are
  erased, and the cursor moves to the left margin, as for any IL/DL.
- **213.C2 check first:** on a one-row screen (`Buffer::new(w, 1)`), what xterm's `xtermScroll`
  (SU, LF at the bottom) and `RevScroll` (SD, RI) do with `limit == 1`, against freminal's
  `t >= b` returns. If they differ, the fix is in this subtask (same primitives); if they
  agree, the Done note says so and 213.C2 closes.
- **Tests (each fails before):** IL 1 and DL 1 on the bottom row, DECLRMM off, full margins and
  partial margins; with a red background (default fill on the whole-row path, erase tag on the
  confined one); a placement over the row is deleted. Guards: IL/DL one row above the bottom
  unchanged; SU/SD unchanged.
- **Verification:** as 213.3; `il`, `dl`, `il_m`, `dl_m`, `il_bot`, `dl_bot`.
- **Stop:** as 213.3.

#### 213.6 — Reference entries, changelog and fuzzing

**Done (2026-12-22).** Thirteen entries (`csi-su`, `csi-sd`, `csi-il`, `csi-dl`, `c0-lf`,
`c1-ind`, `c1-ri`, `c1-nel`, `csi-decslrm`, `dec-mode-69`, `dec-mode-7`, `dec-mode-45`,
`apc-kitty-graphics`) state the narrower-than-the-screen rule, the default fill of a whole-row
scroll, the bottom-row clear of IL/DL and the one-row screen; `internal_notes` cite xterm
`xtermScroll`, `scrollInMargins`, `RevScroll`, `ScrnInsertLine` and `ScrnDeleteLine`. There is
no BCE concept page. Fragment `changelog.d/declrmm-full-width-scroll.toml` (fixed, terminal).
`vt check`, `changelog check` and `lint-markdown` clean. Fuzzing: see 213.7.

- **Scope:** `docs/vt/sequences/` entries that state the confinement rule: `csi-su`, `csi-sd`,
  `csi-il`, `csi-dl`, `c1-ind`, `c1-ri`, `c1-nel`, `csi-decslrm`, `dec-mode-69`, `dec-mode-7`,
  `dec-mode-45` (and the BCE concept page if it names the rule);
  `changelog.d/` (one fragment); `fuzz/regressions/` only if a fixed path is not in the corpus.
- **What:** each entry says "with DECLRMM on and margins narrower than the screen" where it
  says "with DECLRMM on" today; IL and DL say the bottom row is cleared. The changelog
  fragment covers: full-width margins scroll whole lines (wrapping, double-width rows and
  images move with them); IL and DL on the bottom row of the region clear it; partial
  margins on a full-screen region no longer push lines into scrollback.
- **Verification:** `cargo xtask vt check`, `cargo xtask changelog check`,
  `cargo xtask lint-markdown`; `fuzz-replay`; a 300 s pinned `multicell_ops` run.
- **Stop:** report the entries changed and the fuzz result.

#### 213.7 — Reviews and full gates

**Done (2026-12-22).** Reviews:

- **Spec conformance** (xterm `xtermScroll`, `scrollInMargins`, `RevScroll`, `InsertLine`,
  `DeleteLine`, `ScrnInsertLine`, `ScrnDeleteLine`): no blocking finding; every path picks
  xterm's scroll. R1–R4, R6–R8 (entry and changelog wording, test gaps) fixed in 213.8; R5 is
  213.C4 (Task 142).
- **Adversarial:** R1 (reflow deleted a blank cleared by IL/DL/SU), R2 (213.C5), R3 (an
  untested `can_line_feed_from_cursor_row`) and nits R4–R9 fixed in 213.8.
- **Re-review of 213.8:** R1 (NEL tested the margins after its carriage return) and R2 (a widen
  from outside the margins stopped wrapping) fixed; R4 is 213.C6 (Task 194). Confirmation pass:
  no blocking or should-fix finding; nits N1 (`MarginColumn` and `cursor_margin_column` back to
  private) and N2 (a NEL case with the left margin at column 1) fixed in `48fa8f25`.

Fuzzing: a 300 s `multicell_ops` run pinned to one core after 213.6 (354,872 runs, cov 10274,
ft 45797, no finding) and another on the final commit (see the task's final report);
`fuzz-replay` all 19 targets ok. No seed added: every fixed path is reached by the existing
corpus through `Buffer` (DECLRMM, DECSLRM, DECSTBM, scrolls, IL/DL, NEL, autowrap).

Timed runs (`buffer_row_bench`, `taskset -c 10`, `setarch -R`, alternating base/HEAD rounds,
CPU PSI `avg10` below 2; medians of rounds 1–4, round 5 dropped at PSI 6.9):
`bench_cursor_ops/cup_then_data_24x80` +1.3%, `bench_lf_heavy_bce` +1.3%,
`bench_region_scroll/{alt_lf,lf,wrap}_at_region_bottom` −3.8%, −4.8%, −2.1%,
`bench_region_scroll_declrmm/*` −1.5% to +0.8%. `bench_lf_heavy/lf_4100_times` is bimodal on
both trees (about 0.82 ms or 3.4 ms per run, independent of the code; 213.C7); eight more
alternating rounds of that ID alone, round 7 dropped at PSI 9.0: base median 3.521 ms, HEAD
3.476 ms (−1.3%). No ID regresses past 15%.

- A spec-conformance review (xterm `xtermScroll`, `scrollInMargins`, `InsertLine`,
  `DeleteLine`, `ScrnInsertLine`, `ScrnDeleteLine`) and an adversarial review of the branch
  diff. Every finding is fixed or becomes a numbered cleanup entry with a home.
- Full gates per the v0.13.4 brief, and the timed set on a quiet machine.

#### 213.8 — Review fixes

**Done (2026-12-22).** A: after a whole-row blank the row below it starts a new logical line
(`scroll_slice_up`: row `last + 1`; `scroll_slice_down`: row `first + 1`, one-row slice
included), and a multi-row scroll down gives row `last + 1` the discarded bottom row's join
(xterm keeps the wrap flag on the line that wraps; `ScrnClearLines` clears it); the join helper
is renamed `set_slot_join`. Four tests fail first, including the reflow repro (the blank line
now survives `set_size(20, 4, 0)`). Declined: by xterm's model the blank exposed at the bottom
of a scroll up would continue the line above; freminal keeps the existing rule that an exposed
blank row starts a new logical line (xterm does not reflow, so the flag has no visible effect
there, and the rule keeps the blank line through a resize). B (213.C5): `handle_lf` and
`handle_ri` skip the scroll when `cursor_margin_column()` is outside, and an autowrap whose
text ran past the right margin to the screen edge (`wrap_starts_outside_margins`) stays on the
cursor's row at the left margin (`xtermIndex` → `CursorDown`, then `set_cur_col(left)`); the
wrap column is threaded through `take_wrap`, `wrap_if_placeable` and the landing prediction.
Tests on both screens fail first; guards pass. One test moved its cursor inside the margins.
C: two attach tests (one-row alternate, one-row primary with partial margins) fail with the
old `can_line_feed_from_cursor_row`. Nits, the spec review's test gaps (all pass already;
they pin behaviour) and the reference-entry and changelog wording done. Callgrind against
`base-a7f8`: text `ascii` +0.50%, `cjk` +0.08%, `emoji` +0.02%, `combining` +0.11%, `decdwl`
+0.07%, `wrap_full` +0.19%, `lf_full` +0.34%; whole-row `il` +1.56%, `sd` +1.28%,
`ri_region` +1.24% (the join fix-up below the blank); `il_bot` +4.33%, `dl_bot` +3.96%,
`il_bot_m` +54.0%, `dl_bot_m` +54.0% (behaviour change: these used to do nothing; reported).
`lf_full_m` −7.1% because its cursor is at column 1, outside margins 2–99, and no longer
scrolls (correct); the new mode `lf_full_mi` (cursor inside) is 42.0 M → 8,101.0 M, about
2.8 k → 540 k per line feed, the B.40 cost.

**Re-review of 213.8 (2026-12-22).** R1: NEL tested the margins after its carriage return
(column 0); it now indexes from the current column and then returns the carriage, as xterm's
`CASE_NEL` (`xtermIndex`, then `CarriageReturn`); a test from inside margins 3–5 and from
outside margins 1–5 fails first. R2: widening the last cell of the bottom row from outside the
margins stopped wrapping; `can_line_feed_from_cursor_row` is true at the region bottom again (a
wrap from outside lands on the same row) and the attach passes the cell's own wrap column to
the landing prediction and the advance, so the widen lands at the left margin as text does
(test fails first). R4 became 213.C6 (Task 194). Callgrind unchanged on the text path.

- **Scope:** `freminal-buffer/src/**` and tests, `docs/vt/sequences/**`,
  `changelog.d/declrmm-full-width-scroll.toml`.
- **What:** every finding of the two 213.7 reviews (listed with dispositions in 213.7's Done
  note): the join of the row below a whole-row blank (adversarial R1, xterm `ScrnClearLines`
  clears the cleared line's wrap flag); index and reverse index with the cursor outside
  narrower margins (213.C5); a test for `can_line_feed_from_cursor_row`; stale comments,
  unreachable guards and weak assertions; the spec review's test gaps; the reference-entry and
  changelog wording (spec R1–R4, R6, R7; adversarial R8).
- **Tests:** each behaviour fix fails first; the gap tests pin existing behaviour.
- **Verification:** the full gates of 213.7; callgrind against `base-a7f8`.

### Cleanup entries (Task 213)

- **213.C1 — a full-screen region ignores partial margins.**
  - **Surface:** found at activation (probe). `handle_lf`'s full-screen fast path,
    `wrap_landing_row`, `advance_row_for_wrap`, `can_line_feed_from_cursor_row` and
    `scroll_keeps_row_widths` test only the region, never the margins.
  - **Impact:** with DECLRMM on, partial margins and no DECSTBM region, LF and autowrap at
    the bottom row scroll every column and push a row into scrollback. xterm moves only the
    margin columns and saves nothing. Pre-existing.
  - **Scope of fix, approach, verification:** 213.4.
  - **Scheduling:** this task, 213.4.
- **213.C2 — a one-row screen's scrolls.**
  - **Surface:** the `t >= b` returns in `scroll_region_up_n`, `scroll_region_down_n` and the
    `first >= last` returns in the scroll primitives.
  - **Impact:** unknown until checked: on a one-row screen SU, SD, LF and RI may differ from
    xterm, which clears (or saves) the one line.
  - **Scope of fix, approach, verification:** 213.5 checks xterm first and fixes it there if
    it differs.
  - **Scheduling:** this task, 213.5. **Fixed in 213.5:** xterm clears the row; freminal now
    does too.

- **213.C3 — the column-confined scroll costs about 180 Ir per cell.**
  - **Surface:** `Buffer::copy_margin_columns` (`scroll.rs`), found measuring 213.4. Profile
    of `lf_full_m`: 98% of the run is `copy_margin_columns`, a third of it building a
    `Vec<Cell>` per row.
  - **Impact:** every scroll with DECLRMM margins narrower than the screen pays it (SU/SD,
    IL/DL, LF/RI and wraps at the region edge); since 213.4 that includes a full-screen region
    with partial margins, which used to push a row (wrongly) for about 2.7 k Ir. On 100×30 one
    confined LF is about 540 k Ir. Pre-existing; only programs that set `?69` with narrower
    margins see it.
  - **Scope of fix:** `copy_margin_columns` and its callers in `scroll.rs`; no behaviour change.
  - **Approach:** move the cells of each row in place (a slice rotate or a copy within the
    row) instead of collecting them, keeping the straddler and placement handling.
  - **Verification:** `su_m`, `sd_m`, `il_m`, `dl_m`, `lf_full_m` Ir and
    `bench_region_scroll_declrmm`; the existing confinement tests unchanged.
  - **Scheduling:** a performance item outside this correctness task: `FUTURE_PLANS.md`
    B.40 (added on this branch, 2026-12-22, at the orchestrator's direction), with the
    measured numbers, trigger and scope.

- **213.C4 — SU and a top-anchored region do not save to scrollback; xterm can.**
  - **Surface:** spec review R5. `scroll_region_up_n` and the region scroll rotate rows and
    never push; only LF/IND/wrap on a full-screen region whose margins do not confine the
    scroll push (`bottom_scroll_feeds_scrollback`).
  - **Impact:** xterm with a scrollbar (`scroll_all_lines` = `scrollWidget && !whichBuf &&
    top_marg == 0`, `util.c`) saves lines scrolled off by SU, and lines scrolled from a region
    anchored at the top, into the scrollback; freminal discards them. Pre-existing, and what
    kitty's unscroll (`CSI Ps + T`) can bring back depends on it.
  - **Scope of fix:** a decision first (save or not, and for which operations), then
    `scroll_region_up_n` / `scroll_region_up_primary`.
  - **Approach:** decide against kitty's behaviour for SU and its unscroll spec, which defines
    what returns from the scrollback; 213.8 documents the current difference in the SU and IND
    entries meanwhile.
  - **Verification:** per the decision; unscroll's tests.
  - **Scheduling:** Task 142 (unscroll), next-but-one in Lane A, which must settle what SU puts
    in the scrollback.
- **213.C5 — index and reverse index scroll with the cursor outside narrower margins.**
  - **Surface:** adversarial review R2. `handle_lf` (both screens), `handle_ri` and the
    autowrap scroll do not test the cursor column.
  - **Impact:** xterm's `xtermIndex` and `RevIndex` (`cursor.c`) only move the cursor when
    DECLRMM is on and the cursor column is outside the margins. freminal scrolls the margin
    columns. Pre-existing for partial regions; 213.4 sends the full-screen region down the same
    path.
  - **Scope of fix, approach, verification:** 213.8 (item B): gate the scroll on
    `cursor_margin_column()`, tests from the review's repros.
  - **Scheduling:** this task, 213.8.

- **213.C6 — on a DECDWL row the wrap column is the halved margin, not xterm's last column.**
  - **Surface:** 213.8 re-review R4. On a double-width row, freminal wraps text at the halved
    wrap column derived from the right margin. xterm's `dotext` runs the text to `last_col`; when
    that is past `rgt_marg`, the wrap starts outside the margins and `xtermIndex` does not
    scroll.
  - **Impact:** with DECLRMM on, partial margins and a DECDWL bottom row whose cursor sits
    between the halved edge and the right margin, freminal scrolls the margin columns where
    xterm does not. Pre-existing (the DECDWL wrap column); rare.
  - **Scope of fix:** the wrap column of a double-width row (`wrap_bounds_at` and the halving
    in `insert_text`), then `wrap_starts_outside_margins` follows.
  - **Approach:** derive the double-width wrap column as xterm does (`last_col` from the line's
    width, not the margin) and check the margin test against it.
  - **Verification:** a DECDWL bottom-row test against xterm's result; the `decdwl` callgrind
    mode.
  - **Scheduling:** Task 194 (pending-wrap cursor state), next in Lane A, which reworks where
    the wrap column and the pending wrap sit.

- **213.C7 — `bench_lf_heavy/lf_4100_times` is bimodal.**
  - **Surface:** found in 213.7's timed runs. On the base tree and on HEAD alike a run lands at
    about 0.82 ms or about 3.4 ms (4×), whichever the run hits, with the code unchanged;
    `bench_lf_heavy_bce`, the same workload with a background colour, is stable at 0.85 ms.
  - **Impact:** a median over a few rounds can show a large swing with no code change, so the
    ID cannot gate on its own. Pre-existing; a measurement problem, not a code regression
    (callgrind `lf_full` is flat).
  - **Scope of fix:** the benchmark (`freminal-buffer/benches/buffer_row_bench.rs`,
    `bench_lf_heavy`), possibly its setup (`iter_batched` with `SmallInput` and a fresh
    `Buffer::new(80, 24)` growing to 4,100 rows).
  - **Approach:** find which mode is the outlier (allocator growth, page faults or transparent
    huge pages on the row store's growth are the first suspects; compare with
    `bench_lf_heavy_bce`), then make the setup deterministic, for example by reserving or by
    `LargeInput`.
  - **Verification:** ten alternating runs land in one mode.
  - **Scheduling:** Task 194 (next in Lane A), whose line-feed and wrap changes gate on this
    ID; fix it before relying on it there.
- **213.C8 — a resize panics on a scrolled-off block whose lower rows are compressed.**
  - **Surface:** two `terminal_state` crashes from the nightly fuzz run (issue #690), first
    reported against this branch. Both panic in `Row::cells_vec_mut`'s "mutable read of a row
    whose content is evicted to a compressed block" assertion, from the resize's
    `erase_blocks_that_do_not_fit` → `blank_run_and_block` → `Row::blank_block_row`. The same
    inputs panic identically on `main` at `a7f8e091`: the bug predates this task, which does not
    touch that code.
  - **Impact:** a block whose top row has scrolled into scrollback may have lost its lower rows
    to a scroll (the fuzz oracle's "straddles history" case). When a resize makes that block too
    big, the erase decompresses the rows that hold block cells, then walks the block's whole
    original span, and a row in it that no longer holds the block may still be compressed. Debug
    and fuzz builds panic on the assertion; a release build compiles it out.
  - **Scope of fix:** `blank_run_and_block` in `freminal-buffer/src/buffer/multicell/resize.rs`.
  - **Approach:** skip rows of the span with no block mark: they hold no block cell, so
    `blank_block_row` had nothing to change on them, and every marked row is already
    decompressed by the caller. The other caller, `erase_blocks_continuing_into_row`, runs only
    on the alternate screen, which never compresses.
  - **Verification:** the two inputs, minimized, committed as
    `fuzz/regressions/terminal_state/resize-erases-scrolled-off-block-over-compressed-rows` and
    `…/resize-erases-tall-scrolled-off-block-over-compressed-rows`; the unit test
    `a_resize_erases_a_scrolled_off_block_whose_lower_rows_are_compressed` (a 3-row block whose
    top row is live and whose lower rows are blank and compressed, then a height of 2), which
    panics without the fix; `fuzz-replay`.
  - **Status:** fixed on this branch (2026-12-22). Off the benchmarked paths (a `#[cold]`
    function reached only on a resize of a buffer holding a block), so no Ir re-check.

### Cross-lane notes (Task 213)

- **Task 194 (Lane A, next):** pending wrap at the right margin interacts with the wrap paths
  213.3, 213.4 and 213.8 change (`wrap_landing_row`, `advance_row_for_wrap`, the source wrap
  column of `wrap_starts_outside_margins`); 194 starts from them and owns 213.C6.
- **Task 142 (unscroll, `CSI + T`):** pulls lines back from scrollback; 213.4 changes when
  lines enter scrollback (never with partial margins), which 142's tests should assume. 142
  owns 213.C4 (whether SU saves to the scrollback).
- **Task 143 (DECCARA):** unaffected; rectangles do not scroll.

---

## Task 214 — OS Dark-Mode Preference as a Domain Enum (stub, v0.13.4)

**Goal.** Carry the OS light/dark preference as a named enum everywhere it is stored or passed,
not as a `bool`. Added on 2026-12-21 (maintainer) from v0.13.2 entry 183.C13. Lane D.

**Evidence.** `ThemeConfig::active_slug(&self, os_is_dark: bool)`
(`freminal-common/src/config.rs`), `PerWindowState.os_dark_mode`, `SettingsModal.os_dark_mode`
and its public methods, and `VisualPreview::from_config` carry the preference as a `bool`
across about ten GUI files, contrary to `freminal-state-representation` (a bool parameter, and
state crossing a crate boundary). The seams already convert to and from `ColorScheme` where the
value meets DECRPM `?2031` reporting.

**Approach.** Read the preference once as `ColorScheme` (or a dedicated enum, if `ColorScheme`'s
meaning does not fit) from `ctx.theme()` in `app_impl.rs`, and change every stored or passed
value and `active_slug` to take it. About 110 lines in ten GUI files plus `config.rs` and its
tests. No behaviour change.

**Verification.** Existing theme, preview and `?2031` tests pass unchanged; `active_slug` tests
take the enum. `cargo xtask test`, clippy.

Decomposed at activation.

---

## Task 215 — Keep a Scrolled-Back View Through Output and a Resize Redraw (stub, v0.13.4)

**Goal.** A user scrolled back in the primary screen's history stays where they are when output
arrives, including the prompt redraw a shell does after a resize. Added on 2026-12-21
(maintainer) from v0.13.2 entry 177.C3. Lane D.

**Ruling R215.1 (maintainer, 2026-12-21).** Output, including a shell's SIGWINCH redraw, does
not move a scrolled-back view; the user stays where they are.

**Evidence.** `TerminalEmulator::handle_incoming_data`
(`freminal-terminal-emulator/src/interface.rs`) resets the scroll offset to 0 on any output
(pinned by `handle_incoming_data_resets_scroll_offset`). bash (readline) and zsh (zle) redraw the
prompt on SIGWINCH, so at an interactive prompt the scroll offset that reflow translates through a
resize lasts one PTY read. The resize half of the symptom (a scrolled-back view jumping on a
width change) was fixed in v0.13.2 only while the foreground program prints nothing after the
resize.

**Seams and questions for activation.**

- Who owns the offset: the scroll offset is GUI `ViewState` sent to the PTY thread. Decide
  whether the reset moves out of `handle_incoming_data` entirely or becomes conditional (offset
  0 keeps following the live bottom).
- Anchor stability: while output arrives and scrollback evicts, the view must stay on the same
  content, so the offset is held as a logical row (`RowNumber`), not a distance from the bottom,
  and translated through eviction and `ReflowRemap` on a resize (`freminal-row-addressing`).
  Check the existing scroll anchors (selection, search, command-block navigation) for the same
  rule, and what happens when the anchored row itself is evicted.
- What returns the view to the bottom: typing, a paste, an explicit scroll to the end, the
  `scroll_to_bottom`-style bindings; and whether the alternate screen is unaffected (it has no
  scrollback).
- How the user sees that new output arrived while scrolled back (an indicator, or none).
- Interaction with Task 211 and mouse reporting (a scrolled-back view with mouse reporting on).

**Verification.** Tests that a scrolled-back view stays on the same logical row through output,
through eviction, and through a width-changing resize followed by output; a manual check in a
real bash and zsh at a prompt (needs the desktop).

Decomposed at activation.

---

## Task 220 — Line-Size Controls With Left/Right Margins (stub, v0.13.4)

**Goal.** `ESC#3`, `ESC#4`, `ESC#5` and `ESC#6` do nothing while left/right margin mode
(DECLRMM, `?69`) is set, as in xterm. Added on 2026-12-22 by maintainer ruling R194.9, from
Task 194's cleanup entry 194.C5. Lane A, after 193.

**Problem.** xterm's `xterm_DECDHL`, `xterm_DECSWL` and `xterm_DECDWL` (`doublechr.c`) all go
through `repaint_line`, which changes nothing when `IsLeftRightMode(xw)` is true. freminal's
`Buffer::set_cursor_line_width` changes the line's size under DECLRMM too. The double-size
line with margins behaviour Task 194 ported from xterm's `dotext` (213.C6, 194.5) stays
reachable either way, through a line made double before DECLRMM was set.

**Scope.** `set_cursor_line_width` (`freminal-buffer/src/buffer/cursor.rs`) or the handler arm
for the four controls; the `esc-decdwl`, `esc-decdhl-top`, `esc-decdhl-bottom` and
`esc-decswl` entries under `docs/vt/sequences/`; a changelog fragment; tests, vttest goldens
and fuzz seeds (`fuzz/seeds/terminal_state/decdwl_bottom_row_with_margins`, the `multicell_ops`
line-width op under `?69`) that make a line double under DECLRMM.

**Open at activation.** Whether any golden or seed changes meaning, and whether the
`multicell_ops` oracle needs a rule for it.

**Verification.** A test per control under DECLRMM, each failing first; the existing
double-size tests that set the size before DECLRMM unchanged.

Decomposed at activation.

---

## Unicode 18 (out of scope)

Issue #626 (Unicode 18) and `unicode-segmentation` 1.14, which moves to Unicode 18, stay out of
v0.13.4. The gate in `freminal-unicode-tables` is the **published** text-sizing spec page at
sw.kovidgoyal.net, which tracks kitty releases. On 2026-12-21 it still says the algorithm is
"based on Unicode version 17", so the gate is unmet. Only kitty's master source names Unicode
18 (with its spacing-marks change), and kitty's latest release, v0.51.1, predates both. The
plan: when the published page names Unicode 18, run the skill's upgrade procedure, treating the spacing-marks change as a
rule change (a design change, not a data refresh), and raise the tables and
`unicode-segmentation` together. Until then the `renovate.json` hold on `unicode-segmentation`
stays.

---

## Kitty 1.0 watch (TENTATIVE; gated on kitty tagging 1.0)

kitty's master branch (changelog section `1.0.0 [future]`, 2026-12) adds protocols and
protocol changes that are in no tagged release. The v0.13.x goal is "current, stable", so
these are recorded here as TENTATIVE stubs (maintainer, 2026-12-18) and activated only when
kitty tags 1.0. At that point each spec is re-read in full: master text may still change.
Changes to protocols that already have a task are recorded on that task's stub, marked
"unreleased".

### Task 190 — Kitty 1.0 Input Protocols (stub, TENTATIVE)

- Detailed mouse events (mode `?5523`), keyboard flag `0b100000` (event serials, a fourth
  `CSI u` field), the open-url protocol, and smooth scrolling (`OSC 2254` regions).
- They share event serials, so they are built together.
- If `?5523` ships, it joins the bare XTSAVE set (R141.1).
- Depends on Tasks 128, 129, 130, 141.

### Task 191 — Kitty 1.0 Text and Rendering (stub, TENTATIVE)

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

### Task 192 — Kitty 1.0 Small Additions (stub, TENTATIVE)

- OSC 5524 (XDG activation tokens): on Wayland it needs a winit activation request;
  elsewhere it replies unsupported.
- Graphics `a=r` (read with a token): the terminal decides who gets a token, so freminal can
  truthfully issue none and answer `EPERM`.
- The drag-and-drop `T=` (symlink target type, advertised as `T=1` in the `t=q` reply) and
  `o=` (action on drag finished) keys fold into Task 105.
