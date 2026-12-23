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
| C    | Parser and render  | 196 → 144 → 225 → 200             | 200 waits for Lane A's 194                         |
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
  Task 225 draws the transparent background colours Task 144 leaves out (R144.1), on 144's
  colour model.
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
| 144 | Color Control (OSC 21) & Colour Stack     | v0.13.4   | L     | In progress | 128, 129, 130, 132                 |
| 145 | Kitty Shell-Integration Compatibility     | v0.13.4   | M     | Complete    | 129; R145.1, R145.2 ruled          |
| 180 | Tab Groups and Tab Bar Revamp             | v0.13.4   | L     | Stub        | 97                                 |
| 181 | Shell Prompt After Reset Terminal         | v0.13.4   | S     | Stub        | 170                                |
| 105 | Kitty Drag & Drop (OSC 72)                | v0.13.4   | XL    | Planned     | 102, 133; windowing DnD capability |
| 189 | Kitty Keyboard: Lock-State Bits           | v0.13.4   | S     | Stub        | 137; winit lock state              |
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | Complete    | 197                                |
| 200 | SGR Decoration Completion                 | v0.13.4   | L     | In progress | 104, 140                           |
| 201 | Program-Status Attention                  | v0.13.4   | M     | Stub        | 76, 186                            |
| 202 | Kitty File Transmission Consent           | v0.13.4   | M     | Stub        | 133, 146, 148, 187                 |
| 203 | Triple-Click Line Selection on Wide Words | v0.13.4   | S     | Stub        | 104                                |
| 207 | Wide-Glyph Integrity Across Buffer Ops    | v0.13.4   | L     | Complete    | 104, 195                           |
| 190 | Kitty 1.0 Input Protocols                 | v0.13.4   | L     | Tentative   | kitty 1.0; 128–130, 141            |
| 191 | Kitty 1.0 Text and Rendering              | v0.13.4   | XL    | Tentative   | kitty 1.0; 104                     |
| 192 | Kitty 1.0 Small Additions                 | v0.13.4   | M     | Tentative   | kitty 1.0; 105, 135                |
| 193 | Cluster and Block-Text Reclamation        | v0.13.4   | L     | Stub        | 104                                |
| 194 | Pending-Wrap Cursor State                 | v0.13.4   | M     | Stub        | 104                                |
| 196 | OSC Parser Bulk Terminator Scan           | v0.13.4   | M     | In progress | 102                                |
| 208 | Nix Binary Cache (Cachix)                 | v0.13.4   | S     | Stub        | None                               |
| 209 | Website Config Reference (freminal side)  | v0.13.4   | M     | Stub        | 19                                 |
| 210 | FREC Compression                          | v0.13.4   | M     | Stub        | 59                                 |
| 211 | Click to Move the Cursor at a Prompt      | v0.13.4   | M     | Stub        | 145                                |
| 212 | macOS Option-as-Alt Check (137.C17)       | v0.13.4   | S     | Stub        | 137, 152; maintainer macOS run     |
| 213 | DECLRMM Full-Width Region Scroll          | v0.13.4   | M     | In progress | 117, 177; Lane A after 207         |
| 214 | OS Dark-Mode Preference as an Enum        | v0.13.4   | S     | Stub        | 52, 183                            |
| 215 | Keep a Scrolled-Back View Through Output  | v0.13.4   | M     | Stub        | 159, 177; R215.1 ruled             |
| 216 | Website: Hide a Stale Nightly             | v0.13.4   | S     | Complete    | 19; Lane F, after 208–210          |
| 217 | Nightly Fuzz Keeps Crash Details          | v0.13.4   | S     | Stub        | 165, 195; Lane F, first            |
| 218 | Shell Tests Isolated From the Host's /etc | v0.13.4   | S     | Complete    | 145; Lane F, after 217             |
| 219 | Bash Reads the System Startup Files       | v0.13.4   | M     | Stub        | 218; Lane E, after 181             |
| 225 | Transparent Background Colours            | v0.13.4   | M     | In progress | 144; Lane C, after 144             |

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

## Task 144 — Color Control (OSC 21) & Colour Stack (v0.13.4; activated 2026-12-22)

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

### Task 144 — activation findings (2026-12-22, against `97e2b0dd`)

Branch `task-144/osc21-colour-control`, cut from Task 196's branch (not yet merged). Spec re-read:
kitty's color-stack page (OSC 21, OSC 30001/30101) and xterm's ctlseqs (`CSI # P/Q/R`). kitty
master and xterm were read for observable behaviour only (clean room).

**What exists.**

- **OSC.** OSC 4/104 and 10–19/110–119 parse in `ansi_components/osc_colors.rs` (byte split on
  `;`, not `key_value::tokenize`) into `AnsiOscType::{PaletteColors, ResetPaletteColors,
  DynamicColors, ResetDynamicColor}`, applied in `terminal_handler/osc_colors.rs`. Replies are
  16-bit `rgb:RRRR/GGGG/BBBB` through `write_osc_response`, always ST-terminated. OSC 21, 30001
  and 30101 fall to `OscTarget::Unknown` (`warn_unknown_osc`) under the default 1 MiB cap.
- **CSI `#`.** `CsiIntermediate::Hash` is classified (`csi_key.rs:54`) but `dispatch_csi` has no
  `(None, Hash)` arm, so `CSI # P/Q/R` are logged and dropped. (The 2026-10 audit's "`CSI # P`
  deletes characters" is fixed.)
- **Colour state.** `ColorState` (`terminal_handler/color_state.rs`) is per terminal, not
  `ScreenScoped`; `DynamicColorOverrides` has five `Option<rgb>` slots (fg, bg, cursor,
  selection bg/fg). `ResolvedColors` carries palette, fg, bg and the two selection colours; the
  cursor travels separately (`cursor_color_override`) on the cursor-only damage path. RIS and
  DECSTR reset the palette; only RIS resets the dynamic overrides (`reset.rs`).
- **cursor_text.** `ThemePalette::cursor_text` is read only by the indexed-image palette (index
  253, `image_palette.rs`). The primary block cursor draws its cell's text in the cell's own
  foreground. Only the kitty extra cursors recolour text (`ExtraCursorTextOverrides`, which
  already has a `CellBackground` mode).
- **Selection** is always a fixed background quad plus a fixed foreground; there is no
  reverse-video selection.
- **Visual bell** (`paint_bell_flash`, `gui/terminal/widget.rs:993`) is a white overlay at a
  fixed alpha ramp; no colour input, and no bell state in the snapshot (it travels as
  `WindowManipulation::Bell`).
- **Opacity.** Below full window opacity, `build_background_instances` skips cells whose
  effective background is the pane base colour (`vertex.rs:838`); every other background is an
  opaque instance `(col, row, r, g, b, a)`. The theme panel fill lies under the whole pane, and
  the terminal draws inside egui's paint callback with egui's blend state; the GL facade's call
  surface (`gl_facade/surface.rs`) has no blend-function call.
- **Capabilities.** No terminfo or XTGETTCAP capability describes OSC 21 or the colour stack;
  DA1 does not change.
- **Docs.** Gap entries exist: `docs/vt/sequences/osc/osc-21.toml`, `osc-30001.toml`,
  `osc-30101.toml`, `csi/csi-xtpushcolors.toml`, `csi-xtpopcolors.toml`,
  `csi-xtreportcolors.toml` (their `internal_notes` line numbers are stale).
- **Fuzzing.** `ansi_parser`, `string_caps` and `terminal_state` (full pipeline with a reply
  check) reach the new surface once it is parsed.

**Spec versus kitty, settled at activation (no ruling needed).**

- **`transparent_background_color1..7`.** The spec table says 1..7, and kitty master now
  accepts exactly 1..7 (the 2026-12-18 note saw 1..8 in kitty 0.51.1). Both agree: 1..7.
- **Reply colour format.** OSC 21 replies are 8-bit `rgb:rr/gg/bb`, as in the spec's example
  and kitty. (OSC 4/10–19 replies stay 16-bit.)
- **Palette key set to "dynamic" (`N=`).** The spec says it is not allowed; freminal ignores it.
  kitty resets 0–15 and stores a null colour for 16–255 (differs from kitty).
- **`@alpha` on a key other than `transparent_background_colorN`** is parsed and discarded, as
  kitty does; the shared `parse_color_spec` keeps rejecting `@` for OSC 4/10–19.
- **kitty-only queryable keys** (`url_color`, `scrollbar_*`, the tab-bar colours) are not in the
  spec; freminal answers `unknown=` for them (differs from kitty).
- **Replies.** One OSC 21 reply per sequence, only when it carries at least one query or unknown
  field, fields in request order, ST-terminated, S8C1T-aware. Empty fields are skipped. Unknown
  keys are reported as unpadded base64 of the raw key bytes.
- **Stack.** Per pane, shared by the primary and alternate screens. OSC 30001/30101 are push/pop
  with index 0 on the same stack as `CSI # P/Q`. Indexed push/pop store or restore slot `n`
  (1–10) without moving the stack pointer (ctlseqs' text and kitty; xterm's code also sets the
  pointer, which ctlseqs does not describe). Pop on an empty stack, an index over 10 or an
  unfilled slot does nothing. `CSI # R` replies `CSI idx ; count # Q` (this stub; kitty), where
  `count` is the depth and `idx` is `count − 1`, or 0 when empty. (xterm's code sends
  `CSI ? used ; last # Q`, which its own ctlseqs text does not describe; differs from xterm.)
- **What the stack saves.** The overrides, not the effective colours: the palette overrides and
  every dynamic setting, including `cursor_text`, `visual_bell` and the transparent colours. An
  entry restored as "default" follows the theme current at pop time.
- **Reset.** RIS clears the stack and every new setting. DECSTR keeps them, consistent with
  Task 131's classification of the dynamic overrides and with xterm. kitty's soft reset clears
  them (differs from kitty). See R144.4 for the RIS caveat.
- **Caps.** OSC 21 gets its own `OscLimit` of 16 KiB (a full 256-entry palette set in long
  `oklch()` form is about 7 KiB), and at most `MAX_COLOR_CONTROL_FIELDS` = 512 fields per
  sequence; the rest is dropped with a `debug!` count. The stack depth is
  `COLOR_STACK_DEPTH` = 10 (ctlseqs and kitty).
- **Logging.** OSC 30001/30101 have no body and join the trace allowlist
  (`is_structural_osc_number`); OSC 21 stays redacted, since an unknown key is arbitrary text.

### Questions for the orchestrator (Task 144)

- **Q144.1 — rendering `transparent_background_color1..7`.** Drawing a colour at its own
  opacity, including below the window opacity (its common use is a fully see-through colour),
  needs that cell's instance to replace, not blend over, the theme panel fill under it. That
  needs a blend-function call the frozen GL facade lacks (the R18 note), plus pixel-harness tests.
  - *(a)* All in 144: extend the facade's surface with a blend-function call, draw listed colours
    with a replace blend, and fix R18's base fill the same way.
  - *(b)* Split the rendering into a new Task 225 (v0.13.4, Lane C, right after 144; it absorbs
    R18 and Task 136's D4 follow-up). Until 225 lands, `transparent_background_colorN` answers
    `unknown=`, which is truthful because nothing draws it, and the stack does not save them.
  - *(c)* Draw them with the normal blend: a colour can never be more transparent than the
    window, so it differs from kitty.
  - **Recommendation: (b).** It keeps 144 to protocol and colour semantics, and gives the GL
    surface change and its pixel tests their own reviewed task. Neither half has to claim
    something it cannot draw.
- **Q144.2 — the default text colour under the primary cursor.** Today the block cursor's cell
  keeps its own foreground; `ThemePalette::cursor_text` drives only indexed images.
  - *(a)* The default stays today's look. With no override set, `cursor_text=?` answers empty
    (the text keeps its own colour, which is not one fixed colour). A set colour, or `cursor_text=`
    (dynamic: the cell's background), recolours the cursor cell's text. Index 253 follows the
    override, else the theme.
  - *(b)* Make the theme's `cursor_text` the default for every user, which changes the look of
    every block cursor.
  - **Recommendation: (a).** No default rendering change, and the query is truthful. Cost: while
    a `cursor_text` override is active, a cursor move or blink takes the full rebuild path
    instead of the cursor-only path, because the glyph colour changes. That costs nothing by
    default.
- **Q144.3 — the "dynamic" (empty) value.** The spec's table is advisory: "terminal emulators
  may not support dynamic colors for these".
  - *(a)* Support it everywhere the table defines it:
    - `selection_background=` / `selection_foreground=`: the selected cell's own foreground or
      background (reverse video);
    - `cursor=`: the cursor cell's foreground;
    - `cursor_text=`: the cursor cell's background;
    - `visual_bell=`: today's automatic flash, which is also `visual_bell`'s default.

    A dynamic slot answers empty to OSC 21 `?`. To OSC 12/17/19 `?` it answers with the colour
    it shows on the cursor cell (for 12), or with the theme colour (for 17/19): xterm's format
    has no empty form. kitty answers black here.
  - *(b)* Support `cursor=`, `cursor_text=` and `visual_bell=` only (they map onto existing
    render paths). `selection_*=` is ignored, and its query keeps reporting the fixed colour.
  - *(c)* Ignore every dynamic value.
  - **Recommendation: (a).** Each dynamic form is a per-cell colour choice at one site in the
    vertex builder, and the extra cursors already implement `CellBackground`. The OSC 17/19
    reply is the one open wrinkle: the alternative is no reply, which breaks a query/DA1 probe.
- **Q144.4 — two stack edge cases xterm and kitty disagree on.** ctlseqs is silent on both.
  - **Pushing onto a full stack (10).** *(a)* drop the oldest entry and push (kitty); *(b)* ignore
    the push (xterm).
  - **Several parameters (`CSI 1;3 # P`).** *(a)* apply each in order (xterm; ctlseqs writes
    `Pm`); *(b)* use only the first (kitty).
  - **Recommendation: drop the oldest, and apply each parameter.** The stack is shared with
    kitty's OSC 30001, and a full-screen program that pushes on start must keep its latest
    state. Each-parameter is a superset of first-only.

### Rulings (Task 144, orchestrator, 2026-12-22)

Order of authority: the kitty spec governs OSC 21 and kitty's keys; xterm (ctlseqs, then
xterm's code) governs XTPUSHCOLORS, XTPOPCOLORS and XTREPORTCOLORS. Where the owning spec is
silent, kitty breaks ties for kitty's sequences and xterm's code for xterm's.

- **R144.1: Q144.1 (b).** The opacity rendering moves to Task 225 (below), which runs in Lane C
  straight after 144. Until it lands, `transparent_background_color1..7` answer `unknown=` and
  the stack does not save them.
- **R144.2: Q144.2 (a).** Today's look stays the default.
- **R144.3: Q144.3 (a).** Every dynamic case in the spec's table is supported.
  - OSC 12 on a dynamic cursor answers the colour shown on the cursor cell.
  - OSC 17/19 on a dynamic selection colour answers the theme colour.
  - Both answers are truthful, and xterm's reply format has no empty form. kitty answers black
    in both cases (differs from kitty).
- **R144.4: Q144.4 — each parameter applies in order,** because ctlseqs writes `Pm`.
- **A push onto a full stack is ignored.** xterm's `xtermPushColors` (`misc.c`) stores only
  while `actual < MAX_SAVED_SGR` (10), so the push does nothing. kitty drops the oldest entry
  (differs from kitty).
- **DECSTR keeps the stack.** xterm's `ReallyReset` (`charproc.c`) never touches
  `saved_colors`, with `full` either false or true.
- **RIS clears the stack.** Strictly, xterm keeps it on RIS too. freminal clears it, because RIS
  already resets every colour override here, and a stack that survives would restore
  pre-reset state. kitty clears it as well. This differs from xterm; it is reported to the
  orchestrator in Task 144's final report.

- **R144.5 (orchestrator, 2026-12-22): keep the stale OSC 52 regression unchanged.** See
  144.C5.
- **R144.6 (orchestrator, 2026-12-22): XTREPORTCOLORS matches xterm exactly.** It is an xterm
  CSI form, so xterm's code governs; kitty's code breaks ties only for kitty sequences. This
  supersedes the activation decision `CSI idx ; count # Q` with `idx = count − 1`. No kitty spec
  page documents a reply for this sequence: the colour-stack page names XTREPORTCOLORS only in
  passing.
  - `charproc.c:176`: `#define DEFAULT -1`.
  - `charproc.c:6145-6155` (`CASE_XTERM_PUSH_COLORS`): with no parameter,
    `xtermPushColors(xw, DEFAULT)`; otherwise `xtermPushColors(xw, GetParam(count))` for each
    parameter in order. `charproc.c:6157-6167` does the same for `CASE_XTERM_POP_COLORS`.
  - `charproc.c:6169-6172` (`CASE_XTERM_REPORT_COLORS`): calls `xtermReportColors(xw)`.
  - `ptyx.h` `SavedColors`: `used` ("currently saved or restored") and `last` ("maximum number
    of saved palettes"); `MAX_SAVED_SGR` is 10.
  - `misc.c:8386-8412` (`xtermPushColors`): a push with `value < 0` stores at `used`, then
    `used++` and `if (last < used) last = used`. `last` is raised only by a parameterless push.
  - `misc.c:8449-8462` (`xtermReportColors`): replies `CSI ? used ; last # Q`. The `?` prefix
    is `a_pintro = '?'`, and the final is `#Q`, the same form as XTPOPCOLORS (ctlseqs).
  - **freminal:** `CSI ? depth ; high-water # Q`.
    - `depth` is the stack pointer, xterm's `used`: the 1-based slot of the top entry.
    - The high-water mark is the deepest the pointer has reached through parameterless pushes,
      cleared with the stack.
    - The reply is the same as xterm's for any sequence of parameterless pushes and pops.
  - **Indexed forms (orchestrator, 2026-12-22): ctlseqs governs.** ctlseqs says explicitly that
    a parameter stores or restores a slot "without pushing" / "without popping", so the
    documented behaviour wins over the code, and the pointer does not move.
    - xterm's code differs. `misc.c:8406` (`s->used = value`) moves the pointer on an indexed
      push, and `misc.c:8437` (`s->used = actual`) on any pop.
    - This is recorded as a known divergence from xterm, both here and in the
      `csi-xtpushcolors` / `csi-xtpopcolors` / `csi-xtreportcolors` entries.
    - An explicit `CSI 0 # P` is a parameterless push in freminal (ctlseqs: "since the default 0
      will push"). xterm (`xterm-charproc.c:6145-6152`, `xterm-misc.c:8401-8406`) passes the
      literal 0 through and sets the pointer to 0, so `CSI 0 # P` then `CSI # R` replies
      `?1;1#Q` here and `?0;0#Q` in xterm.
    - **Tests:** an indexed push, then a parameterless pop, restores the entry under the existing
      top. The report after an indexed operation shows the same depth.
  - **Changelog:** none; the reply is new in this task.
- **R144.7 (orchestrator, 2026-12-22): image palette index 253 follows the graphics spec.** At
  the default `cursor_text`, index 253 is the resolved default background, as for dynamic. This
  amends R144.2 for index 253 only. The `cursor_text=?` reply (empty, "taken from the cell") and
  the image's 253 colour now agree.

### Execution model (Task 144)

Strictly sequential, one implementer at a time, in `/home/fred/GitHub/freminal-144` on
`task-144/osc21-colour-control`. Each subtask is committed with the suite green before the next
starts. The breakdown below follows the rulings above.

**Benchmark base.** An archive of `97e2b0dd` under the worktree's `target/` (never committed),
with a callgrind driver over `ascii`, `sgr`, `osc_hyperlinks`, `osc_prompts`, a new
`osc21_mixed` and `csi_hash` mode, `build_snapshot`, and the foreground and background vertex
builders. Over +2% Ir on a non-target mode is explained in the Done note; over +5% is a stop.
Timed runs only with CPU PSI `some avg10` below 2.

### Subtasks (Task 144)

#### 144.1 — Colour-setting types (freminal-common)

**Done (2026-12-22, `36e58477`).** As specified, plus `DynamicContent` (the four non-palette
fields, shared by `ResolvedColors::resolve` and `ColorState`'s invalidation so a set stays O(1)).

- **Scope:** `freminal-common/src/colors/dynamic.rs`, `colors/resolved.rs`, `colors/mod.rs`,
  a new `colors/cell_relative.rs`; mechanical compile fixes at existing call sites in
  `freminal-terminal-emulator` and `freminal` (no behaviour change).
- **What:**
  - `pub enum ColorSetting { Default, Fixed((u8, u8, u8)), Dynamic }`.
  - `DynamicColorSlot` gains `CursorText` and `VisualBell`, and `osc_code()` becomes
    `Option<u16>` (`None` for the two new slots).
  - `DynamicColorOverrides` stores `[ColorSetting; 7]`: `get`, `set`, `reset`, `reset_all`, and
    `fixed(slot) -> Option<rgb>`.
  - `pub enum CellRelativeColor { Fixed((u8, u8, u8)), CellForeground, CellBackground }`.
  - `ResolvedColors::selection_background` and `selection_foreground` become
    `CellRelativeColor`. A `Dynamic` selection background resolves to `CellForeground`, and a
    `Dynamic` selection foreground to `CellBackground`.
  - The renderer keeps drawing only `Fixed` until 144.7, so nothing changes visibly.
- **Tests:** every slot's three states round-trip; `resolve` for each selection setting.

#### 144.2 — OSC 21 and OSC 30001/30101 parsing

**Done (2026-12-22).**

- Deviation: alpha uses `parse_color_spec_ignoring_alpha` rather than
  `parse_color_spec_with_alpha`. Only Task 225's keys use the alpha, so 225 adds the parser.
- Review fixes: the skip logging is shared (`ansi_components/osc_skipped.rs`), and OSC 21 is
  in the per-byte differential cap tests.

- **Scope:** `freminal-common/src/buffer_states/osc.rs`, a new
  `freminal-common/src/buffer_states/osc_color_control.rs`,
  `freminal-terminal-emulator/src/ansi_components/osc.rs`, a new
  `ansi_components/osc_color_control.rs`, `ansi_components/tracer.rs` (allowlist 30001/30101),
  and `freminal-common/src/colors/spec.rs` (an alpha-suffix helper).
- **What:**
  - Targets and the cap: `OscTarget::ColorControl` (21), `OscTarget::PushColors` (30001),
    `OscTarget::PopColors` (30101), and `OscLimit::ColorControl` at 16 KiB.
  - The parsed form: `AnsiOscType::ColorControl(Vec<ColorControlItem>)`, `PushColors` and
    `PopColors`.
  - The item types:
    - `ColorControlItem { key: ColorControlKey, op: ColorControlOp }`;
    - `ColorControlKey { Slot(DynamicColorSlot), Palette(u8), Unknown(Box<[u8]>) }`;
    - `ColorControlOp { Query, Set((u8, u8, u8)), Dynamic, Reset }`.
  - Field rules:
    - `MAX_COLOR_CONTROL_FIELDS` = 512;
    - an empty key is skipped;
    - a palette key's index is a decimal of at most 3 digits, 0–255;
    - `transparent_background_colorN` is `Unknown` (per Q144.1(b));
    - an unparsable colour drops only that field.
  - `parse_color_spec_with_alpha(&str) -> Result<((u8, u8, u8), Option<f32>), ColorSpecError>`
    splits at the first `@` (no colour name contains `@`) and parses the alpha with the `rgbi` float grammar.
- **Tests:**
  - each key and op;
  - the field cap at 512 and at 513;
  - the 16 KiB cap and one byte over;
  - `?` / empty / bare forms;
  - alpha stripped;
  - palette `N=` ignored;
  - a mixed sequence in order.

#### 144.3 — `CSI # P` / `# Q` / `# R` routing

**Done (2026-12-22).**

- Parameters are capped at 16 per sequence.
- `tests/csi_dispatch_matrix.rs` is updated: `# P/Q/R` are now routed.

- **Scope:** `ansi_components/csi_dispatch.rs`, a new `ansi_components/csi_commands/xtcolors.rs`,
  the `TerminalOutput` enum's file.
- **What:**
  - A `(None, Hash)` arm and a `hash` group function.
  - `P` emits `TerminalOutput::PushColors(ColorStackIndex)` once per parameter, in order; a
    missing parameter or 0 is `Top`, and 1–10 is `Slot(n)`.
  - `Q` works the same way with `PopColors`. `R` emits `ReportColorStack`.
  - A parameter above 10 is dropped. Any other final byte with `#` stays unhandled.
- **Tests:** each final byte; several parameters; 0, 10 and 11; the `?` and `>` prefixes stay
  unhandled; plain `CSI P` is still DCH.

#### 144.4 — OSC 21 in the handler

**Done (2026-12-22).**

- `foreground=` and `background=` (empty value) are ignored: the spec's table marks dynamic
  "Not applicable" for both.
- DECSCNM, which only `TerminalState` holds, is handed to the handler before each OSC output.
  It is stored in `ColorState`, because the exhaustive reset table already treats that struct as
  one unit.
- The dynamic cursor's OSC 12 reply comes from one helper, `cursor_cell_foreground`. It reads
  the head cell of a wide glyph, composes SGR 7 with DECSCNM, and treats an unwritten position
  as the default colours.

- **Scope:** `terminal_handler/color_state.rs`, `terminal_handler/osc_colors.rs`, a new
  `terminal_handler/color_control.rs`, `terminal_handler/osc.rs`.
- **What:**
  - `ColorState::set_setting(slot, ColorSetting)` with effective-change invalidation.
    `ResolvedColors` is invalidated only for fg, bg and selection; cursor, cursor_text and
    visual_bell travel on their own path.
  - OSC 21 applies items in order and builds one reply (`21;k=v;…`, 8-bit `rgb:rr/gg/bb`, empty
    for `Default` or `Dynamic` where the slot has no single colour, and `unknown=` with
    `base64::encode_unpadded`) through `write_osc_response`.
  - OSC 10–19 `?` on a `Dynamic` slot answers per Q144.3.
- **Tests:**
  - exact 7-bit and 8-bit bytes;
  - ordering before a following DA1 in one `handle_incoming_data`;
  - `foreground=white;foreground=?` answers white;
  - an unknown key containing ESC, BEL, C1 and DEL is reported as base64 only;
  - OSC 10 and OSC 21 share state.

#### 144.5 — The colour stack

**Done (2026-12-22).**

- A pop moves only the pointer and keeps the entry, as xterm does, so a later indexed restore
  of that slot still finds it.
- An ignored push builds no entry.
- The colour reset moved into a `reset_colors` helper in `reset.rs`.

- **Scope:** a new `terminal_handler/color_stack.rs`, `terminal_handler/color_state.rs`,
  `terminal_handler/mod.rs`, `terminal_handler/reset.rs`.
- **What:**
  - `ColorStack` with `COLOR_STACK_DEPTH` = 10, holding entries of
    `ColorStackEntry { palette: ColorPalette, dynamic: DynamicColorOverrides }`.
  - Push and pop follow the decisions above. A push onto a full stack is ignored (R144.4).
  - A pop restores through `ColorState` with effective-change invalidation, so the resolved
    `Arc` changes only when a colour does.
  - `CSI # R` replies through `write_csi_response`.
  - The exhaustive reset table gets a `color_stack` field: cleared on `Hard`, kept on `Soft`.
- **Tests:**
  - push, change, pop restores;
  - pop on an empty stack does nothing;
  - an 11th push is ignored and the first 10 are kept;
  - an indexed store and restore leaves the pointer alone;
  - an unfilled slot does nothing;
  - the report in 7-bit and 8-bit;
  - OSC 30001/30101 interoperate with `CSI # P/Q`;
  - RIS clears and DECSTR keeps;
  - a pop that changes nothing keeps the same `Arc`.

#### 144.6 — Snapshot transport for the cursor colours and the bell colour

**Done (2026-12-22).**

- A `cursor_text` change joins the extra cursors' text-override rebuild, bounded to the
  cursor's old and new rows (`cursor_text_damage_rows`).
- Mechanical edits outside the listed files: `cursor_blink.rs`, `headless.rs`,
  `decorations.rs`, `render_loop_bench.rs`.
- `ColorState::dynamic` is now test-only.

- **Scope:** `freminal-terminal-emulator/src/snapshot.rs`, `interface.rs`,
  `terminal_handler/mod.rs`, and the GUI's change tracking (`gui/terminal/widget.rs`,
  `gui/frame_dirty.rs`).
- **What:**
  - `cursor_color_override: Option<rgb>` is replaced by `cursor_colors: CursorColors { cursor:
    ColorSetting, text: ColorSetting }`, and the snapshot gains `visual_bell: ColorSetting`.
  - All three stay off `ResolvedColors`. A change to one is classified per
    `freminal-damage-model`: the cursor colour stays cursor-only damage, and the text colour is
    cursor-cell content damage.
- **Tests:** snapshot fields follow OSC 12/21 and pop; the cursor-only path is kept when only
  the cursor colour changes.

#### 144.7 — Rendering the cursor, cursor-text and selection colours

**Done (2026-12-22).**

- **Damage classification (`freminal-damage-model`), BOUNDABLE-NOW.** The trigger is a change
  in the main cursor's text recolour as drawn: `None`, or (cell, resolved colour), compared
  with the last drawn frame. It is set only while a solid block cursor is visible.
  - It is bounded to the rows of the old and new recoloured cells, and is never `Full`.
  - When neither row is on screen (scrolled back or folded), `empty_bounded_fallback` gives
    `Unchanged`, because no pixel changed (144.C2).
  - Per pane, an unfocused (hollow), hidden or blink-off cursor recolours nothing and keeps the
    cursor-only path, so an inactive pane never fans out. A test covers it.
  - Its rows go through `build_bounded_damage` into `PaneFrameDamage::Region` and the shared
    `PresentRegion`, so one region serves clip, clear and present.
  - No mouse-cursor (`cursor_icon`) writer was added.
- **Dynamic cursor colour:** computed from the snapshot on every frame, the cursor-only path
  included, using the same cell rule as the OSC 12 reply.
- **Selection:** a fixed colour keeps one quad per row; a cell-relative colour splits per run.
- **Byte-identical default:** a test shows that a `Default` cursor-text setting leaves every
  instance buffer identical to a build without it.
- **Files outside the listed scope:** `vertex/block_glyphs.rs` (selection text colour) and the
  visibility of `frame_dirty/extra_cursors.rs` `RowCellColors`.

- **Scope:** `freminal/src/gui/renderer/vertex.rs`, `gui/colors.rs`,
  `gui/renderer/image_palette.rs`, `gui/terminal/widget.rs` (cursor params), `gui/frame_dirty.rs`.
- **What:**
  - `cursor` set to `Dynamic` draws the cursor in its cell's effective foreground.
  - A `Fixed` or `Dynamic` cursor text recolours the primary cursor cell's glyphs in the
    foreground pass, through the existing text-override seam, while the cursor is drawn. The
    cursor-only path is bypassed only while a text override is active.
  - Selection `CellRelativeColor` is applied per cell.
  - Index 252 and 253 follow the overrides.
- **Tests:** vertex-level tests for each form, including SGR 7 and DECSCNM cells, and the
  cursor-only path untouched by default.

#### 144.8 — Visual bell colour

**Done (2026-12-22).** `bell_overlay_color` gives a premultiplied tint at the existing alpha
ramp. Bell damage is unchanged.

- **Scope:** `gui/terminal/widget.rs` (`paint_bell_flash`), and its tests.
- **What:** A `Fixed` bell colour tints the flash overlay at the existing alpha ramp. `Default`
  and `Dynamic` keep today's flash.
- **Tests:** overlay colour for each setting.

#### 144.9 — Fuzz coverage

**Done (2026-12-22).**

- **Seeds:** four in `ansi_parser`, eight in `terminal_state`, and four `string_caps` cap-edge
  seeds through a new OSC 21 kind, appended at index 13 so the other kinds keep their index.
- **Dictionary:** 16 `ansi.dict` tokens.
- **Oracles (`terminal_state`, both paths):**
  - every OSC 21 reply matches the reply grammar (`fuzz/src/color_control.rs`, with unit
    tests);
  - the stack depth stays at or below 10, read through the `test-utils` accessor
    `color_stack_depth` (replaced in 144.12 by reply oracles, A3).
- **Reach:** a unit test runs the `terminal_state` seeds headless and requires OSC 21 replies
  and stack pushes.
- **Runs:**
  - `terminal_state`, 300 s: 39,085 execs, clean. An earlier run hit a false positive in the new
    oracle (a CPR starting `21;`); the oracle was fixed and has a unit test.
  - `ansi_parser`, 300 s: 112,441 execs, cov 7300, clean.
  - `string_caps`, 120 s: clean.
- **Nightly minutes:** unchanged. The existing targets reach the new surface, and the per-target
  minutes do not depend on it.

- **Scope:** `fuzz/seeds/{ansi_parser,terminal_state,string_caps}/`,
  `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/dictionaries/` if present.
- **What:**
  - Seeds for OSC 21, 30001/30101 and `CSI # P/Q/R`.
  - Two oracles in `terminal_state`: every OSC 21 reply is printable ASCII between its
    introducer and ST, and the stack never holds more than 10 entries. The second goes through
    a `test-utils` accessor.
  - Dictionary tokens for the keys.
- **Verification:** `fuzz-replay`, plus 300 s each of `terminal_state` and `ansi_parser`.

#### 144.10 — Docs

**Done (2026-12-22).**

- The six entries are updated: OSC 21 is `partial` (the transparent colours wait for Task 225),
  and the other five are `done`.
- Also updated: OSC 12/17/19, RIS and DECSTR.
- `KITTY_PROTOCOL_REFERENCE.md` has a new colour-control section and an updated roadmap row.
  `docs/kitty-protocols.md` is updated, and the changelog fragment is
  `kitty-color-control.toml`.
- Every published claim was checked against the code. Seven mismatches were fixed in review,
  including the dynamic bell, the cursor-text conditions and the parameter rules.

- **Scope:** `docs/vt/sequences/osc/osc-21.toml`, `osc-30001.toml`, `osc-30101.toml`,
  `docs/vt/sequences/csi/csi-xtpushcolors.toml`, `csi-xtpopcolors.toml`,
  `csi-xtreportcolors.toml`, the regenerated `Documents/ESCAPE_SEQUENCE_*.md`,
  `Documents/KITTY_PROTOCOL_REFERENCE.md` (a colour-control section with the differences above),
  and `changelog.d/`.
- **What:** Flip the six entries to done, cite the spec anchors, and record every
  "differs from kitty/xterm" decision above. No terminfo or XTGETTCAP change: no capability
  describes these.

#### 144.11 — Benchmarks

**Done (2026-12-22).** Compared against `97e2b0dd`.

Emulator, callgrind (Ir in `run_workload`):

| Mode | Base | New | Change |
| ---------------- | ----------- | ----------- | ------ |
| `ascii` | 284,666,901 | 285,466,906 | +0.28% |
| `sgr` | 243,085,050 | 245,585,055 | +1.03% |
| `osc_hyperlinks` | 52,621,851 | 52,911,856 | +0.55% |
| `osc_prompts` | 107,815,766 | 108,625,771 | +0.75% |
| `osc_colors` | 53,429,602 | 54,599,607 | +2.19% |
| `snapshot` | 9,888,808 | 9,901,208 | +0.13% |
| `osc21_mixed` | 18,232,910 | 31,397,363 | target |
| `csi_hash` | 35,008,844 | 42,221,885 | target |

- **`osc_colors` (+2.19%):** about 78 Ir per OSC sequence. `set_setting` and `reset_dynamic`
  resolve the four content colours before and after a change, so a write that changes nothing
  keeps the cached `Arc`. The shared `Skipped::log` adds an out-of-line call, and the rest is
  inlining shuffle. It is under the 5% stop.
- **Target modes:** `osc21_mixed` and `csi_hash` were dropped or unrouted in the base, so their
  rise is the new work.

Renderer, callgrind over one criterion `--test` pass of the same bench binary (Ir in the named
function):

| Function | Base | New | Change |
| ---------------------------- | ----------- | ----------- | ------ |
| `build_background_instances` | 12,985,084 | 12,975,509 | -0.07% |
| `build_foreground_instances` | 189,564,567 | 189,747,647 | +0.10% |
| `evaluate_frame_dirty_state` | 2,369 | 2,380 | +0.46% |
| `decide_frame_damage` | 866 | 870 | +0.46% |

Timed criterion runs over `instanced_*` (interleaved base/new, CPU PSI avg10 below 2 for the
first pass) varied by -40% to +200% between passes on the same benchmark. They are too noisy to
gate on, so the instruction counts above are the evidence.

- **What:** Callgrind and timed before/after against the `97e2b0dd` base, per the execution
  model above. Record the numbers in the Done note.

#### 144.12 — Reviews

- **What:** A spec-conformance review and an adversarial review by reviewer sub-agents. Each
  finding is fixed or recorded as a `144.C<n>` entry with a home.

**Done (2026-12-22).** Neither review found anything blocking. Every finding is fixed in this
subtask.

- **Spec conformance:**
  - **S1:** XTREPORTCOLORS is now `CSI ? used ; last # Q` (R144.6). Indexed push and pop keep
    the stack pointer, as ctlseqs says.
  - **S2:** `#RGB` digits are the most significant bits (`#3a7` is `30/a0/70`). This also
    changes OSC 4 and OSC 10–19, and has its own changelog fragment. Re-pinned tests, all in
    `freminal-common/src/colors/spec.rs`:
    - `parse_color_spec_valid_formats_still_parse`: `#abc` aa/bb/cc → a0/b0/c0.
    - `parse_color_spec_hash_three_digits_nibble_doubled`, renamed
      `…_are_the_most_significant_bits`: `#3a7` 33/aa/77 → 30/a0/70.
    - `parse_color_spec_hex_digits_are_case_insensitive`: `#aBc` aa/bb/cc → a0/b0/c0.
    - `parse_color_spec_rgbi_clamps`: the `inf`/`-inf` cases moved to the rejection test (S6).
  - **S2, fuzz:** no committed fuzz regression or golden file decodes a 3-digit `#RGB`. Two
    seeds from this task contain one (`#fff`, `#abc`); they still parse and take the same path.
  - **S3:** image palette index 253 at the default `cursor_text` is the default background
    (R144.7), and agrees with the empty `cursor_text=?` reply.
  - **S4:** the colour name `debianred` is added.
  - **S5:** 1-, 3- and 4-digit `rgb:` channels are scaled with rounding.
  - **S6:** `rgbi:` accepts only the spec's number grammar, so `inf` and `nan` are rejected.
    Strict `@alpha` parsing is left to Task 225, which uses the alpha.
  - **S7:** a palette key is echoed as sent (`007=?` → `007=…`) via `PaletteKey`.
  - **S8:** the reference's XTREPORTCOLORS wording is corrected.
- **Adversarial:**
  - **A1:** OSC 30001/30101 are off the parser-trace allowlist, so a body after the number is
    never logged.
  - **A2:** tmux-passthrough tests cover the OSC 21 reply, the XTREPORTCOLORS reply and OSC 12
    under DECSCNM.
  - **A3:** the tautological stack-depth oracle is replaced by two reply oracles:
    - a report has `used <= last <= 10`;
    - an OSC 21 reply body is at most `MAX_OSC_COLOR_CONTROL_BYTES / 2 * 11`. The worst field
      is a 1-byte unknown key: 2 input bytes produce 11 reply bytes.
  - **A4:** while the cursor trail glides, no text is recoloured (`CursorGlide`). The decision
    is made inside `evaluate_frame_dirty_state`, after the glide advances.
  - **A5:** the ignored `foreground=`/`background=` items are logged once per sequence.
  - **A6:** the string_caps kind-index comment is corrected.
  - **A7:** the dead test parameter is removed.
  - **A8:** bench cases `build_bg_instances_dynamic_selection` and
    `build_fg_instances_cursor_text` are added.
  - **A9:** the cursor's text-sizing block is looked up only when `cursor_text` is set.
- **Task-lead review:** 144.C8.
- **Final branch review:** nothing blocking. Fixed in the closing `docs:` commit:
  - the OSC 30001 entry's stale trace note;
  - `DESIGN_DECISIONS.md` (name count, `rgb:`/`rgbi:` rules, opacity moved to Task 225);
  - the explicit `CSI 0 # P` divergence from xterm, recorded and pinned by a test;
  - five comment and plan-wording nits.

### Cleanup entries (Task 144)

- **144.C1 — the cursor cell after Task 194.**
  - **Found:** in 144.4. This branch is cut from `97e2b0dd`, which predates Task 194 (the
    pending-wrap cursor, now on `main`). `cursor_cell_foreground` and its pending-wrap test pin
    the old model: the cursor at `x == width`, with no cell under it.
  - **Impact:** after `main` is merged in, a dynamic cursor's OSC 12 reply, and the 144.7
    renderer's dynamic cursor and cursor-text colour, may read a different cell from the one
    the cursor is drawn on.
  - **Fix:** take the cell from the same cursor position the renderer draws at under Task 194.
  - **Verification:** the pending-wrap tests in `color_control.rs`, re-pinned against Task 194.
  - **Home:** this task's merge of `main` (by the orchestrator), before the PR. Flagged in the
    final report.
- **144.C2 — empty text-override damage forced the whole window `Full`.**
  - **Found:** in the damage review of 144.6. This predates the task for the extra cursors.
  - **Impact:** a bounded rebuild whose only sources were text-override rows that are not on
    screen fell back to pane `Full`. That forced every sibling pane to fully repaint.
  - **Fix:** `empty_bounded_fallback` returns `Unchanged` when search or text overrides are the
    only sources.
  - **Verification:** its 32-combination unit test.
  - **Status:** fixed in 144.7.
- **144.C3 — `string_caps` seeds drive the wrong kinds.**
  - **Found:** in 144.9. The OSC 66 kind was inserted at index 10 (Task 104), so the
    `osc5113_*` seeds (kind byte `0x0a`) drive OSC 66, and the `osc5522_*` seeds (`0x0b`) drive
    OSC 5113.
  - **Impact:** since then the committed seeds have not exercised the 5113 and 5522 cap edges
    their names describe; the fuzzer reaches them only by chance.
  - **Fix:** re-index the ten seeds (`0x0b` and `0x0c`) and re-check each lands on its intended
    side of the cap.
  - **Verification:** a parser-count check per seed, and `fuzz-replay`.
  - **Status:** fixed (`test: 144.C3`). The kind bytes are `0x0b` and `0x0c`, and the length
    bytes are corrected: they were 2 short, so `at_cap` and `just_over_cap` never crossed the
    cap. Each seed is measured on its intended side.
- **144.C4 — `string_caps` spread lengths are degenerate below a 32 KiB cap.**
  - **Found:** in 144.C3. `body_len` computes `cap / 0x8000 * field`, which is 0 for any cap
    under 0x8000 (CSI, the OSC title, 66, 5113, 21). A spread input therefore feeds only the
    opener.
  - **Fix:** multiply first (`cap * field / 0x8000`). This leaves every cap that is a multiple
    of 0x8000 unchanged.
  - **Status:** fixed (`test: 144.C4`).
    - Unchanged (cap a multiple of 0x8000): APC, CSI, DCS, OSC 1337, title, 5522.
    - Changed: OSC 52, 66, 5113 and 21.
  - **Affected seeds:**
    - `osc5113_spread`: 0 → 8192 (half the cap, as named).
    - `osc52_base64_within_cap`: 1,204,224 → 1,223,565 (still 0.875 of the cap).
    - New: `osc21_spread`.
  - **Committed regressions (orchestrator condition):** `fuzz/regressions/string_caps/` holds
    one, `osc52-invalid-utf8-expands-past-write-cap`. No other target uses `body_len`.
    - Its body goes from 979,566 to 995,298 bytes. No field value re-encodes the old length,
      because spread steps are about 42.7 bytes.
    - It still drives OSC 52 to the same length class: within the sequence cap, about 0.7 MiB
      decoded, under the 1 MiB decoded cap. It passes under both rules.
    - It could not be shown to reproduce its bug under either rule, because that bug's code path
      no longer exists (144.C5).
- **144.C5 — the OSC 52 UTF-8 regression guards nothing.**
  - **Found:** in 144.C4. `osc52-invalid-utf8-expands-past-write-cap` was saved for 182.C2 (the
    write cap re-applied after UTF-8 conversion). Task 146.3 (`0e361127`) made OSC 52 writes
    binary-safe (`Osc52Payload`), so no conversion happens and the input cannot fail. The one
    remaining cap, decoded bytes over `MAX_OSC52_WRITE_BYTES`, is never reached by it (about
    0.7 MiB decoded). This predates 144.C4.
  - **Impact:** the 1 MiB decoded-size cap has no committed `string_caps` input at its edge.
  - **Fix:** keep the regression (still a valid input), and add `string_caps` seeds at the
    decoded-cap edge: base64 decoding to exactly 1 MiB, and to 1 MiB + 1, inside the sequence
    cap.
  - **Verification:** each seed measured on its side of the cap; `fuzz-replay`.
  - **Ruling R144.5 (orchestrator):** keep the regression unchanged. `fuzz/regressions/` keeps
    no per-file notes, so this entry is the record that it is stale: the bug it was saved for
    (182.C2) became unreachable when 146.3 made OSC 52 writes binary-safe. The decoded-size
    cap is guarded by the seeds below and by the unit tests in `osc_clipboard.rs`.
  - **What each `osc52_*` seed reaches (measured):**
    - `osc52_at_cap`: dropped as invalid base64 (payload 1 mod 4).
    - `osc52_base64_within_cap`: accepted (917,668 decoded bytes).
    - `osc52_over_cap`: dropped by the parser at the sequence cap.
    - `osc52_decoded_just_over_write_cap` (new, field `0x800f`): dropped by the decoded-size
      cap (1,048,764 bytes, 188 over).
    - `osc52_decoded_just_under_write_cap` (new, field `0x7ffa`): accepted (1,048,572 bytes).
  - **Proof:** `fuzz/src/string_caps_osc52.rs` feeds each seed through the emulator under log
    capture and asserts the outcome. The over-cap seed must log the decoded-size-cap warning and
    must not log the base64 error.
  - **Single construction:** the target's input decoding moved to `fuzz/src/string_caps.rs`
    (`Spec::decode`), shared by the target and the test. A pinned table of all 39 committed
    seeds and regressions, recorded from the target before the move, shows the decoding is
    unchanged.
  - **Status:** fixed (`test: 144.C5`).
- **144.C6 — DECSTR's entry said the palette survives.**
  - **Found:** in 144.10. `csi-decstr.toml` said DECSTR leaves the palette alone, but
    `reset_colors` resets the OSC 4 palette on both kinds of reset. This predates the task.
  - **Fix:** the description now matches `reset.rs`: the palette is reset, and the OSC 10–19
    and OSC 21 overrides and the colour stack are kept.
  - **Verification:** `vt check`.
  - **Status:** fixed in 144.10.
- **144.C7 — BEL's entry described only a tab-bar flash.**
  - **Found:** in 144.10. `c0-bel.toml` did not describe the pane flash overlay, the `[bell]`
    modes or the attention request, and carried stale line numbers. This predates the task.
  - **Fix:** the entry is rewritten from the code, including the OSC 21 `visual_bell` tint.
  - **Verification:** `vt check`.
  - **Status:** fixed in 144.10.
- **144.C8 — An import used only under `frame-profiling`.**
  - **Found:** in the 144.12 review. 144.7 replaced the only default-build use of
    `colors::cursor_f` in `widget.rs`. The import stayed, so a default-feature, non-test build
    warned about an unused import. The all-features clippy and the tests hid it.
  - **Fix:** the `frame-profiling` call site uses the full path, and the stress test that used
    the glob import imports it itself.
  - **Verification:** `cargo build -p freminal` with default features and with
    `frame-profiling`: no warnings.
  - **Status:** fixed in 144.12.

## Task 225 — Transparent Background Colours at Their Own Opacity (v0.13.4; activated 2026-12-22)

**Goal.** Draw kitty's `transparent_background_color1..7` (OSC 21): a cell whose background
is one of the listed colours is drawn at that colour's own opacity. A negative opacity means
the window's `background_opacity`. That includes opacities below the window's own, the common
"make this colour see-through" use. Split out of Task 144 by R144.1 (2026-12-22); runs in Lane C
straight after 144.

**Seams.**

- **What 144 leaves.** The keys answer `unknown=` and the colour stack does not save them. This
  task adds them to `ColorControlKey`, to the stack entry and to the snapshot (a sparse list of
  at most 7 `(rgb, opacity)` pairs), flips the `unknown=` answer, and accepts `@alpha` on these
  keys: the `rgbi` float grammar, a missing or non-numeric opacity meaning −1, and the query
  reply `rgb:rr/gg/bb@a`. Whether a negative opacity is reported as −1 or as the window value is
  decided at activation; kitty clamps it to 0 in replies.
- **The draw.** `build_background_instances` (`vertex.rs`) emits a listed colour's instance with
  its own alpha. To be shown below the window opacity, it must replace what lies under it, not
  blend over it: the theme panel fill and the OSC 11 base fill lie under the whole pane.
  - That needs a blend-function call, which the frozen GL facade (`gl_facade/surface.rs`,
    `GL_CALL_SURFACE`) lacks. Adding one is a deliberate surface change, with the allowlist
    test.
  - It also needs egui's blend state restored after the pass.
  - Alternatives to weigh at activation: stencil, or a separate pass.
- **R18 (from Task 132's review).** At `background_opacity` below 1, the OSC 11 base fill
  blends over the theme panel fill, so a `(1 − opacity)` share of the theme background shows
  through. The same replace blend fixes it. Re-check it against Task 136's per-cell base fill
  first.
- **Task 136's D4 follow-up** (user ruling, 2026-12-06) lands here.
- **Tests.** Vertex-level tests for the instance alpha. Pixel-harness tests (`gl-pixel` shell)
  for the composited result at window opacity 1 and below, for a colour more and less
  transparent than the window, and for R18's base fill.
- **Gates.** `freminal-bench-table` (background instance build, full redraw), and
  `freminal-damage-model` for a change to the list (pane-bounded content damage).
- **Docs.** The `KITTY_PROTOCOL_REFERENCE.md` opacity bullets, `DESIGN_DECISIONS.md`
  ("Why instanced rendering", "OSC 11 draws a pane base fill"), and the OSC 21 `docs/vt`
  entry.

### Task 225 — activation findings (2026-12-22, against `7963b351`)

Branch `task-225/transparent-background-colours`, cut from Task 144's finished branch (not yet
merged). Sources: kitty's color-stack page (the OSC 21 key table and "Color value encoding") and
kitty.conf (`transparent_background_colors`, `background_opacity`). kitty master (`73261078`) was
read for observable behaviour only (clean room).

**What exists.**

- **Parser.** `parse_key` (`ansi_components/osc_color_control.rs`) knows the seven dynamic slots
  and palette keys; `transparent_background_colorN` falls to `ColorControlItem::Unknown`. `Set`
  values go through `parse_color_spec_ignoring_alpha`, which drops anything after the first `@`.
  The rgbi number grammar is the private `is_float_grammar` (`colors/spec.rs`).
- **State.** `ColorState` (palette, dynamic overrides, resolved `Arc`) and `ColorStack` entries
  `{ palette, dynamic }` are plain handler fields; RIS clears both, DECSTR keeps the overrides
  and the stack (`reset_colors`).
- **The PTY thread does not know `background_opacity`.** It lives in the GUI config and reaches
  the widget as `bg_opacity` (stored per pane in `RenderState`).
- **Draw.** Under a pane's paint callback lie the window clear (transparent below opacity 1) and
  egui's `CentralPanel` fill (theme background at the window opacity). Inside it,
  `draw_pane_layers` draws: base fill, background image, below-background images, cell
  backgrounds (instanced), below-text images, decorations, glyphs, above-text images. Every pass
  outputs premultiplied colour under egui_glow's blend state (`ONE, ONE_MINUS_SRC_ALPHA`);
  freminal never changes blend state.
- **The GL facade needs no new call.** `enable`/`disable` take a raw `u32`, so a replace draw is
  `disable(BLEND)` … `enable(BLEND)`, and egui_glow re-runs `prepare_painting` after every
  callback anyway.
- **Matching.** `is_pane_base_color` compares the `TerminalColor` enum, not RGB; a faint cell's
  background is drawn at half alpha (`internal_color_to_gl_core`).
- **Snapshot.** `resolved_colors` is compared by `Arc::ptr_eq` and a change repaints the pane as
  `PaneFrameDamage::Region(pane rect)`; `cursor_colors` is compared by value.

**kitty's behaviour, read from its code.**

- OSC 21 accepts indices 1–7 only; anything else is `unknown`.
- Set: `colour@alpha`; an alpha that is not a number (or absent) is −1; an unparsable colour
  does nothing; the stored opacity is clamped to [−1, 1]. Bare key: drop the override (the
  configured value returns). Empty value: nothing (the colour does not parse).
- Query: empty when unset, else `rgb:rr/gg/bb@x.xxxx` (4 decimals), a negative opacity replaced
  by `background_opacity` and clamped to [0, 1].
- The colour stack saves and restores the overrides; RIS clears them.
- Matching is on the cell's resolved background RGB after SGR 7 and screen reversal. The default
  background is entry 0 at the window opacity, and every matching entry's opacity multiplies in.
  A cell with SGR 7, a selected cell and a block-cursor cell are opaque.
- Without layers kitty draws every cell background with blending off (replace). With layers (a
  background image, below-text images, a window logo) it draws default-background cells, then the
  layer content, then the other cell backgrounds blended over it, so a listed cell blends over a
  background image.
- kitty asks for a translucent surface only when `background_opacity` < 1 (or dynamic opacity is
  on); kitty.conf says the option "must" be used with `background_opacity` < 1.

### Rulings (Task 225)

Authority: the kitty spec governs; kitty's code breaks ties for kitty features.

- **R225.1 (orchestrator, Q225.1 (b)).** Listed colours are translucent only while the window
  opacity is below 1, kitty's documented precondition. At 1 they are drawn opaque, exactly as
  today. A query still reports the stored value.
- **R225.2 (orchestrator, Q225.2 (a)).** A new `InputEvent` carries the window background opacity
  to every pane, at spawn, on Apply and hot reload, and on Settings preview, through the existing
  input channel (never a shared read), within the `InputEvent` size guard. A query of a colour
  whose opacity follows the window reports that opacity (kitty).
- **R225.3 (maintainer, 2026-12-22, Q225.3 (a)).** Add `[ui] transparent_background_colors`: a
  TOML string array in kitty's `color@opacity` syntax, at most 7 entries, a repeated colour
  replacing the earlier one in its slot (kitty overwrites in place; 225.6 first moved it to the
  end, corrected at review). A non-empty opacity that is not a number makes the entry invalid in
  the config, as kitty's config parser rejects it (OSC 21 still follows the window). It gets the full `freminal-config-options` checklist
  (`ConfigPartial` / `apply_partial`, Settings field, a `VisualPreview` field so Cancel reverts it,
  the home-manager module, `config_example.toml`, a round-trip test, a changelog entry). It
  reaches the PTY in the same event as the window opacity, as the configured layer a bare-key
  OSC 21 reset returns to. An invalid entry is reported like other config errors and skipped,
  never fatal. No `config_reference` row: Task 209's table is not on this base. 225.6 runs after
  225.3–225.5.
- **R225.4 (orchestrator).** With a background image (or a below-background image) in the pane,
  a listed cell blends over it, as kitty does. Without either, it replaces what lies beneath.
- **R225.5 — empty value unsets.** `transparent_background_colorN=` leaves the slot empty,
  hiding any configured colour, as the spec's table says ("Unset"). kitty ignores it (differs
  from kitty; accepted by the orchestrator).
- **R225.6 — a listed default background uses the listed opacity.** The spec: "rendered with the
  specified opacity in cells that have the specified background color". kitty multiplies it by
  the window opacity (differs from kitty; accepted by the orchestrator).
- **R225.7 — a missing or non-numeric alpha is −1 (follow the window).** The two kitty pages
  disagree: the colour-encoding section gives an absent alpha 1.0, kitty.conf says an absent
  opacity uses `background_opacity`. kitty's code uses −1, and breaks the tie (accepted by the
  orchestrator). An alpha is a number only if it matches the rgbi grammar once surrounding ASCII
  spaces are stripped (kitty's `parse_escape_code_float`; corrected at review, 225.10).
- **R225.8 — tie-breakers from kitty's code, no ruling needed.**
  - Index: ASCII digits whose value, leading zeros stripped, is 1–7 (`01`, `007` are slots 1
    and 7, as in kitty's `parse_small_int`; the activation text said "exactly one digit", corrected
    at review, 225.10); the key is echoed as sent.
  - Opacity clamped to [−1, 1]; any negative value follows the window.
  - Reply `rgb:rr/gg/bb@x.xxxx`, 4 decimals.
  - Matching on the resolved RGB of the effective background; a colour listed twice multiplies.
  - A cell with SGR 7 stays opaque. Selection and the block cursor already draw opaque quads over
    the cell.
  - The stack saves and restores the overrides; RIS clears them, DECSTR keeps them (as for the
    other OSC 21 overrides, R144 "Reset").
- **R225.9 — faint.** A faint listed cell keeps freminal's half-alpha rule: listed alpha × 0.5.
- **R225.10 — R18 is fixed with the same replace draw.** The base fill is drawn with blending
  off, so it shows its colour at exactly the pane's opacity, with no theme bleed.
  - **Where output changes.** A base fill is drawn only when the pane's effective default
    background differs from the theme's (an OSC 11 override, or DECSCNM); otherwise no GL call
    is made for it. So the common translucent window (opacity below 1, theme background, no
    list) is unchanged, with or without a background image, and so is every window at opacity
    1 (source alpha 1 zeroes the destination term). A translucent pane with OSC 11 or DECSCNM
    changes: it was `c·a + theme·a·(1−a)` with alpha `a·(2−a)`, and is now `c·a` with alpha
    `a`. That is a user-visible fix, with its own changelog line (225.8), a before/after pixel
    test, and a manual check.

### Execution model (Task 225)

Strictly sequential, one implementer at a time, in `/home/fred/GitHub/freminal-225`. Each subtask
is committed with the suite green before the next starts. 225.0 lands first so the orchestrator
has `main` and base figures for the new bench ID. Callgrind Ir against `main` is the
orchestrator's gate; `Cell` and `Row` do not change.

### Subtasks (Task 225)

#### 225.0 — Bench IDs before the change

**Done (2026-12-22).** Both IDs run on the base. The two identical `instanced_bg_indexed` cases
share one loop (clippy `too_many_lines`).

- **Scope:** `freminal/benches/render_loop_bench.rs`,
  `freminal-terminal-emulator/benches/buffer_benches.rs`. The `freminal-bench-table` rows for the
  new IDs are proposed as a cleanup entry (skills are not edited here).
- **What:**
  - `instanced_bg_indexed/build_bg_instances_transparent_colours/{80x24,200x50}`: the indexed
    corpus with no list yet (225.5 adds two listed colours present in the corpus).
  - `bench_parse_osc_heavy/transparent_colours`: OSC 21 sets and queries of the transparent keys
    interleaved with text, through the parser (the group is parser-only; on the base the keys
    parse as unknown).
- **Verification:** `cargo bench --no-run --all`.

#### 225.1 — Types and the alpha parser (freminal-common)

**Done (2026-12-22).** As specified. A NaN opacity follows the window, and a zero opacity is
stored as `+0.0` so a reply never prints `-0.0000`.

- **Scope:** a new `freminal-common/src/colors/transparent.rs`, `colors/mod.rs`, `colors/spec.rs`.
- **What:**
  - `TransparentColorIndex` (1–7), `TransparentOpacity { Window, Fixed(f32) }` (`Fixed` in
    0–1), `TransparentBackgroundColor { rgb, opacity }`.
  - `TransparentColorSetting { Default, Fixed(TransparentBackgroundColor), Unset }` and
    `TransparentColorOverrides` (`[_; 7]`: get, set, reset, reset_all, resolve over a configured
    list).
  - `TransparentBackgroundColors`, the resolved list (`[Option<_>; 7]`, `Copy`): `is_empty`, and
    `alpha_for(rgb, window_opacity) -> Option<f32>`, multiplying every match.
  - `parse_color_spec_with_alpha(&str) -> Result<((u8, u8, u8), TransparentOpacity), _>` per
    R225.7, using `is_float_grammar`; conversions through `conv2`.
- **Tests:** each grammar case (none, `@`, `@x`, `@1e999`, `@-0.5`, `@2`, `@.5`, spaces); resolve
  for each setting; `alpha_for` with no match, one, a duplicate, and the window opacity.

#### 225.2 — Parser

**Done (2026-12-22).** As specified. The handler still answers the keys `unknown=` until 225.3.
A fixed opacity is a `UnitOpacity` (0–1, never NaN), so `Eq` holds by construction for the
types the parser's `Eq` items carry.

- **Scope:** `freminal-common/src/buffer_states/osc_color_control.rs`,
  `ansi_components/osc_color_control.rs`.
- **What:** `ColorControlKey::TransparentBackground(TransparentColorIndex)` and
  `ColorControlOp::SetTransparent(TransparentBackgroundColor)`; `key=` is `Dynamic`, the bare key
  `Reset`, `?` `Query`. Suffixes other than one digit 1–7 stay `Unknown`.
- **Tests:** each op; `0`, `8`, `10`, `01` unknown; alpha forms; an unparsable colour drops only
  that field.

#### 225.3 — Handler, stack, reset, reply and the opacity event

**Done (2026-12-22).** As specified. Senders: the spawn seed (`PtyTabInitialState`), Settings
preview (which also carries Cancel's revert) and `apply_config_state` (Apply, Reload Config),
the last only when the value changed and including the window `update()` holds. The event is
not a repaint today; 225.4 revisits that when the list enters the snapshot.

- **Scope:** `terminal_handler/{color_state,color_control,color_stack,reset,mod}.rs`,
  `io/mod.rs` (`InputEvent`), the PTY consumer that applies it, and the GUI senders (spawn,
  Apply/hot reload, `apply_preview_background_opacity`). The event is
  `BackgroundTransparencyChange(Box<BackgroundTransparency>)`: the window opacity and the
  configured list (empty until 225.6), built by one GUI helper.
- **What:** overrides and an (empty) configured list on `ColorState`; OSC 21 set, unset, reset
  and query (R225.2, R225.8); the stack entry gains the overrides; RIS clears, DECSTR keeps; the
  window opacity event (R225.2).
- **Tests:** exact replies in 7-bit and 8-bit, before a following DA1; a `Window` opacity reports
  the opacity last delivered; push/pop; RIS and DECSTR; the GUI sends the event at spawn, on
  Apply and on preview.

#### 225.4 — Snapshot transport and change detection

**Done (2026-12-22).** As specified. A list change is pane content damage on the
resolved-colours path (`Region(pane rect)`) and vetoes the cursor-only and bounded paths; the
event is now a repaint so the GUI wakes for the published snapshot.

- **Scope:** `snapshot.rs`, `interface.rs`, `gui/terminal/frame_dirty.rs`, `widget.rs`.
- **What:** `TerminalSnapshot::transparent_background_colors` (the resolved list, by value). A
  change is pane content damage on the resolved-colours path, `Region(pane rect)`
  (BOUNDABLE-NOW at pane level; colours are baked per instance), never a window `Full`.
- **Tests:** the field follows OSC 21 and pop; a change repaints the pane and not its siblings.

#### 225.5 — Drawing

**Done (2026-12-22).** As specified. The gate (`ListedBackgrounds`) is decided once per
frame; off, the instance buffer is byte-identical and the GPU makes the same single draw. The
base fill is always a replace draw (R225.10; no GL call when there is no fill). Instances carry
the straight colour with the final alpha (the shader premultiplies). A `bg_opacity` change
already rebuilds the pane (`bg_opacity_changed`). The R18 before/after pixel tests draw both
results on the GPU. The listed scratch `Vec` allocates only when a listed cell exists.

- **Scope:** `gui/renderer/vertex.rs`, `gui/renderer/gpu.rs`, `gui/renderer/headless*.rs`,
  `gui/renderer/pixel_harness.rs`, `widget.rs`, the 225.0 bench.
- **What:**
  - With the window opacity below 1 and a non-empty list (else exactly today's path): a
    non-default run whose effective background RGB is listed, and which is not SGR 7, is emitted
    with its listed alpha (R225.9 for faint) into a second instance range after the opaque ones.
  - A listed default background sets the base fill's opacity (R225.6); the fill is drawn when its
    colour or its opacity differs from the panel's.
  - The base fill is drawn with blending off (R225.10). The listed range is drawn in the cell
    background pass: blending off when the pane has no background image and no below-background
    image this frame, blended otherwise (R225.4).
- **Tests:** vertex tests for each rule, a byte-identical default; pixel tests (`gl-pixel`) for a
  colour more and less transparent than the window, at window opacity 1, over a background image,
  faint, and R18's fill over a simulated panel fill.

#### 225.6 — Config option (R225.3)

**Done (2026-12-22).** As specified (raw `Vec<String>` like `osc99_filters`; dedupe last-wins,
then the first 7). Bad entries and extra colours are config-load warnings (startup buffer, reload
toast) and are skipped; the Settings field lists them inline. No NixOS-module mirror (it declares
no `[ui]` options). The Settings box splits on spaces like kitty.conf, so a spaced X11 name is
written without spaces (both forms are in the table; the help text says so).

kitty's `transparent_background_colors` as the configured layer, with the full
`freminal-config-options` and `freminal-pending-visual-preview` checklists. The GUI builds the
`BackgroundTransparency` it sends (225.3) from the option; an invalid entry is reported and
skipped (tested).

#### 225.7 — Fuzz coverage

**Done (2026-12-22).** 16 new seeds (`terminal_state` 6, `config_toml` 6, `ansi_parser` 2,
`string_caps` 2), dictionary tokens, and a strict reply oracle for the transparent keys
(break-checked in a scratch copy). `terminal_state` now delivers a `BackgroundTransparency`
derived from header bytes it already reads (seed and column bytes at start, column and row bytes
at the resize). No committed input decodes differently; committed inputs do now run under a
non-default transparency state, which changes no reply for them (none uses the transparent
keys); reported to the orchestrator.

Seeds for the transparent keys in `ansi_parser`, `terminal_state` (reply oracle extended to the
`@` form) and `string_caps`; dictionary tokens. Committed inputs keep their decoding.

#### 225.8 — Docs and changelog

**Done (2026-12-22).** Three fragments (two `added`, one `fixed` for R225.10), the unreleased
`kitty-color-control` fragment's "not supported yet" sentence removed, `osc-21.toml` to `done`
(COVERAGE/GAPS regenerated), `KITTY_PROTOCOL_REFERENCE.md`, `DESIGN_DECISIONS.md`,
`docs/kitty-protocols.md`. `fuzz/README.md`'s target table re-aligned (MD060 after 225.7's edit;
the hook disables MD060, `lint-markdown` does not).

`osc-21.toml` (to `done` but for 225.6 if held), `KITTY_PROTOCOL_REFERENCE.md`, `DESIGN_DECISIONS.md`
("Why instanced rendering", "OSC 11 draws a pane base fill"), `docs/kitty-protocols.md`, a
changelog fragment. The fragment carries a separate `fixed` line for R225.10: a translucent pane
whose background was changed by OSC 11 or reverse video no longer shows the theme background
through it.

#### 225.9 — Benchmarks

**Done (2026-12-22).** Timed criterion passes (PSI-gated, three interleaved base/branch passes
against the 225.0 commit) were unusable: the base binary alone varied 2x between back-to-back
passes, and `psi_after` reached 27. Callgrind, inclusive Ir per call of the instance build on
`instanced_bg_indexed/.../80x24`:

| Path                           | Base (225.0) | Branch before fix | Branch           |
|--------------------------------|--------------|-------------------|------------------|
| Default (`build_bg_instances`) | 127,634      | 135,571 (+6.2%)   | 127,675 (+0.03%) |
| Listed (two colours, 0.5)      | n/a          | 184,090           | 188,168          |

The +6.2% was `emit_bg_cells` losing its inlining once it had a second caller. The builder is now
generic over a private policy (`NoListed` / `Listed`); the default instantiation is the old loop,
and listed frames use their own emitter (pinned bit-identical to the opaque one by a test). The
orchestrator's Callgrind against `main` remains the gate.

Callgrind and timed runs for the IDs in 225.0 plus `instanced_bg`, `instanced_bg_partial_dirty`
and `bench_build_snapshot`, against the base.

#### 225.10 — Reviews

**Done (2026-12-22).** Spec-conformance review: 4 should-fix, 5 nits. Adversarial review: 4
should-fix, 8 nits. All fixed in one pass except one recorded entry (225.C2):

- kitty tie-breaks corrected: index leading zeros (R225.8), spaces around the alpha (R225.7),
  config duplicate overwrites in place (R225.3), config non-numeric opacity invalid.
- The Settings box no longer re-splits entries containing spaces.
- A list change in an opaque window no longer rebuilds the pane.
- `config_toml` fuzzes the resolver with an oracle.
- A pixel test draws the listed range from a non-zero offset.
- Doc, comment and test-name corrections.

Break-checked in a scratch copy: in-place dedupe, leading zeros, effective-list damage.

A spec-conformance review and an adversarial review; every finding fixed or a `225.C<n>`.

### Cleanup entries (Task 225)

- **225.C1 — `freminal-bench-table` lacks the new IDs.** Surface: the skill's catalog (agents may
  not edit skills). Impact: a later change to the listed-colour path would not be pointed at its
  bench. Fix: add rows naming `instanced_bg_indexed/build_bg_instances_transparent_colours`
  (`freminal/benches/render_loop_bench.rs`; the listed-colour instance path, gate on) and
  `bench_parse_osc_heavy/transparent_colours` (`freminal-terminal-emulator/benches/buffer_benches.rs`;
  OSC 21 transparent keys, parser only). Proposed text: "Transparent background colours (OSC 21
  `transparent_background_colorN`, `[ui] transparent_background_colors`): `render_loop_bench`
  `instanced_bg_indexed/build_bg_instances_transparent_colours/{80x24,200x50}`; parser:
  `buffer_benches` `bench_parse_osc_heavy/transparent_colours`." Verification: the skill names
  both IDs. Scheduled: the orchestrator applies it when merging Task 225 (skill edits are the
  maintainer's/orchestrator's).
- **225.C2 — the pixel harness draws opaque frames with blending off.** Found fixing the adversarial
  review's blend-precondition nit: production always enters the pane callback with blending on,
  the harness only for translucent frames. Impact: alpha-edged content is checked under a
  different blend state than production draws it with. 225.10 made the harness always set the
  blend function; enabling blending everywhere fails three existing tests whose expectations were
  derived with blending off, which is outside this task. Fix, verification and trigger: FUTURE_PLANS
  B.46. Scheduled: B.46.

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

## Task 200 — SGR Decoration Completion (v0.13.4; activated 2026-12-22)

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

### Task 200 — activation findings (2026-12-22, against `dc424be5`)

Branch `task-200/sgr-decorations`, cut from Task 225's branch (on Task 144), worktree
`freminal-200`.

**What the sources say.**

| Codes          | ECMA-48 8.3.117                         | Other documentation                                                       |
| -------------- | --------------------------------------- | ------------------------------------------------------------------------- |
| 51, 52, 54     | Framed, encircled, neither              | mintty uses 51/52 as an emoji-style selector, not a frame; no geometry    |
| 53, 55         | Overlined, not overlined                | WezTerm `OverlineOn`/`OverlineOff`; tmux `Smol` "enable the overline"     |
| 60–63          | Ideogram under/over lines or side lines | None found                                                                |
| 64, 65         | Stress marking; cancels 60–64           | None found                                                                |
| 73, 74, 75     | Not defined                             | mintty Tips; WezTerm `VerticalAlign{SuperScript,SubScript,BaseLine}`      |

- mintty: "Combined SGR 73;74 results in small characters at normal position" (independent
  flags). WezTerm documents one vertical-align state (last one wins).
- kitty's text-sizing page gives superscripts as `n=1:d=2` (top) and subscripts as
  `n=1:d=2:v=1` (bottom).
- No source documents drawing geometry for frame, circle, ideogram lines or stress marks.

**Storage (hard stop, measured in a scratch copy).** `FormatTag` is exactly 40 bytes with no
padding: `start`/`end` 16, `url` 8, `StateColors` 13, then three 1-byte fields (`font_weight`,
`font_decorations`, `blink`). The new attributes need at least 8 bits (overline 1, frame 2,
ideogram 3 or 5, vertical align 2) and `FontDecorationFlags` has 2 free.

| Layout                                                                     | `FormatTag` | `Cell` | `Row` |
| -------------------------------------------------------------------------- | ----------- | ------ | ----- |
| Today (`u8` flags)                                                         | 40          | 64     | 128   |
| `FontDecorationFlags(u16)`, everything else unchanged                      | 48          | 72     | 128   |
| `u16` flags with `BlinkState` folded in (no `blink` field)                 | 40          | 64     | 128   |
| 3-byte packed word: weight + decorations + blink (no separate fields)      | 40          | 64     | 128   |

`Row` holds `RowStorage`, not cells, so it never moves; `CompactRow` (88) is unaffected. The
compact-row byte encoding (`compact_row.rs`, `encode_font_decorations`) has its own layout
with bits 6–7 free and gains a byte whichever layout is chosen (in memory only).

**Code facts.** The SGR enum already parses every code (`freminal-common/src/sgr.rs`);
`apply_sgr` drops them in its no-op arm. `same_format` and the shaping-cache key compare the
whole flag word, so new bits split runs and invalidate shapes with no further work.
`build_sgr_response` (DECRQSS) iterates `FontDecorationFlags::iter()`; it does not report
blink (200.C1). Decoration quads are a pure function in `renderer/decorations.rs`, gated in
`vertex.rs` on underline or strikethrough. Fractional-scale drawing exists only for OSC 66
blocks (`vertex/block_glyphs.rs`, `shaping/block_runs.rs`); `GlyphStyle` is bold and italic
only. `bench_parse_sgr_heavy` sets only truecolour and the decorated instanced benches cover
SGR 4 and 9 only. `fuzz/dict/ansi.dict` has 53 and 55 but not 51, 52, 54, 60–65 or 73–75.

### Questions for the orchestrator (Task 200)

- **Q200.1 Storage.** (a) Accept `Cell` 72 / `FormatTag` 48. (b) `u16` flags absorbing
  `BlinkState`: 16 of 16 bits if ideogram attributes are one state, does not fit if they
  compose (Q200.4). (c) One 3-byte packed attribute word replacing `font_weight`,
  `font_decorations` and `blink`: 17–19 of 24 bits, 5–7 spare. Recommended: (c).
- **Q200.2 73 then 74.** (a) One vertical-align state, last wins (WezTerm). (b) Independent
  flags, both set draws small text at the normal position (mintty). Recommended: (a).
- **Q200.3 Superscript/subscript geometry.** (a) Half size, top- or bottom-aligned in the cell,
  as kitty's `n=1:d=2` and `n=1:d=2:v=1`. (b) About two-thirds size with a baseline shift.
  Recommended: (a). Decorations stay on cell metrics. Ignored inside OSC 66 block cells, where
  the block's own scale applies.
- **Q200.4 Ideogram composition.** (a) One state, last of 60–64 wins, 65 clears. (b) Three
  independent aspects: under (60/61), over (62/63), stress (64); 65 clears all. Recommended:
  (b).
- **Q200.5 Ideogram line geometry.** Horizontal writing only (no side lines). (a) Draw 60, 61,
  62 and 63 exactly as single underline, double underline, overline and double overline.
  (b) Distinct positions at the cell edges. Recommended: (a).
- **Q200.6 Overline geometry.** (a) A font-stroke-thick line at the top of the cell box;
  double overline mirrors double underline. (b) At the ascender line. Recommended: (a).
- **Q200.7 Framed.** (a) A rectangle around each contiguous framed span: left and right edges
  where the attribute starts and ends, decided from neighbouring cells, so it does not depend
  on run splits. (b) A box around every cell. Recommended: (a).
- **Q200.8 Encircled.** (a) An ellipse inscribed in each character's cell box (wide
  characters get a wide ellipse). (b) A stadium round each contiguous span. Recommended: (a).
- **Q200.9 Stress marking.** (a) A small dot centred above each character, inside the cell
  top. (b) A dot below. (c) Leave unimplemented (`not-planned`). Recommended: (a).
- **Q200.10 Colour.** SGR 58 colours SGR 4/21 only, as today. Overline, frame, circle,
  ideogram lines and stress marks use the effective foreground. Recommended.
- **Q200.11 Reporting.** DECRQSS reports 51/52/53/60–64/73/74, and `res/freminal.ti` declares
  tmux's `Smol=\E[53m` with a matching XTGETTCAP arm. Recommended.

### Rulings (Task 200, orchestrator, 2026-12-22)

- **R200.1 Storage: Q200.1 (c).** One 3-byte packed word replaces `FormatTag`'s
  `font_weight`, `font_decorations` and `blink`; `Cell` stays 64, `FormatTag` 40, `Row` 128,
  asserted by tests (the existing pattern). Accessors must be plain bit operations: callgrind
  on the compaction, compressed-block, flatten, snapshot and plain-instance benches before and
  after; over +2 % Ir needs an explanation, over 5 % goes to the orchestrator. The storage
  change is its own subtask with no behaviour change, before any new attribute. One more
  compact-row byte per format run is accepted; measure it on the scrollback memory bench.
- **R200.2 73/74: Q200.2 (b), mintty's semantics.** 73 and 74 are independent flags and 75
  clears both. Both set draws half-size characters vertically centred in the cell (kitty's
  `v=2`), freminal's reading of mintty's "small characters at normal position".
- **R200.3: Q200.3 (a).** Half size, superscript top-aligned, subscript bottom-aligned. Other
  decorations keep the cell's metrics. Inside OSC 66 block cells the block's scale wins and
  73/74 are ignored.
- **R200.4: Q200.4 (b).** Three independent parts: under (60/61), over (62/63), stress (64).
  65 clears all three. Within a part the last code wins.
- **R200.5: Q200.5 (a).** 60–63 draw as single underline, double underline, overline and
  double overline. No side lines.
- **R200.6: Q200.6 (a).** Overline is a font-stroke line at the top of the cell box; double
  overline mirrors double underline.
- **R200.7: Q200.7 (a).** One rectangle per run of framed cells, side edges decided from the
  neighbouring cells, pinned by a test that splits the same row into runs differently.
- **R200.8: Q200.8 (a).** An ellipse inside each character's cells; a wide character gets a
  wide ellipse.
- **R200.9: Q200.9 (a).** A small dot centred above each character, inside the cell top.
- **R200.10.** SGR 58 colours only SGR 4/21 underlines; every new decoration uses the
  effective foreground.
- **R200.11.** DECRQSS reports 51/52/53/60–64/73/74 and blink (200.C1). `res/freminal.ti`
  declares `Smol=\E[53m` with a matching XTGETTCAP arm, regenerated with
  `cargo xtask terminfo`.
- **Fuzzing.** The SGR dictionary and seeds cover every new code, and an oracle round-trips
  every field of the packed word through set and clear with no bleed between fields.

- **R200.12 Horizontal placement of a half-size glyph: left-aligned** in its cell(s), kitty's
  text-sizing default `h=0`, so a superscript sits against the character before it (orchestrator,
  2026-12-22, Q200.12 (a)).

- **R200.13 Framing and stress inside a multi-row text-sizing block: drawn at the block's
  size** (orchestrator, 2026-12-23, Q200.13 (b)). SGR 51 draws one rectangle around the block's
  whole box (no line between its rows); SGR 52 one ellipse per character at the block's size;
  SGR 64 one dot per character above the block's top row, at the block's scale. Underline,
  overline, strikethrough and the ideogram lines keep the per-row drawing at the row's cell
  metrics. (The per-row behaviour this replaces: 200.5 drew a `s=2` framed block with a top and
  bottom line on each row and an encircled block with one ring per row.)

- **R200.14 Encircled and stress over a ligature: per character** (orchestrator, 2026-12-23,
  raised by the 200.10 spec review as Q200.14, ruled (a)). A ligature glyph spanning several
  characters gets one ellipse (52) and one dot (64) per character, each over that character's
  own cells; shaping is unchanged. Source check: mintty's manual and wiki (Tips, CtrlSeqs,
  `mintty.1`) describe ligature support (`Ligatures`, `LigaturesSupport`) but say nothing about
  marks drawn over a ligature, and mintty uses 51/52 as emoji-style selectors rather than drawing
  them, so no source decides it.
- **200.10 lead geometry fix:** the stress dot keeps a 1 px gap below a single overline too (it
  was adjacent with no gap; a double overline already had the gap). Agreed by the orchestrator.

### Subtasks (Task 200)

Each subtask is one implementer pass, reviewed and gated before the next starts. Callgrind
gates run against the previous subtask's commit.

- **200.0 Benches first.** Add benches built only from byte streams through public API, so the
  same source compiles on `main`: (1) `bench_parse_sgr_decorations` in
  `freminal-terminal-emulator/benches/buffer_benches.rs`, a screen of text whose SGR runs mix
  1, 2, 3, 4:1–4:5, 5, 9, 21, 51–55, 60–65, 73–75 through `handle_incoming_data`; (2) a
  render-loop bench in `freminal/benches/render_loop_bench.rs` that feeds the same kind of
  stream through the emulator, then builds the snapshot, shapes, and builds background,
  decoration and foreground instances (IDs for a decorated screen and a superscript/subscript
  screen). Bench-table rows in `freminal-bench-table` are proposed as a cleanup entry (no skill
  edits).
  **Done (2026-12-22, `11314afe`).** `bench_parse_sgr_decorations` and
  `render_sgr_decorations/{decorated_80x24,super_subscript_80x24}`; the diff applied to a
  `git archive` of `main` compiles both bench binaries.
- **200.1 Packed attribute storage (no behaviour change).** New `TextAttributes` (3 bytes,
  `[u8; 3]`, align 1) in `freminal-common/src/buffer_states/` replaces `FormatTag`'s three
  fields. Bits 0–15 hold `FontDecorationFlags`, now `u16` (layout otherwise unchanged); bit 16
  the weight; bits 17–18 the blink state; 19–23 spare. Accessors: `font_weight`/
  `set_font_weight`, `blink`/`set_blink`, `decorations`/`set_decorations` and
  `modify_decorations`. Every user migrates, including the compact-row encoding (decorations
  become two bytes). Size tests: `FormatTag` 40, `Cell` 64, `Row` 128.
  **Done (2026-12-22, `7a2fbeda`).** `TextAttributes` with hand-written `PartialEq` (16-bit word, then the
  weight/blink byte) and `Hash`, and `#[inline]` accessors. Callgrind, one criterion `--test` pass,
  summed `bench_function` Ir, base `11314afe`: `bench_build_snapshot` -0.36 %,
  `bench_flood_pipeline` +0.04 %, `bench_parse_sgr_heavy` +0.58 %, `bench_parse_sgr_decorations`
  +0.35 %, `bench_compressed_block_round_trip` +0.32 %, `bench_idle_compaction_tick` -0.25 %,
  `bench_idle_compression_tick` +0.01 %, `bench_scrollback_flatten` -3.22 %,
  `bench_visible_flatten` -2.13 %, `instanced_bg` -1.27 %, `instanced_bg_decorated` +1.18 %
  (`ResolvedColors::rgb` outlined by LLVM, 19.5 Ir per call, no `TextAttributes` code on that
  path), `instanced_fg` +0.21 %, `render_sgr_decorations` -0.76 %. The first pass had
  `FormatTag::default` out of line (+4.04 % on the snapshot bench) and the derived `[u8; 3]`
  compare in `CompactRow::from_row` (+4.1 %); both fixed. `scrollback_memory_realworld` output
  is byte-identical: the extra decoration byte exists only in serialised (LZ4) blocks, which
  that bench does not reach.
- **200.2 Attribute model and SGR handling.** Named enums `Overline`, `Framing { None, Framed,
  Encircled }`, `IdeogramUnderline { None, Single, Double }`, `IdeogramOverline { None,
  Single, Double }`, `IdeogramStress`, `Superscript`, `Subscript` in `fonts.rs`, packed into
  the spare `FontDecorationFlags` bits with getters and setters. `apply_sgr` handles 51–55,
  60–65 and 73–75 per R200.2 and R200.4; SGR 0 clears them; DECSC/DECRC and every
  saved-format path carry them; DECRQSS reports them and blink (200.C1); the compact-row
  encoding round-trips them. No rendering.
  **Done (2026-12-22, `ec5824d9`).** Bits 6–15 of `FontDecorationFlags`: overline, framing (2), ideogram
  under (2), ideogram over (2), stress, superscript, subscript; the compact word uses its own
  bits (low byte 6–7, high byte 0–7). DECRQSS order: `0;1;2;3;4;5|6;9;7;51|52;53;60|61;62|63;64;73;74`
  then colours (2 and 3 swapped from the iterator order). DECSC/DECRC, 1048, 1049, DECSTR and
  RIS tested. Callgrind against 200.1: every row within ±0.6 % except `instanced_bg_decorated`
  +2.98 %, all in `_int_malloc` and `memcpy` (no GUI code changed; per-function diff shows the
  decoration path flat).
  **Cause of the `instanced_bg_decorated` row (orchestrator query).** The bench created its
  instance and decoration vectors inside `bench_function`, so the one iteration of a `--test`
  pass grew them from empty. The reserve call counts are identical in both builds
  (`push_dotted_underline` 11, `push_dashed_underline` 4, `push_curly_underline` 31); only the
  cost of each `do_reserve_and_handle` differs with the glibc heap state (+295,289, +147,473 and
  -147,325 Ir: the whole +295,618). Production builds into the renderer's persistent
  `bg_instances`/`deco_verts`, which keep their capacity between frames. Both
  `instanced_bg` groups now grow the buffers in one untimed build before timing; with that
  change the timed `Bencher::iter` region is 5,439,290 Ir on both 200.1 and 200.2. Callgrind
  gates from here on sum only the timed `Bencher::iter*` frames.
- **200.3 Overline and ideogram lines.** In `renderer/decorations.rs`: overline and double
  overline at the top of the cell box (R200.6), ideogram lines per R200.5, all in the
  effective foreground (R200.10); the decoration gate in `vertex.rs` covers them. Pixel-level
  geometry tests in the style of `every_style_stays_inside_the_cell_box`.
  **Done (2026-12-22, `fa910f4b`).** `has_line_decorations` (gate) and `has_overline_or_ideogram_lines`
  (one mask test before the new helper). Draw order: ideogram underline, overline, SGR 4
  underline, strikethrough; 53 with 62 draws one overline. Damage: no new trigger (lines stay in
  the cell box; the format compare already changes the row epoch). The gl-pixel harness has no
  decoration test to extend. Callgrind timed region against 200.2 (same bench source):
  `instanced_bg_decorated` +0.08 % (a first cut without the mask was +4.34 %), `instanced_fg`
  +0.57 %, `render_sgr_decorations` +0.25 %.
- **200.4 Superscript and subscript.** Half-size glyphs, top, bottom or centre aligned (R200.2,
  R200.3), reusing Task 104's fractional-scale drawing; not applied in block cells. The glyph
  key carries the size so the atlas does not mix sizes.
  **Done (2026-12-22, `f9d7d340`).** `has_vertical_scaling` (one mask test per run in the ordinary loop)
  routes the run to a cold `emit_scaled_run` in `vertex/block_glyphs.rs`, which places each
  glyph as a one-row block of `n=1:d=2` text in its own cells (Top/Bottom/Centre, `h=0`) through
  `BlockFrame`, so ordinary, fallback, colour and procedural glyphs share the block geometry and
  `GlyphKey.size_px` carries the half size. Lives with the block code rather than a new module
  because a new module would widen `glyph_quad` and `push_clipped`. Damage: no new trigger.
  Callgrind timed region against 200.3: `instanced_fg` -0.16 %, `instanced_bg_decorated`
  +0.00 %, `render_sgr_decorations` +46.47 % (the new half-size glyphs: `emit_scaled_run` and
  rasterisation). No pixel test: 200.C2.
- **200.5 Framed and encircled.** Per R200.7 and R200.8, with the run-split test.
  **Done (2026-12-23, `c3258fac`).** `has_line_decorations` now includes the framing field (still one mask
  test); `has_framing` routes to an out-of-line `push_run_framing`, which finds the run's
  neighbours in the row's runs (skipping runs that own no columns) and opens a side only where
  the neighbouring cell is not `Framed`. Encircled: one ring per glyph across its cells, built
  from per-pixel-row spans merged into quads, mirrored in whole pixels. Damage: no new trigger
  (a neighbour's framing change is on the same row, whose epoch the format change already
  moves). Callgrind timed region against 200.4: `instanced_bg_decorated` +0.80 %,
  `instanced_bg/` +1.41 % (+72 Ir on a 5,114 Ir region; the extra `line` argument at the call
  site, no decoration code runs there; a per-row flag cost more), `instanced_fg` -0.04 %,
  `render_sgr_decorations` +0.54 % (`push_ellipse`). Text-sizing blocks: R200.13, 200.C3.
- **200.6 Stress marking.** Per R200.9.
  **Done (2026-12-23, `58ca7413`).** One dot per character (centred across a wide character), diameter
  `max(2 * stroke, 2)` clamped to a quarter of the box and the character width, a square under
  3 px and otherwise a filled disc from the ellipse span builder; top one stroke below the box
  top, or one pixel below a double overline's second line (shared `double_line_tops` with the
  double underline). Admitted by the single `has_line_decorations` mask; `has_stress_marking`
  routes to an out-of-line helper. Damage: no new trigger. Callgrind against 200.5:
  `instanced_bg*` +0.00 %, `instanced_fg` +0.04 %, `render_sgr_decorations` +0.01 % (its corpus
  has SGR 64).
- **200.7 Terminfo.** `Smol` in `res/freminal.ti`, the XTGETTCAP arm, `cargo xtask terminfo`.
  **Done (2026-12-23, `0e3f48c4`).** `Smol=\E[53m` in the user-defined section with a header note, the
  `lookup_termcap` arm and `xtgettcap_known_capability_smol`; the table-of-truth test covers it
  with no exception entry; tree and tar regenerated (`infocmp -x` shows `Smol=\E[53m`). The
  `docs/vt` XTGETTCAP and SGR 53/55 entries are updated in 200.9.
- **200.8 Fuzzing.** Dictionary tokens and seeds; the packed-word oracle.
  **Done (2026-12-23, `91a0a135`).** New direct target `sgr_attributes` (neither byte-stream target can
  assert per-field state after each code): each input byte is one step (a code from a 52-entry
  table of the new codes, a neighbour of each that nothing reads, 0, or a `4:n` style) through
  the real `handle_sgr`; after every step an independent per-field model
  (`test_support::sgr_model`, behind `test-utils`) is compared field by field and as a whole
  packed word; cells written while attributes change must survive eviction, idle
  compaction/compression and the `CompactRow` byte encoding; every 8 steps a DECRQSS report is
  replayed into a fresh handler and must reproduce attributes and colours (nothing the model
  tracks is excluded; named underline colours are not stepped). The same model drives
  `tests/sgr_packed_word.rs` under `cargo xtask test`. Mutation checks (54 also clearing the
  overline; DECRQSS reporting 73 for 74) are caught. Dictionary tokens for 51/52/54/60-65/73-75
  and three combined forms; 5 seeds for the target and 2 for `terminal_state` (scroll into
  history; DECSC/DECRC and DECRQSS). Nightly: `sgr_attributes 1`, taken from `terminal_state`
  (34 -> 33). About 970 exec/s with the report check; no findings in 120 s + 60 s.
- **200.9 Documentation.** `docs/vt/sequences/sgr/` entries 51–55, 60–65, 73–75 to `done`,
  concept page if the geometry needs one, `DESIGN_DECISIONS.md` entry, changelog fragment.
  **Done (2026-12-23, `d821005c`).** Fourteen entries `done`; concept page
  `docs/vt/concepts/sgr-decorations.md` (the geometry spans fourteen entries); DECRQSS and
  XTGETTCAP entries updated; new source `wezterm-escape-sequences` (verified: documents 53, 55,
  73-75 under `#graphic-rendition-sgr`); kitty's fractional-scaling section verified for 73/74;
  `DESIGN_DECISIONS.md` "SGR Decoration Completion (Task 200)"; fragment
  `changelog.d/sgr-decorations.toml`. No page under `docs/` lists SGR attributes. Also re-padded
  the `fuzz/README.md` target table, whose 200.8 row broke MD060 under `lint-markdown` (the hook
  disables MD060).
- **200.10 Reviews.** Spec-conformance review and adversarial review; findings fixed or
  numbered here.
  **Review round 1 (2026-12-23, `737b0e3d`).** Spec review: nothing blocking; ligature question raised as
  Q200.14 (ruled R200.14, done below). Adversarial review: one blocking finding. Fixed in
  this commit:
  - Superscript/subscript dropped combining marks (a zero-advance glyph took the next cell as its
    box and was clipped away); marks now share their base's cells, tested with an injected mark
    and with `x\u{301}y` through the shaper.
  - Framing found its run's neighbours with a search per framed run (quadratic in a row of
    alternating framed runs); a per-row pass now passes the index. Every other shape moved
    `push_curly_underline` codegen by about +8 % on `instanced_bg_decorated`.
  - The stress dot keeps a 1 px gap under a single overline too; it never passes a character box
    narrower than its parity-fixed width.
  - Docs: `sgr-51`/`sgr-52` block wording, `sgr-64` variant name and overline wording, mintty
    anchors (`user-content-` form), and `file.rs:NNN` line references in the internal notes of
    entries for files this branch changed replaced by item names (they go stale with every
    edit).
  - Kept: `FontDecorationFlags::iter` (its caller is the `Debug` impl).
  Callgrind against the committed decorations state: `instanced_bg/` +1.31 % (+68 Ir on a
  5,254 Ir region, the per-row framing test; no decoration code runs there),
  `instanced_bg_decorated` -0.07 %, `instanced_fg` -0.00 %, `render_sgr_decorations` +0.01 %.
  **R200.14 (2026-12-23, `96c2a445`).** `ShapedGlyph::characters: GlyphCharacters` (`One`, or
  `Ligature(LigatureWidths)`, a `NonZeroU8` with a marker bit and one wide bit per character for
  the first seven), set in `placement.rs` wherever `cell_width` is computed; `ShapedGlyph` stays
  40 bytes and `GlyphCharacters` is 1. Encircled, stress and `BlockDecorationGeometry`
  iterate `character_widths()`. The test font merges no ligature, so the render tests build the
  ligature glyph by hand; `placement.rs` tests record `->`, `a中b` and a mark inside a ligature
  through the real path, and tell a two-character ligature from a wide character with a mark.
  Callgrind against the round-1 state: `shaping_ligatures` +0.08 %, `shaping_crossframe` +0.61 %,
  `shaping_full_redraw` +0.17 %, `shape_placeholder_line` -0.79 %, `instanced_fg` -0.22 %,
  `render_sgr_decorations` +0.07 %, `instanced_bg*` and `bench_build_snapshot` +0.00 %.
  **Done (2026-12-23).** Final whole-branch review: nothing blocking; three should-fix and seven
  nits, all fixed in the closing commit. The block path's stress dot now clears the top row's
  overline through `overline_clearance`, shared with ordinary runs; the dot stays round when its
  height is limited; the `compact_row.rs` comment; a test-local enum for a test helper's flag; a
  selection and an extra-cursor colour test for superscript; commit hashes in the Done notes,
  cleanup entries in order, 200.C5's home stated, the ligature sentence in `sgr-52`/`sgr-64`, and
  the DESIGN_DECISIONS cursor and dot-size wording. Callgrind against the R200.14 state:
  `instanced_fg` +0.12 %, `render_sgr_decorations` -0.06 %, `instanced_bg*` +0.00 %.

### Cleanup entries (Task 200)

- **200.C1 DECRQSS omits blink.** `build_sgr_response`
  (`freminal-terminal-emulator/src/terminal_handler/sgr.rs`) never reports SGR 5/6. Found in
  the activation survey. Fix: report 5 or 6 from the tag's blink state, with a test. Fixed in
  200.2.
- **200.C2 No pixel test for the new decorations.** Found in 200.4: the headless harness
  (`freminal/src/gui/renderer/headless.rs`, `SyntheticFrame`) cannot put decoration attributes
  on a cell, so superscript/subscript placement and the 200.3/200.5/200.6 decorations are pinned
  only by instance-geometry tests. Impact: a GL-side regression (shader, clip) would not be
  caught. Fix: let `SyntheticFrame` carry `FontDecorationFlags` per cell and add gl-pixel tests
  that superscript ink lies in the top half of its cell, subscript ink in the bottom half, and
  overline, frame and stress ink where R200.6-R200.9 put it. Verify in `.#gl-pixel`. Scheduled:
  this task, after 200.6 and before 200.10.
  **Fixed (2026-12-23, `98869c6d`).** `SyntheticFrame::with_decorated_run` (the faint helper
  generalised to `decorate_range`; existing frames unchanged, full pixel suite passes) and seven
  `decoration_pixel_tests` in `pixel_harness.rs`: superscript, subscript, both, overline, framed
  run (sides only at its ends), encircled cell and stress dot, bounded as fractions of the cell.
  76 pixel tests pass three runs in a row. The tests use 99 % opacity: 200.C4.
- **200.C3 Framing and stress inside text-sizing blocks per R200.13.** Found reviewing 200.5:
  51/52 (and 64 from 200.6) draw per row inside multi-row blocks. Fix: implement R200.13 for 51,
  52 and 64 only, with tests: a 2-row framed block has no line through its middle, a 2-row
  encircled block draws a single ellipse per character, a stressed block has one dot per
  character above its top row; `n:d` blocks too. Scheduled: this task, after 200.6, before
  200.10.
  **Fixed (2026-12-23, `58ca7413`), with 200.6.** `BlockLayout` (shared by `BlockFrame::new`
  and a new `BlockDecorationGeometry`, so `BlockFrame::new` keeps its two callers and stays inlined into
  the superscript/subscript path) gives the block box and each character's box; framed blocks
  draw one rectangle clipped per row, encircled blocks one ellipse per character clipped per
  row, stressed blocks one dot per character at the block's scale on the top row. Every run of
  a block draws its characters' rings and dots (a block split across faces is still marked
  whole); only frames and lines keep the owns-no-columns rule. One-row blocks on DECDWL and
  DECDHL rows follow the row's scale and clip like their glyphs. Damage: placing a block marks
  all its rows dirty, so they re-epoch together. Callgrind against 200.6:
  `instanced_bg_decorated` +0.37 % (block routing and the double-overline check in
  `push_run_decorations`), others within +0.01 %.
- **200.C4 The pixel harness draws opaque frames with blending off.** Found in 200.C2:
  `set_blend_for` (`freminal/src/gui/renderer/pixel_harness.rs`) disables blending at 100 %
  opacity, deliberately, because the committed opaque baselines were captured with overwrite;
  production always draws with blending on (egui enables it before every pane callback). A glyph
  quad then overwrites decorations under its bounding box in the harness only, so the decoration
  pixel tests run at 99 %. Impact: test-only; the default 100 % path is pixel-tested without
  blending, unlike production. Fix: enable blending for every harness frame and re-derive the
  affected expectations, then drop the 99 % workaround. Verify with the full gl-pixel suite.
  Scheduled: `FUTURE_PLANS.md` B.46 (the same defect, from 225.C2), which now names the
  workaround to remove (orchestrator, 2026-12-23).
- **200.C5 `freminal-bench-table` does not list the benches this task added.** Found in 200.0:
  `bench_parse_sgr_decorations` and `render_sgr_decorations` are not in the skill's catalog, so
  a later change to SGR parsing or decoration drawing would not be pointed at them. Fix (skill
  text, which a task lead may not edit), two rows:
  - `buffer_benches.rs` table: "ANSI parser + handler — SGR decorations (51–55, 60–65, 73–75
    set and cleared across a screen)" | `bench_parse_sgr_decorations`.
  - `render_loop_bench.rs` table: "Snapshot to render instances for decorated text (frame,
    circle, overline, ideogram lines, stress) and superscript/subscript text, 80x24" |
    `render_sgr_decorations` (IDs `decorated_80x24`, `super_subscript_80x24`) |
    `bench_render_sgr_decorations`. And a note under the `instanced_bg` rows: both
    `instanced_bg` groups warm their instance buffers in one untimed build, so a one-iteration
    `--test` callgrind pass measures the steady state.
  Verify: the skill names each bench and its IDs exist (`cargo bench --no-run`). Scheduled:
  handed over to the maintainer, who applies the skill text with this task's pull request
  (orchestrator ruling, 2026-12-23); the skill lives in this repository's `.opencode/skills/`.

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

## Task 196 — OSC Parser Bulk Terminator Scan (v0.13.4; activated 2026-12-22)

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

### Task 196 — activation findings (2026-12-22, against `e9b13402`)

The stub's premise holds. Every OSC body byte goes through the whole per-byte machine:

- **Top-level loop** (`FreminalAnsiParser::push_to_limit`, `freminal-terminal-emulator/src/ansi.rs`):
  per byte, `seq_trace.push(b)`, the `ParserInner::Osc` arm, `Utf8Tracker::is_c1_st` (which
  calls `continues` only under S8C1T: `&&` short-circuits under S7C1T), then the
  `string_utf8` reset check and the mode-change scan over `output[emitted_from..]`.
- **Sub-parser** (`AnsiOscParser::ansiparser_inner_osc` -> `push`, `ansi_components/osc.rs`):
  per byte, the finished-state guard, `osc_byte_class`, the stored-ESC check, `params.push`,
  `is_osc_terminator` over the buffer's tail, and the cap comparison. `push` and
  `ansiparser_inner_osc` both carry `#[tracing::instrument(level = "trace")]`, so every byte
  also passes two span call-site checks.
- **What a run must preserve.** For a byte that is `Body`, not BEL, not ESC, not CAN/SUB, not
  ignored C0 or DEL, and (under S8C1T) not an 8-bit C1 ST, with no stored ESC before it, the
  only effects are: the byte appended to `params`; the trace ring advanced by one; under S8C1T
  the UTF-8 tracker fed. Nothing is emitted. The cap check fires only once
  `params.len() + dropped` exceeds `limit.max_bytes()`. So a maximal run of such bytes, cut
  so the length stays within the cap, can be appended in one `extend_from_slice` with the
  trace advanced by `SequenceTracer::push_slice` (which already exists and is tested
  byte-equivalent to per-byte pushes).
- **Caps are crossed one byte at a time already.** `OscLimit::Unclassified` caps at
  `MAX_OSC_PROGRAM_STATUS_BYTES` (4092); the byte that crosses it runs
  `overflow_if_over_cap`, which classifies the number and raises the cap. `OscLimit::Pending`
  has a zero cap, so every byte of an unfinished long number goes through
  `advance_selector`. A run therefore stops at the current cap and the crossing byte takes
  the per-byte path; `Pending` never takes a run.
- **Overflowed sequences** (`AnsiOscParserState::Overflow { total, prev }`) keep only a count
  and whether the last byte was ESC; a run there is `total += n` and `prev = Other`, when the
  previous byte was not ESC.
- **S8C1T.** `0x9C` ends the string unless it continues a well-formed UTF-8 character, which
  needs the tracker fed with every byte. An ASCII byte is never a continuation and always
  leaves the tracker empty, so an ASCII-only run under S8C1T is equivalent to feeding it, and
  leaves the tracker at `NONE`. Under S7C1T the tracker is never fed, and bytes `0x80`–`0xFF`
  are plain body.
- **APC and DCS** (`ApcParser`, `DcsParser`) have their own per-byte loops and do not share
  the OSC path, so `bench_parse_kitty_apc_chunks` is a pure control here. The same technique
  would apply to them; see Q196.4.
- **No bulk-OSC parser benchmark exists.** `bench_parse_osc_heavy` is short sequences (OSC 8,
  133, 2, 7); `bench_file_transfer` reaches the path only through the whole emulator. 196.2
  adds one first.
- **Fuzzing today.** `ansi_parser` drives `FreminalAnsiParser::push` over seed-chosen chunks
  and asserts only no panic; `string_caps` drives the caps (including the OSC overflow path)
  through a short spec; `terminal_state` reaches it end to end. None can tell a run that
  differs from the per-byte machine, so the change needs a differential oracle (Q196.3).

### Questions for the maintainer (Task 196)

- **Q196.1 — runs in an overflowed sequence.** The stub names the OSC string state.
  - *(a)* Take runs in `Params` and in `Overflow`.
  - *(b)* `Params` only.
  - **Recommendation: (a).** A hostile multi-megabyte OSC is the case that costs most today,
    and `Overflow` is the simpler of the two (a count, no buffer).
- **Q196.2 — what a run may contain.**
  - *(a)* Under S7C1T: every byte `0x20`–`0x7E` and `0x80`–`0xFF`. Under S8C1T: `0x20`–`0x7E`
    only; non-ASCII bytes keep the per-byte path so the UTF-8 tracker sees them. C0 (including
    the ignored ones), DEL, BEL, ESC, CAN and SUB always end a run.
  - *(b)* Also fold ignored C0 bytes and DEL into the run, dropping them from the copy.
  - **Recommendation: (a).** Base64, URLs and UTF-8 titles are all inside it; (b) turns one
    copy into a filter for bytes no real payload carries.
- **Q196.3 — the differential oracle.** A run must be indistinguishable from the per-byte
  machine; the only reliable check is to run both.
  - *(a)* Keep the per-byte path selectable behind the existing `test-utils` feature
    (`FreminalAnsiParser::with_string_scan(StringScan::PerByte)`; the field and enum exist
    only under `cfg(any(test, feature = "test-utils"))`, as `dcs_cap` does for tests), and
    make `ansi_parser` assert that both parsers give identical outputs and end in the same
    state for every chunking.
  - *(b)* No switch; compare whole-input against one-byte-per-push feeding.
  - **Recommendation: (a).** (b) still runs one-byte runs through the new code, so it cannot
    see a run that is wrong in a way a one-byte run shares, and the parser emits `Data`
    differently per chunking. The switch adds no production code (the feature is off in every
    shipped build) and the fuzz crate already enables `test-utils`.
- **Q196.4 — APC and DCS.** Kitty graphics (APC) and sixel (DCS) pay the same per-byte cost.
  - *(a)* Out of scope: record 196.C1 for a later task, with numbers from the control bench.
  - *(b)* Widen this task.
  - **Recommendation: (a).** The stub is OSC only and the APC/DCS parsers have their own
    terminator rules (`DCS tmux;` treats `ESC ESC` as data). Schedule it once 196's numbers
    show the gain.
- **Q196.5 — base64.** The stub says base64 is measured after the parser change, not assumed.
  - **Recommendation:** measure it in 196.6 (callgrind share on `chunk_parse/4096` and
    `send_plain/4MiB`) and record the result. Any decode work becomes a numbered cleanup entry
    for a later task, not part of 196.

### Rulings (orchestrator, 2026-12-22)

- **R196.1:** Q196.1 (a). Runs in `Params` and in `Overflow`: a hostile multi-megabyte OSC is
  the case that costs most today, and `Overflow` is the simpler of the two.
- **R196.2:** Q196.2 (a). Base64, URLs and UTF-8 titles are all inside it; folding ignored
  bytes in would turn one copy into a filter for bytes no real payload carries.
- **R196.3:** Q196.3 (a). Only running both paths can show a run is indistinguishable from the
  per-byte machine. The switch must stay out of every shipped build: `cargo machete` and the
  release build stay clean, checked with `nix build .#freminal`.
- **R196.4:** Q196.4 (a). APC and DCS are out of scope, recorded as 196.C1 with the
  control-bench numbers and a home in `FUTURE_PLANS.md` or a named later task.
- **R196.5:** Q196.5. Base64 decoding is measured only (196.6); any decode work becomes a
  numbered cleanup entry.

### Execution model (Task 196)

Strictly sequential, one implementer at a time, in `/home/fred/GitHub/freminal-196` on
`task-196/osc-bulk-terminator-scan`. Each subtask is committed with the suite green before the
next starts.

**Benchmark base.** `/tmp/opencode/base-e9b1`, an archive of `e9b13402`.

- **Callgrind:** a driver at `/tmp/opencode/irdrv196` with a `base` crate on `base-e9b1` and a
  `new` crate on this worktree, one mode per workload (the 196.2 corpora, plus `ascii`,
  `sgr`, `osc_heavy_hyperlinks`, `osc_prompts`, `kitty_apc`). Driver-only, never committed.
- **Gate:** over +2% Ir on any non-target mode is explained in the Done note; over +5% is a
  stop for the maintainer. Target modes are reported.
- **Timed runs:** `bench_parse_osc_bulk` (new), `bench_parse_osc_heavy`,
  `bench_parse_kitty_apc_chunks` (control), `bench_parse_plain_text`, `bench_parse_sgr_heavy`,
  `bench_handle_incoming_data`, `bench_flood_pipeline` and `bench_file_transfer`
  (`send_plain/4MiB`, `send_zlib/4MiB`, `chunk_parse/4096`), interleaved base/HEAD, pinned
  with `taskset` and `setarch -R`, CPU PSI `some avg10` below 2. Gate 5% on non-target rows.

**Fuzzing decision (provisional, final in 196.5).** `ansi_parser` gets the differential oracle
(Q196.3) and seeds for long bodies, a run cut by the cap, `Pending` numbers, S8C1T with UTF-8
and `0x9C`, CAN/SUB and every terminator split across reads. `fuzz-replay` and a 300 s
`ansi_parser` run; `string_caps` replay covers the caps.

### Subtasks (Task 196)

#### 196.1 — Audit (READ-ONLY)

**Done (2026-12-22, at activation).** See "activation findings" above.

#### 196.2 — Bulk-OSC parser benchmark and base numbers

**Done (2026-12-22).** `bench_parse_osc_bulk` with the six IDs, catalog row added (a seventh, `osc2_utf8_titles_s8c1t`, came with the 196.8 review fixes; it has no base number because it measures the per-byte path both before and after, about 2.7 ms on HEAD). Base Ir
(callgrind driver, `e9b13402`, measured region only): `osc52_1mib` 233.7 M (about 222 Ir per
byte), `osc5113_packets` 79.1 M, `osc52_reads_4096` (the bench's `osc52_1mib_reads_4096`) 233.7 M, `osc2_utf8_titles` 88.9 M,
`osc52_s8c1t` 272.5 M, `osc_oversize_4mib` 759.2 M; controls `osc_hyperlinks` 33.0 M,
`osc_prompts` 22.2 M, `kitty_apc` 6.9 M, `ascii` 25.3 M, `sgr` 116.5 M; end to end
(`TerminalState::handle_incoming_data`) `e2e_ascii` 47.5 M, `e2e_osc5113` 79.5 M, `e2e_osc52`
234.6 M, `e2e_prompts` 31.5 M. HEAD equals base on every mode (0.00%). A first timed run gives
`osc52_1mib` 7.40 ms (135 MiB/s), `osc5113_packets` 2.51 ms, `osc2_utf8_titles` 3.17 ms,
`osc52_s8c1t` 8.32 ms, `osc_oversize_4mib` 34.9 ms, `osc52_1mib_reads_4096` 7.41 ms. The bench
file is copied into the base archive so interleaved timed runs compare the same corpora.

- **Scope:** `freminal-terminal-emulator/benches/buffer_benches.rs`,
  `.opencode/skills/freminal-bench-table/SKILL.md` (one catalog row); the callgrind driver
  under `/tmp/opencode/irdrv196` (not committed).
- **What:** a group `bench_parse_osc_bulk` driving `FreminalAnsiParser::push`, throughput in
  bytes, IDs:
  - `osc52_1mib`: one OSC 52 write of 1 MiB of base64, `ESC \`-terminated;
  - `osc5113_packets`: 64 OSC 5113 data packets of 5464 bytes of base64 each;
  - `osc52_1mib_reads_4096`: the `osc52_1mib` stream fed in 4096-byte pushes;
  - `osc2_utf8_titles`: 2000 OSC 2 titles of 200 bytes of UTF-8, BEL-terminated;
  - `osc52_s8c1t`: `osc52_1mib` under S8C1T (`ESC SP G` first), 8-bit OSC and ST;
  - `osc_oversize_4mib`: a 4 MiB OSC 2 body (over `MAX_OSC_BYTES`, dropped).
- **Deliverable:** the group, the catalog row, base Ir and timed numbers recorded in this
  subtask's Done note.
- **Verification:** `cargo bench -p freminal-terminal-emulator --bench buffer_benches --no-run`,
  clippy, `cargo xtask lint-markdown`.
- **Prohibitions:** no production code.

#### 196.3 — Selectable per-byte reference and the differential test helper

**Done (2026-12-22).** `StringScan` / `with_string_scan` / `same_state_as` under
`cfg(any(test, feature = "test-utils"))`; 27 differential tests (44 in the module after the 196.8
review fixes) in `osc_bulk_tests.rs` (each
run whole, byte by byte and at 1, 2, 3, 7, 64, 4093 and 4096 bytes per read). Deviation:
`with_string_scan` is a plain `fn`, not `const fn` (struct update over `Self::new()` drops a
value with a destructor, E0493). Release build and no-feature clippy compile without the
switch.

- **Scope:** `freminal-terminal-emulator/src/ansi.rs`, a new test module
  `freminal-terminal-emulator/src/ansi_components/osc_bulk_tests.rs` (declared from
  `ansi_components/mod.rs` under `#[cfg(test)]`).
- **What:** `pub enum StringScan { Bulk, PerByte }` and
  `FreminalAnsiParser::with_string_scan(StringScan) -> Self`, both
  `#[cfg(any(test, feature = "test-utils"))]`, with a matching field (default `Bulk`). No
  behaviour yet reads it. A helper `assert_matches_per_byte(input, chunkings)` that feeds the
  same chunks to a `Bulk` and a `PerByte` parser and asserts equal outputs and equal end
  state (`inner`, `vt52_mode`, `s8c1t_mode`, the trace bytes). Edge-case tests through the
  helper: every terminator (BEL, `ESC \`, 8-bit ST, bare ESC), CAN and SUB, ignored C0 and
  DEL mid-body, a split `ESC` / `\`, bodies at the cap, one over, and crossing the 4092 byte
  classification point, a long unfinished number (`Pending`), S8C1T with `C5 9C` and a bare
  `9C`, and an overflowed body ended by each terminator.
- **Deliverable:** the switch and the tests (they pass trivially before 196.4 and guard it).
- **Prohibitions:** do not change parsing; do not touch `osc.rs`.

#### 196.4 — Bulk runs in the OSC string state

**Done (2026-12-22).** `AnsiOscParser::body_run_len` / `push_body_run` (`osc.rs`) and
`FreminalAnsiParser::take_osc_run` (`ansi.rs`); 12 new tests (run boundaries per byte class and
mode, the cut at the cap, no run after ESC, in `Pending` or after the end, cap dispatch and drop
through runs for OSC 2, 5113 and 5522, trace redaction length), and the 27 differential tests
now compare two different paths. Review rounds: a run attempt at the top of every iteration
cost every state a call per byte (`ascii` +7.2%, `kitty_apc` +8.6%); it moved into the OSC
arm's `Continue` branch, after the byte that keeps the sequence open. Driving the per-byte
iterator by hand and computing an absolute index per byte each cost about 3 Ir per byte of
plain text; the loop is now a `for` over a segment inside an outer `'segments` loop, and the
absolute position is computed only where a run or a tmux stop needs it. Callgrind against
`e9b13402` (measured region): `osc52_1mib` −81.7%, `osc5113_packets` −82.2%,
`osc52_reads_4096` −81.6%, `osc2_utf8_titles` −83.4%, `osc52_s8c1t` −84.3%,
`osc_oversize_4mib` −94.3%, `osc_hyperlinks` −41.3%, `osc_prompts` −26.2%, `e2e_osc5113`
−81.8%, `e2e_osc52` −81.4%, `e2e_prompts` −18.5%; non-target `kitty_apc` −4.75%, `ascii`
−2.18%, `sgr` −1.01%, `e2e_ascii` −1.16% (none over the +2% line).

Timed (interleaved base/HEAD, `taskset -c 10`, `setarch -R`, PSI `some avg10` below 2, median
of three rounds): `bench_parse_osc_bulk` `osc52_1mib` −92.7%, `osc5113_packets` −84.7%,
`osc2_utf8_titles` −91.7%, `osc52_s8c1t` −58.8%, `osc_oversize_4mib` −94.8%,
`osc52_1mib_reads_4096` −66.4%; `bench_parse_osc_heavy` `hyperlinks` −36.8%, `prompts` −28.4%;
`bench_file_transfer` `send_plain/4MiB` 55.3 -> 18.4 ms (−66.8%), `send_zlib/4MiB` −54.5%,
`chunk_parse/4096` 45.2 -> 10.9 µs (−75.9%); `bench_parse_kitty_apc_chunks` −4.8%;
`bench_parse_plain_text` −6.9% to +1.0%; `bench_handle_incoming_data` −4.1% to +2.7%;
`flood_pipeline` `seq_batch64` −1.4%, `seq_batch1` +0.2% (five rounds). The base rounds of the
OSC rows were noisy (first-round outliers); every HEAD round is below every base round.

Every timed number above measures the bench build, which has `test-utils` on (the crate's self
dev-dependency), so its parser carries the `string_scan` field and the `Bulk`/`PerByte` check
that release builds do not; the callgrind driver builds without it.

**`bench_parse_sgr_heavy` and `bench_parse_sgr_indexed` read +17.7% and +19.3% under
`setarch -R`, and that is address layout, not the change.** Five alternated rounds were stable
(base 45 µs, HEAD 53.5 µs), but: callgrind on the bench's exact payload (fresh parser, 4 KiB of
truecolor SGR, 200 times) is −1.08% Ir; `perf stat` on the release driver gives HEAD about 13%
fewer cycles than base on that workload; and with ASLR on, both binaries land in both clusters
(ten quiet alternated rounds: base 46.2–56.7 µs, median about 53.1; HEAD 44.5–55.4 µs, median
about 51.3; one outlier each over 100 µs). `setarch -R` pins each binary to one layout, so a
fixed-address comparison measures which cluster each binary's layout falls in.

**Gate status: breached, explanation for the maintainer to accept.** The task's 5% timed gate on
non-target rows is breached under `setarch -R` for these two rows; it is not waived here. Review
asked for counters on the bench binary itself, so a second check was run on the regressing
binaries (base and HEAD bench builds, `--bench '^bench_parse_sgr_heavy'`, `taskset -c 10`, a 6 s
minus a 2 s `--profile-time` run so only the routine counts, three rounds each, pinned and with
ASLR on): pinned IPC base 3.82–3.89, HEAD 3.76–3.84; front-end stalls per cycle base
0.145–0.163, HEAD 0.140–0.144; branch misses per 1,000 instructions base 0.68–0.72, HEAD
0.73–0.76. With ASLR on the spread swamps the difference (IPC base 3.72–4.08, HEAD 3.49–4.51).
Callgrind on the same bench binaries, collecting inside `push_to_limit` only: 192,563 Ir per
call on base and 170,037 on HEAD (−11.7%, 11,812 calls each). HEAD runs fewer instructions at
an IPC within about 2% of base and no more front-end stalls, so no counter shows a cost from the
new loop shape; the slower fixed-address time is not reproduced by any count. Accepting this
explanation is the maintainer's call at review; the PR body says so.

- **Scope:** `freminal-terminal-emulator/src/ansi.rs` (`push_to_limit`'s loop and the `Osc`
  arm), `freminal-terminal-emulator/src/ansi_components/osc.rs`, the 196.3 test module.
- **What:**
  - `AnsiOscParser::body_run_len(&self, bytes: &[u8], s8c1t: S8c1t) -> usize`: zero unless the
    state is `Params` with `limit != Pending` and no stored trailing ESC, or `Overflow` with
    `prev == Other`; otherwise the length of the leading run of run bytes (Q196.2 (a)), cut
    in `Params` to `limit.max_bytes() - (params.len() + dropped)` (saturating).
  - `AnsiOscParser::push_body_run(&mut self, run: &[u8])`: `params.extend_from_slice` in
    `Params`; `total += run.len()` in `Overflow` (`prev` stays `Other`).
  - *(Superseded in review; see the Done note.)* ~~In `push_to_limit`, the loop iterates with an
    explicit iterator; at the top of an iteration in `ParserInner::Osc` it asks for a run over
    `incoming[index..]` of two or more bytes.~~ **As built:** in the OSC arm's
    `ParserOutcome::Continue` branch, after the byte that keeps the sequence open,
    `FreminalAnsiParser::take_osc_run` asks for a run over the bytes after it; a run of one or
    more bytes is pushed to the trace with `push_slice`, appended with `push_body_run`,
    `string_utf8` is set to `NONE` under S8C1T, and the per-byte `for` loop resumes after it
    through an outer `'segments` loop. Anything else takes the existing per-byte path.
  - Unit tests: the cut at the cap (a body exactly at each cap dispatched, one byte over
    dropped, through runs); a run never crosses a terminator; the trace redaction counts the
    true length; and the 196.3 helper over the same corpus.
- **Deliverable:** the change, the tests, callgrind and timed numbers against base.
- **Prohibitions:** no change to what ends, cancels or caps a sequence; no change to APC/DCS.

#### 196.5 — Fuzzing: differential oracle and seeds

**Done (2026-12-22).** The oracle is `freminal_fuzz::ansi_parser::run` (`fuzz/src/ansi_parser.rs`,
six unit tests, one of them a hand-made mismatch that must fire); `Mismatch` names a push index
or the end state only, never bytes. Seven seeds: a long OSC 52 with `ESC \`, a long body under
each terminator at 1-byte chunks, CAN/SUB and ignored bytes mid-body, OSC 7501 at its cap and one
over, a 4200-digit unfinished number, S8C1T with `C5 9C`, `E0 9C` and 8-bit ST, and an OSC 5113
over its cap. **Fuzzing decision:** `ansi_parser` reaches every changed line (no capability gate
applies to the parser); `string_caps` and `terminal_state` replay the caps and the whole
emulator. 300 s run on HEAD: 126,884 runs, 421 exec/s, `cov` 7150, `ft` 32,802, no finding.
The old target ran about 1,150 exec/s on the same seeds-only start (30 s on `e9b13402`); the
oracle runs two parsers, so about half is expected. `fuzz-replay`: every target `ok`, fuzz crate
188 tests. Nightly minutes unchanged; see 196.C2.

- **Scope:** `fuzz/fuzz_targets/ansi_parser.rs`, `fuzz/seeds/ansi_parser/` (new seeds),
  `fuzz/README.md` only if it describes the target's oracle.
- **What:** the target runs a `Bulk` and a `PerByte` parser over the same chunks and asserts
  equal outputs per push and equal end state; seeds as in the execution model.
- **Deliverable:** the target, seeds, `fuzz-replay` and a 300 s `ansi_parser` run (exec/s,
  `cov`, `ft`, findings) recorded in the Done note.

#### 196.6 — Base64 share after the change (measure only)

**Done (2026-12-22).** Callgrind of the file-transfer bench binary on HEAD (`--profile-time 2`):
`send_plain/4MiB`: `TerminalState::handle_incoming_data` 1,332 M, of which `base64::decode`
862 M (65%) and the parser outside OSC dispatch about 344 M (26%); `chunk_parse/4096`:
`handle_incoming_data` 792 M, `base64::decode` 523 M (66%). Base64 is now the main cost of a
transfer; per R196.5 that is 196.C3, not part of this task.

- **Scope:** none in the repository; the Done note here.
- **What:** callgrind of `chunk_parse/4096` and `send_plain/4MiB` on HEAD: the share in the OSC
  path and in `freminal_common::base64::decode`. Record; Q196.5 decides what follows.

#### 196.7 — Changelog fragment and closing gates

**Done (2026-12-22).** Fragment `changelog.d/osc-long-body-parsing.toml` (`performance`, `terminal`). Every gate in the contract passed on `09b8a069` plus the fragment: test, clippy, fmt, machete, deny, check-windows/-macos/-docs, lint-markdown, changelog check, vt check, site-data, `nix build .#freminal`, release build, fuzz-replay.

- **Scope:** `changelog.d/` (one fragment, `freminal-changelog`).
- **What:** the fragment; then the full gate list (tests, clippy, fmt, machete, deny,
  `check-windows`, `check-macos`, `check-docs`, `lint-markdown`, `changelog check`,
  `vt check`, `site-data`, `nix build .#freminal`, `fuzz-replay`). No `docs/vt/` change: what
  terminates an OSC does not change.

#### 196.8 — Reviews

**Review round 1 (2026-12-22).** Spec-conformance review: no deviation; nits R1 (debug assertion) and R2 (tmux path not compared) fixed. Adversarial review: nothing blocking; fixed: changelog wording (the OSC 52 figure for 4096-byte reads, iTerm2 images), tmux `consumed` differential tests, the 196.4 contract text, the SGR gate recorded as breached with bench-binary counters, exhaustive `same_state_as`, the debug assertion, Cargo.toml comments, the test-utils note, test counts, the catalog row, a UTF-8-under-S8C1T bench ID and test, the callgrind mode name and B.42's source.

**Final review (2026-12-22).** Nothing blocking. Fixed: a test that the bulk path is taken and
the per-byte reference takes no run (it fails under either mutation); the fuzz oracle's chunk
scale now comes from bit 0 of the seed, so some inputs push up to 64 KiB and reach long runs and
the cap cut (30 s: cov 7157, ft 33,146, 471 exec/s, no finding); 196.C2 carried into Task 217's
section; the cleanup block moved after 196.8; the catalog row spells every ID; the 196.2, 196.3
and 196.4 notes corrected. The full gate list was re-run on the final commit (below). Status
`Pending merge` is left to the orchestrator.

A spec-conformance review (ECMA-48 and xterm OSC termination: BEL, ST, `ESC \`, CAN/SUB, 8-bit
ST) and an adversarial review of the whole branch, both by reviewer sub-agents. Each finding is
fixed or recorded as `196.C<n>` with a home.

### Cleanup entries (Task 196)

- **196.C1 — APC and DCS bodies still go through the per-byte machine.**
  - **Surface:** activation (Q196.4); control bench `bench_parse_kitty_apc_chunks`.
  - **Impact:** kitty graphics (APC) and sixel/DCS bodies cost about 105 instructions per byte
    (callgrind 6.6 M for 65,904 bytes of APC chunks; about 318 µs per run, about 200 MiB/s),
    against about 40 for an OSC body after 196.4.
  - **Scope of fix:** `apc.rs`, `dcs.rs`, `ansi.rs`, and the `StringScan` reference.
  - **Approach:** 196.4's technique per string parser; DCS keeps `DCS tmux;`'s `ESC ESC` rule.
  - **Verification:** differential tests, the `ansi_parser` oracle extended to APC/DCS, the APC
    and sixel benches.
  - **Scheduling:** `FUTURE_PLANS.md` B.41 (R196.4: out of scope here).
- **196.C2 — `ansi_parser` nightly minutes now that it has an oracle.**
  - **Surface:** 196.5. `fuzz/nightly-plan.txt` gives `ansi_parser` one minute under the comment
    "Plateaued: no new coverage over seven nightly runs".
  - **Impact:** the comment is no longer true of the target (it now asserts the differential
    oracle and runs at about 420 exec/s against about 1,150), and one minute is about 25,000
    executions.
  - **Scope of fix:** the `ansi_parser` line and its comment in `fuzz/nightly-plan.txt`.
  - **Approach:** after a few nightly runs with the oracle, read its coverage growth and give it
    the minutes that plateau needs, taken from a plateaued target; rewrite the comment.
  - **Verification:** `cargo xtask fuzz-list` / the nightly plan check passes; the next nightly
    run shows the new minutes.
  - **Scheduling:** Task 217 (Nightly Fuzz Keeps Crash Details, Lane F), which already edits the
    nightly fuzz job; it needs nightly data this branch does not have.
- **196.C3 — Base64 decoding is now the main cost of a file transfer.**
  - **Surface:** 196.6.
  - **Impact:** `base64::decode` is 65–66% of `handle_incoming_data` in `send_plain/4MiB` and
    `chunk_parse/4096`.
  - **Scope of fix:** `freminal-common/src/base64.rs`.
  - **Approach:** profile `decode_symbols`, then decode four symbols at a time into a pre-sized
    buffer with the same errors and padding rules.
  - **Verification:** the base64 tests and fuzz target; `bench_file_transfer`.
  - **Scheduling:** `FUTURE_PLANS.md` B.42 (R196.5: measured only in this task).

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

**Carried in:** 196.C2 (`ansi_parser` nightly minutes and the stale "Plateaued" comment in
`fuzz/nightly-plan.txt`, now that the target asserts a differential oracle; set from the
nightly runs after Task 196 merges).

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
