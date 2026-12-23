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
On 2026-12-22 the maintainer added Task 216 (hide a nightly older than the release on the
website), after the v0.13.3 release showed v0.13.3's entries as unreleased, and Task 217
(nightly fuzz keeps crash details), after issue #690's two crashes on `main` left no backtrace. Task 218 (shell tests isolated from the host's `/etc`) was added and
activated on 2026-12-22, after the nix-darwin package build failed a bash marker test; its
activation found that the injected bash reads no system startup file, and Task 219 was added
the same day (R218.1).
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

| Lane | Area               | Order                             | Note                                               |
| ---- | ------------------ | --------------------------------- | -------------------------------------------------- |
| A    | Buffer correctness | 207 → 213 → 194 → 142 → 143 → 193 | Strictly sequential                                |
| B    | PTY                | 199                               | Also closes 197.C3 and 102.C42                     |
| C    | Parser and render  | 196 → 144 → 200                   | 200 waits for Lane A's 194                         |
| D    | GUI and policy     | 203 → 202 → 201 → 214 → 215 → 180 | 180 last: it rewrites the strip                    |
| E    | Shell integration  | 145 → 181 → 219 → 211             | One editor for the shell scripts                   |
| F    | Infrastructure     | 217, 218, 208, 209, 210, 216      | 209 before Lane D reaches 202; 208 with maintainer |
| —    | Maintainer         | 212                               | macOS run by the maintainer; no lane               |
| —    | Blocked            | 105, 189                          | Windowing stack; see the stubs                     |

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
  keeps the shell scripts with one editor. Task 219 changes the bash script's startup and
  follows 181 for the same reason; it needs Task 218's host-startup hook. Task 211 builds on
  the command-block model Task 145 changes.
- **Lane F.** The tasks share no code and may run in any order, except that Task 209
  lands before Lane D reaches Task 202. Task 218 went first, because it unblocks the downstream
  nix-darwin build. Task 217 is next: it is small, and each nightly without it can lose
  another crash. Task 216 (done in the website repository) was not prioritised. Task 208
  runs in a dedicated session with the maintainer, who owns the cache and its secret.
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
| 145 | Kitty Shell-Integration Compatibility     | v0.13.4   | M     | Complete    | 129; R145.1, R145.2 ruled          |
| 180 | Tab Groups and Tab Bar Revamp             | v0.13.4   | L     | In progress | 97                                 |
| 181 | Shell Prompt After Reset Terminal         | v0.13.4   | S     | Stub        | 170                                |
| 105 | Kitty Drag & Drop (OSC 72)                | v0.13.4   | XL    | Planned     | 102, 133; windowing DnD capability |
| 189 | Kitty Keyboard: Lock-State Bits           | v0.13.4   | S     | Stub        | 137; winit lock state              |
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | Complete    | 197                                |
| 200 | SGR Decoration Completion                 | v0.13.4   | L     | Stub        | 104, 140                           |
| 201 | Program-Status Attention                  | v0.13.4   | M     | In progress | 76, 186                            |
| 202 | Kitty File Transmission Consent           | v0.13.4   | M     | In progress | 133, 146, 148, 187                 |
| 203 | Triple-Click Line Selection on Wide Words | v0.13.4   | S     | Stub        | 104                                |
| 207 | Wide-Glyph Integrity Across Buffer Ops    | v0.13.4   | L     | Complete    | 104, 195                           |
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
| 212 | macOS Option-as-Alt Check (137.C17)       | v0.13.4   | S     | Stub        | 137, 152; maintainer macOS run     |
| 213 | DECLRMM Full-Width Region Scroll          | v0.13.4   | M     | In progress | 117, 177; Lane A after 207         |
| 214 | OS Dark-Mode Preference as an Enum        | v0.13.4   | S     | Stub        | 52, 183                            |
| 215 | Keep a Scrolled-Back View Through Output  | v0.13.4   | M     | In progress | 159, 177; R215.1 ruled             |
| 216 | Website: Hide a Stale Nightly             | v0.13.4   | S     | Complete    | 19; Lane F, after 208–210          |
| 217 | Nightly Fuzz Keeps Crash Details          | v0.13.4   | S     | Stub        | 165, 195; Lane F, first            |
| 218 | Shell Tests Isolated From the Host's /etc | v0.13.4   | S     | Complete    | 145; Lane F, after 217             |
| 219 | Bash Reads the System Startup Files       | v0.13.4   | M     | Stub        | 218; Lane E, after 181             |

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
  as `FUTURE_PLANS.md` B.39).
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
  *Scheduled:* `FUTURE_PLANS.md` B.39; it is not in v0.13.4 because it changes the cursor at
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
- **145.C10 — Empty Enter marks the empty prompt as failed (bash, zsh).** *Surface:* the bash
  3.2 pty run for PR #692's macOS failure: after `false`, an empty Enter makes `PROMPT_COMMAND`
  (zsh: `precmd`) send `D;1;aid=…` with the previous `$?`, so the empty prompt's block is shown
  as failed. Pre-existing (v5 did the same with its `fid`). *Fix:* as fish already does, send a
  code-less `D;aid=…` when no `C` was sent since the last prompt; the proposal omits the code for
  a command that never ran. *Verification:* `marker_tests` cases for both shells, run under bash
  5 and bash 3.2. *Scheduled:* the PR #692 fix round. **Done** in `2ee15e21`; the first prompt
  no longer sends `D;0` (it never matched a block), as in fish.
- **145.C11 — bash's DEBUG filter hid `_`-named commands and fired before the first prompt.**
  *Surface:* CodeRabbit on PR #692 (comment 5012635033), confirmed through the real DEBUG trap in
  an interactive bash 3.2.57 and 5.3 under a pty. The trap skipped every command matching `_*`,
  so a user's `_build` that exits 3 sent no `C` and, after 145.C10, a code-less `D` that lost the
  failure. The same run showed that a command after the script in `.bashrc` got a `C`, and the
  first prompt then sent `D;0`. zsh's `preexec` and fish's `fish_preexec` have no such filter.
  *Fix:* the trap emits `C` only after the prompt hook has armed it, and it tells prompt
  machinery apart by an exact match against a whole `PROMPT_COMMAND` entry instead of the `_`
  prefix. A sentinel at the front of `PROMPT_COMMAND` was rejected because it would clobber
  `$?` and `PIPESTATUS` for the entries after it. *Verification:* `marker_tests` through the real
  trap: `_build` gives `D;3`, an empty line with an underscore-named prompt hook gives no `C`,
  and an rc command after the source gives nothing before the first `A`; run under bash 3.2.57
  and 5. *Scheduled:* the PR #692 fix round. **Done** in the commit after `6dd27e59`
  (tests drive an interactive bash through the real trap; array `PROMPT_COMMAND` on bash 5.1+).
  Second round (CodeRabbit 5013225261): on bash 4.4+ a PS0 fragment (no fork, prints nothing,
  ignored when PS0 is rendered inside a function) marks a submitted line, so a typed command equal
  to a `PROMPT_COMMAND` entry keeps its `C`; the whole-entry text match remains only for bash
  < 4.4, where that case is a documented limit. A top-level `${PS0@P}` render from a prompt hook
  still counts as a submission (documented limit). Checked by hand with bash-preexec 0.7.0 and
  Starship 1.28.0 in both load orders: one `C` per command, status kept, their hooks unchanged.
- **145.C12 — Starship loaded after the bash script removes the A/B wrap.** *Surface:* the
  bash-preexec/Starship check for 145.C11, confirmed on `main`'s script too (pre-existing).
  Starship wraps a string `PROMPT_COMMAND` as `starship_precmd_pre`, the old entries,
  `starship_precmd_post`; our hook is re-armed to the end only for an array `PROMPT_COMMAND`, so
  `_post` rewrites PS1 after our wrap and no `A`/`B` reach the terminal (`C`/`D` stay correct).
  *Impact:* no prompt marks or command blocks start for bash + Starship when Starship is
  initialised after freminal's script (the usual order with automatic injection). *Approach:*
  not a plain move-to-end: after `starship_precmd_post` the `$?` our hook reads is no longer the
  command's status, so the wrap must be re-applied after `_post` while the status is still taken
  before it (for example a status capture early and a wrap-only step last). *Verification:* a
  marker test with a stand-in framework that wraps `PROMPT_COMMAND` the same way, plus a manual
  Starship run. *Scheduled:* fixed in PR #692 (orchestrator ruling, 2026-12-22). **Done** in the
  commit after `1bc2639e`: the wrap is a separate `__freminal_wrap_prompt` entry kept last in
  `PROMPT_COMMAND` (string or array), moved only when PS1 reached the main hook unwrapped; the
  main hook stays put and returns the status it read. No front entry and no Starship names.
  Limits: the first prompt after a framework rewrites `PROMPT_COMMAND` has no A/B (bash already
  runs the old string); bash 3.2 clears `PIPESTATUS` under any DEBUG trap. Real Starship 1.28.0
  and bash-preexec 0.7.0 checked by hand in every order on bash 5.3.
- **145.C13 — bash 5.3 with `promptvars` off shows the wrap's `\[`/`\]`.** *Surface:* checking
  CodeRabbit 5014043608 (PS0 under `shopt -u promptvars`) on PR #692. In a real pty on bash
  5.3.20 with `promptvars` off, bash still decodes `\033` but prints `\[` and `\]` literally, so
  every prompt shows them around the A/B markers; 3.2.57 and 4.4.18 do not. *Impact:* visible
  noise in the prompt for bash 5.3 users with `promptvars` off; markers still arrive. *Fix:* with
  `promptvars` off, wrap with readline's raw ignore bytes (`\001` … `\002`) instead of `\[`/`\]`;
  the strip removes either form. *Verification:* marker tests switching `promptvars` off and on,
  and a pty check of prompt width on 3.2, 4.4 and 5.3. *Attempted* in the PR #692 fix round and
  backed out: bash 3.2.57's readline does not treat raw `\001`/`\002` in PS1 as zero-width (a
  pty run with a 40-character line scrolls early), so the raw form needs a version gate whose
  cut-off (where `\[` starts printing literally with `promptvars` off) is between 4.4.18 and
  5.3.20 and has not been tested. *Scheduled:* Task 181 (Lane E, shell scripts), as a subtask
  added at its activation: find the cut-off and gate the raw wrap on it.
- **145.C14 — Parent-aid strip tests failed when the shell's pid began with `111`.** *Surface:*
  one unexplained `zsh_strip_removes_old_and_new_wrap_only` failure in the PR #692 fix round.
  `assert_one_current_wrap` asserted that the prompt does not contain `freminal-111` (the
  fixture's parent aid), which the current aid `freminal-<pid>` contains whenever the pid starts
  with `111` (about 0.24% of runs with `pid_max` 4194304). Affected the bash and zsh tests.
  *Fix:* the parent aid is `freminal-0111`; no pid starts with `0`. *Verification:* the strip
  tests on bash 3.2.57, 4.4.18, 5.3.20 and zsh. **Done** in the PR #692 fix round.

- **Final review (2026-12-21).** Whole-branch review: R1 fish empty prompts (fixed), R2 → 145.C8,
  R3–R5, R7, R9–R13, R15, R16 fixed, R6 → 145.C9 (fixed), R8 commented as defensive, R14 scope note
  corrected; all in `7465fb10`. Re-review of that round: ten findings (wording, docs, `Display`
  and nesting tests), all fixed in `69699078`.
- **PR #692 review (2026-12-22).** CI: the bash marker test used `${PS1@P}` (bash 4.4+), so macOS's
  bash 3.2 lost the A/B output; the script itself works on bash 3.2 (checked with a local 3.2.57
  build, interactively and in the marker tests), and the test now renders `PS1` portably. A
  rustdoc link to a private item broke `check-docs`. CodeRabbit: ten findings, nine fixed (an
  aid-less `D` closing a nested prompt dropped the outer running claim; bool parameters; inherited
  wrappers with another pid; `BASH_ENV`; `k`/`Z` `not-planned`; docs on the persistent marker
  choice); the OSC 7 kitty citation was unverified and is removed rather than replaced by kitty's
  GPL script. All in `2ee15e21`, with 145.C10.

#### 145 — Cross-lane notes

- **Task 218 (Lane F):** the test-hermeticity follow-up to this task's marker tests; the
  nix-darwin package build failed `bash_underscore_command_gets_c_and_its_exit_status` because
  the host's `/etc/bashrc` reset `PATH`.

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
  with its deterministic `BTreeMap` key order); the new fields need both.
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

### 180 — Activation (2026-12-22)

Activated on branch `task-180/tab-groups`, cut from Task 215's branch (215 → 214 → 201 → 202,
none merged yet). Status: **rulings recorded (R180.n); the independent subtasks run first.** R180.1, R180.14
and R180.15 are with the maintainer.

#### 180 — Survey: the code as it is

- **Tab bar.** `show_tab_bar` (`freminal/src/gui/menu.rs`) draws the strip in a top or bottom
  panel (`[tabs] position`). Each tab is `show_single_tab`. `tab_frame` sets fill and stroke
  from `TabLook` (active, hovered, idle, plus a bell blend). Inside the tab are the status icons
  (broadcast, echo-off lock, bell, Task 201's program-status badge), a truncating label button
  and a close button. The strip ends with the overflow chevron and a plain-text `+` button
  (`ChromeIcon::Plus` exists but is unused there).
- **Height.** Height has no constant. It comes out of the tab frame's `Margin::symmetric(8, 4)`,
  the stroke, and the content row forced to `interact_size.y`. Rounding is
  `menu_corner_radius`: 4 on Modern, 0 on Retro. The margins are the same on both profiles.
- **Context menu and rename.** A tab's right-click menu has two entries: "Rename Tab…" and
  "Clear Custom Name". Rename is an in-strip `TextEdit` that counts as an overlay.
- **Layout.** `layout_tab_strip` (`tab_strip_layout.rs`) is pure and assumes every item is one
  equal-width tab, between `TAB_MIN_WIDTH` 125 and `TAB_MAX_WIDTH` 245. It finds one sticky
  contiguous run that always holds the active tab, and the overflow dropdown lists every tab.
  Live-egui guard tests re-measure the tab reserve under both profiles, so changing the frame
  margins trips them by design.
- **Drag.** `tab_drag.rs` freezes slot geometry at pickup and works only within the shown run.
  A drop is one `TabBarAction::Reorder { from, to }`.
- **Tab state.** `Tab` (`tabs.rs`) has `id`, `pane_tree`, `active_pane`, `zoomed_pane`,
  `custom_name`, `has_pending_event` and `broadcast_input`. `TabManager` is per window.
  `add_tab` appends and activates. Moving a tab to another window does not exist anywhere.
- **Damage.** `TabBarSample` (`chrome_damage.rs`) samples tab ids, the active id, titles and
  `TabBadges`. Group membership, group name, colour and collapse state must be added or their
  changes will not repaint. Drag, popup and tooltip already travel as `ChromeSignals`. Bar
  geometry is covered by `ChromeLayoutSample`'s head rects.
- **Style.** `[chrome] profile` already selects a `StyleProfile` (`Modern`, the default, is
  rounded and roomy; `Retro` is square and dense). The profile is already a `VisualPreview`
  field.
- **Keys.** The tab `KeyAction`s are `NewTab`, `CloseTab`, `NextTab`, `PrevTab`,
  `SwitchToTab1`–`9`, `MoveTabLeft`, `MoveTabRight` and `RenameTab`.
- **Layouts.** `LayoutTab` has `title`, `custom_name`, `active` and `panes`, and `LayoutWindow`
  holds `tabs`. There is no `deny_unknown_fields` and no format version. Old layouts therefore
  load unchanged if every new field defaults, and an older freminal reading a new layout drops
  groups silently. `build_layout` / `apply_layout_to_window` (`layout_ops.rs`) are the save and
  apply paths. The auto-save fingerprint hashes the serialised TOML, so group changes reach
  `last_session.toml` with no extra wiring.
- **Fuzz.** `layout_toml` parses, validates, resolves, then checks a byte-exact
  serialise → parse → serialise round trip. It has 9 seeds, a dictionary, and 2 nightly
  minutes.
- **Benches.** `freminal/benches/tab_bar_bench.rs`, group `tab_bar`, drives the real
  `show_tab_bar`. Its IDs are `few_tabs/4`, `overflow/40`, `long_titles/8` and `mid_drag/8`.
  `chrome_gallery` and `chrome_cost_bench` use synthetic `selectable_label` tabs, not the real
  bar.
- **Docs.** `docs/layouts.md` documents layout files. There is no user page about tabs.

#### 180 — Survey: Chromium and Brave behaviour

These come from Google's Chrome help pages ("Manage tabs in Chrome", "Use tab groups with your
keyboard") and the `chrome.tabGroups` extension API reference. Brave has the same behaviour.
This describes what the browsers do; no code or assets were looked at or copied.

- **Creating and editing a group.**
  - The tab menu has "Add tab to group" → "New group" or an existing group, and "Remove from
    group".
  - Creating a group opens a small editor: a name field (Enter confirms) and colour swatches.
  - Right-clicking the group's header (its name, or a coloured circle when unnamed) gives:
    name, colour, "New tab in group", "Ungroup", "Close group", and "Move group to new window".
- **Colours.** There is a fixed set of nine: grey, blue, red, yellow, green, pink, purple, cyan
  and orange. Users cannot pick an arbitrary colour.
- **Collapse.**
  - Clicking the header toggles collapse, and a collapsed group shows only its header.
  - From the keyboard, collapse is toggled with Space or Enter on the focused header. The tabs
    of a collapsed group cannot be selected.
- **Lifetime and order.** A group disappears when its last tab leaves or closes. A group's tabs
  are always contiguous.
- **Moving.**
  - Dragging a tab into a group joins it, and dragging it out leaves.
  - Dragging the header moves the whole group.
  - From the keyboard, Ctrl+Left and Ctrl+Right move a focused tab or group.
- **Shortcuts.** There are no default shortcuts for group actions.
- **Between windows.** Groups and tabs can move between windows ("Move tab to another window",
  `tabGroups.move` with a `windowId`).
- **Out of scope here.** Closed groups are saved and reopenable (sync and bookmarks), multiple
  tabs can be selected for bulk actions, and tabs can be pinned. None of this is in Task 180's
  scope.

#### 180 — Questions for the maintainer

Each question below gives the options, a recommendation, and the reason for it.

- **Q180.1 — Is the "modern" pill look a selectable style or a replacement?**

  | Option | What it means                                                                      |
  | ------ | ---------------------------------------------------------------------------------- |
  | (a)    | The pill look is the `Modern` profile's tab bar. `Retro` keeps square, dense tabs  |
  | (b)    | A new `[tabs] style` option (`"pills"` or `"classic"`), independent of the profile |
  | (c)    | Pills replace the current tabs under both profiles                                 |

  **Recommendation: (a).** `StyleProfile` already exists for exactly this split ("Modern:
  rounded, roomy; Retro: square, dense"). It is already wired through config, Settings, Nix and
  `VisualPreview`. So (a) needs **no new config option**.

  (a) **changes the default look**, because `Modern` is the default. The user-visible change is
  pill tabs and a shorter bar for everyone who has not chosen `retro`, and needs a changelog
  fragment.

  (b) costs the whole config ritual plus a `VisualPreview` field, and adds a second axis to
  combine with the profile. (c) removes the dense look some users chose `retro` for.

- **Q180.2 — The pill geometry and bar height (R97.1 says it must be in chrome points).**
  Recommendation for `Modern`:

  - **Pill.** Inactive tabs have no fill and no border, and get a hover fill. The active tab is
    a filled pill (`chrome_surface_active`) with an 8 pt corner radius.
  - **Spacing.** Pills are separated by a 4 pt gap in place of today's `3 × item_spacing.x`
    (24 pt on Modern).
  - **Height.** The tab frame's vertical margin goes from 4 pt to 2 pt per side. The panel's own
    vertical margin is trimmed so the bar is 6–8 pt shorter than today. 180.0 measures today's
    height exactly, so this ruling can be stated as "shorter by N pt" against that number.
  - **Widths.** `TAB_MIN_WIDTH` and `TAB_MAX_WIDTH` stay. The guard tests re-measure them.

  For `Retro`: today's square tabs keep their geometry and get the group chip and colour line in
  square form.

  The alternative is to keep inactive tabs outlined (today's look, rounded). Pills without fills
  are what the request names ("floating pill tabs").

- **Q180.3 — How group colours map to the theme.**

  | Option | What it means                                                                   |
  | ------ | ------------------------------------------------------------------------------- |
  | (a)    | A fixed named set resolved from the theme's ANSI colours, with a contrast floor |
  | (b)    | An authored list of group colours per theme                                     |
  | (c)    | Fixed sRGB colours that ignore the theme                                        |

  **Recommendation: (a).** Under (a), a group stores a **name**, so it follows a theme change.
  The eight names map as follows:

  | Name    | ANSI slot |
  | ------- | --------- |
  | red     | `ansi[1]` |
  | green   | `ansi[2]` |
  | yellow  | `ansi[3]` |
  | blue    | `ansi[4]` |
  | magenta | `ansi[5]` |
  | cyan    | `ansi[6]` |
  | grey    | `ansi[8]` |
  | orange  | derived   |

  Orange is the midpoint of red and yellow in OKLab, because ANSI has no orange slot. Chip text
  is the darker or lighter of `background` and `foreground`, whichever has more contrast with
  the chip colour.

  `DESIGN_DECISIONS.md` warns against borrowing ANSI slots for **chrome surfaces**, because
  `ansi[0]` can be nearly the background. The chromatic slots 1–6 are authored to stand out
  against the background, though. So the rule is a resolver floor applied to the whole class,
  not tuning per theme: when a slot's contrast against `chrome_surface` is below 3:1, use the
  bright slot (`ansi[9..14]`, or 7 for grey) instead.

  (b) would mean inventing colours for 27 themes, which breaks the "transcribed, never
  invented" rule. (c) clashes with every theme.

- **Q180.4 — May users pick a custom colour?** **Recommendation: no.** Only the eight names are
  offered, as Chromium offers nine. A custom RGB value would not follow the theme, and it would
  need a colour picker and a free-form layout value. If wanted later, it can be added as a
  ninth `custom` value in a later version.

- **Q180.5 — Collapse, and what happens to the active tab.**
  - **Recommendation for collapse.** Clicking the chip toggles collapse, as Chromium does. A
    collapsed group draws only its chip, showing the name and the number of tabs.
  - **The active tab inside a collapsing group.** Collapsing a group that holds the active tab
    activates the nearest tab outside it: to the right, or else to the left.
  - **When there is no tab outside the group,** collapse is unavailable: the chip click does
    nothing and the menu entry is disabled. Chromium opens a new tab in this case. For a
    terminal that means spawning a shell nobody asked for.
  - **Activating a tab inside a collapsed group expands the group.** This covers the overflow
    menu, `SwitchToTabN`, and a bell or notification activation.

- **Q180.6 — Keyboard navigation over collapsed groups.** **Recommendation:**
  - `NextTab` and `PrevTab` skip the tabs of collapsed groups.
  - `SwitchToTab1`–`9` keep counting every tab in strip order, and expand the group if needed.
    Their numbers then never shift when a group collapses.
  - The alternative is that the numbers count only visible tabs.

- **Q180.7 — Attention inside a collapsed group.** **Recommendation:** the chip of a collapsed
  group shows the strongest attention among its tabs, so a hidden tab's event is not missed.
  That means the bell, and the program-status badge, highest first:

  1. Error
  2. Blocked
  3. Done
  4. Working

  Chromium does not do this, but a terminal's background tabs carry events that a browser's
  don't.

- **Q180.8 — Collapsed groups and the overflow dropdown (Task 97).** **Recommendation:**
  - **Strip items.** The layout's items become **chips and tabs**. A chip has its own measured
    width (its name, held between a small minimum and `TAB_MIN_WIDTH`). Tabs share what is left,
    as today.
  - **The shown run** is still one contiguous, sticky run of items that holds the active tab.
    A collapsed group is one chip-sized item.
  - **Overflow.** The dropdown lists every group as a non-clickable header, with its tabs
    indented below, followed by the ungrouped tabs in order. Tabs of collapsed groups are
    listed too, and choosing one expands its group (Q180.5).
  - **Why.** Collapse is the main way to save room, so it must take effect before overflow.

- **Q180.9 — Dragging.**
  - **Recommendation for dragging a tab:**
    - A tab dropped strictly inside a group's run joins that group.
    - A tab dropped on the boundary of its own group stays in it.
    - A tab dropped on the boundary of another group, or between ungrouped tabs, leaves its
      group.
  - **Dragging a chip** carries the chip and all of the group's tabs as one block. A chip drag
    is allowed only when the whole group is inside the shown run, or the group is collapsed.
    This keeps Task 97's "drag only within the shown run" rule.
  - **Invariant.** Groups stay contiguous after every drop, by construction, and this is
    property-tested.
  - **Keyboard moves.** With `MoveTabLeft` and `MoveTabRight`, a step across a group boundary
    first joins or leaves the group without moving, as in Chromium.

- **Q180.10 — Tabs and groups between windows.** Moving a tab between windows does not exist in
  freminal today. **Recommendation:** groups are per window, and moving across windows is out
  of scope for Task 180. Its natural home is a later "move tabs and groups between windows"
  entry.

  **May I record that as FUTURE_PLANS B.63?** Saved and reopenable closed groups would be a
  second candidate (B.64 if you want it; I'll ask for the number).

- **Q180.11 — Keybindings (`BindingMap` ritual).** **Recommendation:** add three `KeyAction`s
  with **no default binding**, as Chromium has none. This also keeps freminal from taking more
  Ctrl+Shift chords from programs in the terminal. The three are:
  - `AddTabToNewGroup`, which groups the active tab and opens the group editor;
  - `RemoveTabFromGroup`;
  - `ToggleTabGroupCollapsed`, which acts on the active tab's group.

  Each gets a menu entry and a `config_example.toml` entry.

  The alternative is default chords. A free Ctrl+Shift chord would have to be found and
  checked against every existing binding.

- **Q180.12 — Context menus, the group editor, and closing a group.**
  - **Tab menu.** Add "Add Tab to New Group", "Add Tab to Group", with a submenu listing each group, and "Remove
    from Group" next to Rename and Clear Custom Name.
  - **Chip menu.** A left click toggles collapse. A right click opens the **group editor**
    popup: a name field, eight colour swatches, "New Tab in Group", "Ungroup" and "Close
    Group".
  - **Opening the editor.** Creating a group opens the editor with the name field focused.
    New groups get the colour used least in the window, in the order of Q180.3's table.
  - **Overlay.** The editor is an overlay with a text field (`freminal-modal-input-suppression`).
  - **Closing a group** closes every tab in it through the existing close guard. That is one
    confirmation covering all running commands, the same way closing a window is guarded.

  **Sub-question: is "Close Group" in scope?** Recommendation: yes, with that one guarded
  confirmation.

  "Move group to new window" is left out (Q180.10).

- **Q180.13 — Where a new tab goes.** **Recommendation:** leave `NewTab` (`+` and the shortcut)
  unchanged: it appends an ungrouped tab, as Chromium's new tab does. "New Tab in Group" in the
  chip menu adds a tab at the end of that group. A split never changes groups.

- **Q180.14 — Layout format.**

  | Option | What it means                                                                       |
  | ------ | ----------------------------------------------------------------------------------- |
  | (a)    | A `[[tab_groups]]` table array per window, plus `group = "<id>"` on each member tab |
  | (b)    | Nested `[[groups]]` that contain their tabs                                         |
  | (c)    | Group name and colour repeated on every member tab                                  |

  **Recommendation: (a).** Under (a), the top level shorthand gets `[[tab_groups]]` and each
  `[[windows]]` entry gets `[[windows.tab_groups]]`. Each group carries:

  | Key         | Value                                  |
  | ----------- | -------------------------------------- |
  | `id`        | a string, unique in its window         |
  | `name`      | optional                               |
  | `color`     | one of the eight names; default `grey` |
  | `collapsed` | default `false`                        |

  **Validation** follows the existing structural errors, so a broken file is rejected with a
  message rather than guessed at. A duplicate group id, a tab naming an unknown group, or a
  group whose tabs are not contiguous fails `validate()`.

  An unknown colour name is a parse error, as with other enums. The alternative is to fall
  back to grey with a warning.

  **Compatibility.** Every new field defaults, so layouts written before groups existed load
  unchanged. Saving a session writes groups only when there are any, so a session without
  groups writes exactly the same file as today.

  (b) breaks the tab order whenever groups and ungrouped tabs interleave. (c) can disagree with
  itself.

#### 180 — Decisions made here (no maintainer input needed)

- **Model placement.**
  - The group model is a pure module, `freminal/src/gui/tab_groups.rs`, holding `TabGroupId`,
    `TabGroup` and the contiguity-preserving operations. `TabManager` calls into it.
  - `TabGroupColor` goes in `freminal-common` (new `tab_group.rs`), because the layout format
    uses it.
  - Collapse state is a named enum, `GroupCollapse { Expanded, Collapsed }`. It is written as
    `collapsed = true` in the layout file, as `active` is.
- **Fuzzing.** Groups come only from the user's own actions and layout files, so no new trust
  boundary is added and **no new fuzz target**. `layout_toml` gets seeds and dictionary entries
  for the new keys, and its round-trip oracle covers them. The contiguity invariant gets a
  property test over random operation sequences.
- **Colour line.** On a bottom bar the group's colour line is still drawn below the tabs.

- **Q180.15 — Where the user docs go.**
  - **Recommendation:** a new user page `docs/tabs.md` covering tabs, groups, collapse,
    dragging and the tab keybindings. No user page covers tabs today.
  - **Alternative:** a "Tab groups" section in `docs/configuration.md`, which is mostly about
    the config file.
  - **Ruling needed:** a new markdown file needs your approval (`no-summary-documents`).

#### 180 — Rulings (orchestrator, 2026-12-22)

- **R180.1 (Q180.1) — pending with the maintainer.** Whether the pill look replaces the `Modern`
  profile's tab bar. Nothing pill-shaped lands until it is ruled (180.13).
- **R180.2 (Q180.2) — as recommended.** 180.0 measures the exact height reduction, and it is
  reported to the orchestrator before 180.13 lands.
- **R180.3 (Q180.3) — as recommended,** plus a test that checks the 3:1 floor against every
  bundled theme.
- **R180.4 (Q180.4) — as recommended:** no custom colour.
- **R180.5 – R180.9 (Q180.5 – Q180.9) — as recommended.**
- **R180.10 (Q180.10).** Groups are per window. Moving tabs and groups between windows is
  `FUTURE_PLANS.md` B.63. "Reopen closed groups" is not recorded.
- **R180.11 (Q180.11) — as recommended:** three unbound `KeyAction`s.
- **R180.12 (Q180.12) — as recommended, including Close Group.** Close Group asks for one
  confirmation through the existing close guard. The group-name field follows
  `freminal-modal-input-suppression`.
- **R180.13 (Q180.13) — as recommended.**
- **R180.14 (Q180.14) — pending with the maintainer.** Nothing in the layout format changes
  until it is ruled (180.14).
- **R180.15 (Q180.15) — pending with the maintainer.** No new docs page until it is ruled
  (180.15).
- **R180.16.** The task-lead decisions above are accepted: the module and type placement, the
  `GroupCollapse` enum, and no new fuzz target.

**Execution order (orchestrator).** Everything that does not depend on R180.1, R180.14 or
R180.15 runs first, and group chips and colours are drawn with today's tab shapes. Pill geometry
(180.13), layout persistence (180.14) and the docs page (180.15) are separate later subtasks, so
the answers slot in without rework.

#### 180 — Task-lead decisions made while decomposing

- **The active tab is never inside a collapsed group.** This is a `TabManager` invariant. Every
  operation that changes the active tab or a collapse state restores it, by expanding the group
  or moving the active tab, and the property test checks it.
- **An empty group is deleted** in the same operation that empties it.
- **When the group holds every tab in the window,** Close Group is disabled, as collapse is
  (R180.5). Closing every tab would otherwise mean closing the window from a group menu.
- **Adding a tab to a collapsed group expands the group.**
- **Removing a tab from its group.** A tab at either edge of its group's run stays where it is.
  A tab from the middle moves to just after the run (as Chromium does), so the group stays
  contiguous.
- **"Add Tab to New Group" on a grouped tab** first removes the tab from its group, by that same
  rule.
- **New groups are expanded.** A new group takes the colour used least by the window's groups;
  ties go to the earliest colour in `TabGroupColor::ALL`, which lists red, green, yellow, blue,
  magenta, cyan, grey, orange.
- **The group editor.** The name is committed on Enter or when the editor closes. Escape restores
  the name the editor opened with. A colour swatch applies at once.
- **Chips.**
  - An unnamed group's chip is a coloured dot.
  - A collapsed chip adds the tab count and the strongest attention badge (R180.7).
  - A chip is between `CHIP_MIN_WIDTH` (24 pt) and `TAB_MIN_WIDTH` wide.
  - The 2 pt colour line runs below the chip and the group's tabs, on a top or a bottom bar
    alike.

#### 180 — Decomposition

Every subtask that touches the bar runs the `tab_bar` bench gate (5%, `freminal-bench-table`)
before the next one starts. The verification suite for every code subtask is:

- `cargo xtask test`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo machete`

Each is run as `cd /home/fred/GitHub/freminal-180 && nix develop . --command …`.

| #      | Subtask                                                                         | Status      |
| ------ | ------------------------------------------------------------------------------- | ----------- |
| 180.0  | Bench baseline and bar-height measurement under both profiles                   | Done        |
| 180.1  | Types: `TabGroupColor`, `TabGroupId`, `TabGroup`, `GroupCollapse`, `Tab::group` | Done        |
| 180.2  | Group operations on `TabManager`, pure helpers, property tests                  | Done        |
| 180.3  | Colour resolver and the every-theme contrast test                               | Done        |
| 180.4  | `TabBarSample` samples membership and groups                                    | Not started |
| 180.5  | `layout_tab_strip` over chips and tabs                                          | Not started |
| 180.6  | Chips and colour lines drawn with today's tab shapes; collapsed chips           | Not started |
| 180.7  | `TabBarAction` group variants, dispatch, Close Group through the guard          | Not started |
| 180.8  | Tab context-menu entries and the group editor popup                             | Not started |
| 180.9  | Three unbound `KeyAction`s                                                      | Not started |
| 180.10 | Drag: a tab joins and leaves groups across chips                                | Not started |
| 180.11 | Drag: a chip carries its whole group                                            | Not started |
| 180.12 | Grouped overflow dropdown; `tab_bar` bench gains group IDs                      | Not started |
| 180.13 | Pill geometry and shorter `Modern` bar; `chrome_gallery` (waits on R180.1)      | Blocked     |
| 180.14 | Groups in saved layouts; `layout_toml` seeds (waits on R180.14)                 | Blocked     |
| 180.15 | Docs, `LAYOUT_FORMAT.md`, changelog, site data (page waits on R180.15)          | Blocked     |
| 180.16 | `DESIGN_DECISIONS.md`, final bench gate, final review                           | Not started |

- **180.0 — Baseline and measurement.**
  - Capture these bench IDs before any change, with the machine quiet:
    - `tab_bar/{few_tabs/4, overflow/40, long_titles/8, mid_drag/8}`;
    - `damage_decision/stage_chrome_steady_frame`;
    - `build_visuals`;
    - `chrome/{construct_4tabs_3borders, tessellate}`.
  - Measure the tab-bar panel height and a tab's height under `Modern` and `Retro`, with a
    temporary live-egui test that is not committed. Record the numbers here, and report them for
    R180.2.
  - Nothing else is committed.
  - **Done (2026-12-22).** The binaries are frozen copies of this branch's base build, so later
    gates can run the old and new builds alternately. Baseline `before_180`, captured on a quiet
    machine (PSI below 1, idle at least 91%):

    | ID                                          | Mean      |
    | ------------------------------------------- | --------- |
    | `tab_bar/few_tabs/4`                        | 24.71 µs  |
    | `tab_bar/overflow/40`                       | 46.74 µs  |
    | `tab_bar/long_titles/8`                     | 44.25 µs  |
    | `tab_bar/mid_drag/8`                        | 43.08 µs  |
    | `build_visuals/normal_display/modern`       | 772.5 ns  |
    | `build_visuals/normal_display/retro`        | 766.1 ns  |
    | `damage_decision/stage_chrome_steady_frame` | 118.6 ns  |
    | `chrome/construct_4tabs_3borders`           | 11.31 µs  |
    | `chrome/tessellate`                         | 8.03 µs   |

    Bar height, measured on the real `show_tab_bar` in a default top panel with the profile's
    visuals and spacing:

    - `Modern`: 35 pt. That is the tab (a 20 pt content row from `interact_size.y`, 4 pt frame
      margin top and bottom, a 1 pt stroke top and bottom = 30 pt), plus the panel's 2 pt top and
      bottom margin, plus 1 pt.
    - `Retro`: 37 pt (stroke 1.5).
    - The 13 pt label is 15 pt tall, so 15 pt of the bar is text and 20 pt is space.
    - Q180.2's change (frame margin 4 → 2, panel vertical margin 2 → 0) gives a 27 pt `Modern`
      bar, 8 pt shorter. Reported for R180.2.
- **180.1 — Types.**
  - Scope: new `freminal-common/src/tab_group.rs`, `freminal-common/src/lib.rs`, new
    `freminal/src/gui/tab_groups.rs`, `freminal/src/gui/mod.rs`, `freminal/src/gui/tabs.rs`.
  - `TabGroupColor` has the variants `Red`, `Green`, `Yellow`, `Blue`, `Magenta`, `Cyan`, `Grey`
    and `Orange`. It derives `Debug, Clone, Copy, PartialEq, Eq, Hash, Default` (`Grey`), has
    serde lowercase, and carries `ALL: [Self; 8]` in that order. Every variant has a doc
    comment.
  - In `tab_groups.rs`:
    - `TabGroupId(u64)`, shaped like `TabId`;
    - `GroupCollapse { Expanded, Collapsed }`, with `Default` `Expanded`;
    - `TabGroup { id, name: Option<String>, color: TabGroupColor, collapse: GroupCollapse }`.
  - `Tab` gains `pub group: Option<TabGroupId>`, which defaults to `None` in `Tab::new` and is
    shown in `Debug`.
  - Unit tests for defaults and the serde round trip of every colour.
- **180.2 — Group operations.**
  - Scope: `tabs.rs`, `tab_groups.rs`, and the dispatch sites in `freminal/src/gui/actions.rs`
    that call `next_tab`, `prev_tab`, `move_active_left`, `move_active_right` and `switch_to`.
    Those sites change only to call `settle_tab_switch` when an operation changes the active tab.
  - `TabManager` gains `groups: Vec<TabGroup>` and `next_group_id`, plus:
    - `groups()` and `group(id)`;
    - `create_group_from_tab(index) -> Result<TabGroupId, TabError>`;
    - `add_tab_to_group(index, id)` and `remove_tab_from_group(index)`;
    - `ungroup(id)`, `set_group_name(id, Option<String>)` and `set_group_color(id, color)`;
    - `set_group_collapse(id, GroupCollapse) -> Result<(), TabError>`, which fails with a new
      `TabError::NoTabOutsideGroup` when collapsing would leave no visible tab;
    - `toggle_group_collapse(id)`;
    - `add_tab_to_group_end(tab, id)`, the "New Tab in Group" path, which appends at the end of
      the group's run and activates the tab;
    - `group_tab_indices(id) -> Range<usize>`.
  - Existing methods take on the rulings:
    - `switch_to` expands the target's group;
    - `next_tab` and `prev_tab` skip tabs of collapsed groups (R180.6);
    - `close_tab` deletes a group it empties and keeps the invariant;
    - `move_tab` applies R180.9's drop membership rule:
      - both new neighbours are in group G → join G;
      - otherwise the tab keeps its own group if a neighbour is in it;
      - otherwise the tab is ungrouped.
    - `move_active_left` and `move_active_right` apply R180.9's keyboard rule. At its group's
      edge a tab first leaves the group. An ungrouped tab next to a group first joins it. A tab
      alone in its group jumps over a neighbouring group's whole run.
  - The decision logic lives in `tab_groups.rs` as pure functions over `&[Option<TabGroupId>]`
    (`is_contiguous`, `drop_membership`, `keyboard_step`).
  - Tests:
    - unit tests for every operation and error;
    - a property test that runs random operation sequences and checks, after every step:
      - every group's members are contiguous;
      - no group is empty;
      - the active tab is not in a collapsed group;
      - ids are unique.
    - The property test uses a seeded deterministic generator, as other repo property tests
      do; no new dependency.
- **180.1 and 180.2 — done (2026-12-22),** committed together. 180.1 alone left `TabGroupId::from_raw`
  unused, so clippy failed; 180.2 is its first caller.
  - The group operations are an `impl TabManager` block in `tab_groups.rs`, and `TabManager`'s
    fields became `pub(super)`.
  - `ungroup`, `set_group_name` and `set_group_color` return `UnknownGroup` like the rest.
  - `add_tab_to_group_end` returns a `RejectedTab` that carries the tab back, so a spawned shell
    is never dropped on an error.
  - `switch_to_without_reveal` serves the dead-pane loop's temporary switches.
  - The property test uses the existing `proptest` dev-dependency: 500 cases of 40 steps with a
    fixed seed.
  - The review sent back one change: the `MoveTabLeft` and `MoveTabRight` arms no longer settle
    a tab switch, because a keyboard move keeps the same active tab and settling would
    acknowledge its program status.
  - No bench gate: nothing on the tab bar's draw path changed.
- **180.3 — Colour resolver.**
  - **Placement corrected at review time.** The resolver is `ThemePalette::tab_group_colors` in
    `freminal-common/src/themes.rs`, next to `gutter_color_for` and `chrome_role`, so it reuses
    that file's private contrast helpers rather than copying them. Orange's OKLab helpers come
    from `colors/wide_gamut.rs` (made `pub(crate)`). This replaces the `tab_group_colors.rs` file
    named below.
  - A third rung guarantees the floor: when neither slot reaches 3:1, the resolver pushes the
    better slot away from the surface until it does, as `chrome_role` does. That makes the
    every-theme test a strict assertion.
  - Scope: new `freminal/src/gui/tab_group_colors.rs`, `freminal/src/gui/mod.rs`.
  - `resolve_group_color(color, palette) -> GroupColors { fill: Color32, on_fill: Color32 }`
    applies R180.3:
    - the ANSI slot mapping;
    - orange as the OKLab midpoint of the resolved red and yellow;
    - the bright slot when contrast against the resolved `chrome_surface` is below 3:1;
    - `on_fill` is whichever of `background` and `foreground` has more contrast.
  - Tests:
    - the mapping;
    - the bright fallback;
    - **every theme in `ALL_THEMES` × every colour**: `fill` against `chrome_surface` ≥ 3:1, or
      no slot reaches it and the higher-contrast slot was chosen. That case is a failure the
      test names, so a theme added later cannot slip by.
    - `on_fill` against `fill` ≥ 4.5:1 for every theme and colour, or the best available is
      chosen and the test records the theme.
  - **Done (2026-12-23).** `ThemePalette::tab_group_colors` returns `TabGroupColors { fill, on_fill }`.
    `oklab_midpoint` lives in `colors/wide_gamut.rs` and is re-exported `pub(crate)`.
  - The every-theme test is strict and passes for 27 themes × 8 colours: fill against surface is
    at least 3:1, and text against fill at least 4.5:1.
  - **The bright slot won** for Grey on 13 dark themes, whose `ansi[8]` sits too close to their
    base. It also won for gruvbox-dark Red, gruvbox-light Green/Yellow/Cyan, solarized-light
    Green/Yellow and xterm Blue.
  - **The third rung (pushed toward black)** was needed only on light themes, where yellow,
    green and cyan cannot reach 3:1 against a near-white surface:
    - ayu-light: Green, Yellow, Blue, Cyan;
    - catppuccin-latte: Green, Yellow, Magenta;
    - everforest-light: Green, Yellow, Magenta, Cyan, Grey, Orange;
    - rose-pine-dawn: Yellow, Cyan, Orange;
    - solarized-light: Cyan.
- **180.4 — Damage sampling.**
  - Scope: `freminal/src/gui/chrome_damage.rs`, and its `refill` callers in `window.rs`.
  - `TabBarSample` gains:
    - `tab_groups: Vec<Option<TabGroupId>>`, parallel to `tab_ids`;
    - `groups: Vec<TabGroupSample { id, name, color, collapse }>`.
  - `refill` and `still_shows` cover them.
  - Damage tests: changing membership, a name, a colour or the collapse state each changes the
    sample; an unchanged frame does not.
  - Classification: the same as the existing tab-bar sample (chrome `Changed`, presented in
    full).
- **180.5 — Strip layout over items.**
  - Scope: `freminal/src/gui/tab_strip_layout.rs`.
  - `StripItem { Chip { width: f32 }, Tab }` and
    `layout_strip_items(available, items, active_item, start_hint, min, max) -> TabStripLayout`.
    `visible` is a range of items. The tab width is the equal share of the room left after the
    shown chips, held between the bounds.
  - When everything fits at the minimum, everything shows. Otherwise there is one contiguous
    run that holds the active item:
    - it is filled rightward from the sticky hint;
    - if the active item falls outside the run, the run moves by the least amount that brings it
      in;
    - when the run reaches the end, it slides left while items fit;
    - it always shows at least one item and never all of them.
  - `layout_tab_strip` stays as the all-tabs case, and every existing test still passes
    unchanged.
  - Tests: pure property loops over mixed chip widths, as the existing ones do.
- **180.6 — Rendering with today's shapes.**
  - Scope: `freminal/src/gui/menu.rs`, `freminal/src/gui/mod.rs`, `freminal/src/gui/window.rs`
    if state is needed, and `freminal/src/gui/tab_bar_bench.rs` only if a signature changes.
  - The strip draws items:
    - a chip is a `tab_frame`-shaped frame filled with `GroupColors::fill`, showing its name or
      a dot;
    - a collapsed chip adds the count and the strongest attention badge (R180.7);
    - grouped tabs get the 2 pt colour line.
  - The chip's width is measured from its text and fed to `layout_strip_items`.
  - Collapsed tabs are not drawn.
  - Left-clicking a chip returns `TabBarAction::ToggleGroupCollapsed(id)`. Its dispatch arm
    calls `toggle_group_collapse`, then `settle_tab_switch` when the active tab moved, and does
    nothing on `NoTabOutsideGroup`.
  - The chip gets the hand cursor through the single cursor writer
    (`freminal-cursor-affordances`).
  - Tests: live-egui tests with a grouped window, covering:
    - a chip drawn before its tabs;
    - a collapsed group drawing only its chip;
    - a click toggling collapse.
  - Bench gate.
- **180.7 — Actions and dispatch.**
  - Scope: `freminal/src/gui/mod.rs` (`TabBarAction`), `freminal/src/gui/actions.rs`,
    `freminal/src/gui/close_guard.rs`, and `freminal/src/gui/consent/close.rs` if the prompt
    text needs the new scope.
  - Variants:
    - `AddToNewGroup(usize)`, `AddToGroup(usize, TabGroupId)` and `RemoveFromGroup(usize)`;
    - `NewTabInGroup(TabGroupId)`;
    - `RenameGroup(TabGroupId, String)` and `SetGroupColor(TabGroupId, TabGroupColor)`;
    - `Ungroup(TabGroupId)`;
    - `CloseGroup(TabGroupId)`.
  - Close Group goes through a new `CloseScope::Group(TabGroupId)`. It is one confirmation
    summarising the running commands of every pane in the group's tabs; on confirm each tab is
    closed. It does nothing when the group holds every tab.
  - Every dispatch that changes the active tab calls `settle_tab_switch`.
  - Tests: unit tests for each dispatch arm, and the guard's scope summary.
- **180.8 — Menus and the group editor.**
  - Scope: `freminal/src/gui/menu.rs`, `freminal/src/gui/window.rs` (editor state),
    `freminal/src/gui/app_impl.rs` (overlay registration only).
  - Tab menu entries (R180.12): "Add Tab to New Group", "Add Tab to Group" with a submenu of the
    window's groups, and "Remove from Group".
  - A right-click on a chip opens the group editor. Creating a group opens it at once, with the
    name focused. The editor state is
    `PerWindowState::group_editor: Option<GroupEditor { group, name, original_name }>`, and the
    editor contains:
    - a name field;
    - eight swatches;
    - "New Tab in Group", "Ungroup" and "Close Group" (disabled when the group holds every tab).
  - It follows `freminal-modal-input-suppression`: it is registered in `ui_overlay_open` and
    reported as `TabBarPopup::Open`, with `lock_focus(true)` and focus requested every frame.
  - Tests: live-egui tests that check:
    - typing reaches the field;
    - Enter commits;
    - Escape restores;
    - a swatch applies;
    - the overlay is reported.
- **180.9 — Keybindings.**
  - Scope: `freminal-common/src/keybindings.rs`, `freminal/src/gui/actions.rs`, the menu-bar
    entries in `freminal/src/gui/menu.rs`, `config_example.toml`.
  - `AddTabToNewGroup`, `RemoveTabFromGroup` and `ToggleTabGroupCollapsed` go through the whole
    `BindingMap` ritual (name, label and parse tables), with no default binding.
  - Tests: the parse and name round trip, and dispatch.
- **180.10 — Tab drag across chips.**
  - Scope: `freminal/src/gui/tab_drag.rs`, `freminal/src/gui/menu.rs`.
  - Slots become item geometry, with variable chip widths frozen at pickup. A dragged tab moves
    among the tab gaps around the chips. The drop maps its gap to a tab index and sends
    `Reorder`, whose `move_tab` applies the membership rule.
  - A change to the group set inside the run cancels the drag, as a change to the run's tabs
    does.
  - Tests:
    - a drop inside a group joins it;
    - a drop at the group's boundary keeps the tab's own group or leaves it;
    - a drop next to a collapsed chip never joins.
  - Bench gate (`mid_drag/8`).
- **180.11 — Chip drag.**
  - Scope: the same two files, and `tabs.rs` for `move_group(id, to_index)`.
  - Dragging a chip lifts the chip and its shown tabs as one block. It is allowed only when the
    whole group is in the run, or the group is collapsed. The drop calls `move_group`, which
    never lands inside another group's run.
  - Tests: a block move, the not-whole-group refusal, and the property test extended with
    `move_group`.
- **180.12 — Grouped overflow, and new bench IDs.**
  - Scope: `freminal/src/gui/menu.rs`, `freminal/benches/tab_bar_bench.rs`,
    `freminal/src/gui/tab_bar_bench.rs`.
  - The dropdown lists groups as headers (not clickable), each with its tabs indented below,
    then the ungrouped tabs. Choosing a collapsed group's tab expands its group.
  - New bench IDs: `tab_bar/groups/12` (three groups, one of them collapsed) and
    `tab_bar/overflow_groups/40`. Their baseline is this commit.
  - The bench-table catalogue entry is updated by the orchestrator, because skills are not
    edited here.
- **180.13 — Pill geometry (waits on R180.1 and the 180.0 report).** Q180.2 geometry on the
  ruled profile, live-egui guard tests re-measured, and `chrome_gallery` drawing the real tab
  frame and a chip.
- **180.14 — Layout persistence (waits on R180.14).** Types, validation, save and apply, the
  documented compatibility, tests, and `layout_toml` seeds and dictionary entries.
- **180.15 — Docs (the page waits on R180.15).** `docs/` (new page or section),
  `docs/layouts.md`, `LAYOUT_FORMAT.md`, a changelog fragment, and `cargo xtask site-data`.
- **180.16 — Close-out.** A `DESIGN_DECISIONS.md` entry, the final bench gate against the 180.0
  baseline, and the final reviewer pass over the branch.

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

**Also in scope: 213.C10 (R213.6).** A `multicell_ops` oracle rule that a block operation which
draws no block cell leaves the screen, the cursor and the wrap state as they were; details,
the skip-past-a-block caveat and verification in the 213.C10 entry (Task 213).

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
- **199.C9 — Two real-PTY tests fail on macOS CI (PR #693).** *Surface:*
  `closing_a_pane_hangs_up_a_job_that_ignores_sighup` gave `xeof failed`, and
  `a_job_still_writing_after_its_child_exits_is_hung_up_when_the_pane_closes` gave `bgended`.
  *Cause:* the test scripts, not the product. A shell's `printf` builtin writes through stdio
  (bash 3.2 and 5.3 `builtins/printf.def`: on a failed `fflush` only `clearerr`). Apple's libc
  `__sflush` (`stdio/FreeBSD/fflush.c`) keeps the bytes it failed to write in the buffer.
  glibc's `new_do_write` resets the buffer whatever was written. So on macOS the job's failed
  terminal write (`x`, `bg`) was flushed into the report by its next `printf`. The failures
  themselves prove the hang-up works: `w=failed`, and the write loop ended. *Fix:* each
  terminal write runs in a subshell, which owns its own buffer. The assertions are unchanged.
  *Verification:* the tests on Linux (bash 5.3, and busybox in `nix build`), check-macos, and
  macOS CI after the push. *Scheduled:* this task. *Done.*
- **199.C10 — CodeRabbit on PR #693.** *Fix:*
  - (a) `DESIGN_DECISIONS.md` records the premise without the schedule ("pending the first
    macOS CI run" goes).
  - (b) The Task 197 section's "at once" points to the Task 199 order.
  - (c) The `pipe_io` doc and `freminal-bench-table`: the difference between the IDs is four
    waits, so divide it by `CHUNKS`.
  - (d) Leader-exit kernels compared:
    - On a pty hangup, Linux records `tty_old_pgrp` (`tty_signal_session_leader`), and the
      leader's exit sends it `SIGHUP` and `SIGCONT` (`disassociate_ctty`).
    - XNU's `proc_exit` sends the foreground group only `SIGHUP`, because `ttymodem` keeps
      `t_session`. `SIGCONT` comes only from `orphanpg`, for an orphaned group with a stopped
      member.
    - So on macOS a stopped foreground group that is not orphaned stayed stopped when the
      leader was reaped before the signals. 199's order made that likely.
    - The `Reaped` guard protects the child's pid, not the group. XNU never allocates a pid in
      use as a pgid, and Linux keeps a group's `struct pid` while it has members.
    - The fix: the foreground group (when it is not the child's own) gets `SIGHUP` and
      `SIGCONT` even after a reap; only the signals aimed at the child's pid are skipped.

  *Verification:* a test that reaps the child inside `close_line` and expects a stopped
  foreground group to be continued and hung up; check-macos. *Scheduled:* this task.
  *Done:* `send_foreground_hangup` and `send_child_hangup`. The new test failed at `DEADLINE`
  on `d4a29303`.
- **199.C11 — The foreground-group test lost its report under load (PR #693, Nix package
  ubuntu-latest).**
  - *Surface:* `a_foreground_job_is_hung_up_when_the_session_leader_exits_on_the_kernels_hangup`.
  - *Reproduction:* busybox 1.37 bound as `/bin/sh` with bubblewrap, stress-ng on every core,
    and the `pane_close_tests` module in process. 4–12 failures per 100 runs.
  - *Cause:* the test, not the product. In every failure the job's `SIGHUP` trap ran: the
    signal arrived. The trap's `printf hup > report` then failed with `can't create …:
    Interrupted system call`. The same group `SIGHUP` ends the job's `sleep`, and its `SIGCHLD`
    interrupted the trap's blocking FIFO `open()` before the test's reader had opened. busybox
    ash installs its handlers with `sa_flags = 0` (`shell/ash.c:3800`), always handles
    `SIGCHLD` (14512), and raises on any failed redirect `open()` with no retry (5577). The
    logs also showed the trap running twice when the second signal was already pending.
  - *Fix:* the test opens the FIFO's read end first (`O_NONBLOCK`, then blocking). The job
    opens the write end once, before `armed`. The trap only writes to that descriptor, a flag
    makes it report once, and `sleep` runs without the descriptor. The assertion stays exact
    (`"hup"`). The other FIFO tests have no child to send `SIGCHLD` while they open, so they
    are unaffected.
  - *Verification:* after the fix, 500 of 500 runs passed under the same load with busybox,
    and 100 of 100 with bash. *Scheduled:* this task. *Done.*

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

## Task 201 — Program-Status Attention (v0.13.4; activated 2026-12-22)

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

### Task 201 — activation findings (2026-12-22, against `765bcc82`, Task 202's branch)

**Sequencing deviation.** Task 209 has still not landed. As with R202.1 (a), the new keys go in
without Settings-location or "since" data, and Task 209 adds it to every option when it lands.

**The specification (Program Status Protocol 0.4, rechecked 2026-12-22, unchanged).** It
leaves presentation to the terminal and "MAY produce a notification when a record changes". Two
SHOULDs apply to anything shown outside the grid: say which terminal it came from, and
rate-limit it. Program text must not be treated as markup, and invisible formatting characters
SHOULD be disarmed. kitty 0.51.1's page shows the status only in the tab bar, `kitten @ ls`
and watchers. It raises no notification, so every choice below is freminal's own, and none
differs from the specification.

**What the code does today.**

- The snapshot carries `program_status: Arc<[ProgramStatusEntry]>` per pane. Each entry has
  `updated`, a per-terminal report clock that is strictly larger for every later report,
  including a repeat. The GUI can therefore detect a transition by remembering, per pane and
  `id`, the last state it handled and the `updated` value that went with it. The snapshot
  needs no change.
- Only the badge reads the records, and only for each tab's active pane
  (`TabBarSample::program_status_of_pane`). A blocked pane that is not the active pane of its
  tab shows no badge today.
- `ProgramStatusBadge::icon()` maps every `blocked` to `ChromeIcon::Hand`. The overflow-menu
  width probe in `tab_strip_layout.rs` (`menu_entry_metrics`) lays out each badge icon, so a
  new icon joins that probe. Tab widths are fixed constants.
- `NotificationRouter::route` is stateless, gated by `[notifications] enabled` (default
  `false`), and has no rate limit. Plain desktop notifications are untracked: no withdrawal and
  no click handling. Only OSC 99 on the D-Bus leg has activation. The Linux/BSD leg escapes body
  markup (`freminal_notify::escape_body_markup`).
- `RequestUserAttention(Informational)` is raised today for BEL (when `[bell]` is not off) and
  for a consent prompt, each only while the window is unfocused. Neither has its own config key.
- "Is the user looking at this pane" already exists as `Osc99PaneState` (`frame_drain.rs`):
  keyboard focus (window focused, not minimised, active tab, active pane) and visibility
  (active tab, not hidden by zoom, window not minimised).
- On Wayland a window on another workspace gets no frames. Command-finished notifications
  still go out through Task 157's frameless pass, and this task's trigger must run there too,
  or the main case (the user on another workspace) never fires.
- Icons: `Question` (`f059`) exists. `Lock` (`f023`) is the in-grid password lock, and
  `LockKey` (`f084`) is the tab's echo-off badge. The bundled CaskaydiaCove covers
  `f000`–`f381`, so the Font Awesome shield (`f132`) is available for a new `ChromeIcon::Shield`.

**Open questions (maintainer).** Each lists options, and the recommendation comes first.

- **R201.1 — When the user is "not looking".** (a) Any pane that is not the keyboard-focused
  pane of a focused, non-minimised window. This is OSC 99's `o=unfocused`, and it includes a
  visible split neighbour, which today shows no badge at all. (b) Only panes that are not
  visible: a background tab, zoomed out, or the window minimised or unfocused. (c) Only an
  unfocused or minimised window.
- **R201.2 — Config keys and defaults.** Three `NotificationRouting` keys in `[notifications]`:
  `routing_program_blocked`, `routing_program_done` and `routing_program_error`.
  - (a) `blocked` and `error` default to `"system_when_unfocused"`, as command-finished does,
    and `done` to `"disabled"`. A program such as opencode reports `done` after every turn, and
    a finished command is already covered by `on_command_finished`.
  - (b) All three default to `"system_when_unfocused"`.
  - (c) Only `blocked` gets a key, and `done` and `error` never notify.
- **R201.3 — The master switch.** (a) The keys obey `[notifications] enabled` (default `false`),
  like every other program-driven notification (`freminal-toast-options` model 1). Out of the
  box, a user then gets the new icons and the urgency hint (R201.6) but no notifications. (b)
  Program status ignores `enabled` and is governed only by its own keys.
- **R201.4 — What counts as a transition.** (a) A notification fires when a record (pane + `id`)
  enters `blocked`, `done` or `error` from any other state or from absent, while the user is not
  looking (R201.1). A `blocked` record whose `kind` changes also counts. A repeated report in the
  same state does not, even with a new `msg`. A transition that happens while the user is
  looking never fires later. Root and child records count alike. (b) As (a), but every new
  `blocked` report counts, so a program that asks a second question without leaving `blocked`
  notifies again (the rate limit still applies).
- **R201.5 — Rate limit (PS26).** (a) Per pane, at most one program-status notification every
  10 s. A transition inside the window is dropped, not deferred (the badge still shows it),
  except that `blocked` replaces a dropped `done` or `error`. It is a named constant with
  boundary tests, and the urgency hint shares it. (b) The same at 5 s. (c) Per pane plus a
  global cap of three per 10 s across all panes.
- **R201.6 — Window urgency hint.** (a) A new `[notifications] program_status_attention`
  key (`"blocked"` | `"blocked_or_error"` | `"off"`, default `"blocked"`) asks the window
  manager for attention (`Informational`, as BEL does) when a matching transition fires in an
  unfocused or minimised window. Like BEL and consent, it is not gated by `enabled`. It clears
  when the window is focused: winit clears it on X11, Windows and macOS, and on Wayland it is
  an xdg-activation request whose display is up to the compositor. Per-platform behaviour goes
  in the user docs. (b) A plain `bool` key for `blocked` only, default `true`. (c) No key: always
  on for `blocked`, as BEL is.
- **R201.7 — Notification text (PS24).** Summary: `<app>: waiting for permission`, `<app>:
  has a question`, `<app>: waiting to sign in`, `<app>: waiting for you` (no kind), `<app>:
  done`, `<app>: failed`, with `A program` when there is no `app`. Body: the sanitised `title`
  and `msg` joined by " — ", shortened to 200 characters at a grapheme boundary with "…", then a
  line `In tab N, pane M` (the R202.9 wording). Text goes through `sanitize_for_display`, and the
  existing D-Bus markup escaping still applies. Option (b): the tab's name instead of its
  number.
- **R201.8 — Icons per kind.** (a) `question`: `Question`; `permission`: a new
  `ChromeIcon::Shield` (`f132`); `auth`: `Lock` (`f023`, the padlock, not the echo-off key);
  no kind: `Hand`. (b) `auth` uses `LockKey`, which duplicates the echo-off badge during a
  password prompt. (c) `permission` keeps `Hand`.
- **R201.9 — Clicking a notification.** (a) Nothing in this task, as with every plain
  notification today. A click on a desktop notification or toast that focuses the pane needs
  tracked notifications, which only OSC 99 has. This becomes `FUTURE_PLANS.md` B.48. (b) In this
  task, routed through the OSC 99 registry (Linux D-Bus only).
- **R201.10 — Withdrawal.** (a) Notifications are one-shot. They are not withdrawn when the
  record clears or the user looks, because plain notifications are untracked (part of B.48).
  (b) Withdraw toasts only.

**Rulings (2026-12-22, maintainer, relayed by the orchestrator).** R201.1–R201.10: option (a)
each, exactly as written above. Click to focus and withdrawal (R201.9, R201.10) are
`FUTURE_PLANS.md` B.48. The orchestrator added three points:

- **R201.11 — Badges on panes that are not active.** The tab badge (and the overflow-menu entry)
  shows the most urgent record across **every** pane of the tab, each pane filtered by its own
  acknowledgement. Within a tab, ties go to the active pane, then tree order. The tooltip
  describes the winning record. Acknowledgement itself is unchanged: switching to a tab still
  acknowledges only its active pane, so a `done` record in a split neighbour shows until that
  pane is focused or typed in.
- **No `config_reference` rows.** Task 209 is not merged, so the four new keys carry no
  Settings-location or "since" data. Task 209 adds them (R202.1 a).
- **R201.5, made precise (lead).** "`blocked` replaces a dropped `done` or `error`" means that
  when one look at a pane finds several transitions (several records changed between two
  passes), only one may fire. The order is `blocked` > `error` > `done`, then the newest
  `updated`. Every other transition in that look is dropped. A transition inside a pane's 10 s
  window is dropped whatever its state. A dropped transition is never replayed.
  Amended by 201.C2: only a transition that would show something on that look counts and can
  start the window. Showing something means it is routed (`enabled`, and its routing is not
  `"disabled"`) or it raises the hint (it matches `program_status_attention` and the window is
  out of sight). Any other transition is consumed without effect.

**Subtasks.**

| #     | Subtask                                                                                   | Status  |
| ----- | ----------------------------------------------------------------------------------------- | ------- |
| 201.1 | Config: four keys through the full `freminal-config-options` checklist                    | Done    |
| 201.2 | Badges: icon per `kind` (`ChromeIcon::Shield`), most urgent over every pane, width probe  | Done    |
| 201.3 | `ProgramStatusWatch`: per-pane transition tracker, rate limit, notice text (pure, tested) | Done    |
| 201.4 | Trigger: drain over every pane in the frame and the frameless pass, routing, urgency hint | Done    |
| 201.5 | Docs: kitty reference, `docs/`, `docs/vt`, changelog, design decisions, test script       | Done    |

- **201.1** — Scope: `freminal-common/src/config.rs`, `freminal/src/gui/settings.rs`,
  `freminal/src/gui/settings_dispatch.rs` (only if a row needs an action),
  `nix/home-manager-module.nix`, `config_example.toml`, `fuzz/dict/config_toml.dict`.
  - In `NotificationsConfig`, add `routing_program_blocked`, `routing_program_done` and
    `routing_program_error` (`NotificationRouting`; defaults `SystemWhenUnfocused`,
    `Disabled`, `SystemWhenUnfocused`).
  - Add `program_status_attention: ProgramStatusUrgency`, a new enum `{ Blocked, BlockedOrError,
    Off }` serialised `"blocked"` / `"blocked_or_error"` / `"off"`, default `Blocked`. It has
    the schema derive and a doc comment on every variant. Each field's doc comment is written
    for users and says that the routing keys obey `enabled` and the attention key does not.
  - Settings: three rows in the Routing section ("Program blocked", "Program done", "Program
    failed") and a combo box "Window attention for programs".
  - home-manager: the inherit list and four `mkOption`s.
  - Deliverable: round-trip and default tests, an enum serialisation test, the schema
    description tests, and a `load_config` test that sets each key.
- **201.2** — Scope: `freminal/src/gui/icons.rs`, `freminal/src/gui/program_status_badge.rs`,
  `freminal/src/gui/chrome_damage.rs` (`TabBarSample::program_status_of*`, tooltip),
  `freminal/src/gui/menu.rs` (only the call sites of those), `freminal/src/gui/tab_strip_layout.rs`
  (the width probe and its guard test).
  - Add `ChromeIcon::Shield` (`f132`). `icon()` maps `Blocked` by kind: `Question` → `Question`,
    `Permission` → `Shield`, `Auth` → `Lock`, none → `Hand`.
  - Make the tab's badge and tooltip the most urgent over all its panes (R201.11).
  - Deliverable: an icon-per-kind test, a test that a split neighbour's `blocked` record badges
    the tab and its tooltip, a test that the active pane wins a tie, a test that an
    acknowledged neighbour `done` shows until that pane is acknowledged, and the probe with
    `Shield` and `Lock` (the measured widths are updated if they move).
- **201.3** — Scope: a new `freminal/src/gui/program_status_watch.rs`, with its `mod` line in
  `freminal/src/gui/mod.rs` and a field on `ViewState` (`view_state.rs`). This is pure logic
  with no egui. `ProgramStatusWatch` holds, per pane:
  - the last `Arc<[ProgramStatusEntry]>` it looked at (an unchanged `Arc` costs one pointer
    comparison);
  - the last state class per record `id` (`Blocked(Option<BlockedKind>)`, `Done`, `Error`,
    `Other`);
  - the `Instant` of the last fire.

  `observe(&mut self, entries, Looking::{Yes, No}, now) -> Option<ProgramStatusNotice>` applies
  R201.4 and R201.5 (precise form above) with a named `PROGRAM_STATUS_NOTIFY_INTERVAL` of 10 s.
  The notice carries the state, the kind, the resolved app and the sanitised title and message.
  `ProgramStatusNotice::summary()` and `body(tab, pane)` produce the R201.7 text: the title and
  message cut to 200 characters at a grapheme boundary with "…", then `In tab N, pane M`.

  Deliverable: unit tests for each transition and non-transition (repeat in the same state, a
  new `msg`, a kind change, from absent, a clear, looking-then-not), the 10 s boundary (at 10 s
  and one tick before), the in-look priority (`blocked` replaces `done` / `error`), sanitising
  and the length cut.
- **201.4** — Scope: `freminal/src/gui/program_status_watch.rs` (the drain function),
  `freminal/src/gui/frame_drain.rs` (making `osc99_pane_state` reusable),
  `freminal/src/gui/app_impl.rs` (`update()` and `run_frameless_pass`),
  `freminal/src/gui/notifications.rs`,
  `freminal-common/src/buffer_states/window_manipulation.rs` (`NotificationKind` gains
  `ProgramBlocked`, `ProgramDone` and `ProgramError`), the exhaustive matches that variant
  forces, and the `window_bench` seam plus `freminal/benches/render_loop_bench.rs`.
  - `drain_program_status_attention(tabs, window_focus, window_minimized, &NotificationsConfig,
    now, toasts, system_notifications) -> ProgramStatusAttentionRequest::{Request, None}` runs
    over every pane of every tab. It computes `Looking` from `Osc99PaneState` (looking = the pane
    has keyboard focus, per R201.1) and routes each notice through `NotificationRouter::route`
    with the new kinds.
    - Routing: blocked → `routing_program_blocked`, done → `routing_program_done`, error →
      `routing_program_error`.
    - Toast kind: blocked → warning, error → error, done → info.
    - System urgency: `Critical` for error, `Normal` otherwise.
    - The function returns `Request` when a fired notice matches `program_status_attention` and
      the window is unfocused or minimised.
  - In `update()`, it runs after the frame's window-command drain, with that drain's facts, and
    a `Request` becomes `RequestUserAttention(Informational)`.
  - In `run_frameless_pass`, it runs after the command-finished drain, with the pass's focus and
    minimised state, and a `Request` goes to `host.request_user_attention`.
  - Deliverable:
    - tests: a window whose frames are withheld (Wayland, hidden workspace) fires through
      `run_frameless_pass` (system sink and attention recorded); a split neighbour in a focused
      window counts as not looking (a toast, with focused routing); the focused pane does not
      fire; repeated same-state reports do not fire; `blocked` replaces a dropped `done` /
      `error`; `enabled = false` routes nothing but still raises the hint; `off` raises none;
      the shared 10 s limit covers the hint.
    - a bench ID `damage_decision/program_status_watch_steady` over the `DrainFixture` panes.
- **201.5** — Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md` (program status: presentation,
  limits, differences), `docs/` (the notifications and kitty-protocol pages),
  `docs/vt/sequences/osc/` (the OSC 7501 entry), `changelog.d/program-status-attention.toml`,
  `Documents/DESIGN_DECISIONS.md` (Task 186's program-status section), `test-scripts/` (an
  OSC 7501 exerciser if none exists, or the existing one extended). Deliverable:
  `lint-markdown`, `vt check`, `changelog check` and `site-data` pass.

**Done notes.**

- 201.1 (`f90f4e7f`): the four keys and `ProgramStatusUrgency`, with Settings rows, home-manager
  options, `config_example.toml` and the fuzz dictionary. `show_notifications_tab` had grown
  past the line limit, so two helpers were extracted from it without changing behaviour.
- 201.2 (`c91505a1`): `ChromeIcon::Shield` and the icon for each kind. The tab badge and tooltip
  take the most urgent record across all of the tab's panes. A new `PaneTree::try_for_each_pane`
  walks the panes without allocating, so a steady frame allocates nothing and does one
  `ArcSwap` load per pane. The overflow-menu probe measures the new icons, and its width range
  did not change.
- 201.3 (`a80a35ef`): `ProgramStatusWatch` on `ViewState`, with 17 unit tests.
- 201.5 (`c3abde17`): kitty reference, design decisions, user docs, vt entry, changelog
  fragment and `test-scripts/program_status.sh`. Review fixes in `c69aa9e8`.
- 201.4 (`4f5b14d2`): `drain_program_status_attention` runs in `update()` after the
  window-command drain, and in `run_frameless_pass` after the command-finished drain. The hint
  goes out through a viewport command in a frame and through `host.request_user_attention`
  outside one. `NotificationKind` gains three program kinds. On a frame where no pane's records
  changed, a non-allocating pre-check (one load and one pointer comparison per pane) returns
  before anything else. One gap went beyond the contract: the Linux/BSD notification service
  started only for the older kinds. `plain_notifications_may_use_system_leg` now also counts
  the three program routings, and the cross-check test covers every routed kind. The bench ID
  `damage_decision/program_status_watch_steady` covers the steady 4x4 case. There is no test of
  the `update()` call itself (no full-frame harness); it differs from the frameless call only
  in how the hint is sent.

Cleanup entries:

- **201.C1 (fixed in this task).**
  - **Where:** found while writing 201.5's platform note.
  - **What:** winit 0.30's `request_user_attention` documentation says an X11 request must be
    cleared by hand. freminal never cleared one: nothing sent `UserAttentionType::Reset`. So on
    X11 the urgency hint raised by a BEL, a consent prompt or now program status stayed after
    the user focused the window. The stub requires that the hint clears on focus.
  - **Fix:** every focus gain in `update()` sends `RequestUserAttention(Reset)`. On Windows it
    stops the flash. winit says a reset has no effect on macOS or Wayland, so it is harmless
    there (corrected by 201.C8).
  - **Test:** a pure decision helper over the previous and current `WindowFocus`, tested for
    all four combinations.

Findings from the spec-conformance review (S) and the adversarial review (A) of `765bcc82..6dd106e8`:

- **201.C2 (S-R1, A-R1; fix in this task).** A notice that showed nothing still started the
  pane's 10 s window. Under the defaults (`enabled = false`, `done` disabled), a child `done`
  then swallowed the hint for a `blocked` 3 s later. The in-look priority had the same flaw.
  Fix: `observe` takes the states that would be routed or would raise the hint on this look.
  Only those rank and start the window; the others are consumed silently. This is the literal
  reading of R201.5 ("at most one notification"). The "made precise" paragraph above is
  amended to match. Test: under the default config, a `done` and then a `blocked` 3 s later
  raises the hint.
- **201.C3 (A-R2, A-R9; fix).** `observe` scanned `seen` linearly for every record and cloned
  every id into a new `Vec` on each change. With 256 records and long ids, a flooding program
  could make that tens of thousands of string comparisons per frame. Change frames also
  allocated a `Vec` for every tab.
  Fix:
  - match by index first, since records keep their order, and search only on a mismatch;
  - reuse the `seen` buffer;
  - skip tabs whose panes have all been seen before calling `iter_panes_mut`;
  - after a mismatch, carry the offset where the id was found, so a list shifted by one
    record costs O(n). A full collection evicts its oldest record (usually the front) for
    every new id, so a flood of new ids shifts the whole list every frame;
  - add bench IDs `damage_decision/program_status_watch_one_change`,
    `program_status_watch_flood_256` and `program_status_watch_flood_evict_256`.
  Residual, accepted: a look where many records are new still searches once per new id
  (at most 256 x 256 id comparisons, bounded by the emulator's caps).
- **201.C4 (A-R3; fix).** The `update()` glue was untested. Fix: a pure function from the
  previous focus, current focus, minimised state and drain result to the commands to send
  (`Reset` and/or `Informational`). Test it for every case, including focus gained in the same
  frame that a `blocked` arrives.
- **201.C5 (A-R4; fix).** The badge read the winning pane's snapshot twice, so a publish in
  between could show a lower badge or none. Fix: keep the winner's loaded snapshot (one `Arc`,
  taken only when a pane takes the lead).
- **201.C6 (S-R5, A-R5; fix).** A busy toast stack dropped the system leg too, after the
  window had been started. Fix: take the toast borrow before observing; if it is busy, log at
  `debug!` and observe nothing, so the transitions wait for the next pass.
- **201.C7 (A-R6; scheduled to `FUTURE_PLANS.md` B.49).** A 200-character `msg` can wrap so
  that its end looks like the location line, and stacked combining marks can draw over it. The
  location-last order is R201.7's ruled wording, so any change to it is the maintainer's. Capping
  combining marks also applies to the existing tooltip.
- **201.C8 (S-R2, S-R8; fix).** The focus-gain comment, the 201.C1 note, the user docs and the
  changelog fragment claimed that a reset cancels a request on macOS. winit 0.30 says `None` has
  no effect on macOS or Wayland. Fix the wording everywhere.
- **201.C9 (S-R3, S-R7; fix).** The exerciser's "blocked and error together" step reused one
  record, so nothing fired. It now uses two child ids, and the script cites the specification
  first.
- **201.C10 (S-R4; fix).** `osc-7501.toml` named `TabBadges::program_status_of` instead of
  `TabBarSample::program_status_of`.
- **201.C11 (S-R6, A-R7; scheduled to `FUTURE_PLANS.md` B.48).** With several windows,
  "In tab N, pane M" does not say which window, and the toast stack is app-wide. This is R201.7's
  ruled wording. Naming the window belongs with B.48's tracked notifications.
- **201.C12 (A-R10; fix).** A comment says why the blocked toast uses `push_positioned` at
  `TOP_RIGHT`: there is no warning helper (`freminal-toast-options`), and `TOP_RIGHT` is where
  every routed notification goes.
- **201.C13 (A-R11; no change, justified).** `NotificationKind` (freminal-common) already holds
  GUI-derived kinds (`CommandFinished`, `Error`), and it is the one category enum the router
  matches on. Splitting off the GUI-only kinds would rewrite about 50 match arms for no change in
  behaviour.
- **201.C14 (S-R9; no change, justified).** The fallback summaries "Program waiting/done/failed"
  cannot appear today, because the drain always sets a title. They exist because the match over
  `NotificationKind` is exhaustive, and they are tested.
- **201.C15 (scheduled: the orchestrator applies it, since lanes do not edit skills).** The
  `freminal-bench-table` skill has no row for the program-status watch. Proposed row after the
  `DrainFixture` row (line 174):
  `| Program-status attention drain over 4x4 panes (steady, one change) and one pane of 256
  records (one state change, shifted by an eviction) via the window_bench seam |
  damage_decision (IDs program_status_watch_steady, program_status_watch_one_change,
  program_status_watch_flood_256, program_status_watch_flood_evict_256) |
  bench_damage_decision |`. The badge across panes is covered by the existing `tab_bar` IDs.

Findings from the final whole-branch review (F) of `765bcc82..27ccbff6`, all fixed in this task:

- **201.C16 (F-S1).** The kitty reference, the design decisions and the user page did not say
  that a transition that would show nothing does not rank or start the window (201.C2). Each
  now says it.
- **201.C17 (F-N1).** The comment on `FrameAttention::decide` claimed a focus gain never resets
  and requests in one frame. A focused but minimised window can do both. The comment now names
  that case: the reset goes first, so the new request stands.
- **201.C18 (F-N2).** The badge-only path (every tab, every frame) cloned the leader's snapshot
  and scanned the winner twice. It now keeps only the winning badge. Both paths share one walk.
- **201.C19 (F-N3).** The steady bench's first iteration observed all 16 panes. The fixture now
  primes the watches, and a test checks that.
- **201.C20 (F-N4).** Half of the evicting flood bench's iterations were front insertions,
  which the emulator never does. Every iteration is now a forward eviction.

**Fuzzing decision (confirmed at 201.4).** No parser, emulator or snapshot change. The tracker
is GUI-only and reads already-capped snapshot data, and no fuzz target reaches the GUI, so
there is no target change. The tracker gets exhaustive hermetic unit tests instead.

**Performance.** `Cell`, `Row` and the snapshot are untouched. Benches to run against `main` (the
orchestrator's callgrind gate): `tab_bar` (`few_tabs/4`, `overflow/40`, `long_titles/8`),
`damage_decision` (`stage_chrome_steady_frame`, `drain_window_commands_steady`, and the new
`program_status_watch_steady`).

---

## Task 202 — Kitty File Transmission Consent (v0.13.4; activated 2026-12-22)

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

### Task 202 — activation findings (2026-12-22, against `e9b13402`)

**Sequencing deviation.** Task 209 has not landed (still a stub). The maintainer approved
starting Task 202 on 2026-12-22 regardless; R202.1 records how the new keys get their Settings
location and "since" data.

**What the code does today.**

- `[security] allow_kitty_file_transfer: bool` (`freminal-common/src/config.rs`, default
  `false`) maps to `HostCapabilities::kitty_file_transmission`
  (`freminal-common/src/host_capabilities.rs`: `KittyFileTransmission::{Allowed, Refused}`) in
  `freminal/src/gui/host_capabilities.rs`. The Settings window shows it as a checkbox
  (`freminal/src/gui/settings.rs`); the home-manager module declares it as a nullable bool, so
  a user who never set it gets the new default.
- The consent gate is in `resolve_kitty_transmission`
  (`freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs`): a host medium under
  `Refused` answers `EBADF`, the same reply as a failed open, before anything is opened or
  removed. The read runs on the PTY thread, synchronously, in the command's handler.
- The feature query (`a=q,e=…`) advertises `t=f`/`t=t`/`t=s` only under `Allowed`
  (`freminal-common/src/buffer_states/kitty_graphics.rs`).
- Task 133's shared prompt (`freminal/src/gui/consent/`) carries two protocol kinds,
  `ConsentProtocol::{FileTransfer, Clipboard}` (`freminal-common/src/buffer_states/consent.rs`);
  adding a third is a deliberate change to that type. The emulator's `ConsentRequests` registry
  (`terminal_handler/consent_requests.rs`) allocates ids and caps pending requests at
  `MAX_PENDING_CONSENTS` (32); the GUI caps a pane at eight queued prompts. The decision is
  `Allowed` / `AllowedForSession` / `Denied`, or `NotAsked` when nobody was asked. Prompts
  have no timeout.
- Task 102 built an output hold: while `file_transfer_hold()` is `InputHold::Held`,
  `TerminalState` keeps every later output and raw byte in order (`deferred`), stops PTY reads
  (throttling the child), lets keys, resize and focus through, and replays the waiting output
  under the right parser modes when the hold ends (`freminal-terminal-emulator/src/state/internal.rs`).
  Plain output pays one `BatchAttention` field read for this.
- The spec requires query replies in byte order ("must reply to query actions immediately
  without processing other input") and one identical error for every failure to read an image
  file (kitty: `EBADF`).
- `FreminalToastCategory` (`config.rs`) has six categories, each with a `routing_*` key in
  `[notifications]`; the GUI raises the OSC 52 toasts from `freminal/src/gui/clipboard_reads.rs`.

**Open questions (maintainer).** Each lists options; the recommendation is first.

- **R202.1 — Task 209 sequencing.** (a) Proceed; Task 209 adds the Settings location and
  "since" data to every option when it lands, including these two keys, and its stub gets a
  note naming them. (b) Pause 202 until 209 lands.
- **R202.2 — Default.** (a) `ask`. (b) `deny` (today's behaviour). (c) `allow` (WezTerm and
  Ghostty).
- **R202.3 — How a request waits under `ask`.** (a) Hold the pane's output with Task 102's
  hold until the user answers: the command runs at exactly the stream position and cursor it
  arrived at, query and DA1 replies stay in order, the PTY thread never blocks, keys still
  pass, and at most one image prompt per pane can exist, because nothing after it is parsed.
  The cost: the pane's output stops while the prompt is up. (b) Refuse the first request and
  ask; an answer applies only to later requests. The first image is lost, and a program using
  `q=2` never retries. (c) Run only the image command later. Rejected: it would place the image
  at a stale cursor and reorder it against later `a=p` / `a=d` commands.
- **R202.4 — Timeout (only with R202.3 a).** (a) 30 s, after which the request is refused as
  if denied (this request only), the prompt is withdrawn and the refusal toast says it timed
  out. A pane in a background tab would otherwise hold its program's output indefinitely.
  (b) No timeout: the pane waits for an answer, like other Task 133 prompts. (c) Another
  length.
- **R202.5 — Scope of an answer.** The shared prompt offers Allow, Allow for session, Deny.
  (a) Allow is this request only. "Allow for this pane" covers `t=f`, `t=t` and `t=s` from that
  pane until it closes; it survives RIS and DECSTR, as the OSC 5522 allow-list does. Deny
  covers this request and silences further prompts from the pane until it closes, so an editor
  showing many images asks once. Later requests are refused, with no new toast. Changing the
  policy in the config clears both. (b) As (a), but Deny covers this request only and the next
  image asks again. (c) A grant per window, or per process until restart. (d) A grant limited
  to a directory. This would need a path model, so it would be a later task.
- **R202.6 — Probes under `ask` without a grant.** (a) A query (`a=q`) with `t=f`/`t=t`/`t=s`
  is refused at once with `EBADF`: no prompt, no hold, no toast. The feature query advertises
  those media only under `allow` or with a pane grant. Programs that probe then fall back to
  `t=d`, which needs no consent, and only programs that send files without probing see a
  prompt. (b) A query prompts and holds like a transmit.
- **R202.7 — What the program is told.** (a) Every outcome that is not a grant (deny, the
  user's Deny, a timeout, a sticky Deny, `NotAsked` because a queue or budget was full) answers
  `EBADF`, the same reply as an unreadable file. This follows the spec's single-error rule and
  Task 148. It differs from OSC 5113, which answers `EBUSY` for `NotAsked`. (b) `EBUSY` for
  `NotAsked`, as OSC 5113 does.
- **R202.8 — Refusal toast.** Proposed key `[notifications] routing_kitty_file_images =
  "toast" | "disabled"` (default `"toast"`), category `KittyFileImages`, shown once per pane
  per pane lifetime (surviving RIS), never for a refused probe (R202.6 a). Wording:
  - for `deny`, the user's Deny and a sticky Deny: "Images sent as files were blocked in this
    pane. To show them, set [security] allow_kitty_file_transfer to "ask" or "allow"."
  - for a timeout: "An image request in this pane went unanswered and was blocked."
- **R202.9 — Prompt wording.** Heading "Image File Request". Body: "A program in tab N, pane
  M wants to read an image from this computer:", followed by the path or shared-memory name as
  the program's claim (sanitised and capped, as Task 133 does). For `t=t` and `t=s` it adds
  "and delete it after reading". Buttons: "Allow", "Allow for this pane", "Deny". If R202.5 (a)
  is chosen, Deny's tooltip says it blocks further requests from the pane.

**Rulings (2026-12-22).** R202.1 (a), by the orchestrator: proceed before Task 209, which adds
its Settings location and "since" data to every option, these keys included, when it lands.
R202.2–R202.9, by the maintainer: every recommendation (a) as written above, including the
toast key, the once-per-pane rule and both toast wordings (R202.8), and the prompt heading,
body, buttons and Deny tooltip (R202.9). The maintainer added that the default change is
user-visible: it needs a changelog fragment, `config_example.toml`, the user docs, and a
migration of the old bool through the real load path (`ConfigPartial` / `apply_partial`,
`freminal-config-options`) with tests, so `true` and `false` keep their meaning.

**Rulings after the branch reviews (2026-12-22, maintainer, relayed by the orchestrator).**

- **R202.10 — Real PTY backpressure, in this task (202.C12, option a).** The PTY read channel
  becomes bounded (about 64 reads, around 256 KiB; the exact number justified in the code), so
  a hold stalls the child through the kernel PTY buffer instead of queueing its output. This
  widens Task 202 to the read path in `freminal-terminal-emulator/src/io/pty.rs` and
  `interface.rs`, and fixes Task 102's file-transfer hold too (202.C13). Required: closing the
  pane or dropping the emulator while the reader is blocked on a full channel ends the reader
  promptly (tested through a dropped receiver, not a timeout); a flooding child under a held
  `t=f` keeps the channel at or below the bound, and the child is shown blocked if that is
  observable hermetically; no path may block the GUI or the PTY consumer on that channel (every
  sender and receiver audited, including the wake-on-close reader, recording taps and drain
  loops). Gate: callgrind against `main` by the orchestrator; timed flood runs here only with
  PSI below 2; over +2 % Ir explained, over 5 % a stop. Doc comments and plan text that say the
  hold throttles the child are made true.
- **R202.11 — Long paths in the prompt (202.C8).** Amends R202.9's body. When the shown claim
  is longer than 256 bytes, the claim line is "…" followed by its last 200 bytes (cut forward
  to the next grapheme boundary, never inside an escape) and " (N bytes)", N being the claim's
  full length. When the claim has a `..` component, a line follows it: "This path contains
  "..", so it may point outside the folder it starts with." The buttons stay on screen: if the
  dialog can be pushed off screen another way (a long name alone), its height is capped or the
  body scrolls with the buttons pinned. Tests: the padded `./`…`../.ssh/id_rsa` case, the
  exact 256-byte edge, and a non-ASCII path.
- **R202.12 — The read-channel micro-bench (orchestrator, provisional).** With the bound,
  `bench_pty_read_channel/drain_batch64_4k` is about 2x slower and noisy (median 2.7 ms against
  1.23 ms): its consumer never parses, so it measures only the producer/consumer wake handoff.
  Accepted (option a) on condition that a real flood with a real PTY child (`seq 1 3000000`,
  64 MiB of `a`), timed from spawn to the child's exit with the output parsed, has a median
  within 5 % of `e9b13402` over five interleaved passes each at PSI below 2. If worse, a bound
  of 256 is measured the same way and both sets go back to the orchestrator. The bench-table
  row then says the micro-bench is not a regression gate. Code check: the consumer removes one
  read at a time and parses it before the next `try_recv`, so slots free during parsing and the
  reader refills in parallel.

  **Outcome (orchestrator, 2026-12-22): bound 256.** It passes the gate as written, and 1 MiB per
  held pane is still a hard bound where the old channel had none. Measured with the production
  consumer (`spawn_pty_tab`, headless) and a real child, the `#[ignore]`d tests `flood_seq` and
  `flood_zeros` in `freminal/src/gui/pty.rs`, base `e9b13402` against the branch, interleaved,
  every pass at PSI `some avg10` below 2 (value in brackets). Times in ms; outliers kept.

  | Bound | Workload        | Base                                                        | New                                                         | Medians           |
  | ----- | --------------- | ----------------------------------------------------------- | ----------------------------------------------------------- | ----------------- |
  | 64    | `seq 1 3000000` | 704 (1.49), 741 (1.00), 743 (0.67), 782 (0.54), 768 (0.36)  | 711 (1.49), 726 (1.00), 788 (0.67), 784 (0.44), 3102 (0.36) | 743 / 784, +5.5 % |
  | 64    | 64 MiB of `a`   | 936 (1.22), 1003 (0.82), 899 (0.67), 905 (0.44), 894 (1.45) | 939, 888, 889, 901, 941 (same passes)                       | 905 / 889, −1.8 % |
  | 256   | `seq 1 3000000` | 887 (1.85), 1245 (1.58), 759 (1.16), 762 (0.95), 753 (0.63) | 1756 (1.85), 913 (1.58), 760 (1.16), 783 (0.77), 720 (0.63) | 762 / 783, +2.8 % |
  | 256   | 64 MiB of `a`   | 990 (1.94), 2312 (1.30), 910 (1.16), 891 (0.77), 899 (0.52) | 1092 (1.94), 895 (1.41), 906 (0.95), 908 (0.63), 924 (0.52) | 910 / 908, −0.2 % |

  At 64 the `seq` median failed the gate on one outlier (3102 ms; without it +1.6 %), so 256 was
  measured as the ruling required. The bench-table row now says `drain_batch64_4k` measures the
  handoff alone and is not a regression gate, and names the two flood tests as the gate.

**Subtasks (revised after the rulings).**

| #     | Subtask                                                                                     | Status  |
| ----- | ------------------------------------------------------------------------------------------- | ------- |
| 202.1 | Config: tri-state policy, bool compatibility, wiring, Settings, home-manager, toast key     | Done    |
| 202.2 | Host capability `Ask`; feature-query advertising per R202.6                                 | Done    |
| 202.3 | `ConsentProtocol` image-file kind; GUI prompt text and buttons                              | Done    |
| 202.4 | Emulator: pending image consent, output hold, grant/deny state, timeout, reset, pane exit   | Done    |
| 202.5 | Refusal toast: once-per-pane window command, GUI routing                                    | Done    |
| 202.6 | Fuzz: host-media harness under `ask` with a fake GUI; recorded decision                     | Done    |
| 202.7 | Docs: kitty reference, `docs/`, `docs/vt`, changelog, `config_example.toml`, test script    | Done    |

- **202.1** — Scope: `freminal-common/src/config.rs`, `freminal/src/gui/settings.rs`,
  `freminal/src/gui/settings_dispatch.rs`, `nix/home-manager-module.nix`,
  `config_example.toml`, `fuzz/dict/config_toml.dict`. Add the policy enum
  `KittyFileTransmissionPolicy { Allow, Ask, Deny }` (serialised lowercase), accept the old
  bool (`true` -> `Allow`, `false` -> `Deny`), and wire it through every step of
  `freminal-config-options`. Add `FreminalToastCategory::KittyFileImages` and its routing key.
  The default becomes `Ask`. Deliverable: round-trip and bool-compatibility tests, and tests
  that load `true`, `false` and each string through `load_config`'s layered path (a later
  layer's bool overrides an earlier string, a later layer with no `[security]` section keeps the earlier value),
  plus the `every_config_section_survives_partial_merge` guard updated for the new type. Done
  when the config tests and clippy pass.
- **202.2** — Scope: `freminal-common/src/host_capabilities.rs`,
  `freminal-common/src/buffer_states/kitty_graphics.rs` (feature reply),
  `freminal/src/gui/host_capabilities.rs`, the fixtures that name the type (tests, fuzz,
  `xtask/src/fuzz/audit.rs`). `KittyFileTransmission` gains `Ask`. The feature query advertises
  host media under `Allowed`, or under `Ask` when the pane holds a grant (the grant is passed
  in, not read from the capability). Deliverable: mapping and advertising tests.
- **202.3** — Scope: `freminal-common/src/buffer_states/consent.rs`,
  `freminal/src/gui/consent/`. Add `ConsentProtocol::ImageFile { medium, shown, consumes }`,
  with the shown name as capped, sanitised claimed text and `payload_bytes` counting it. Add
  the prompt heading, body and button labels per R202.9. Deliverable: debug-redaction, cap and
  prompt-text tests.
- **202.4** — Scope: `terminal_handler/graphics_kitty.rs` (plus a new
  `terminal_handler/graphics_consent.rs` if it grows), `terminal_handler/consent_requests.rs`,
  the hold plumbing in `state/internal.rs` and `terminal_handler/mod.rs`, and the
  reset-classification table. Under `Ask`, a host-medium transmit with no grant and no sticky
  deny registers a consent request, stashes the command and holds output. The answer runs or
  refuses the command (`EBADF`) and releases the hold. A pane grant or sticky Deny is set per
  R202.5. Add the timeout per R202.4 on the existing retry and idle arm. A pane exit, RIS or a
  policy change settles a pending request. The plain-output path stays one field read
  (`freminal-bench-table` parse benchmarks before and after). Deliverable: unit and
  integration tests for each outcome, ordering against a following DA1, the cursor position
  at placement, and that nothing is opened before a grant.
- **202.5** — Scope: the emulator's window-command enum and its producer in
  `graphics_kitty.rs`, plus the GUI consumer (beside `clipboard_reads.rs`'s toast). A refused
  host-medium transmit (not a probe) raises one `KittyFileImagesRefused { reason }` per pane
  lifetime, even under `q=2`. The GUI routes it through `route_freminal_toast`. Deliverable:
  once-per-pane, reason and routing tests.
- **202.6** — Scope: `fuzz/src/host_media.rs`, `fuzz/fuzz_targets/terminal_state_host_media.rs`,
  seeds and the audit. Add an `Ask` policy with a fake GUI that answers each outcome, and an
  oracle: no file is opened before an `Allowed` answer, and every hold is released. Record the
  decision here.
- **202.7** — Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md` (graphics),
  `docs/kitty-protocols.md`, `docs/vt/sequences/apc/apc-kitty-graphics.toml`,
  `changelog.d/`, `config_example.toml`, `test-scripts/kitty_graphics.py`. Deliverable:
  `lint-markdown`, `vt check` and `changelog check` pass.

**Done notes.**

- 202.1 (`a5c4b892`): `KittyFileTransmissionPolicy`, read from the old bool through the layered
  load; `routing_kitty_file_images`; Settings combo box and toast row; home-manager accepts
  bool or string. `ask` refused like `deny` until 202.4.
- 202.2 (`01eafb3b`): `KittyFileTransmission::Ask`; the feature reply takes `HostMediaOffer`.
- 202.3 (`478fcd35`): `ConsentProtocol::ImageFile { medium, shown }` (a `ShownPath`, capped and
  escaped as receive paths are); per-protocol session label and hover texts.
- 202.4 (`942dfbe4`): `terminal_handler/graphics_consent.rs`. The gate sits at the entry of
  `handle_kitty_single` and `handle_kitty_animation_frame`, before decode. The kept command
  re-runs through the same entry. `input_hold()` combines the file-transfer hold with a waiting
  request; the paced retry still reads only the file-transfer hold, so it cannot spin. The
  timeout is a fourth idle-wake deadline in the PTY consumer. Every refusal goes through
  `refuse_image_file`. Two choices beyond the contract: a path or name over 4096 bytes is refused
  without a prompt (nothing that long is kept or shown), and once the program has ended an
  unasked pane refuses later images without a prompt. Callgrind against `e9b13402`: plain modes
  within 0.01 %, `kitty` +0.08 %, `kitty_file` +0.50 % (the new gate).
- 202.5 (`2b4acb6e`): `WindowManipulation::KittyFileImagesRefused(ImageRefusalNotice)`, latched
  once per pane; probes and over-long paths raise none. It is routed as a pane-centred warning
  toast through `route_freminal_toast` from the consent wire events.
- 202.6 (`9b6e2a9e`): **Fuzz decision.** `terminal_state_host_media` gains a session layout (first
  byte 0x80 and up): any policy, a fake GUI giving every answer (late and stale too), lapses on
  an injected clock, policy changes, RIS/DECSTR and program exit. Oracles are checked after every
  operation: nothing read before a grant, one settlement per request, the hold matches the
  waiting state, refusals byte-identical `EBADF`, one notice per pane, and no path in any window
  command's `Debug` string. There are 12 seeds. A 300 s run gave about 640 exec/s, `cov` 6226,
  `ft` 21012, no findings; region coverage of `graphics_consent.rs` was 78.9 %. Nightly
  minutes: `terminal_state` 34 -> 32, `terminal_state_host_media` 6 -> 8. Before this, no target
  reached the `ask` path: `terminal_state` and `string_caps` keep host media `Refused`. After the
  merge, run `cargo xtask fuzz-corpus push`.
- 202.7 (`80e5009d`): user docs (`docs/kitty-protocols.md`, "Images from files"), the vt
  entry, `KITTY_PROTOCOL_REFERENCE.md` (media, feature query, differences from kitty),
  `DESIGN_DECISIONS.md` (security default, three consent protocols), changelog fragment
  `kitty-image-files-ask.toml`, `test-scripts/kitty_graphics.py`, the trust-boundary skill.

Cleanup entries (from the spec-conformance and security reviews of the branch):

- **202.C1 (fixed).** After the program ended, an unasked pane became `Denied`, so a host
  medium still in the held output raised the "blocked" toast though nobody denied anything.
  Now the pane becomes `PaneImageGrant::Ended`: uniform `EBADF`, no notice. A user's Deny
  before the exit keeps its notice. Tests in `tests/kitty_image_consent.rs`.
- **202.C2 (fixed).** A request nobody could be asked about (`NotAsked`) raised the "blocked"
  toast, whose advice names a policy that may already be `ask`. R202.8 does not list it as a
  trigger: it now raises no notice and leaves the once-per-pane latch unused. Tests.
- **202.C3 (fixed).** The notice is latched in the emulator, so dropping it at the full Report
  budget silenced it for the pane's life; a program could pre-fill the budget. It is now
  admitted past the cap like a matched withdrawal (at most one over the cap per pane), still
  counted so release stays symmetric. Test in `freminal/src/gui/pty.rs`.
- **202.C4 (fixed).** No test covered the hold through `DCS tmux` passthrough. Two tests: one
  wrapped `t=f` asks and holds the DA1 behind it; two in one wrapper are held one at a time.
- **202.C5 (fixed).** The config schema described only the three strings, rejecting the legacy
  booleans freminal still reads. The field's schema is now `anyOf` the policy and a deprecated
  boolean; the site-data exporter skips deprecated alternatives, so `config.json` is
  byte-identical. An xtask test checks the schema accepts `true`, `false`, `"allow"`, `"ask"`,
  `"deny"` and rejects others.
- **202.C6 (fixed).** The fuzz oracle licensed a whole step for an Allow-once answer, so a
  leak of the one-time grant to a command released by the same answer would pass. The licence
  is now scoped to the answered command; ledger and session tests, and an integration test
  with two `t=f` in one read.
- **202.C7 (fixed).** The consent harness did not reach chunked transfers, `a=f` frames, two
  commands in one tmux wrapper or the `e=` feature query. New op tags 10–13 (0–9 unchanged),
  five seeds, and an offer oracle (`t=` listed exactly under allow or a grant). 300 s run:
  about 510 exec/s, `cov` 6875 -> 6980, `ft` 22791 -> 25879, no findings.
- **202.C8 (fixed, R202.11).** A padded path (`./` repeated, then `../`) pushed the real target
  to the end of a long block and the buttons off screen. `freminal/src/gui/consent/claim.rs`
  shows a claim over 256 bytes as `…`, its last 200 bytes (cut forward to a whole grapheme or
  escape) and its length in bytes of the escaped text, which is never shorter than the raw
  claim; a `..` component adds the ruled warning line. A claim whose escaped form would pass
  the shared 4096-byte display cap is refused at the gate instead (202.C16). No height cap was needed: the claim line
  is now at most about 260 bytes, and a test bounds the body height.
- **202.C9 (fixed).** On OpenBSD `t=s` prompted and held, then always failed. It is now refused
  at the gate there: uniform `EBADF`, no prompt, no hold, no notice.
- **202.C10 (no change).** A later config layer whose `[security]` table omits
  `allow_kitty_file_transfer` resets it to `ask`, even over an earlier `deny`. Every section but
  `[keybindings]` layers whole, as `docs/configuration.md` says; the result is never `allow`.
- **202.C11 (fixed).** Module docs said a kept command runs at the cursor it arrived at (a
  resize while waiting moves it) and implied the hold throttles the child. Corrected.
- **202.C12 (fixed, R202.10 and R202.12).** While a request waited, the consumer stopped
  reading but the PTY reader thread kept sending 4 KiB reads into an unbounded channel
  (`interface.rs`), so `t=f` followed by a flood grew memory without bound for up to 30 s per
  request, repeatably. The channel now comes from `io::pty_read_channel`, bounded to
  `PTY_READ_QUEUE_CAPACITY` (256 reads, 1 MiB): a held pane parks the reader in `send`, the
  kernel buffer fills and the child blocks in `write`. A reader parked there ends when the
  consumer drops the receiver, which every consumer exit path does; the consumer itself never
  blocks on the channel (its read arm is `never()` while held, and its drains use `try_recv`).
  Tests with a real PTY child: the flood stops at the bound and loses nothing when resumed; a
  dropped receiver ends a parked reader and the child is hung up; a held `t=f` leaves a flooding
  child at the bound until Allow. Each asserts the channel's capacity, so all three fail against
  an unbounded channel.
- **202.C13 (Task 102; fixed by 202.C12).** Task 102's file-transfer hold (OSC 5113, a partly
  applied packet) had the same unbounded queueing behind an off-by-default policy. The bounded
  channel of 202.C12 stalls the child for that hold too.

From the final whole-branch review:

- **202.C14 (awaiting maintainer ruling).** After the user's Deny under `ask`, the "blocked"
  toast (R202.8 wording) tells them to set the option to "ask" or "allow"; setting "ask" again is
  not a change, so the pane stays denied and the advice does nothing (pinned by
  `a_policy_set_again_to_the_same_value_keeps_the_pane_decision`). Recommended: a third notice
  wording for a user's Deny, for example "Images sent as files were blocked in this pane because
  you chose Deny. They are allowed again in a new pane, or after changing [security]
  allow_kitty_file_transfer.", keeping the ruled wording for the `deny` policy. Done in this
  task once ruled.
- **202.C15 (fixed).** The op tag moved from `tag % 10` to `tag % 14`, so raw tag bytes of 10 and
  more changed meaning; the seed `consent_lapse_then_next_asks` lost its lapse. Re-encoded; the
  other seeds checked; the doc comment says what kept its meaning.
- **202.C16 (fixed).** A raw path under 4096 bytes could escape past the shared display cap and
  be prompted with its end not shown. It is now refused at the gate (uniform `EBADF`, no
  prompt, no notice), as OSC 5113 does for a path too long to show; the extra prompt line of
  202.C8 is gone.
- **202.C17 (fixed).** The 202.C6 oracle limited a one-time Allow by count, not by command; it
  now checks that every read, stored image and success reply belongs to the answered request.
- **202.C18 (fixed).** Changelog fragment `file-transfer-pause-bounded.toml` for the user-visible
  part of 202.C13.
- **202.C19 (fixed).** `PTY_READ_QUEUE_CAPACITY` docs: at most 1 MiB (it counts reads); the old
  queue grew rather than filled; the one-batch measurement was at 64 reads.
- **202.C20 (fixed).** A non-UTF-8 path was prompted and then always failed on Allow; it is
  refused at the gate like the platform case.
- **202.C21 (fixed).** The consumer exit-path tests in `freminal/src/gui/pty.rs` now use the
  bounded channel, with a Hold-exit test whose sender is parked on a full channel.
- **202.C22 (orchestrator).** The R202.10 callgrind gate for the bounded channel is run by the
  orchestrator against `main` before the PR; its result is recorded here when it comes back.
- **202.C23 (fixed).** The platform refusal of 202.C9 takes the platform as a value, so both
  cases are tested on every platform.
- **202.C24 (fixed).** Bool fields and parameters in the consent fuzz harness became enums.
- **202.C25 (fixed).** Two tests leaked a temp file on a failed assertion; they use drop guards.
- **202.C26 (no change, explained).** 202.4 moved the kitty clipboard-write reset into
  `reset_in_flight_transfers`. It was needed: with the reset table's new `image_consent: _`
  line, `reset()` reaches 101 lines and fails `clippy::too_many_lines` otherwise.
- **202.C27 (fixed).** A test compared a signal through an `as` cast; it no longer does.

Spec-review findings settled by the rulings, no change: the prompt's "and delete it after
reading" (R202.9), Escape on the prompt meaning a sticky Deny (R202.5), and the 30 s timeout
starting at the request rather than when the prompt is shown (R202.4).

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
- **R213.6 (orchestrator, 2026-12-22):** 213.C10, the fuzz oracle rule for a refused block, is
  scheduled to Task 193.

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
  - **Verification:** `su_m`, `sd_m`, `il_m`, `dl_m`, `lf_full_mi` Ir (the line feed inside the
    margins; since 213.8 `lf_full_m` starts outside them and does not scroll, so it is only a
    control) and `bench_region_scroll_declrmm`; the existing confinement tests unchanged.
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
- **213.C9 — a text-sizing block refused after its wrap has already changed the screen.**
  - **Surface:** PR #695 review. `fit_block_top` ran `advance_row_for_wrap` (which scrolls the
    margin columns, moves the cursor, re-joins or pushes a row) and only then
    `make_room_below` checked the block's rows for a DECDWL/DECDHL row; a refusal there left
    the wrap's changes in place. The pre-wrap check looked at the landing row only.
  - **Impact:** a block that freminal ignores (`osc-66`: "a scaled block on a double-width line
    is ignored"; kitty's text-sizing spec discards a block that cannot be drawn) still scrolled
    the margin columns or moved the cursor and cleared its pending wrap. Two forms: the wrap
    at the bottom of a region confined by narrower margins, with a double-size row above the
    landing row (introduced by this task's 213.3/213.4: on `main` the same streams place the
    block); and a wrap from above the bottom margin onto a row with a double-size row below it,
    with or without margins (on `main` since Task 104).
  - **Scope of fix:** `freminal-buffer/src/buffer/multicell/mod.rs`.
  - **Approach:** the refusal decision (`rows` above the region's height, or any row the block
    ends on being double size) moves out of `make_room_below` into the read-only
    `block_verdict_at`, which `make_room_below` and `fit_block_top` call; `fit_block_top` asks
    it for the landing row before the wrap. No wrap branch changes a row width, so the verdict
    is the same before and after the wrap; a wrap onto a fresh row cannot be refused. Refusal
    semantics are unchanged. `push_missing_insert_row` was checked for the same order problem
    and cannot precede a refusal: without a wrap the cursor row always exists, and a wrap's
    landing row is now checked first.
  - **Verification:** three tests in `multicell/scroll_room_tests.rs` (the reported 20×6 case,
    the partial-region case, the no-margins case), each comparing every row's cells, width,
    origin and join, the cursor and the pending wrap before and after, each failing first; two
    guards (no double-size row: the block wraps and is placed); seed
    `fuzz/seeds/multicell_ops/block_refused_after_confined_wrap`; `fuzz-replay`.
  - **Status:** fixed on this branch (2026-12-22). The block path is not on a benchmarked text
    or wrap path, so no Ir re-check.
- **213.C10 — no fuzz oracle notices a refused block that changed the screen.**
  - **Surface:** checking 213.C9's fuzz reach. `multicell_ops` generates every ingredient
    (DECLRMM, margins, DECSTBM, DECDWL, DECAWM, text, tall blocks) but its oracle checks
    structure only, so 213.C9 passed it; `terminal_state` has the same gap.
  - **Impact:** a regression of 213.C9's kind is found only by the unit tests.
  - **Scope of fix:** the `multicell_ops` oracle (`fuzz/src/multicell_ops/`): after a block
    operation that draws no block cell, the screen, cursor and wrap state equal those before
    it.
  - **Approach:** snapshot before each block op; compare when the op placed nothing. Needs care
    where a block legitimately skips past another block before it is discarded (the skip moves
    the cursor), so the rule may apply only to a block discarded by its first fit.
  - **Verification:** the rule fails on the 213.C9 seed with the fix reverted; `fuzz-replay`;
    a 300 s run.
  - **Status:** scheduled to Task 193 (R213.6, 2026-12-22); listed in its stub's scope.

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

### Activation (2026-12-22)

**Ruling R214.1 (task lead, 2026-12-22): the OS preference is carried as `ColorScheme`, not a
new enum.** Reasons:

- The value space is the same two states, dark and light, and the code already treats an OS
  preference as a `ColorScheme`: `ThemeMode::color_scheme(os_preference: ColorScheme)`
  (`freminal-common/src/config.rs`), `EffectiveTheme::resolve(theme, os_preference:
  ColorScheme)` and `FreminalGui::layout_theme(os_preference: ColorScheme)` (`gui/layout_ops.rs`) take it, and
  `PerWindowState::os_color_scheme()` converts the stored `bool` into one on every read. A second
  enum would add a conversion at each of those seams for no added meaning.
- `ColorScheme` names a scheme, not whose choice it is; the field and parameter names carry the
  source (`os_color_scheme`). Its doc comment, which today describes only the effective scheme,
  is widened to say it also names the scheme the operating system asks for.
- It already lives in `freminal-common`, which both `ThemeConfig` and the GUI see, so no new
  type crosses a crate boundary.

The one trap is the default. `ColorScheme::default()` is `Dark`, while the two places that seed
the preference before a window exists use `false`, that is light: `SettingsModal::new()` and the
`VisualPreview::from_config(&config, false)` seed in `FreminalGui::new` (`gui/mod.rs`). Those
become an explicit `ColorScheme::Light`, never `ColorScheme::default()` or `..Default::default()`,
so no behaviour changes. When the OS reports no preference, `ctx.theme()` falls back to egui's
own default exactly as before; the conversion `egui::Theme::Dark => ColorScheme::Dark`, otherwise
`Light`, maps the same as `ctx.theme() == egui::Theme::Dark` did.

### Subtasks

- **214.1 — Carry the OS preference as `ColorScheme`.** One commit, because every signature
  changes together. **Done 2026-12-22:** every former `false` seed maps to `ColorScheme::Light`;
  the suite passes with only call sites changed. The final review found no behaviour change;
  its six naming and comment nits (stale "OS-dark" comments and field docs, a local shadowing
  `os_color_scheme(ctx)`, two fully qualified `ColorScheme` paths, a clumsy loop variable) were
  fixed in a follow-up commit. No cleanup entries were needed.
  - `os_prefers_dark(ctx) -> bool` in `gui/app_impl.rs` becomes `os_color_scheme(ctx) ->
    ColorScheme`, read once per site from `ctx.theme()`, with the same mapping.
  - `ThemeConfig::active_slug(&self, os_preference: ColorScheme)`; its tests take the enum.
  - `PerWindowState.os_dark_mode: bool` becomes `os_color_scheme: ColorScheme`; the bool-to-enum
    accessor `PerWindowState::os_color_scheme()` goes (callers read the field).
  - `SettingsModal.os_dark_mode` and its public methods (`open`, `open_to_tab`,
    `show`, `show_standalone`, `draft_active_theme_slug`, the `os_dark_mode()` getter, renamed
    `os_color_scheme()`) take or return `ColorScheme`.
  - `VisualPreview::from_config(config, os_preference: ColorScheme)`.
  - Every `bool` parameter carrying the preference in `app_impl.rs`, `layout_ops.rs`,
    `settings_dispatch.rs`, `tab_spawning.rs`, `actions.rs`, `menu.rs`, `effective_theme.rs`
    and `mod.rs`, and the `if os_dark_mode { Dark } else { Light }` conversions they feed; the
    `false` seeds in the test and bench helpers (`app_impl/window_bench.rs`, `tab_bar_bench.rs`,
    `test_support.rs`, `menu_bar_visibility.rs`) become `ColorScheme::Light`.
  - Comments naming `os_dark_mode` are updated; `ColorScheme`'s doc comment is widened (R214.1).
  - **Verification.** Existing theme, preview and `?2031` tests pass with only their call sites
    changed to the enum; `cargo xtask test`, clippy `-D warnings`, fmt, machete, `check-docs`,
    `check-windows`, `check-macos`. No changelog fragment: nothing a user can see changes (the PR
    carries `no-changelog`).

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

### Task 215 activation (2026-12-22)

**What the code does today.**

- The PTY thread owns the effective offset: `TerminalEmulator::requested_scroll_offset`
  (`freminal-terminal-emulator/src/interface.rs`), rows from the live bottom. The GUI's
  `ViewState::scroll_offset` copies the snapshot's `scroll_offset` every frame
  (`gui/app_impl.rs`, both the active-pane load and the per-pane render loop) and sends requests
  as `InputEvent::ScrollOffset { offset, extra_rows }`, built by `scroll_event`
  (`gui/terminal/input.rs`) from a snapshot. The senders are the wheel, the scroll keybindings,
  the scrollbar, search next and previous, previous and next command, and the fold resend.
- `handle_incoming_data` resets the offset and the fold `extra_flatten_rows` to 0 whenever the
  view is scrolled back or extended. A resize keeps the view (Task 177): `handle_resize_event`
  notes the top row by `RowNumber` (`scrolled_view_top_row`) and finds it again through the
  reflow log (`scroll_offset_for_top_row`). That function already goes to the oldest retained
  row when the top row was evicted, and to the live bottom on a dropped row or a log gap.
- Nothing returns the view to the bottom on a keypress or a paste: the echo's output does.
  `ClearScrollback` sets the offset to 0; Reset Terminal is RIS fed through
  `handle_incoming_data`.
- A snapshot showing the same rows under a different offset costs little. The merge cache is
  keyed by the window's first `RowNumber`, row epochs carry over, and the damage path does not
  read `scroll_offset`, so the pane reports `Unchanged` (the cursor is hidden while scrolled
  back). The scrollbar thumb is the exception: it is painted on the egui painter and repaints
  only when its visibility or hover changes (`scrollbar_damage_decision`, `gui/terminal/widget.rs`),
  so a thumb that moves while the rows stay put is left stale.
- No benchmark runs output or a snapshot build with a nonzero offset.

**What the peers do (behaviour, from documentation and source as tie-breaker).**

- xterm: output scrolls the view to the bottom by default (`scrollTtyOutput`, mode 1010); with it
  off and `autoScrollLock` (or Scroll Lock) on, the viewport stays on the same lines until it is
  scrolled past the `saveLines` limit, after which Scroll Lock has no further effect. A keypress
  returns to the bottom only with `scrollKey` (mode 1011), off by default.
- kitty: output keeps a scrolled-back view on its lines (the scroll position grows with each
  line pushed into history and is capped at the history's size, so a view whose lines are
  evicted stays at the oldest line). A key press that sends a key, other than a modifier, returns
  to the bottom. Entering or leaving the alternate screen, clearing the scrollback and RIS return
  to the bottom.

**Rulings.**

- **R215.2 (lead).** The PTY thread keeps owning the offset (the 177.C3 decision: the GUI's copy
  mirrors the snapshot). Around each `handle_incoming_data` call on a scrolled-back primary
  screen, the top row is noted by `RowNumber` with the reflow generation, and the offset is
  recomputed from it afterwards with `scroll_offset_for_top_row`, the machinery the resize path
  already uses. Offset 0 keeps following the live bottom, unchanged.
- **R215.3 (lead, settled by kitty and xterm).** When the top row is evicted, the view stays at
  the oldest retained row and the history moves under it.
- **R215.4 (lead, settled by kitty).** Entering or leaving the alternate screen returns the view
  to the live bottom. The alternate screen has no scrollback, and `build_snapshot` already forces
  offset 0 there.
- **R215.5 (lead).** ED 3, RIS (including Reset Terminal) and Clear Scrollback return the view to
  the live bottom, even when output follows in the same read: the history the view was in is gone
  (215.C3's `HistoryEpoch`; the Clear Scrollback handler also sets 0 itself).
- **R215.6 (lead).** A scroll request from the GUI is resolved against the snapshot it was
  computed from. Kept as a distance from the bottom, a request computed before a burst of output
  and applied after it lands the view rows away from where the user scrolled. The request carries
  the logical top row it asks for and the snapshot's reflow generation (`reflow_latest`), or
  says "live bottom"; the PTY thread follows the row through the reflow log as R215.2 does.
- **R215.7 (lead).** The fold `extra_flatten_rows` request is kept while the view stays on its
  rows (the folds it was computed for are still in the window) and is cleared with the offset
  when the view returns to the bottom. At the live bottom, output clears it as today.
- **R215.8 (lead).** Mouse reporting is unchanged: reports are already suppressed while scrolled
  back (`gui/terminal/pty_mouse_report.rs`, `input.rs`), so a view kept back keeps them
  suppressed. Task 211 is a stub with no code yet; its activation must account for a view that
  output no longer moves.
- **R215.9 (orchestrator, 2026-12-22).** Any key press that sends bytes to the child, and any
  paste, returns the view to the live bottom, handled on the PTY thread when it receives the typed
  or pasted bytes. Modifier-only keys, mouse reports, focus reports and replies the terminal
  generates (window reports, clipboard replies, OSC 99) do not count. Broadcast input counts for
  every pane that receives it. This keeps today's behaviour (the echo used to do it), so there is
  no option. kitty returns to the bottom on a key press but not on a paste (its paste only writes
  the bytes); freminal does both.
- **R215.10 (orchestrator, 2026-12-22).** Nothing shows that output arrived while scrolled back:
  the scrollbar is visible while scrolled back and its thumb moves as the history grows.

**Subtasks.**

- **215.1 — Benchmark: output while scrolled back.** A new group `bench_scrolled_back_output` in
  `freminal-terminal-emulator/benches/buffer_benches.rs`, built like `bench_flood_pipeline`
  (124x31, scrollback at capacity, parse plus one `build_snapshot()` per drain) with IDs
  `seq_batch1` and `seq_batch64`, and the offset requested before every drain with
  `set_requested_scroll_offset`, so it compiles on `main` (where output resets the view) and
  measures the same input on both sides. Benches only. **Done 2026-12-22:** group id
  `scrolled_back_output` (IDs `seq_batch64`, `seq_batch1`), named like `flood_pipeline`; the flood
  fixture moved to file-level helpers both groups share, with `bench_flood_pipeline`'s timed body
  unchanged. Catalogue row: 215.C2.
- **215.2 — Keep a scrolled-back view through output (R215.2–R215.5, R215.7).**
  `interface.rs` (`handle_incoming_data` and the field docs), `terminal_handler/scroll_ops.rs`
  (doc comments only if needed). `handle_incoming_data_resets_scroll_offset` and the two
  "clears extra rows while scrolled back" tests are replaced by tests that the view stays on
  the same logical row through output, through eviction at capacity (the view pins to the oldest
  row), through a width-changing resize followed by output, and through a DECCOLM inside the
  output; that the alternate screen, ED 3, RIS and Clear Scrollback return it to the bottom;
  that offset 0 still follows the live bottom; and the `extra_flatten_rows` cases. **Done
  2026-12-22:** `handle_incoming_data` and `handle_resize_event` share one private pair
  (`note_scrolled_view_top`, `scroll_offset_below`) around a named `ScrolledViewTop`; the live-bottom
  path is unchanged (one branch). Fifteen unit tests and three rewritten integration tests
  (`interface_tests.rs`, `snapshot_build.rs`); nine fail with the old reset (scratch-copy
  break-check), the alternate-screen, ED 3, RIS and Clear Scrollback tests pin rulings both versions
  satisfy. Stale comments in `snapshot.rs`, `io/mod.rs`, `buffer/mod.rs` and `frame_dirty.rs`
  updated. Fuzzing: the `terminal_state` target already feeds output between nonzero
  `set_requested_scroll_window` calls, so the new path is reached; its snapshot invariants are the
  oracle.
- **215.3 — Scroll requests carry the row they ask for (R215.6).** `InputEvent::ScrollOffset`
  (`freminal-terminal-emulator/src/io/mod.rs`) carries a named target (live bottom, or a top
  `RowNumber` with the `ReflowGeneration` it was numbered in) instead of a bare offset;
  `scroll_event` builds it from the snapshot; the PTY handler (`gui/pty.rs`) resolves it on the
  emulator. Tests: a request made against an older snapshot lands on the requested row after
  intervening output, eviction and a reflow.
  **Done 2026-12-22:** `InputEvent::ScrollView { target: ScrollTarget, extra_rows }` with
  `ScrollTarget::{LiveBottom, TopRow { row, numbered_in }}`; `scroll_event` keeps its signature, so
  no sender changed; `set_requested_scroll_target` resolves through the same `scroll_offset_below`
  as 215.2. Six emulator tests and two `scroll_event` tests; with the request applied as a bare
  distance (scratch copy) the after-output, survives-eviction, resize and alternate-screen tests
  fail. Stale `ScrollOffset` mentions in `search.rs`, `logging.rs` and `interface.rs` updated.
- **215.4 — The scrollbar thumb repaints when it moves.** `handle_scrollbar` returns the painted
  thumb rect; `ScrollbarDamageState` and `scrollbar_damage_decision` compare it, so a thumb that
  moves while the rows stay put forces the same repaint and `Full` present a hover change does.
  Classification: BOUNDABLE-WITH-WORK (old and new thumb rects are knowable, but the thumb is on
  the egui painter, outside per-pane damage, and no sanctioned transform for a non-cell rect
  exists); recorded as 215.C1. **Done 2026-12-22:** `ScrollbarOutcome::thumb_rect`,
  `ScrollbarDamageState::thumb` and `PaneRenderCache::scrollbar_thumb_last_frame`; four tests,
  including one that drives `handle_scrollbar` at a held offset with a growing scrollback (the
  thumb moves) and one that fails with the old decision (scratch copy).
- **215.5 — Return to the bottom on input (R215.9).** Mouse reports and the alternate screen's
  wheel-to-arrow bytes move from `InputEvent::Key` to a new `InputEvent::PointerInput`, so `Key`
  carries only typed, pasted, dropped and inserted text. The PTY thread classifies every
  `InputEvent` (no wildcard) and returns a scrolled-back view to the bottom before writing a
  `Key`'s bytes, republishing the snapshot when the view moved. Files: `io/mod.rs`,
  `interface.rs`, `gui/pty.rs`, `gui/terminal/input.rs` and the tests that receive mouse reports.
  Tests: the classification table over every variant; a scrolled-back pane returns to the bottom
  on `Key` and keeps its view on `PointerInput`, focus reports, each child-writing `Reply`,
  `Consent`, `ColorSchemeUpdate` and `ReflowApplied`; typing at the bottom requests no extra
  repaint.
  **Done 2026-12-22:** `InputEvent::PointerInput`; `TerminalEmulator::return_to_live_bottom` returns
  `ViewMove`; `input_event_view_effect` (no wildcard) and `input_outcome` in `gui/pty.rs`, which
  promotes a `Key` that moved the view to a repaint (typing at the bottom stays `NoRepaint`), and a
  key for an ended child leaves the view alone. Tests: the classification over every variant (the
  variant list is itself an exhaustive match), every non-`Key` variant run through `input_outcome`
  on a scrolled-back emulator (one `Reply` kind: every `GuiReply` travels as `InputEvent::Reply`, so
  the classification is per variant), and the real consumer thread returning the view on `Key` but
  not on `PointerInput`; four fail with `Key` classified as keeping the view (scratch copy).
- **215.6 — Documentation.** `DESIGN_DECISIONS.md` (the Task 177 bullet that says output resets
  the view, and a Task 215 entry), a `changelog.d/` fragment, and the plan's done notes. No page
  under `docs/` describes scrolling behaviour. **Done 2026-12-22:** "A Scrolled-Back View Keeps Its
  Place (Task 215)" in `DESIGN_DECISIONS.md`, the Task 177 bullet updated, fragment
  `changelog.d/scrolled-back-view-stays.toml`.

**Cleanup entries.**

- **215.C1 — Bound the scrollbar thumb's damage.** Surface: 215.4. Impact: while scrolled back
  during output every frame that moves the thumb is a full present, which is what live output
  costs today, so no regression against `main`. Scope: report the union of the old and new thumb
  rects as a bounded region instead of `Full`. Verification: damage-decision unit test and the
  pixel harness. Home: `FUTURE_PLANS.md` B.61.
- **215.C2 — Catalogue the new benchmark.** Surface: 215.1. `freminal-bench-table` (a skill) needs
  a row for `bench_scrolled_back_output`; skill edits are outside the lane. Home: the
  orchestrator, as for 201.C15.
- **215.C3 — ED 3 or RIS and then output in one chunk (adversarial review, blocking).** The noted top
  row fell below the new `row_base` and was treated like an eviction, so the view landed on the
  oldest row of the new history instead of the bottom. Fixed in the round-A review commit:
  `HistoryEpoch` (`freminal-buffer/src/buffer/history_epoch.rs`) advances on `erase_scrollback`,
  a full reset and every screen switch, never on eviction, scrolling or reflow; a view or a queued
  `ScrollTarget::TopRow` whose epoch changed goes to the live bottom. RIS already reached the
  bottom through the reflow log's gap; the bump makes it explicit.
- **215.C4 — A visit to the alternate screen inside one chunk (adversarial review).** Entering and
  leaving in one read kept the view; split over two reads it returned. Fixed by 215.C3's epoch.
- **215.C5 — Key releases and modifier-only keys returned the view (both reviews, blocking).** With
  kitty keyboard flags 2 or 8 these encode to bytes and travelled as `InputEvent::Key`. Fixed in
  the round-B review commit: `InputEvent::KeyReport` carries releases and modifier or lock keys
  alone (kitty's `is_modifier_key` counts Caps Lock, Scroll Lock and Num Lock), own pane and
  broadcast alike.
- **215.C6 — A kitty paste event kept the view (spec review).** With OSC 5522 paste events on, a
  paste travels as `GuiReply::KittyPasteEvent`. Fixed in the round-B review commit: the view
  effect matches every `GuiReply` kind without a wildcard and returns the view for the paste
  event.
- **215.C7 — Test gaps (both reviews).** The Clear Scrollback test reset the offset itself; no test
  covered a query answered while scrolled back; the consumer-thread test did not prove that
  pointer bytes keep the view. Fixed in the round-A review commit (rewritten test, a
  `ClearScrollback` consumer-thread test, DA1/DSR test, a snapshot awaited after the pointer bytes).
- **215.C8 — A request with nothing to scroll into (spec review).** `scroll_event` named the live top
  row when the clamped offset was 0, which output arriving first turned into a scrolled view. It
  now sends `LiveBottom`. Fixed in the round-A review commit.
- **215.C9 — Stale comments and doc claims (both reviews).** `app_impl.rs` still said output resets
  the offset; `scroll_offset_for_top_row` did not mention a log gap from output; R215.5 claimed
  Clear Scrollback reaches 0 through `scroll_offset_for_top_row` (its handler sets 0 directly; the
  epoch now also covers it). Fixed in the round-A review commit and this plan text.
- **215.C10 — Folds while the view is pinned at the oldest row (adversarial review, nit).** Once
  eviction pins the view, the window's text slides but the GUI does not recompute the fold
  `extra_rows` (it resends them only on fold and scroll actions). The effective count clamps to 0
  at the top, so nothing draws wrong, but a fold sliding into view can leave blank rows at the
  bottom until the next scroll. Home: `FUTURE_PLANS.md` B.62 (orchestrator, 2026-12-22).
- **215.C11 — Final review findings (whole-branch reviewer).** A requested offset that clamped to 0
  (no scrollback) noted the live top row, so output pinned a view that was at the bottom (public
  `set_requested_scroll_offset`; the GUI already sent `LiveBottom`); `HistoryEpoch` had no
  buffer-level tests; fuzzing never applied a queued `ScrollTarget` (fuzz decision for 215.3 and
  215.C3: `terminal_state` now holds the request built from a snapshot and applies it after more
  input, resizes and screen switches, asserting the offset stays within the maximum and a request
  from a replaced history lands on the bottom; 60 s run and `fuzz-replay` clean); the accessor
  lived in `cursor.rs`; two doc comments were inaccurate; no test pinned that a view held at the
  oldest row clears a selection as the text slides. Fixed in the round-C review commit.

---

## Task 216 — Website: Hide a Nightly Older Than the Release (v0.13.4; complete 2026-12-22)

**Goal.** The website never pairs a release with a nightly built before it. Added on 2026-12-22
(maintainer). Lane F, after Tasks 208–210; not prioritised.

**Evidence.** The v0.13.3 release notified the website at 23:08 UTC on 2026-12-21. The image
built from that sync paired stable v0.13.3 with `nightly-20261221` (version `0.13.3-beta.1`),
which was built before the release:

- the changelog page's "Unreleased" section, rendered from the nightly's `changelog.json`
  `unreleased` list (`src/data/changelog.ts` in the website), listed every entry v0.13.3 had
  just shipped;
- the nightly download section (`ChannelDownloads.astro`) linked a build older than the release.

The data from both channels is correct; the website's pairing of them is wrong. It stays wrong
until the next nightly sync, and it happens on every release.

**Proposed approach.** In the website's data loader, treat the nightly channel as absent when
its manifest `version` is not newer than the stable manifest's under semver precedence
(`0.13.3-beta.1` < `0.13.3`; `0.13.4-beta.1` > `0.13.3`). The site already renders correctly
with no nightly data (it ran that way before the first nightly), so the "Unreleased" section,
the nightly download link and the `/nightly/` pages disappear together. They return with the
first nightly after the post-release beta bump (`freminal-release`).

**Scope.** The website repository (`fredsystems/freminal-website`) only: no freminal change and
no `site-data` schema change.

**Open questions (decide at activation).**

- Whether `/nightly/` URLs redirect to their stable pages while the nightly is hidden, rather
  than returning 404.
- Whether the changelog shows a line such as "No changes since v0.13.3" instead of omitting
  the section.

**Verification.** Tests in the website for a nightly older than, equal to and newer than stable,
and for no stable data. A build with stable v0.13.3 and `nightly-20261221` shows no "Unreleased"
section and no nightly link; with `nightly-20261222` both are present.

**Done (2026-12-22).** Implemented in the website repository, fredsystems/freminal-website PR #10
(merge `a824a598`); no freminal change.

---

## Task 217 — Nightly Fuzz Keeps Crash Details (stub, v0.13.4)

**Goal.** Every crash the nightly fuzz run finds arrives with its panic message and backtrace.
Added on 2026-12-22 (maintainer). Lane F, first.

**Evidence (issue #690).** The nightly of 2026-12-22 fuzzed `main` at `60bc2fd2`. The
`terminal_state` target reported two crashes: the run's crash counter went 0, 1, 2, and the
log shows two `ERROR: libFuzzer: deadly signal` lines. The cause is lost:

- **No backtrace.** `xtask fuzz` in keep-going mode passes `-fork=N -ignore_crashes=1`
  (`xtask/src/fuzz/args.rs`). In fork mode each worker's output, panic and backtrace included,
  goes to the worker's own temporary directory, which the workflow
  (`.github/workflows/fuzz-nightly.yml`) never collects. The parent log has only the bare
  signal line. Reproduced locally: a known crash run with the nightly's flags writes the input
  but no backtrace to the parent's output.
- **The crashes were real and deterministic.** Both inputs crash `main` at `a7fccad7` and
  `v0.13.3` on a `debug_assert!` in `cells_vec_mut`, fixed as 213.C8.

**Ruling (maintainer, 2026-12-22).** The earlier triage's clean replays were wrong, and a saved
backtrace would have identified the crash at once. The process-global-counters theory is
withdrawn, and with it the "make inputs independent" step; the task keeps the per-worker crash
logs and the replay of new findings.

**Proposed approach.**

1. **Collect worker output.** Give each fork worker's output a collected location, or run the
   workers so their output reaches the job log. Upload it with the findings artifact.
2. **Replay new findings immediately.** After the run, replay each new finding in stop mode
   (no fork) and put the panic and backtrace in the findings issue. When a replay does not
   crash, say so in the issue.

**Open questions (decide at activation).**

- Whether the replay step runs in the nightly job, or as a job triggered by its findings.

**Verification.** A deliberately crashing test target, run with the nightly's flags in CI or
locally, produces an issue body containing the panic message and a backtrace. A finding whose
replay does not crash is reported as not reproducing.

Decomposed at activation.

---

## Task 218 — Shell Tests Isolated From the Host's /etc (v0.13.4; activated 2026-12-22)

**Goal.** Every test that starts a real bash, zsh or fish gets the same result whatever the
build host's system startup files (`/etc/bashrc`, `/etc/profile`, `/etc/zshenv`,
`/etc/fish/...`) do. Test infrastructure only: no product change, no changelog fragment (the
PR carries `no-changelog`). Approved by the maintainer on 2026-12-22; Lane F, after 217.

**Evidence.** fredsystems/nixos PR #3426 bumps the freminal flake input to `a7fccad7`. Its
Darwin CI builds the freminal package with `doCheck` on two self-hosted nix-darwin Macs, and
on both, in both attempts, `marker_tests::bash_underscore_command_gets_c_and_its_exit_status`
fails: `bash: _build: command not found`, `D;127` instead of `D;3`. It passes in freminal's own
CI, `Nix package macos-latest` included.

**Root cause (confirmed).**

1. nixpkgs builds bash with `SYS_BASHRC="/etc/bashrc"`. An interactive bash started with
   `--rcfile` reads `/etc/bashrc` first (strace of nixpkgs bash 5.3: `/etc/bashrc`, then the
   rcfile). The file is the compile-time `SYS_BASHRC` build option, which the upstream manual
   does not document (`/etc/bash.bashrc` on Debian); bash skips it under `--norc`, in POSIX
   mode, and when invoked as `sh`.
2. Nix builds on macOS have no filesystem sandbox by default, so the host's `/etc` is visible.
3. nix-darwin's `/etc/bashrc` sources its set-environment, which assigns `PATH`, dropping the
   `<tmp>/bin` that `run_interactive_bash` prepended through the environment.
4. GitHub's macOS image has Apple's `/etc/bashrc`, which leaves `PATH` alone; Linux builds are
   sandboxed and have no host `/etc`.
5. The other marker tests run builtins (`false`), which need no `PATH`.

**Reproduced on Linux (activation, 2026-12-22).** NixOS's `/etc/bashrc` and `/etc/zshenv`
source set-environment only when `__NIXOS_SET_ENVIRONMENT_DONE` (and `__ETC_PROFILE_DONE`) are
unset; a desktop session sets them, a build does not. Running
`env -u __NIXOS_SET_ENVIRONMENT_DONE -u __ETC_PROFILE_DONE -u __ETC_BASHRC_SOURCED -u
__ETC_ZSHENV_SOURCED cargo nextest run -p freminal shell_integration` on `39a4d1f0` fails the
same bash test with the same output, **and six zsh `sudo_wrapper_tests`** (the fake `sudo` on
`PATH` is lost): `zsh_scan_is_independent_of_ksh_arrays`, `commands_get_preserve_env`,
`edit_invocations_are_left_unchanged`, `feature_list_is_matched_by_whole_item`,
`feature_absent_leaves_sudo_alone`, `no_terminfo_means_no_wrapper`. They pass on the nix-darwin
builders only because the package build has no zsh (skipped); a nix-darwin developer running
`cargo xtask test` would hit them. zsh reads `/etc/zshenv` even under `-f` (zsh manual,
"Startup/Shutdown Files": "Commands are first read from /etc/zshenv; this cannot be
overridden"; `NO_RCS` and `NO_GLOBAL_RCS` act only on the files after it).

### Audit (2026-12-22; final against `68871e8e`)

| Test (helper)                                    | Startup files it reads                        | Depends on                      | Fix                              |
| ------------------------------------------------ | --------------------------------------------- | ------------------------------- | -------------------------------- |
| `marker_tests` bash, `run_interactive_bash`      | system bashrc (`SYS_BASHRC`), then `--rcfile` | `PATH` (`_build`), prompt state | rcfile sets `PATH`, resets state |
| `marker_tests` bash, `run_shell`, `bash_has_ps0` | `$BASH_ENV` only (`--norc -c`), removed       | builtins only                   | none                             |
| `marker_tests` zsh, `run_shell`                  | global zshenv (`-f -c`)                       | builtins and functions only     | none; comment says why           |
| `marker_tests` fish, `run_shell`                 | none (`--no-config`)                          | builtins only                   | none                             |
| `sudo_wrapper_tests` bash, `run_sudo_with_host`  | `$BASH_ENV` only, now removed                 | `PATH` (fake `sudo`)            | env isolation, `PATH` in `-c`    |
| `sudo_wrapper_tests` zsh, `run_sudo_with_host`   | global zshenv (`-f -c`)                       | `PATH` (fake `sudo`)            | `PATH` set first in `-c`         |
| `sudo_wrapper_tests` fish, `run_sudo_with_host`  | none (`--no-config`)                          | `PATH` (fake `sudo`)            | `PATH` set first (uniformity)    |
| `pty.rs` `run_terminal` tests (`shell: None`)    | none: they run `/bin/sh -c`, non-interactive  | inherited `PATH` for coreutils  | none                             |
| `pane_teardown.rs` `/bin/sh -c` panes            | none                                          | —                               | none                             |
| `pane_teardown.rs` `bash --norc --noprofile -i`  | none                                          | the test's own typed prompt     | none                             |

zsh options a global zshenv sets (for example `KSH_ARRAYS`, `NO_UNSET`) persist under `-f`. The
integration's functions run under `emulate -L zsh`, and no zsh test today depends on an option
its top-level `setopt PROMPT_SUBST` line could meet; a test that does must reset it in its `-c`
command, as the sudo helper does for `PATH`.

**Maintainer ruling.**

- **R218.1 — freminal's injected bash reads no system startup file (product).** freminal
  starts bash as `bash --posix` with `ENV=freminal-init.bash` (`pty.rs`, around line 857). In
  POSIX mode an interactive bash reads only `$ENV` (bash manual, "Bash Startup Files": "No other
  startup files are read"). The script then sources `~/.bash_profile` / `~/.bash_login` /
  `~/.profile` (login) or `~/.bashrc`, but never `/etc/profile` or `/etc/bashrc` /
  `/etc/bash.bashrc`. strace on activation: `bash --posix -i` and `bash --posix -l -i` with
  `ENV` set open only the `ENV` file; `bash --rcfile f -i` opens `/etc/bashrc`, `/etc/profile`,
  `/etc/bashrc`, then `f`. So under freminal, bash users lose whatever their system's
  interactive init does (on NixOS and nix-darwin: `programs.bash.*` init, completion, the
  set-environment fallback; on Fedora: `/etc/profile.d` for non-login shells) unless their own
  dot files source it. zsh (`ZDOTDIR`) and fish (`XDG_DATA_DIRS`) injection keep the system
  files. Not recorded in `DESIGN_DECISIONS.md`. *Why it blocks this task:* if the script is
  changed to source the system files itself, the marker tests that source the script would read
  the host's `/etc/bashrc` inside the integration, after the rcfile's own setup, and 218.1's
  design (set `PATH` in the rcfile before sourcing) would no longer isolate them. *Options:*
  (a) keep the behaviour, record it as a decision, and Task 218 proceeds as decomposed below;
  (b) a product task (Lane E, after 181) makes the script mimic bash's system-file order, and
  Task 218's helpers gain a way to point that step at a fake system file; (c) (b) first, then
  218. **Ruled (maintainer, 2026-12-22): (b).** Task 218 proceeds as decomposed, and 218.3's
  hook is designed so a later task can point the integration's own system-file step at the
  same fake file. The product change is Task 219 (Lane E, after 181).

### Subtasks (Task 218)

Each subtask: action class IMPLEMENTATION; scope limited to the files named; no product code
(`shell-integration/`, non-test Rust); verification `cargo xtask test`, `cargo clippy
--workspace --all-targets --all-features -- -D warnings`, `cargo machete`; stop after
verification, no commit (the task lead commits).

- **218.1 — `run_interactive_bash` sets `PATH` itself.** *Scope:*
  `freminal/src/shell_integration/marker_tests.rs`. *Change:* the rcfile assigns `PATH` (the
  fixture `bin` first, then the test process's `PATH`, quoted) before sourcing the integration,
  so nothing `/etc/bashrc` did can remove it. `_build` is still found through `PATH`, never by
  absolute path; no assertion changes. *Deliverable:* the diff and the 218.3 check passing.
- **218.2 — Audit and fix the other real-shell tests.** *Scope:* `marker_tests.rs`,
  `sudo_wrapper_tests.rs`, and test modules in `freminal-terminal-emulator/src/io/pty.rs` and
  `pane_teardown.rs` (test code only). *Change:* finish the table above (the `pty.rs`
  `shell: None` tests; fish `--no-config` confirmed against fish's documentation). zsh: the
  `-c` command assigns `PATH` first, since `/etc/zshenv` cannot be skipped (cite the zsh
  manual). fish: keep `--no-config` and cite fish's documentation. Bash `--norc` helpers need
  nothing. Any other variable a startup file sets that a test depends on is reset the same
  way. No assertion changes. *Deliverable:* the completed table in this section and the diff.
- **218.3 — Regression check that runs in `cargo xtask test`.** *Scope:* the two test modules
  above. *Mechanism (R218.1):* the helpers take a host-startup snippet, written to a file under
  the test's temporary directory (one fake system file per shell) and sourced where the host's
  file runs; the path is exposed so Task 219 can hand the same file to the integration's
  system-file step. It runs: the first lines of the bash rcfile (where `/etc/bashrc` has just finished)
  and the start of the zsh and fish `-c` command (after `/etc/zshenv`). A test per helper runs
  a prologue that does what nix-darwin's set-environment does (`PATH` reset to a directory
  without the fixtures) and asserts the normal result. It fails on `39a4d1f0` (`_build` and the
  fake `sudo` not found) and passes after 218.1–218.2; it needs no namespace, root or extra
  tool, so it runs in the Nix build and on every CI platform. A real-`/etc` check was
  considered: `unshare` and `bwrap` are not in the dev shells (`flake-dev-shell-discipline`),
  unprivileged user namespaces are restricted on Ubuntu 24.04 runners, and Darwin has none; the
  NixOS guard reproduction above is host-specific. *Deliverable:* the tests and their recorded
  failure on the pre-fix code.
- **218.4 — Record.** *Scope:* this section and Task 145's. A Done note here; in Task 145's
  section, a line that its test-hermeticity follow-up is Task 218.

### Done (Task 218)

- **218.1–218.3** in `87e94b7a`, review fixes in `68871e8e`. The interactive bash rcfile merges
  stderr, runs the fake host file, sets `PATH`, then clears `PROMPT_COMMAND`, `PS0`, the DEBUG,
  ERR and RETURN traps, `nounset`, `errexit`, `functrace`, `errtrace`, `posix`, `extdebug` and
  aliases. The sudo helper sets `PATH` first in every shell's `-c` command and, like the marker
  helpers, strips `BASH_ENV`, `ENV`, `POSIXLY_CORRECT`, `SHELLOPTS` and exported `BASH_FUNC_*`
  functions. The shared helpers live in `freminal/src/shell_integration/test_shells.rs`;
  `HostStartup::path` gives Task 219 the fake system file's path. `run_shell` has no host hook:
  its tests run only builtins (see the table).
- **Regression checks** (`bash_underscore_command_is_found_after_the_host_file_resets_path`,
  `bash_host_prompt_state_does_not_leak_into_the_session`,
  `wrapper_finds_sudo_after_the_host_file_resets_path`). Each fix reverted on its own makes one
  fail: `PATH` gives `_build: command not found` / `D;127`; the sudo `PATH` line gives "command
  not found: sudo" on bash, zsh and fish; each of `PROMPT_COMMAND`, `PS0`, the DEBUG and ERR
  traps, `nounset`, `errexit` and the aliases shows its leak; `functrace` shows stray `C`
  markers when both its reset and `shopt -u extdebug` (which also clears it) are removed.
- **Verification.** The NixOS real-`/etc` reproduction passes (40/40), also with a hostile
  `BASH_ENV` and an exported `BASH_FUNC_printf%%`; `cargo xtask test` 17884/17884; clippy,
  `cargo machete`, fmt, `cargo xtask check-macos` and `nix build .#freminal` pass.

### Cleanup entries (Task 218)

- **218.C1 — A user `set -o functrace` (or `extdebug`) before the hooks breaks bash markers
  (product).** *Surface:* the adversarial review of 218.3. With `functrace` on when the
  integration installs its DEBUG trap, the trap fires inside functions and `PROMPT_COMMAND`
  entries and emits stray `C` markers (observed: `C`, `A`, `B`, `D;3`, `C`, …). A user's
  `~/.bashrc` (sourced by the script before the hooks) is enough. *Impact:* broken command
  blocks for bash users with `set -T` or `extdebug`. *Approach:* the trap handler ignores
  calls from inside functions (`FUNCNAME` depth), or the script records and clears `functrace`
  around its own hooks; decide at activation. *Verification:* a marker test with `set -T` and
  one with `shopt -s extdebug` before the hooks; the markers match a bare bash's.
  *Scheduled:* Task 219 (Lane E, the same script's startup), as a subtask added at activation.

### Review findings (Task 218)

- **Spec review (`87e94b7a`).** R1 (system bashrc is a build option, not in the manual), R2
  (`bash -c` reads `BASH_ENV`), R3 (fish variant hypothetical), R4 (broader reset, visible reset
  errors), R5 (distro claim), R6 ("global zshenv") fixed in `68871e8e` and this section; R7 (zsh
  option leakage) recorded under the table above.
- **Adversarial review (`87e94b7a`).** R1 (sudo helper env isolation) and R5 (`BASH_FUNC_*`)
  fixed in `68871e8e`; R2 (shell options) fixed there, its `functrace` part recorded as 218.C1;
  R3 (`run_shell` host hook could not fail) resolved by removing it; R4 (records) this section;
  R6 (`var_os`) and R7 (empty `PATH` component comment) fixed in `68871e8e`.
- **Final branch review (`0f58d2c4`).** No blocking or should-fix findings; every earlier
  disposition re-verified by removing each reset in turn. Nits R1 (POSIX mode in the rcfile
  comment), R2 (218.C1 verification clause) and R3 (Lane F order wording) fixed in the
  following commit.
- **PR #694 review (CodeRabbit 5019473402).** `HostStartup::install` substituted the host-etc
  directory unquoted, so a space in the temporary path turned the `PATH` reset into a
  one-command assignment (bash, zsh) or two list items (fish). Fixed in the PR #694 fix round:
  the directory and the `source` line are quoted per shell (fish's single quotes also escape
  `\\` and `\'`), with a test using a directory holding a space, a quote and two backslashes;
  it fails unquoted on all three shells and with bash-style quoting on fish.

**Verification (task).** As above, plus `cargo xtask check-macos` and `nix build .#freminal`
(the sandboxed test suite); the NixOS guard reproduction passes; a spec review (bash, zsh and
fish startup-file semantics) and an adversarial review, findings fixed or scheduled as
`218.C<n>`.

---

## Task 219 — Bash Integration Reads the System Startup Files (stub, v0.13.4)

**Goal.** With shell integration on, bash reads the system interactive and login startup files
that the same bash would read without freminal.

**Evidence (Task 218 activation, R218.1).** freminal starts bash as `bash --posix` with
`ENV=freminal-init.bash`. In POSIX mode an interactive bash reads only `$ENV` (bash manual,
"Bash Startup Files"), and the script sources only the user's dot files. strace of nixpkgs bash
5.3: `bash --posix -i` and `bash --posix -l -i` with `ENV` set open only the `ENV` file;
`bash --rcfile f -i` opens `/etc/bashrc`, `/etc/profile` (from NixOS's `/etc/bashrc`), then `f`.
zsh and fish injection keep the system files.

**Rule.** Determine the files from the bash manual and the distributions' bash builds, under
the clean-room rule (`freminal-shell-integration`): kitty's and Ghostty's GPL bash scripts are
not read.

**Open questions (decide at activation).**

- Which files the user's bash itself reads. `SYS_BASHRC` is a compile-time setting and
  distributions differ: `/etc/bash.bashrc` on Debian, `/etc/bashrc` on Fedora and NixOS, and
  Fedora's skeleton `~/.bashrc` sources `/etc/bashrc` itself, so it could run twice.
- Login versus non-login: `/etc/profile` for a login shell, the system bashrc for an
  interactive non-login one.
- Avoiding double sourcing, both with dot files that source the system file and with system
  files that guard themselves.

**Also at activation.** Cleanup entry 218.C1 (a user's `functrace` or `extdebug` breaks the
bash markers) is added as a subtask: it lives in the same script's startup.

**Depends on.** Task 218's host-startup hook (218.3): the marker tests point the
integration's system-file step at the fake file, so they stay hermetic. Shell-script edits
follow `freminal-shell-integration` (all three shells considered, version marker bumped); a
user-visible change, so a changelog fragment.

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
