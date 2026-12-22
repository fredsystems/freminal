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

| Lane | Area               | Order                       | Note                                               |
| ---- | ------------------ | --------------------------- | -------------------------------------------------- |
| A    | Buffer correctness | 207 → 194 → 142 → 143 → 193 | Strictly sequential                                |
| B    | PTY                | 199                         | Also closes 197.C3 and 102.C42                     |
| C    | Parser and render  | 196 → 144 → 200             | 200 waits for Lane A's 194                         |
| D    | GUI and policy     | 203 → 202 → 201 → 180       | 180 last: it rewrites the strip                    |
| E    | Shell integration  | 145 → 181 → 211             | One editor for the shell scripts                   |
| F    | Infrastructure     | 208, 209, 210               | 209 before Lane D reaches 202; 208 with maintainer |
| —    | Blocked            | 105, 189                    | Windowing stack; see the stubs                     |

Why each lane is ordered as it is:

- **Lane A.** Task 207 turns on the `multicell_ops` fuzz target's wide-glyph check, so every
  later buffer change is tested against it. Task 194's ICH and DCH work (195.C9) overlaps
  207's ICH and DCH fixes. Tasks 142 and 143 add new buffer operations, so they should obey
  207's and 194's invariants from the start rather than be retrofitted. Task 193 sweeps every
  place a cluster id can live, including anything the earlier tasks add, so it goes last.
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
- **Lane E.** Task 181's mechanism may be a shell-integration hook. Running it after Task 145
  keeps the shell scripts with one editor. Task 211 builds on the command-block model Task 145
  changes.
- **Lane F.** The three tasks share no code and may run in any order, except that Task 209
  lands before Lane D reaches Task 202. Task 208 runs in a dedicated session with the
  maintainer, who owns the cache and its secret.
- **Across lanes.** Tasks 203 (Lane D) and 211 (Lane E) both edit
  `freminal/src/gui/terminal/input.rs`: expect a merge conflict in the file, not in the logic.
- **Blocked.** Tasks 105 and 189 wait on winit; neither has an approved FFI route.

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
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | In progress | 197                                |
| 200 | SGR Decoration Completion                 | v0.13.4   | L     | Stub        | 104, 140                           |
| 201 | Program-Status Attention                  | v0.13.4   | M     | Stub        | 76, 186                            |
| 202 | Kitty File Transmission Consent           | v0.13.4   | M     | Stub        | 133, 146, 148, 187                 |
| 203 | Triple-Click Line Selection on Wide Words | v0.13.4   | S     | Stub        | 104                                |
| 207 | Wide-Glyph Integrity Across Buffer Ops    | v0.13.4   | L     | Stub        | 104, 195                           |
| 190 | Kitty 1.0 Input Protocols                 | v0.13.4   | L     | Tentative   | kitty 1.0; 128–130, 141            |
| 191 | Kitty 1.0 Text and Rendering              | v0.13.4   | XL    | Tentative   | kitty 1.0; 104                     |
| 192 | Kitty 1.0 Small Additions                 | v0.13.4   | M     | Tentative   | kitty 1.0; 105, 135                |
| 193 | Cluster and Block-Text Reclamation        | v0.13.4   | L     | Stub        | 104                                |
| 194 | Pending-Wrap Cursor State                 | v0.13.4   | M     | Stub        | 104                                |
| 196 | OSC Parser Bulk Terminator Scan           | v0.13.4   | M     | Stub        | 102                                |
| 208 | Nix Binary Cache (Cachix)                 | v0.13.4   | S     | Stub        | None                               |
| 209 | Website Config Reference (freminal side)  | v0.13.4   | M     | Stub        | 19                                 |
| 210 | FREC Compression                          | v0.13.4   | M     | Stub        | 59                                 |
| 211 | Click to Move the Cursor at a Prompt      | v0.13.4   | M     | Stub        | 145                                |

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

**Absorbs 136 D4 follow-up (user ruling 2026-12-06).** Task 136.16 makes freminal follow
kitty's `background_opacity` rule: below full opacity only default-background cells are
translucent and every other background is opaque, with the base fill drawn only under
default-background cells and outside the grid. kitty's exception list,
`transparent_background_colors` (each colour translucent at its own `@alpha`, settable through
OSC 21 `transparent_background_colorN`), is added here, on top of 136.16's per-cell base fill.
Re-check the R18 note above against 136.16's per-cell fill before deciding on `blend_func`.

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

## Task 194 — Pending-Wrap Cursor State (stub, v0.13.4)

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

**Open questions (decide at activation).**

- Whether saved-cursor state (DECSC) carries the pending wrap, as xterm's does.
- Whether the reverse-wrap modes (`?45`, `?1045`) need changes once the state is explicit.
- Benchmarks: the text insert path and the cursor ops rows (`freminal-bench-table`).

---

## Task 199 — Wakeable PTY Reader (v0.13.4; activated 2026-12-21)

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

### Activation (2026-12-21)

Lane B, worktree `freminal-199`, branch `task-199/wakeable-pty-reader` from `main` at
`60bc2fd2`. Decomposed against that code. Implementation waits for the rulings on Q199.1–Q199.5.

**Premises checked against the code.** All hold.

- The reader thread (`freminal-pty-read-<id>`, `io/pty.rs` `run_terminal`) reads a dup of the
  master taken with `try_clone_reader_termios` and blocks in `read()`. The writer thread owns
  `pair.master` and a second dup from `take_writer`. No other code holds a master descriptor.
  The master and slave are close-on-exec (`portable-pty` `openpty`), and a spawned child marks
  every inherited descriptor above stderr close-on-exec, so other panes' children do not keep a
  master open.
- Task 197's signals are as the stub says: `send_hangup` sends `SIGHUP` and `SIGCONT` to the
  foreground group (when it is not the child's) and to the child, and `kill_unless_reaped`
  sends `SIGKILL` after `HANGUP_GRACE` (5 s). They are sent while the master is still open.
- After the pane closes, the reader discards output until the child is reaped
  (`ReaderDelivery::Draining`, `ChildTeardown::child_reaped`). That is its only exit apart
  from end of file, a read error or an anomalous send failure.
- Windows: `end_child_on_close` only records the close (`ChildTeardown::pane_closed`), and
  dropping the master closes the pseudoconsole. Nothing here changes it.
- nix 0.32 (the workspace pin) has `waitid` only on Linux, Android and FreeBSD. Its `event`
  feature provides a safe `Kqueue::kevent`, `EventFilter::EVFILT_PROC` and
  `FilterFlag::NOTE_EXIT` on Apple targets (`nix-0.32.0/src/sys/event.rs`). `event` also turns
  on nix's `poll` feature. The emulator currently enables `fs`, `hostname`, `mman`, `process`,
  `signal`, `term` and `user`.
- 102.C42: both `PaneExitPolicy::Close` returns in `spawn_pty_consumer_thread`
  (`freminal/src/gui/pty.rs`, the read-closed branch and the child-exit branch) return without
  storing `reader_shutdown`. Only `InputOutcome::Closed` stores it. Recon also found that the two
  `PaneExitPolicy::Hold` branches drop the receiver (`pty_read_rx = never()`) without storing
  it. See 199.C1.
- No unsafe code is needed. The vendored `filedescriptor` crate already has a safe `poll` and a
  close-on-exec `Pipe`. Its `poll` uses `select(2)` on macOS, because macOS `poll(2)` does not
  support devices (macOS `poll(2)` man page, BUGS). nix's kqueue API is safe.
- Sandbox: `nix build .#freminal` runs the test suite in the build sandbox on Linux and macOS
  (`.github/workflows/ci.yml`, "Nix package"). The real-PTY tests in `pane_teardown.rs`
  already run there with `/bin/sh` and `bash`. Every new test follows the same rules: no
  `HOME`, no setuid, no `/proc` outside `cfg(target_os = "linux")`, temporary files under
  `tempfile`, and no `nohup` binary (it writes `nohup.out` to the working directory or `HOME`).
  `trap '' HUP` ignores `SIGHUP` the same way.

**Specification.** POSIX `close()`: the last close of a pseudo-terminal master sends `SIGHUP`
to the controlling process of the slave. POSIX General Terminal Interface, "Modem Disconnect":
after a hangup, reads from the terminal return 0 (end of file) and writes fail with `EIO`.
Linux (`pty_close` → `tty_vhangup`) and macOS (`ptcclose` → the line discipline's modem-close
path) behave this way. On Linux the kernel signals only the session leader. The leader's
foreground group is signalled when the leader exits (`disassociate_ctty`), so a leader that
blocks `SIGHUP` (`su`) still needs freminal's foreground-group signal. The tests check these
facts; nothing is assumed.

**Design (decided here, subject to the questions).**

- *Wake.* A close-on-exec pipe from `filedescriptor::Pipe`, made in `run_terminal`. The reader
  owns the read end and waits with `filedescriptor::poll` (no timeout) on two descriptors: its
  master dup and the pipe. The writer thread wakes it by dropping the write end, so no byte is
  written and a writer thread that unwinds still wakes the reader. If both descriptors are
  ready, the wake wins: the pane is closed and its output is discarded anyway. `EINTR` retries.
  An idle pane blocks in `poll` with no timeout, so it uses no CPU.
- *Fallback.* If the readiness check fails for any other reason, the reader reports that once,
  logs it at `warn` with no payload, and goes back to today's blocking read for the rest of the
  pane. Today's drain-until-reaped and Task 197's signals then still end the child. On macOS
  this happens only for a descriptor at or above `FD_SETSIZE` (1024), which the default
  256-descriptor limit makes rare.
- *Order on close (Unix).* The writer loop ends. The writer is dropped and the foreground group
  is read from the master. `ChildTeardown` moves a running child to `HungUp` (so its exit is
  logged as freminal's). Then, outside the lock, the line is closed: wake the reader, wait
  until it has released its master dup (or reported the fallback), and drop the master. That
  is the last close, and the kernel hangs the line up. Only then, under the lock and only if
  the child has not been reaped, do Task 197's signals go out, followed by the grace wait.
  Closing the line before signalling means a child that writes in its `SIGHUP` handler gets
  `EIO` instead of blocking, so the reader no longer has to drain after the close.
- *Reader after close.* With the consumer gone (`reader_shutdown` set), the reader discards
  output until it is woken, not until the child is reaped. That covers a background job still
  writing after the child exits (102.C42).
- *macOS reap (197.C3).* `wait_for_exit_without_reaping` gets a kqueue branch: register
  `EVFILT_PROC` with `NOTE_EXIT` for the pid (`EV_ADD`) and block in `kevent` for the event.
  An `EV_ERROR` event or `Err` with `ESRCH` means the child has already exited. Only the
  watcher reaps, so the child is still a zombie and the function returns `true`. `EINTR`
  retries. Any other error returns `false`, which keeps today's reap-first path.

**Questions for the maintainer.**

- **Q199.1 — Do Task 197's explicit signals stay?** With a real hangup, the kernel sends the
  session leader `SIGHUP`, and a job that ignores it gets end of file or `EIO` when it next
  uses the terminal.
  - (A) Keep all of them: the foreground-group and child `SIGHUP` and `SIGCONT`, and `SIGKILL`
    of the child after 5 s. Send them after the hangup instead of before it.
  - (B) Keep the `SIGHUP` and `SIGCONT`, and drop `SIGKILL`. That matches Alacritty and xterm,
    which do not escalate (`DESIGN_DECISIONS.md`, Task 197). A child that ignores `SIGHUP` and
    never touches the terminal then outlives its pane, and so does its child-watcher thread.
  - (C) Drop all of them. This breaks the `su` case: the leader blocks `SIGHUP`, and the
    foreground group is signalled only when the leader exits.
  - **Recommendation: (A).** The foreground-group signal is still required (C fails it), and
    `SIGKILL` reaches only freminal's own child, which the user has closed. Task 197's
    behaviour and tests stay as they are, and only the order changes.
- **Q199.2 — The wake mechanism.**
  - (A) A self-pipe from the vendored `filedescriptor` crate, woken by dropping its write end,
    waited on with `filedescriptor::poll`. It works on Linux, macOS and the BSDs, needs no new
    `unsafe` and no new third-party dependency (the emulator gains a dependency on the
    vendored `filedescriptor`), and uses `select(2)` on macOS, where `poll(2)` does not work on
    a pty. It needs the fallback above for a descriptor at or above `FD_SETSIZE` on macOS.
  - (B) `eventfd` (nix `eventfd`). It exists only on Linux, Android and FreeBSD, so (A) is
    needed anyway on macOS. It also needs nix's `poll` feature, and nix's `poll(2)` wrapper
    cannot be used on macOS.
  - (C) Interrupting the blocked `read()` with a signal sent to the reader thread. That needs
    a signal handler (`unsafe`), is racy (the signal can arrive just before `read()`), and
    changes process-wide signal state.
  - (D) A kqueue `EVFILT_READ` on macOS. libuv falls back to `select` for terminal devices on
    macOS because kqueue does not support them, so this is not reliable.
  - **Recommendation: (A), with the fallback.** The alternative to the fallback is to fail the
    pane's spawn when the descriptor is out of range, and a pane that cannot be woken is
    better than no pane.
- **Q199.3 — nix's `event` feature, and on which platforms.**
  - (A) Turn on `event` for the emulator's Unix nix dependency and use kqueue on macOS only.
    The module exists only on BSD-family targets, so Linux and Windows build nothing new.
  - (B) As (A), and also use kqueue on OpenBSD, NetBSD and DragonFly, which have the same gap
    (nix has no `waitid` there). freminal has no CI on them, so that code would be compiled and
    tested nowhere.
  - (C) Raw `libc::kqueue` / `kevent`. This needs `unsafe`, which is not approved.
  - (D) A separate kqueue crate: a new third-party dependency for a few lines nix already has.
  - **Recommendation: (A).** The other BSDs keep today's reap-first behaviour, with the gap
    stated in the code comment, as it is today. Code that nothing compiles is not added.
- **Q199.4 — A held pane and a job that outlives its child (199.C1).** With `[shell]`
  hold-on-exit, a held pane drops its read receiver when the child exits, without storing
  `reader_shutdown`. The reader's next send then fails as `Anomalous` (an `error!` log) and the
  reader returns. Its master dup closes, but the writer still holds the master, so a
  background job still writing blocks once the terminal's buffer is full, until the pane
  closes.
  - (A) Store `reader_shutdown` before both `Hold` branches drop the receiver. The reader then
    discards the job's output until the pane closes and is woken. No error log, and the job
    keeps running.
  - (B) Keep showing the job's output under the `[process exited]` line. That changes what a
    held pane shows, which hold-on-exit does not specify.
  - (C) Leave the behaviour as it is (the job blocks) and only lower the log level.
  - **Recommendation: (A).** It matches the close path, keeps a background job from blocking
    without warning, and removes the false error.
- **Q199.5 — A desktop parity run for the reader's extra system call.** The reader now makes
  one `poll` (on macOS, `select`) before each read of up to 4 KiB. No existing benchmark
  covers the reader thread. 199.1 adds a pipe-level micro-benchmark, and the callgrind gate
  covers the rest. A matched `flood` run with the parity harness (`Documents/PROFILING.md`)
  would measure it end to end, and that needs the maintainer at the desktop.
  - (A) Run one matched `flood` capture on `main` and on the branch before the PR.
  - (B) The micro-benchmark and callgrind only.
  - **Recommendation: (A).** The reader handles every byte of output, and only the desktop
    harness measures the whole path.

**Rulings (maintainer, 2026-12-21).** Every question was ruled as recommended.

- **R199.1 = (A).** All of Task 197's signals stay, sent after the hangup.
- **R199.2 = (A).** A `filedescriptor` self-pipe and `filedescriptor::poll` (`select` on
  macOS). A descriptor at or above `FD_SETSIZE` falls back to the blocking read.
- **R199.3 = (A).** nix's `event` feature, with kqueue on macOS only.
- **R199.4 = (A).** A held pane stores `reader_shutdown`, and the reader discards the job's
  output until the pane closes.
- **R199.5 = (A).** A desktop parity `flood` run on `main` and on the branch, arranged by the
  orchestrator with the maintainer. The lane prepares the commands and does not start it.
  *Amended 2026-12-21 (maintainer):* the `flood` run is off the merge path. Task 199 merges
  on the callgrind gate plus timed runs on a quiet machine, arranged by the orchestrator. The
  `flood` run moves to the maintainer's checklist, comparing the commit before 199's merge with
  the one after.

**Execution.** The subtasks run strictly in order on one branch. 199.6 is independent of
199.2–199.5, but it edits `pane_teardown.rs` and so follows them. Each subtask leaves
`cargo xtask test` green and gets its own benchmark gate before the next one starts.

Common verification for every implementation subtask, run from the worktree through
`nix develop . --command`: `cargo xtask test`,
`cargo clippy --workspace --all-targets --all-features -- -D warnings`,
`cargo fmt --all -- --check`, `cargo machete`, `cargo xtask check-windows`,
`cargo xtask check-macos`, and `cargo xtask check-docs`. "Gate" means callgrind instruction
counts for the named benchmarks against `main` at `60bc2fd2` (over +2% must be explained, over
5% is a stop), plus timed runs under `taskset -c 10` and `setarch -R` with PSI `some avg10`
below 2.00.

#### 199.1 — Benchmark the reader's wait before changing it

Scope: `filedescriptor/benches/pipe_io.rs`, `filedescriptor/vendored.md`,
`.opencode/skills/freminal-bench-table/SKILL.md` (the `pipe_io` table).

What: add the ID `pipe_io/poll_read_4x4k` beside `write_read_4x4k`. It does the same four
4 KiB write and read rounds, but each read is preceded by `filedescriptor::poll` with no
timeout on two `pollfd`s: the data pipe's read end (`POLLIN`) and a second, idle pipe's read
end standing in for the wake pipe. The bench asserts that the data descriptor's `revents` has
`POLLIN` before reading. Add the row to the skill's `pipe_io` table and a numbered
`vendored.md` entry (a bench-only change, no version bump).

Deliverable: the bench, compiled and run. Record both IDs' timings (three alternated direct
runs) and the per-round difference in the subtask's Done note. That difference is the
reader's added cost per read.

Verification: the common list, plus `cargo bench -p filedescriptor pipe_io` and
`cargo bench --no-run --all`.

Prohibitions: no change to `filedescriptor/src/`, no other bench.

Stop: report the numbers and await review.

Done (2026-12-21). `pipe_io/poll_read_4x4k` was added, Unix only. Three alternated pinned runs
(`taskset -c 10 setarch -R`): `write_read_4x4k` took 1.82, 1.55 and 1.54 µs, and
`poll_read_4x4k` took 3.65, 3.37 and 3.61 µs. The wait therefore adds 0.46–0.52 µs per read of
up to 4 KiB.

#### 199.2 — `portable-pty`: the reader exposes its descriptor

Scope: `portable-pty/src/lib.rs`, `portable-pty/src/unix.rs`, `portable-pty/Cargo.toml`,
`portable-pty/vendored.md`, `Cargo.lock`.

What: add a Unix-only provided method to `PtyReader`,
`fn as_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>>`, which returns `None` by default.
`PtyFd` overrides it with `Some(self.0.as_fd())`. `serial.rs` and Windows keep the default
(Windows has no such method). Bump `portable-pty` to 0.11.0 (a public API addition) and add
the numbered `vendored.md` entry.

Deliverable: a unit test in `unix.rs` that opens a pty, takes `try_clone_reader_termios`,
writes to the slave, and checks that `filedescriptor::poll` on `as_fd()` reports `POLLIN`.
`filedescriptor` is already a dependency of `portable-pty`.

Verification: the common list. No gate (no hot-path change).

Prohibitions: no other `portable-pty` change, no `#[allow]`, no `unsafe`.

Stop: report and await review.

Done (2026-12-21). `portable-pty` is now 0.11.0, with `vendored.md` item 30. The test
`the_reader_descriptor_polls_readable_when_the_slave_writes` fails when `as_fd` returns `None`.
`nix build .#freminal` passes. The sandbox runs the tests of the package's own crates, and
`portable-pty`'s tests run under `cargo xtask test`.

#### 199.3 — `ChildTeardown::hang_up` closes the line before it signals

Scope: `freminal-terminal-emulator/src/io/pane_teardown.rs`,
`freminal-terminal-emulator/src/io/pty.rs` (`end_child_on_close` and its two call sites only).

What: `hang_up(&self, child, foreground, grace, close_line: impl FnOnce()) -> HangupOutcome`
(Unix). Under the lock it calls `close` (Running → `HungUp`) and records whether the child was
running, then releases the lock. It then always runs `close_line` outside the lock. If the
child was not running it returns `NotNeeded`. Otherwise it locks again. If the child was reaped
meanwhile it returns `Exited` without signalling. If not, it calls `send_hangup` and
`kill_unless_reaped` as today. `close_line` runs outside the lock because the reader's
`output_ended` takes that lock. Unix `end_child_on_close` takes the master by value
(`Box<dyn MasterPty + Send>`), reads the foreground group, and passes a `close_line` that drops
the master. The take-writer-failed path does the same. Behaviour is unchanged in this subtask:
the reader still holds its dup, so dropping the master is not yet the last close. Update the
`hang_up` doc comment and the existing `hang_up_tests` calls (passing `|| {}`).

Deliverable, with tests that fail without the change:

- `close_line` runs before any signal and outside the lock. The child traps `HUP` and records
  it in a file. Inside `close_line`, the test calls `teardown.output_ended()` (which would
  deadlock under the lock) and checks that the child is alive and has no `HUP` record.
- A child reaped while `close_line` runs is not signalled, the outcome is `Exited`, and its
  reap is recorded as `Hangup::SentOnClose`. `close_line` ends the child with `SIGTERM` and
  waits for the watcher thread's reap.

Verification: the common list. Gate: none (no hot path).

Prohibitions: no reader change, no wake, no change to the signal set (Q199.1).

Stop: report and await review.

Done (2026-12-21). `hang_up` takes `close_line`, and the second half is `signal_and_wait`
(clippy's `significant_drop_tightening` ruled out holding the guard across the closure).
`end_child_on_close` takes the master by value on both platforms. Both new tests failed with
the old order, ran 10 times clean, and pass in `nix build .#freminal`.

#### 199.4 — The reader is woken on close, and the line hangs up

Scope: new `freminal-terminal-emulator/src/io/reader_wake.rs` (`cfg(unix)`), `io/mod.rs`
(module declaration), `io/pty.rs` (`run_terminal`'s reader and writer threads,
`end_child_on_close`), `io/pane_teardown.rs` (module docs, `pane_close_tests`),
`freminal-terminal-emulator/Cargo.toml` (Unix dependency `filedescriptor.workspace = true`).

What:

- `reader_wake.rs` provides `reader_wake() -> Result<(ReaderWake, ReaderStop), PtyInitError>`
  (the pipe, plus a `crossbeam_channel::bounded(1)` release channel). `ReaderWake::wait(&self,
  output: BorrowedFd<'_>) -> Readiness` (`Output`, `Woken` or `Unwakeable`) polls both
  descriptors with no timeout and retries `EINTR`. The decision is a pure function,
  `classify_poll`, of the poll result and both `revents`. Any non-zero `revents` on the wake
  descriptor is `Woken` and takes precedence. `ReaderWake::report_unwakeable(&self)` sends
  once on the release channel. `ReaderStop::stop(self)` drops the pipe's write end, then blocks
  on the release channel until it is disconnected (the reader thread released its dup and
  ended) or receives the unwakeable report.
- The reader: when `as_fd()` is `Some` and the wake exists, it calls `wait` before each read.
  `Woken` drops the reader (its master dup) and then the release sender, and returns without
  calling `output_ended`. `Unwakeable` logs once at `warn` (no payload), reports, and switches
  to blocking reads for the rest of the pane. After `ReaderSendFailure::ExpectedShutdown`, the
  wakeable reader discards output until it is woken. A reader in the fallback keeps today's
  drain-until-reaped, so `child_reaped` stays for that path only.
- The writer's `close_line` (199.3) becomes: `ReaderStop::stop()`, then drop the master.
- Module docs in `pane_teardown.rs` and the reader's comments describe the hangup. Remove the
  paragraph that says the line stays usable.

Deliverable, with tests (the real-PTY ones fail on `main`):

- `reader_wake` unit tests over pipes: output ready → `Output`; write end dropped → `Woken`;
  both ready → `Woken`; a reader blocked in `wait` on another thread returns `Woken` when the
  write end is dropped (bounded by a deadline, never a pause); `classify_poll` with `EINTR` →
  retry, any other error → `Unwakeable`; `stop` returns once the reader side is dropped, and
  returns on an unwakeable report while the reader side is still alive.
- `closing_a_pane_hangs_up_a_job_that_ignores_sighup`. The child is `/bin/sh` running
  `(trap '' HUP; <wait on FIFO A>; <try one write to the terminal and one read from it>;
  <report on FIFO B>) &`, then prints `ready` and `exec sleep 600`. The FIFOs are made with
  `nix::unistd::mkfifo` in a `tempfile` directory. After `Pane::close()` the test releases the
  job through FIFO A and reads its report from FIFO B on a helper thread (bounded by
  `DEADLINE`). The write failed and the read returned no line (end of file or error).
- `the_reader_thread_ends_after_the_close_while_a_job_holds_the_terminal`. A job ignoring
  `SIGHUP` keeps the slave open and writes nothing. The test keeps a clone of the read
  receiver and closes the pane otherwise as `Pane::close` does. The receiver then reaches
  `Disconnected` before `DEADLINE` (on `main` it times out).
- The three existing `pane_close_tests` still pass. Rename
  `output_written_while_the_child_exits_is_drained_after_the_close` to
  `a_child_writing_while_it_exits_still_exits_after_the_close`, and keep
  `Exited(3)`: its writes now fail with `EIO` instead of being drained.

Verification: the common list, plus every `pane_teardown` and `pty` test 10 times in a row
(`cargo nextest run -p freminal-terminal-emulator pane_teardown pty` in a loop) with no
failure, and once under `nix build .#freminal -L --no-link`. Gate: `pipe_io` (both IDs) and
`bench_flood_pipeline` (both IDs) by callgrind and timed runs.

Prohibitions: no Windows change. No timeout in the reader's wait. No `unsafe`. No change to
the signal set (Q199.1). No change to `gui/pty.rs`.

Stop: report, including the 10-run results, and await review.

Done (2026-12-21). The items in `reader_wake.rs` are `pub` inside the private module (clippy's
`redundant_pub_crate`). `Readiness::Unwakeable` carries no text, and the log line is fixed.
Leaking the wake's write end made both real-PTY tests fail. Ten runs of the PTY and teardown
filter were clean (99/99 each), and 60 stress runs of the two new tests were clean. They pass in
`nix build .#freminal`. During that work one flake surfaced: the kernel's hangup reached the job
before it had ignored `SIGHUP`. It was fixed before the clean runs: the job now prints `armed`
after its trap, and the test waits for that. The read loop's error arm moved inside the loop
(clippy's `while_let_loop` on Windows), with no change in behaviour. Gate: only the reader
thread changed, which no Criterion bench covers. The wait's cost per read is the 199.1 figure,
and the callgrind gate for the branch is 199.7.

#### 199.5 — The consumer flags every expected end of the read channel (102.C42, 199.C1)

Scope: `freminal/src/gui/pty.rs` (`spawn_pty_consumer_thread`'s exit branches, the
`ExitHarness` test helper), `freminal-terminal-emulator/src/io/pane_teardown.rs`
(`pane_close_tests`).

What: store `reader_shutdown` (`Release`) before each `PaneExitPolicy::Close` return. That is
two places: the read-closed branch and the child-exit branch. Per Q199.4 (A), also store it
before each `PaneExitPolicy::Hold` branch replaces `pty_read_rx` with `never()`. Each store
gets a one-line comment giving the reason.

Deliverable, with tests that fail without the change:

- `ExitHarness` keeps its `reader_shutdown` `Arc`. For `Close` and for `Hold`, a child-exit
  status sent on `child_exit_tx` leaves the flag set once `PaneDeath` arrives. The read-closed
  `Close` case is tested the same way.
- A real-PTY test in `pane_close_tests`. The child starts a job,
  `(trap '' HUP; while printf bg; do :; done 2>/dev/null; <report on a FIFO>) &`, prints
  `ready` and exits 0. The test waits for the exit status, stores `reader_shutdown` and drops
  the read receiver, as the fixed consumer does, then drops the write senders. The job's
  report arrives before `DEADLINE` (read on a helper thread): its write failed, because the
  hangup gave it `EIO`. The test does not look for the job in the process table, because an
  orphan's reaping depends on the sandbox's init.

Verification: the common list. Gate: none (no hot path).

Prohibitions: no change to the consumer's other branches or to the reader.

Stop: report and await review.

Done (2026-12-21). All four exit arms store the flag. The four harness tests failed before the
change and pass after it. The real-PTY test needed a third FIFO, so that the child exits only
after the job has written `armed`: the child could otherwise exit before the job's first line
reached the reader. With it, 60 runs and then 10 were clean, and it passes in
`nix build .#freminal`. 199.C1 is fixed here.

#### 199.6 — macOS waits for the child's exit without reaping it (197.C3)

Scope: `freminal-terminal-emulator/src/io/pane_teardown.rs`
(`wait_for_exit_without_reaping`, the `wait_and_reap` and `hang_up` docs, the cfg of
`an_exited_child_stays_a_zombie_until_its_reap_is_recorded`),
`freminal-terminal-emulator/Cargo.toml` (add nix's `event` feature, per Q199.3), `Cargo.lock`
if it changes.

What: a `#[cfg(target_os = "macos")]` `wait_for_exit_without_reaping`. It converts the pid to
`uintptr_t` through `conv2` (no `as`), creates `Kqueue::new()`, and builds
`KEvent::new(pid, EventFilter::EVFILT_PROC, EvFlags::EV_ADD, FilterFlag::NOTE_EXIT, 0, 0)`.
It calls `kevent(&[change], &mut [event], None)` in a loop: `EINTR` retries; `ESRCH`, as an
`Err` or as an `EV_ERROR` event whose `data` is `ESRCH`, returns `true` (already a zombie); a
`NOTE_EXIT` event returns `true`; anything else logs at `debug` and returns `false`. Widen
the reap-first fallback's cfg so it excludes macOS, enable the zombie test on macOS, and
rewrite the comments that describe the macOS gap.

Deliverable: the zombie test enabled on macOS, plus a macOS-only test for a child that has
already exited when the wait starts. The test spawns `/bin/sh -c 'exit 0'` and calls
`wait_for_exit_without_reaping` once (it returns `true` at the exit). The second call takes the
`ESRCH` path: it returns `true`, and the child is still a zombie (`kill(pid, None)` is `Ok`).
The test then reaps it. Both calls run on a helper thread bounded by `DEADLINE`, so a wait that
never returns fails the test instead of hanging it. Apple's `kevent(2)` documents `ESRCH` only
as "the specified process to attach to does not exist". It does not say whether a zombie
counts, or whether a registration on a zombie fires `NOTE_EXIT` at once. If CI shows neither,
stop and report: that is a platform fact, and it is not to be guessed.

Verification: the common list (`check-macos` compiles the new code). Both tests run on the
`Test macos-latest` and `Nix package macos-latest` CI jobs when the orchestrator pushes. No
local macOS run is possible; say so in the report.

Prohibitions: no change to the Linux, Android or FreeBSD path, no `unsafe`, no other BSD
(Q199.3).

Stop: report and await review.

Done (2026-12-21, pending macOS CI). The kqueue wait and the new test
`a_child_that_exited_before_the_wait_is_still_seen_and_left_a_zombie` compile under
`cargo xtask check-macos` (clippy for `aarch64-apple-darwin` with `--all-targets`).
`an_exited_child_stays_a_zombie_until_its_reap_is_recorded` now includes macOS. Error numbers
are compared through `conv2` (`isize::value_from(libc::ESRCH)`). The runtime behaviour, and
Apple's answer for a zombie, are proved only on the `Test macos-latest` and
`Nix package macos-latest` jobs once the branch is pushed. The stop condition above stands.

#### 199.7 — Performance record

Scope: this plan section (the Done notes) only, unless Q199.5 (A).

What: run the whole-branch callgrind gate against `main` (`bench_flood_pipeline`,
`pipe_io`, `bench_handle_incoming_data`) and record it. Per Q199.5 (A), run the matched
`flood` parity capture on `main` and on the branch with the maintainer, following
`Documents/PROFILING.md`'s quiet-machine rules, and record CPU per line for both.

Stop: a regression over 5% is a stop for the maintainer.

Done in part (2026-12-21). The callgrind instruction counts compare the branch with `main` at
`60bc2fd2`. The driver is `/tmp/opencode/irdrv199`, with its base at `/tmp/opencode/base0134`.
Each mode is three passes through `handle_incoming_data`, the parser or the pump:

| Mode            | `main`     | Branch     | Change  |
| --------------- | ---------- | ---------- | ------- |
| `ascii`         | 3,637,298  | 3,642,543  | +0.144% |
| `pty_read`      | 3,674,733  | 3,680,042  | +0.144% |
| `reply`         | 5,245,609  | 5,247,416  | +0.034% |
| `sgr`           | 6,744,631  | 6,749,866  | +0.078% |
| `osc`           | 34,469,354 | 34,473,089 | +0.011% |
| `text_lines`    | 3,937,431  | 3,942,694  | +0.134% |
| `cjk`           | 9,900,515  | 9,905,750  | +0.053% |
| `emoji`         | 10,544,578 | 10,549,823 | +0.050% |
| `default_modes` | 68,128,360 | 68,133,605 | +0.008% |
| `parse`         | 2,134,142  | 2,139,447  | +0.249% |
| `pump_idle_emu` | 4,021,446  | 4,026,655  | +0.130% |

Every mode moves by the same 1.8k–5.3k instructions, a fixed cost outside the measured paths
(no code on those paths changed). All are well under the 2% threshold. The reader thread's added
cost is the `poll` system call, which callgrind does not count; 199.1 timed it at 0.46–0.52 µs
per read. The desktop `flood` run is on the maintainer's checklist (R199.5, as amended).

#### 199.8 — Documents, changelog, fuzz decision

Scope: `Documents/DESIGN_DECISIONS.md` ("Pane Close and Child Hang-Up (Task 197)"), a new
`changelog.d/` fragment, this plan section.

What:

- Correct the Task 197 section, whose second paragraph no longer holds. Add: the reader is
  woken and the line is hung up before the signals; the self-pipe and `select` on macOS; the
  fallback; the macOS kqueue wait. Add the rulings on Q199.1–Q199.4.
- Add a changelog fragment (`freminal-changelog`): closing a pane now hangs up its terminal, so
  a background job that ignores `SIGHUP` gets end of file or an I/O error instead of keeping a
  working terminal, and no thread is left waiting on it. Also: no error is logged when a pane
  closes or holds after its program exits while a background job is still writing.
- Fuzz decision, for the Done note and the PR: no fuzzing is needed. No byte from the
  terminal decides when the reader is woken or how the line is closed, and the reader forwards
  output unchanged.

Verification: `cargo xtask lint-markdown`, `cargo xtask changelog check`.

Stop: report and await review.

Done (2026-12-21). `DESIGN_DECISIONS.md`: the Task 197 section's paragraph on the watcher and
the drain is corrected, and there is a new section, "Wakeable PTY Reader and a Real Hangup
(Task 199)". The changelog fragment is `changelog.d/pane-close-hangs-up-terminal.toml`
(`fixed`, `tabs-and-panes`, Linux and macOS). Fuzz decision: no fuzzing is needed. No byte from
the terminal decides when the reader is woken or how the line is closed, and the reader
forwards output unchanged.

**Cleanup entries.**

- **199.C1 — A held pane drops its read receiver without flagging it.** *Surface:* the two
  `PaneExitPolicy::Hold` branches in `spawn_pty_consumer_thread` (`freminal/src/gui/pty.rs`).
  *Impact:* an `error!` "Failed to send data to terminal" when a background job writes after
  the child exits. The reader then stops reading, and the job blocks once the buffer fills,
  until the pane closes. *Fix:* 199.5, per Q199.4. *Verification:* the `Hold` harness test in
  199.5. *Scheduled:* this task, 199.5. *Done:* fixed in 199.5.
- **199.C2 — A concurrent fork delays the hangup, and one test assumed it could not.**
  *Surface:* `closing_a_pane_hangs_up_a_job_that_ignores_sighup` (`io/pane_teardown.rs`), plus
  the "last close" wording in `reader_wake.rs` and `DESIGN_DECISIONS.md`. *Impact:* the test
  failed once in `nix build .#freminal`, with `wrote eof`. `cargo test` runs tests as threads of
  one process, and a child forked by another test holds a copy of every descriptor, this pane's
  master included, until it execs. So the master's drop was not the last close, freminal's
  signals ended `sleep` first, and the job's write landed before the hangup. Production has the
  same window when another pane spawns at that moment. The hangup is then late by one
  fork-to-exec, which is harmless. *Fix:* the job reads first, which blocks until the hangup and
  then returns end of file, and writes after. State the window where the docs say "last close".
  *Verification:* the test, 60 runs, and `nix build .#freminal`. *Scheduled:* this task.
  *Done:* the job reads `<&1` (the slave; a background job's stdin is `/dev/null`), then
  writes. 40 in-process runs of the emulator lib were clean.
- **199.C3 — The drain after a child's exit has no total bound (pre-existing).** *Surface:* the
  `recv(child_exit)` branch of `spawn_pty_consumer_thread` (`freminal/src/gui/pty.rs`).
  *Impact:* the drain ends only after 200 ms without output. A background job that writes more
  often than that keeps the consumer draining forever. It never reaches the exit policy or the
  new `reader_shutdown` store, so the pane neither closes nor holds. *Fix:* end the drain after
  200 ms without output or 1 s in total, whichever comes first. *Verification:* a harness test
  that keeps sending output after the child's exit and expects `PaneDeath` before the
  deadline. *Scheduled:* this task. *Done:* `drain_after_child_exit`; both tests timed out
  before the fix.
- **199.C4 — Review: documentation accuracy.** *Surface:* the changelog fragment,
  `pane_teardown.rs` and `reader_wake.rs` docs, `DESIGN_DECISIONS.md`, `ATTRIBUTIONS.md`,
  `gui/pty.rs`. *Fix:*
  - `nohup` redirects a terminal's standard streams, so it is not an example: say "a job that
    ignores `SIGHUP` and still has the terminal open" (R1).
  - POSIX requires only the `SIGHUP`. End of file and `EIO` are the modem-disconnect rules,
    which Linux and XNU apply to a master close (R4).
  - XNU refuses to attach `EVFILT_PROC` to an exited process, so the answer is `ESRCH`, never an
    immediate `NOTE_EXIT`. State that the wait's correctness rests on this, and what a hang
    would cost (R6).
  - `filedescriptor` rejects a descriptor at or above `FD_SETSIZE` before `select` (R8).
  - The module doc should say the kernel now signals on the close and freminal repeats the
    signals (R8).
  - The read-closed branches' comment: the store has no effect there (R10).
  - `ATTRIBUTIONS.md` portable-pty 0.11.0 (R3).
  - A pid-reuse note on `JobGuard` (R13).

  *Verification:* lint-markdown, check-docs, changelog check. *Scheduled:* this task. *Done.*
- **199.C5 — The reader's descriptor drop order on every exit (R7).** *Surface:* the reader
  thread in `io/pty.rs`. *Impact:* only the `Woken` path drops the reader before the wake. On
  the other returns, closure capture order decides. *Fix:* one owner whose `Drop` releases the
  reader before the wake. *Verification:* a unit test of the drop order. *Scheduled:* this task.
  *Done:* `ReaderOwner`, field order, with tests for a normal end and a panic.
- **199.C6 — Review: test robustness (R9, R12).** *Surface:* `reader_wake.rs` and
  `pane_teardown.rs` tests, and `PtyReader::as_fd`. *Fix:*
  - `stop_returns_only_after_the_reader_half_is_dropped` becomes deterministic.
  - The lock test runs on a helper thread under `DEADLINE`.
  - The orphaned `sleep 60` is reaped.
  - `touch` paths are quoted.
  - `PtyReader::as_fd` is renamed `wait_fd`, so it no longer shadows `AsFd::as_fd`.

  *Verification:* the tests, check-windows, check-macos. *Scheduled:* this task. *Done.*
- **199.C7 — The foreground group after the kernel's own hangup (R5).** *Surface:*
  `ChildTeardown::hang_up` (`pane_teardown.rs`). *Impact:* the line close sends the kernel's
  `SIGHUP` to the leader. A leader that exits and is reaped before `signal_and_wait` skips
  freminal's foreground-group signal. The job then relies on the kernel signalling the old
  foreground group at the leader's exit (Linux `disassociate_ctty`). Signalling a group after
  the leader is reaped is rejected: its id can be reused, which is what Task 197 prevents.
  *Fix:* document that reliance in `hang_up`. Add a real-PTY test where the leader exits on
  the hangup and a foreground job in its own group, with a `HUP` trap, records the signal.
  *Verification:* that test on Linux and in `nix build`; macOS CI. *Scheduled:* this task.
  *Done:* the test uses `set -m`. Because the kernel and freminal can both signal the job, it
  accepts one or more reports. It cannot force the "reaped first" order without changing
  `hang_up`, so it proves the job is hung up either way.
- **199.C8 — Second review round.** *Surface:* the fixes in `b36f77fd`. *Fix:*
  - S1: the C7 test's trap can run twice. A second run then blocks forever opening the report
    FIFO. Make `trap '' HUP` the trap's first command, assert exactly `"hup"`, and have the
    guard kill the job's process group.
  - S2: the 1 s cap can drop queued output from a held pane, so the last lines go missing above
    `[process exited]`. Apply the reads already queued when the drain starts with no time
    limit; the idle and total bounds apply only to later reads. Add a harness test with a
    large backlog whose last read must reach the emulator.
  - S3: the reason given for skipping the signals is wrong. freminal sends nothing once the
    child is reaped. The foreground group is signalled only together with an unreaped child.
    The reliance on the kernel is checked on Linux, and on macOS only by the C7 test on CI.
  - S4: a changelog sentence for the bounded drain.
  - N1: `ReaderOwner`'s fields become private, behind an accessor.
  - N2: the stop test's wording ("very likely within it").
  - N3: a note on the own-group spawn.
  - N4: `SIGCONT` is Linux, not POSIX.
  - N5: the macOS CI coverage is pending, not done.

  *Verification:* the tests, 40 in-process runs of the emulator lib, and the full gates.
  *Scheduled:* this task. *Done:* the trap is an `onhup` function whose first command is
  `trap '' HUP`. The drain applies the `rx.len()` reads queued at its start, then the bounds.
  The unit test failed on the old drain (34 of 50 applied). The harness backlog test passes
  either way and stays as an end-to-end check.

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

## Task 207 — Wide-Glyph Integrity Across Buffer Operations (stub, v0.13.4)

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

**Order (decide details at activation).**

1. Settle which shapes are legitimate in a stored row (trimmed trailing continuations,
   pending-wrap at the last column, a wide glyph at the last column with autowrap off) against
   the `Row` model and xterm's behaviour, and correct the check to that rule.
2. Fix each operation class above, with a regression test each and its benchmark gate from
   `freminal-bench-table` (text writes are the hottest path).
3. Switch `multicell_ops`'s wide-glyph check from `WideGlyphRule::Skipped` to `Checked`; the
   400-input noise set and a 300 s run must be clean.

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
