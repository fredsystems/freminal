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
| 145 | Kitty Shell-Integration Compatibility     | v0.13.4   | M     | In progress | 129; R145.1, R145.2 ruled          |
| 180 | Tab Groups and Tab Bar Revamp             | v0.13.4   | L     | Stub        | 97                                 |
| 181 | Shell Prompt After Reset Terminal         | v0.13.4   | S     | Stub        | 170                                |
| 105 | Kitty Drag & Drop (OSC 72)                | v0.13.4   | XL    | Planned     | 102, 133; windowing DnD capability |
| 189 | Kitty Keyboard: Lock-State Bits           | v0.13.4   | S     | Stub        | 137; winit lock state              |
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | Stub        | 197                                |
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

## Task 145 — Kitty Shell-Integration Compatibility (activated 2026-12-21, v0.13.4)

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
  section "The `freminal=1; fid=<id>` marker convention" (retitled "The OSC 133 marker
  convention (`aid=freminal-<pid>`)" in 145.9).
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

- Rewrite the `DESIGN_DECISIONS.md` section "The `freminal=1; fid=<id>` marker convention" (now
  "The OSC 133 marker convention (`aid=freminal-<pid>`)") to the R145.1 rule. It is deliberately left unchanged until then.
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

### 145 — Activation (2026-12-21)

Branch `task-145/shell-integration-compat` from `main` at `60bc2fd2`, worktree
`/home/fred/GitHub/freminal-145`. Lane E, first of 145 → 181 → 211.

#### 145 — What the sources say (read 2026-12-21)

**The semantic-prompts proposal** (Per Bothner, `proposals/semantic-prompts.md` on
gitlab.freedesktop.org, read in full through the GitLab files API; last changed 2019-10-17, so
not a moving target). Behaviour it states:

- **`aid` is an application identifier**, an arbitrary string chosen by the application,
  "suggested" to be or contain its process id. Its purpose is tracking **nesting**: a command
  sequence may run inside the output of another command (a REPL started from the shell).
- **`A`** (options `aid`, `cl`): first a *fresh-line* (if the cursor is not in the first column,
  do `\r\n`), then start a new command and enter prompt mode, as if followed by `P;k=i`.
- **`N`** (options `aid`, `cl`): like `A`, but first, when an open command with a matching `aid`
  exists, finish the innermost such command and every command nested inside it. No `aid` means
  the empty `aid`.
- **`P`** (option `k`): explicit prompt start, optional after `A`/`N`. `k=i` (default) primary,
  `k=r` right prompt, `k=c` continuation (earlier lines editable), `k=s` secondary (not).
- **`B`**: end of prompt, start of input. **`I`**: the same, input ends at end of line.
- **`C`**: end of input, start of output.
- **`D [; exit-code] options`** (options `aid`, `err`): end of the current command. The exit code
  may be absent when there are no options or the command was cancelled (no `C`); `err=` takes
  precedence over it (empty = success, any non-empty value = error). The proposal does **not**
  spell out how a `D`'s `aid` selects the command it ends.
- **`L`**: fresh-line only.
- **Options**: `name=value` (or any string without control characters or `;`); a terminal
  **must ignore** an option it does not recognise. `cl=` (`line`, `m`, `v`, `w`) asks the
  terminal to turn clicks into cursor keys (Task 211's subject); `move-keys=` overrides the keys.
- The proposal's fish example also emits `133;Z;aid=…` on shell exit; `Z` is mentioned (under
  `err=`) but never defined.
- `redraw=`, `special_key=`, `click_events=`, `cmdline=`, `cmdline_url=` and `k=s` **on `A`** are
  **not** in the proposal: they are kitty extensions (below).

**DomTerm** (the proposal author's reference implementation, BSD licence, `hlib/domterm-parser.js`
read as the tie-breaker for `D`): a `D` closes the innermost open command whose `aid` equals the
`D`'s `aid`, closing everything nested inside it; a `D` without `aid` matches only a command that
also has none. `A` opens a nested command and closes nothing; only `N` closes implicitly. A
repeated `A` while still in prompt or input mode reuses the current command.

**kitty** ("Notes for shell developers" on sw.kovidgoyal.net, documentation only, clean room).
Kitty's minimal protocol is `A` before PS1, **`A;k=s` before PS2** (so an `A` carrying `k=s` is
a secondary prompt, **not** a new command), `C` before running a command, and an **optional**
`D;<status>`. So a kitty-style emitter may never send `D`. Extra `A` options: `redraw=0`,
`special_key=1`, `click_events=1|2`; extra `C` options: `cmdline=` (`%q`-quoted) and
`cmdline_url=` (URL-encoded). No `aid`.

- Kitty's bash integration also emits `133;k;<name>_kitty` sentinels (start, end,
  start_secondary, end_secondary, start_suffix, end_suffix) as prompt-rewriting markers; they
  carry no semantics for the terminal.
- Its scripts report the directory as `OSC 7;kitty-shell-cwd://<host><path>` with the path
  **not** percent-encoded. Kitty's receiving side (read for behaviour only) takes the text after
  the host verbatim for `kitty-shell-cwd://` and percent-decodes only `file://`.
- **Clean-room warning for implementers:** the kitty shell-integration documentation page embeds
  kitty's GPL script source. Implementers must not open it; everything needed is written here.

**fish** (fishshell.com "Terminal compatibility", MIT): fish emits `133;A;click_events=1`,
`133;B`, `133;C;cmdline_url=…` and `133;D;<status>` itself, with no `aid`. So in a fish pane
with freminal's integration, fish's own untagged markers arrive alongside freminal's.

**WezTerm** docs say it supports OSC 133 and link the same proposal, with no extra semantics.
Ghostty's docs document no OSC 133 options. Neither changes anything above.

#### 145 — Premises checked against `main` (`60bc2fd2`)

- **Held.** `parse_ftcs_params` (`freminal-common/src/buffer_states/ftcs.rs`) returns `None` for
  untagged `A`/`B`/`C`/`D`; `P` is accepted from anyone; `k=s` maps to `Initial` today.
- **Held.** `handle_osc_ftcs` (`ansi_components/osc.rs`) pushes `PromptStartSeen` for **any**
  bare `A` (including `A;k=s`), drops known untagged markers silently, and warns on anything else,
  so `133;k;…` warns on every prompt.
- **Held.** OSC 7 rejects every scheme but `file://` with a warn (`Osc7Rejection::NotFileScheme`,
  `terminal_handler/shell_integration.rs`, reached through `apply_reported_cwd` in
  `terminal_handler/osc.rs`, the sink OSC 9;9 shares).
- **Held.** Blocks are keyed by `fid` only (`Buffer::start_command_block`,
  `mark_command_start_row`, `mark_output_start_row`, `finish_command_block` in
  `freminal-buffer/src/buffer/lifecycle.rs`); `A` never closes an earlier block;
  `running_command_fid` and `CommandBlockClosure` drive the Task 170 reset
  (`TerminalState::reset_input_reporting_on_command_end`); RIS clears `ftcs_state`,
  `last_exit_code` and `running_command_fid` (`terminal_handler/reset.rs`).
- **Held.** Every test the stub lists exists under the names given (the `D` parser test is
  `parse_d_without_freminal_returns_none`). Also pinning the drop:
  `osc133_ftcs_plain_marker_silently_consumed` (`ansi_components/osc.rs`) and the
  `parse_*_without_fid_returns_none` tests (`ftcs.rs`).
- **Held.** The GUI reads `CommandBlock` but never `fid` outside tests, so the correlation key
  is internal to the emulator and buffer.
- **Found.** zsh emits `A` and `B` from `PROMPT`, so every prompt redraw (`zle reset-prompt`,
  a resize) re-emits `A` with the same `fid` and opens a duplicate block (145.C1).
- **Found.** `fid=` also appears in `assets/profiling/parity/workloads.sh`,
  `Documents/PROFILING.md`, `freminal-buffer/benches/buffer_row_bench.rs` (through the buffer
  API), `config_example.toml` (the `reset_input_modes_on_command_end` comment),
  `docs/shell-integration.md` (lines 22 and 149), `Documents/KITTY_PROTOCOL_REFERENCE.md`
  (program-status notes) and the `freminal-kitty-protocol-work` skill.
- **Consequence of R145.1, noted, not a premise failure.** Foreign blocks feed everything a
  block feeds: gutters, fold, the command-finished notification and bell, the close guard
  (`close_guard.rs` asks before closing a pane whose block is `Running`), and the program-status
  prompt signal. A foreign emitter that never sends `D` would leave blocks `Running` forever and
  make the close guard ask every time; Q145.3 addresses that.

#### 145 — "freminal's integration is active in this pane"

Defined as a per-pane latch on `TerminalHandler`, a named enum
`ShellIntegrationPresence { NotSeen, Active }` (not a bool: it crosses into the snapshot only if
a later task needs it, and `freminal-state-representation` asks for the enum regardless).

- **Turns on** when the handler applies the first OSC 133 marker that is freminal's own (new form
  per Q145.1, or the old `freminal=1;fid=` form). Nothing else turns it on: not
  `TERM_PROGRAM`, not spawn-time injection, not OSC 1338, not OSC 7.
- **While `NotSeen`**, every marker drives command blocks.
- **While `Active`**, markers that are not freminal's are consumed with no effect on blocks,
  state or the Task 170 reset. ("Untagged" in R145.1 is read as "not freminal's": a foreign
  marker carrying its own `aid`, such as a REPL nested inside freminal's shell, is ignored too.)
  The program-status prompt signal is unaffected by the latch (Q145.6 covers `k=s`).
- **Turning off.** It cannot be detected that the shell `exec`'d another shell, or that an
  `ssh` session started a remote shell, so none of those turn it off. While `Active`, a remote
  fish's native markers inside `ssh` are ignored and the `ssh` command stays one local block,
  which is the same outcome as today. Whether RIS turns it off is Q145.4.
- **Nested shells.** A nested shell that inherits freminal's injection (fish always does, via
  `XDG_DATA_DIRS`) emits freminal markers with its own `aid` (its own pid), so nesting follows
  the `aid` rules: the inner shell's blocks open inside the outer command's output and close on
  their own `D`. A nested shell without freminal's injection emits foreign markers, ignored
  while `Active`.
- **tmux.** tmux does not forward OSC 133 from its panes unless the program wraps it in DCS
  passthrough, and the handler already processes passthrough payloads like top-level output. So
  freminal markers arriving through passthrough latch the outer pane like any other; tmux's own
  redraws make any such blocks' rows approximate. This is today's behaviour for tagged markers
  and is not changed.
- **Open untagged blocks at the moment of latching** (fish's own `A` can arrive before freminal's
  first `A`): handled per Q145.4.

#### 145 — Questions for the maintainer

- **Q145.1 — How freminal's own markers are recognised in the canonical form.**
  (a) The `aid` value carries a fixed prefix: `aid=freminal-<shell pid>` (the proposal suggests
  an `aid` contain the pid). Canonical, one option. (b) Canonical `aid=<pid>` plus a
  `freminal=1` option, which other terminals must ignore. (c) A per-spawn random token in the
  environment, used as the `aid` prefix, so output that is merely `cat`-ed cannot claim to be
  freminal's. Every form is forgeable by a program that tries (today's `freminal=1` is too), and
  (c) adds a secret that nested shells and `sudo` must carry. **Recommendation: (a).** It retires
  `freminal=1` as R145.1 intends, and a per-prompt counter is no longer needed because each
  shell sends `D` before its next `A`.
- **Q145.2 — Which block a `D` closes.** (a) DomTerm's rule: the innermost open block whose `aid`
  equals the `D`'s `aid` (no `aid` matches only no `aid`), and every open block opened after it.
  (b) As (a), but a foreign `D` **without** `aid` closes the innermost open foreign block
  whatever its `aid`. Emitters that put `aid` on `A` but not on `D` would otherwise leave blocks
  stuck `Running`. (c) Most recent open block regardless of `aid`. **Recommendation: (b).**
  freminal's own `D` always carries its `aid`, so (b) changes nothing for freminal's blocks.
  Blocks closed because they are nested inside the closed one finish with no exit code
  (`CommandStatus::Unknown`).
- **Q145.3 — An `A` that arrives while a block with the same `aid` (or both without one) has
  reached `C` but has no `D`.** R145.1 already makes an `A` before `C` a no-op (a prompt redraw,
  or Ctrl-C at the prompt). After `C`, the command ran and its emitter did not send `D`, which
  kitty's protocol allows. (a) Close that block (and blocks nested in it) with no exit code, as
  the proposal's `N` does, then open the new one. (b) Leave it `Running` and open the new one
  (the proposal's `A`, which nests). **Recommendation: (a)**; under (b) the close guard asks for
  every kitty-style pane forever. An `A` with a different `aid` nests under either option.
  - **Q145.3b:** under (a), does that implicit close run the Task 170 input-reporting reset?
    R145.2 says "any `D` that closes a block". **Recommendation: yes**, because the command is
    over either way. Without it, kitty-style panes never get the reset.
- **Q145.4 — Latch lifetime and the blocks it supersedes.** (a) The latch is cleared by RIS
  (hard reset) and kept by DECSTR, like `running_command_fid` today; when it turns on, open
  foreign blocks are **removed**. Fish's own `A` would otherwise leave a duplicate `Running`
  block beside freminal's. (b) The latch is never cleared for the life of the pane. (c) As (a),
  but open foreign blocks are finished as `Unknown` rather than removed. **Recommendation: (a).**
  After Reset Terminal, freminal's next prompt re-latches. Task 181 may make that immediate.
- **Q145.5 — The rest of the proposal: `L`, `N`, `I` and the fresh-line on `A`/`N`.**
  (a) Implement all of it in 145: `L` and `A`/`N` do a fresh-line, `N` closes per its `aid`
  rule, `I` acts as `B`. (b) Recognise `N` (as `A` plus the implicit close) and `I` (as `B`),
  consume `L` silently, and do **not** add the fresh-line in 145. The entries then document
  `osc-133-a` as `partial` and `osc-133-l` as `stub` with a gap, scheduled as a follow-up task.
  (c) As (b), but `N` and `I` are consumed silently too. **Recommendation: (b).** The fresh-line
  moves the cursor on every prompt from every emitter, freminal's included (for example after
  zsh's `PROMPT_SP` mark), which is a visible change outside this task's goal and wants its own
  test pass. `N` and `I` cost nothing extra once the `aid` rules exist.
- **Q145.6 — Program status and secondary prompts.** The Program Status Protocol (rev. 0.4,
  "Lifetime") drops `working` and `blocked` records when "a new shell prompt begins (OSC 133 A)".
  kitty's `A;k=s` is a PS2 continuation, not a new prompt, but `PromptStartSeen` fires for it
  today. (a) `PromptStartSeen` fires only for an `A` (or `N`) whose `k` is absent or `i`.
  (b) Leave Task 186's behaviour as it is. **Recommendation: (a)**, with the
  `program_status.rs` tests extended and the `osc-7501` entry's description updated.
- **Q145.7 — The `D` exit status from `err=`.** The proposal gives `err=` precedence over the
  numeric code: empty means success, and any other value is an error, non-numeric included
  (`err=CANCEL`). (a) Parse `err=`: a numeric value is the exit code, empty is `0`, and a
  non-numeric value finishes the block as `CommandStatus::Unknown` with no code.
  (b) Ignore `err=` and use only the positional code. **Recommendation: (a).** No new status
  variant is added: the GUI has nothing to show for a non-numeric error today.

**Rulings (maintainer, 2026-12-21): every question as recommended.**

- **R145.3 (Q145.1):** freminal's markers are recognised by an `aid` starting `freminal-`
  (`aid=freminal-<shell pid>`).
- **R145.4 (Q145.2):** a `D` closes the innermost open block whose `aid` equals its own, and every
  open block opened after it; a foreign `D` without `aid` closes the innermost open foreign block.
- **R145.5 (Q145.3):** an `A` after `C` with no `D` closes that block (and blocks nested in it)
  with no exit code.
- **R145.6 (Q145.3b):** that implicit close runs the input-reporting reset too.
- **R145.7 (Q145.4):** RIS clears the latch and DECSTR keeps it; open foreign blocks are removed
  when the latch turns on.
- **R145.8 (Q145.5):** `N` and `I` are recognised; the fresh-line is deferred (145.C4, recorded
  as `FUTURE_PLANS.md` B.25).
- **R145.9 (Q145.6):** program status counts only an `A` or `N` with no `k` or `k=i` as a prompt
  start.
- **R145.10 (Q145.7), superseded by R145.11:** `err=` is parsed: a number is the exit code, empty is success, anything
  else finishes with no code.
- **R145.11 (145.C7; maintainer, 2026-12-21; supersedes R145.10): `err=` follows the proposal.**
  When `D` carries `err=`, it decides and overrides the positional code: an empty value is
  success; any non-empty value, `0` and non-numeric text included, is a failure. A numeric value
  is shown as the exit code; a non-numeric one finishes the block as failed with no number, a new
  named status (`freminal-state-representation`). Without `err=`, the positional code decides:
  `0` is success, another number a failure, none (or non-numeric) unknown. This is the proposal's
  `D` command read in full (orchestrator confirmation, 2026-12-21).
- **R145.12 (145.C8; orchestrator, under the maintainer's delegation, 2026-12-21; extends
  R145.4): a foreign `B`, `I` or `C` with no `aid` acts on the innermost open foreign block**,
  whatever its `aid`, as an aid-less foreign `D` does. The orchestrator's message cited R145.2;
  the aid-less `D` rule it extends is R145.4.

Decided here (no question): an `aid` longer than `MAX_FTCS_AID_LEN = 128` bytes, or not valid
UTF-8, drops the whole marker with a payload-free debug line. The `aid` is program-supplied text
stored in every block, up to the scrollback cap, so it gets a named cap with boundary tests
(`freminal-trust-boundary`). Unknown options are ignored, as the proposal requires. The
`kitty-shell-cwd://` path is taken verbatim (not percent-decoded), behind the same host check,
absolute-path rule, control-character rule and Windows path style as `file://`.

#### 145 — Subtasks

Written against the recommendations. A ruling that differs changes the named subtasks before
they start. Every subtask's verification includes `cargo xtask test` and
`cargo clippy --workspace --all-targets --all-features -- -D warnings`, run from the worktree
through `nix develop . --command …`. Tests are written first and shown failing.

##### 145.1 — OSC 7 accepts `kitty-shell-cwd://`

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/shell_integration.rs`; the OSC 7
  tests in `freminal-terminal-emulator/tests/integration_osc.rs` if a stream-level test fits
  there.
- **What:** in `parse_osc7_uri_styled`, accept `kitty-shell-cwd://` as a second scheme through
  a private `Osc7Scheme { File, KittyShellCwd }`. The host is split and checked exactly as for
  `file://`. For `KittyShellCwd` the path is **not** percent-decoded, and must still be UTF-8,
  absolute, free of control characters, and pass the Windows local-drive rule.
  `NotFileScheme` keeps its name and gets a message naming both schemes. Nothing else changes;
  OSC 9;9 is untouched.
- **Tests:** table rows for kitty URIs: local, `localhost`, empty and foreign host; a path with a
  literal `%41` kept verbatim; a control character; a relative path; the Windows style. One
  handler-level test that `OSC 7;kitty-shell-cwd://…` sets the cwd and logs no warn
  (`log_capture`).
- **Stop if** the host rules seem to need to differ for the kitty scheme.
- **Done (2026-12-21, `496d59d6`).** `Osc7Scheme`; verbatim kitty paths; table, Windows-style and
  no-warn handler tests.

##### 145.2 — FTCS marker types and parser (`freminal-common`)

- **Scope:** `freminal-common/src/buffer_states/ftcs.rs`; the `Ftcs` `Display` test in
  `freminal-common/src/buffer_states/osc.rs`; the mechanical call-site follow-through (below)
  in `freminal-terminal-emulator/src/ansi_components/osc.rs` and
  `freminal-terminal-emulator/src/terminal_handler/osc.rs`, with their existing tests.
- **What:** replace the `fid`-carrying variants with an origin-aware shape:
  - `MarkerOrigin { Freminal, Foreign }`;
  - `MarkerKey { origin: MarkerOrigin, aid: Option<String> }`, where `aid` holds the
    `freminal-…` value for the new form and the `fid` value for the old `freminal=1;fid=` form;
  - `FtcsMarker::PromptStart { key, kind: PromptKind }` and `NewCommand { key, kind }` (`N`);
  - `CommandStart { key }` for both `B` and `I`;
  - `OutputStart { key }` for `C`;
  - `CommandFinished { key, exit: Option<i32>, status: FinishStatus }` for `D`;
  - `PromptProperty(PromptKind)` for `P`;
  - `FreshLine` (`L`) and `KittyPromptMark` (`k`), both consumed.

  `PromptKind` gains `Secondary` (`k=s`). `FinishStatus` encodes the Q145.7 outcome
  (`Code(i32)`, `NoCode`).
  - **Freminal form** (Q145.1 (a)): an `aid` starting `freminal-` → `MarkerOrigin::Freminal`.
  - **Old form:** `freminal=1` with `fid=<v>` → `Freminal`, key `fid` value, accepted for one
    version (145.C2).
  - Anything else → `Foreign`. A `freminal-…` `aid` together with `freminal=1;fid=` is the new
    form.

  `MAX_FTCS_AID_LEN = 128`. `is_known_ftcs_marker` learns `N`, `I`, `L`, `k`. `Display`
  round-trips each variant.
- **Tests:** the `parse_*_without_freminal_tag_returns_none` and `*_without_fid_*` tests are
  reversed to assert `Foreign` markers. New tests: both freminal forms; kitty's `A;k=s`,
  `A;redraw=0;click_events=1`, `C;cmdline_url=…`, `D;1`; fish's markers; `D;0;err=`,
  `D;1;err=CANCEL`, `D;;err=2`; `aid` at 128 and 129 bytes, and non-UTF-8; options in any order;
  unknown options ignored.
- **Not here:** buffer and handler wiring (145.3, 145.4). The crate must still build, so 145.2
  lands with the mechanical follow-through in `ansi_components/osc.rs` and
  `terminal_handler/osc.rs`: the same behaviour, with the handler dropping `Foreign` markers
  and passing a `Freminal` key's `aid` string to today's `fid`-keyed buffer API, so the suite
  stays green.
- **Done (2026-12-21, `45300b66`).** As specified, plus `PromptKind::from_value`. The empty
  `aid=` is treated as no `aid`.

##### 145.3 — Parse layer: consume `k`, `L`; program-status prompt signal

- **Scope:** `freminal-terminal-emulator/src/ansi_components/osc.rs`;
  `freminal-terminal-emulator/tests/program_status.rs`.
- **What:** `handle_osc_ftcs` emits every parsed marker (the handler decides). `133;k;…` and
  `L` produce no output and no log. `PromptStartSeen` fires for `A`/`N` whose kind is `Initial`
  only (Q145.6 (a)). The unrecognised-marker warn stays for genuinely unknown letters (`Z`
  included, at debug instead of warn per the proposal's own use of it; see 145.C3).
- **Tests:** reverse `osc133_ftcs_foreign_marker_silently_consumed`,
  `osc133_known_foreign_marker_consumed_without_output` and
  `osc133_ftcs_plain_marker_silently_consumed`. Add: `k` sentinels make no output or warn;
  `A;k=s` does not fire `PromptStartSeen`; `program_status.rs` cases for `A;k=s` and `N`;
  re-read `an_untagged_prompt_start_*` against R145.1.
- **Done (2026-12-21, `1fbdca75`).** `is_primary_prompt_start`; `k`, `L` and `Z` consumed with
  no output (145.C3's code half); program-status tests for `k=s`, `k=c`, `N` and `k=i`.

##### 145.4 — Buffer: blocks keyed by origin and `aid`

- **Scope:** `freminal-common/src/buffer_states/command_block.rs`;
  `freminal-buffer/src/buffer/lifecycle.rs` (the OSC 133 command-block API and its tests);
  `freminal-buffer/benches/buffer_row_bench.rs` (call-site update only);
  `freminal/src/gui/pty.rs` and `freminal/src/gui/terminal/input.rs` (test constructors only).
- **What:** `CommandBlock.fid: String` becomes `key: MarkerKey`. The API:
  - `start_command_block(cwd, key)`;
  - `mark_command_start_row(&key)` and `mark_output_start_row(&key)`, which act on the
    innermost open block with that key;
  - `finish_command_block(exit, &key) -> Vec<CommandBlock>`, which finishes the innermost open
    block with that key and every open block after it (`Unknown`), per Q145.2;
  - `finish_innermost_foreign_open_block(exit)` for the Q145.2 (b) aid-less foreign `D`;
  - `remove_open_blocks(origin)` for Q145.4 (a).

  No new row references, so no `ReflowRemap` change (`freminal-row-addressing`).
- **Tests:** nesting (inner `D` closes inner only; outer `D` closes both), same key reused
  after close, the aid-less foreign rule, removal, the eviction cap unchanged.
- **Bench:** `buffer_row_bench` eviction benches must still compile and run.
- **Done (2026-12-21, `9d461d82`).** As specified; `mark_*` now act on open blocks only. Beyond
  the listed GUI files, the test constructors in eleven more `freminal/src/gui/` files and one doc
  comment in `folding.rs` changed, all mechanically (no non-test GUI code read `fid`). The
  handler test `finish_by_correct_fid_only` became `finish_by_correct_key_only`, because
  finishing an outer block now closes the blocks nested in it (R145.4).

##### 145.5 — Handler: latch, repeated markers, implicit close, the reset

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/osc.rs` (`handle_osc_ftcs`,
  `CommandBlockClosure`); `terminal_handler/mod.rs` (the new field);
  `terminal_handler/reset.rs`; `terminal_handler/shell_integration.rs` tests;
  `freminal-terminal-emulator/src/interface.rs` tests;
  `freminal-terminal-emulator/tests/command_end_mode_reset.rs`.
- **What:**
  - `ShellIntegrationPresence` latch as defined above.
  - Repeated markers are no-ops: an `A` while the innermost open block with its key has no `C`;
    a `C` while it already has one; a `D` that matches no open block.
  - An `A` after `C` with no `D` closes implicitly (Q145.3 (a)), and `N` likewise.
  - `running_command_fid` becomes `running_command: Option<MarkerKey>`.
  - `CommandBlockClosure::Closed` for any explicit or implicit close (R145.2, Q145.3b).
  - RIS clears the latch (Q145.4 (a)); DECSTR keeps it.
- **Tests:** reverse `foreign_osc_133_markers_produce_no_command_blocks`,
  `plain_osc_133_markers_without_freminal_tag_produce_no_blocks`,
  `foreign_marker_rejection_is_handled_at_parse_layer`, `an_untagged_d_resets_nothing` and
  `a_d_through_tmux_passthrough_that_is_untagged_resets_nothing`. Add stream-level tests:
  - kitty minimal (`A`, `A;k=s`, `C`, no `D`, `A`);
  - fish with and without freminal's integration (fish's own untagged `A` first, then freminal's);
  - Apple-style `aid` on `A` only;
  - a nested REPL with another `aid`;
  - zsh prompt redraw (145.C1);
  - the latch ignoring a foreign `D` mid-command;
  - RIS and DECSTR;
  - each R145.2 reset case, including through tmux passthrough.
- **Stop if** any GUI consumer (close guard, notifications, fold) needs a change to keep its
  tests green: that is outside this scope and goes back to the lead.
- **Done (2026-12-21, `e923f239`).** As specified; the reset also runs after `A` and `N`.
  `foreign_marker_rejection_is_handled_at_parse_layer` had already gone in 145.2. An `A` or `N`
  with the running command's key ends it even when eviction pruned its block, so no stale claim
  survives; a different-key `A` no longer clears it. New `tests/osc133_foreign_blocks.rs`
  (19 stream tests); no GUI change was needed.

##### 145.6 — Shell scripts move to the canonical form (all three shells)

- **Scope:** `shell-integration/bash/freminal-init.bash`, `shell-integration/zsh/freminal-integration`,
  `shell-integration/fish/vendor_conf.d/freminal.fish`, `shell-integration/README.md`,
  `freminal/src/shell_integration.rs` (version constant), the script behaviour tests under
  `freminal/src/shell_integration/`.
- **What:** emit `OSC 133;A;aid=freminal-<pid>`, `B;aid=…`, `C;aid=…` and `D;<status>;aid=…`, with
  no per-command counter. The pid is `$$` in bash and zsh and `$fish_pid` in fish; a bash
  subshell's `$$` is its parent's, which is correct here.
  - Delete the fid counter machinery and its comments.
  - Keep each marker's emission in one named function per shell (`__freminal_mark_prompt_start`,
    and so on). Task 181 can then re-emit a prompt start from a redraw hook without
    duplicating code.
  - Bump `# freminal-shell-integration v5` → `v6` in all three files and
    `FREMINAL_SHELL_INTEGRATION_VERSION` to `6`.
  - Clean room: written from this plan and the proposal, never from kitty's or Ghostty's GPL
    scripts.
- **Also (from v0.13.2, entry 19.C9; maintainer, 2026-12-21):** fix two stale comments in the
  same change, comment-only:
  - the zsh header says the file is sourced after the user's zsh startup files have run; it
    is sourced during zsh's first startup file, after only the user's own `.zshenv` and before
    `.zprofile`, `.zshrc` and `.zlogin`;
  - the guard comments in the bash and zsh scripts name "the persisted copy in
    ~/.local/share/freminal". The scripts are synced to `shell_integration_dir()`
    (`freminal-common/src/config.rs`); the comments describe its real locations, checked
    against the code.
- **Tests:** each shell's emitted bytes under a fake terminal (the existing
  `sudo_wrapper_tests.rs` pattern): the `aid` is present and constant across prompts, `D` is
  sent before the next `A`, and nothing contains `fid=`. Missing `zsh` or `fish` skips visibly.
- **Done (2026-12-21, `ed69f1cf`).** As specified, with the 19.C9 comments fixed. `__FREMINAL_MARK_A`
  and `__FREMINAL_MARK_B` hold the prompt wrap and `__freminal_mark_prompt_start` prints `A`. The
  bash and zsh strip functions remove both the old and the new wrap. `zsh/.zshenv` got only its
  version marker, which the version test requires. `marker_tests.rs` runs all three shells.

##### 145.7 — Fuzz coverage

- **Scope:** `fuzz/dict/ansi.dict` and its mapping in `xtask/src/fuzz/dictionary.rs` if needed;
  `fuzz/seeds/terminal_state/`; the `terminal_state` oracle module under `fuzz/src/` (new file if
  none fits); `fuzz/nightly-plan.txt` only if minutes must move.
- **What:** OSC 133 is untrusted program output. Add dictionary tokens (`133;A;aid=`,
  `aid=freminal-`, `133;N`, `133;I`, `133;L`, `133;k;`, `k=s`, `err=`, `kitty-shell-cwd://`) and
  byte-exact seeds (kitty minimal, fish mixed, nested `aid`, latch then foreign `D`, RIS
  mid-command, an over-cap `aid`).
  - Add a command-block oracle checked after every step: for every block, `prompt_start_row` ≤
    its later rows; the number of blocks never exceeds the scrollback cap; after the first
    freminal marker, no foreign-origin block is ever opened; no `aid` longer than the cap is
    stored. The oracle reads the snapshot's command blocks, and has unit tests that fail on a
    hand-made violation.
  - Run `terminal_state` for 10 minutes and record exec/s, `cov`, `ft` and findings in the Done
    note.
- **Stop if** the oracle needs an API the snapshot does not expose.
- **Done (2026-12-21, `1cfd5d0c`).** Nine dictionary tokens; eleven `osc133_*` / `osc7_*` seeds.
  The oracle in `fuzz/src/command_blocks.rs` checks the cap, increasing ids, the `aid` cap and
  "no open foreign block beside a freminal one" on every snapshot, legacy path included. The
  planned row-order rule was dropped: markers record the cursor's row and a program may move the
  cursor between them (fold ranges and command history already skip reversed ranges); the
  reproducer is the seed `osc133_cursor_up_between_markers`. 10-minute `terminal_state` run:
  83,236 execs, 138 exec/s at the end, `cov` 29,098, `ft` 133,415, no findings (local corpus,
  not a cold start).

##### 145.8 — Reference data, user docs, config comment, changelog

- **Scope:** `docs/vt/sequences/osc/osc-133-{a,b,c,d,p}.toml`; new `osc-133-n.toml`,
  `osc-133-i.toml`, `osc-133-l.toml`, `osc-133-k.toml`; `docs/vt/sequences/osc/osc-7.toml`;
  `osc-7501.toml` (Q145.6); `docs/vt/concepts/osc-133-freminal.md` (same slug, rewritten); the
  generated `Documents/ESCAPE_SEQUENCE_*.md` via `cargo xtask vt render`;
  `docs/shell-integration.md`; `config_example.toml` (the `reset_input_modes_on_command_end`
  comment, and the `config.rs` doc comment if `site-data` exports it); one `changelog.d/`
  fragment.
- **What:** statuses as implemented (`osc-133-a` `partial` and `osc-133-l` `stub` under
  Q145.5 (b), each with a gap pointing at the follow-up release). The `semantic-prompts` source
  is cited with its section names, and kitty's shell-integration page added as a `de-facto`
  source if it is not already one. The concept page describes the latch, the `aid` rules and the
  one-version acceptance of the old form, in users' words.
- **Verification:** `cargo xtask vt check`, `cargo xtask site-data` (it must still generate),
  `cargo xtask changelog check`, `cargo xtask lint-markdown`.
- **Done (2026-12-21, `36b2ab4e`).** `osc-133-a` and `osc-133-n` `partial` (fresh line), `osc-133-l`
  and `osc-133-k` `stub`, the rest `done`; every gap `low`, none planned. No `Z` entry: the
  proposal names no behaviour to cite. The kitty source already existed. Fragment
  `changelog.d/osc-133-other-shells.toml`.

##### 145.9 — Durable documents and skills

- **Scope:** `Documents/DESIGN_DECISIONS.md` (rewrite "The `freminal=1; fid=<id>` marker
  convention", the Task 170 reset paragraph, "Why we do NOT attempt to detect and disable other
  FTCS emitters", and the line about parity workloads); the `freminal-shell-integration` and
  `freminal-kitty-protocol-work` skills; `Documents/KITTY_PROTOCOL_REFERENCE.md` (the
  program-status prompt note); `Documents/PROFILING.md` and
  `assets/profiling/parity/workloads.sh` (marked workload moves to the new form).
- **What:** record R145.1, R145.2 and the Q145 rulings as the current design, with the reasons
  (spec citations), and the old form's removal schedule (145.C2).
- **Done (2026-12-21, `30581705`).** The `DESIGN_DECISIONS.md` section is retitled "The OSC 133
  marker convention (`aid=freminal-<pid>`)". The parity workload, its test and `PROFILING.md`
  use the new form; the kitty-protocol skill loses its Task 145 stop gate.

##### 145.10 — Performance gate

- **Scope:** read-only measurement plus a results note here.
- **What:** callgrind Ir against `main` for the `buffer_row_bench` eviction benches (command
  blocks every N lines) and an ANSI-parser bench over an OSC 133-dense stream (add one to the
  existing parser bench file if none covers OSC 133; `freminal-bench-table` names it). Gate:
  above +2% is explained here; above +5% stops. `CommandBlock` grows by an enum tag plus
  `Option<String>`. Its size is reported, but it is not `Cell` or `Row`.
- **Done (2026-12-21).** Callgrind Ir, base `60bc2fd2` against `a9f77709`, one run each, driven
  through `TerminalState::handle_incoming_data` (so parser, handler and buffer together) by a
  scratch driver outside the repo. No new bench was needed: `bench_parse_osc_heavy` (`prompts`)
  and `buffer_row_bench`'s eviction benches already cover OSC 133, and both compile.

  | Workload                                         | Base                  | Branch                | Change     |
  | ------------------------------------------------ | --------------------- | --------------------- | ---------- |
  | `osc133_tagged`: 400 old-form A/B/C/D cycles     | 24,483,150            | 24,642,171            | +0.65%     |
  | `osc`: OSC 8 links plus 100 untagged prompts     | 11,849,390            | 11,943,522            | +0.79%     |
  | `evict_blocks`: 14,000 lines, a prompt every 20  | 177,498,043           | 176,139,439           | -0.77%     |
  | `evict_dense`: 14,000 lines, a prompt every line | 1,158,222,343         | 1,163,823,467         | +0.48%     |
  | `text_lines` / `parse` / `ascii` (no OSC 133)    | 1.72M / 1.11M / 1.61M | 1.70M / 1.09M / 1.59M | -1% to -2% |
  | `osc133_aid`: 400 `aid=freminal-` cycles         | 19,780,415            | 21,918,590            | +10.8%     |
  | `osc133_foreign`: 400 fish-style untagged cycles | 16,829,801            | 17,952,918            | +6.7%      |

  The gate passes on every workload whose work is the same on both sides. The last two rows are
  not like for like: base dropped both marker forms at the parser, and the branch builds, marks
  and closes a command block for each cycle, about 5.3k and 2.8k Ir per prompt. That is the
  feature (R145.1, R145.3). 145.C5 and 145.C6 were fixed before this measurement (before them:
  `osc133_tagged` +10.9%, `evict_dense` +35%). `CommandBlock` grows from 168 to 176 bytes; it is
  neither `Cell` nor `Row`, and there is at most one per retained prompt.

#### 145 — Execution order

145.1 is independent and may run first or alongside 145.2. Then 145.2 → 145.3 → 145.4 → 145.5
in order: shared types first, each leaving the suite green. 145.6 starts after 145.5, since the
scripts' new form must be accepted end to end before the scripts emit it. Then 145.7, 145.8,
145.9 and 145.10. One editor for the shell scripts throughout (Lane E).

#### 145 — Cleanup entries

- **145.C1 — zsh prompt redraw duplicates the block.** *Surface:* zsh emits `A`/`B` from
  `PROMPT`, so a redraw re-emits `A` with the same `fid` and `start_command_block` opens a second
  block. *Impact:* duplicate gutters and fold entries after a redraw. *Fix:* R145.1's
  repeated-`A` no-op (145.5). *Verification:* a stream test with two `A`s and one key, then one
  block. *Scheduled:* 145.5. **Done** in `e923f239` (`a_repeated_prompt_start_*` stream tests).
- **145.C2 — Remove the old `freminal=1;fid=` form.** *Surface:* `parse_ftcs_params`'s legacy
  branch. *Impact:* none while accepted; R145.1 limits it to one version. *Fix:* delete the
  branch, its tests and its docs mention. *Verification:* the reversed tests. *Scheduled:* the
  first release after v0.13.4; the maintainer gives it a task number when that version is
  activated.
- **145.C3 — `133;Z` warns.** *Surface:* the proposal's own fish example sends `Z` on shell exit,
  and freminal warns on it as unrecognised. *Impact:* log noise. *Fix:* consume `Z` at debug
  level with a `stub` entry. *Scheduled:* 145.3 and 145.8. **Done:** code in `1fbdca75`; the
  `osc-133-z` `stub` entry cites the proposal's "Standard options" and "Omitted-newline sequence",
  where `Z` is named beside `D` but never defined, so freminal still does nothing with it.
- **145.C4 — Fresh-line (`L`, and on `A`/`N`).** *Surface:* R145.8 defers it. *Impact:* a
  prompt after output without a final newline starts mid-line (today's behaviour). *Fix:*
  implement the proposal's fresh-line with its own tests and a visible-behaviour review.
  *Scheduled:* `FUTURE_PLANS.md` B.25; it is not in v0.13.4 because it changes the cursor at
  every prompt from every emitter and needs its own visible-behaviour pass.
- **145.C5 — OSC 133 cost on the tagged workload.** *Surface:* the early callgrind read after
  145.5 (driver `/tmp/opencode/irdrv145`, base `60bc2fd2`): `osc133_tagged` (old-form markers,
  the same work on both sides) 24.48M → 27.16M Ir, +10.9%. *Cause:* `is_primary_prompt_start`
  re-scans every OSC 133 body (B, C and D too, about 1.2M), and `finish_open_blocks_from` walks
  the block deque from index 0 on every close (about 0.96M). *Fix:* derive the prompt-start
  signal from the parsed marker (scan only when parsing failed), and start the close walk at the
  matched index. *Verification:* the 145.10 gate. *Scheduled:* 145.10, before its measurement.
  **Done** in `05d1fd47`: 27.16M → 25.20M Ir (+2.9% over base; the rest is key matching).
- **145.C6 — Open-block lookup walks every retained block.** *Surface:* the 145.10 probe
  `evict_dense` (a prompt cycle on every line, 14,000 lines): 1,158M → 1,567M Ir, +35%, about
  29k Ir per prompt at the 10,000-block cap. *Cause:* `innermost_open_index` scans backwards
  over every block on each `A`, normally with nothing open. *Fix:* `CommandBlockLog` keeps an
  exact open-block count, maintained by every mutator (closure-based mutable access so `end_row`
  cannot change behind it), and the lookup returns at once when nothing is open. *Verification:*
  count tests, debug recount, the probe. *Scheduled:* 145.10, before its results note.
  **Done** in `a9f77709`: `evict_dense` +35% → +0.48%.
- **145.C7 — `err=` disagrees with the proposal.** *Surface:* `exit_status` in
  `freminal-common/src/buffer_states/ftcs.rs`, implementing R145.10. Re-reading the proposal's
  `D` command and "Standard options" during 145.10: an empty `err=` is success, and **any
  non-empty value is an error, "even 0"**, need not be an integer, and takes precedence over the
  positional code. R145.10 (recommended by the lead from an incomplete reading) maps `err=0` to
  exit code 0, so a success, and `err=CANCEL` to no code, so status unknown. *Impact:* a program
  using `err=` the proposal's way gets success or unknown where it meant failure: wrong gutter
  colour, notification and status. Nothing freminal itself emits uses `err=`. *Fix options:* (a)
  keep R145.10; (b) follow the proposal: any non-empty `err=` is a failure, a numeric one keeps
  its number and a non-numeric one needs a "failed, no numeric code" status. `CommandBlock`
  stores `exit_code: Option<i32>` and derives status from it, so (b) is a type change reaching the
  GUI's status consumers. *Verification:* parser tests for `err=0`, `err=CANCEL`, `err=` and
  precedence; a GUI status test for the new case. *Scheduled:* Task 145, after the maintainer
  rules on (a) or (b); raised in the 145 lead's report.
  **Ruled (b), R145.11, 2026-12-21. Done** in `7465fb10`: `FinishStatus::{Failed,
  FailedWithoutCode}`, `CommandBlock.verdict: FinishVerdict`, `CommandStatus::FailedWithoutCode`
  (failure gutter, error notification with no number, history badge `ER`).
- **145.C8 — `B` and `C` without an `aid` miss a block opened with one.** *Surface:* the final
  review (R2): an emitter that puts `aid` on `A` only (`A;aid=123`, `B`, `C`, `D;0`) gets its
  block closed by R145.4's aid-less foreign `D` rule, but its `B` and `C` match nothing, so the
  block has no command or output row, no `executed_at`, and `running_command` is never set (no
  close guard, duration includes typing). *Fix options:* (a) keep it, documented; (b) extend
  R145.4's fallback to `B` and `C`: a foreign `B`/`C` with no `aid` acts on the innermost open
  foreign block. (b) extends a ruling, so it waits for the maintainer. *Verification:* the
  pinning test `osc133_foreign_blocks` (aid on `A` only) flips under (b). *Scheduled:* Task 145,
  after the maintainer rules; raised in the 145 lead's report. **Ruled (b), R145.12, 2026-12-21.**
  **Done** in `4cf4a744` (`marker_target_index`; seed `osc133_aid_on_a_only`). Ir after it:
  `osc133_foreign` 17,928,731 (was 17,952,918), `osc133_aid` 21,977,560 (was 21,918,590).
- **145.C9 — "Open" meant `end_row` unset.** *Surface:* the final review (R6):
  `drop_alternate_marks` clears `end_row` on a block finished on the alternate screen, so the
  lookups (`innermost_open_index`, `remove_open_blocks`, `open_count`) saw a finished block as
  open; a later `A`/`N`/`D` with its key re-finished it (duplicate event, overwritten exit code,
  spurious reset). *Fix:* `CommandBlock::is_open()` (`finished_at` unset, as `status()`) used by
  the log, the lookups and the fuzz oracle. *Verification:* an alternate-screen test. *Scheduled:*
  the review-fix round of Task 145. **Done** in `7465fb10`.

- **Final review (2026-12-21).** Whole-branch review: R1 fish empty prompts (fixed), R2 → 145.C8,
  R3–R5, R7, R9–R13, R15, R16 fixed, R6 → 145.C9 (fixed), R8 commented as defensive, R14 scope note
  corrected; all in `7465fb10`. Re-review of that round: ten findings (wording, docs, `Display`
  and nesting tests), all fixed in `69699078`.

#### 145 — Cross-lane notes

- **Task 181 (next in Lane E):** 145.6 keeps each marker's emission in one named function per
  shell, so a redraw-on-reset hook can call the prompt-start function. Under Q145.4 (a), RIS
  clears the latch, and the redrawn prompt's `A` re-latches at once.
- **Task 211 (Lane E):** `cl=` (proposal) and `click_events=` / `special_key=` (kitty) are parsed
  as ignored options in 145. 211 extends `PromptStart` with them and needs `MarkerKey` to find
  the prompt's input region.
- **Task 186 (merged):** Q145.6 changes which `A` counts as a prompt start for program status.
- **Lane D (Tasks 201, 202) and Lane C:** no shared files found. Task 203 and 211 share
  `input.rs`, as recorded above; 145.4 touches only test constructors there.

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
