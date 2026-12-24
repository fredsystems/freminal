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
the same day (R218.1). Task 241 (a clipboard fuzz oracle false positive from a nightly run) was
added and activated by the orchestrator on 2026-12-22. Task 242 (typos gate clean on `main`) was
added and activated on 2026-12-22, after `cargo xtask ci` was found stopping at `lint_typos` on
`main`. Task 245 (notification backend errors logged by kind) was promoted from
`FUTURE_PLANS.md` B.59 and activated by the maintainer on 2026-12-23.
`main`. Task 248 (file-transfer symlink mtime panic) was added and activated by the orchestrator
on 2026-12-23, from a CI fuzz-smoke crash.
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
| C    | Parser and render  | 196 → 144 → 225 → 200                   | 200 waits for Lane A's 194                         |
| D    | GUI and policy     | 203 → 221 → 202 → 201 → 214 → 215 → 180 | 180 last: it rewrites the strip                    |
| E    | Shell integration  | 145 → 181 → 219 → 211                   | One editor for the shell scripts                   |
| F    | Infrastructure     | 217, 218, 208, 209, 210, 216, 241       | 209 before Lane D reaches 202; 208 with maintainer |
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
  Task 242 is independent of the others and runs in its own worktree.
- **Across lanes.** Tasks 203 (Lane D) and 211 (Lane E) both edit
  `freminal/src/gui/terminal/input.rs`: expect a merge conflict in the file, not in the logic.
- **Blocked.** Tasks 105 and 189 wait on winit; neither has an approved FFI route.
- **Maintainer.** Task 212 is a manual macOS run; any code fix it leads to is scheduled from
  its result.

## Tasks

| #   | Task                                      | Milestone | Scope | Status      | Depends on                         |
| --- | ----------------------------------------- | --------- | ----- | ----------- | ---------------------------------- |
| 142 | Unscroll (`CSI Ps + T`)                   | v0.13.4   | M     | Complete    | 128                                |
| 143 | DECCARA / DECSACE                         | v0.13.4   | M     | Complete    | 128, 140                           |
| 144 | Color Control (OSC 21) & Colour Stack     | v0.13.4   | L     | Complete    | 128, 129, 130, 132                 |
| 145 | Kitty Shell-Integration Compatibility     | v0.13.4   | M     | Complete    | 129; R145.1, R145.2 ruled          |
| 180 | Tab Groups and Tab Bar Revamp             | v0.13.4   | L     | Stub        | 97                                 |
| 181 | Shell Prompt After Reset Terminal         | v0.13.4   | S     | Complete    | 170                                |
| 105 | Kitty Drag & Drop (OSC 72)                | v0.13.4   | XL    | Planned     | 102, 133; windowing DnD capability |
| 189 | Kitty Keyboard: Lock-State Bits           | v0.13.4   | S     | Stub        | 137; winit lock state              |
| 199 | Wakeable PTY Reader                       | v0.13.4   | M     | Complete    | 197                                |
| 200 | SGR Decoration Completion                 | v0.13.4   | L     | Complete    | 104, 140                           |
| 201 | Program-Status Attention                  | v0.13.4   | M     | Complete    | 76, 186                            |
| 202 | Kitty File Transmission Consent           | v0.13.4   | M     | Complete    | 133, 146, 148, 187                 |
| 203 | Triple-Click Line Selection on Wide Words | v0.13.4   | S     | Complete    | 104                                |
| 207 | Wide-Glyph Integrity Across Buffer Ops    | v0.13.4   | L     | Complete    | 104, 195                           |
| 190 | Kitty 1.0 Input Protocols                 | v0.13.4   | L     | Tentative   | kitty 1.0; 128–130, 141            |
| 191 | Kitty 1.0 Text and Rendering              | v0.13.4   | XL    | Tentative   | kitty 1.0; 104                     |
| 192 | Kitty 1.0 Small Additions                 | v0.13.4   | M     | Tentative   | kitty 1.0; 105, 135                |
| 193 | Cluster and Block-Text Reclamation        | v0.13.4   | L     | Complete    | 104                                |
| 194 | Pending-Wrap Cursor State                 | v0.13.4   | M     | Complete    | 104                                |
| 196 | OSC Parser Bulk Terminator Scan           | v0.13.4   | M     | Complete    | 102                                |
| 208 | Nix Binary Cache (Cachix)                 | v0.13.4   | S     | Stub        | None                               |
| 209 | Website Config Reference (freminal side)  | v0.13.4   | M     | Complete    | 19                                 |
| 210 | FREC Compression                          | v0.13.4   | M     | Complete    | 59                                 |
| 211 | Click to Move the Cursor at a Prompt      | v0.13.4   | M     | In progress | 145                                |
| 212 | macOS Option-as-Alt Check (137.C17)       | v0.13.4   | S     | Stub        | 137, 152; maintainer macOS run     |
| 213 | DECLRMM Full-Width Region Scroll          | v0.13.4   | M     | Complete    | 117, 177; Lane A after 207         |
| 214 | OS Dark-Mode Preference as an Enum        | v0.13.4   | S     | Complete    | 52, 183                            |
| 215 | Keep a Scrolled-Back View Through Output  | v0.13.4   | M     | Complete    | 159, 177; R215.1 ruled             |
| 216 | Website: Hide a Stale Nightly             | v0.13.4   | S     | Complete    | 19; Lane F, after 208–210          |
| 217 | Nightly Fuzz Keeps Crash Details          | v0.13.4   | S     | Complete    | 165, 195; Lane F, first            |
| 218 | Shell Tests Isolated From the Host's /etc | v0.13.4   | S     | Complete    | 145; Lane F, after 217             |
| 219 | Bash Reads the System Startup Files       | v0.13.4   | M     | Complete    | 218; Lane E, after 181             |
| 220 | Line-Size Controls With L/R Margins       | v0.13.4   | M     | Complete    | 194; Lane A after 193              |
| 221 | Triple-Click Selects the Logical Line     | v0.13.4   | M     | Complete    | 203; Lane D, after 203             |
| 241 | Clipboard Fuzz Oracle False Positive      | v0.13.4   | S     | Complete    | 195; Lane F                        |
| 225 | Transparent Background Colours            | v0.13.4   | M     | Complete    | 144; Lane C, after 144             |
| 234 | Finish Recordings on Fatal Exits          | v0.13.4   | S     | Stub        | 210                                |
| 228 | Lib-Only Cross-Platform Check             | v0.13.4   | S     | Stub        | 201 (201.C25, 201.C26)             |
| 242 | Typos Gate Clean on main                  | v0.13.4   | S     | Complete    | None; Lane F                       |
| 248 | File-Transfer Symlink mtime Panic         | v0.13.4   | S     | Complete    | 102                                |
| 252 | Kitty Clipboard Debug Test Counter Flake  | v0.13.4   | S     | Complete    | 146                                |
| 245 | Notification Errors Logged by Kind        | v0.13.4   | S     | Complete    | None; Lane F; R245.1–R245.3 ruled  |
| 247 | Seeded Random Source for Clipboard Fuzz   | v0.13.4   | S     | In progress | 241 (241.C8); R247.1 ruled         |
| 244 | Double-Click Word Characters              | v0.13.4   | M     | Complete    | 221; R244.1–R244.5 ruled           |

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

## Task 142 — Unscroll `CSI Ps + T` (v0.13.4; activated 2026-12-22)

**Goal.** Pull `Ps` lines back from scrollback into the top of the screen, filling with blank
lines when scrollback is empty or on the alternate screen. Also owns 213.C4 (whether SU saves
to the scrollback). Branch `task-142/unscroll`, cut from Task 194's branch (`0eb83276`).

### Spec and observed kitty behaviour

The spec (<https://sw.kovidgoyal.net/kitty/unscroll/>, checked 2026-12-22 against kitty
0.51.1's docs) says only:

- It is SD (`CSI Ps T`) with a `+` intermediate; the new top lines come from the scrollback
  instead of being blank.
- With an empty scrollback, or none (the alternate screen), the new lines are blank, as SD.
- The maximum count is implementation defined but must be at least one screen.

kitty's behaviour, read for behaviour only (clean room):

- K1. It fills from the scrollback only on the main screen and only when the top margin is
  the first row; any bottom margin. Otherwise it is plain SD. kitty has no DECLRMM.
- K2. It works one line at a time: each step scrolls the region down one line, discarding
  the region's bottom line, and puts the newest scrollback line on top (removing it from the
  scrollback). When the scrollback runs out, later steps insert blank lines, so blanks end
  up above the restored lines.
- K3. The count is capped at `max(screen lines, scrollback lines)`. A count larger than the
  region therefore pulls lines that are then scrolled off the bottom and lost.
- K4. The cursor does not move; a scrolled-back viewport stays on the same content.
- K5. SU, IND and LF save the line scrolled off into the scrollback whenever the screen is
  the main one and the top margin is the first row (any bottom margin), as xterm does with
  a scrollbar (213.C4).

### Reconciliation against the code (2026-12-22)

- The screen is the last `height` rows of the one `RowStore`; row `i` is `base + i`. Taking
  the newest `m` scrollback lines into a full-screen region and discarding its bottom `m`
  rows is exactly "remove the last `m` rows of the store": every surviving row keeps its
  number and its content, and the pulled rows stay adjacent to the scrollback above them, so
  no wrap join or tall block is torn at the top.
- Removing tail rows re-issues their numbers. `reclaim_trailing_blank_padding`
  (`resize_and_alt.rs`) already does this safely: `prune_marks_from(next_number)` for the
  buffer's marks and `ReflowRemap::cut` through `chain_pending_remap` for the GUI's
  anchors (`ReflowLog`, `follow_reflow`). Unscroll reuses that mechanism; the cut rows are
  not blank, so placements on them are dropped too. This is the orchestrator's decision
  (precedented); `RowStore::pop`'s "blank padding only" doc is widened to say so.
- `cursor.pos.y` is a store index: it drops by `m` so the cursor keeps its screen row (K4),
  and the pending-wrap state is kept, as SU and SD keep it (Task 194).
- Pulled rows may be compressed: `ensure_decompressed` over the new window, as the resize
  grow path does.
- Row epochs follow from the merge-cache reset, as every rotation does.
- `CSI Ps + T` is unrouted today (`csi_dispatch.rs`, `warn_unhandled`); the
  `csi_3_plus_t_kitty_unscroll_is_not_sd` matrix test pins that.
- SU (`scroll_region_up_n`) rotates and discards its top row; only LF, IND, NEL and autowrap
  on a full-screen region feed the scrollback (`bottom_scroll_feeds_scrollback`).

### Open questions (for the maintainer; implementation waits for them)

- **Q142.1 — which regions fill from the scrollback.** (a) kitty (K1): top margin at the
  first row, any bottom margin; (b) only a full-screen region, the predicate LF already uses
  (`bottom_scroll_feeds_scrollback`, which also excludes partial DECLRMM margins). Partial
  DECLRMM margins are plain SD under both: scrollback lines are whole rows.
- **Q142.2 — count cap.** (a) kitty (K3): up to the scrollback length, the surplus lost;
  (b) the region height (the spec's "at least one screen"), so the excess is never pulled.
- **Q142.3 — 213.C4, SU and the scrollback.** (a) kitty (K5): SU and LF/IND in any
  top-anchored region save to the scrollback; (b) SU on a full-screen region saves (as LF
  already does), top-anchored partial regions keep not saving; (c) no change to SU.
- **Q142.4 — a scrolled-back view (K4).** (a) here: the GUI keeps its view on the same
  content across an unscroll; (b) Task 215, which owns keeping a scrolled-back view through
  output.

### Rulings (2026-12-22)

- **R142.1 (maintainer): (a), kitty's rule.** Unscroll fills from the scrollback on the main
  screen whenever the top margin is the first row, wherever the bottom margin is; partial
  DECLRMM margins are plain SD. The spec is silent, so kitty breaks the tie, and a bottom
  status line (region `1;N-1`) is the common real case. Removing rows mid-store renumbers the
  rows below; every row-number consumer is remapped or invalidated through the existing
  `ReflowRemap` machinery (`freminal-row-addressing`). A `RowStore` primitive that changes
  the cost of other operations, or any growth of `Row` or `Cell`, is a stop.
- **R142.2 (orchestrator): (b).** The count is capped at the region height (the spec leaves
  the maximum to the implementation, at least one screen), so scrollback is never destroyed.
  Differs from kitty (K3).
- **R142.3 (maintainer): kitty's rule (K5), which closes 213.C4.** SU, LF and IND (and the
  autowrap scroll) save the scrolled-off line to the scrollback on the main screen whenever
  the top margin is the first row and no partial DECLRMM margins confine the scroll. xterm
  agrees: `xtermScroll` (`util.c`, patch 415) takes its saving path when `scroll_all_lines =
  scrollWidget && !whichBuf && top_marg == 0` and the scroll is full-line (`left == 0 &&
  right == max_col`); SU and IND both go through it. Widening LF's save test is a visible
  change and gets a changelog entry; LF in a region is a hot path (`lf_region`,
  `wrap_region`, `ri_region` benchmarks).
- **R142.4 (orchestrator): (b).** Keeping a scrolled-back view on its content across an
  unscroll is 142.C1, scheduled to Task 215.
- **R193.5 (orchestrator, from Task 193's fuzzing, 193.C4): (c), follow kitty for unscroll's
  placements.** kitty's image scroll gets the region and a has-margins flag. With margins, only a
  placement wholly inside the region moves; a part pushed past the region's edge is clipped and
  the placement deleted only when nothing is left; a placement straddling the boundary stays on
  its screen rows (no clip, no delete). With no margins every placement moves, dropped only past
  the history limit. In row numbers: a straddler's origin is renumbered with the rows below the
  region. Found: a 1×2 image at the region's bottom row, second row on the status line, was
  dropped by `CSI 2 + T` (`remap_placements` followed it through its removed first row).
  **Q193.5a (orchestrator): (b).** The same rule holds for the save splice (a line feed, IND,
  NEL, autowrap or SU at the bottom of a top-anchored region with margins): straddlers keep their
  screen rows, and a placement wholly inside the region is clipped at the region top as its rows
  leave and deleted when nothing is left, as kitty and the rotation this task replaced do.
  Accepted consequence: scrollback text saved by such a scroll keeps no image. A full-screen
  scroll (no margins) still carries placements into the scrollback on their text.

### Cleanup entries

- **142.C1 — a scrolled-back view moves on an unscroll.**
  - **Surface:** activation (K4), R142.4.
  - **Impact:** kitty keeps a scrolled-back view on its content through an unscroll. In
    freminal, any output resets the view to the bottom today (Task 215's evidence); once Task
    215 stops that, an unscroll moves the window start up by the rows pulled, so a view held as
    a distance from the bottom would shift by them.
  - **Scope of fix:** the GUI's `ViewState::scroll_offset` handling.
  - **Approach:** with Task 215's anchoring of a scrolled-back view to content, which covers
    output, resize and this case with one mechanism.
  - **Verification:** a GUI test that unscrolls under a scrolled-back view and checks the
    first visible row's content.
  - **Status:** scheduled to Task 215 (R142.4).

- **142.C2 — DL on the top row: xterm saves, kitty and freminal discard.**
  - **Surface:** 142.10 spec-conformance review (R1).
  - **Impact:** R142.3 cites xterm's `scroll_all_lines`, which covers SU, LF, IND, NEL and the
    autowrap. xterm's `DeleteLine` has its own save path (cursor on row 0 of a full-width,
    top-anchored region on the main screen, when `canSave`); kitty never saves on DL. freminal
    follows kitty, unchanged by this task.
  - **Scope of fix:** a decision; if xterm's rule is chosen, `delete_lines` and its tests.
  - **Approach:** confirm the `CSI M` → `canSave` path in xterm's `charproc.c`, then decide.
    The divergence is recorded in the `csi-dl` entry's internal notes now.
  - **Verification:** the `csi-dl` entry states the behaviour; a test pins whichever rule.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.44 (needs a maintainer decision on which
    terminal to follow; not in this task's rulings).

- **142.C3 — a search corpus reply in flight across a renumbering is accepted.**
  - **Surface:** 142.10 review fix S2 (GUI search translation).
  - **Impact:** `step_corpus` accepts a corpus reply requested before a reflow or splice; its
    row numbers are the old ones, so until the next refresh the matches can name the wrong rows
    when the buffer extent happens to be unchanged. Pre-existing for resizes; splices make
    renumbering per batch, so it is likelier now. Highlights only; nothing is written.
  - **Scope of fix:** the GUI search corpus request/reply (`view_state.rs`, the corpus
    request path).
  - **Approach:** tag each corpus request with the reflow generation it was made at and
    translate (or discard) a reply through `reflow_since` on arrival.
  - **Verification:** a GUI test that issues a request, scrolls a top-anchored region, then
    delivers the old reply and checks the match rows.
  - **Status:** fixed in Task 142 after PR #702's review (CodeRabbit), commit `100fac16` (142.12); it was
    scheduled to Task 215, which no longer owes it.

- **142.C4 — command blocks and placements are not fuzzed through splices.**
  - **Surface:** 142.10 adversarial review (R5) and the oracle work that answered it.
  - **Impact:** `multicell_ops` has no operation that creates either, so a remap bug for them
    would be found only by the deterministic equivalence test, not by fuzzing.
  - **Scope of fix:** `fuzz/` (two extended operations and the oracle).
  - **Approach:** see `FUTURE_PLANS.md` B.45.
  - **Verification:** a scratch-copy break-check of each part of `record_splice_remap` fires.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.45, triggered by the next task that adds
    `multicell_ops` operations (193 and 220 are expected to). Absorbed into Task 193 as
    193.7 (R193.4, 2026-12-22).

- **142.C5 — a tall block torn at the window top by a plain scroll keeps its scrollback rows.**
  - **Surface:** R193.5 follow-up check (ii).
  - **Impact:** kitty deletes a multi-line character that a scroll would tear. freminal erases a
    torn block only on rows from the window start down (`blank_tall_block` passes
    `visible_window_start(0)`; scrollback rows are never edited), so a block straddling the
    window top keeps its scrollback rows as a remnant. Reachable by unscroll's plain-SD fallback
    with a region whose top is row 0 under partial DECLRMM margins, and by SD/RI generally.
    Unscroll's splice never leaves one: it erases met blocks whole, decompressing scrollback rows
    first. The policy is documented in `multicell/mod.rs` (`blank_tall_block`,
    `erase_blocks_torn_by_scroll`) and `KITTY_PROTOCOL_REFERENCE.md` (text sizing, scrolling).
  - **Scope of fix:** `erase_blocks_torn_by_scroll` / `blank_tall_block` and their docs.
  - **Approach:** decide whether scrollback rows of a torn block are erased (as the splice
    does), then reuse `blank_tall_block_from`.
  - **Verification:** a test that SD under a block straddling the window top leaves no stub.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.60 (a decision on main's tear policy; not
    changed in this task).

- **142.C6 — the unscroll docs promised that images, marks and blocks always follow their text.**
  - **Surface:** PR #702 review (CodeRabbit, `csi-unscroll.toml`).
  - **Impact:** the reference text contradicted R193.5 (straddling images keep their screen rows,
    images wholly inside the region are clipped) and the short-scrollback tail (plain SD, which
    keeps marks and blocks on their row numbers).
  - **Scope of fix:** `csi-unscroll.toml`, `KITTY_PROTOCOL_REFERENCE.md`, the user docs and
    changelog fragment where they repeat it.
  - **Verification:** `vt check`, `site-data`, `lint-markdown`, `changelog check`.
  - **Status:** fixed in `100fac16` (142.12).

- **142.C7 — SD moves text under prompt marks and command blocks.**
  - **Surface:** PR #702 review (CodeRabbit, `unscroll_n`'s short-scrollback tail).
  - **Impact:** freminal's SD (and RI at the top margin, IL, DL, and LF/IND in a region that does
    not adjoin the scrollback) rotates rows in place and records no remap, so a mark or block on a
    moved row keeps its row number and names whatever text rotates under it. Pre-existing on
    `main`; unscroll's tail (the blank lines past the scrollback) is plain SD and behaves the same.
    Declined as a tail-only fix: it would make unscroll's blank-line part differ from the
    identical SD while SD keeps the deficiency.
  - **Scope of fix:** the rotating scroll paths in `scroll.rs` / `lines.rs`; marks, blocks (and the
    GUI's anchors through the reflow log).
  - **Approach:** express a region rotation as splice stages (remove at one edge, insert blanks at
    the other) and record them, as the save and unscroll splices do; measure the region-scroll
    benchmarks.
  - **Verification:** tests that a mark on a rotated row follows its text through SD, RI, IL, DL.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.65.

- **142.C8 — a dropped stale search corpus can delay search under streaming output.**
  - **Surface:** 142.12's fix for the stale corpus (PR #702 review).
  - **Impact:** `step_corpus` drops a corpus reply cut before the pane's applied reflow
    generation. Output that renumbers rows every batch (a status-line application streaming
    under a top-anchored region) can overtake each reply, so search refreshes only when the
    output pauses, rather than showing stale rows. Correct, less fresh (orchestrator: correct
    beats fresh).
  - **Scope of fix:** the GUI corpus reply path (`view_state.rs`, `reflow_anchors.rs`).
  - **Approach:** translate a stale reply's row numbers through `reflow_since(reply.reflow)`
    (splice-only stages shift rows; a reflow or gap still drops it) instead of dropping it.
  - **Verification:** a test that streams region scrolls with search open and checks a corpus is
    accepted and its matches name the right rows during the stream.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.66.

### Design after the rulings (orchestrator, 2026-12-22)

The row-number audit (142.0) is the evidence for each point.

- **One operation, a splice of the primary store.** Both new behaviours change the row count
  below a fixed point:
  - A save from a region whose top margin is the first row inserts `n` blank rows directly
    after the region. The region's top `n` rows stay where they are and so become scrollback.
    Every row below the region (a status line) moves to its number plus `n`.
  - An unscroll removes the `m` rows at the region's bottom. The rows below move to their
    number minus `m`. The window start moves up `m`, which brings the newest `m` scrollback
    rows into the region's top, still adjacent to the scrollback above them.
  - When the region reaches the last row, the insert is a plain push and the remove a tail
    cut whose numbers are issued again later. Both are the same splice with nothing below.
- **One remap stage.** `ReflowRemap` gains a splice stage, keyed by row numbers rather than
  indices, so eviction between two splices does not disturb it:
  - rows before `at` map to themselves;
  - rows in `[at, at + removed)` are gone, with the same clamping as a cut for region ends;
  - rows from `at + removed` on move by `inserted - removed`;
  - a row past the old end keeps its distance from the new end, as a cut's does.
  - `chain` merges a splice into a preceding splice when the second starts where the first's
    shift left off. A line-feed flood in a status-line region therefore stays one stage.
- **Delivery reuses the reflow path end to end.**
  - `Buffer::record_reflow_remap` covers prompt marks, command blocks and placements.
  - From there the remap goes to `take_reflow_remap`, then `TerminalHandler::record_reflow_remap`,
    then `ReflowLog`, then the GUI's `follow_reflow`.
  - That carries selection, last click, context-menu cell and held copy selection, and it
    invalidates search. In-flight selection-text and corpus requests carry the generation.
  - The handler records once per output batch, not only on resize. That is a cheap check
    when nothing is pending.
- **ReflowLog.** It holds 8 entries, and today an overflow drops the oldest; a GUI that falls
  behind then gets a gap and drops its anchors. Splices make entries routine, so:
  - A remap recorded while the newest entry has not yet been published in a snapshot chains
    into that entry instead of taking a new generation. No consumer can have applied it.
  - On overflow, two oldest entries that are both splice-only fold into one entry, keeping the
    older one's starting generation. Only a mix with a reflow stage, whose per-row vectors
    must not accumulate, still drops.
  - A consumer whose applied generation falls inside a folded entry gets a gap, which is the
    safe fallback.
- **Buffer state outside the remap.**
  - `merge_cache` is nulled, because its fingerprint cannot see a splice that keeps the
    window length.
  - Moved rows keep their per-row cache entries; inserted rows get `None`.
  - Row epochs follow from the re-merge.
  - The cursor index moves with the window, so the cursor keeps its screen row and its wrap
    state.
  - The saved cursor, scroll region, tab stops and cluster table are screen-relative or
    id-based and unaffected.
  - Compressed rows are only ever above the window; the splice point is below it.
- **Joins at the seams**, by the same rule as the slice scrolls:
  - after an insert, the row below the inserted blanks starts a new logical line;
  - after a remove, the row below the region continues exactly when the first removed row
    did (the line now at the region bottom is the one that was above it);
  - the region's top row keeps its join, since the row above it is still above it.
- **Cost.** The insert and remove are O(rows below the region) on the three store tables.
  Applying the remap touches only marks at or after `at` (marks are kept in ascending order).
  The full-screen line feed is unchanged.

### Subtasks

#### 142.0 — Audit of row-number holders (READ-ONLY)

**Done (2026-12-22).** The findings are folded into the design above.

- Every GUI holder that is kept across frames is reached by `follow_reflow` (selection,
  click, context menu, held copy selection) or invalidated by it (search).
- The emulator's image and multicell caches are keyed on the placement generation and on
  the epoch `Arc`.
- Inside the buffer, only marks, blocks and placements carry numbers. The merge cache must
  be nulled explicitly.
- The log is capped at 8 entries; publishing happens once per drained batch.

#### 142.1 — `ReflowRemap` splice stage

**Done (2026-12-22, `4f1d9e94`).** `SpliceStage` with all mappings, `chain` merging (with an
`old_end` continuity guard), `is_splice_only`; a 400-seed property test against the unmerged
chain. A splice's `old_base` is its namespace's first number, so `first_retained` leaves rows
above the splice alone.

- **Scope:** `freminal-buffer/src/buffer/reflow_remap.rs` only (with its tests).
- **What:**
  - Add `SpliceStage { at: RowNumber, removed: usize, inserted: usize, old_end: RowNumber }`
    and `RemapStage::Splice`, implementing `map_start`, `map_start_clamped`, `map_end`,
    `map_cell` and `follow_cell` per the design.
  - A removed row is gone. `map_start_clamped` and `map_end` clamp it to the row above the
    band, or `None` when `at` is the first row.
  - Add the `pub(in crate::buffer)` constructor `ReflowRemap::splice(..)`.
  - `chain` merges adjacent splices: a later pure insert at the earlier one's `at + inserted`,
    or a later pure remove ending where the earlier one's started.
  - Add `ReflowRemap::is_splice_only()` for the log.
- **Tests:** each mapping on each band; namespace pass-through; past-end distance; insert then
  insert merges and equals the unmerged chain on every row; remove-band clamping; the merged
  and unmerged chains agree on random sequences (property test).

#### 142.2 — `RowStore` middle insert and remove

**Done (2026-12-22, `3184362d`).** `insert_rows` and `remove_rows`, lockstep and numbering
tests including after eviction; `pop`'s doc widened.

- **Scope:** `freminal-buffer/src/buffer/row_store.rs` only.
- **What:**
  - `insert_blank_rows(at: usize, rows: impl IntoIterator<Item = Row>)` inserts at live
    index `at`, with `None` cache entries and block references, in all three tables.
  - `remove_rows(at: usize, count: usize)` drains the three tables. It debug-asserts that no
    removed row holds a block reference (window rows are never compressed), and runs
    `reset_if_drained` afterwards.
  - `pop`'s doc is widened: popping a tail row re-issues its number, which every caller
    covers with a remap.
  - No other operation's cost changes; `head`, `base` and the spare are untouched.
- **Tests:** lockstep of the three tables, numbering after each, and `head > 0` (after
  eviction).

#### 142.3 — `Buffer::splice_below_region` and `Buffer::unscroll_n`

**Done (2026-12-22, `e611dc1f`).** `region_adjoins_scrollback`, `splice_below_region(removed,
inserted: Option<(usize, RowJoin)>)` and `unscroll_n`, 23 tests. Deviation (superseded in
142.10, which sorts `prompt_rows` and adds `record_splice_remap`): `prompt_rows` was documented
as not ascending, so the splice recorded through the plain `record_reflow_remap` (every mark
visited). Review fix: a tall block that
reaches above the restored rows is erased on every row, scrollback included (decompressed
first), not left as a stub.

- **Scope:** `freminal-buffer/src/buffer/scroll.rs`, `resize_and_alt.rs` (only the marks
  part of `record_reflow_remap`, restricted to marks at or after the first affected row), a
  new `freminal-buffer/src/buffer/unscroll_tests.rs` registered in `buffer/mod.rs`.
- **What:**
  - Add `fn region_adjoins_scrollback(&self) -> bool`: the primary screen, `scroll_region_top
    == 0` and `!declrmm_margins_are_partial()`.
  - Add the internal `splice_below_region(removed, inserted)`. It does the store operation
    at `window_start + scroll_region_bottom + 1 - removed`, the seam joins, erasing tall
    blocks a seam tears (`erase_blocks_torn_by_scroll` with the region and direction), the
    merge-cache reset and dirty window rows. It moves the cursor index with the window and
    calls `record_reflow_remap(ReflowRemap::splice(..))`.
  - `pub fn unscroll_n(&mut self, n)`. When the region adjoins the scrollback: `k =
    n.min(region height)` (R142.2) and `m = k.min(rows above the window)`. Restore
    (`ensure_decompressed`) the `m` rows that enter the window, call
    `splice_below_region(m, 0)`, then `scroll_region_down_n(k - m)` (blanks on top, as kitty
    K2). Otherwise call `scroll_region_down_n(n)`. The wrap state is kept.
  - Placements wholly on removed rows are dropped, via the remap. A placement crossing a seam
    gets the result today's `scroll_placements_down` gives it, pinned by a test.
- **Tests:**
  - restore after scrolling;
  - partial scrollback (blanks on top);
  - empty scrollback, the alternate screen and a region not at the top all equal SD;
  - partial DECLRMM equals SD;
  - top-anchored region `1;N-1`: the status line stays, its number shifts, and marks or
    placements on it follow it;
  - the count is capped at the region height;
  - the cursor screen row and pending wrap are kept;
  - compressed scrollback is restored readable;
  - a soft-wrapped line across the scrollback boundary keeps its join, and the seam joins
    are correct;
  - marks and blocks on removed rows are dropped and the rest are kept;
  - the remap is reported, and a following line feed's re-issued numbers name only new
    content;
  - with `head > 0` after eviction;
  - a tall block across the region bottom is erased.

#### 142.4 — Save to the scrollback from a top-anchored region (R142.3, 213.C4)

**Done (2026-12-22, `341b816a`).** LF, IND, NEL, the autowrap and SU at the bottom of a region
that adjoins the scrollback splice blank rows in below the region; a full-screen SU is a pure
append (no remap). Review fix: on a store holding fewer rows than the screen, the splice pads
the screen's rows first, or the window did not slide. Pinned tests updated to the ruling
(text-sizing blocks in a top-anchored region go to the scrollback whole; the erase is kept and
re-pinned for a region below the first row). Callgrind against `0eb83276`: unchanged paths
within ±0.07%; `lf_top` −14.1%, `wrap_top` −9.5%, `su_top` −27.2%, `su_full` −33.5% (a splice
replaces the rotation).

- **Scope:** `freminal-buffer/src/buffer/scroll.rs` (`scroll_region_up_n`,
  `scroll_region_up_primary`, `scroll_region_up_for_wrap`, `bottom_scroll_feeds_scrollback`
  and its callers), `lines.rs` (the LF and IND bottom-of-region paths), their tests.
- **What:**
  - When `region_adjoins_scrollback()` and the region does not reach the last row, LF, IND,
    NEL and the autowrap at the region bottom, and SU `n`, call `splice_below_region(0, n)`
    and then `enforce_scrollback_limit(0)`, instead of rotating.
  - With a full-screen region, SU `n` pushes `n` rows through the same function. The
    full-screen LF path is unchanged.
  - `bottom_scroll_feeds_scrollback` is replaced by `region_adjoins_scrollback` where it
    decides saving.
  - Placements in the region stay on their text. The ones scrolled into the scrollback stay
    there, as with a full-screen line feed.
- **Tests:**
  - SU `n` then `CSI n + T` restores the screen, both full-screen and in region `1;N-1`;
  - a line feed in `1;N-1` saves the top line and keeps the status line;
  - the scrollback limit is enforced;
  - a partial DECLRMM or a region not at the top keeps today's rotation;
  - the alternate screen is unchanged;
  - marks and placements follow their text.

#### 142.5 — Emulator: dispatch, handler and the reflow log

**Done (2026-12-22, `d588a06a`).** `CSI Ps + T` routes to `TerminalOutput::Unscroll` (SD's
parameter rules, its own parser failure); the batch end moves the buffer's pending scroll remap
into the log, chained into an unpublished newest entry; `reflow_snapshot` marks publication
through an interior mark, so building a snapshot never unshares the log; overflow folds two
splice-only entries, and `since` gives `Gap` to a consumer inside a fold. Deviation: resize and
DECCOLM keep their own `record_reflow_remap`, which always opens a generation (one entry per
resize, as before); only the batch-end path chains.

- **Scope:**
  - `csi_dispatch.rs`: route `(None, Plus)` + `T` and add it to the module-doc table;
  - a new `csi_commands/unscroll.rs`, with SD's parameter rules;
  - `TerminalOutput::Unscroll(usize)` and its `Display`;
  - `scroll_ops.rs` (`handle_unscroll`) and the output arm;
  - the per-batch `record_reflow_remap` call (`state/internal.rs`, after a batch);
  - `reflow_log.rs`: chaining into an unpublished entry; marking an entry published in
    `reflow_snapshot`; folding two splice-only entries on overflow, and `since` handling a
    folded entry's starting generation;
  - `tests/csi_dispatch_matrix.rs`: the `+T` test expects `Unscroll(3)`, and other `+` finals
    stay unhandled.
- **Tests:**
  - the log: chaining, publishing, folding, and a gap inside a folded entry;
  - handler-level: an unscroll and a status-line flood each give one log entry per batch;
  - an in-flight selection-text request across a splice.

#### 142.6 — GUI: anchors follow a splice

**Done (2026-12-22, `991117da`).** Six tests in `reflow_anchors.rs`; no production change. A
status-line selection follows line feeds at the region bottom; a selection on rows an unscroll
removes is dropped, one on restored rows kept; search highlights are dropped; a selection
survives `2 * MAX_REFLOW_LOG_ENTRIES` unfollowed published batches (the pane's applied
generation is the fold's start, so `Stages`); a full-screen flood records nothing (`Current`).

- **Scope:** `freminal/src/gui/panes/reflow_anchors.rs` tests (code only if a test fails).
- **What:**
  - A selection on a status line follows it through a save-splice.
  - A selection on removed rows is dropped.
  - Search is invalidated.
  - A long flood with the GUI not acknowledging keeps the selection (fold).

#### 142.7 — Fuzz coverage

**Done (2026-12-22, `e673dd35`, `8665eda9`).** Rulings R142.5 and R142.6 (orchestrator).

- **Escape scheme (R142.5):** the tag space had no free reserved tag (bytes 246–255 hold the
  ten newer ops). Byte 245 is now a prefix: the next byte selects an extended op. Extended ops
  are appended, never renumbered; a selector past the end wraps modulo their count; a 245 at
  the end of the input reads the missing selector and count as zero, giving `Unscroll(1)`.
  Bytes 0–244 still decode as `% 31`, 246–255 as before. `Unscroll(n)` is extended op 0
  (`Buffer::unscroll_n`, count drawn like SU/SD).
- **Rewrites:** none needed. Walking the decoder over every committed `multicell_ops` seed and
  regression found no byte 245 in any position, so no file changed and there was nothing to
  `cmp`.
- **Golden (R142.6):** `e673dd35` left `decoded_corpus.golden` byte-identical. The new seed
  `unscroll_after_region_saves_to_scrollback` adds exactly one line: `git diff e673dd35 --
  decoded_corpus.golden` is one added line, no removed lines, every existing line present and
  unchanged; `every_committed_input_decodes_to_what_it_always_did` passes. `SEED_FAMILIES`
  gained the seed's row and the reached-family count went from 39 to 40.
- **Oracle:** a row-numbering check after every op (window is `min(height, rows)` rows,
  numbers consecutive and round-tripping, `next_row_number` and `scrollback_extent`
  consistent), beside the block, epoch and flatten oracles.
- **Reach:** `multicell_ops` drives `Buffer` directly, so the save splice (`ScrollRegion` with
  top 1, then `LineFeed`, `ScrollUp`, `Text`) and the unscroll are reached with no gate.
  `terminal_state` reaches `CSI Ps + T` through the parser: `ansi.dict` gained `+T` tokens and a
  seed (`unscroll_region_and_save_splice`) covers region 1;N-1, line feeds, `CSI 3+T`, `CSI 2S`,
  `CSI 99+T`. Nightly minutes unchanged.
- **Runs:** `fuzz-replay` green (19 targets); `multicell_ops` 300 s, 235,438 runs;
  `terminal_state` 300 s sandboxed, 44,164 runs; no crashes.

- **Scope:** `fuzz/src/multicell_ops/ops.rs` (an `Unscroll(n)` op on a new tag after the last,
  so the existing tags stay stable), plus any seeds or dictionary entries.
- **What:**
  - The target's oracles cover blocks, epochs and incremental-equals-full flatten. Add a
    row-count check after a splice.
  - Run `fuzz-replay` and a `multicell_ops` run, and record the decision.

#### 142.8 — Benchmarks

**Done (2026-12-22, `8109552b`).** Callgrind Ir against `0eb83276`: every existing mode
within ±0.13%. Changed behaviour: `lf_top` −14.2%, `wrap_top` −9.5%, `su_top` −27.3%,
`su_full` −33.5% (a splice replaces the rotation). Unscroll (the base ignored the sequence):
`unscroll_mid` (plain SD) 52.4M against `sd`'s 51.6M on the same region; `unscroll_full`'s
unscroll costs 28.3M, below a full-screen SD (58.6M); `unscroll_top` −4.0% overall. Criterion
IDs `su_saving_region`, `unscroll_full_screen`, `unscroll_top_anchored_region` and
`unscroll_lower_top_region` added to `bench_region_scroll`.

- **Scope:** `target/irdrv142/{base,new}`, with the base from `0eb83276`, plus `unscroll` IDs
  in `bench_region_scroll` (`freminal-buffer/benches/buffer_row_bench.rs`).
- **Callgrind modes:**
  - the existing modes: `lf_region`, `ri_region`, `wrap_region`, `lf_full`, `wrap_full`,
    `su`, `sd`, `su_m`, `sd_m`, `ascii`;
  - new top-anchored modes: `lf_top`, `ri_top`, `wrap_top`, `su_top`, `lf_top_m`;
  - full-screen SU and SD: `su_full`, `sd_full`;
  - unscroll: `unscroll_full`, `unscroll_top`, `unscroll_mid`.
- **Gate:** over +2% needs an explanation, and over 5% is a stop. The modes whose behaviour
  R142.3 changes (`lf_top`, `wrap_top`, `su_top`, `su_full`) and the new operation are
  reported and explained, not gated against a base that did different work.

#### 142.9 — Reference data and docs

**Done (2026-12-22, `737c1d60`).** `csi-unscroll` is `done`; SD, SU, LF, IND and NEL state
the saving rule; coverage and gaps regenerated; `KITTY_PROTOCOL_REFERENCE.md` Unscroll section
and v0.13.4 row; `docs/kitty-protocols.md`; fragments `unscroll.toml` (added) and
`scrollback-saved-from-top-anchored-regions.toml` (changed).

- the `csi-unscroll`, `csi-sd`, `csi-su` and `esc-ind`/`c0-lf` entries where they state when
  scrollback is fed;
- `KITTY_PROTOCOL_REFERENCE.md`: a new Unscroll section with its differences (R142.2), and
  the roadmap row's milestone set to v0.13.4;
- `docs/kitty-protocols.md`;
- a `changelog.d/` fragment (unscroll, plus SU and region line feeds now saving);
- coverage and gap tables regenerated.

#### 142.10 — Reviews and gates

**Done (2026-12-22, `6873bc0e`, `db26987c`, `057752d6`, `9b40e500`, `6a01569b`).** Three
reviews (spec conformance, adversarial, final over the whole branch); every finding fixed or
numbered:

- **Spec review:** the DL difference from xterm (xterm saves on DL at the top row; kitty and
  freminal do not) is 142.C2, to B.44, and recorded in `csi-dl`; tests now pin that RI, SD, IL
  and DL save nothing, that DECOM does not affect unscroll, and that an autowrap save honours
  the scrollback limit; docs state the partial-margins exception everywhere.
- **Adversarial review:** B1 (blocking, trust boundary) — the log is bounded: at most
  `MAX_REFLOW_ENTRY_STAGES` (256) stages per entry, a fold or chain past it does not happen,
  and one remap past it invalidates the log (a lagging consumer gets `Gap`). S1 — a splice
  visits only what it can move: prompt marks are kept ascending (every reader audited) and
  searched, command blocks carry a running-maximum `reach` index, placements are skipped when
  out of reach; equal to the full pass by an equivalence test; a region line feed with 10k marks
  went from ~16.6 µs to ~0.1 µs. S2 — search matches are translated through splice-only stages
  (focus kept, throttle kept) within a 250 000 match-stage budget, else invalidated. S3 — any
  adjacent splice-only pair folds, so a resize entry survives a flood. R5 — a differential fuzz
  oracle follows row content and prompt marks through every remap (break-checked in a scratch
  copy), a `PromptMark` extended op, and a check that committed inputs use in-range extended
  selectors (an out-of-range one would be reinterpreted when an op is appended). R8 — a pure
  append keeps the merge cache and row epochs. R9 — `remove_rows` releases block references in
  release builds. R10/R11 — docs; `ReflowRemap::chain` public, `append` removed.
- **Final review:** R1 — output resumed after a file-transfer hold now records its scroll remap
  (every output path audited); nits fixed (search budget, sorted-marks debug assert, exact
  unscroll oracle skip, shared test helper). 142.C3 (an in-flight search corpus reply) to Task
  215; 142.C4 (blocks and placements not fuzzed through splices) to B.45.
- **Deviation:** `ReflowRemap::splice` is `pub`, not `pub(in crate::buffer)`: the emulator's
  log tests build splice remaps directly.
- **Intermittent test, root-caused:** `a_full_screen_su_keeps_the_rows_cached_merge_and_epochs`
  failed once in a parallel lane's run. Cause: the buffer lane's break-check had put an
  unconditional `merge_cache = None` into `scroll.rs` for the span of one compile and test run
  (its own run showed this test failing); the failing run's count (8937 = 2388 buffer + 6549
  emulator) matches that moment, and its passing re-run recompiled `freminal-buffer` after the
  revert. The test reads only a per-buffer epoch counter (no statics, caches or hash order);
  0 failures in 300 runs alone, 15 full-crate runs at 1, 16 and default threads, and 100 module
  runs at 8 threads. Since then, break-checks are made only in scratch copies, and nothing is
  committed while a lane is active (the pre-commit hook stashes unstaged files).
- **Fuzz:** `multicell_ops` 300 s runs after each oracle change, no product finding (one oracle
  false positive, stale alternate marks below the base, fixed in the oracle); `terminal_state`
  300 s sandboxed; `fuzz-replay` green.
- A spec-conformance review against the spec and K1–K5, and an adversarial review.
- The fuzz decision.
- Every finding is fixed or numbered `142.C<n>` with a home.
- Then the full gate list.

#### 142.11 — Placements on splices follow kitty (R193.5, Q193.5a)

**Done (2026-12-23, `609769e1`).** Added after Task 193's fuzzing found 193.C4. Pure removal and
pure insert splices with rows below the region route placements through
`remap_placements_by_screen`; a full-screen splice (nothing below the region) leaves them on
their text, and mixed splices keep `record_splice_remap`. Straddlers (the region's bottom edge
or the window top) and placements wholly below keep their screen rows; a placement wholly inside
the region is clipped at the edge its rows leave through (the bottom on unscroll, the top on a
save) and deleted with its image when nothing is left; placements wholly in the scrollback follow
their text. 15 tests; the straddle, clip and delete tests fail on the previous code (scratch-copy
break-check). Check (i): `scroll_placements` (SU, SD, IND, RI within margins) already follows
kitty, so no cleanup entry. Check (ii): unscroll's splice erases met tall blocks whole, scrollback
rows included; the plain-SD fallback can leave a scrollback remnant, recorded as 142.C5 (B.60).
`KITTY_PROTOCOL_REFERENCE.md` states the image rules; the changelog fragments do not mention
images and needed no change.

#### 142.12 — PR #702 review (CodeRabbit)

**Done (2026-12-23, `100fac16`).** Three findings, each checked against the code:

1. `csi-unscroll.toml` overclaimed (images, marks and blocks always follow text): fixed, with
   `KITTY_PROTOCOL_REFERENCE.md` qualified the same way (142.C6).
2. The short-scrollback tail runs plain SD with no remap: verified, and declined as a tail-only
   change, because freminal's SD keeps marks and blocks on their row numbers everywhere (pre-existing
   on `main`); the docs now say so, a test pins the tail against a plain SD twin, the fuzz skip's
   comment states why it stays, and the SD deficiency is 142.C7 (B.65).
3. A search corpus cut before a renumbering could be accepted (worst for a hidden pane, whose
   corpus is stepped only when shown). The same exposure existed before this task for resize
   reflows; splices made it frequent. `SearchCorpus` carries the reflow generation it was cut at
   and `step_corpus` drops a reply older than the pane's applied generation, keeping the pending
   request and the throttle so a fresh request follows. Tests with a never-drawn pane across a
   splice and a resize; the drop tests fail without the filter (scratch-copy break-check). Closes
   142.C3. Trade-off: under sustained renumbering output, replies can keep being overtaken, so
   search refreshes when output pauses rather than showing stale rows (142.C8, B.66).

## Task 143 — DECCARA / DECSACE (v0.13.4; activated 2026-12-22)

**Goal.** Kitty's extended DECCARA. Branch `task-143/deccara-decsace`, cut from Task 142's
branch (`ffcef167`). The original stub follows; the activation sections after it supersede it
where they differ (DA1 28: R143.9).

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

### Sources and observed behaviour (Task 143, 2026-12-22)

DECCARA, DECSACE and DECRQSS for DECSACE are DEC sequences: VT510 (`DECCARA.html`,
`DECSACE.html`, `DECSTR.html`), DEC STD 070 as quoted in xterm, and xterm 415 (`screen.c`
`xtermParseRect`, `validRect`, `ScrnMarkRectangle`; `charproc.c` `CASE_DECCARA`,
`CASE_DECSACE`, `ReallyReset`; `misc.c` DECRQSS) break every tie. kitty's page
(<https://sw.kovidgoyal.net/kitty/deccara/>) adds only that every SGR attribute works; kitty
0.51.1 was read for behaviour only (clean room).

- X1. Pt;Pl;Pb;Pr are 1-based; absent or 0 means the default (1, 1, last row, last column).
  Values past the page are clamped to it (VT510). Under DECOM rows are relative to the top
  margin and clamped to the top/bottom margins, and columns to the left/right margins (xterm
  `limitedParseRow` / `limitedParseCol`). After clamping, `Pt > Pb` or `Pl > Pr` does nothing.
- X2. Rectangle (DECSACE 2): rows Pt..Pb, columns Pl..Pr on each. Cells where nothing was
  drawn are first made blanks, then changed.
- X3. Stream (DECSACE 0, 1, default): the first row from Pl to the last column of the screen,
  middle rows whole, the last row from column 1 to Pr; one row is Pl..Pr. Margins do not
  limit the wrap. Only cells where a character was drawn change (DEC STD 070, quoted in xterm).
- X4. The attributes apply in order, cumulatively. VT510: absent Pm means 0 (kitty agrees;
  xterm applies nothing). xterm accepts 0 1 4 5 7 8 22 24 25 27 28 and leaves colours alone;
  kitty accepts every SGR it supports, colours and colon forms included. SGR 0 leaves the
  hyperlink alone in both.
- X5. The cursor and the current SGR rendition do not change (VT510).
- X6. DECSACE: only 2 selects the rectangle. RIS resets it to stream; DECSTR does not (VT510
  Table 5-9 does not list it; xterm resets it only in the RIS branch). kitty also resets it on
  DECSTR.
- X7. DECRQSS `*x`: xterm replies with the stored value (`1$r2*x` for rectangle); kitty replies
  `1` for rectangle and `0` for stream.
- X8. xterm keeps at most `NPARAM` = 30 parameters (`ptyx.h`). Past that, `;` and `:` add none
  (`CASE_ESC_SEMI`, `CASE_ESC_COLON`), later digits are folded into the 30th value (clamped to
  `MAX_I_PARAM` = 65535), and the sequence still runs. kitty ignores a CSI with more than 256
  parameters whole.
- X9. DA1: xterm's 28 means "rectangular editing", the VT420 set (DECCRA, DECERA, DECFRA,
  DECSERA, DECCARA, DECRARA, DECSACE). kitty replies `?62;c` (no 28).

### Reconciliation against the code (Task 143, audit 143.0)

- `CSI … $ r` and `CSI … * x` are unrouted (`csi_dispatch.rs`; `dollar()` routes only `p`,
  `Star` has no group). Pinned by `csi_deccara_dollar_r_is_not_decstbm` and
  `csi_1_star_x_decsace_is_not_decreqtparm` (`tests/csi_dispatch_matrix.rs`).
- Rows are sparse: "trailing default-blank cells are not allocated" (`row.rs`); visible rows
  are always `Live`; mutators go through `ensure_live` and set `row.dirty`, which re-flattens
  the row, and the epoch follows from the merge (no explicit bump). No in-place tag mutator
  exists; `Cell` fields are private.
- A wide glyph draws with its head's tag (flatten skips continuations, which carry the default
  tag). A text-sizing block draws each of its rows with that row's `dx == 0` cell's tag, and
  every row of a block draws its own slice (`block_glyphs.rs`). No invariant requires one tag
  per glyph or per block.
- DECOM, DECLRMM and the margins are `Buffer` fields (`decom_enabled`, `declrmm_enabled`,
  `scroll_region_*`); `set_cursor_pos` is the model mapping. The pending-wrap state is kept by
  not calling `settle_wrap` / `set_cursor_pos`.
- `apply_sgr` (`terminal_handler/sgr.rs:163`) maps one SGR onto a `FormatTag`; its `Reset` is
  `FormatTag::default()`, which also clears `url` (OSC 8). SGR 8/28 are parsed and ignored
  (`sgr-8` is a not-planned stub).
- The CSI parser's only cap is the 64 KiB body (`MAX_CSI_BYTES`, `csi.rs`); there is no
  parameter-count cap, so one sequence can carry about 32,000 SGR values.
- DECRQSS answers `m`, `r`, `SP q`, `"p` (`dcs.rs`), else `0$r`. DA1 is the literal
  `?65;1;2;4;6;17;18;22c` (`reports.rs`); no other VT420 rectangle operation exists.
- `TerminalHandler::reset` destructures every field, so the new field must be classified.

### Rulings (Task 143, 2026-12-22)

Standing rule (orchestrator): these are DEC/xterm sequences, so xterm, VT510 and DEC STD 070
win every disagreement with kitty; each kitty difference is listed as a known divergence in
`KITTY_PROTOCOL_REFERENCE.md` and the VT reference.

- **R143.1 (spec): coordinates** as X1, including DECOM with DECLRMM margins and clamping to
  the margins under DECOM (xterm). A default corner under DECOM is the corner of the origin area (VT510:
  default line 1, column 1); xterm's `xtermParseRect` passes its default through the DECOM
  offset a second time (a default top lands at 2 × top margin + 1), which is not copied (a
  known difference from xterm). `Pl > Pr` changes nothing in both extents (VT510, xterm
  `validRect`). Differs from kitty, which has no left/right margins and does
  not clamp rows to the bottom margin.
- **R143.2 (spec): extents** as X2 and X3. The visible screen of the active buffer only (the
  alternate screen when it is active); never scrollback.
- **R143.3 (orchestrator, standing rule): "nothing drawn".** A column at or past the row's
  stored cell count is "nothing drawn" (rows store no trailing default blanks). Stream mode
  skips those columns; rectangle mode first stores default blanks up to the rectangle's right
  edge, then changes them. A stored blank that came from padding (a write after a cursor jump)
  counts as drawn, where xterm would count it as not drawn: listed as a known approximation.
  Differs from kitty, which changes every cell in stream mode.
- **R143.4 (spec + kitty page): attributes.** Every SGR that `CSI m` accepts, with the same
  meaning, applied in order (X4); absent Pm and `CSI $ r` mean SGR 0 over the whole screen
  (VT510). SGR 0 resets every SGR-controlled field and keeps the OSC 8 hyperlink (xterm and
  kitty agree). SGR 8/28 do nothing, as for `CSI m`. Differs from xterm (which changes only
  bold, underline, blink, inverse and invisible) by the kitty extension, which is the point of
  the task.
- **R143.5 (spec): DECSACE.** 2 selects the rectangle; every other value, and the default,
  selects stream. One value per terminal (not per screen), kept across screen switches. RIS
  resets it to stream; DECSTR keeps it (VT510 Table 5-9, xterm). Differs from kitty (resets on
  DECSTR). Not part of XTSAVE (it is not a DEC private mode).
- **R143.6 (spec): DECRQSS `*x`** replies `1$r0*x` (stream) or `1$r2*x` (rectangle). A stored
  enum cannot tell 0 from 1; both restore stream. Differs from kitty (`1` for rectangle).
- **R143.7 (spec): no side effects.** The cursor, its pending-wrap state, the current SGR,
  text, images and placements are unchanged. The fg colour of kitty Unicode placeholder cells
  encodes an image id; DECCARA changes it like any other cell, as kitty does.
- **R143.8 (orchestrator, xterm X8): parameter cap.** `MAX_DECCARA_PARAMS` = 256 values in
  total (rectangle and attributes; `;` and `:` values counted alike). Values past the 256th
  are dropped and the sequence runs with the first 256, as xterm runs its truncated list. The
  cap is larger than xterm's 30 because the kitty extension's colon colours (`38:2::r:g:b`)
  would overrun 26 attribute values with a few colours. Freminal does not fold later digits
  into the last kept value: that is xterm parser state, not specified behaviour, and would make
  the kept value depend on bytes past the cap (listed as a known difference). Work per sequence
  is at most 256 SGR steps per cell over at most the screen's cells; the buffer remembers the
  last tag's result, so a run of equal tags costs one step per cell. Boundary tests at 256 and
  257 values and with a 64 KiB body.
- **R143.9 (orchestrator): DA1 28 is not advertised.** 28 means the whole VT420 rectangular
  set (X9); freminal implements DECCARA and DECSACE only, DECRARA is not planned, and a
  capability answer must be truthful. kitty does not advertise it either. This supersedes the
  stub's "advertise DA1 feature 28". What would make it true is 143.C1.
- **R143.10 (orchestrator): wide glyphs.** The head decides: a glyph changes, head and
  continuation alike, exactly when its head's column is in the extent (xterm changes per column
  and draws a wide glyph with its head's attributes; kitty also draws a wide glyph's text with
  its first cell's attributes). Keeps one tag per glyph.
- **R143.11 (orchestrator, Q143.1 (a)): text-sizing blocks, per row.** A block's row changes,
  all its cells alike, exactly when that row's leftmost block cell (`dx == 0`) is in the
  extent; rows of the block outside the extent keep their attributes. No spec covers blocks;
  this never touches a row outside the extent and is R143.10 applied per row. Tests cut a
  block vertically and horizontally in both extents, and the result holds through reflow.
- **R143.12 (orchestrator): stored blanks are bounded.** Rectangle mode stores default blanks
  only up to the rectangle's right edge, which is at most the screen width, and only on rows
  of the visible window: a row never grows past the screen width, and no scrollback row is
  touched. A test runs a full-screen rectangle on an empty screen and checks every row's stored
  length is at most the screen width.

### Cleanup entries (Task 143)

- **143.C1 — what would make DA1 28 true.**
  - **Surface:** activation (R143.9).
  - **Impact:** programs that test DA1 28 do not use DECCARA; nothing breaks today.
  - **Scope of fix:** DECCRA (`CSI … $ v`), DECERA (`$ z`), DECFRA (`$ x`), DECSERA (`$ {`)
    and DECRARA (`$ t`, not planned today) in the buffer, parser, docs and fuzzing; then 28 in
    the DA1 reply and its pinned tests.
  - **Approach:** reuse this task's rectangle resolution (R143.1) and extent walker; DECFRA and
    DECERA follow xterm's `ScrnFillRectangle` / `ScrnWipeRectangle`, including the wide-glyph
    repair at the edges.
  - **Verification:** each sequence's VT entry is `done`, and a DA1 test expects 28.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.54 (orchestrator, 2026-12-22).

- **143.C2 — narrowing erases a text-sizing block when its row stores blanks to the edge.**
  - **Surface:** 143.2 review (reflow test of R143.11); reproduced without DECCARA.
  - **Impact:** a row holding a block and stored non-default blanks out to the screen width
    (an erase with a coloured background, or a DECCARA rectangle) is split by a narrowing
    resize; the continuation row lands between the block's rows, and the resize rule that
    blanks a block not kept whole erases it. Repro: 10×5, row 0 `ab` + a 2×2 block (scale 2,
    width 1) at columns 2–3 + `cd`, row 1 `ef`; red background, cursor to column 6, ECH 4;
    resize to 8 columns: the block's cells go blank. Without the erase the block survives.
  - **Scope of fix:** `freminal-buffer` reflow (`multicell/resize.rs` and the row split), or
    the treatment of trailing coloured blanks when a row is rewrapped.
  - **Approach:** decide whether trailing blanks past the new width may be dropped (or carried
    without splitting a block's rows) on rewrap; check kitty's rewrap of trailing coloured
    blanks for behaviour.
  - **Verification:** the repro keeps its block through the narrowing.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.55 (orchestrator, 2026-12-22).

- **143.C3 — the kitty-protocols summary said "Works" for DECCARA.** PR #705 review. The
  legend reserves "Works" for following the kitty specification, and the section lists
  differences from kitty. **Fix:** "Works with limits". **Status:** fixed (PR #705 round).
- **143.C4 — "empty cells after the last character" overstated what a stream skips.** PR #705
  review. A stream skips columns past the last written cell; written blanks (an erase with a
  background colour) change. **Fix:** wording in `docs/kitty-protocols.md`, `csi-deccara.toml`
  and `KITTY_PROTOCOL_REFERENCE.md`. **Status:** fixed (PR #705 round).
- **143.C5 — `assert_block(&buf, true, false)` positional bools in `attributes_tests.rs`.** PR
  #705 review (`state-representation`). **Fix:** a named expectation struct at every call site.
  **Status:** fixed (PR #705 round).
- **143.C6 — return structured damage from `change_attributes` / `change_tags`.** PR #705
  review. **Declined:** the neighbouring `Buffer` mutators report damage through the row dirty
  flags and row epochs and return `()`: `erase_chars` and `erase_display` (`erase.rs`),
  `screen_alignment_test` (DECALN) and `insert_lines` / `delete_chars` (`lines.rs`),
  `scroll_region_up_n` (`scroll.rs`). `change_attributes` follows that convention, and its
  rows are re-flattened through the same dirty/epoch path. **Status:** declined (consistent
  with the existing convention).
- **143.C7 — an unknown colour type inside DECCARA dropped the rest of the attributes.** PR #705
  review: `CSI 1;1;2;2;1;38;9;4$r` applied Bold only, against the parser's own contract
  ("the rest still apply"). R143.4 adopts `CSI m`'s attributes but never ruled on its stop
  rule; xterm breaks the tie: its `CSI m` consumes only the `38`/`48` and the type value for an
  unknown type and continues (`parse_extended_colors`), and its DECCARA treats every value
  independently. **Fix:** a named mode on the shared SGR parser; DECCARA skips only the
  rejected colour (semicolon form: the code and its type; colon form: the segment), `CSI m`
  keeps stopping. Regression tests for `1;38;9;4`, `48`, colon form. A skipped colour logs at
  debug level, since one DECCARA can carry over a hundred (`CSI m` warns once and stops).
  **Status:** fixed (PR #705 round).
- **143.C9 — freminal's `CSI m` stops at an unknown 38/48 colour type; xterm carries on.**
  Found while ruling 143.C7. `CSI 1;38;9;4 m` drops the underline; xterm 415's
  `parse_extended_colors` (`charproc.c`) consumes only the code and the type value for an
  unknown type (`need = 0`, `next = item`) and the SGR loop continues. Pre-existing, outside
  this task. **Approach:** pass the skip mode 143.C7 added to the SGR parser at `CSI m`'s call
  (a one-line change) and invert its tests. **Status:** scheduled to `FUTURE_PLANS.md` B.68
  (orchestrator, 2026-12-23).
- **143.C8 — the fuzz oracle did not check the stored extent.** PR #705 review: a rectangle
  result missing its padding or rows, or a stream result storing undrawn blanks, passed.
  **Fix:** exact stored-length and row-count checks, with negative tests each way.
  **Status:** fixed (PR #705 round).

### Design (Task 143)

- **Types.** `AttributeChangeExtent { Stream, Rectangle }` in
  `freminal-common/src/buffer_states/` (crosses the parser, handler and buffer). New
  `TerminalOutput` variants: `ChangeAttributesInRectangle { area: RectangleParams, attributes:
  Vec<SelectGraphicRendition> }` (raw 1-based values, `None` for absent or 0) and
  `SelectAttributeChangeExtent(AttributeChangeExtent)`.
- **Buffer.** `Buffer::change_attributes(area, extent, &mut dyn FnMut(&mut FormatTag))`
  resolves the area (R143.1), walks the extent (R143.2, R143.3), applies R143.10 and R143.11,
  remembers the last tag's result, and marks only changed rows dirty. `Row` gains one in-place
  tag primitive over a column range (`pub(crate)`), with an enum choosing whether undrawn
  columns are stored first.
- **Handler.** A `attribute_change_extent` field (reset table: RIS only), the DECRQSS arm, and
  a DECCARA attribute function that is `apply_sgr` except that SGR 0 keeps `url`.
- **Damage.** Row-bounded through the existing row epochs (BOUNDABLE-NOW; no new trigger).
- **Work per input byte (`freminal-trust-boundary`, orchestrator request in 143.7).** The
  adversarial review measured 16.6 ms for one 256-value DECCARA (`1;22` alternating) on a
  300×100 screen with a distinct tag in every cell. Compared with callgrind Ir (release build,
  `TerminalState::handle_incoming_data` on that screen, the operation only; CPU pressure ruled
  out timed runs, 2026-12-22):

  | Operation                           | Bytes   | Ir          | Ir per byte |
  | ----------------------------------- | ------- | ----------- | ----------- |
  | DECALN (`ESC # 8`)                  | 3       | 3,000,170   | 1,000,057   |
  | DECCARA rectangle, one attribute    | 23      | 6,346,258   | 275,924     |
  | DECCARA rectangle, 252 `1;22`       | 650     | 146,702,129 | 225,696     |
  | ED 2 with a background (`44m 2J`)   | 9       | 837,324     | 93,036      |
  | DECCARA rectangle, bench mix (256)  | 739     | 52,917,245  | 71,607      |
  | Text plus SGR per cell, full screen | 347,104 | 138,001,189 | 398         |

  DECCARA's worst cost per byte is 2.4× ED 2 and a quarter of DECALN, so it is within the
  order of magnitude of the whole-screen operations a program can already send, and not a new
  worst case: a stream of DECALNs costs more per byte. The per-cell walk dominates, not the
  parameter count (the one-attribute form costs more per byte than the 256-value one).
  Writing the same effect as text is ~570× cheaper per byte, as any plain write is. No change
  made; deduplicating the attribute list up front stays an option if a cheaper DECCARA is
  wanted later.

### Subtasks (Task 143)

#### 143.0 — Audit (READ-ONLY)

**Done (2026-12-22).** Folded into the reconciliation above.

#### 143.1 — Types

- **Scope:** `freminal-common/src/buffer_states/` (new `attribute_change_extent.rs`, its
  `mod` line), `terminal_output.rs` (two variants and `Display`).
- **Tests:** `Display` of both variants; the enum's `from_param` (2 → rectangle, else stream).

#### 143.2 — Buffer: change attributes over an extent

**Done (2026-12-22).** `Row::change_tags` (`UndrawnColumns::{Skip, StoreBlanks}`),
`Cell::tag_mut`, `Buffer::change_attributes` with a one-entry memo; 50 tests; break-checks in a
scratch copy (continuation propagation, `dx != 0` block cells, lone continuations, the dirty
flag). Review: `Pl > Pr` in a multi-row stream changed to a no-op (VT510, xterm `validRect`).
Rectangle mode on a young screen adds only the rows it needs. 143.C2 found here.

- **Scope:** `freminal-buffer/src/row.rs` (the tag primitive), `freminal-buffer/src/cell.rs`
  (`pub(crate) fn set_tag`), a new `freminal-buffer/src/buffer/attributes.rs` and
  `attributes_tests.rs`, registered in `buffer/mod.rs`.
- **Tests:** defaults; clamping past the page; DECOM with and without DECLRMM; invalid
  rectangles; rectangle and stream shapes (one row, two rows, many rows, Pl > Pr on different
  rows in stream); stream skips undrawn columns, rectangle stores them, and a full-screen
  rectangle on an empty screen stores at most the screen width per row (R143.12); wide glyphs
  cut at each edge (R143.10); blocks cut vertically and horizontally in both extents, then
  reflowed (R143.11); cursor, pending wrap, text
  and placements unchanged; the alternate screen; with scrollback present (window rows only);
  only touched rows re-flatten (epochs of other rows unchanged); the memo gives the same result
  as no memo.

#### 143.3 — Emulator: parse, dispatch, handler, DECRQSS, reset

**Done (2026-12-22).** `csi_commands/deccara.rs` (`MAX_DECCARA_PARAMS`, cut before the 257th
value; attributes through the SGR parser, rejected values dropped; a non-numeric rectangle
value emits `Invalid`), `csi_commands/decsace.rs` (an overflowing all-digit value selects the
stream, as xterm clamps it to 65535), `$ r` and `* x` routes, the handler field (RIS only),
`apply_deccara_sgr` (SGR 0 keeps the hyperlink), DECRQSS `*x`, `tests/deccara.rs`. Break-check
of the cap in a scratch copy: both off-by-one directions fail the 256/257 tests.

- **Scope:** new `csi_commands/deccara.rs` and `csi_commands/decsace.rs`, `csi_commands/mod.rs`,
  `csi_dispatch.rs` (routes and doc table), `terminal_handler/mod.rs` (field and output arms),
  `terminal_handler/sgr.rs` (the DECCARA attribute function), `terminal_handler/reset.rs`,
  `terminal_handler/dcs.rs` (`*x`, and `*` in the selector log allow-list),
  `tests/csi_dispatch_matrix.rs`.
- **Tests:** parse (defaults, colon forms, 38/48/58 both forms, empty Pm, `CSI $ r`); the cap
  at 256 and 257 values and a 64 KiB body; DECSACE values 0, 1, 2, 3, absent; matrix rows;
  handler end to end (bg over a rectangle and a stream; SGR 0 keeps a hyperlink; current SGR
  and cursor unchanged); DECRQSS both values; RIS resets, DECSTR keeps; DA1 unchanged.

#### 143.4 — Fuzz coverage

**Done (2026-12-22).** `multicell_ops` extended op 2 `ChangeAttributes` (corners absent, 0 or
1–29; both extents; Reset, bold or a background) with an oracle (text and geometry unchanged,
rows outside the band and columns outside the extent keep their tags, wide-glyph halves agree,
padding bounded per R143.12); one golden line added, no committed input re-decoded; seeds for
`multicell_ops` and `terminal_state`; `ansi.dict` entries. Replay clean; `multicell_ops` 300 s
(213,270 runs) and `terminal_state` 300 s sandboxed (43,061 runs), no crash. Break-check: a
stray change outside the extent fails the new seed. B.45 stays with Tasks 193 and 220: DECCARA
renumbers no rows.

- **Scope:** `fuzz/src/multicell_ops/` (extended op 2, `ChangeAttributes`, with an oracle that
  cells outside the extent and all text are unchanged), seeds, `fuzz/dict/ansi.dict`
  (`$r`, `*x`), a `terminal_state` seed. A new seed adds one golden line; no committed input
  may change what it decodes to (R142.6).
- **Runs:** `fuzz-replay`; `multicell_ops` 300 s; `terminal_state` 300 s sandboxed.

#### 143.5 — Benchmarks

**Done (2026-12-22).** `bench_change_attributes/{rectangle_full_screen,
rectangle_full_screen_mixed_tags, stream_full_screen, one_row}` (`buffer_row_bench.rs`) and
`bench_handle_deccara/{full_screen_one_attribute, max_params}` (`buffer_benches.rs`; the
256-value case is mostly parse cost, so it sits with the emulator benches rather than the
buffer group). Existing regression IDs `bench_parse_sgr_heavy` and `bench_parse_cup_writes`
unchanged. Callgrind Ir against `main` is run by the orchestrator.

- New IDs in a `bench_change_attributes` group (`buffer_row_bench.rs`): rectangle full screen,
  stream full screen, one row, and 256 attributes. Parser IDs `bench_parse_sgr_heavy` and
  `bench_parse_cup_writes` (new dispatch arms). Callgrind Ir for the maintainer to run against
  `main`. `Cell` and `Row` sizes unchanged.

#### 143.6 — Reference data and docs

**Done (2026-12-22).** `csi-deccara` and `csi-decsace` are `done` with the xterm and kitty
differences, `dcs-decrqss` lists `* x`, coverage and gaps regenerated, the stale DECRARA note
updated; `KITTY_PROTOCOL_REFERENCE.md` DECCARA section and roadmap row;
`docs/kitty-protocols.md`; `changelog.d/deccara.toml`. Review added two xterm differences found
in xterm 415's `ScrnMarkRectangle`: xterm's DECCARA takes only SGR 0, 1, 4, 5, 7, 8 and their
resets, and its SGR 0 leaves colours; and DECRQSS `* x` reports 0 after `CSI 1 * x`, where xterm
echoes 1.

- `csi-deccara`, `csi-decsace` to `done` (divergences in the description and internal notes),
  `dcs-decrqss` (the `*x` selector), coverage and gaps regenerated;
  `KITTY_PROTOCOL_REFERENCE.md` DECCARA section with the differences (R143.1, R143.3, R143.5,
  R143.6, R143.8) and its roadmap row; `docs/kitty-protocols.md`; a `changelog.d/` fragment.

#### 143.7 — Reviews and gates

**Done (2026-12-22).** Spec-conformance and adversarial reviews; no blocking finding. Fixed:
an overflowing rectangle value is clamped to the screen (was `Invalid`); the empty-attribute
doc (no change, rectangle still stores blanks, as xterm); a test that a no-op change leaves
rows clean; the memo keys on the rendition, not the span (exhaustive destructure);
`Row::change_tags` returns nothing; a double-width-row test (storage columns, as xterm); the
fuzz oracle's wide-glyph rule (a continuation may change when its head changed or its head is
in the extent), block, and DECOM column checks, and the driver's Reset; `bench_handle_deccara/
max_params_mixed_tags`; docs (absent `Pm`, SGR 8/28, kitty's multi-row `Pl > Pr`, stored blanks
left of the rectangle, DECRQSS echo, the user example, margin citation). Work per input byte
recorded under Design. Gates all pass, `nix build .#freminal`, `fuzz-replay`.
Re-review of the fix round: the fuzz oracle is now exact (each cell's deciding column, the
head's or the block row's `dx == 0`, decides; an in-extent cell must equal the choice applied
to its old tag, others unchanged); it exposed an oracle false positive (a multi-row stream with
`Pl > Pr`), fixed with a unit test; a DECOM test with every corner at `usize::MAX`; doc wording.

- A spec-conformance review and an adversarial review; every finding fixed or numbered.
- The full gate list.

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

| Mode             | Base        | New         | Change |
| ---------------- | ----------- | ----------- | ------ |
| `ascii`          | 284,666,901 | 285,466,906 | +0.28% |
| `sgr`            | 243,085,050 | 245,585,055 | +1.03% |
| `osc_hyperlinks` | 52,621,851  | 52,911,856  | +0.55% |
| `osc_prompts`    | 107,815,766 | 108,625,771 | +0.75% |
| `osc_colors`     | 53,429,602  | 54,599,607  | +2.19% |
| `snapshot`       | 9,888,808   | 9,901,208   | +0.13% |
| `osc21_mixed`    | 18,232,910  | 31,397,363  | target |
| `csi_hash`       | 35,008,844  | 42,221,885  | target |

- **`osc_colors` (+2.19%):** about 78 Ir per OSC sequence. `set_setting` and `reset_dynamic`
  resolve the four content colours before and after a change, so a write that changes nothing
  keeps the cached `Arc`. The shared `Skipped::log` adds an out-of-line call, and the rest is
  inlining shuffle. It is under the 5% stop.
- **Target modes:** `osc21_mixed` and `csi_hash` were dropped or unrouted in the base, so their
  rise is the new work.

Renderer, callgrind over one criterion `--test` pass of the same bench binary (Ir in the named
function):

| Function                     | Base        | New         | Change |
| ---------------------------- | ----------- | ----------- | ------ |
| `build_background_instances` | 12,985,084  | 12,975,509  | -0.07% |
| `build_foreground_instances` | 189,564,567 | 189,747,647 | +0.10% |
| `evaluate_frame_dirty_state` | 2,369       | 2,380       | +0.46% |
| `decide_frame_damage`        | 866         | 870         | +0.46% |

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
  - **Done (orchestrator, merge of `main` at `1b878f00`).** Under Task 194 the pending-wrap
    cursor stays on the last column, where it is drawn, so `cursor_cell_colors` and
    `main_cursor_color` already read the drawn cell. The one test that pinned the old model is
    re-pinned as `a_dynamic_cursor_in_a_pending_wrap_reads_the_last_column_cell`; the doc comment
    is corrected.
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
- **144.C9 — "Reverse video" overstated the dynamic selection (PR #706 review).**
  - **Found:** the OSC 17, 19 and 21 entries said a dynamic selection draws in reverse video.
    That holds only when both selection colours are dynamic.
  - **Fix:** each entry now describes each component on its own: dynamic follows the cell, a set
    colour stays fixed, and the default is the theme colour.
  - **Verification:** `vt check`.
  - **Status:** fixed (`fix: 144.C9-C15`).
- **144.C10 — Table widths in the kitty reference (PR #706 review).**
  - **Found:** a review claim that three tables (the value, key and limit tables of the
    colour-control section) are unpadded.
  - **Status:** declined. Every row of each table has equal cell widths, in characters and in
    bytes, and `lint-markdown` passes.
- **144.C11 — Underscore emphasis in the activation questions (PR #706 review).**
  - **Status:** declined. The repository's `.markdownlint-cli2.yaml` sets no MD049, and the
    repository's own reviewer guidance asks for asterisks in this document (accepted on PR #704).
- **144.C12 — Unpadded benchmark tables in 144.11 (PR #706 review).**
  - **Found:** the two 144.11 tables had unequal cell widths. `lint-markdown` accepts them, but
    the repository's table rule requires padding.
  - **Fix:** padded; no measurement changed.
  - **Status:** fixed (`fix: 144.C9-C15`).
- **144.C13 — The frame-profiling diagnostic looked for the theme cursor colour (PR #706 review).**
  - **Found:** with a dynamic cursor, the `pane_buffers` diagnostic searched the decoration buffer
    for `theme.cursor`, but the cursor is drawn in `main_cursor_color`.
  - **Fix:** the diagnostic passes `main_cursor_color(snap)`.
  - **Verification:** `cargo build -p freminal` with default features and with
    `frame-profiling`, both warning-free. No test: the call sits in a `frame-profiling` block in
    the draw path, and `main_cursor_color` has its own tests.
  - **Status:** fixed (`fix: 144.C9-C15`).
- **144.C14 — The reply oracle accepted an impossible base64 length (PR #706 review).**
  - **Found:** `is_unpadded_base64` in `fuzz/src/color_control.rs` accepted a length of 1 mod 4,
    which no byte string encodes to (RFC 4648).
  - **Fix:** rejected, with a test (`unknown=A`, `unknown=AAAAA`). The bound fixture uses two
    fields so that it sits exactly at the bound with valid lengths.
  - **Status:** fixed (`fix: 144.C9-C15`).
- **144.C15 — A `bool` parameter in the string_caps fuzz helpers (PR #706 review).**
  - **Fix:** `Terminator::bytes` takes `StringFamily { Osc, Other }`. The bytes are unchanged; the
    pinned decode table passes unedited.
  - **Status:** fixed (`fix: 144.C9-C15`).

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
- **225.C3 — the Settings field split multi-word colour names (PR #714 review, thread
  5040379262).** `transparent_colors_from_text` split on whitespace, so editing the field turned
  a configured `dark slate gray@0.5` (a valid X11 name) into three entries. Fixed: the Settings
  form is one entry per line (a newline cannot occur in a colour spec); the TOML array is
  unchanged. Round-trip tests for multi-word names, `oklch(...)` with spaces, CRLF and blank
  lines, written failing first. Fixed in this task.
- **225.C4 — listed cells outside a below-background image blend (PR #714 review, thread
  5040379268).** Behaviour declined as a defect: R225.4 is per pane, as kitty is per OS window
  (`needs_layers`; `draw_cells_with_layers` blends every cell background once any layer is
  drawn), and the spec does not say what an uncovered cell composites over. The defect was the
  code comment and the user docs, which claimed exactly the listed opacity with no exception;
  both now state it, and a pixel test pins an uncovered listed cell blending while an image is in
  the pane (and replacing without one). Fixed in this task.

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
  5.3.20 and has not been tested. *Closed as not a bug* (R181.8, 2026-12-22): the cause is a
  bash built without readline (nixpkgs' plain `bash`, used by the dev shell), not bash 5.3;
  unpatched 5.3.0, 5.3 with all 20 official patches and `bashInteractive` 5.3p20 decode the
  brackets. See Task 181.4.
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

## Task 181 — Shell prompt after Reset Terminal (activated 2026-12-22, v0.13.4)

**Goal.** After "Reset Terminal" (Task 170.4), the shell's prompt is back on screen at once.
Added on 2026-12-13 (maintainer request) from the manual check of Task 170: today the action is
a plain RIS, so the screen is cleared with the cursor at the top left and the shell does not
know; the prompt only reappears after the next command finishes. WezTerm's `ResetTerminal`
behaves the same way.

**Sequencing (2026-12-21).** Lane E, after Task 145: its mechanism may be a shell-integration
hook, and running it after 145 keeps the shell scripts with one editor.

**Stub scope (kept).** Research how kitty and Ghostty bring the prompt back after their reset
actions, describing behaviour only (clean room). Choose the mechanism; it must not inject input
the user did not type, and must keep the reset itself a plain RIS in stream order. Tests for
whatever the PTY or shell-integration side does, and the docs.

**Added at activation (orchestrator, 2026-12-22).** 145.C13: bash 5.3 with `promptvars` off
prints the prompt wrap's `\[`/`\]` literally (see 145's cleanup entries). It is a bash script
change, so it rides with this task's script edits.

### 181 — Activation (2026-12-22)

Branch `task-181/prompt-after-reset` from `main` at `a7fccad7` (Task 145 merged).

#### 181 — What the other terminals do (read 2026-12-22)

- **kitty** (`clear_terminal reset active`, default `ctrl+shift+delete`; documentation, then
  its window code read for behaviour only, as tie-breaker): the reset clears the screen and
  scrollback, then restores the pty's termios to the state it had when the child was spawned.
  Nothing is sent to the child and no signal is raised, so kitty does not bring the prompt
  back either.
- **Ghostty** (`reset` action, documentation): "If you do this while in a shell, you may have
  to press enter after to get a new prompt." No redraw mechanism.
- **WezTerm** (`ResetTerminal`): as the stub says, the same as freminal today.

So no peer restores the prompt; freminal needs its own mechanism.

#### 181 — Mechanisms tried (2026-12-22, real shells under a pty)

Each shell was started interactively, `abc` typed at its prompt, then the probe run. bash 5.3.20,
zsh 5.9, fish 4.9.3 from the dev shell; bash 3.2.57 built locally.

| Probe                                         | bash 5.3   | bash 3.2 | zsh       | fish      |
| --------------------------------------------- | ---------- | -------- | --------- | --------- |
| Same-size `SIGWINCH` to the foreground group  | nothing    | redraws  | nothing   | nothing   |
| Real size change (one row or one column less) | nothing    | —        | redraws   | nothing   |
| Shell hook on `SIGWINCH` (integration-owned)  | deferred † | —        | redraws ‡ | redraws ‡ |

† A bash `trap … WINCH` runs only after the line is submitted, so bash cannot redraw from a
signal while readline waits. ‡ zsh `TRAPWINCH` with `zle reset-prompt`; fish a
`--on-signal WINCH` function with `commandline -f repaint`.

A size change is a resize the user did not make (the child redraws for a size the pane does
not have, and two quick changes can coalesce into none), and no signal reaches bash 5's line
editor, so **no signal-based mechanism covers the default shell**. Injecting a key (Ctrl-L, or
a private sequence bound with `bind -x`) is input the user did not type, which the stub rules
out.

**kitty's termios restore was tested too and must not be copied:** setting the pty back to its
spawn-time (canonical, echoing) mode while bash, zsh or fish waits at its prompt makes the tty
echo keys itself and hold them until Enter; the line editor stops working (Tab does not
complete) until the next prompt. That is exactly the situation this task is about.

#### 181 — The proposed mechanism: freminal puts the prompt back

The terminal already knows where the prompt is when shell integration (freminal's or another
emitter's OSC 133) has opened a prompt block that has not reached `C`. Reset Terminal then:

1. captures the rows from the open block's prompt-start row through the last row of the
   cursor's logical line, and the cursor's offset into them, provided the prompt-start row is
   on the visible screen;
2. feeds the reset bytes exactly as today (a plain RIS in stream order);
3. writes the captured rows back at the top of the cleared screen, puts the cursor at the same
   offset, and re-opens the prompt block with its key and phase, as if its `A` (and `B`) had
   just arrived there.

Nothing is written to the child and no signal is sent. The shell's line editor positions the
cursor with relative moves from where it believes the cursor is, and the cursor is at the same
place relative to the prompt text, so editing continues. With no open prompt block (no shell
integration, or a program running) the reset is exactly today's.

#### 181 — Premises checked against `main` (`a7fccad7`)

- **Reset Terminal is a plain RIS fed through the parser.** `reset_terminal` in
  `freminal/src/gui/pty.rs` feeds `RESET_TERMINAL_BYTES` (`CAN CAN ESC < ESC c`) to
  `TerminalEmulator::handle_incoming_data` on the PTY thread; a held pane is skipped. Holds.
- **RIS clears the OSC 133 state and the latch.** `TerminalHandler::full_reset` runs the
  `ResetKind::Hard` table; `full_reset_clears_ftcs_state` pins it, and
  `docs/shell-integration.md` and `docs/vt/concepts/osc-133-freminal.md` say a full reset (RIS
  or Reset Terminal) forgets that freminal's integration was seen. Holds; the restore must
  re-open the block itself.
- **Prompt phase is visible.** `FtcsState::{InPrompt, InCommand}` and the open block
  (`CommandBlock::is_open`, Task 145) give the phase and the prompt-start row. Holds.
- **145.C13 cut-off.** Built and GPG-checked bash 5.0, 5.1 and 5.2 (signatures from the bash
  maintainer's key in the GNU keyring). With `shopt -u promptvars`, 4.4.18, 5.0, 5.1 and 5.2.0
  decode `\[`/`\]`; 5.3.20 prints them. `${x@P}` agrees: on 5.3 it keeps `\[` with
  `promptvars` on or off, on 5.2.0 and earlier it strips it. The raw `\001`/`\002` form was
  shown zero-width on 4.4.18 and 5.3.20 and not on 3.2.57 in the 145 fix round. bash's
  `CHANGES` has no entry for the 5.3 change.
- **Hot paths.** The capture and restore run only on the user's Reset Terminal action; no
  parser, handler or buffer path that output reaches changes. No callgrind gate (the
  orchestrator's base `a7fccad7` is not needed); 181.6 confirms the diff stays off those
  paths.

#### 181 — Rulings (2026-12-22)

- **R181.1 — Q181.1: (a), freminal restores the open prompt's rows itself after Reset Terminal.**
  Maintainer ruling.
- **R181.2 — Q181.2: no termios reset.** Orchestrator ruling under the maintainer's delegation,
  as recommended.
- **R181.3 — Q181.3: no guessing without an open prompt block.** Orchestrator, as recommended.
- **R181.4 — Q181.4: from the prompt start through the cursor's wrapped line, only if the
  prompt start is on screen; cells only, no images.** Orchestrator, as recommended.
- **R181.5 — Q181.5: re-open the block with the same key and phase, no event.** Orchestrator, as
  recommended.
- **R181.6 — Q181.6: modes stay reset; documented.** Orchestrator, as recommended.
- **R181.7 — Q181.7: gate 145.C13 on `BASH_VERSINFO` 5.3 or later with `promptvars` off, after
  confirming unpatched 5.3.0 behaves as 5.3.20.** Orchestrator, as recommended.
- **R181.8 — Q181.8: withdraw 181.4; close 145.C13 as not a bug.** Orchestrator ruling,
  2026-12-22. The literal `\[`/`\]` comes from a bash built without readline, which is no
  interactive bash: unpatched 5.3.0, upstream 5.3 with all 20 official patches, and nixpkgs'
  `bashInteractive` 5.3p20 all decode them. R181.7's gate is therefore not implemented.
- **R181.9 — rows captured (amends R181.4).** Orchestrator ruling, 2026-12-22, on the 181.6
  adversarial review's finding that a multi-line command with the cursor moved back to its first
  line, or fish's completion pager, lost its lower rows (the shells redraw only lines they think
  changed). Capture from the prompt start through the furthest of: the end of the cursor's
  wrapped line, the `B` row, and the last non-blank row below the cursor, capped at the screen
  bottom. While no `C` has been seen, rows below the prompt start were drawn after `A` or were
  already visible; restoring rows the user could see beats dropping lines the shell will not
  redraw. The re-opened block's command-start row lies inside the restored rows (asserted by
  tests, not clamped). The pty premise check is extended to those two cases; a shell that still
  misbehaves is a stop, not a shell-specific workaround.

#### 181 — Premise check for R181.1 (2026-12-22)

Before implementation: bash 5.3.20, zsh 5.9 and fish 4.9.3 under a real pty, with `pyte`
modelling the screen. In each run the shell printed some output, a command was partly typed,
the screen was reset, the prompt rows were written back at the top with the cursor at the same
offset, editing continued, and the screen was compared with a run that had no reset. Cases:
editing in the middle of the line (left arrows, insert, Ctrl-A, right arrows), a 100-character
line wrapped over two rows then deleted back across the wrap, Tab completion, and a two-line
prompt (bash and zsh). All 11 matched the run without a reset. Negative controls: the cursor
one column off differed in 5 of 8 cases, and not restoring the rows differed in all 11. The
harness is `/tmp/opencode/t181/restore_premise.py` (scratch, not in the repo).

**Re-run for R181.9 (2026-12-22).** The first run's `bash` was the dev shell's readline-less
build, so its bash rows proved nothing about line editing; the re-run uses nixpkgs'
`bashInteractive` 5.3p20 with zsh 5.9 and fish 4.9.3, and captures per R181.9. Added cases: a
multi-line `for`/`do`/`done` command with the cursor moved back to its first line before the
reset, then edited and submitted; and fish with its completion pager open below the prompt, then
Tab, Tab, Enter, Enter. All 15 cases match the run without a reset at every step. With R181.4's
rows instead, the multi-line case differs on bash and zsh and the pager case on fish (the lower
rows stay blank). Harness: `/tmp/opencode/t181/restore_premise2.py` (scratch).

#### 181 — Questions

- **Q181.1 — Mechanism. MAINTAINER.** The stub says "the shell redraws its prompt"; the
  evidence above shows no shell-side mechanism reaches bash 5 without injecting input.
  - (a) freminal puts the prompt back (above): every shell with OSC 133, no child interaction.
  - (b) shell hooks on `SIGWINCH` (zsh, fish) plus nothing for bash 5: partial, and a signal to
    whatever runs in the foreground.
  - (c) leave it, document "press Enter" (kitty, Ghostty).

  *Recommendation:* (a). It is the only option that works for bash, it needs no script change
  and no signal, and it degrades to today's behaviour without shell integration.
- **Q181.2 — Restore the spawn-time termios as kitty does?** *Recommendation: no* (tested
  above: it breaks the line editor at a prompt). Not a maintainer choice.
- **Q181.3 — Without an open prompt block (no integration, or a command running), guess the
  prompt from the cursor row?** *Recommendation: no.* freminal does not guess what is on screen;
  the reset stays exactly today's, and the docs say the prompt comes back with shell
  integration.
- **Q181.4 — Which rows.** *Recommendation:* from the open block's prompt-start row through the
  last row of the logical line holding the cursor (wrapped continuation rows included), only if
  the prompt-start row is on the visible screen; otherwise nothing is restored. Cells are copied
  as they are (text, colours, wide glyphs, hyperlinks); images and kitty placements are not.
- **Q181.5 — The block after the restore.** *Recommendation:* re-open it at the restored
  prompt-start row with the same key and phase (`InPrompt` or `InCommand`), without emitting a
  prompt event. A `freminal-` key latches the pane as a received `A` would; Reset Terminal still
  forgets the latch for any other key, which only matters until the shell's next marker. This
  replays the existing rules rather than changing them (`freminal-shell-integration`'s stop
  condition on the latch is not reached).
- **Q181.6 — Modes the shell had set (bracketed paste, focus reporting, the kitty keyboard
  flags fish pushes).** RIS clears them and the shell sets them again at its next prompt.
  *Recommendation:* leave that to RIS, and say in the docs that until the next prompt a paste is
  not bracketed. Restoring modes would make Reset Terminal not a reset.
- **Q181.7 — 145.C13 gate.** *Recommendation:* the raw `\001`…`\002` wrap when `promptvars` is
  off and `BASH_VERSINFO` is 5.3 or later; the `\[…\]` form otherwise. A version gate rather than
  an `@P` probe: the probe tests a related but different behaviour. 181.4 confirms 5.3.0 behaves
  as 5.3.20.

- **Q181.8 — 181.4 after the C13 finding.** *Recommendation:* withdraw 181.4 and close 145.C13
  with the finding: no interactive bash with a line editor shows the problem, and a raw
  `\001`/`\002` wrap in a readline-less bash would print those bytes itself. The version gate
  of R181.7 would also have been wrong (it keys on 5.3, and the cause is the build).
  Orchestrator's call, since it changes R181.7.

#### 181 — Subtasks

Order: 181.1 → 181.2 → 181.3 → 181.5 → 181.6 (181.4 withdrawn, R181.8). If Q181.1 is (b) or (c), 181.1–181.3 are withdrawn and
re-planned, keeping their numbers.

##### 181.1 — Buffer: copy visible rows out and back in

- **Scope:** `freminal-buffer/src/buffer/row_restore.rs` (new module, declared in
  `freminal-buffer/src/buffer/mod.rs`), its tests in `row_restore_tests.rs`.
- **What:**
  - `pub struct CapturedRows` (rows of cells with their wrap flags, owned, no row numbers).
  - `Buffer::capture_visible_rows(&self, first: usize, last: usize) -> Option<CapturedRows>`
    (screen rows, inclusive; `None` when out of range).
  - `Buffer::restore_rows_at_top(&mut self, rows: &CapturedRows)` (writes them at screen rows
    `0..len`, clipped to the screen height, with the wrap flags; leaves the rest blank).
  - Width changes are out of scope: a capture is restored on the same buffer straight after
    RIS, which keeps the width unless DECCOLM restored a different one; then nothing is
    restored (`restore_rows_at_top` returns `RestoreOutcome::WidthChanged` without writing).
- **Tests (fail first):** plain text; SGR colours; a wide glyph and its continuation; a wrapped
  logical line over two rows keeps its wrap flag; a capture taller than the screen is clipped;
  a width mismatch writes nothing. The Task 207 wide-glyph check passes on every restored row.
- **Verification:** `cargo xtask test`; workspace clippy `-D warnings`.
- **Prohibitions:** no change to existing buffer operations; no `bool` parameters
  (`freminal-state-representation`); `conv2` for conversions.
- **Stop:** the buffer has no way to write a row's wrap flag without a new invariant (report).
- **Done** in `67d44f6f`. `full_reset` keeps the cluster table, so re-interning matters only for a
  restore into another buffer; it is tested that way. A text sizing block cut by the range or the
  screen height is blanked whole.

##### 181.2 — Handler: capture and re-open the prompt

- **Scope:** `freminal-terminal-emulator/src/terminal_handler/prompt_restore.rs` (new) and its
  tests; `freminal-terminal-emulator/src/terminal_handler/mod.rs` (module declaration);
  `TerminalEmulator` pass-throughs in `freminal-terminal-emulator/src/interface.rs` if
  `freminal` needs them.
- **What:**
  - `pub struct PromptRestore { rows: CapturedRows, cursor: (usize, usize), key: MarkerKey,
    phase: PromptPhase }`, `enum PromptPhase { Prompt, Command }`.
  - `TerminalHandler::capture_prompt_for_reset(&self) -> Option<PromptRestore>`: `Some` only
    when the innermost open block is in `InPrompt` or `InCommand`, its prompt-start row is on
    the visible screen, and the cursor is at or below it; rows per Q181.4.
  - `TerminalHandler::restore_prompt_after_reset(&mut self, restore: PromptRestore)`: restores
    the rows (181.1), moves the cursor, re-opens the block per Q181.5 without emitting events.
- **Tests (fail first):** no integration → `None`; a running command (`C` seen) → `None`; a
  prompt with typed text → rows, cursor and phase captured; a prompt whose start scrolled off
  → `None`; after RIS plus restore, a following `C`/`D` with the key closes the re-opened block
  with its status; a `freminal-` key re-latches, a foreign key does not.
- **Verification:** `cargo xtask test`; clippy; `nix develop .#fuzz --command cargo xtask
  fuzz-replay`.
- **Prohibitions:** no change to `full_reset` or to the OSC 133 marker handling; no new channel.
- **Stop:** re-opening a block needs a change to `CommandBlockLog`'s invariants (report).
- **Done** (commit below). The phase comes from the innermost open block, not `FtcsState`
  (one terminal-wide value with no row); the re-open reuses `mark_prompt_row`,
  `start_command_block` and `mark_command_start_row`. A pending-wrap cursor comes back on the
  last column: 181.C1, fixed after Task 194 merged.

##### 181.3 — Reset Terminal uses it

- **Scope:** `freminal/src/gui/pty.rs` (`reset_terminal` and its tests).
- **What:** `reset_terminal` captures before feeding `RESET_TERMINAL_BYTES` and restores after;
  a held pane is untouched as today; the doc comment says what is restored and why nothing is
  written to the child.
- **Tests (fail first):** a pane with A, B and typed `abc`, then Reset Terminal: row 0 shows the
  prompt and `abc`, the cursor is after `abc`, every input-reporting mode is at its default (the
  existing test still passes), and a following `C`, output, `D;0` make one block. With no
  integration the screen is blank with the cursor at the top left, as today.
- **Verification:** `cargo xtask test`; clippy; `cargo xtask check-windows`.
- **Prohibitions:** the reset bytes and their order do not change.
- **Stop:** the capture or restore needs the GUI thread (it must stay on the PTY thread).
- **Done** (commit below). `reset_terminal` gains the capture before and the restore after the
  reset bytes, through two thin `TerminalEmulator` pass-throughs; no other snapshot or damage
  signal needed setting (the restored rows are marked dirty), and a test builds a snapshot to
  prove it.

##### 181.4 — bash 5.3: the prompt wrap with `promptvars` off (145.C13) — withdrawn (R181.8)

- **Scope:** `shell-integration/bash/freminal-init.bash`; `freminal/src/shell_integration.rs`
  (version constant); `freminal/src/shell_integration/marker_tests.rs`.
- **What:** per Q181.7. When `promptvars` is off and bash is 5.3 or later, the A/B wrap is the
  raw form (real `\001`, ESC, `]133;<A|B>;aid=freminal-<pid>`, BEL, `\002`); otherwise today's
  `\[…\]` form. The strip removes both forms for any `freminal-<digits>` aid, so switching
  `promptvars` between prompts never leaves two wraps. Version marker v6 → v7 in the script and
  the constant. zsh and fish are exempt (bash-only behaviour).
- **Tests (fail first):** with `promptvars` off on 5.3, no `\[` or `\]` text from freminal in
  the output and the markers arrive; off → on → off leaves one wrap; a user prompt's own text is
  kept; bash 3.2.57, 4.4.18, 5.2 and 5.3 all pass the marker tests.
- **Manual check:** a pty run on 5.2 and 5.3 with a 40-character typed line: no early scroll.
  Build bash 5.3.0 (unpatched, GPG-checked) and confirm it behaves as 5.3.20.
- **Verification:** `cargo xtask test`; clippy; shellcheck; the marker tests under each bash.
- **Stop:** 5.3.0 differs from 5.3.20, or the raw form is not zero-width on 5.3 (report).
- **Held (2026-12-22): the stop fired, and the premise is wrong.** Unpatched 5.3.0 decodes
  `\[`/`\]` with `promptvars` off, and so does upstream 5.3 with all 20 official patches built
  from source (every patch GPG-checked). The literal brackets come from nixpkgs' plain `bash`
  5.3p20, which is built **without readline**; nixpkgs' `bashInteractive` 5.3p20 (with
  readline) decodes them like every other version. So 145.C13 is not a bash 5.3 change: it shows
  only in a bash with no line editor and `promptvars` off. The dev shell's `bash` is that
  readline-less build. See Q181.8.

##### 181.5 — Docs and changelog

- **Scope:** `docs/shell-integration.md`; `config_example.toml` (the `reset_terminal` binding
  comment); `changelog.d/` (one `added`/`changed` fragment for the prompt, one `fixed` for
  145.C13).
- **What:** Reset Terminal keeps the prompt and what you typed when shell integration is
  active; without it, press Enter. Until the next prompt a paste is not bracketed (Q181.6).
- **Verification:** `cargo xtask lint-markdown`; `cargo xtask changelog check`.
- **Done** (commit below). One `changed` fragment only (no 145.C13 fragment, R181.8); the
  latch sentences in `docs/shell-integration.md` and `docs/vt/concepts/osc-133-freminal.md` now
  say Reset Terminal with freminal's own prompt open keeps the pane latched.

##### 181.6 — Final gates and reviews

- Full gates per the lane brief; a spec-conformance review (RIS stays RIS in stream order;
  nothing written to the child) and an adversarial review of the branch; every finding fixed
  or a numbered `181.CN` entry. Fuzz decision (revised in review): the trigger is a user action,
  but everything the restore copies is shaped by output bytes, so `terminal_state` runs the
  Reset Terminal sequence (capture, reset bytes, restore) on seeds whose seed byte selects it,
  with its existing snapshot and command-block checks as the oracle; the new seed
  `osc133_open_prompt_then_reset_terminal` is shown to reach the restore. The selector (low two
  bits of the seed byte at 2 or 3) is set by no other committed seed or regression, so existing
  inputs keep their behaviour. 300 s run: 50,785 executions (cov 29913, ft 139078), no finding.

#### 181 — Cross-lane notes

- `freminal/src/gui/pty.rs` (181.3) is also near Task 199's teardown work (Lane B); expect a
  textual conflict at most.
- 181.1 adds a module to `freminal-buffer` while Lane A edits buffer operations; it touches no
  existing operation.
- Task 211 (Lane E, next) builds on the same prompt-block lookups as 181.2.

#### 181 — Cleanup entries

- **181.C1 — Pending-wrap cursor after the restore.** *Found:* 181.2 review. A prompt line that
  exactly fills the row leaves the cursor in the pending-wrap position (one past the last
  column); the restore puts it on the last column, because the buffer's cursor setters clamp to
  `width - 1` and nothing outside the buffer can set the pending-wrap state. *Impact:* rare
  (readline avoids that state at the right edge); the next printed character lands one column
  early. *Fix:* restore the pending-wrap state with the cursor. *Approach:* capture and restore
  it through the explicit pending-wrap cursor state Task 194 introduces. *Verification:* a
  `prompt_restore` test with a line that exactly fills the row. *Scheduled:* Task 181, after
  `main` (with Task 194's pending-wrap state) is merged into this branch; until then documented
  on `restore_prompt_after_reset`. (Orchestrator ruling 2026-12-22: 194 merges before 181, so it
  cannot fix code only this branch has.)
  **Fixed** (2026-12-22, after `main` with Task 194 was merged in at `366952a0`). In 194's model
  the cursor stays on the last column with `WrapState::Pending`; the capture now records the
  wrap state and the restore puts it back after placing the cursor, so the next character wraps
  as it would have. Tests: a full row (normal and double-width) comes back `Pending` and the next
  character starts a continuation row; a short line comes back `Settled`. Review note kept, not
  changed: the auto-wrap mode after the restore is the reset's (on), documented on
  `restore_prompt_after_reset`.
- **181.C2 — `capture_visible_rows` sized its copy before checking the range.** *Found:* PR #698
  review (CodeRabbit). Both vectors were allocated from `last - first + 1` before any row was
  checked against the screen, so `(0, usize::MAX)` overflowed (a panic in debug, a wrap in
  release) and `(0, usize::MAX / 2)` asked for a huge allocation before returning `None`.
  *Impact:* public buffer API only; the handler's capture passes rows that exist on screen.
  *Fix:* reject `last >= height` with `first > last`, before allocating. *Verification:*
  `an_oversized_range_captures_nothing_without_allocating` (panicked with overflow before the
  fix), `a_range_ending_on_the_last_screen_row_still_captures`. **Fixed** (commit below).
- **181.C3 — `restore_rows_at_top` could tear a text sizing block already on screen.** *Found:*
  PR #698 review (CodeRabbit). Only the incoming rows' blocks were reconciled, so a block taller
  than the replaced rows kept its lower rows with no origin ("a block is stored whole or not at
  all"). *Impact:* public buffer API only: Reset Terminal restores into the single fresh row RIS
  leaves, and the `terminal_state` fuzz target does the same, so neither reaches it; the
  `multicell_ops` oracle checks whole blocks but never calls the restore, and
  `debug_assert_invariants` does not check it. *Fix:* erase every tall block touching the
  replaced rows first, with the helper ED 2 uses (`erase_blocks_in_screen_rows`). *Verification:*
  `restoring_over_the_top_of_a_block_erases_the_rest_of_it` (failed before the fix),
  `a_block_wholly_below_the_restored_rows_is_untouched`,
  `a_block_wholly_inside_the_restored_rows_is_replaced`. No fuzz change: the paths that can
  reach the method in production are fuzzed; the API contract is pinned by these tests.
  **Fixed** (commit below).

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

### Activation (Task 193, 2026-12-22)

Branch `task-193/table-reclamation`, cut from Task 143's branch (`5589ce09`). The sections
below supersede the stub where they differ.

#### Where a cluster id lives (survey, 2026-12-22)

Owner: one `ClusterTable` per `Buffer` (`buffer/mod.rs`, `clusters()` / `clusters_mut()`).
Both screens share it, and RIS keeps it. Ids are `ClusterId(u32)`: the low 29 bits are the
index and the top 3 bits are the natural width. The entry cap is 65,536, so only 16 index bits
are ever used. A block's text is a `TChar::Cluster` in the `dx == 0` cell of each of its rows.
Holders, by kind:

- **Roots, which the sweep must scan:**
  - the live rows: `Live` cells, and `CompactRow::chars`, which is in memory as a
    `Vec<TChar>`;
  - compressed blocks (`Buffer.blocks`), which have no id summary today;
  - the parked screens (`parked_primary` / `parked_alternate`: rows and blocks);
  - `TerminalHandler::last_graphic_char`, which is REP's character, survives every cell, and
    lives in the emulator, not the buffer.
  - Not roots: `SavedCursor`, marks, command blocks, placements, the image store and the
    reflow log carry no `TChar`. Unscroll moves `Row`s and keeps no store of its own.
- **Caches that keep ids across snapshots and compare them as raw values:**
  - `previous_visible_snap`, `stashed_visible_snap_other_buffer`, `merge_cache`,
    `multicells_cache` and the per-row `RowCacheEntry`;
  - row-epoch bumps (`TChar ==` on raw ids);
  - the GUI's `last_rendered_visible`, compared `!=` with each new snapshot's `visible_chars`
    (`frame_dirty.rs`). A hidden pane may keep it for hours.
- **Paired holders, which resolve through their own view:**
  - published snapshots (`TerminalSnapshot.clusters`);
  - the search corpus (`cached_full_buffer` and its `clusters`).
  - The shaping caches hash the text, not the id.
- **The threat.** The views are copy-on-write, so a held snapshot keeps resolving its own
  cells whatever the table does later. The danger is raw-id equality across time: a reused
  raw id compares equal to an older holder's id and hides a change.

#### Design (R193.1, R193.2 ruled)

- **Raw ids are never reissued; storage slots are.**
  - `ClusterId` becomes 3 width bits, 13 generation bits and 16 index bits. Every id of a
    65,536-entry table fits.
  - Freeing a slot bumps its generation. A reused slot therefore issues a raw id that no
    holder has ever seen.
  - A slot whose generation is exhausted (after 8,191 reuses) is retired and never reused.
    That takes about 5 × 10⁸ reuses per table before the entry cap could bind again.
  - Resolution checks the generation. A stale id resolves to `None` (shown as U+FFFD), never
    to another entry's text.
- **No snapshot epoch.** Copy-on-write already keeps every published view correct, and raw-id
  uniqueness keeps every raw comparison (epochs, the snapshot caches,
  `last_rendered_visible`) exact. The GUI needs no change and no acknowledgement path.
- **Sweep: mark and free, on the PTY thread.**
  - The sweep runs in one call, with nothing else running, so a cell copy cannot move an id
    out of the scanned region.
  - It marks the slot of every id in the roots above into a reusable 65,536-bit set (8 KiB),
    then frees every occupied slot that is unmarked. Marks are per slot, which is
    conservative: a stale id in a root keeps its slot's current entry alive until the next
    sweep. Freeing removes the dedup map entry,
    subtracts the slot's bytes from the budget it was counted in (cluster or block text),
    bumps the generation and puts the slot on a FIFO free list.
  - Interning takes a slot from the free list before it appends one. That is the cluster
    intern path only, never a per-cell cost.
  - Compressed blocks: at compression time each block records the sorted, deduplicated ids
    it holds (`None` when it holds none, which is nearly every block). The sweep reads the
    summary and never decompresses. A block's rows cannot change while it is compressed:
    touching a block decompresses it and removes it.
- **When the sweep runs (R193.2, amended by R193.6).** On the idle tick, after compaction and
  compression, when one budget is under pressure and has grown since the last sweep, or when
  anything was refused since the last sweep. A per-call backstop covers a flood that never
  lets the idle tick fire: a constant-time check of the refusal count against a backoff
  threshold, after each `handle_incoming_data` call and after resumed deferred output.

#### Rulings (Task 193)

- **R193.1 (orchestrator, 2026-12-22): generation bits in the id (above).**
  - Rejected: a snapshot epoch with a GUI acknowledgement, like `ReflowApplied`, holding
    freed slots in quarantine until every pane acknowledges. Hidden panes and withheld
    frames stall it, and it adds an `InputEvent` and GUI state.
  - Rejected: quarantine on view liveness (`Weak` of the entries vector). The GUI's
    `last_rendered_visible` carries no view, and a hidden pane holds one indefinitely.
  - **No index is lost.** `MAX_CLUSTER_TABLE_ENTRIES` is `1 << 16` (65,536), and both
    `intern` and `intern_multicell` refuse once `entries.len()` reaches it. The largest index
    ever issued is therefore 65,535, which fits 16 bits.
  - **Raw ids never leave the process.** Checked 2026-12-22. The only serialisation is
    `CompactRow`'s byte form (`compact_row.rs`, `TCHAR_TAG_CLUSTER`), and it is read and
    written only in memory: compressed scrollback blocks, and the fuzz targets. FREC
    recordings hold PTY bytes and topology. Layouts hold no cells. `site-data` (xtask) does
    not name `TChar` or `ClusterId`.
  - Required tests:
    - a stale id resolves to U+FFFD, never to another entry's text;
    - retirement on an exhausted generation is exercised, through a lower generation
      ceiling injected under `cfg(test)`.
- **R193.2 (orchestrator, 2026-12-22): pressure-triggered, with the post-batch backstop.** The
  backstop is a constant-time check per batch, never per cell, and it is covered by the
  write-path benchmarks (`bench_cluster_text`, `bench_flood_pipeline`).
  - The trigger, as amended by R193.6:
    - **Pressure:** for one budget (entries, cluster bytes or block-text bytes), at least half
      of that budget in use and growth since the last sweep of at least 1/16 of that same
      budget.
    - **Idle tick:** sweeps on pressure, or on any refusal since the last sweep.
    - **Backstop:** sweeps only when the refusals since the last sweep reach the backoff
      threshold, and (R193.8) the bytes processed since the last sweep are at least 1/16 of
      the cells that sweep scanned.
    - **Threshold:** after refusals, a sweep that frees at least 1/16 of the capacity of a
      budget that was refusing resets it to 1; any other sweep after refusals doubles it, up
      to the entry cap. A pressure sweep with no refusal behind it keeps the earlier rule: it
      resets the threshold if it freed anything and doubles it if it freed nothing.
    - **Arming:** the PTY loop arms the idle tick while a sweep is due. Output that redraws in
      place changes no scrollback extent, so nothing else would arm it (final review R1).
  - Eager (a sweep every idle tick) is the alternative. It scans the whole scrollback (about
    1.2 M `TChar`s at 10k × 124) every 100 ms of idleness for no gain.
- **R193.3 (maintainer, 2026-12-23): (b), exhausted block text draws U+FFFD and keeps its
  geometry.** When live content genuinely holds the whole budget, a text-sizing block keeps
  its size and draws U+FFFD, as a long cluster does. Implemented in 193.8. The options were:
  - (a) Keep today's behaviour: the block is discarded.
  - (b) Draw the block with U+FFFD as its text, keeping its geometry, as ordinary clusters
    already fall back.
  - Recommended: (b). The screen layout a program asked for is kept, and the two kinds stop
    failing differently.
- **R193.4 (orchestrator, 2026-12-22): B.45 is absorbed here as 193.7.** Its trigger, "the
  next task that adds `multicell_ops` operations", fires in 193.5. `FUTURE_PLANS.md` B.45 and
  Task 220's stub are marked accordingly.
- **R193.6 (orchestrator, 2026-12-22): the backoff recovers and cannot be forced.** From the
  193.10 reviews:
  - **Recovery failure:** fruitless sweeps doubled the threshold while the table was full of
    live text. After a clear, ED 3 or RIS, new long clusters stayed U+FFFD until that many
    refusals had piled up.
  - **Forced sweeps:** a 32-byte call could make the end-of-call sweep free exactly one entry
    and reset the threshold, every call.
  - **Ruled:**
    - (1) the idle tick sweeps on any refusal since the last sweep;
    - (2) a sweep is fruitful only if it frees at least 1/16 of the capacity of a budget that
      was refusing;
    - the marks set becomes a reusable field.
  - Regression tests come from both reproductions. Sweeps are asserted as a counter.
- **R193.7 (orchestrator, 2026-12-22; confirmed by the maintainer, 2026-12-23): generation
  exhaustion is an accepted limit.** See "Trust boundary (Task 193)" below and
  `FUTURE_PLANS.md` B.57.
- **R193.5 (orchestrator, 2026-12-22): a splice and an image straddling the region follow
  kitty.** An image straddling the region's boundary stays at its screen rows. One wholly
  inside the region moves, is clipped at the region's edge, and is dropped only when nothing is
  left. Fixed in Task 142; see 193.C4.

#### Trust boundary (Task 193)

- **Sweep cost under hostile output (R193.6; final review R3, ruling pending).**
  - **Per sweep:** at most one per call, at O(stored cells + block summaries + slots), and it
    never decompresses.
  - **What the 1/16 rule does:** it stops the cheap form (500 sweeps from 500 32-byte calls)
    but does not make sweeps amortised O(1) per intern. A stream that interns 1/16 of a budget
    per call and then gets refused still forces a sweep per call. For block text that is
    4 × 4 KiB of text, about 20.5 KB per call. The final review showed 500 sweeps in 500 such
    calls.
  - **The real bound:** one sweep per 1/16 of a budget interned (16 KiB of block text, 64 KiB
    of cluster text, or 4,096 entries). Each sweep scans the whole uncompressed scrollback
    (about 1.2 M cells at 10k × 124). That is a linear slowdown, not a hang.
  - **R193.8 (orchestrator, 2026-12-22): the backstop is bounded by work.** The end-of-call
    backstop also requires the bytes processed since the last sweep to be at least 1/16 of the
    cells the last sweep scanned (a named constant). Backstop sweep work is then amortised O(1)
    per input byte, whatever the stream. The idle tick is not bound by it, because it runs only
    at idle cadence. Pinned by a counter test (cells scanned ≤ k × bytes) on the 20.5 KB stream.
- **Generation exhaustion (R193.7; accepted limit, confirmed by the maintainer on
  2026-12-23).**
  - **How:** each slot can be reused 8,191 times before it is retired. A hostile stream that
    interns and frees every slot repeatedly retires them all after about 8.6 GB of output.
  - **Effect:** from then on, long clusters in that pane show as U+FFFD, and so does long
    text-sizing block text, with the block keeping its size (R193.3). This goes through the same
    constant-time refusal path a full table uses. No sweep storm follows.
  - **Not affected:** no crash, no leak, no effect on other panes. RIS keeps the table, so it
    does not recover; a new pane does.
  - **Why accepted:** a legitimate workload never gets close (a once-a-second clock would need
    centuries). Reusing a retired slot would break raw-id uniqueness while a published
    snapshot can still name the id.
  - **Fix:** scheduled as `FUTURE_PLANS.md` B.57.

#### Subtasks (Task 193)

Order: 193.0 → 193.1 → 193.2 → 193.3 → 193.4 → 193.5 → 193.6 → 193.7 → 193.9 → 193.10 →
193.8. 193.8 depends on R193.3 and runs last, with its own docs, tests and a gate re-run.
Each subtask gets its own benchmark gate where it touches a benchmarked crate.

- **193.0 — Benchmarks first.**
  - Scope: `freminal-terminal-emulator/benches/buffer_benches.rs` and
    `freminal-buffer/benches/buffer_row_bench.rs`, public API only, so both compile on
    `main`.
  - New group `bench_cluster_text`, through `handle_incoming_data`, with these IDs:
    - `distinct_clusters_4096`: 4096 distinct 20-byte clusters;
    - `repeated_cluster_4096`;
    - `text_sizing_clock_1000`: one OSC 66 `w=2` 20-byte clock redrawn 1,000 times at a
      fixed CUP.
  - Plus a probe that prints the table's entries and bytes after the 20,000-redraw clock
    scenario. This is the memory report.
  - Done (`7ea1e0c2`). Probe on the old code: 13,107 entries, 262,140 block-text bytes, the
    last redraw not drawn.
- **193.1 — Table: generation ids, slots, free list, reclaim API.**
  - Scope: `freminal-common/src/buffer_states/{tchar.rs,cluster_table.rs}`.
  - New layout: `ClusterId` (width, generation, index), and a slot vector shared by the
    views. Each slot holds its text, its generation and its budget kind, as a named enum.
  - New types: `ClusterMarks` (the bitset) and `ClusterTable::reclaim(&ClusterMarks) ->
    ReclaimOutcome`. Plus pressure state and a `reclaim_due()` query; FIFO reuse; retirement.
  - Tests:
    - a view taken before a reclaim resolves its old ids;
    - a stale generation resolves to `None`;
    - a reused slot issues a new raw id;
    - every budget's accounting is restored;
    - retirement at generation exhaustion;
    - interning the same text after a free gives a new id;
    - every existing test keeps passing.
  - Done (`7665f2e5`).
- **193.2 — Compressed block id summary.**
  - Scope: `freminal-buffer/src/{compressed_block.rs,buffer/compression.rs}`.
  - The summary is built from the compact rows' `chars` when the block is made, and dropped
    with the block.
  - Tests: an empty summary for a block of plain rows; an exact set for a block with
    clusters and block text; the summary matches a decompression.
  - Done (`184125ac`).
- **193.3 — `Buffer::reclaim_clusters`.**
  - Scope: `freminal-buffer/src/buffer/` (a new module `cluster_reclaim.rs`, plus the
    `mod.rs` registration) and the bench file.
  - The call is `reclaim_clusters(extra_roots)`. It marks live rows, compact rows, block
    summaries and both parked screens, then calls `ClusterTable::reclaim`.
  - Tests: survivors keep their text across a reclaim at every storage tier, on the
    alternate screen, in a parked primary, after a reflow, after unscroll and after RIS. Freed
    ids stay unresolvable.
  - Benches in group `bench_cluster_reclaim`:
    - `sweep_plain/10000` (10k compacted and compressed rows, no clusters);
    - `sweep_clusters/10000` (a cluster every row, half of them compressed);
    - `due_check` (the not-due idle cost).
  - Done (`33e92dcf`). Also touched, outside the scope as written: `freminal-buffer/src/row.rs`
    (`Row::mark_clusters`) and `freminal-buffer/src/compact_row.rs` (`CompactRow::chars`).
    Each sweep allocates its 8 KiB `ClusterMarks` rather than keeping a
    scratch field (accepted: sweeps are rare). Superseded by R193.6: the marks set is now a
    reusable `Buffer` field.
- **193.4 — Emulator and PTY wiring.**
  - Scope: `freminal-terminal-emulator/src/{terminal_handler/mod.rs,interface.rs}` and
    `freminal/src/gui/pty.rs`.
  - `TerminalEmulator::reclaim_clusters_if_due(ReclaimTrigger)` passes `last_graphic_char` as
    a root. The idle arm calls it after compression, and the data arm runs the per-batch
    backstop. Neither posts a snapshot: the content is unchanged.
  - Tests:
    - REP after a reclaim repeats the right text;
    - a snapshot held across a reclaim, and the next snapshot, resolve every cell;
    - the clock scenario never runs out (20,000 redraws: the block is drawn every time).
  - Done (`554933c7`). The backstop is in `TerminalState::handle_incoming_data`. Probe after:
    341 entries, 6,820 block-text bytes, the last redraw drawn, 3 sweeps.
- **193.5 — Fuzz: reclaim in `multicell_ops`.**
  - Scope: `fuzz/src/multicell_ops/`, the target, seeds and dictionary.
  - New operations: `CompressIdle`, `ReclaimClusters` (forced, ignoring pressure), and a long
    or distinct cluster text.
  - Oracles:
    - every raw id the run has ever seen resolves to the same text, or to nothing, forever;
    - a reclaim changes no cell's resolved text;
    - the table's accounting equals the sum over occupied slots.
  - A hand-made violation test for each oracle; seeds; `fuzz-replay`; a 300 s run.
  - Done. New operations are extended selectors 3–5 (`CompressIdle`, `ReclaimClusters`,
    `LongClusters`).
    - Identity oracle: runs after every op on the active screen's uncompressed rows.
    - Rule 2: `Buffer` is not `Clone`, so it uses replay twins. At each sweep the ops before it
      and the ops through it are replayed and both screens are read in full, decompressed. The
      after-sweep twin's ids also go through the identity oracle. That covers compressed rows
      and the parked screen. `ReplayDiverged` guards the replay.
    - Accounting: a `debug_assert!` at the end of `ClusterTable::reclaim`.
    - Seeds: `reclaim_after_compress`, `reclaim_block_text_superseded`,
      `reclaim_alternate_screen`.
    - Break-check: with `mark_blocks` removed, `reclaim_after_compress` fails with
      `ReclaimChangedText`.
    - Throughput (orchestrator condition), 60 s with an empty corpus: HEAD 473 exec/s (cov
      11,082, ft 45,902); after 501 exec/s (cov 12,751, ft 61,029), with the three new seeds
      added. No drop, so the twin comparison is not bounded. `TWIN_COMPARISONS_PER_INPUT` is
      `MAX_OPS`. Nightly minutes are unchanged.
    - The 300 s run is in 193.10.
- **193.6 — 213.C10: the refused-block oracle.** Scope: `fuzz/src/multicell_ops/`. As in the
  213.C10 entry: it applies to a block discarded at its first fit. Break-check on the 213.C9
  seed with the fix reverted, in a scratch copy.
  - Done. New rule `RefusedBlockChangedScreen`, in `refused_block.rs`. After a tall block (scale
    above 1) that draws nothing, on a screen showing no lower block row before the op, these
    equal what they were before: every retained row (cells, width, origin, join), the row count
    and first row number, the cursor and the pending wrap.
    - Why the narrowing: with no lower block row on the screen, the block cannot skip past
      another one, so any refusal is a first-fit refusal.
    - Excluded: one-row blocks (a width discard legitimately takes a wrap); a screen already
      showing a tall block; compressed rows.
    - Break-check: with 213.C9's pre-wrap verdict removed, the 213.C9 seed and noise seed 24
      fail with `RefusedBlockChangedScreen`.
    - Also carries the 193.C1 fix. The smoke run found 193.C2.
- **193.7 — B.45 (R193.4).** Command-block and placement operations, with
  survivor oracles through splices.
  - Done. Extended selectors 6 (`CommandBlock`: open, command start, output start, close) and 7
    (`PlaceImage`, up to 2×3 cells). The new oracle is `row_holders.rs`.
    - After every op that records a remap, each surviving command block's four boundaries and
      each placement's first shown row and column sit on the content they were on.
    - Failure variants: `CommandBlockDropped`, `CommandBlockSurvivedLoss`,
      `CommandBlockBoundaryMoved`, `PlacementDropped`, `PlacementRowMoved`,
      `PlacementColumnChanged`.
    - Break-check, in a scratch copy: each boundary's remap, the block drop rule, the block
      start, the placement remap and its guard each fail a new seed (`splice_command_block`,
      `splice_placement`). Forcing `inserted` or `removed` to 0 is caught first by the existing
      `MovedRowContentChanged`.
    - Interim: a drop is accepted when a splice removed the first shown row (193.C4, until the
      R193.5 swap). Regression: `placement_first_row_removed_by_splice`.
    - Smoke: 60 s against the existing corpus, 371 exec/s (cov 14,256, ft 70,562), no finding.
      That is about 22% below 193.5's 473 baseline, under the 30% bound, though the corpus
      differs.
- **193.8 — Exhausted block text (last; only if R193.3 rules (b)).**
  - Scope: the text sizing path (`text_sizing.rs`, `attach.rs`) and the tests that pin
    today's discard.
  - It carries its own doc and changelog edits, and re-runs the 193.10 gates.
  - Done (R193.3 (b)).
    - **Code:** `insert_explicit_width_block` (`text_sizing.rs`) used to return early when the
      table refused the text. Now `ClusterTable::try_intern_multicell` says why it refused
      (`MulticellRefusal { Text, Room }`), and `TChar::from_block_text` turns a `Room` refusal
      into an inline U+FFFD, so the block keeps its geometry. A `Text` refusal (over 4096
      bytes) is still discarded, and C1, invalid UTF-8 and geometric refusals are unchanged.
    - **Tests:** six emulator tests in `tests/cluster_reclaim.rs`, against a twin screen with
      an empty table. Size, U+FFFD, cursor, following text and a scale-3 block all failed
      first. The regression guard (4097 bytes, C1) passed both before and after.
    - **Fuzz:** the target cannot hold 256 KiB of live block text, so the room fallback is
      covered by a fuzz-crate unit test (`refused_block.rs`), and the docs say so. The
      refused-block rule stays sound: a room refusal now draws the block.
    - **Docs:** `docs/kitty-protocols.md`, `KITTY_PROTOCOL_REFERENCE.md`, `osc-66.toml`,
      `DESIGN_DECISIONS.md`, the changelog fragment, and `FUTURE_PLANS.md` B.57.
    - **Not changed:** code points joining an existing block (`block_text_after_attach`) whose
      longer text the table refuses are dropped, and the block keeps its old text and geometry.
      That is existing, documented behaviour, nothing is lost, and the ruling covers placing a
      block. Flagged to the orchestrator in case U+FFFD is wanted there too.
    - **Fuzz:** 300 s `multicell_ops` run on `fb3a949b` clean (89,021 execs, cov 15,041, ft 83,647).
- **193.9 — Docs and changelog.**
  - The `cluster_table` module docs and the `intern_multicell` comment.
  - `DESIGN_DECISIONS.md`: the Task 134 and Task 104 "never shrinks" text, and a new Task
    193 entry.
  - `KITTY_PROTOCOL_REFERENCE.md` (the text-sizing differences list) and
    `docs/kitty-protocols.md`.
  - A `changelog.d` fragment.
  - Done.
    - Stale "append-only" claims corrected in `snapshot.rs` and `interface.rs`.
    - `DESIGN_DECISIONS.md`: the Task 134 and Task 104 entries are corrected, and a new section,
      "Cluster Table Reclamation (Task 193)", is added.
    - `KITTY_PROTOCOL_REFERENCE.md` and `docs/kitty-protocols.md` updated.
    - Fragment: `changelog.d/cluster-table-reclaim.toml` (fixed).
    - `MASTER_PLAN.md`: the 193 row is In progress, and a Completion Tracking row is added at the
      table's end (this branch has no 196 row).
    - The bench-table skill proposal is 193.C5.
- **193.10 — Gates, reviews and the memory report.**
  - Gates: write-path Ir against `main` for `bench_cluster_text`, `bench_parse_plain_text`,
    `buffer_insert_*`, `bench_flood_pipeline`, `bench_visible_flatten`,
    `bench_build_snapshot` and both idle ticks; sweep cost.
  - The RSS and table size before and after for the clock scenario.
  - A conformance review and an adversarial review; the full gate list.
  - Progress:
    - **Reviews:** both done. Round 1 fixes are in `ae55fdd5`. Round 2 (R193.6, R193.7)
      follows; the held-output resume test stays in `tests/file_transfer.rs`, which owns the
      file-transfer rig it needs.
    - **Fuzz:** 300 s runs before round 2 were clean (`multicell_ops` 46,261 execs, cov 14,474;
      `terminal_state` 35,628 execs, cov 28,613).
    - **Timed runs:** not run (PSI above 2). The orchestrator runs callgrind.
    - **Final review (whole branch):**
      - R1, blocking: the idle tick was never armed for in-place redraws. Fixed in round 3:
        `idle_deadline_for` treats the backlog as pending while `cluster_sweep_due()` is `Due`.
        It cannot spin, because a sweep resets the due state.
      - R2: docs that depended on R1, true now.
      - R3: forced-sweep cost, ruled R193.8 and implemented in round 3. `ReclaimWork` in
        `TerminalHandler`; `ReclaimOutcome.scanned`; `RECLAIM_WORK_DIVISOR = 16`. The 500-call
        20.5 KB stream is pinned at cells scanned ≤ 16 × bytes + one sweep.
      - R4–R6: plan and `MASTER_PLAN.md` text fixed.
      - R7: the idle-cadence wording.
      - Break-checks: the arming is pinned by the `pty.rs` test
        `an_in_place_redraw_that_leaves_a_cluster_sweep_due_arms_the_tick_until_it_sweeps`. The
        integration tests' `idle_tick_when_armed` mirrors the rule but cannot see the loop. The
        work bound is pinned by the three integration tests (counter, waits-for-bound, flood
        recovery).
      - Review of `ca79fde8`, no blocking findings. Fixed in round 4:
        - R1: the helper's doc and the break-check line above;
        - R2: `scanned` counts everything the sweep walks (rows, blocks, slots, marks words);
        - R3: idle-tick cost quantified and accepted as idle cadence;
        - R4: the previous-scan lag after ED 3 or RIS documented;
        - R5, R6: wording and a test name.
        - `scanned` is now `work`. Counter test: 166 backstop sweeps did 130.9 M units for
          10.27 M bytes, against a limit of 165.1 M (about 21% headroom).
    - **Final 300 s fuzz** on `ca79fde8`, clean:
      - `multicell_ops`: 66,679 execs, cov 14,666, ft 79,530;
      - `terminal_state`: 35,562 execs, cov 29,952, ft 138,292.
    - **Clock memory report** (`cluster_clock_probe`, 20,000 redraws):

      | Code            | Entries | Block-text bytes | Last redraw drawn | RSS KiB (before → after) | Sweeps |
      | --------------- | ------- | ---------------- | ----------------- | ------------------------ | ------ |
      | Before the task | 13,107  | 262,140          | no                | 107,564 → 107,564        | —      |
      | Final           | 341     | 6,820            | yes               | 107,456 → 107,456        | 3      |

      RSS is flat in both: the table is a small fraction of the process, and its cap is 256 KiB
      of block text.
      - Deviation: `reset.rs` got `reset_clipboard_write_and_records` extracted (two statements
        moved, no behaviour change) to stay under `too_many_lines`. Resumed deferred output is
        not counted twice, because its bytes were counted when read.

#### Cleanup entries (Task 193)

- **193.C1 — the DECCARA oracle read compressed scrollback rows.**
  - **Surface:** 193.6's 60 s smoke. `AttributeSnapshot::capture`
    (`fuzz/src/multicell_ops/attribute_change.rs`) called `cells()` on every retained row.
    193.5's `CompressIdle` op made packed scrollback rows reachable, and reading one panics by
    design.
  - **Impact:** a harness panic, not a product bug. Only scrollback rows were packed (checked
    on the reproducer: rows 0 and 1, window start 4).
  - **Scope of fix:** `attribute_change.rs`.
  - **Approach:** a packed row is captured as `None` and skipped only when it is outside the
    visible window. An on-screen row is never skipped.
  - **Verification:** regression `fuzz/regressions/multicell_ops/attribute_change_over_packed_scrollback`
    and a test that fails without the guard; `fuzz-replay`.
  - **Status:** fixed in 193.6's commit.
- **193.C2 — `BlockPastBottom` after `Unscroll` with a block taller than the screen.**
  - **Surface:** 193.6's 60 s smoke. The input reproduces at the 193.5 commit, without 193.6's
    files. Ops: a scale-6 block on a 3-row screen, `LineFeed`, `CarriageReturn`,
    `ReclaimClusters`, `Unscroll(5)`. It fails with `BlockPastBottom { row: 1, rows: 3 }` after
    the unscroll.
  - **Triage:** an oracle false positive. `unscroll_n` restores what history holds, as
    documented.
    - Minimal input: a scale-3 block on a 4-row screen, 4 LF, `CompactIdle`, `CompressIdle`, CUP
      1;1, EL 1, `Unscroll(5)`.
    - The EL tears the block whose top row is in history, and the oracle excuses it as
      `StraddlesHistory`. Its memory of the remnant was rebuilt from each scan, and a scan skips
      packed rows, so the memory was lost once the top row was packed. The unscroll then brought
      the lone top row back to the last screen row as if it were a fresh block.
    - The same torn state is reachable by real sequences (OSC 66, LF ×4, CUP, EL 1, `CSI 5 + T`),
      with or without compression. It is not on `main`, which has neither unscroll nor the
      compress op in the fuzz target.
  - **Scope of fix:** `fuzz/src/multicell_ops/oracles.rs`, harness only.
  - **Approach:** while any retained row is packed, `check_rows` keeps the remembered partial
    signatures alongside the ones just met (`PackedRows`). No new signature is excused, and the
    memory is dropped once no row is packed.
  - **Verification:** regression
    `fuzz/regressions/multicell_ops/block_remnant_restored_from_packed_scrollback`; a session
    test and three unit tests, all failing with the branch disabled in a scratch copy;
    `fuzz-replay`; a 60 s smoke (450 exec/s, cov 12,851, ft 63,232) with no finding.
  - **Status:** fixed in its own commit after 193.6.
- **193.C3 — does a lone top block row on the last screen row draw past the bottom?**
  - **Surface:** a side question from the 193.C2 triage. It is the state that triage reaches
    by real sequences.
  - **Impact:** none. `freminal/src/gui/renderer/vertex/block_glyphs.rs` draws each block row's
    own slice, clipped to that row's cell rectangle, so a remnant row never draws outside its
    row.
  - **Scope of fix, approach:** none needed.
  - **Verification:** read of the module docs and `push_clipped`; the per-row clip is pinned
    there by the existing test
    `a_colour_emoji_is_fitted_to_the_block_never_enlarged_and_clipped_per_row`.
  - **Status:** closed, no defect (2026-12-22).
- **193.C4 — a splice drops an image whose first shown row it removes.**
  - **Surface:** 193.7's 60 s smoke. The minimal input: region rows 0–3, a 1×2 image at row 3
    (its second row on the status row), `CSI 2 + T`. It fails with `PlacementDropped`.
  - **Impact:** `remap_placements` follows a placement through its first shown row, so the
    unscroll drops the whole image, including the part on the status row. Its doc says a
    placement is removed only when none of its shown rows is retained. The splice remap is Task
    142's code, which is not on `main`.
  - **Ruling R193.5 (orchestrator, 2026-12-22): (c), following kitty.** Kitty's
    `scroll_filter_margins_func` in `graphics.c`, used when the region is not the whole screen,
    moves only a placement wholly inside the region: it clips it at the region's edge and
    drops it only when nothing is left. A placement straddling the boundary is left at its
    screen rows. Freminal does the same.
  - **Scope of fix:** Task 142's splice remap and the `remap_placements` doc, on 142's branch
    (142's lead). In this task: the 193.7 interim narrowing (the drop is accepted only when a
    splice removed the first shown row, marked `TODO(193)`) is swapped for the kitty rule once
    the fix is merged in through 143. The swap requires a straddling placement to keep its
    screen rows and fails any other drop.
  - **Verification:** after the merge, the regression
    `placement_first_row_removed_by_splice` passes under the kitty rule, and the narrowing is
    removed.
  - **Status:** fixed in Task 142 (142.11, `609769e1`; merged via PR #702 and into this
    branch at `6f151ae3`). The 193.7 swap is done.
    - **Oracle:** `row_holders.rs` reads the splice kind (pure removal, pure insert, or
      follow-text) from the remap and the captured rows, and classes each placement as
      straddler, below, inside or scrollback. Straddlers and placements below keep their screen
      rows, placements inside are clipped at the leaving edge and dropped only when no row is
      left, and the rest follow their text. New variants: `PlacementDroppedWhileVisible`,
      `PlacementLeftScreenRows`, `PlacementClipWrong`. The `TODO(193)` exemption is removed.
    - **Tests and seeds:** the regression `placement_first_row_removed_by_splice` now asserts
      the straddler stays on screen row 3. New seeds: `splice_placement_inside_clipped`,
      `save_splice_placement_inside`.
    - **Break-check, in a scratch copy:**
      - with 142.11 reverted, the regression, both new seeds and `splice_placement` fail;
      - each rule broken in turn (wrong clip edge, straddler or below not shifted, inside never
        deleted, straddler deleted) fails a seed.
    - **Fuzz:** 300 s `multicell_ops` run clean (52,483 execs, cov 14,794, ft 81,183). Kitty deletes torn multi-line characters on a scroll
    (`nuke_multiline_chars_torn_by_scroll` in `screen.c`), where freminal keeps remnants. 142's
    lead is recording that difference as a `FUTURE_PLANS.md` entry.
- **193.C5 — the bench-table skill does not name the new benchmarks.**
  - **Surface:** 193.9. `freminal-bench-table` has no row for the cluster table, so a later
    change to `cluster_table.rs` or `cluster_reclaim.rs` would not be told which benchmarks
    gate it.
  - **Scope of fix:** `.opencode/skills/freminal-bench-table/SKILL.md`. Task leads make no
    skill edits, so this is a proposal.
  - **Approach:** add two rows:
    - Cluster table interning and the post-call backstop (`cluster_table.rs`,
      `TerminalState::handle_incoming_data`):
      `freminal-terminal-emulator/benches/buffer_benches.rs`, `bench_cluster_text`
      (`distinct_clusters_4096`, `repeated_cluster_4096`, `text_sizing_clock_1000`), plus the
      write-path benches.
    - The cluster sweep (`freminal-buffer/src/buffer/cluster_reclaim.rs`,
      `ClusterTable::reclaim`): `freminal-buffer/benches/buffer_row_bench.rs`,
      `bench_cluster_reclaim` (`sweep_plain/10000`, `sweep_clusters/10000`, `due_check`).
    - The memory probe `cluster_clock_probe` (in `buffer_benches.rs`) prints entries, bytes and
      RSS for the 20,000-redraw clock.
  - **Verification:** the skill lists both groups.
  - **Status:** scheduled to the orchestrator, to apply to the skill when Task 193 merges.
- **193.C6 — `cargo xtask ci` stops at `typos` on files this task does not touch.**
  - **Surface:** 193.10's full CI run. `typos` 1.53.0 in the dev shell reports 19 errors, the
    same 19 at the branch base `5589ce09`. Examples:
    - the DECID mnemonic in a VT sequence file name under `docs/vt/sequences/c1/`;
    - two test names with a possessive misspelt as a plural;
    - escape-sequence fixture text, where a CUP is followed by capital letters.
  - **Impact:** `cargo xtask ci` fails before its later steps run locally. None of the hits is
    in a file the branch changes (`typos` over the branch's changed files is clean).
  - **Scope of fix:** `typos.toml` (exclusions for fixtures and VT mnemonics) and the two test
    names.
  - **Approach:** allow the VT mnemonics (DECID in lower case), exclude escape-sequence fixture files, and
    rename the two misspelt test names. Check whether the newer `typos` or the files'
    arrival introduced the hits.
  - **Verification:** `typos` clean at the repository root; `cargo xtask ci` green.
  - **Status (2026-12-23):** fixed by Task 242 on `main`, which reached this branch with the
    merge of `aac3ad97`; `typos` is clean. Originally: scheduled to the orchestrator, repository
    tooling outside this task's scope
    (it touches other tasks' files). The remaining CI steps were run one by one for Task 193.
- **193.C7 — the docs implied freed room restores a block already drawn as U+FFFD.**
  - **Surface:** PR #715 review (CodeRabbit, thread 5040844889), at `docs/kitty-protocols.md`.
  - **Impact:** documentation only. `TChar::from_block_text` stores an inline U+FFFD, so a
    later sweep cannot bring the text back. Only blocks drawn after room is free keep their
    text, and a program must redraw an existing one.
  - **Scope of fix, approach:** reworded `docs/kitty-protocols.md`, the changelog fragment,
    `osc-66.toml`, `DESIGN_DECISIONS.md` (the Task 104 caps line and the exhausted-block-text
    bullet) and `KITTY_PROTOCOL_REFERENCE.md` (two bullets).
  - **Verification:** `lint-markdown`, `changelog check`, `vt check`.
  - **Status:** fixed (2026-12-23).
- **193.C8 — `build_reclaim_buffer` built about 3,100 scrollback rows, not 10,000.**
  - **Surface:** PR #715 review (CodeRabbit, thread 5040844900), at
    `freminal-buffer/benches/buffer_row_bench.rs`.
  - **Impact:** `TChar::NewLine` passed to `insert_text` is stored as a cell and does not
    advance a row. Counted: 3,124 scrollback rows (plain) and 3,205 (clusters), so the
    5,000-row compression budget compressed all of `sweep_clusters`' scrollback and no compact
    rows were swept. No timing had been recorded from it.
  - **Scope of fix, approach:** each line now ends with `handle_cr()` and `handle_lf()`. Before
    timing, the builder asserts 10,000–10,031 scrollback rows; for `sweep_plain`, at least
    10,000 compressed; for `sweep_clusters`, exactly 5,000 compressed and at least 5,000
    compact. `bench_cluster_text` and `cluster_clock_probe` go through `handle_incoming_data`,
    where `\r\n` is a real CR/LF, so they were correct.
  - **Verification:** `bench_cluster_reclaim --test` passes with the assertions.
  - **Status:** fixed (2026-12-23). No timed run: CPU pressure was 12.7. `sweep_clusters/10000`
    now sweeps about three times the rows. It is a new benchmark with no `main` counterpart,
    and a quiet-machine run is with the orchestrator.
- **193.C9 — `CompressedBlock::heap_bytes()` left out the cluster-id summary.**
  - **Surface:** PR #715 review (CodeRabbit, thread 5040844906), at
    `freminal-buffer/src/compressed_block.rs`.
  - **Impact:** `Buffer::heap_bytes().blocks_bytes` under-reported blocks holding clusters, by
    4 bytes per distinct id.
  - **Scope of fix, approach:** add `len() * size_of::<ClusterId>()` for a present summary,
    saturating. A boxed slice's length is its allocation.
  - **Verification:** `heap_bytes_counts_the_cluster_summary` (two ids) and
    `heap_bytes_of_an_ascii_block_is_only_the_compressed_payload`. No figure elsewhere pins an
    absolute value.
  - **Status:** fixed (2026-12-23).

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

#### 194.13 — PR #696 review fixes

**Done (2026-12-22).** Twelve CodeRabbit findings, each checked against the code and xterm's
source; all fixed, none declined. Every one was introduced on this branch (none is a
pre-existing bug), so none is a cleanup entry.

- A zero-width buffer panicked in debug builds once a screen was parked: 194.4 made the parked
  anchor check `x < width`; it now allows column 0 at width 0, as the live-cursor check does.
  Unreachable by the fuzzers (every grid width is at least 1); a unit test fails first.
- A region scroll cleared the wrap record of the row above the region when it gave the top slot
  back its own join (194.10): `restore_slot_join` keeps it, as xterm's `ScrnDeleteLine` and
  `ScrnInsertLine` (`screen.c`) touch only the region's lines. Tests for SU and SD fail first;
  a guard pins a record inside the region.
- A tall block refused on the row its wrap lands on consumed the wrap first when that row had
  no room (194.5's `wrap_onto_a_line_with_no_room` ran before 213.C9's check): the refusal is
  now decided before any wrap. A test compares every row, the cursor and the wrap state; a guard
  keeps a one-row block consuming the wrap.
- `multicell_ops` op tags: growing the tag modulus from 31 to 41 (194.C2) changed what every tag
  byte at or above 31 decodes to. Bytes 0–245 keep `byte % 31`; bytes 246–255 select the ten
  new operations. Two regressions used byte 255 as a tag and were rewritten to 7, what `main`
  decoded it to. `decoded_corpus.golden`, generated with `main`'s decoder (`e9b13402`), pins
  the decode of every committed seed and regression; all 60 inputs that exist on `main` decode
  as they did there.
- The outside-margin wrap test never wrapped; it now types past the edge, and fails with the
  wrap recorded on the row above.
- `line_bounds` takes `LineWidth` instead of a bool.
- Wording: ED 1 at the bottom-right cell clears a pending wrap (xterm `do_erase_display`,
  `util.c`); CUF stops at the right margin only from at or left of it and halves only without
  margins (`CursorForward`, `cursor.c`); CBT and CHT keep a pending wrap that wraps only with
  DECAWM on; DCH and ICH leave it while the cursor is outside the margins (`InsertChar`,
  `DeleteChar` return before `ResetWrap`); DSR and CPR report the cursor's own column.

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
- **200.C6 Merging `main` (Tasks 143, 220): DECALN and DECCARA against the new attributes.**
  Found merging `origin/main` (`41c7f321`) for the pull request. Task 220's DECALN
  `reset_rendition_attributes` cleared the weight, decorations and blink field by field; Task
  143's DECCARA SGR 0 resets the whole tag but nothing tested the new attributes. Impact: none
  once compiled against `TextAttributes`, but DECALN would have kept 53-55/60-65/73-75 if
  converted field by field. Ruling basis: xterm `resetRendition` clears every SGR attribute it
  stores and stores none of these, so clearing them is the extension; R143.4 makes DECCARA take
  every `CSI m` SGR with the same meaning, so 51-55, 60-65 and 73-75 change cells and DECCARA's
  SGR 0 clears them (DECRARA is not implemented). Fix: DECALN resets the whole `TextAttributes`
  word and keeps colours and hyperlink; `esc-decaln.toml` lists the new attributes. Verify:
  `decaln_resets::overline_framing_ideogram_and_script_attributes_are_cleared_too`,
  `deccara::overline_framing_stress_and_superscript_change_and_sgr_zero_clears_them`, and the
  new SGRs in `deccara_sgr_matches_apply_sgr_for_everything_but_reset`. Fixed in the merge
  commit `96ce95b9` (2026-12-23).
- **200.C7 Block stress dots described as "above the block's top row".** Found by PR #718
  review. `push_block_row_marks` puts the dot inside the top of the block (block top plus the
  stroke, clamped inside the block box, below any overline of the top row), so "above the top
  row" in `sgr-64.toml`, the concept page and `DESIGN_DECISIONS.md` described a position outside
  the block. R200.13's wording above is the ruling as recorded and means the same placement.
  Fix: "inside the top of the block, on its top row" in all three; the changelog fragment and
  `KITTY_PROTOCOL_REFERENCE.md` do not state it. Verify: `vt check`, `lint-markdown`. Fixed
  (2026-12-23) in the PR #718 review commit.
- **200.C8 The decoration benches time their fixture teardown.** Found by PR #718 review.
  `bench_parse_sgr_decorations` (`buffer_benches.rs`) and `render_sgr_decorations`
  (`render_loop_bench.rs`), both added in 200.0, consumed their `iter_batched` inputs, so the
  drop of the populated `TerminalState`, and of the shaping cache, atlas, shaped lines and
  instance buffers, was inside the timed routine. Fix: each routine returns what it built, so
  Criterion drops it after timing; IDs unchanged. Verify: `cargo bench --no-run`, clippy. Fixed
  (2026-12-23) in the PR #718 review commit.
- **200.C9 Superscript and subscript in right-to-left runs.** Found by PR #718 review.
  `emit_scaled_run` gave each glyph a column by adding widths from the run's start, but a run
  shaped right to left (`guess_segment_properties`) lists its glyphs in visual order, each at the
  `x_px` of its own source cell; so a superscript Hebrew run had each half-size glyph's pen,
  clip and colour lookup on the wrong cell. The per-character ring (52) and dot (64) of ordinary
  runs had the same walk, wrong with mixed widths. Fix: `renderer/vertex/glyph_cells.rs`
  (`column_order`, `glyph_cells`, `GlyphCells::characters`, `for_each_character`): the order is
  read from the first and last leading glyphs' `x_px`; a right-to-left run walks its cells from
  the first glyph's right edge and gives the last glyph what is left (placement measures that
  glyph to the end of the text); a zero-advance glyph keeps its base's cells; a right-to-left
  ligature's characters are walked from its right edge. `emit_scaled_run` and the ring and dot
  loops use it (`for_each_character` is out of line: inlined, it moved `push_curly_underline` and
  cost `instanced_bg_decorated` +7.86 %). Tests: real shaped Hebrew (columns 3, 2, 1, 0, with a
  mark), hand-reversed runs for 73/74/both, a selected cell recolouring exactly its glyph, a
  mark taking its base's cell, ring and dot over mixed widths reversed; every right-to-left test
  fails with the order forced to left to right. Callgrind against the merged tree: `instanced_fg`
  -0.36 %, `render_sgr_decorations` -0.09 %, `shaping_full_redraw` -0.01 %, `instanced_bg*`
  +0.00 %. Fixed (2026-12-23) in the PR #718 review commit.
- **200.C10 The `sgr_attributes` cell oracle accepted missing cells.** Found by PR #718 review.
  `check_written` compared the found cells with the newest `found.len()` written ones, so an
  empty or short result passed whenever nothing was wrong in what remained. The buffer's
  scrollback limit (10 000) is never reached by the target's 600 steps, so no cell may be
  missing. Fix: step `k` writes on row number `k`, so the rows dropped at the limit are
  `row_base()`; `check_written` takes that count and requires exactly the rest, in order. Tests:
  a missing visible cell, no cells after a write, and fewer cells than the dropped rows allow are
  reported; dropped rows are excused. Verify: `fuzz-replay` (seeds still pass), a 120 s run.
  Fixed (2026-12-23) in the PR #718 review commit.
- **200.C11 The `sgr_attributes` target never compressed.** Found by PR #718 review.
  Compression ran only when compaction returned 0, when there is nothing compact to compress.
  Fix: compaction then compression, as the idle tick does. The cells are then read through
  `scrollback_as_tchars_and_tags`, the decompress-on-read path, because rows moved into a
  compressed block (`Row::is_evicted`) hold only a placeholder; the old filter that skipped them
  would have hidden them. Test: a 600-step run compacts and compresses (`run_counting`). Verify:
  `fuzz-replay`, a 120 s run. Fixed (2026-12-23) in the PR #718 review commit.
- **200.C12 Right-to-left runs in the ordinary paths.** Found fixing 200.C9. The ordinary
  foreground loop's colour lookup adds widths from the run's start (predates this task),
  placement gives the last glyph in output order the rest of the run's text as its width, and
  `BlockDecorationGeometry::character_spans` walks a right-to-left ligature's characters left to
  right. Impact: wrong selection or extra-cursor colour on Hebrew or Arabic text; mirrored marks
  on a right-to-left ligature inside a text-sizing block. Out of this task's scope (the first two
  predate it, and the third needs a right-to-left ligature in a block). Scheduled:
  `FUTURE_PLANS.md` B.73, which has the approach and the verification.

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
SHOULD requirements apply to anything shown outside the grid: say which terminal it came from, and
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

- **201.C21 (orchestrator's callgrind gate; partly fixed, the rest goes to the maintainer).**
  - **Finding:** `damage_decision/stage_chrome_steady_frame` went from 1,911 to 2,473 Ir
    (+29%) against `main` `846b31a1`. The fixture is 4 tabs, with 3 panes in the active tab.
    `TabBarSample::still_shows` compares every tab's badge on every frame.
  - **Fixed:** the badge walk looked up the active pane (a tree search), then walked the tree.
    It is now one tree-order walk in which the active pane wins ties. Result: 2,240 Ir (+17%).
  - **The remainder is the ruled behaviour itself (R201.11):** one snapshot load and an
    empty-list scan for each pane that is not active, about 120 Ir each, the same per-pane cost
    as before. Base checked 4 panes and the badge now checks 6. Nothing is allocated.
  - **To get within 2%,** steady frames would have to stop reading the snapshots of panes that
    are not active. The program-status drain already loads every pane each frame, earlier in
    the same frame. The badge could read the records the pane's watch last saw instead of
    loading again. That ties the badge to the drain having run, so it is a design choice for
    the maintainer, not a lane fix.
  - **Ruling (maintainer, 2026-12-23): option (a)**, with the order enforced in code.
    - `refresh_program_status` runs once per frame and per frameless pass. It does one snapshot
      load per pane and stores the records in the pane's watch: a pointer comparison, and a
      clone only when the records changed.
    - It returns `ProgramStatusLook`, a proof token that cannot be cloned, copied or defaulted,
      and is never stored. Every badge reader (`sample`, `refill`, `still_shows`, the tab bar,
      the overflow menu, the tooltip) and the attention drain take it and read the watch's
      records. Nothing reloads, and there is no fallback.
    - In `update()` it runs before the menu bar and the first `still_shows`. A publish after
      it is read on the next frame, which that publish wakes.
    - The drain's window state became `WindowSight { focus, minimized }`, which keeps it
      within clippy's argument limit.
  - **Result (callgrind Ir).** `stage_chrome_steady_frame` times chrome staging only; the
    refresh is in the `program_status_watch_*` IDs. All IDs but `tab_bar/*` are in the
    `damage_decision` group.

    | Bench                                  | main `846b31a1` | before | after   |
    | -------------------------------------- | --------------- | ------ | ------- |
    | `stage_chrome_steady_frame`            | 1,915           | 2,473  | 1,809   |
    | `drain_window_commands_steady`         | 649,116         | n/a    | 649,073 |
    | `program_status_watch_steady`          | n/a             | 2,302  | 2,750   |
    | `program_status_watch_one_change`      | n/a             | 5,140  | 5,341   |
    | `program_status_watch_flood_256`       | n/a             | 87,027 | 86,788  |
    | `program_status_watch_flood_evict_256` | n/a             | 94,900 | 94,979  |
    | `tab_bar/few_tabs/4`                   | 368,592         | n/a    | 367,376 |
    | `tab_bar/overflow/40`                  | 701,970         | n/a    | 699,496 |
    | `tab_bar/long_titles/8`                | 658,850         | n/a    | 658,441 |

    The "before" column for the watch IDs is the one-pass walk (`63f7c44b`). Chrome staging is
    5.5% below `main`. The watch's steady cost rose by about 28 Ir per pane (16 panes), because
    it now stores what it loaded. A frame now loads each pane's snapshot once instead of
    twice.

Findings from CodeRabbit on PR #710 (`4e92d654`):

- **201.C22 (fixed).** `osc-7501.toml` and difference 3 in the kitty reference said that
  switching to a tab clears a `done` or `error` badge. A switch acknowledges only the tab's
  active pane, so a split neighbour's record keeps the badge. Both now use the user guide's
  wording.
- **201.C23 (fixed).** The focus gain that withdraws the attention request was seen only by
  the frame, through the chrome baseline `prev_window_focused`. A frameless pass reads focus
  from live geometry. It could request attention while seeing the window unfocused, without
  recording the focus loss. Sequence: a focused frame, then the window is minimised while
  focused (frames withheld), then a frameless request, then the window comes back focused.
  The frame then saw no focus gain, so on X11 the hint stayed set.
  - **Fix:** a separate attention-focus tracker on `PerWindowState`, a `WindowFocus` that both
    passes step. Whichever pass sees the gain first sends the reset; the frameless pass
    sends it through the host. The chrome baseline is unchanged.
  - **Test:** a focused frame, then an unfocused frameless request, then a focused frame
    resets.
- **201.C24 (declined, with reasons).** The finding asks that `last_fire` start only after
  delivery is confirmed. No confirmation exists. `PlainSink::show` is fire-and-forget by
  design (`freminal-notify` `plain_sink.rs`: "a desktop notification is best effort"). The
  D-Bus service and the macOS/Windows worker deliver on their own threads, and a daemon
  failure is never reported back.
  - The only signal available when the notice is routed is which destination the sink
    resolved to. With a system routing configured, `DesktopNotifier::plain_sink` starts the
    service on demand (`resolve_plain_sink`), so a routed notice always reaches it. `Nowhere`
    is returned only when the configuration routes nothing to the system, or the handle cell
    is momentarily busy. Every later failure happens inside the daemon, and nothing reports it
    back.
  - What 201.C2 settled: "shown" means the notice is routed somewhere by the configuration
    (`enabled`, routing not `"disabled"`) or raises the hint. A toast leg is always
    delivered. The finding's "backend recovers three seconds later" has no observable
    counterpart in freminal.
  - Tracking real delivery would need a reply channel from the daemon through
    `freminal-notify`, a new production API. That was not started without approval. The
    notification registry the click and withdrawal work needs (`FUTURE_PLANS.md` B.48)
    would provide such a channel, and could revisit this then.

- **201.C25 (fixed; how to prevent it is the orchestrator's call).** PR #710's macOS Nix
  package build failed. `window_bench` (a `pub` bench seam, compiled in every lib build)
  passed `PlainSink::nowhere` to the program-status drain. `nowhere` exists outside
  `freminal-notify`'s `test-utils` only on Linux and the BSDs, so the release lib did not
  build on macOS or Windows.
  - **Fix (option a, the caller supplies the sink):**
    - The program-status fixtures (`DrainFixture::new`, `ProgramStatusFloodFixture::new` and
      `::evicting`) take a `SystemSinkFactory` (`fn() -> PlainSink`). The drain only calls it
      when a notice is routed, which no fixture configuration does.
    - The bench binary and the lib tests are built with the dev-dependency features, so they
      pass `PlainSink::nowhere`.
    - The bench IDs stay on every platform, and `freminal-notify` gains no production API.
    - Option (b), gating the seam, would have dropped the IDs on macOS and Windows. Option (c),
      widening `nowhere`, would have added a production null sink to `freminal-notify` on
      platforms whose design always has a destination.
  - **Audit:** in the whole workspace, only `PlainSink::nowhere` and its `Route::Nowhere` are
    behind a gate that combines `test-utils` with a platform condition. A lib-only check for
    `x86_64-pc-windows-gnu` (no dev-dependency features) reproduced the `E0599` and passes
    after the fix. That gate excludes macOS and Windows alike, so it covers macOS for this
    class.
  - **Why nothing local caught it:**
    - `check-windows` runs clippy with `--all-targets`, which turns on the dev-dependency
      features (`test-utils`) for the lib.
    - `check-macos` excludes `freminal` and `freminal-notify`, because `mac-notification-sys`
      needs the Apple SDK.
    - The Windows CI job builds tests.
  - **Prevention (proposed):**
    - Add a lib-only pass to `cargo xtask check-windows`: `check -p freminal --lib
      --target x86_64-pc-windows-gnu`, without `--all-targets`, so dev-dependency features stay
      off. That is the only local check that builds `freminal`'s lib the way a release package
      does off Linux.
    - Add a line to the `freminal-windows-crosscheck` skill saying that the lib-only pass
      catches test-only items reached from non-test lib code, which `--all-targets` hides.
    - That is an xtask change and a skill change, both outside this task. Scheduled to
      Task 228 (stub below), confirmed by the orchestrator.
    - Its clippy form (`-D warnings`) would at first fail on 201.C26.
- **201.C26 (pre-existing; scheduled to Task 228 with 201.C25's check).** The same lib-only
  Windows build warns that `UNKNOWN_SIZE_BLOCK_SIZE` and `default_block_size` in
  `freminal-terminal-emulator/src/terminal_handler/file_transfer/rsync.rs` are never used.
  - Something gates their only callers off on Windows (or reaches them only through
    `test-utils`).
  - It is harmless in a package build, where warnings are not errors, but a `-D warnings`
    lib-only check would fail.
  - Fix it together with that check: give the items the same gate as their callers, or find
    out why Windows has no caller.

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
- **R202.13 — Toast after a user's Deny (maintainer, 2026-12-22; amends R202.8, 202.C14).**
  When the pane's refusal comes from the user's Deny under `ask` (that request, or a later one
  refused by the sticky denial), the once-per-pane toast reads: "Images sent as files were
  blocked in this pane because you chose Deny. They are allowed again in a new pane, or after
  changing [security] allow_kitty_file_transfer." The R202.8 wording stays for the `deny`
  policy, and the timeout wording is unchanged.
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
  | 64    | 64 MiB of `a`   | 936 (1.22), 1003 (0.82), 899 (0.67), 905 (0.44), 894 (1.45) | 939, 888, 889, 901, 941 (same passes)                       | 905 / 901, −0.4 % |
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

- **Not a gate flake (no entry).** One `cargo xtask changelog check` run during 202.C14 exited 2.
  The cause was the invoking loop, not the check: zsh does not word-split `$c`, so xtask got the
  single argument `changelog check` and clap rejected it as an unknown subcommand (its usage
  exit, 2; the check itself exits only 0 or 1). No build or other cargo command was running.
  Run with separate arguments, the check passed.
- **202.C14 (fixed, R202.13).** After the user's Deny under `ask`, the "blocked"
  toast (R202.8 wording) told them to set the option to "ask" or "allow"; setting "ask" again is
  not a change, so the pane stays denied and the advice did nothing (pinned by
  `a_policy_set_again_to_the_same_value_keeps_the_pane_decision`). Fix per R202.13: a third
  notice wording for a user's Deny.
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
- **202.C22 (done, orchestrator).** The R202.10 callgrind gate for the bounded channel, run by
  the orchestrator against `main` before the PR: every row under +1 % Ir, the largest
  `sgr_indexed` at +0.77 %.
- **202.C23 (fixed).** The platform refusal of 202.C9 takes the platform as a value, so both
  cases are tested on every platform.
- **202.C24 (fixed).** Bool fields and parameters in the consent fuzz harness became enums.
- **202.C25 (fixed).** Two tests leaked a temp file on a failed assertion; they use drop guards.
- **202.C26 (no change, explained).** 202.4 moved the kitty clipboard-write reset into
  `reset_in_flight_transfers`. It was needed: with the reset table's new `image_consent: _`
  line, `reset()` reaches 101 lines and fails `clippy::too_many_lines` otherwise.
- **202.C27 (fixed).** A test compared a signal through an `as` cast; it no longer does.

From PR #708 (Windows CI and the CodeRabbit review):

- **202.C28 (fixed; verified by `check-windows` only, the tests cannot run here).** Three tests
  in `tests/kitty_image_consent.rs` failed on Windows. The too-long-to-show fixture put U+0001
  in directory names, which Windows does not allow: the refusal happens before any filesystem
  call, so the claim is now fed on every platform and the real file exists only on Unix. The
  two marked-temp-file tests held the file open through `NamedTempFile` (202.C25): the
  product's delete marks it delete-pending, and it stays visible while the test's handle is
  open. `marked_png()` now returns a `TempPath` (no open handle, still removed on drop). Not a
  product bug: the product opens a `t=t` file with delete sharing and marks it for deletion, so
  a client that holds its file open still gets the read, and the file goes when it closes it.
- **202.C29 (for the maintainer; skills are maintainer-owned).** The branch had edited two
  skills; both edits are reverted and proposed here instead:
  - `freminal-trust-boundary`: the `[security]` defaults list says `allow_kitty_file_transfer
    (off)`; it is now `ask` (the shared consent prompt) by default.
  - `freminal-bench-table`: a section for `freminal-terminal-emulator/benches/
    pty_read_channel_benches.rs`, group `bench_pty_read_channel`, ID `drain_batch64_4k` (2048
    reads of 4096 bytes through `pty_read_channel`, drained as the consumer does, no parsing).
    It measures the channel handoff alone and is not a regression gate (R202.12). A base that
    predates the bound builds it after replacing the call with `crossbeam_channel::unbounded()`
    and dropping `pty_read_channel` from the `use` line. The gate for the channel is the
    end-to-end flood: the `#[ignore]`d `flood_seq` and `flood_zeros` tests in
    `freminal/src/gui/pty.rs`, run with `cargo test --release -p freminal -- --ignored
    --nocapture --exact gui::pty::tests::flood_seq` (and `flood_zeros`) against a base built
    the same way, five interleaved passes each on a quiet machine, medians within 5 %. The full
    proposed text is in `649b794a` and `d5fe1d8f`.
- **202.C30 (fixed).** R202.12's 64-read table gave the 64 MiB new median as 889 ms (−1.8 %); the
  samples' median is 901 ms (−0.4 %). Corrected; the gate outcome is unchanged.
- **202.C31 (declined).** CodeRabbit asked to re-pad three tables (`MASTER_PLAN.md` completion
  row, two tables here, the bench-table skill). `cargo xtask lint-markdown` (MD060) passes on all
  of them, and the skill edit is reverted (202.C29).
- **202.C32 (fixed).** The logging test's host-medium query now carries a base64 path; a raw
  malformed case is kept beside it.
- **202.C33 (fixed).** An answer could win the race against the expiry tick and run a command
  after its 30 s. `settle_image_consent_at` refuses an answer at or after the deadline as a
  timeout and leaves the pane's grant and denial as they were. Tests on an injected instant.
- **202.C34 (fixed).** A host-medium command whose declared dimensions cannot decode (raw
  format with missing, zero or oversize `s`/`v`; a frame rectangle over the limit) prompted and
  held, then failed after Allow. The gate now refuses it first with the same uniform `EBADF`,
  through the same checks the decode uses (`raw_dimensions`, `frame_rect_oversize`); no notice.
- **202.C35 (fixed).** Two tests drained the window commands before checking notices; they now
  assert on one snapshot.
- **202.C36 (fixed).** When the last grapheme was longer than the 200-byte tail, the claim line
  showed no path at all; it now shows that whole grapheme.
- **202.C37 (fixed).** The fuzz ledger now fails a consent request that matches no command sent
  (the prompt showed something the program did not send). Commands with the same path and
  medium are attributed together. The first 120 s run caught an attribution bug of this entry
  (not a product bug); its input is the seed `consent_twin_paths_refused_then_asks`. A second
  120 s run (73,619 executions) found nothing.
- **202.C38 (fixed).** A refusal notice must now come from a refused non-query command in the
  same operation (or the waiting request it settles), not merely after some earlier
  transmission. A query held behind a waiting request is not told apart from the command held
  with it.
- **202.C43 (fixed; amends 202.C38).** CodeRabbit's re-review of C38 is right. The
  ledger still accepted a notice whenever a command that may ask was sent in the operation
  (`consent_ledger.rs` notice arm), even when the pane's grant allowed it or it was held behind
  a waiting request. It also accepted a notice from the waiting request on a short lapse, which
  settles nothing (`consent_session.rs` `step`). The fix ties each notice to a refusal the
  operation actually makes: the waiting request, refused by Deny, a lapse past the deadline or
  a switch to `deny`; or a command sent while the `deny` policy or the pane's denial refuses it.
  Tests for an allowed or held transmission and for a short lapse fail without it; a 120 s
  run (57,174 executions) found nothing.
- **202.C44 (declined, with a revisit trigger).** CodeRabbit: a short lapse taken after enough
  real time can legitimately time out a waiting request, and the oracle (C43) would then fail
  that timeout notice. Unreachable today: it needs about 29 s of real time
  (`IMAGE_CONSENT_TIMEOUT` 30 s minus `SHORT_LAPSE` 1 s) inside one fuzz input, and every run
  uses `-timeout=25` (`INPUT_TIMEOUT_SECS` in xtask, and the nightly flags), so such an input is
  killed as a timeout first. Making it exact would need the emulator to expose its internal
  request deadline, a production API change for a state the harness cannot reach. Revisit if
  the per-input timeout is ever raised past 29 s.
- **202.C39 (fixed).** The no-read-before-grant oracle saw reads only through deleted fixtures
  and stored images, so a read whose decode failed left no trace. A per-thread count of
  host-medium opens, compiled only under `test` / `test-utils` and incremented at the one place
  a medium is opened (`resolve_kitty_transmission`), gives the oracle a direct observation: no
  open without a licence, at most one under a one-time allow. A 120 s run (59,104 executions)
  found nothing.
- **202.C40 (fixed).** `test-scripts/kitty_graphics.py`'s shared-memory step waits through the
  consent window (35 s, returning at the first whole reply) before unlinking the object.
- **202.C41 (fixed).** The schema test checker requires exactly one match for `oneOf`.

Spec-review findings settled by the rulings, no change: the prompt's "and delete it after
reading" (R202.9), Escape on the prompt meaning a sticky Deny (R202.5), and the 30 s timeout
starting at the request rather than when the prompt is shown (R202.4).

---

## Task 203 — Triple-Click Line Selection on Wide Words (v0.13.4; activated 2026-12-22)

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

### Task 203 — activation findings (2026-12-22, against `e9b13402`)

- **The cause is confirmed, and it is not about width.** The primary-press arm of
  `write_input_to_terminal` (`freminal/src/gui/terminal/input.rs`, the `if
  view_state.selection.has_selection()` block before `register_click`) clears any existing
  selection, sets `click_count = 0` and `continue`s before the click is counted. The second
  click's word selection is a real selection (`anchor != end`) whenever the word covers more
  than one column, so the third press always lands in that branch. Only a one-column word
  (a single narrow character, or a delimiter) has `anchor == end`; its release collapses it
  (`finalize_selection_drag`), and the third press then reaches `register_click` and counts 3.
  So triple-click fails on every word of two or more columns: `hello` as much as `中文`, an
  emoji, or an OSC 66 block. The stub's "wide words" title is the symptom the Task 104
  implementer saw first, not the boundary of the bug.
- **Why the suite never saw it.** The view-state tests `triple_click_sets_line_selection` and
  `triple_click_release_without_move_keeps_line` (`freminal/src/gui/view_state.rs`) call
  `register_click` three times and then set the selection by hand. They never run the press
  handler, so the dismiss branch is outside them. The only test that drives the real handler
  through three presses is the Task 104 pinning test, which pins the defect.
- **Tasks 207 and 213 do not touch this path.** Word and line boundaries come from
  `word_boundaries` / `line_boundaries` over `snap.visible_chars` and `snap.visible_widths`
  (`view_state.rs`); a wide glyph and an OSC 66 block are one entry with a span, so the
  boundaries are already width-correct (Task 104's
  `a_double_click_on_a_block_selects_all_of_it_and_copies` covers the block). Task 194
  (pending wrap) changes the cursor, not selection; no dependency.
- **What "line" means today.** `line_boundaries` returns column 0 to the last stored cell of
  the one visual row clicked; a drag after a triple click snaps each row the same way. The
  snapshot carries no soft-wrap flag per row, so the GUI cannot see that a row continues.
- **Reference behaviour (cited from the sources, for the questions below).**
  - xterm (`button.c`, `EvalSelectUnit` and `ComputeSelect`): the unit cycles through the
    configured `onNClicks` map, `selectMap[numberOfClicks % maxClicks]`; with the default
    map (char, word, line) a fourth click is a character click again. `Select_LINE` starts at
    column 0, extends both ways over soft-wrapped rows (`LineTstWrapped`, `isPrevWrapped`)
    and trims trailing blanks on the last row (`trimLastLine`).
  - kitty (`kitty/options/definition.py`, `mouse.c`, `screen.c`): `left triplepress` maps to
    `mouse_selection line`. After a third press the click queue is emptied, so a fourth
    press is a fresh single press. A line selection runs from the first to the last
    non-blank cell, extended over continued (soft-wrapped) rows, into scrollback above and
    below the viewport (`continue_line_upwards`, `continue_line_downwards`, and their
    scrollback variants).
  - Both start a new selection on a single press over an old one; freminal's single press
    only dismisses (a deliberate existing rule, kept).
- **A second, pre-existing defect in the same drag arm (203.C1).** The double-click drag looks
  up word boundaries with the pointer's screen row `y`; the triple-click drag and both press
  branches use the snapshot row `snap_y`, which adds `window_extra_rows`. With a folded
  command block in view the two differ, so a word drag snaps to the word on the wrong row.
- **Performance.** The press handler and the boundary helpers run once per click or per drag
  motion; no benchmark in `freminal/benches/` reaches them, and `freminal-bench-table` lists
  none for selection. No before/after capture is needed; recorded here so the review does
  not re-ask.
- **Fuzzing.** Mouse clicks are the user's own input, not bytes a program can send; no fuzz
  target reaches `write_input_to_terminal`, and none is needed for this change.

### Rulings (orchestrator, 2026-12-22)

Sources: xterm `button.c` (`EvalSelectUnit`, `ComputeSelect` / `Select_LINE`); kitty
`kitty/options/definition.py` (`select_line left triplepress`), `kitty/mouse.c`
(`multi_click_count`, `add_press`) and `kitty/screen.c` (`screen_selection_range_for_line_`,
`continue_line_upwards` / `continue_line_downwards` and their scrollback variants).

- **R203.1: (a).** The click is counted first. A press that continues a multi-click sequence
  replaces the selection with the word or line; a press that starts a new sequence on an
  existing selection only dismisses it and does not count towards a sequence.
- **R203.2: (a).** After three the count cycles back to one, so a fourth quick click is a
  single click and dismisses the line, as in xterm (`selectMap[numberOfClicks % maxClicks]`)
  and kitty (the click queue is emptied after a third press).
- **R203.3: (a).** Task 203 keeps the visual row. The soft-wrapped logical line, into
  scrollback, is Task 221 (stub below, Lane D after 203). Task 203's wrapped-line test is
  named so that Task 221 reverses it deliberately.
- **R203.4:** no change in Task 203; the blank-trim rule is decided in Task 221.

### Questions for the maintainer (Task 203)

- **R203.1 — What a press that continues a multi-click sequence does to the selection.**
  Options: (a) count the click first; a press that continues a sequence (count 2 or 3)
  replaces the selection with the word or line, and only a press that starts a new sequence
  dismisses an existing selection; a dismissing press does not seed a sequence (today's
  behaviour for the click after a dismissal is kept). (b) Leave the dismiss rule and special
  case "the selection is the word the last click made". Recommendation: (a). It is the
  approach 104.C33 recorded, it is how xterm and kitty treat the second and third press, and
  (b) would need the handler to remember which selection it made.
- **R203.2 — The fourth rapid click.** Options: (a) the count cycles after three, as in xterm
  and kitty, so a fourth click is a single click again, which in freminal dismisses the line;
  (b) the count stays at 3 (today's cap in `register_click`), so a fourth click re-selects
  the line. Recommendation: (a), matching both references; it changes `register_click`'s cap
  to a cycle.
- **R203.3 — Does a triple click select the visual row or the whole soft-wrapped line?** xterm
  and kitty agree: the whole logical line across soft wraps (kitty into scrollback too).
  freminal selects the one visual row clicked. Options: (a) keep the visual row in Task 203
  (the stub's scope) and schedule the logical line as a new task; (b) do it here. Doing it
  here means publishing a per-row soft-wrap flag in `TerminalSnapshot`
  (`freminal-terminal-emulator`) and carrying it through the drag snapping, which is a
  snapshot-boundary change and well beyond the stub. Recommendation: (a), with a new task in
  v0.13.4 Lane D, and Task 203's tests pin the visual-row behaviour on a wrapped line so the
  later task flips them deliberately.
- **R203.4 — Blank cells at the line's ends.** xterm starts at column 0 and trims trailing
  blanks; kitty trims both ends; freminal starts at column 0 and ends at the last stored
  cell. Recommendation: no change in Task 203 (the copied text is what the extraction makes
  of the range either way); fold the choice into R203.3's new task, where the line extent is
  being redefined anyway.

### Execution model (Task 203)

Sequential, one implementer at a time, in this worktree (R203.1–R203.4 ruled). Lane D has
no other task running. Task 211 (Lane E) edits the same file:
expect a textual conflict only.

### Subtasks (Task 203)

#### 203.1 — Audit (READ-ONLY)

Done at activation: the findings above.

#### 203.2 — Count the click before dismissing (104.C33)

Done (`bdc7ee53`): the press counts first; the count cycles 3 → 1; 13 handler tests.

Scope: `freminal/src/gui/terminal/input.rs` (the primary-press arm of
`write_input_to_terminal` and its tests), `freminal/src/gui/view_state.rs` (`register_click`
and its tests).

What: per R203.1 and R203.2. Call `register_click` before the dismiss
check; if the count is 1 and a selection exists, clear it, reset `click_count` to 0 and
`last_click_time` / `last_click_pos` to `None`, and `continue` (the dismissal neither starts
a selection nor seeds a sequence); otherwise run the existing count 1 / 2 / 3 branches.
`register_click` cycles 3 → 1 instead of capping. Rename and reverse the Task 104 pinning
test to `a_third_click_on_a_block_selects_its_line`.

Deliverable: the fix and handler-level tests driven through `write_input_to_terminal`
(`drive` / `drive_on`), each shown to fail on `e9b13402`:

- triple-click on an ASCII word, a CJK word, a wide emoji, a word with combining marks, and
  an OSC 66 block (top row and lower row) selects the row (`line_boundaries`), and the
  release keeps it and publishes one extraction;
- a triple-click on a row in scrollback (scrolled back, `scroll_offset > 0`) selects that
  row by its stable row number;
- a triple-click with a fold's extra rows in the window (`window_extra_rows > 0`) selects
  the clicked row;
- a fourth rapid click behaves per R203.2;
- a click after the timeout on an existing selection still only dismisses it, and the next
  click starts a fresh single click (not a double);
- `register_click` unit tests for the cycle.

Verification: `cargo xtask test`; `cargo clippy --workspace --all-targets --all-features --
-D warnings`; the implementer reports each new test failing before the fix.

Prohibitions: no change to word or line boundary rules, the drag arm, the release path or
the selection model; no snapshot change.

Stop: report files changed, the before/after test runs and the verification output.

#### 203.3 — A wrapped line pins the visual-row rule (R203.3)

Done (`c1676be1`).

Scope: `freminal/src/gui/terminal/input.rs` tests.

What: a handler-level test on a snapshot whose text runs on across two rows (as a soft wrap
flattens): a triple-click on either row selects only that row. Named
`a_triple_click_on_a_wrapped_row_selects_only_that_row`, with a comment that Task 221
reverses it when the logical line lands.

Verification and prohibitions as 203.2; test-only.

#### 203.4 — The double-click drag uses the snapshot row (203.C1)

Done (`98e684a5`).

Scope: `freminal/src/gui/terminal/input.rs` (the `click_count == 2` branch of the
`PointerMoved` selection update, and a test).

What: compute `snap_y` as the triple-click branch does and pass it, not `y`, to
`word_boundaries`. Test: with `window_extra_rows > 0`, a double-click then a drag onto a word
on another row snaps to that row's word; fails on `e9b13402`.

Verification and prohibitions as 203.2.

#### 203.5 — Changelog fragment

Done: `changelog.d/triple-click-line-selection.toml`.

Scope: `changelog.d/`. A `fixed` fragment: triple-click selects the line on a word of more
than one character. Verification: `cargo xtask changelog check`.

#### 203.6 — Reviews and full gates

Reviews done 2026-12-22 (findings and dispositions under "Review findings (Task 203)"); the
fixes are 203.7.

A spec/behaviour review and an adversarial review (reviewer sub-agents) over the branch
diff; every finding fixed or recorded as `203.C<n>`. Gates: `cargo xtask test`, clippy, fmt,
machete, `cargo deny check`, `check-windows`, `check-macos`, `check-docs`, `lint-markdown`,
`changelog check`, `vt check`, `nix build .#freminal`.

#### 203.7 — Review fixes

Done (`8341d8e2`).

Scope: `freminal/src/gui/terminal/input.rs`, `freminal/src/gui/view_state.rs`,
`changelog.d/triple-click-line-selection.toml`. What: a single-click drag that keeps a
selection ends the click sequence (`finalize_selection_drag`), so a quick click near the
drag's start dismisses it as before; word and line presses set the shape to linear (203.C2);
accurate cycle documentation; one click per drive in the multi-click tests; real-fold tests;
the handler re-implementations in `view_state.rs` replaced by handler-level tests (203.C3);
the changelog says "wider than one cell". Each new behaviour test failed with its fix
reverted.

#### 203.8 — A wobble is still a click

Done (`610ad747`). A verification review of `8341d8e2` (V) found that ending the sequence after any
kept single-click drag lost a double click whose first press wobbled across a cell edge (a
regression from `e9b13402`). The sequence now ends only when the drag's end left the
double-click radius; the block-shape tests drive an Alt wobble through the handler; the
reference claims name xterm's `EvalSelectUnit` and kitty's `add_press`.

#### 203.9 — A word or line drag keeps the clicked unit whole (203.C4)

Done (`0de33de4`).

From the PR #697 review. Scope: `freminal/src/gui/view_state.rs` (`SelectionUnit`, the
`SelectionState::unit` field), `freminal/src/gui/terminal/input.rs` (press branches, the drag
arm, tests), `freminal/src/gui/panes/reflow_anchors.rs` (the unit is translated with the
selection). A double or triple click records the word or line it selected; a drag sets both
endpoints so that unit stays whole on whichever side the pointer is, as xterm
(`ComputeSelect`) and kitty (the selection's `initial_extent`) do.

### Review findings (Task 203)

Spec/behaviour review (S) and adversarial review (A), 2026-12-22, over `e9b13402..1b2015e0`:

- **A-R1 / S-R3 — a quick click after a short drag replaced it with a word.** Fixed in 203.7:
  a kept single-click drag ends the sequence (xterm counts from the release and would select
  the word; freminal keeps its own dismiss rule here, as on `e9b13402`).
- **A-R2 / S-R4 — Block shape carried into word and line selections.** Fixed in 203.7 (203.C2).
- **A-R3 — other actions between clicks do not break a sequence.** Accepted as xterm does;
  documented in the press handler (203.7).
- **A-R4 — sequences in one drive relied on the wall clock.** Fixed in 203.7.
- **A-R5 / S-R9 — the fourth-click test fails on `e9b13402` at its fixture.** Accepted: the
  defect prevents reaching the state; the cycle is pinned by the `register_click` tests.
- **S-R1 — fifth and sixth quick clicks differ from xterm and kitty.** Within R203.2 (which
  rules the fourth); the shift by one follows from R203.1's dismissal. Documented on
  `register_click` (203.7).
- **S-R2 — stale "capped" doc on `click_count`.** Fixed in 203.7.
- **S-R5 — view-state tests re-implement the handler.** Fixed in 203.7 (203.C3).
- **S-R6 — fold tests had no real fold.** Fixed in 203.7.
- **S-R7 — wrapped-row test checked twice.** Fixed in 203.7.
- **S-R8 — changelog understated the fix.** Fixed in 203.7.
- **S-R10 — the dismissal's `click_count = 0` and the drag arm.** Commented in 203.7.
- **V-R1 — a wobbling first click lost the double click.** Fixed in 203.8 (`610ad747`).
- **V-R2 — block-shape fixture not reachable through the handler.** Fixed in 203.8: driven
  through an Alt wobble.
- **V-R3 — the `click_count = 0` comment and field doc.** Fixed in 203.8.
- **V-R4 — unsourced reference claims in comments.** Fixed in 203.8.
- **V-R5 — the fold fixture's row count.** Fixed in 203.8 (32 rows).

### Cleanup entries (Task 203)

- **203.C1 — The double-click drag reads the wrong row with a fold in view.** Surface: Task
  203 activation. Impact: with a folded command block in the window, dragging after a
  double-click snaps to a word on another row. Scope: the `click_count == 2` branch of the
  `PointerMoved` selection update in `input.rs`. Approach: use `snap_y`. Verification: a
  handler test with `window_extra_rows > 0`. Scheduling: this task, subtask 203.4. Fixed in
  `98e684a5`.
- **203.C2 — A block selection's shape survives into a word or line selection.** Surface: both
  Task 203 reviews. Impact: after an Alt+drag, a double or triple click selected a rectangle.
  Pre-existing; reachable once the third click is counted. Scope: the count 2 and 3 press
  branches in `input.rs`. Approach: set the shape to linear there. Verification: two handler
  tests that fail without it. Scheduling: this task, 203.7; fixed in `8341d8e2`.
- **203.C3 — View-state tests re-implement the press handler.** Surface: Task 203 spec review.
  Impact: they set the selection by hand and hid 104.C33. Scope: `view_state.rs` tests.
  Approach: delete them and the `release_end_col` mirror; add handler-level replacements for
  word selection, word and line release, and upward word and line drags. Verification: the
  replacements pass through `write_input_to_terminal`. Scheduling: this task, 203.7; fixed in `8341d8e2`.
- **203.C4 — A word or line drag drops part of the clicked unit when it goes backwards.**
  Surface: PR #697 review (CodeRabbit). Impact: double-click `qux` and drag up, and `ux` is
  not selected; triple-click a row and drag up, and all of that row but its first column is
  lost. Pre-existing: the drag arm only ever moved the far endpoint, and the deleted
  view-state test `triple_click_drag_upward_preserves_anchor_line` pinned the same range.
  xterm and kitty both keep the whole unit. Scope, approach and verification: subtask
  203.9. Scheduling: this task, 203.9; fixed in `0de33de4`.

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

### Rulings (orchestrator, 2026-12-22; Task 196)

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
    nightly fuzz job; it needs nightly data this branch does not have. **Fixed in 217.6.**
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

## Task 209 — Website Configuration Reference, freminal Side (v0.13.4)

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
- A "since" version: the release that first carried the option. An option that has not shipped
  yet declares the upcoming release, and the site shows it as unreleased (R209.3).
- The `freminal-config-options` and `freminal-site-data` skills updated so a new option carries
  the new data from the start.

**Durable decisions.**

- Rendering the reference is website-repository work, outside this repository's scope.
- Exported types stay separate from internal ones, and internal fields are never exported
  (`freminal-site-data`). The new fields bump the bundle's schema version to 2, because the
  website validates the bundle strictly and rejects any key it does not know (R209.1).

**Open questions (decide at activation).**

- Whether to generate the Home Manager module from the same data instead of keeping it by
  hand, which would also keep the two from drifting.
- Where the Settings location is declared: next to the option in `config.rs`, or derived from
  the Settings UI code.
- How the "since" version is derived (changelog fragments, git history, or a declared field).

### Activation (2026-12-22)

Branch `task-209/website-config-reference`, cut from `main` at `e9b13402`.

**Reconciliation against the code.**

- `config.json` exports 84 options in 24 sections (`keybindings` has none of its own). Every
  option comes from `Config`'s JSON schema; `version` and `managed_by` are left out
  (`NOT_SECTIONS` in `xtask/src/site_data/config.rs`).
- **Settings window.** `freminal/src/gui/settings.rs` has 14 tabs (`SettingsTab`). Grouping
  inside a tab is ad hoc. Font, Cursor, Theme, Shell, Scrollback, Logging, Bell and Keybindings
  have no headings. UI and Tabs use separators and plain labels. Shell Integration,
  Notifications, Security and Startup use `ui.heading` or titled `ui.group`s. Several tabs show
  more than one section: UI shows `ui`, `chrome`, `selection` and `shader`; Security shows
  `security`, `paste_guard` and `close_guard`. One option, `bell.on_command_finished`, appears
  on two tabs. Three options have no control: `theme.name`, `logging.write_to_file` and
  `onboarding.first_run_complete`, all deprecated.
- **Home Manager.** `nix/home-manager-module.nix` is hand-written. Every option is
  `programs.freminal.settings.<section>.<key>`, declared as an `mkOption` and passed through an
  `inherit (s.<section>) …;` list. The exception is keybindings, a single `attrsOf str` at
  `programs.freminal.settings.keybindings`. Every option is mirrored except
  `logging.write_to_file`, which is deprecated.
- **NixOS module.** `nix/nixos-module.nix` installs the terminfo entry and carries no settings,
  so no option has a NixOS equivalent.
- **"Since".** Release jobs check out a shallow clone, so the export cannot read git history.
  Nightlies are tagged `nightly-YYYYMMDD` only after the commit merges, so a pull request cannot
  name the first nightly that carries its option.
- **Contradiction.** The durable decision above says new fields bump the schema version. The
  `freminal-site-data` skill says adding a field is not breaking. R209.1 settled it: the version
  bumps, and the skill's wording is 209.C1.

**Ruled (orchestrator, 2026-12-22).**

- **R209.1.** The shape below is accepted, and `schema_version` goes to **2**. The website's
  schemas are `z.strictObject` and its sync accepts only `schema_version` 1, so an added field
  breaks that consumer. The website lands first, accepting versions 1 and 2, and freminal's bump
  follows. The skill's "adding a field is not breaking" wording is 209.C1.
- **R209.2: (b).** `freminal-common` gains no egui or GUI dependency; only plain enums and
  labels move. A test fails when a non-deprecated option has no table entry; an option with
  no control is marked so deliberately.
- **R209.3: (a).** A declared release version, backfilled from the tags. A new option declares
  the workspace version without its pre-release suffix.
- **R209.4: (a).** The module stays hand-written. The export parses its `inherit` lists and
  fails on any shape it does not know. A test fails when a non-deprecated option is missing
  from the module.

**Rulings as they were put (options and recommendation).**

- **R209.1 — Schema shape and version.** Recommended: per option, add three fields:
  - `settings`: a list of `{tab, group}`, empty when the option has no control. It is a list
    because one option appears on two tabs. `group` is `null` when the control sits under no
    heading.
  - `home_manager`: the option path as a string, or `null`.
  - `since`: a release version such as `0.9.0`.

  Per section, add `home_manager` (for `keybindings`, the only way to state its path). Add no
  NixOS field, because no option has one. Recommended: **no schema-version bump**, because the
  change only adds fields (the skill's rule). Correct the durable decision's wording. If the
  website's Zod schemas reject unknown keys (`.strict()`), bump to 2 and land the website first.
- **R209.2 — Where the Settings location is declared.** Options:
  - (a) Next to each field in `config.rs`, as a schemars extension. Tab names are free strings
    there, so they can drift from the UI.
  - (b) A data table in a new `freminal-common` module, together with the `SettingsTab` and
    group-heading types the GUI then uses for its labels. Tab and heading names cannot drift.
    A key moved between tabs still has to be updated by hand.
  - (c) Derived by parsing `settings.rs`. Rejected: the UI is imperative egui code.

  Recommended: (b), exporting tab and group only, not the widget label.
- **R209.3 — How "since" is derived.** Options:
  - (a) A declared release version per option, backfilled once from the release tags. A new
    option declares the workspace version without its pre-release suffix. The site shows an
    option whose version is not yet in `changelog.json`'s released list as unreleased, in
    nightlies.
  - (b) Git history at export time. Rejected: release jobs use shallow clones, and renames
    defeat it.
  - (c) Changelog fragments. Rejected: they do not reliably name keys, and history before
    v0.13.2 has no fragments.

  Recommended: (a). A first-nightly identifier cannot be declared before the merge. If the site
  wants one, it can derive it from its own synced history.
- **R209.4 — Home Manager.** Options:
  - (a) Keep the module hand-written. The export derives each option's path by strictly parsing
    the module's `inherit (s.<section>)` lists, and fails on any shape it does not know. A test
    fails when a non-deprecated option is missing from the module.
  - (b) Declare the path in the R209.2 table. Redundant and able to drift.
  - (c) Generate the module from the schema. That is `FUTURE_PLANS.md` B.34 and too large here.

  Recommended: (a).

**Subtasks.** These are written against the recommended rulings, and none starts until R209.1
to R209.4 are ruled.

- **209.1 — Audit: the first release of each option (READ-ONLY).**
  - Scope: release tags `v0.1.0` to `v0.13.3` (`git show <tag>:<path>` of the config source,
    which lived in other files before), plus `changelog/*.toml`.
  - Deliverable: a `section.key` → first-release table for all 84 options, written to this
    section. Each row notes the evidence: the tag and the file.
  - Prohibitions: no edits other than this section; no commits by the auditor.
  - Stop condition: the table covers every exported option, and ambiguous rows (renames) are
    flagged.
  - **Done (2026-12-22).** Every config type lived in `freminal-common/src/config.rs` at every
    tag. No current key was renamed or moved. `notifications.routing_info` became
    `routing_osc_text` in 0.12.0; only the current spelling is exported.
  - There are no v0.11.0 or v0.11.1 tags, so `notifications.osc_99` is 0.11.2 (v0.10.2 lacks
    it).
  - `ConfigPartial` carries each section from that section's first release on (checked at
    v0.7.0 to v0.13.2).
  - First releases, as `section.key`:

    - **0.1.0:** `font.family`, `font.size`, `font.ligatures`, `cursor.shape`, `cursor.blink`, `theme.name`, `shell.path`, `logging.write_to_file`, `logging.level`, `scrollback.limit`.
    - **0.1.1:** `ui.hide_menu_bar`.
    - **0.2.0:** `ui.background_opacity`.
    - **0.3.0:** `cursor.trail`, `cursor.trail_duration_ms`, `tabs.show_single_tab`, `tabs.position`, `bell.mode`, `security.allow_clipboard_read`.
    - **0.4.0:** `theme.dark_name`, `theme.light_name`, `theme.mode`, `security.password_indicator`.
    - **0.5.0:** `ui.background_image`, `ui.background_image_mode`, `ui.background_image_opacity`, `shader.path`, `shader.hot_reload`.
    - **0.7.0:** `startup.layout`, `startup.restore_last_session`.
    - **0.8.0:** `ui.auto_detect_urls`, `onboarding.first_run_complete`.
    - **0.9.0:** `tabs.confirm_broadcast`, `tabs.focus_follows_mouse`, all of `tab_title`, `paste_guard`, `close_guard` and `command_blocks`, `bell.on_command_finished`, `shell_integration.set_term_program`, and the `notifications`
      options listed below.
    - **0.10.0:** `chrome.profile`.
    - **0.11.2:** `notifications.osc_99`.
    - **0.12.0:** `font.line_height`, `progress.enabled`, `notifications.show_resize_overlay`, and `notifications.routing_*` for `osc_text`, `osc99`,
      `clipboard_copy`, `clipboard_remote`, `layout`, `recording`, `paste_blocked` and
      `config_reload`.
    - **0.13.0:** `cursor.unfocused_style`, `shell.term`, `security.allow_clipboard_write`, `security.allow_kitty_file_transfer`, `security.allow_window_ops`, `shell_integration.sudo_preserve_terminfo`, `notifications.osc99_filters`.
    - **0.13.1:** `keyboard.macos_option_as_alt`.
    - **0.13.2:** `shell_integration.reset_input_modes_on_command_end`, `selection.primary_on_select`, `selection.middle_click_paste`.
    - **0.13.3:** `security.kitty_clipboard_read`, `security.kitty_file_transfer`, `security.kitty_file_transfer_password`.

    The 0.9.0 `notifications` options are `enabled`, `osc_9`, `osc_777`, `on_command_finished`,
    `command_finished_threshold_secs`, `routing_error`, `routing_command_finished` and
    `command_finished_template`.
- **209.2 — `freminal-common` reference data and the GUI's use of it (IMPLEMENTATION).**
  - Scope: a new `freminal-common/src/config_reference.rs` and its `lib.rs` export,
    `freminal/src/gui/settings.rs` (tab and heading labels only).
  - Contract:
    - Move `SettingsTab` (variants, `ALL`, `label`) into the new module, with a `SettingsGroup`
      enum for every heading the window uses today.
    - Add one `OptionReference { key, settings: &[SettingsLocation], since }` per exported
      option, keyed by dotted `section.key`, with the 209.1 versions.
    - The GUI renders tab labels and headings from these types, with no behaviour change.
    - Tests: keys are unique, every `since` parses as a version, and every group belongs to
      its tab.
  - Prohibitions: no other GUI change; no new `bool`s (`freminal-state-representation`).
  - Stop condition: `cargo xtask test` and clippy are green.
  - **Done (2026-12-22).** `SettingsControl::NotShown` is the deliberate mark for no control.
    Every row was checked against `settings.rs`. Review fixes: the rows name their release in
    full, and a count-only test was dropped in favour of 209.3's schema check.
- **209.3 — Export the new fields (IMPLEMENTATION).**
  - Scope: `xtask/src/site_data/{config.rs,output.rs,mod.rs}` and, if needed, a new
    `xtask/src/site_data/home_manager.rs`.
  - Contract:
    - New `Serialize`-only output types for `settings`, `home_manager` and `since` per option,
      and `home_manager` per section, filled field by field from the reference data.
    - A strict Home Manager parser.
    - `SCHEMA_VERSION` raised to 2 (R209.1).
  - Tests, against the real data:
    - Every exported option has exactly one reference row, and no row names a missing option.
    - Every non-deprecated option has a Home Manager path.
    - Every `since` is a released changelog version or the workspace version's release core.
    - An unknown module shape fails.
    - The output is deterministic.
    - No internal field reaches `config.json` (no source paths, no Rust identifiers).
  - Stop condition: tests, clippy and `site-data --out target/sd` are green.
  - **Done (2026-12-22).**
    - The module is read with `include_str!`, so bundle tests that build from temporary roots
      need no `nix/` directory.
    - The export fails on an option with no row, on a row with no option, and on a module key
      the configuration does not have.
    - The `since` check runs as a test against the real changelog, not at export time, because
      temporary roots have no changelog.
    - The scope grew by test-only struct literals in `published.rs`.
- **209.4 — Durable documents (IMPLEMENTATION, docs only).**
  - Scope: the Task 19 section of `DESIGN_DECISIONS.md`.
  - Contract: record where the reference data lives, and why the schema version moved to 2.
  - Skills are maintainer-owned (orchestrator, with the 2026-12-22 rulings). So the skill
    updates this task's goal names are 209.C2, written as proposed text rather than edited
    here.
  - Stop condition: `cargo xtask lint-markdown` is green.
  - **Done (2026-12-22).** The Task 19 section of `DESIGN_DECISIONS.md` gains the reference-data
    paragraph.

**Changelog.** No freminal behaviour changes, so the PR takes `no-changelog` (ruled).

**Reviews (2026-12-22).** Two reviews ran: a correctness review (C) and an adversarial review
(A). Neither found a blocking defect. Each finding and its disposition:

- **A1 — Pin the release counts.** A new option copied with an old `since` passed every check.
  - Fixed: a test pins how many options each past release introduced.
- **A2, A3 and C9 — Wrong Settings locations or a leak could pass the tests.**
  - A2: a new literal heading, or a moved control, published a wrong location silently.
  - A3: the leak test could not catch Debug-formatted values.
  - C9: the leak test's `.rs` and `::` patterns were fragile.
  - Fixed:
    - A test fails on a literal heading in `settings.rs`.
    - A structural test requires every tab, group, Home Manager path and `since` value to
      take its known form.
    - The leak patterns are precise.
    - A moved control still needs its row updated by hand. R209.2 accepted that, and 209.C2's
      proposed skill text says so.
- **A4 and C7 — Merge order.** The website must accept schema version 2 before this merges.
  - Fixed: `DESIGN_DECISIONS.md` now states the order as a rule.
  - The merge order itself is the orchestrator's.
- **A5 — Nested-table keys.** Three checks contradicted each other on `section.a.b` keys.
  - Fixed: the key test allows nested keys. The parser rejects `inherit (s.a.b)` loudly, and
    its doc says nested tables need parser work.
- **A6 — Home Manager wiring.** A section's `inherit` list was not tied to what the module
  writes.
  - Fixed: each binding must be written into the result.
- **A7 and C2 — Comments the parser misread.** `/* */` comments, and `#` inside strings.
  - Fixed: one scanner reads comments and strings together.
- **A8 and C5 — Unused public API.**
  - Fixed: `option_reference` was removed.
  - `SettingsGroup::ALL` is now used by the structural test.
- **A9 — Contradiction in `DESIGN_DECISIONS.md`.**
  - Fixed: the schema version is bumped on any shape change.
- **A10 — Nothing forced a schema-version bump.**
  - Fixed: a test pins each file's shape to `SCHEMA_VERSION`.
- **A11 — `since` was checked only in tests.**
  - Fixed: the export now rejects a `since` later than the workspace version.
  - The changelog-membership check stays a test, because test roots have no changelog and CI
    gates `main`.
- **C1 — The branch conflicts with `main` in `MASTER_PLAN.md`.** The Completion Tracking rows
  for 213 and 194 changed on `main` after the cut.
  - The orchestrator resolves it at merge, keeping both sides. A task lead never merges.
- **C3 — An `inherit` with no keys was accepted.**
  - Fixed: it is now an error.
- **C4 — Shapes the parser let through.** `with s;`, a bare `s`, `s . x`, and `cfg.settings`
  outside its binding.
  - Fixed: each is an error, and `DESIGN_DECISIONS.md` no longer overstates the parser.
- **C6 — A wrong citation in the plan.**
  - Fixed.
- **C8 — The skill is stale.**
  - Already 209.C1 and 209.C2, which carry the proposed text.

**Third review (2026-12-22), of the fix commit `9b1f83da`.** Every item above was confirmed
fixed, except A2, A6, A7, A10 and A11, which had gaps. The gaps were these, all fixed:

- **R1 (blocking).** The shape file was derived from today's data, so the first fragment
  carrying issues or PRs would have failed it.
  - The declared shape now comes from the output types, and a separate test checks the
    bundle's data against it.
- **R2.** The shape file could be edited in place without bumping the schema version.
  - Each published shape file is now frozen by a pinned digest.
- **R3.** A field that became nullable, or a key missing from some items, could slip
  through.
  - Covered by deriving the shape from the types.
- **R4.** A `${…}` inside a string could hide uses of the settings attrset.
  - It is now an error.
- **R5.** Ways round `cfg.settings` were not caught.
  - They are rejected.
- **R6.** The scanner's module doc described the old behaviour.
  - Updated.
- **R7.** The wiring check matched text that is not the result.
  - It is anchored, and must lie inside the result.
- **R8.** The heading check missed raw strings, longer method chains, `ui.strong`,
  `CollapsingHeader` and `.heading()`.
  - All covered.
- **R9, R12 and R13.** Scanner tests that could not fail, and Nix escape and name edge cases.
  - Fixed, with tests that fail without the fixes.
- **R10.** A version bump alone failed the pinned counts.
  - Only released versions are counted. The release step is 209.C3.
- **R11.** Nothing tested that the export runs the `since` check.
  - Now tested.
- **R14 to R17.** Nits: the test-module split marker, a duplicated helper, a regex comment,
  and regexes rebuilt in loops.
  - Fixed.

**Cleanup entries.**

- **209.C1 — Skill wording on schema-version bumps.**
  - Found at activation (R209.1).
  - Impact: `freminal-site-data` says adding a field or file is not breaking, so needs no
    `SCHEMA_VERSION` bump. The website validates with `z.strictObject` and accepts only the
    versions it knows, so any added key breaks its build.
  - Scope: the skill's "Adding a new exported kind" step 5 and its "When to stop and ask"
    section.
  - Approach: the skill should say that any shape change bumps the version, and that the
    website lands first, accepting both versions.
  - Verification: the maintainer reviews the skill edit.
  - Status: skills are maintainer-owned. The orchestrator brings this to the maintainer, and
    the edit is not made in this task.
- **209.C2 — Skills do not yet name the reference data.**
  - Found at activation: the task's goal includes updating the skills, which R209.1 says are
    maintainer-owned.
  - Impact: until the skills change, an agent adding an option learns the reference row only
    from the failing test.
  - Scope:
    - `freminal-config-options`: a checklist step to add an `OptionReference` row with its
      Settings location and `since`, and to keep the Home Manager `inherit` list. Also a note
      that moving a control to another tab or heading updates its row.
    - `freminal-site-data`: the new `config.json` fields in the table, and schema version 2.
  - Approach: the task's final report gives the proposed text.
  - Verification: the maintainer reviews it.
  - Status: the orchestrator takes it to the maintainer with 209.C1.
- **209.C3 — A release adds its option count to the pinned table.**
  - Found by the third review (R10).
  - Impact: the test pinning how many options each release introduced counts only released
    versions. When a release is cut, its options start counting, and the test fails until the
    new count is added.
  - Scope: the `freminal-release` skill's release procedure.
  - Approach: add a step next to the changelog fold: add the release's row count to the
    pinned table in `xtask/src/site_data/config.rs`. The test's failure message already says
    so.
  - Verification: the maintainer reviews the skill edit.
  - Status: skills are maintainer-owned. The orchestrator takes it to the maintainer with
    209.C1 and 209.C2.
- **209.C4 — CRLF checkouts break three tests on Windows.**
  - Found by PR #701's `Test windows-latest`.
  - Impact: the repository's `* text=auto` checks text out with CRLF on Windows. That breaks
    three tests:
    - The frozen shape file no longer equals the derived shape.
    - Its digest no longer matches.
    - The Settings heading test's `include_str!` of `settings.rs` no longer contains its LF
      split marker, so it sees the marker 0 times instead of once.
  - Fix:
    - `.gitattributes` forces LF on `xtask/src/site_data/shape_v*.txt` and
      `nix/home-manager-module.nix`, in the existing style.
    - The shape tests, the Home Manager reading and the heading test also normalise `\r\n`
      before comparing, hashing or splitting.
    - Tests run each of them on CRLF text.
  - Status: fixed (commit below).
- **209.C5 — A binding name could match inside a longer name.**
  - Found by the PR #701 review.
  - Impact: `other-fontSection = { inherit (s.font) size; }` was recorded under
    `fontSection`, which gave a false `font.size` path.
  - Fix: a binding is recognised only as a whole statement at the start of a line. Anything
    else using the settings attrset fails loudly. Regression tests cover the inherit and the
    direct forms.
  - Status: fixed (commit below).
- **209.C6 — Wiring was read from the whole module, not from `result`.**
  - Found by the PR #701 review.
  - Impact: an assignment outside the result, such as `unused = { font = x; }`, counted as
    written.
  - Fix: writes are read only from the `result` expression. Its accepted grammar is a top
    attrset plus `// lib.optionalAttrs (…) { … }` terms, with `<section> = <binding>;` entries
    directly inside them, and anything else is an error.
  - A stricter grammar that fails loudly was chosen over widening the matcher. The module is
    hand-written in one regular shape, and a matcher that accepts more is how false paths were
    published.
  - Status: fixed (commit below).

---

## Task 210 — FREC Compression (v0.13.4; activated 2026-12-22)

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

**Open questions from the stub.**

- Whether older, uncompressed recordings stay readable by `sequence_decoder.py`. **Answered by
  the task brief (2026-12-22): yes.** The decoder keeps reading v1 and v2 and gains v3; the
  Rust reader keeps v2 and gains v3.
- The compression level, measured against the recorder's cost on the PTY thread. See Q210.4:
  the PTY thread does not compress, so the level is measured against the writer thread.

### Activation audit (2026-12-22, against `e9b13402`)

- **A1. Where the cost lands.** PTY and GUI threads only call `RecordingHandle::emit`: build
  the `EventPayload`, then `try_send` on a bounded crossbeam channel (capacity 4096,
  `main.rs:85`, `gui/recording.rs:195`). Serialisation (`rmp_serde`) and file I/O run on the
  `freminal-recording-writer` thread (`recording.rs`, `WriterThread`). Compression would run
  there too, so it adds no work to the PTY thread. Its indirect cost is a slower writer. When
  the channel is full, events are dropped silently, and nothing counts the drops (see Q210.6).
- **A2. The seek index.** `write_event` adds an entry for the first event, then for each event
  whose timestamp is at least 1 s after the previous entry. `file_offset` is the event's byte
  offset, taken from `stream_position()` on the `BufWriter<File>`.
- **A3. Finalisation is not reached on a normal exit (pre-existing; 210.C1).**
  - For `--recording-path`, `main.rs:86` throws away the `RecordingJoinHandle` (`_join`).
  - The handle lives in the `RecordingSwap`. The PTY consumer threads, which are detached
    (`pty.rs:2270`), hold clones of the swap.
  - Nothing stores `None` into the swap or joins the writer at exit.
  - `main` returns while the writer can still be waiting for senders to drop. The process exit
    then kills it, so the footer, the seek index and up to a `BufWriter` of events (8 KiB) can
    be lost.
  - A recording started with the toggle has the same exposure if freminal is quit while it is
    still running: `stop_recording` runs only from the toggle.
  - `docs/recording.md` says "Quit freminal normally to finish the file".
- **A4. No panic hook.** No crate calls `std::panic::set_hook`. Every profile uses `unwind`.
  No production thread uses `catch_unwind`, so a panic in a PTY thread kills that thread and
  the application keeps running.
- **A5. Readers.**
  - The Rust reader `parse_recording_from_bytes` has no production caller. Its callers are the
    `frec_parse` fuzz target and tests.
  - It accepts only version `0x02`, needs the footer, and ignores `Flags`. An old Rust reader
    given a compressed v2 file would misparse it rather than reject it, which is why the version
    must be bumped.
  - `sequence_decoder.py` reads v1 and v2. It decodes a recording with no footer up to EOF
    (the crash and A3 case). Its `--summary`, `--raw-pty` and event loops each walk the raw
    event region separately.
- **A6. Event sizes.** A PTY read is one `PtyOutput` event. A paste is one `PtyInput` event,
  and clipboard reads are capped at 64 MiB (`freminal-clipboard/src/read_limits.rs`,
  `READ_CAP`). So one event can be about 64 MiB. A block must therefore be able to hold one
  oversized event, and the reader's per-block cap must allow it.
- **A7. Benchmarks.** No benchmark covers the recorder (`freminal-bench-table`), so one is
  added before the writer changes (210.2).
- **A8. Python dependency.** The default dev shell already provides `msgpack`
  (`flake.nix:506`). Python's standard `zlib` module reads RFC 1950 streams, so nothing new is
  needed.
- **A9. Size measurement.** Measured with CPython `zlib` on a 10 MB colour `git log -p`
  stream framed as 4 KiB `PtyOutput` events (text-heavy; TUI redraws compress better). Each
  1 MiB block was compressed separately:

  | Level | Ratio | Throughput |
  | ----- | ----- | ---------- |
  | 1     | 3.20x | 165 MB/s   |
  | 3     | 3.49x | 124 MB/s   |
  | 6     | 3.87x | 56 MB/s    |
  | 9     | 3.90x | 25 MB/s    |

  `flate2`'s default backend, `miniz_oxide`, is measured in 210.2 and 210.4.

### Design questions (open: orchestrator / maintainer)

The maintainer's stub ruling (deflate through `flate2`, blocks aligned with the seek index,
`Flags` plus a version bump, flush on exit and on panic) stands. These questions are the details
it leaves open. Each has a recommendation. Subtasks 210.3 onward are written to the
recommendations and are rewritten if a ruling differs.

- **Q210.1 — Codec.**
  - The task brief prefers LZ4, which `freminal-buffer` already uses for scrollback. The
    maintainer's stub ruling (2026-12-21) chose deflate through `flate2`, which
    `freminal-terminal-emulator` already depends on.
  - Deflate's advantage is that Python's standard library reads it. LZ4 would need the `lz4`
    Python package in the dev shell and for every user who decodes a recording.
  - **Recommendation: deflate, as ruled.** Use the zlib wrapper (RFC 1950) per block, which
    adds an Adler-32 checksum, so `zlib.decompress` reads a block directly.
- **Q210.2 — Framing and the seek index.**
  - **Layout.** In v3 the event region is a sequence of blocks:
    `[u32 LE stored_len][u32 LE raw_len][stored_len bytes of zlib stream]`. A block
    decompresses to `raw_len` bytes of complete v2-format event records (the 13-byte event
    header plus the `MessagePack` payload, unchanged).
  - **When a block closes.** A block holds whole events. The writer closes the open block when
    the next event's timestamp is at least 1 s after the block's first event (today's seek-index
    rule), when its raw size reaches 1 MiB, when 1 s of wall time passes with no event (so an
    idle session is on disk within about a second), on a flush request, and at finalisation. One
    event larger than 1 MiB gets a block of its own.
  - **The seek index.** Each block gets one seek index entry: `timestamp_us` is its first
    event's, and `file_offset` is the block header's offset. So an entry is written at least
    every second of recording time, and more often under a flood. The index and footer layouts
    are unchanged.
  - **Per-block cap.** `MAX_BLOCK_RAW_LEN` = 80 MiB: the 64 MiB paste cap plus framing headroom.
    *Superseded in 210.9: 144 MiB. A `Vec<u8>` is a `MessagePack` array of integers, so a
    64 MiB high-byte paste encodes to about 128 MiB.*
    A reader rejects a larger `raw_len`. It decompresses through a reader limited to `raw_len`
    bytes, and fails when the output is longer or shorter.
  - **Total cap.** `parse_recording_from_bytes` keeps every event in memory, so it also gets a
    total decompressed budget. `ParseLimits { max_total_raw_len }` defaults to 1 GiB, and
    `parse_recording_from_bytes_with_limits` lets the fuzz target pass a small one.
  - **Python decoder.** It decodes one block at a time with the same per-block cap, so its
    memory use is bounded without a total cap.
  - **Alternative not recommended:** one zlib stream with full-flush points recorded in the
    index. It is harder to read in Python, and a damaged byte loses everything after it.
- **Q210.3 — Version and flags.**
  - The version becomes `0x03`, and `Flags` bit 0 (`FLAG_DEFLATE_BLOCKS`) means the event
    region is deflate blocks. The v3 writer always sets it.
  - Readers reject v3 with bit 0 clear, and reject any other bit, as unsupported.
  - The writer only writes v3. Readers keep v2, and Python keeps v1.
  - **Alternative:** define "v3, bit 0 clear" as stored (uncompressed) blocks. Rejected for
    now: no writer would produce them, so they would be a reader path that only tests exercise.
- **Q210.4 — Default and level.**
  - **Recommendation:** compression is always on, with no CLI or config option. Recordings are
    diagnostic files, and the decoder extracts raw bytes (`--raw-pty`).
  - **Level:** `flate2::Compression::fast()` (level 1). It is about 3x faster than level 6 for
    about 20% more size (A9), and a slower writer drops events under a flood (A1). 210.4
    measures `miniz_oxide` levels 1 and 6 on the new bench. If level 6's writer throughput is
    at least twice the `bench_flood_pipeline/seq_batch64` byte rate, the task lead switches to
    level 6 and records the numbers.
- **Q210.5 — Flush on exit and on panic (fixes 210.C1).**
  - **Normal exit:** `normal_run` keeps a clone of the swap and the `--recording-path` join
    handle. `FreminalGui` hands back its toggle join handle when `run` returns (or stops its
    recording on `on_close_requested` for the last window). After `gui::run` returns, `main`
    stores `None` and joins the writer with a bounded wait (2 s), so the file is finalised.
  - **Panic:** `main` installs a panic hook that chains to the previous hook. It calls
    `recording::flush_active_recordings(Duration::from_millis(500))`. That function signals
    every live writer, through a process-wide registry of weak handles in `recording.rs`, to
    close and write its open block and flush the file. It does **not** write the footer:
    under `unwind` the application can keep running after a thread panics. The result is a
    footer-less v3 file, which the Python decoder reads to EOF (A5).
  - **Mechanism:** the flush request reaches the writer through a second, unbounded control
    channel that it waits on with `crossbeam_channel::select!`. The event channel's `try_send`
    could fail when the event channel is full. This control channel belongs to the recorder,
    not to the PTY.
- **Q210.6 — Count dropped events (scope question).**
  - Today a full channel drops events with no trace (A1), and compression makes a slower writer
    more likely.
  - Option (a): the v3 footer gains `dropped_events: u64`, counted by an `AtomicU64` shared
    by every handle clone. The footer grows from 28 to 36 bytes and the magic stays last.
    Doing this later would need a v4.
  - Option (b): the 210.4 bench shows whether drops happen; the counter becomes
    `FUTURE_PLANS` B.52.
  - **Recommendation: (a).** The version bump is happening anyway, and the change is small.
    It is outside the stub, though, so it needs a ruling.

### Rulings (orchestrator, 2026-12-22; Task 210)

- **R210.1 (Q210.1):** deflate through `flate2`, zlib-wrapped per block. The maintainer's
  2026-12-21 ruling stands. `cargo deny` and `cargo machete` stay clean, and the dependency
  version is fully pinned.
- **R210.2 (Q210.2):** the framing and caps are accepted as proposed.
- **R210.5 (Q210.5):** accepted.
  - The second, unbounded control channel inside the recording module is fine: it is not a PTY
    or GUI transport.
  - The panic hook chains to any previous hook and must never panic itself.
  - 210.C1 is fixed in this task.
- **R210.6 (Q210.6): option (a).** The v3 footer gains `dropped_events: u64`. A test fills
  the channel, drops events, and finds the count in the footer.
- **R210.3 (Q210.3; maintainer, 2026-12-22):**
  - The version becomes `0x03`, and `Flags` bit 0 means deflate blocks.
  - Readers reject v3 with that bit clear, and reject any unknown bit.
  - Rust keeps reading v2, and Python keeps reading v1 and v2.
- **R210.4 (Q210.4; maintainer, 2026-12-22):**
  - Compression is always on, with no CLI or config option, at level 1.
  - Switch to level 6 only if the 210.4 bench shows its writer throughput is at least twice
    the `bench_flood_pipeline` byte rate.
  - Record the numbers either way.

### Subtasks (Task 210)

Every implementation subtask has action class IMPLEMENTATION, no commit (the task lead
commits), and no next subtask. Its verification is `cargo xtask test`,
`cargo clippy --workspace --all-targets --all-features -- -D warnings`, and
`cargo fmt --all -- --check`, all run through `nix develop . --command` in the worktree. It
stops after verification and reports. Rust code follows `rust-best-practices`,
`freminal-numeric-conversions`, `freminal-state-representation` and
`freminal-source-comments`.

- **210.1 — Activation audit (done).** The findings are the audit above.
- **210.2 — Recorder benchmark first.**
  - *Scope:* new `freminal-terminal-emulator/benches/recording_benches.rs`, and its
    `[[bench]]` entry in `freminal-terminal-emulator/Cargo.toml`.
  - *What:* group `bench_recording` uses only the public API (`start_recording`, `emit`,
    dropping the handle, `RecordingJoinHandle::join`), so it compiles on `e9b13402` unchanged.
    The channel capacity is the event count plus one, so nothing is dropped. The file is written
    under `target/`.
  - *IDs:*
    - `write_pty_output/4MiB`: 1024 4 KiB `PtyOutput` events from the A9-style colour text
      corpus, embedded deterministically.
    - `write_tui_redraw/4MiB`: CUP and SGR-heavy redraws.
    - `write_mixed_small/10k`: keyboard, mouse and resize events.
    - `emit_only/4KiB`: the per-event cost to the PTY thread. Its receiver is held and not
      drained, and the handle comes from a test-support constructor if one is needed (stop if
      that needs non-bench scope).
  - *Deliverable:* the bench file. The task lead adds its rows to `freminal-bench-table`.
- **210.3 — v3 format types and reader.**
  - *Scope:* `freminal-terminal-emulator/src/recording.rs` (reader half, constants, errors),
    `freminal-terminal-emulator/tests/recording_parse_bounds.rs`, and new fixtures under
    `freminal-terminal-emulator/tests/fixtures/frec/`.
  - *What:*
    - Add `FREC_VERSION_V2 = 0x02`, `FREC_VERSION = 0x03`, `FLAG_DEFLATE_BLOCKS = 1`,
      `BLOCK_HEADER_SIZE = 8`, `MAX_BLOCK_RAW_LEN` (80 MiB, documented; 144 MiB from 210.9), and
      `ParseLimits`/`DEFAULT_MAX_TOTAL_RAW_LEN` (1 GiB).
    - Add `parse_recording_from_bytes_with_limits`.
    - `ParsedRecording` gains `version: FrecVersion`, an enum `V2`/`V3`.
    - v2 parses exactly as today. v3 reads blocks up to `seek_index_offset`, decompresses each
      through `flate2::read::ZlibDecoder` with a `take(raw_len + 1)` limit, requires exactly
      `raw_len` bytes and whole events, and charges every block against the total budget
      before decompressing it.
    - New `ParseError` variants: `UnsupportedFlags`, `BlockTooLarge`, `BlockLengthMismatch`,
      `DecompressBudgetExceeded`, and `Decompress(std::io::Error)`.
    - Q210.6 (a), if ruled: the footer size depends on the version.
  - *Tests:*
    - A v2 fixture produced by the `e9b13402` writer (the task lead generates and commits it)
      still parses with identical events.
    - A hand-built v3 file round-trips.
    - Every cap at its boundary: raw length 1 over the cap, declared length larger and smaller
      than the real output, a truncated block, an event straddling two blocks, bit 0 clear,
      an unknown flag bit, and the budget exceeded by one byte.
  - *Prohibitions:* the writer does not change yet; it is 210.4.
- **210.4 — Block-compressing writer.**
  - *Scope:* `recording.rs` (writer half).
  - *What:*
    - `WriterThread` buffers encoded events into the open block and closes it on the
      Q210.2 conditions, using `recv_timeout` for the 1 s idle close.
    - Each closed block is compressed at the ruled level, its header and stream are written,
      its seek entry is added, and the `BufWriter` is flushed.
    - The writer tracks its file offset itself rather than calling `stream_position()`.
    - The header is v3 with `FLAG_DEFLATE_BLOCKS`. `finalize` closes the open block first.
    - Q210.6 (a), if ruled: an `Arc<AtomicU64>` drop counter in `RecordingHandle::send`,
      written to the footer.
  - *Tests:*
    - A writer → `parse_recording` round trip for every event type.
    - The block boundary at 1 s and at 1 MiB, and an oversized single event in its own block.
    - The seek entries point at block headers.
    - The idle close writes a block with no further events, driven by a channel the test
      controls, not by sleeping (`flaky-tests-are-bugs`).
    - Every existing caller's recording test passes unchanged (`pty.rs`, `gui/recording.rs`,
      `key_input.rs`).
  - *Gate:* `bench_recording` before and after (the base copy is built under
    `target/t210/base`), plus callgrind instruction counts over the bench binary in `--test`
    mode. Writer throughput is reported in MB/s with output sizes per level.
    `emit_only` must be within +2% (the brief's thresholds: over +2% needs an explanation, over
    5% stops).
  - **Done (2026-12-22).** `BlockWriter` is a pure state machine driven by `run_writer`, which
    waits with `recv_timeout(IDLE_CLOSE)`. The dropped-event counter is shared by every handle
    and written to the footer.
  - *Gate* (base `e9b13402`, alternated runs, each started at PSI avg10 < 2):
    - `emit_only/4KiB` (the PTY thread's cost): the three quiet pairs were base 71.5 / 72.8 /
      86.9 ns against new 68.9 / 70.4 / 77.3 ns. That is no regression. Callgrind counts on the
      main thread were 185.227M base and 185.223M new.
    - The `write_*` rows measure the writer thread's drain time. It grows because it now
      compresses: `write_pty_output` went from 7.8–9.0 to 14.1 ms, `write_tui_redraw` from
      11.1–12.1 to 20.0 ms, and `write_mixed_small` from 4.15 to 1.75 ms.
    - Callgrind, whole program at one iteration: +120M Ir on `write_pty_output`, +131M on
      `write_tui_redraw` and +10.7M on `write_mixed_small`, all on the writer thread.
  - *Sizes* (bench corpora, base v2 against v3 at level 1):

    | Corpus        | v2 (base) | v3, level 1 |
    | ------------- | --------- | ----------- |
    | `pty_output`  | 4.24 MB   | 0.99 MB     |
    | `tui_redraw`  | 5.38 MB   | 1.42 MB     |
    | `mixed_small` | 629 KB    | 46 KB       |

  - *R210.4 level check* (quiet pass): `bench_flood_pipeline/flood_pipeline/seq_batch64` ran
    at 53.5 MiB/s.
    - Level 1 writer: 284 MiB/s (colour text) and 199 MiB/s (TUI).
    - Level 6 writer: 38.3 and 29.4 MiB/s, with outputs of 0.52 and 0.92 MB.
    - Level 6 does not reach twice the flood rate (107 MiB/s); it is slower than the flood
      itself. **Level 1 stays.**
- **210.5 — Flush on exit and on panic (Q210.5; fixes 210.C1).**
  - *Scope:*
    - `recording.rs`: the control channel, the registry,
      `flush_active_recordings`, and `RecordingJoinHandle::join_timeout`.
    - `freminal/src/main.rs`.
    - `freminal/src/gui/run.rs` and `freminal/src/gui/recording.rs`: returning or stopping the
      toggle recording at exit.
  - *Tests:*
    - A flush request writes the open block, and the file parses as a footer-less v3 prefix.
      `parse_recording_prefix`, a reader function for footer-less files, is added only if the
      test needs it; otherwise the check reads the block headers directly.
    - `flush_active_recordings` returns within its timeout when the writer is gone.
    - A recording stopped by the exit path has a footer.
    - The panic hook chains to the previous hook. Tested through the hook function itself, not
      a real panic in the test process.
  - **Done (2026-12-22); the design was simplified at the task lead's call.** Each writer
    registers in a process-wide `ACTIVE_WRITERS` registry, with a control sender and a `done`
    receiver, and removes itself when it exits.
    - `flush_active_recordings` (used by the panic hook) closes every open block and drains only
      the events already queued. It writes no footer, takes the registry with `try_lock`, and
      skips flushing when called on a writer thread.
    - `finish_active_recordings` waits on every `done` receiver until one shared deadline.
    - `normal_run` stores `None` into the swap after `gui::run` returns, then calls
      `finish_active_recordings` with a 2 s limit. This covers `--recording-path` and toggle
      recordings without GUI changes, so `RecordingJoinHandle::join_timeout` and the
      `run.rs`/`gui/recording.rs` edits were not needed.
    - The only long-lived `RecordingHandle` holder is the swap. Every other use is a
      per-statement `load_full`.
    - `main` installs `chain_flush_on_panic(take_hook(), 500 ms)`.
    - Fixes 210.C1.
- **210.6 — `sequence_decoder.py` reads v3.**
  - *Scope:* `sequence_decoder.py`.
  - *What:*
    - One event-region iterator serves the summary, `--raw-pty` and the event loop, for v2
      and v3.
    - v3 blocks are decompressed one at a time with `zlib.decompressobj` and a `max_length`
      cap. The per-block cap and the exact-length check match the Rust reader.
    - A truncated or footer-less v3 file decodes every complete block and then reports
      truncation the way v2 does.
    - `--summary` prints the version, the block count and the compressed and raw sizes.
    - v1 and v2 output is byte-identical to today's on the committed fixtures.
  - *Verification:* run against the 210.3 fixtures, a file written by 210.4, and the v2 fuzz
    seeds, and diff against the base decoder on v2.
  - **Done (2026-12-22).**
    - One `iter_events` generator serves every mode.
    - v2 parity: 6 files × 7 modes gave 0 diffs against the `e9b13402` decoder.
    - v3 bench files decode. `--raw-pty` exports exactly 4,194,304 bytes.
    - Hand-made edge files are rejected or reported as truncated as specified: truncated
      mid-block, no footer, flags 0 and 3, a block over the cap, trailing data, a length
      mismatch, bad zlib, and records straddling a block end.
    - Unlike the Rust reader, which rejects the whole file, the decoder prints the events
      before an invalid block and then fails.
- **210.7 — Fuzz coverage.**
  - *Scope:* `fuzz/fuzz_targets/frec_parse.rs`, `fuzz/seeds/frec_parse/`,
    `fuzz/regressions/frec_parse/` (for findings only), and the `frec_parse` dictionary mapping
    in `xtask/src/fuzz/dictionary.rs` with its dictionary file.
  - *What:*
    - The target calls `parse_recording_from_bytes_with_limits` with a 16 MiB budget.
    - On success it asserts the oracle: the decompressed total is at most the budget, the event
      count is at least the number of blocks, and the seek entries are no more than the blocks.
    - Add v3 seeds (an empty recording, a single block, multiple blocks, an oversized-event
      block) and dictionary tokens (`FREC`, `\x03`, zlib headers `x\x01` and `x\x9c`).
    - Run it for 5 minutes and record exec/s, `cov` and `ft`.
  - **Done (2026-12-22).**
    - **`frec_parse`:** runs with a 16 MiB budget. Its oracle: a success under the small budget
      is an identical success under the default one. Four v3 seeds written by the real writer
      were added, and the target is mapped to the shared `frec.dict` dictionary.
    - **New structured `frec_blocks`:** builds a valid v3 file around its input, from scripted
      records or raw bytes, at a zlib level the input chooses. It also breaks the framing on
      purpose: `raw_len` ±1, trailing data, a truncated stream, and bad flags.
      - Oracle with framing intact: exactly the written records, footer and seek index, or a
        failure when a block is not whole records.
      - Oracle with framing broken: the file never parses.
      - The oracle has 16 unit tests, including tests that show it fires on a hand-made
        violation.
    - **Nightly plan:** `frec_parse 1` and `frec_blocks 2`, taken from `frec_parse`'s 3, so
      the total stays 90.
    - **Runs:**

      | Target        | Time  | Executions | Exec/s  | cov    | ft     | Findings |
      | ------------- | ----- | ---------- | ------- | ------ | ------ | -------- |
      | `frec_blocks` | 300 s | 428,546    | ~1,420  | —      | —      | none     |
      | `frec_blocks` | 60 s  | —          | ~1,050  | 2,236  | 10,987 | none     |
      | `frec_parse`  | 300 s | 10,971,972 | ~36,400 | —      | —      | none     |
      | `frec_parse`  | 60 s  | —          | ~36,700 | 13,608 | 21,522 | none     |

      The 300 s runs did not capture `cov` or `ft`.
    - `fuzz-replay` passes.
- **210.8 — Documentation.** **Done (2026-12-22):**
  - `FREC_FORMAT.md` is rewritten for v3, `docs/recording.md` is updated, and there are two
    fragments: `frec-compression` (changed) and `recording-finished-on-quit` (fixed).
  - The skill edits were withdrawn (skills are maintainer-owned); their text is 210.C2.
  - *Scope:* `Documents/FREC_FORMAT.md`, `.opencode/skills/freminal-frec-decoder/SKILL.md`,
    `docs/recording.md`, a new `changelog.d/frec-compression.toml`, and the bench rows in
    `.opencode/skills/freminal-bench-table/SKILL.md`.
  - *What:*
    - `FREC_FORMAT.md` describes v3 exactly: blocks, caps, flags, the seek index meaning, the
      footer-less crash case and the versions each reader accepts. It also fixes the stale
      "MessagePack / bincode" wording and the "no backward compatibility" line.
    - The skill names v1, v2 and v3.
    - The user docs say recordings are compressed and that an older file still decodes.
- **210.9 — Review and gates (task lead).**
  - A format/compatibility reviewer and an adversarial reviewer, each finding fixed or given a
    cleanup entry.
  - The full gate list: test, clippy, fmt, machete, deny, `check-windows`, `check-macos`,
    `check-docs`, `lint-markdown`, `changelog check`, `site-data`, `nix build .#freminal` and
    `fuzz-replay`.
  - **Review findings and dispositions (2026-12-22).** "F" is the format/compatibility review,
    "A" the adversarial one.
    - **Tests interfered under plain `cargo test` (A1, blocking):** fixed. A test-only serial
      guard covers every test that touches the writer registry or the panic hook, and the hook
      test counts only its own thread's panic. 30 runs at 32 threads: 0 failures.
    - **Block-count tests depended on scheduling (A7):** fixed. `run_writer` takes the idle
      limit, and the tests pass one hour.
    - **The block cap did not hold a 64 MiB high-byte paste (F1, A3):** fixed.
      `MAX_BLOCK_RAW_LEN` is 144 MiB in both readers, with the reason stated: `Vec<u8>` is
      a `MessagePack` array of integers. The encoding is unchanged.
    - **A write error left a torn file with a wrong footer (A4, F8):** fixed. `SinkState::Failed`
      stops writing, counts the open block's and every later event as dropped, and writes no
      footer. `total_events` counts only written blocks.
    - **The `frec_blocks` oracle never required success (A5):** fixed. A clean, fully scripted
      file must parse.
    - **Fatal `process::exit` paths skip the finish (A6, F7):** 210.C3, scheduled to Task 234.
      Documented in `FREC_FORMAT.md`.
    - **Python's 1 GiB total cap went against Q210.2 (A2):** fixed. The cap is removed; the
      per-block cap bounds memory.
    - **A crash file cut on a block boundary exported with status 0 (F3):** fixed.
      `--raw-pty` fails on any footer-less v3 file.
    - **Malformed tail misreported (A14, part of F4):** fixed. In a footer-less file a bad
      tail is truncation. With a valid footer a cut block is an error.
    - **Doc fixes (F2, F4–F6, F9, A8, A12):** done.
      - Payload encoding and corrected event field types.
      - A "Decoder leniency" section.
      - Panic, exit and crash wording: a 2 s shared deadline, and up to about 2 s lost.
      - The budget limits bytes, not memory.
      - Empty blocks: the Rust reader rejects them; Python accepts them.
    - **Per-block 32 KiB buffer (A9):** fixed. Blocks use `bufread::ZlibDecoder`, and the
      flate2 version requirement is stated.
    - **Writer reallocation (A10):** fixed. The buffer is reused and records are serialized in
      place. Callgrind, whole process, before → after the fix:

      | Row                 | Before | After  | Change |
      | ------------------- | ------ | ------ | ------ |
      | `write_pty_output`  | 475.9M | 429.6M | −9.7%  |
      | `write_tui_redraw`  | 520.9M | 469.7M | −9.8%  |
      | `write_mixed_small` | 230.1M | 212.1M | −7.8%  |
      | `emit_only`         | 186.4M | 186.2M | −0.1%  |

    - **A panicking writer left its registry entry (A11):** fixed with a drop guard.
    - **The reader trusted `total_events` and the seek index (A13):** fixed for v3. The
      count, one entry per block, offsets and first timestamps are checked, and empty blocks
      are rejected. v2 is unchanged.
    - **Stale v2 wording in the decoder (F10):** fixed. The v1 message is kept byte-identical
      for v1 parity.
  - **Re-review of the fix commit `314179c0` (2026-12-22):** nothing blocking.
    - **R1 (should-fix):** `frec_blocks` promised success past the 16 MiB budget. Fixed:
      `must_parse` requires the file to fit the budget and the block cap.
    - **R3:** an over-cap record kept its buffer capacity. Fixed: the buffer shrinks on
      discard.
    - **R4:** a declared total of 0 was unreachable. Fixed: 255 is the "true count" sentinel.
    - **R8:** the seed `clean_seek_count` is renamed `inconsistent_seek_count`.
    - **R2, R6, R7:** wording fixes: a torn tail after a write failure, the superseded 80 MiB
      figures, and the decoder's offset message.
    - **R5:** the `MASTER_PLAN.md` v0.13.4 roadmap row omits 234. Adding it needs the whole
      table's column widened, which conflicts with `main`'s 220/221 change to that row. Left
      to the orchestrator at merge.

Sequencing: strictly 210.2 → 210.3 → 210.4 → 210.5 → 210.6 → 210.7 → 210.8 → 210.9, in one
worktree.

### Cleanup entries (Task 210)

- **210.C1 — Recordings are not finalised on a normal exit (pre-existing).**
  - *Found:* activation audit A3, against `e9b13402`.
  - *Impact:* a `--recording-path` recording, or a toggle recording still running at quit, can
    lose its footer, its seek index and its last few KiB. The Rust reader then rejects the file,
    and the user docs promise otherwise.
  - *Fix:* Q210.5's exit path.
  - *Verification:* the 210.5 exit test (`finish_waits_for_the_footer_once_the_swap_is_cleared`).
  - *Status:* fixed in 210.5.
- **210.C2 — Proposed skill text for the maintainer.**
  - *Found:* 210.8. Skills are maintainer-owned (orchestrator ruling, 2026-12-22), so the task
    edits no skill file.
  - *Impact:* `freminal-frec-decoder` still describes only v1 and v2. `freminal-bench-table`
    has no row for `recording_benches.rs`.
  - *Fix:* the maintainer applies the text below, or edits it first.
  - *Verification:* `cargo xtask lint-markdown`.
  - *Status:* scheduled to the maintainer, through the orchestrator, at Task 210's review
    before merge.
  - **`.opencode/skills/freminal-frec-decoder/SKILL.md`:**
    - In the frontmatter `description`, "emitted by the FREC recorder" becomes "emitted by the
      FREC recorder, v1 to v3".
    - The first "What the decoder does" bullet becomes "Decodes v1 (legacy), v2 (uncompressed)
      and v3 (current, zlib-compressed blocks) FREC files. A v3 file with no footer (a crash)
      decodes up to its last complete block."
    - The `--summary` bullet becomes "Prints a recording summary (`--summary`, v2 and v3). For
      v3 it also reports the block count, the stored and raw byte totals, and the number of
      dropped events."
    - Every usage comment "(v2 only)" becomes "(v2 and v3)".
  - **`.opencode/skills/freminal-bench-table/SKILL.md`:** a new section before "Gate rules in
    this repo":
    - Title: "freminal-terminal-emulator/benches/recording_benches.rs".
    - Intro: the bench uses only the public recording API, so it compiles against older
      commits. Run it with `cargo bench -p freminal-terminal-emulator --bench
      recording_benches`, group `bench_recording`.
    - Rows:
      - `write_pty_output/4MiB`: 1024 PTY-output events of 4096 bytes of colour text. One
        iteration starts a recording, emits every event, drops the handle and waits for the file
        to be finalised.
      - `write_tui_redraw/4MiB`: the same with full-screen redraw data.
      - `write_mixed_small/10k`: 10,000 small keyboard, PTY input, mouse and resize events.
      - `emit_accepted/4KiB`: batches of 512 `emit` calls into a fresh recording, below the
        channel capacity, so every send is accepted. This is the PTY thread's per-event cost,
        measured deterministically: Criterion's time is per batch of 512, and its throughput
        is events per second.
      - `emit_under_load/4KiB` (formerly `emit_only`): one `emit` while the writer
        drains concurrently. The writer is slower than the emitter, so most emits take the
        full-channel (drop) path. Read it as the concurrent-load cost.
    - Note: the `write_*` rows are the writer thread's drain time, where compression runs. A
      deterministic drop-path bench would need the writer stalled, which the public API cannot
      do. Gate a writer change with alternated before/after runs.
- **210.C3 — Fatal exits skip the recording finish (pre-existing).**
  - *Found:* 210.9 adversarial review (R6).
  - *Impact:* the fatal-error Exit button and the font-manager fatal paths call
    `std::process::exit(1)` (`app_impl.rs`, `terminal/widget.rs`). This skips both the exit
    finish and the panic flush, so the file has no footer and loses its open block.
  - *Fix:* GUI files outside Task 210's scope, so it gets its own task: route each path through
    the event-loop exit, or call a shared finish or flush helper before `exit`.
  - *Verification:* a test on that helper, plus a manual run of the fatal-error window with
    recording on.
  - *Status:* scheduled to Task 234 (v0.13.4). `FREC_FORMAT.md` documents the current behaviour
    until then.

PR #704 review (CodeRabbit, 2026-12-23): each finding was verified against the code. 210.C4 to
210.C12 are those findings; 210.C13 and 210.C14 were found while fixing and reviewing the
fixes. All are fixed in the PR #704 review commit unless marked declined.

- **210.C4 — Event table column widths (`FREC_FORMAT.md`).** Declined. The table already has
  uniform widths on every row, header and separator included (9, 16, 122 and 32 characters,
  all ASCII, checked with a script), and `cargo xtask lint-markdown` passes.
- **210.C5 — The security note overstated the reader bound (`FREC_FORMAT.md`).** Fixed. It now
  says inflation is bounded, and that decoded events can take more memory than the
  decompressed-byte budget.
- **210.C6 — Underscore emphasis in the plan text.** Declined. `.markdownlint-cli2.yaml`
  configures no MD049 style; only `line-length` is set. The rule's default is "consistent",
  and the plan already uses asterisk emphasis throughout, so changing only this task's lines
  would mix the two styles in one file.
- **210.C7 — `emit_only` mixed accepted sends with drops (`recording_benches.rs`).** Fixed.
  - The new `emit_accepted/4KiB` emits batches of 512 into a fresh recording, below the
    channel capacity, so every send is accepted.
  - The old bench is renamed `emit_under_load/4KiB` and labelled as the concurrent-load bench.
  - A deterministic drop-path bench would need the writer stalled, which the public API cannot
    do. No test hook was added; the bench's module doc says so.
- **210.C8 — A failed or panicked writer was reported as finished (`recording.rs`).** Fixed.
  - The done channel carries `WriterExit::{Finalized, Failed}`. The drop guard reports
    `Failed` unless the footer was written, and still deregisters while unwinding.
  - `FinishOutcome::WriterFailed` is new. Precedence: `TimedOut`, then `WriterFailed`, then
    `AllFinished`.
  - `finish_recordings(swap, timeout)` replaces `finish_active_recordings`. It notes the
    running writers before it clears the swap, so a writer that fails and exits before the
    wait begins is still reported. This closed a race the first fix left open.
  - `main.rs` warns on `WriterFailed`, without any payload.
  - Tests include `a_writer_that_failed_and_exited_before_the_wait_is_still_reported`,
    `finish_recordings_reports_a_real_writer_whose_block_write_fails` and
    `a_writer_that_panics_reports_failed`.
- **210.C9 — The v3 seek index could end before the footer (`recording.rs`).** Fixed.
  - The new `SeekIndexNotAdjacentToFooter` error enforces this for v3; v2 is unchanged.
  - Tests: `v3_seek_index_must_end_where_the_footer_starts` and
    `v2_seek_index_may_end_before_the_footer`.
  - `frec_blocks` gained a "byte before the footer" perturbation, with the seed
    `gap_before_footer`.
- **210.C10 — `must_parse` was a public bool (`fuzz/src/frec_blocks.rs`).** Fixed with
  `ParseExpectation::{MustSucceed, MayReject}`. The neighbouring `perturbed` and `consistent`
  bools are now `Framing` and `Consistency` too.
- **210.C11 — Scripted records wrote the wrong type byte (`frec_blocks.rs`).** Fixed.
  `WindowResize` wrote `0x03` instead of `0x04`, and `TabClose` wrote `0x03` instead of
  `0x06`. The test `every_scripted_step_writes_the_type_byte_of_its_payload` checks every
  branch.
- **210.C12 — A NaN float gave a false `LimitAltersResult` (`frec_blocks.rs`).** Fixed.
  Reachable: `PaneSplit.ratio`, `MouseScroll` deltas and the metadata's split ratios are
  floats. The comparison now uses `to_bits()`. Covered by
  `a_nan_float_in_a_file_does_not_make_two_identical_parses_differ` and the seed
  `v3_nan_float_event`.
- **210.C13 — The v3 reader did not check the record type byte (found while fixing 210.C11).**
  Fixed. v3 rejects a record whose type byte is not its payload's variant
  (`EventTypeMismatch`); v2 is unchanged. Tests: `v3_record_type_byte_must_be_the_type_of_its_payload`,
  `v2_record_type_byte_is_not_checked`. In `frec_blocks`, a wrong type byte is an
  inconsistency, with the seed `raw_wrong_type_byte`.
- **210.C14 — A stray doc paragraph on `RecordingJoinHandle` (pre-existing at `e9b13402`).**
  Fixed. It was a stale copy of `start_recording`'s doc ahead of the handle's own doc, and is
  removed.
- **210.C15 — A writer that failed long before quit was reported as finished (PR #704
  follow-up).**
  - *Found:* CodeRabbit's follow-up on 210.C8, confirmed by the orchestrator and the task lead.
  - *Impact:* a writer that failed or panicked early (a header write error, say) deregistered
    through its drop guard. `finish_recordings` never saw it and returned `AllFinished`. The
    210.C8 snapshot only covered failures after it was taken.
  - *Fix:* a process-wide failed-writer count, set by the drop guard on `Failed` (a panic
    included) and never reset in production. `finish_recordings` reports `WriterFailed` while
    it is non-zero. A failed recording later replaced by a successful one still reports at
    quit, because the earlier file is still broken. Deregistration stays unconditional.
  - *Verification:* a writer whose header write fails is fully exited before
    `finish_recordings`, and must give `WriterFailed`; this test fails on the 210.C8 code. A
    failed writer followed by a good one also gives `WriterFailed`. The counter is reset inside
    the test serial guard, so plain `cargo test` sees no leakage.
  - *What the user sees today:*
    - A file that cannot be created gets an error toast.
    - A writer failure after that (a header, block or footer write) is only an `error!` log
      line: the toggle still shows recording on, and the "started" toast has already shown.
    - The quit-time `WriterFailed` is a log line too.
    - Showing a notice needs GUI files outside this task's scope, so it is added to Task 234,
      which already covers how recordings end in the GUI.
  - *Status:* the counter fix is in the 210.C15 commit; the UI notice is scheduled to Task 234.
  - **Amendment (CodeRabbit follow-up): ordering.**
    - *The race:* the exit guard deregistered before it incremented the count, so a
      `finish_recordings` could snapshot the registry and read the count between those two
      steps, and report `AllFinished`.
    - *The fix:* the guard now increments (Release) before it deregisters, and
      `finish_recordings` reads the count (Acquire) only after waiting on every writer it
      snapshotted.
    - *Why every failure is seen:* a writer is either in the snapshot, and its `Failed` arrives
      on its done channel, or it deregistered before the snapshot and so had already counted.
      The argument is written in comments at both sites.
    - *Test:* `a_writer_caught_midway_through_exiting_is_not_reported_as_finished`.
      - A `#[cfg(test)]` hook, compiled out of production, parks the guard between its two
        steps.
      - `finish_recordings` must then not report `AllFinished`. With the old order the test
        fails with `AllFinished`.
- **210.C16 — macOS Cmd+Q skipped the recording finish (PR #704 follow-up).**
  - *Found:* CodeRabbit, on `main.rs`.
  - *Cause:* winit 0.30's default macOS menu maps Cmd+Q to `terminate:`. Cocoa calls `exit()`
    once `applicationWillTerminate:` returns, so `gui::run` never returns and the finish after
    it never runs. Before Task 210 no recording was finished at quit at all, so this is a gap in
    the new exit path, not a regression.
  - *Checked in the winit 0.30.13 source:* the delegate's `applicationWillTerminate:`
    (`platform_impl/macos/app_state.rs`, `will_terminate`) calls `internal_exit`, which sends
    `Event::LoopExiting`. That reaches `ApplicationHandler::exiting` before `exit()` is
    called. freminal-windowing implements `exiting` but forwarded nothing to the app.
  - *Fix:* freminal-windowing's `exiting` calls a new `App` hook. freminal's implementation
    runs the same bounded finish as `main.rs`, through one helper that runs at most once per
    process. The call after `gui::run` stays as the backstop for paths that never reach
    `exiting`.
  - *Verification:* off-macOS tests of the hook forwarding and of the run-once helper;
    `cargo xtask check-macos`. A real Cmd+Q run is added to the maintainer's macOS session in
    Task 212.
  - *Status:* fixed in the 210.C16 commit; the macOS run is scheduled with Task 212.

---

## Task 211 — Click to Move the Cursor at a Prompt (v0.13.4; activated 2026-12-23)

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

Decomposed at activation (below).

### 211 — Activation (2026-12-23)

Branch `task-211/click-to-move-cursor` from `main` at `5395acb2` (Tasks 145, 203, 215, 219 and 221
merged), worktree `/home/fred/GitHub/freminal-211`. Lane E, after 219. Task 243 (mouse reporting
edge cases) follows in the same lane and also edits `input.rs`, so the click logic lives in its own
module and `input.rs` gains one call site.

#### 211 — What the sources say (read 2026-12-23)

**The semantic-prompts proposal** (`proposals/semantic-prompts.md`, read in full through the
GitLab files API, unchanged since 2019):

- **`cl=<value>`** is defined for `A` and `N`. It asks the terminal to turn clicks in the input
  area into cursor movement. The terminal may ignore it, **or treat any value as `line`**. Values:
  `line` (left/right within one input line), `m` (left/right across lines of the group), `v`/`w`
  (also up/down; `v` moves to the start of the line, then up/down, then right). The value may be a
  comma-separated list.
- **`move-keys=<left>,<right>[,<up>,<down>]`** overrides the keys (default `CSI D` / `CSI C`). The
  proposal itself notes the value cannot hold control characters, so the default keys cannot be
  written in it.
- **The click** ("Cursor motion from mouse clicks"): a button-1 click with no modifiers, in the
  input line containing the cursor. A click in the left prompt counts as the first character of
  the input; a click right of the input (background or right prompt) counts as just after it. The
  terminal sends (click position − cursor position) right keys, or that many left keys when
  negative. **Character position is like column position, but a double-width character counts
  once.**
- The terminal cannot tell typed trailing spaces from background without a special input style,
  which the proposal leaves optional ("Input vs background").

**kitty** ("Notes for shell developers", documentation only):

- **`click_events=1|2`** on `A`: the shell handles clicks itself. kitty sends it a click event,
  "encoded in the SGR encoding from xterm", when the user clicks in the prompt; without the option,
  kitty "generate[s] a number of fake key events" instead. `1` gives absolute y, `2` gives y
  relative to the top line of the current prompt (the secondary prompt when it is at or above the
  pointer, else the primary one).
- **`special_key=1`**: kitty sends a special key instead of arrows; kitty's own scripts bind it.
- The feature list says "Click with the mouse anywhere in the current command to move the cursor
  there" (shell integration on, which in kitty means kitty's own scripts or any marking shell).

**kitty's terminal side** (read as the tie-breaker for the click-event bytes and the gating, which
the documentation leaves open; behaviour only, nothing copied):

- The click event is a single SGR **press** of the left button, `CSI < 0 ; <col> ; <row> M`, 1-based;
  no release is sent. In relative mode the row is (pointer row − prompt row) + 1.
- It acts only when the main screen is active, the cursor is visible, the nearest prompt mark at
  or above the cursor is a prompt start (primary or secondary) rather than an output start, and the
  pointer is on or below that prompt row. It acts for every marked prompt; `click_events` only
  chooses events over keys. `A` resets the prompt options each time it arrives.
- Its fake keys are its ordinary encoding of an unmodified Left/Right press (so DECCKM gives
  `SS3 D`), one per cell group, a wide character counting once; it counts across rows from the
  pointer to the cursor.
- It ignores a prompt click within 1.5 double-click intervals after the window gained focus, and
  ignores bells for one second after it sent keys.
- It is mapped to the left button's **click** (press and release, no drag), after selection
  handling: a click that ends a selection does not move the cursor.

**fish** (fishshell.com "Terminal compatibility", and the fish changelog): fish emits
`133;A;click_events=1` itself. Since **fish 4.1.0** (released 2025-09-27) it moves its cursor (and
selects pager items) on such a click, and locates its prompt with a cursor position report
(`CSI 6 n`).

**freminal on `main`** (`5395acb2`):

- `scan_ftcs_body` (`freminal-common/src/buffer_states/ftcs.rs`) ignores `cl=`, `click_events=`,
  `special_key=` and `move-keys=` (145 left them as ignored options).
- `handle_osc_ftcs` (`terminal_handler/osc.rs`) ignores every foreign marker once freminal's latch
  is `Active`, so fish's native `A;click_events=1` never acts in a pane running freminal's fish
  integration. A repeated `A` and `A;k=s` are no-ops for command blocks.
- `CommandBlock` stores rows only, no column, so the `B` position (where the input starts) is not
  kept anywhere.
- The snapshot's `cursor_pos` is the cell the cursor is drawn on; the pending-wrap state
  (`freminal-buffer` `WrapState`) is not published, so a cursor that has just written the last
  column of its row is indistinguishable from one on that column.
- A single left click with mouse reporting off starts a point selection on press, and
  `finalize_selection_drag` clears it on release when it did not move (`input.rs`). A click that
  dismisses an existing selection returns before starting one. Left clicks open nothing (links
  open from the context menu).
- freminal's bash and zsh `A` is emitted from `PS1` / `PROMPT` right before the prompt text, and
  `B` right after it. freminal's fish `A` and `B` are both emitted from the `fish_prompt` event,
  **before** fish draws the prompt, so in fish the `B` position is the prompt's start, not the
  input's.
- The shell scripts are at `freminal-shell-integration v7`.

#### 211 — Rulings (lead)

- **R211.1 — Two click modes, chosen by the prompt's own `A` or `N`.** `cl=<any non-empty value>`
  asks for cursor keys; `click_events=1` or `click_events=2` asks for a click event. When both are
  present, `click_events` wins (the shell handles clicks itself). An `A` or `N` carrying neither
  asks for nothing, and an empty `cl=` or any other `click_events` value is ignored.
- **R211.2 — Every `cl=` value is treated as `line`**, as the proposal allows: keys move only
  within the cursor's logical line (rows joined by soft wraps). `m`, `v`, `w` and up/down keys are
  not implemented; `move-keys=` is ignored (its value cannot carry the control bytes the keys
  need) and `special_key=1` is ignored (it needs kitty's own key binding in the shell). Each is a
  documented difference.
- **R211.3 — The click.** A left press and release on the same cell, with no modifier at either,
  that did not dismiss a selection and is not part of a double or triple click (the first click of
  a double click may already have moved the cursor, which is harmless; nothing is deferred). The
  pane is active and its child running, mouse reporting is off for it (the existing effective
  tracking, which is also off while scrolled back), the view is at the live bottom, the primary
  screen is active, the cursor is shown, and the pane's prompt target is present (R211.5). A click
  that does not qualify behaves exactly as today.
- **R211.4 — Cursor keys (`cl=`).** The click acts only when it is on the cursor's logical line.
  Positions count glyphs on that line: each cell that starts a glyph counts one (a wide character,
  a grapheme cluster and a text-sizing span each count once; the proposal's rule, extended to
  clusters as the cell model draws them). The click's position is clamped to the input: not before
  the `B` position when `B` is on this logical line, and not after the later of the cursor and the
  cell after the line's last non-blank glyph. A cursor holding a pending wrap is after its cell.
  The difference is sent as that many unmodified Left or Right presses, encoded by the pane's own
  key encoder under its current modes (DECCKM, the kitty keyboard flags, S8C1T), as one
  `InputEvent::Key`. Nothing is sent for a difference of zero. They are not broadcast to other
  panes (a click is never mirrored), are recorded like other input, and pass the pane's input gate.
- **R211.5 — The prompt target lives on the PTY thread.** `TerminalHandler` holds
  `prompt_click: Option<PromptClickTarget>` for the emitter whose markers act in the pane (the
  latch decides which):
  - An `A` or `N` whose kind is primary, secondary or continuation replaces the target with its
    own request and its row as the prompt row, or clears it when it asks for nothing (kitty resets
    the options on every `A`). A repeated `A` (a no-op for blocks) still does this, so a redrawn
    prompt updates the row. `k=r` leaves the target alone.
  - `B`/`I` records the cursor cell as the input start. `C`, `D`, RIS and the latch turning on
    clear it; DECSTR keeps it.
  - It is translated through every row remap the handler takes (reflow, blank-row drop, splice),
    and cleared when its prompt row is gone. The GUI resolves its rows against the snapshot and
    ignores a target whose prompt row is not retained (ED 3, eviction) or not on the primary screen.
  - It is published in the snapshot as a `Copy` value, with the cursor's `WrapState`.
- **R211.6 — Click events (`click_events=`).** The click acts when it is on or below the target's
  prompt row. One SGR press, `CSI < 0 ; <col+1> ; <row+1> M`, through `Introducer::Csi` (S8C1T),
  as `InputEvent::PointerInput`; `<row>` is the screen row, or (with `2`) the screen row minus the
  target's prompt row. Sent whatever the pane's mouse encoding, as kitty does.
- **R211.7 — No click right after the window gains focus** (kitty's tie-breaker): a press within
  1.5 × `DOUBLE_CLICK_TIMEOUT` of the window gaining focus does not move the cursor.
- **R211.8 — No bell suppression.** kitty mutes bells for a second because its count can overshoot;
  freminal clamps to the input instead. The clamp cannot see a right prompt (zsh `RPROMPT`), so a
  click between the input and a right prompt can overshoot to the end of the input, where the
  shell may beep: recorded as 211.C1.
- **R211.9 — freminal's scripts opt in, version marker v8.** bash and zsh add `cl=line` to their
  `A`. fish adds `click_events=1` when `$version` is 4.1 or later (fish then places the cursor
  itself, which is robust to its `B` being before the prompt text) and `cl=line` otherwise. All
  three keep emitting `aid=freminal-<pid>` first.
- **R211.10 — Fuzzing.** The new options are fixed tokens parsed by the shared tokenizer under the
  existing `MAX_FTCS_ITEMS` cap, and the target is a `Copy` value with no allocation, so no new
  cap. The OSC parser targets reach the options; the stateful emulator target reaches the handler
  lifecycle (`fuzz/` seeds gain `A;cl=line`, `A;click_events=2`, `B`, `C`). The GUI click logic is
  not reachable by a fuzzer and is covered by unit tests over real snapshots.

#### 211 — Questions for the maintainer

- **Q211.1 — Which prompts get click-to-move.** (a) Only prompts whose `A`/`N` asks for it
  (`cl=` or `click_events=`), as the proposal specifies; freminal's own scripts ask (R211.9), fish
  4.1+ asks natively, other integrations get it only if they ask. (b) As (a), plus every prompt
  of freminal's own integration even without an option. (c) Every marked prompt from any emitter,
  as kitty does, sending keys where nothing asked. **Recommendation: (a).** It is the spec; (c)
  sends keystrokes to programs that never said arrows move their cursor (a REPL that uses OSC 133
  and maps arrows to history), and (b) adds nothing over (a) once the scripts emit `cl=line`.
  Under (a) freminal differs from kitty for unflagged prompts, documented as a difference.
- **Q211.2 — A setting to turn it off.** (a) A new `[shell_integration] click_to_move_cursor`
  (default `true`), applied live, checked by the GUI before it sends anything, covering every
  emitter (fish's native request included). (b) No setting; users who dislike it turn shell
  integration off or use a modifier. **Recommendation: (a).** The click sends keystrokes the user
  did not type; kitty lets users remove it (`mouse_map`), and a missed click on a selection
  attempt is the obvious complaint.

**Rulings (maintainer, 2026-12-23).** R211.1–R211.10 and B.71 for 211.C1 approved.

- **R211.11 (Q211.1): option (a).** Only prompts whose `A`/`N` asks (`cl=` or `click_events=`)
  get click-to-move. The difference from kitty (which acts on every marked prompt) is documented
  in `docs/` and in `KITTY_PROTOCOL_REFERENCE.md`.
- **R211.12 (Q211.2): option (a).** A new `[shell_integration] click_to_move_cursor` option,
  default `true`, applied live, covering every emitter, with a Settings entry, wired in full per
  `freminal-config-options` (including the `config_reference` `OPTION_REFERENCES` row with
  `V0_13_4`).

**Open question from the final review (lead, 2026-12-23).**

- **Q211.3 — Clicks over an autosuggestion (211.C2).** Greyed suggestion text after the cursor
  (zsh-autosuggestions, fish before 4.1 under `cl=line`) is indistinguishable from typed input in
  the snapshot, so the end clamp includes it, and a click right of the cursor over it sends Right
  presses, which those shells bind to "accept the suggestion". With freminal's zsh script asking
  by default, a stray click can insert text the user never typed. (a) Ship as built, documented as
  a limitation (done in the review fixes), with the fix scheduled to `FUTURE_PLANS.md` B.72:
  freminal's bash/zsh scripts bind a private key sequence to a plain cursor-motion widget and ask
  for it on the `A` marker (the role kitty's `special_key=1` plays), so a click never runs the
  user's own Right binding. (b) As (a), but do B.72 in this task before merge. (c) Clamp the end
  of a `cl=` click to the cursor (no Right presses at all): safe, but a click right of the cursor
  inside the input then does nothing. **Recommendation: (a).** fish 4.1+ is unaffected (it
  places its own cursor), the insertion is visible and undoable, and (b) is a script-protocol
  design pass of its own (a private sequence, its terminfo and key-encoding interaction, bash's
  `bind -x` limits).

**Ruling (maintainer, 2026-12-23).**

- **R211.13 (Q211.3): option (b).** Fixed in Task 211 before merge. freminal's bash, zsh and
  fish scripts bind a private, move-only cursor action, so a click never runs the user's own
  Left/Right bindings. The private sequence is chosen through a freminal-private OSC 133 option
  key, honoured only on prompts from freminal's own scripts (identified as the latch identifies
  them); third-party prompts that ask through `cl=`/`click_events=` keep the spec's arrow keys
  and click report unchanged. The sequence must not collide with any real key (terminfo, kitty
  keyboard encodings, and what each shell's binder can match). Anything beyond this (a new
  config option, a change for third-party prompts, no collision-free sequence) comes back as a
  proposal. The `FUTURE_PLANS.md` entry drafted for 211.C2 is withdrawn; B.72 belongs to
  Task 245.

**R211.13 design (lead, 2026-12-23, from a design audit run in bash 5.3, zsh 5.9 and fish 3.1.2,
3.7.1, 4.0.8 and 4.9.3; no third-party shell source read).** Within the ruling; nothing needs a
new decision.

- **Option.** `freminal_move_keys=1` on `A`/`N`, emitted last (the proposal's alternative reading
  drops options after an unknown one). Honoured only on a freminal-marked marker
  (`MarkerKey::freminal`) that also carries `cl=`: `PromptClickRequest::CursorKeys` gains a
  `CursorKeySet { Arrows, FreminalPrivate }`. Ignored on a foreign marker, ignored with
  `click_events` (which wins), and asks for nothing on its own (R211.1 stands). Any other value
  is ignored, leaving room for a later set.
- **Bytes.** Left `CSI 64976 u`, Right `CSI 64977 u` (U+FDD0/U+FDD1 are Unicode noncharacters,
  so no layout produces them). No key encoding freminal has emits them (legacy, DECCKM,
  modifyOtherKeys always carry a modifier, kitty `CSI cp u` only for a key whose base code point
  is U+FDD0), no mouse, focus or paste report ends in `u`, and no terminfo key capability in
  `res/freminal.ti` or xterm-256color ends in `u`. Sent raw in 7-bit form whatever DECCKM, the
  kitty flags or S8C1T say, because the scripts bind those exact bytes (a deliberate exception to
  the reply-path framing, documented). `CSI <unused n> ~` was rejected: fish 4 drops an unknown
  `CSI n ~` before bindings see it.
- **bash.** `bind -m <map> '"\e[64976u": backward-char'` / `forward-char` for `emacs`,
  `vi-insert`, `vi-command`, errors discarded (a `--noediting` shell still applies the binding).
  readline's own commands, not a function, so no user binding runs.
- **zsh.** `bindkey -M <map> '\e[64976u' .backward-char` / `.forward-char` for `emacs`, `viins`,
  `vicmd`: the dot-prefixed builtins cannot be redefined, so a plugin that wraps `forward-char`
  (zsh-autosuggestions does) is bypassed; setting `CURSOR` directly was rejected (it splits
  clusters under `COMBINING_CHARS`). Re-bound in the precmd hook, so a later `bindkey -e/-v` or
  keymap rebuild cannot drop it. Guarded by `[[ -o interactive ]]`.
- **fish.** 4.1 and later keep `click_events=1`. 4.0.x binds the documented move-only
  `backward-char-passive` / `forward-char-passive`; 3.0–3.x binds two script functions that set
  `commandline -C` (clamped at both ends; an unguarded negative position errors). Raw-sequence
  `bind \e\[64976u` for modes `default`, `insert`, `visual`. Below 3.0 (`math` not a builtin) the
  marker stays plain `cl=line`. *Amended by the second review:* the `commandline` variant starts
  at 3.1 (fish 3.0 erases user binds when its defaults install), and `replace` / `replace_one`
  are bound too; zsh also binds `main`.
- **Scripts stay at v8** (v8 is unreleased): the strippers remove the v7 `A` and the final v8 `A`.
  *Amended by the second review:* bash writes the option through a prompt-time expansion of an
  unexported variable, so a child bash that inherits `PS1` without the script sends arrows.
- **Residuals (documented):** third-party prompts asking with `cl=` keep arrows (the spec), so
  the autosuggestion hazard remains there; a zsh child that inherits an exported `PROMPT`
  without the script gets stray bytes on a click; fish below 3.1 keeps arrows; a user who deletes the
  bindings after the script runs gets the bytes inserted on a click (zsh re-binds each prompt);
  bash 3.2 and fish 4.0.0–4.0.5 were not run (bash 3.2's `bind -m` and `\e` predate it per the
  manual).
- **Tests.** The existing shell tests pipe input with `--noediting`; the new ones drive the real
  scripts through a pty (`portable-pty`, a dev-dependency of `freminal`) with Right bound to a
  widget that inserts text, answering DA1/CPR and synchronising on the script's own `B`/`D`
  markers, asserting the private Right moves without inserting and plain `CSI C` inserts (the
  control). They skip, like the existing shell tests, when a readline-capable bash, zsh or fish is
  not on PATH (211.C3).

#### 211 — Subtasks

Strictly sequential; each leaves `cargo xtask test` green.

##### 211.1 — Click options: types and parser

**Done (2026-12-23).** Review found nothing to send back. Callgrind Ir against `5395acb2`
(scratch driver through `handle_incoming_data`): `osc_prompts` +0.17%, `osc_prompts_cl` +0.21%,
`ascii` +0.04%.

Scope: new `freminal-common/src/buffer_states/prompt_click.rs` (and its `mod` line in
`buffer_states/mod.rs`); `freminal-common/src/buffer_states/ftcs.rs`; every constructor of
`FtcsMarker::PromptStart` / `NewCommand` in the workspace's tests and benches (mechanical
`click: None`).

What: `pub enum PromptClickRequest { CursorKeys, ClickEvents(ClickEventRows) }` and
`pub enum ClickEventRows { Absolute, PromptRelative }` (both `Copy`, `Eq`, `Debug`), with doc
comments citing the proposal and kitty's notes. `FtcsMarker::PromptStart` and `NewCommand` gain
`click: Option<PromptClickRequest>`. `scan_ftcs_body` records the last `cl` pair with a non-empty
UTF-8 value and the last `click_events` pair whose value is `1` or `2`; `parse_ftcs_params`
combines them per R211.1. `Display` writes `;click_events=1|2` or `;cl=line` after `aid`/`k`.

Deliverable: parser tests for every R211.1 case (each option alone, both, order, empty `cl=`,
`click_events=0|3|x`, non-UTF-8 values, on `A` and `N`, on a foreign and a freminal marker, past
`MAX_FTCS_ITEMS`), a `Display` round trip, and the existing tests unchanged in substance.

Verification: `cargo xtask test`; clippy `-D warnings`.

##### 211.2 — The prompt target on the PTY thread and in the snapshot

**Done (2026-12-23).** Review sent back one fix: a `B` with a pending wrap records the input start
one past the last column (the input starts on the next row); `map_cell` translates such a cell by
its offset in the logical line. C and D clear the whole target; an `A` on the alternate screen
replaces it with an alternate-namespace row, which the GUI ignores. Callgrind Ir against
`5395acb2`: `snapshot_clean` +0.35% (7 Ir per snapshot), `snapshot_dirty` +0.03%, `flood` +0.06%,
`osc_prompts` +0.30%, `osc_prompts_cl` +0.37%, `ascii` +0.04%. The new reset-table field pushed
`reset()` past clippy's line limit; the DECSTR input-mode assignments moved into a
`reset_input_modes` helper (no behaviour change) rather than take an allow (final review R8).

Scope: `freminal-common/src/buffer_states/prompt_click.rs`; `freminal-terminal-emulator/src/`
`terminal_handler/{mod.rs,osc.rs,reset.rs}` and a new `terminal_handler/prompt_click.rs` for the
lifecycle and remap helpers; `freminal-terminal-emulator/src/snapshot.rs` and the snapshot builder;
tests under `freminal-terminal-emulator/tests/` (new `prompt_click.rs`).

What: `pub struct PromptClickTarget { pub request: PromptClickRequest, pub prompt_row: RowNumber,
pub input_start: Option<PromptCell> }` with `pub struct PromptCell { pub row: RowNumber, pub col:
usize }` (in `prompt_click.rs`, `Copy`). Handler field and lifecycle per R211.5, the remap in
`record_reflow_remap` and `record_scroll_reflow_remap` through `ReflowRemap::map_cell` (gone →
`None`), RIS classified in the exhaustive `reset()` table (cleared; DECSTR kept). Snapshot fields
`prompt_click: Option<PromptClickTarget>` and `cursor_wrap: WrapState`, both documented.

Deliverable: handler tests for each lifecycle rule (A/N/repeated A/`k=s`/`k=r`/B/C/D/RIS/DECSTR,
latch on and foreign markers ignored while latched, the foreign target replaced when the latch
turns on), the target surviving a narrowing and a widening reflow that moves the prompt, eviction
at full scrollback, ED 3 and the alternate screen, and the snapshot carrying `cursor_wrap` Pending
after a print to the last column.

Verification: `cargo xtask test`; clippy; callgrind (211.7).

##### 211.3 — The setting (R211.12)

**Done (2026-12-23).** The fourth bool on `ShellIntegrationConfig` takes the same
`struct_excessive_bools` allow as the four other config sections (TOML toggles are a correct
bool). `nixos-module.nix` does not mirror `[shell_integration]`; no dispatch arm is needed.

Scope: per `freminal-config-options` (config struct, `ConfigPartial`/`apply_partial`,
`config_example.toml`, Settings, Nix modules, the `config_reference` `OPTION_REFERENCES` row with
`V0_13_4`, site data, tests).

What: `[shell_integration] click_to_move_cursor: bool`, default `true`, read live by the GUI
(211.5 checks it before sending anything).

##### 211.4 — The click logic (GUI module)

**Done (2026-12-23).** `WrapState` re-exported from `freminal-terminal-emulator` (the GUI does not
depend on `freminal-buffer`); `collect_row_cells_at` used directly (`row_cells` is a private
wrapper). Review added a test for a target numbered in the alternate namespace. The three items
carry `expect(dead_code)` outside tests until 211.5 wires the call.

Scope: new `freminal/src/gui/terminal/prompt_click.rs` (and its `mod` line); read-only use of
`selection_unit.rs` helpers.

What: `pub(super) enum PromptClickInput { CursorKeys(Vec<u8>), ClickReport(Vec<u8>) }` and
`pub(super) fn prompt_click_input(snap: &TerminalSnapshot, click: LogicalCell, modes:
&EncodeModes) -> Option<PromptClickInput>` implementing R211.4 and R211.6 over the snapshot (glyph
heads via the existing `row_cells`, logical lines via `row_joins`), with no knowledge of events or
`ViewState`.

Deliverable: unit tests over snapshots from a headless emulator fed real bytes: left and right
moves, zero difference, clicks in the prompt and past the input clamped, a click on another logical
line ignored for keys and accepted below the prompt for events, soft-wrapped input across rows, a
wide character and a cluster counting once, pending wrap, DECCKM (`SS3 D`), S8C1T, the kitty
keyboard flags, `click_events=1` and `2` bytes, and every R211.3 snapshot-side precondition
(alternate screen, hidden cursor, no target, evicted prompt row).

##### 211.5 — Wiring the click into the input path

**Done (2026-12-23).** One call (`PromptClickRelease::send`) before `finalize_selection_drag`, which
clears the state that says the gesture was one click; the press is judged once into
`PromptClickPress` (modifiers, focus grace). The input gate is asked of a copy of `PaneLife`, so
a click on a held pane sends nothing and does not close it. Both kinds are recorded as
`KeyboardInput` with no key name, as mouse reports are. The policy is cached in the widget like
`macos_option_as_alt` and refreshed on every config apply (`widget.rs` plumbing). "One cell"
is anchor == end, as R211.3 words it: a press dragged away and back to its cell is still a click
(kitty treats any drag as no click; final review R10, conforms to the ruling).

Scope: `freminal/src/gui/terminal/input.rs` (one call at the single-click release),
`freminal/src/gui/view_state.rs` (the window-focus time for R211.7), and their tests.

What: at the in-rect primary release that collapsed a single click (no selection kept, anchor ==
end, `click_count == 1`, no modifiers at press or release), check the event-side preconditions of
R211.3 and R211.7 and that `click_to_move_cursor` is on, call `prompt_click_input`, and send `CursorKeys` through the key path's input
gate as `InputEvent::Key` or `ClickReport` as `InputEvent::PointerInput`, recording either.

Deliverable: `ShowHarness`-style tests: a click sends the bytes; a drag, a double click, a
modified click, a dismissing click, mouse reporting on, a scrolled-back view, an inactive pane, a
held pane, and a click right after focus send nothing; broadcast targets receive nothing.

##### 211.6 — Shell scripts opt in (v8)

**Done (2026-12-23).** The lead added to the contract: the bash and zsh strippers of an inherited
prompt remove both the v8 `A` and the v7 one (no `cl=`); a look-alike aid or another `cl=` value
stays. fish's version test uses builtins only; an unparsable version gets `cl=line`. The
version-marker mentions in `DESIGN_DECISIONS.md` move with 211.8.

Scope: `shell-integration/{bash/freminal-init.bash,zsh/freminal-integration,fish/vendor_conf.d/`
`freminal.fish,README.md}`, `freminal/src/shell_integration.rs` (version constant) and the script
tests.

What: R211.9 in the marker strings and the prompt-start functions of all three shells; version
marker and constant to 8.

Deliverable: the per-shell marker tests assert the new `A`; fish's version branch tested with a
stubbed `$version` both ways; shellcheck clean.

##### 211.7 — Benchmark gate

**Done (2026-12-23, at `a4b92061`).** Callgrind Ir in `run_workload` of a scratch driver
(80x24, `TerminalEmulator::handle_incoming_data` + `build_snapshot`) against `5395acb2`. Every
mode is within +2%. The GUI click path runs once per click and is not a hot path.

| Mode             | Base        | New         | Change |
| ---------------- | ----------- | ----------- | ------ |
| `snapshot_clean` | 3,996,035   | 4,010,035   | +0.35% |
| `snapshot_dirty` | 142,744,115 | 142,783,783 | +0.03% |
| `flood`          | 215,926,796 | 216,062,414 | +0.06% |
| `ascii`          | 215,926,144 | 216,004,012 | +0.04% |
| `osc_prompts`    | 13,859,350  | 13,900,148  | +0.29% |
| `osc_prompts_cl` | 13,469,918  | 13,520,424  | +0.37% |

`snapshot_clean` is 2,000 snapshots: 7 Ir each for the two new `Copy` fields.

`build_snapshot` gains two `Copy` fields: callgrind on the emulator's snapshot benches
(`freminal-bench-table`) against a base built from `/home/fred/GitHub/freminal-irbase`. Over +2%
is explained; +5% stops the task.

##### 211.8 — Documentation and changelog

**Done (2026-12-23).** The lead added to the contract the R211.10 fuzz seeds (four in each of
`ansi_parser` and `terminal_state`, new tokens in `fuzz/dict/ansi.dict`; `fuzz-replay` passes) and
the v8 marker mention in `DESIGN_DECISIONS.md`. B.71 written for 211.C1. The coverage and gaps
documents are regenerated by `cargo xtask vt render`.

Scope: `docs/vt/sequences/osc/osc-133-a.toml` and `osc-133-n.toml` (the options, freminal's
behaviour, the differences) then `cargo xtask vt check`; `Documents/KITTY_PROTOCOL_REFERENCE.md`
(the roadmap row for shell integration and a short section with the differences: unflagged prompts
under Q211.1 (a), `special_key`, `move-keys`, `cl` as `line`, no bell suppression);
`docs/shell-integration.md`; `shell-integration/README.md`; a `changelog.d/` fragment; and
`Documents/DESIGN_DECISIONS.md` "The OSC 133 marker convention" for the new `A` options; the
`FUTURE_PLANS.md` B.71 entry for 211.C1.

##### 211.9 — Final review

A `reviewer` over the whole branch diff against this section; every finding fixed or scheduled.

**Done (2026-12-23).** Two reviews, every finding fixed or recorded below; R211.13 ruled between
them. Final gates at `5b1d9802`: `cargo xtask test` 19525 passed (2 skipped), clippy, fmt,
machete, shellcheck, `check-windows`, `vt check`, `changelog check`, `lint-markdown`, `typos`,
`fuzz-replay`; the pty tests ran locally with no skip (bash 1/1, zsh 1/1, fish 2/2). Final
callgrind against `5395acb2`: `osc_prompts` +0.16%, `osc_prompts_cl` +0.25%, `snapshot_clean`
+0.35%, `snapshot_dirty` +0.03%, `flood` +0.06%, `ascii` +0.04%.

**First review (2026-12-23), no blockers.** R1 focus arriving between press and release: the
release is also checked against the focus grace (`FocusGrace`). R2 the report row and the keys
use the live window and nothing is sent from a scrolled snapshot. R3 clicks over an
autosuggestion: 211.C2, Q211.3, ruled R211.13 (subtasks 211.10–211.12). R4 fold-window unit and
gesture tests. R5 the `click_events=2` row above the newest marker, documented as a difference.
R6 the report column clamped to the grid. R7 doc comment moved back. R8 and R10 recorded in the
211.2 and 211.5 Done notes. R9 `PaneLife::accepts_reports` replaces the gate-on-a-copy. R11 the
stale-cursor limitation documented (kitty shares it). R12 the fish-before-4.1 start clamp
documented. R13 a text-sizing block's lower rows no longer count as glyphs.

**Second review (2026-12-23, whole branch after R211.13), no blockers.** R1 a child bash that
inherits the exported `PS1` without the script emitted the private option: bash writes it through
a prompt-time expansion of an unexported variable (a child gets arrows), tested; the zsh case
(exported `PROMPT`, rare) is a documented residual. R2 fish before 3.1 erases user binds when its
defaults install: the `commandline` variant starts at 3.1. R3 the zsh test now wraps
`forward-char` as an autosuggestion plugin does and the fish tests show a live autosuggestion, so
a script bound to the plain widgets fails them (mutation-checked). R4 the harness answers
`CSI ? u`, so fish runs with kitty flags as under freminal. R5 a click over an autosuggestion
moves to the end of the input and may beep: documented. R6 zsh also binds `main`. R7 an
exhaustive direction enum replaces a wildcard. R8 the marker key is computed once. R9 "put it
last" reworded as advice to emitters. R10 paragraphs rewrapped. R11 a skipped shell test passes
silently unless run with `--no-capture` (the existing convention; the tests run in CI once
211.C3 lands in Task 237, and Task 211's were run locally with every shell present). R12 a seed
with `freminal_move_keys=1`. R13 fish also binds vi `replace` and `replace_one`. R14 (identity
claims) needs no change: only a prompt claiming freminal's identity gets the pair, as ruled.
R15 code-point movement in fish documented.

##### 211.10 — Private move keys: option, target and send path

**Done (2026-12-23).** Both freminal marker forms (`aid=freminal-…` and the legacy
`freminal=1;fid=`) count as freminal's own; only the value `1` counts, and a later bad value
does not cancel it. The handler needed no change. Review found nothing to send back.

Scope: `freminal-common/src/buffer_states/{ftcs.rs,prompt_click.rs}`, the handler only if the
request type change needs it, `freminal/src/gui/terminal/prompt_click.rs`, their tests,
`fuzz/dict/ansi.dict`.

What: R211.13 design "Option" and "Bytes": parse `freminal_move_keys=1` into
`CursorKeySet::FreminalPrivate` only on a freminal-marked `A`/`N` with `cl=`; `Display`
round-trips it (last); the GUI sends `CSI 64976 u` / `CSI 64977 u` raw for that set, the
encoder's arrows otherwise.

Deliverable: parser tests (freminal vs foreign marker, with and without `cl=`, with
`click_events`, other values, order); GUI tests that a freminal private prompt sends the private
pair whatever DECCKM, kitty flags or S8C1T, and a foreign `cl=` prompt still sends arrows.

##### 211.11 — Private move keys in the scripts, and pty shell tests

**Done (2026-12-23).** Four pty tests in `freminal/src/shell_integration/move_key_tests.rs` drive
the real scripts with Right bound to insert text, synchronised on the scripts' `D`/`B` markers,
answering DA1/CPR, skipping with a visible `SKIP:` line when no usable shell is on PATH (bash must
pass a readline probe; the dev shell's own bash does not). Run locally with every shell present:
bash 1/1, zsh 1/1, fish 2/2 (`passive` and `commandline` variants on fish 4.9.3), no `SKIP`. The
lead broke the bash Right binding and the bash test failed. fish's version ranges print a variant
(`native`, `passive`, `commandline`, `none`). Review fix: a `typos` hit in a test assertion.

Scope: `shell-integration/` (bash, zsh, fish scripts), `freminal/src/shell_integration*` tests,
`freminal/Cargo.toml` (dev-dependency on the workspace `portable-pty`).

What: R211.13 design "bash", "zsh", "fish", "Scripts stay at v8": the `A` marker gains
`;freminal_move_keys=1` after `cl=line`; the bindings; the strippers; fish's version branches.

Deliverable: the marker tests updated; pty tests per shell with Right bound to insert text (the
private Right moves, plain `CSI C` inserts); fish's branches tested with stubbed versions;
shellcheck clean.

##### 211.12 — Private move keys: documentation

**Done (2026-12-23).** Option, byte pair, 7-bit exception and residuals documented; script
options amended everywhere they are listed; the coverage and gaps documents regenerated. Callgrind
re-run after 211.10's parser change (at `0d015503`, against `5395acb2`): `osc_prompts` +0.46%,
`osc_prompts_cl` +0.56%, every other mode unchanged from the 211.7 table.

Scope: `docs/vt/sequences/osc/osc-133-a.toml`, `osc-133-n.toml`, `Documents/KITTY_PROTOCOL_REFERENCE.md`,
`docs/shell-integration.md`, `shell-integration/README.md`, `Documents/DESIGN_DECISIONS.md`, the
changelog fragment.

What: the option, the byte pair as a freminal-private contract, the 7-bit exception, the
residuals; R211.9's script options as amended.

#### 211 — Cleanup entries

- **211.C1 — Right prompts defeat the end clamp.** Found at activation (R211.8). Surface: the click
  clamp in 211.4. Impact: with zsh `RPROMPT` (or fish's right prompt under `cl=line`), a click
  between the input and the right prompt sends extra Right keys; the shell stops at the end of the
  input and may beep. Scope of fix: freminal's zsh script marks the right prompt (`OSC 133 ; P ;
  k=r`), the target records its start, and the clamp stops before it. Verification: a zsh test with
  `RPROMPT` and a GUI test whose click in the gap sends exactly the keys to the end. Scheduling:
  `FUTURE_PLANS.md` B.71, written in 211.8, because wrapping `RPROMPT` interacts with prompt themes
  that set it after freminal's script runs, which wants its own design pass.
- **211.C2 — A click over an autosuggestion accepts it.** Found by the final review (R3).
  Surface: the end clamp in `freminal/src/gui/terminal/prompt_click.rs`. Impact: with
  zsh-autosuggestions (or fish before 4.1), a click right of the cursor over greyed suggestion
  text sends Right presses, which accept the suggestion. Scope of fix: the scripts bind a private
  key sequence to a plain motion widget and ask for it on `A`; the GUI sends that sequence
  instead of Right. Verification: a zsh test with a widget bound to Right that would insert text,
  and a click that moves without running it. Scheduling: fixed in this task under R211.13
  (subtasks 211.10–211.12).
- **211.C3 — Shell tests skip in CI and partly in the dev shell.** Found by the R211.13 design
  audit. Surface: the shell tests under `freminal/src/shell_integration/`. Impact: the `ci` dev
  shell has no zsh or fish, and the `default` dev shell's `bash` is built without readline and has
  no zsh, so the existing shell tests and the new pty tests skip there and run only where the host
  provides the shells. Scope of fix: add `pkgs.bashInteractive` and `pkgs.zsh` (and `pkgs.fish`
  to `ci`) in `flake.nix`, which needs the maintainer's `nix develop` step
  (`flake-dev-shell-discipline`). Verification: the shell tests report no `SKIP:` in CI.
  Scheduling: Task 237 (orchestrator, 2026-12-23), recorded in its stub; not done here because a
  flake change stops the lane. Task 211's pty tests skip visibly (`SKIP:` lines) and were run
  locally with every shell present.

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

Also in the same session (210.C16): start freminal with `--recording-path`, quit with Cmd+Q, and
check that `sequence_decoder.py --summary` reports a complete file (a footer, no truncation).
Then do the same with a recording started from the toggle.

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
  - **Status:** fixed in 142.4 (`341b816a`) under R142.3: kitty's and xterm's rule.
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

### Activation (2026-12-22) (Task 214)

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

### Subtasks (Task 214)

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
- 142.C1: an unscroll (`CSI Ps + T`) and a save from a top-anchored region renumber rows and
  move the window start; the anchored view follows them through the same `ReflowRemap`.
- 142.C3: fixed in Task 142 (PR #702 review); no longer owed here.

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
  pixel harness. Home: `FUTURE_PLANS.md` B.61; the thumb move itself was bounded in 215.C15, and
  B.61 now holds the hover and visibility cases.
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
- **215.C12 — Held output moved a scrolled-back view (PR review, CodeRabbit).** Output held behind
  a consent prompt or a partly applied file-transfer packet and applied later by the pump, a
  consent's expiry or the program's end skipped the note and recompute, so the view moved by the
  rows added and kept a stale offset after a held ED 3 or screen switch. Fixed in the PR-review
  commit: `note_view_before_output` and `settle_view_after_output`, shared by
  `handle_incoming_data` and `resume_keeping_view` (every resume path; the idle pump is unchanged).
  Tests run each of the four resume paths with held lines, a held ED 3 and a held screen switch.
- **215.C13 — Stale text in a view held at the oldest row (PR review, CodeRabbit, major).** At
  capacity the offset stays at the maximum while eviction moves the window's rows; after the rows
  had been rendered once, the snapshot cache (keyed on the offset) was reused and showed evicted
  text. Fixed in the PR-review commit: `build_snapshot` drops the cache when the window's first
  `RowNumber` moved (one compare at the live bottom). Test compares the held view with a fresh
  emulator line by line.
- **215.C14 — The eviction test for a queued scroll target never evicted (PR review, CodeRabbit).**
  Rewritten in the PR-review commit to fill to capacity first and assert `row_base` advanced and
  the named row is still retained and shown.
- **215.C15 — The thumb move presented everything (PR review, CodeRabbit).** The comment claimed
  no transform for a non-cell rect existed; `rect_damage_relative_to_terminal` does. Fixed in the
  PR-review commit: `ScrollbarDamage::ThumbMoved` merges the old and new rects into the pane's
  region, `Full` only when one does not convert. Hover and visibility stay `Full`
  (`FUTURE_PLANS.md` B.61). The pixel harness was not run for it.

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

## Task 217 — Nightly Fuzz Keeps Crash Details (v0.13.4; activated 2026-12-22)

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

**Moved (241.C8, 2026-12-23).** The seeded random source for the clipboard fuzz harness is `FUTURE_PLANS.md` B.69, promoted to Task 247 the same day.

**Verification.** A deliberately crashing test target, run with the nightly's flags in CI or
locally, produces an issue body containing the panic message and a backtrace. A finding whose
replay does not crash is reported as not reproducing.

### Activation (2026-12-22, against `e9b13402`)

**What fork mode does with a worker's output.** libFuzzer (`libfuzzer-sys` 0.4.13,
`FuzzerFork.cpp`) starts each job as `<argv[0]> <flags> <job corpus> ><TMPDIR>/…/<job>.log 2>&1`
through `popen`. With `-ignore_crashes=1` the parent copies only the job log's lines that
contain `ERROR:` or `runtime error:` into its own output, then deletes the log (the job's
destructor), and removes its whole temporary directory at exit. A Rust panic's message and
backtrace contain neither string, so they are lost; that is the bare `deadly signal` line of
issue #690. The parent also deletes logs of jobs that ended cleanly, and nothing in libFuzzer
can be told to keep them.

**Other facts the design rests on.**

- No `RUST_BACKTRACE` is set anywhere (`xtask`, the workflow), so even a kept log or a replay
  would print the panic message and `note: run with RUST_BACKTRACE=1`, not a backtrace.
  libfuzzer-sys's panic hook calls the default hook, then aborts, so the variable is enough.
  The ASan stack libFuzzer prints is unsymbolised on the runner (no `llvm-symbolizer`).
- Fuzz binaries are built with debug info (`optimized + debuginfo`), so a Rust backtrace is
  symbolised with file and line.
- The findings list (`findings-names.txt`), the dedupe and the issue body are built in bash in
  `.github/workflows/fuzz-nightly.yml`; the body names findings only. The artifact upload
  takes the whole `fuzz-artifacts` directory.
- The fuzz process already runs without the corpus token (`run_streaming` removes it); the fuzz
  step has no other secret in its environment, and only the sync step holds `GH_TOKEN`.
- `bwrap` 0.13.1 in the fuzz shell has `--argv0`; `actionlint` 1.7.12 is in both shells.
- Prototype (activation, not committed): running `base64` in fork mode with `argv[0]` set to
  a wrapper script made every fork job and fork-mode merge run through the wrapper, and the
  wrapper kept the failing jobs' output, `ERROR:` lines and stack included. A pathological run
  (every job failing at start) kept 374 logs in 20 s, so kept logs need a count cap.

**Design.**

- **Worker logs: `xtask` is the fork-mode `argv[0]`.** Under `--on-crash keep-going`, `xtask`
  starts the fuzz binary with `argv[0]` set to its own executable (`CommandExt::arg0`, or
  bubblewrap's `--argv0`) and two environment variables naming the real binary and a log
  directory. libFuzzer then runs every job through `xtask`, whose worker mode (checked first in
  `main`, before argument parsing) runs the real binary with the job's arguments and inherited
  output, and waits. On a clean exit it exits 0. On any other end it copies the tail of its own
  standard output (the job log libFuzzer opened, read with a positioned read, so no second copy
  of the output is written while the job runs) into the log directory, then exits with the same
  code (`128 + signal` for a signal, as `sh` would report). After the run, `xtask` names each
  kept log after the artifact it records (the `Test unit written to <prefix><name>` line):
  `<artifacts>/<target>/worker-logs/<name>.log`. Logs without such a line keep their
  `worker-…` name. Caps: at most 64 kept logs per run and target, at most 256 KiB each (the
  tail, where the panic is).
- **Backtraces.** Every fuzz process `xtask` starts gets `RUST_BACKTRACE=1` unless the caller
  set it, and none gets `GH_TOKEN`, `GITHUB_TOKEN` or the corpus token.
- **Replay: `cargo xtask fuzz-triage`.** For each `<target>/<name>` line of a findings list it
  replays the artifact once, unforked (`replay_args`, the same limits as `fuzz-replay`), and
  writes the full output (capped) to `<artifacts>/<target>/replay/<name>.log` and a markdown
  fragment to `<artifacts>/<target>/replay/<name>.md`. The fragment states the outcome:
  reproduced (crash, timeout, out-of-memory, with the exit code); **did not reproduce** (the
  input ran cleanly unforked); replay failed (killed by a signal, unexpected exit, missing
  file); or not replayed (`slow-unit-*`, which cannot fail a replay; or the time budget ran
  out). It then quotes an excerpt: the panic message and Rust backtrace, else the libFuzzer
  `ERROR:` block, else the last lines; from the worker log when the replay did not reproduce
  and one exists. Excerpts are capped in lines and bytes, stripped of control characters and
  fenced with a backtick run longer than any in the text. One finding's failure never stops the
  others; the command fails only on infrastructure errors (unreadable list, failed build).
  Caps: 50 findings and 300 s per invocation.
- **Workflow.** A `Replay findings` step after `Fuzz all targets` (`if: always()` and not
  skipped; `timeout-minutes: 15`; no secrets; `TMPDIR` on the runner's tmpfs) runs
  `fuzz-triage --sandbox none` over the run's `findings-names.txt`. The sync step appends, for
  each newly reported finding, its fragment while the body stays under 60,000 characters
  (GitHub's limit is 65,536), and says how many were left out and that the artifact has them.
  The run summary gets the same fragments under the same cap. The overhead allowances grow by
  10 minutes (window step 35 → 45, budget check 25 → 35).

**Open question: settled (recommendation, for the orchestrator).** The replay runs **in the
nightly job**, as a step. The built binaries and the artifacts are already on the runner, so a
second job would need an artifact round trip and might land on another runner with a cold
build. Running before the upload puts the replay logs in the same artifact, and before the sync
step lets the issue quote them. The cost is a bounded slice of the job's 300 minutes (the 300 s
cap, the step timeout, and the larger overhead allowance).

**Rulings.**

- **R217.1 (orchestrator, 2026-12-22).** The replay runs as a step inside the nightly job, as
  recommended: `cargo xtask fuzz-triage`, capped at 50 findings and 300 s per run, a 15-minute
  step timeout, and the overhead allowance raised by 10 minutes.
- **R217.2 (maintainer, 2026-12-22).** The `argv[0]` worker mode is approved with the proposed
  limits (the last 256 KiB per failed job, at most 64 logs per target, each kept log renamed
  after its finding). Conditions:
  - **Breakage detector.** libFuzzer re-running `argv[0]` for fork jobs is not documented, so
    a libFuzzer that stops doing it must be reported, not silently keep no logs. Every worker
    invocation (clean or not) appends one byte to `<artifacts>/<target>/worker-logs/.jobs`
    (`O_APPEND`). After a keep-going run `xtask` writes the count to
    `<artifacts>/<target>/fork-worker-jobs` and, when it is 0, warns. The workflow collects
    the targets whose count is 0 and shows a warning (`::warning::`, the run summary, and the
    findings issue: in the body when findings are posted, otherwise as its own comment unless
    the open issue already carries the same warning line). Covered by tests.
  - **Safe fallback.** If the substitution cannot be set up (no executable path, for example),
    `xtask` runs the binary as before and the count is 0. If the worker mode fails before it
    has started the real binary, it replaces itself with it (`exec`), so the job runs exactly
    as it would without the worker. Fuzzing and replay behave as today whenever the trick does
    not take.

### Subtasks (Task 217)

Each implementation subtask: action class IMPLEMENTATION, in `/home/fred/GitHub/freminal-217`;
scope limited to the files named; verification `cargo xtask test`, `cargo clippy --workspace
--all-targets --all-features -- -D warnings`, `cargo fmt --all -- --check`, `cargo machete`;
stop after verification, no commit (the task lead commits), no next subtask.

- **217.1 — Worker logs and backtraces.** *Scope:* `xtask/src/main.rs` (the worker-mode check
  only), new `xtask/src/fuzz/worker.rs`, `xtask/src/fuzz/exit.rs`, `xtask/src/fuzz/sandbox.rs`,
  `xtask/src/fuzz/mod.rs`, `xtask/src/fuzz/artifacts.rs`. *Change:* the worker mode, the
  `argv[0]` substitution for keep-going runs (both sandboxes), the post-run naming of kept logs,
  the caps, `RUST_BACKTRACE`, the token scrubbing, and R217.2's job counter, count file and
  fallbacks. Stop-mode runs, replay and merge are unchanged apart from the environment.
  *Tests:* worker mode against stub binaries (clean exit leaves no log but counts the job; a
  failing exit keeps the tail and mirrors the code; the count and size caps; a signal exit; a
  failure before the spawn falls back to running the binary); the `--argv0` placement in the
  bubblewrap command line; the naming of kept logs from `Test unit written to` (several kinds,
  no line, a duplicate name); the count file and the warning when it is 0; the environment the
  fuzz process sees. *Deliverable:* the diff and verification output.
- **217.2 — `cargo xtask fuzz-triage`.** *Scope:* new `xtask/src/fuzz/triage.rs` (and a
  `triage/` submodule directory if it needs one), `xtask/src/fuzz/mod.rs`,
  `xtask/src/fuzz/exit.rs` (a capturing variant of the run), `xtask/src/main.rs` (the
  subcommand). *Change:* the subcommand as in "Design". *Tests:* findings-list parsing and
  validation (bad lines, path traversal, unknown targets, the 50 cap); outcome classification
  for each exit; excerpt extraction (panic plus backtrace, libFuzzer `ERROR:` block, fallback),
  truncation, control-character stripping and fence choice; fragment rendering for every
  outcome, including the worker-log fallback; one end-to-end run over stub binaries in which a
  crashing, a clean and a signal-killed replay all produce fragments. *Deliverable:* the diff
  and verification output.
- **217.3 — Workflow.** *Scope:* `.github/workflows/fuzz-nightly.yml`. *Change:* the replay
  step, the issue-body details section with its size cap, the run-summary details, R217.2's
  worker-detector warning (summary, annotation, issue), the overhead numbers and the header
  comments, as in "Design"; every run step through the fuzz dev shell;
  no new `uses:`. *Verification:* `actionlint`; the sync step's bash run locally against a
  fixture artifacts directory, with the body checked under the cap. *Deliverable:* the diff
  and the local run.
- **217.4 — Documentation.** *Scope:* `fuzz/README.md`. *Change:* the nightly section says where
  worker logs and replay results land, what "did not reproduce" means, and how to read them
  from the artifact. *Verification:* `cargo xtask lint-markdown`.
- **217.5 — End-to-end check (task lead).** A temporary crashing target (not committed), fuzzed
  with the nightly's exact flags (`--on-crash keep-going --jobs 8 --sandbox none`, `TMPDIR` set
  as the workflow does), then `fuzz-triage` and the sync step's rendering: the body carries the
  panic message and a Rust backtrace, the worker log is under `worker-logs/`, and a finding
  whose input no longer crashes is reported as not reproducing. The detector reports a non-zero
  job count on that run, and a run with the substitution disabled reports 0 and still fuzzes.
  Recorded in a Done note.

### Done (Task 217)

- **217.1** in `838e6eeb`. The end-to-end run (217.5) found that no log was kept: libFuzzer's
  `>LOG` redirect is write-only, so reading the job log through a duplicate of the descriptor
  failed with `EBADF`. Fixed in `9e3e2b57` by reopening the descriptor's path read-only
  (`/proc/self/fd/<fd>`; pipes and terminals are never reopened), with a test that fails on the
  old dup. Review fixes in `477f5069`: the worker never changes a job's exit code (diagnostics
  cannot panic, log keeping runs under `catch_unwind`); the count file is written only for a
  completed run (`WorkerRun`); logs are named at keep time, duplicates take no slot, and the
  64-log cap counts this run's logs (`.kept`).
- **217.2** in `cc7a0845`; review fixes in `2f4ff814`: replay selection (`--first` new findings,
  round-robin across targets, slow units take no slot), a 60 s replay watchdog, runner paths
  redacted to `<repo>` and `~`, every Unicode format character stripped, and
  `cargo xtask fuzz-issue-body`, which renders the issue body and the summary details under a
  hard 60,000-byte cap with the closing text reserved (worst-case test: 5,000 new names, 200
  listed at maximum length, 19 detector targets, every fragment at maximum size).
- **217.3** in `600a408d`; review fixes in `2f4ff814` (a `Find new findings` step before the
  replay, `!cancelled()` on the replay, the body and summary rendered by xtask without the token,
  a minimal fallback body that keeps the dedupe list, the whole warning line matched).
- **217.4** in `d70acaac`, updated in `2f4ff814`.
- **217.5 (end to end).** A temporary target (not committed) crashing on inputs starting `CR!`
  and on the 30,000th input of a process, fuzzed for 60 s with `--on-crash keep-going --jobs 8
  --sandbox none` and `TMPDIR` set. First run (at `9e3e2b57`): 5,111 fork jobs through the
  worker, 2,780 findings; the `CR!` findings reproduced with the panic message and a symbolised
  `stack backtrace:`, and the counter findings were reported as not reproducing and quoted the
  worker log, which carries the panic and backtrace. A run with the xtask binary under `/tmp`
  and `--sandbox bwrap` (substitution refused) wrote a count of 0, warned, and still found 639
  crashes; the detector-only path commented once and stayed quiet when the issue already
  carried the warning line. The final review found that the body figures then quoted were
  rendered from fragments written before the review fixes, so the check was repeated at
  `59ad887c`, running the workflow's own step scripts with a fake `gh` whose issue already
  listed 300 of the findings: 3,373 jobs through the worker, 64 logs kept (the cap), 569
  findings, 269 new; all 50 replays were new findings and reproduced with backtraces; the issue
  comment is 59,891 bytes (and characters) with 200 listed names and 18 backtraces, the summary
  60,038 bytes; neither, nor any replay fragment, contains a `/home`, `/tmp` or `/nix/store`
  path (registry frames read `~/.cargo/...`), and the fake token appears nowhere. That run
  found no counter crash, so a non-reproducing finding was planted (a harmless input beside a
  real kept log renamed after it): it was reported as not reproducing, quoting the log's panic
  and backtrace, with no absolute path. `fuzz-replay` and `fuzz-smoke` pass on all 19 targets.

### Cleanup entries (Task 217)

- **217.C1 — The replay watchdog kills only the replay process (xtask).** *Surface:* review
  round B. A child process that outlived the replay and held the output pipe would keep the
  replay step running until its 15-minute timeout (the later steps still run). *Impact:* none
  today: no fuzz target starts a process. *Status:* first scheduled to `FUTURE_PLANS.md` B.43;
  the PR review raised it again and it is fixed as 217.C7, so B.43 is withdrawn.
- **196.C2 (from Task 196): fixed in 217.6.** Since Task 196 the `ansi_parser` target runs the
  bulk parser and the per-byte reference on every input, at about 420 to 470 inputs/s against
  about 1,150 before (Task 196's figures), and its "Plateaued" entry in `fuzz/nightly-plan.txt`
  was wrong. **217.6:** `ansi_parser` gets 4 minutes instead of 1: the old minute ran about
  69,000 inputs, the same count now takes about 2.7 minutes, and the bulk path has had no
  nightly time. The minutes are added (total 90 to 93; no other entry was plateaued with minutes
  to spare), and 93 plus the 35-minute overhead allowance stays inside the 290-minute limit.
  The stale comment is replaced with the reason; `fuzz/README.md` gives the new total.
- **217.C2 — Fork-job logs could not be read on macOS (xtask; CI, PR #700).** *Surface:*
  `Test macos-latest`: the write-only tail test failed with `EACCES` and the worker scenario
  kept no log. *Cause:* off Linux the worker reopened its job log through `/dev/fd/N`, which on
  macOS (and the BSDs) duplicates the descriptor, keeping the write-only mode of libFuzzer's
  `>LOG` redirect; only Linux's `/proc/self/fd/N` opens the file anew. Reading the path back
  needs `F_GETPATH` (`libc`, `unsafe`), and piping every job through the worker would change
  the job's own I/O. *Fix:* fork-job logs are kept on Linux only (the nightly's platform). On
  other platforms the worker is not engaged: the binary runs as before, and neither a count
  file nor the "no fork job" warning is produced (Windows used to warn on every keep-going run
  as well). The log-reading tests are gated to Linux with that reason; the platform decision is
  a pure function tested for each OS. *Verification:* `cargo xtask check-macos`, the Linux
  suite, and the macOS CI job. *Status:* fixed in the commit that records this entry.
- **217.C3 — Path redaction did nothing on Windows (xtask; CI, PR #700).** *Surface:*
  `Test windows-latest`, eight redaction tests. *Cause:* a directory was registered only when
  `Path::is_absolute()`, which is false on Windows for a `/`-rooted path without a drive, so no
  prefix was ever replaced. *Fix:* prefixes are treated as text; a directory with a root is
  accepted, and `/` alone and relative paths are still ignored. *Verification:* the Windows CI
  job. *Status:* fixed in the commit that records this entry.
- **217.C4 — Report paths used `\` on Windows (xtask; CI, PR #700).** *Surface:*
  `Test windows-latest`, two render tests. *Cause:* the replay and worker-log paths in a
  fragment were built with `Path::join(..).display()`. They name files inside the uploaded
  artifact, so they now use `/` on every platform. *Verification:* the Windows CI job.
  *Status:* fixed in the commit that records this entry.
- **217.C5 — The workflow's name check and `fuzz-triage` disagreed (workflow, xtask; PR #700
  review).** *Cause:* the workflow's `valid_re` capped only the part after the kind prefix at
  128 characters, while `fuzz-triage` caps the whole name at 128 and accepted a bare prefix. A
  name the workflow counted as new but `fuzz-triage` dropped was never listed, so never deduped,
  and was reported again every night. *Fix:* `fuzz-triage` rejects a bare kind prefix (libFuzzer
  always appends a hash), and the workflow bounds each kind's suffix so the whole name is at most
  128 characters. *Verification:* a test reads both `valid_re` lines from the workflow, checks
  they are identical and agree with the list parser at every boundary; it fails on the old
  pattern. *Status:* fixed in the commit that records this entry.
- **217.C6 — The README implied every finding has both logs (docs; PR #700 review).** *Fix:*
  the command table, the triage steps and the nightly section say that every listed finding gets
  a report but only replayed ones (at most 50 within 300 s, slow units never) get a replay log,
  and that at most 64 fork-job logs are kept per target per run, on Linux only. *Status:* fixed
  in the commit that records this entry.
- **217.C7 — A replay could outlast its watchdog (xtask; PR #700 review; was 217.C1).** *Cause:*
  the watchdog killed only the replay process and the reader waited for end-of-file, so a
  grandchild holding the output pipe kept the step waiting. *Fix:* `run_captured` stops waiting
  at the limit: it kills the child, gives the reader a short grace to reach end-of-file, and
  otherwise returns what was read, marked killed. No process groups: that needs `unsafe` or a
  spawned `kill`, and would change how Ctrl-C reaches a replay. *Verification:* a Unix test whose
  replay leaves a background child holding the pipe returns within the limit and keeps the
  output read so far; it hangs on the old code. *Status:* fixed in the commit that records this
  entry.

### Review findings (Task 217)

- **Issue-body cap (orchestrator).** The 217.3 body measured 60,300 bytes: the closing lines were
  appended after the cap check. Fixed in `2f4ff814` (`fuzz-issue-body`, worst-case tests).
- **Correctness review.** R1 (50 replays spent on old findings or one target) and R2 (a run that
  never started wrote a count of 0) fixed in `2f4ff814` and `477f5069`; R3 (no replay time limit)
  fixed in `2f4ff814`, remainder 217.C1; R4 (old logs fill the cap locally) fixed in `477f5069`;
  R5 (prefix-only warning match), R6 (`always()` replay), R7 (overhead comment), R8 (unused id),
  R9 (bool in a tuple) fixed in `2f4ff814`.
- **Adversarial review.** R1 (noisy target takes every replay) and R2 (a worker `eprintln!` on a
  full tmpfs turns the run red) fixed in `2f4ff814` and `477f5069`; R3 (cap counted old logs and
  duplicates) fixed in `477f5069`; R4 (runner paths in the public issue), R5 (format characters)
  and R6 (rebuilding xtask during a run, documented in `fuzz/README.md`) fixed in `2f4ff814`.
- **Final review (whole branch, `3e0e64f8`).** R1 (runner temp, artifacts and cargo paths not
  redacted) fixed in `96312cfc`; R2 (the 217.5 body figures came from pre-fix fragments) fixed by
  repeating the check at HEAD (above); R3 (dedupe matched substrings of quoted output, now
  whole lines), R4 (invalid names counted as new every night), R5 (always-true check), R6 (the
  stderr test did not guard `note`), R7 (prefix replaced mid-name; a fragment offered one byte
  too many) fixed in `96312cfc`.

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

## Task 219 — Bash Integration Reads the System Startup Files (activated 2026-12-22, v0.13.4)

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

### 219 — Activation (2026-12-22)

Branch `task-219/bash-system-startup` from `main` at `ee713f8f` (Tasks 181 and 218 merged).

#### 219 — What bash reads (bash 5.3 source, read 2026-12-22)

From `shell.c` (`run_startup_files`, `execute_profile_file`, `execute_bashrc_file`),
`builtins/evalfile.c` (`maybe_execute_file`), `builtins/exit.def` (`bash_logout`) and
`config-top.h`; checked against the manual's INVOCATION section and with fixture files only.

| Invocation                            | Files, in order                                                                    |
| ------------------------------------- | ---------------------------------------------------------------------------------- |
| Login (`--login`, `argv[0]` `-bash`)  | `/etc/profile`, then the first of `~/.bash_profile`, `~/.bash_login`, `~/.profile` |
| Interactive non-login                 | `SYS_BASHRC` if compiled in, then `--rcfile` or `~/.bashrc`                        |
| `--posix` (login or not), interactive | `$ENV` only                                                                        |
| Login shell exit                      | `~/.bash_logout`, then `SYS_BASH_LOGOUT` if compiled in                            |

- "The first of" is decided by the open, not by `-f`: `maybe_execute_file` returns 0 only when
  the open fails with `ENOENT`, so an unreadable file or a directory ends the search (with an
  error), and a dangling symlink does not.
- `SYS_BASHRC` is a build option and absent upstream: Debian, Ubuntu and Arch build it as
  `/etc/bash.bashrc`, nixpkgs as `/etc/bashrc`; Fedora and Apple's bash do not build it (their
  `/etc/bashrc` is sourced by the skeleton `~/.bashrc` or by `/etc/profile`).
- Startup files are run with `interactive` cleared (`FEVAL_NONINT`), as the `.` builtin runs a
  file, so a file sourced by the script sees the same state.

**What freminal does today.** portable-pty starts the default shell (Unix, no `[shell]`, no
`--shell`) as a login shell (`argv[0]` `-bash`). With integration off that bash reads
`/etc/profile` and the personal login file. With integration on, freminal starts
`bash --posix` with `ENV=freminal-init.bash`: not a login shell, so the script's login branch
never runs; the user gets `~/.bashrc` and no system file, no `~/.bash_profile` and no
`~/.bash_logout`. zsh and fish keep the login shell (their injection only sets variables). An
explicitly configured shell is a non-login shell with integration on or off. On Windows the
default program is `cmd.exe`, so a bash there is always one the user named.

The `--posix` flag was there only to make bash read `$ENV` (`DESIGN_DECISIONS.md`, "Shell
Integration Architecture"; the script's Step 1 comment; "Startup Failure and Teardown" records
only the `args[0]` trap). Tasks 145 and 181 record nothing that depends on it.

#### 219 — Rulings (orchestrator, 2026-12-22)

Governing principle: integration on starts the same kind of shell, reading the same files, as
integration off.

- **R219.1 — The injected bash is a login shell exactly when the spawn without integration
  would be (option a).** Unix default program: `bash --posix --login` with `ENV`; the script
  reads `/etc/profile`, then the first personal login file by bash's open rule (not `-f`).
  An explicitly configured shell and Windows stay non-login. Logout files run at exit, natively.
- **R219.2 — A non-login bash is started with `--rcfile freminal-init.bash` (option a)**, no
  `--posix` and no `ENV`, so bash reads its own compiled-in `SYS_BASHRC` (or none); the script
  then reads `~/.bashrc`. Rejected: probing a list of system paths, which reads files bash does
  not (Fedora, macOS) and runs Fedora's `/etc/bashrc` twice. With R219.1 the script only does
  what bash does, so a file runs twice only when it would without freminal; no guard is added.
- **R219.3 — No startup file's errors are silenced (option a).** The `2>/dev/null` on each
  sourced user file goes; bash shows startup-file errors and prompts, and after `set +o posix` a
  failing `.` does not abort the script, so the silencing protected nothing.
- Lead decisions accepted: 219.C1 fixed here, 218.C1 as subtask 219.3, the fake-`/etc` test
  approach below (the login tests point the script's one `/etc/profile` reference at the fake
  file; no test-only setting in the product script), and the matrix in 219.2.

**zsh and fish: largely at parity; the gaps are Task 237.** zsh is started as a login shell and
`ZDOTDIR` moves only the user's files: the global `zshenv`, `zprofile`, `zshrc` and `zlogin` are
read as without freminal. fish is started as a login shell; prepending to `XDG_DATA_DIRS` adds a
`vendor_conf.d` directory and keeps the existing ones (fish 4.9.3 with `XDG_DATA_DIRS` unset
uses the same directories as freminal's fallback), and fish's system `config.fish` comes from
its sysconf directory. The spec review (219.5) found four gaps: a `ZDOTDIR` set by
`/etc/zshenv`, a pane `env` setting `ZDOTDIR` or `XDG_DATA_DIRS`, saved values read from
freminal's own environment, and fish leaving its directory in `XDG_DATA_DIRS`. They are Task
237 (orchestrator ruling, 2026-12-22). zsh's silenced `.zshenv` errors are fixed here (219.C9).

- **R219.4 — The shell kind is decided from the program portable-pty will run (orchestrator,
  2026-12-22).** *Unix: fix here (219.C10).* Today `detect_shell` reads freminal's own `$SHELL`,
  while a default-program builder runs `get_shell()` (the builder's `SHELL`, including a pane
  `env` `SHELL`, or the password database). *Windows: ruled by the maintainer on 2026-12-23
  (219.C11): integration only for the program portable-pty runs, `cmd.exe` by default.* Before
  the ruling, with no shell configured, integration off ran `ComSpec` (`cmd.exe`) and
  integration on ran the bash named by freminal's `$SHELL`.
- **R219.5 — Apple's `/bin/bash` starts as without integration (orchestrator, 2026-12-23).**
  On macOS, when the program to run is Apple's bash (the canonical resolved path is
  `/bin/bash`), freminal does not do the login injection: no `--posix`, no `ENV`, no sentinels.
  An explicitly configured `/bin/bash` keeps the `--rcfile` launch, which works there. *Why:*
  Apple's bash ignores `$ENV` under `--posix` (219.C21), so no Apple `/bin/bash` user had working
  integration before, and this gives them exactly the shell they get with integration off rather
  than a non-login or POSIX-mode one. The alternative, the `--rcfile` launch reading the login
  files, breaks the "same kind of shell" principle and is `FUTURE_PLANS.md` B.70.
- **Exported functions with non-identifier names (orchestrator, 2026-12-22): accepted and
  documented (219.C14).** The login bash starts in POSIX mode, which does not import them; the
  integration started bash with `--posix` before this task too, so it is not a regression.
- **Justified, not fixed (orchestrator accepted):** the non-login tests source the script from a
  generated rcfile instead of running `--rcfile <script>`, because the host's system bashrc runs
  first and must be neutralised; a `POSIXLY_CORRECT` or `SHELLOPTS=posix` exported into
  freminal's environment makes a non-login bash ignore `--rcfile` (documented in
  `docs/shell-integration.md`).

#### 219 — Subtasks

Each: action class IMPLEMENTATION, scope the files named, verification `cargo xtask test`,
`cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo machete`, stop
after verification, no commit.

- **219.1 — Spawn by login kind (R219.1, R219.2, 219.C1 and 219.C2 spawn side).** *Scope:*
  `freminal-terminal-emulator/src/io/pty.rs` (injection and its tests). Unix default-program
  builder: argv `[shell, "--posix", "--login"]`, `ENV` = the script; the user's `ENV` (the
  builder's value, or the pane `env` value, which is applied later) is kept in
  `__FREMINAL_BASH_ENV` when set, and `__FREMINAL_BASH_RESTORE_ENV=1` tells the script to
  restore it. Any other bash (explicit builder, Windows default program): `--rcfile <script>`
  appended, `ENV` untouched, both sentinels removed. Tests for each case, including a pane `env`
  `ENV`.
- **219.2 — The script reads what bash reads (R219.1–R219.3, 219.C1 script side).** *Scope:*
  the three scripts (version marker only for zsh and fish), `shell-integration/README.md`
  (marker), `freminal/src/shell_integration.rs` (version constant, module doc), new
  `freminal/src/shell_integration/startup_tests.rs`, `test_shells.rs`. First, when the restore
  sentinel is set: restore or unset `ENV` and unset both sentinels. Login: `/etc/profile`, then
  the first personal login file whose open does not fail with "no such file"; non-login:
  `~/.bashrc`. No `2>/dev/null`. Version v6 to v7. *Tests (fake `/etc`):* login shells run the
  product invocation (`bash --posix --login -i`, `ENV` = a copy whose single `/etc/profile`
  reference is replaced by the fake file, asserted to occur once): order, each of the three
  personal files chosen correctly, an unreadable `~/.bash_profile` stopping the search (skipped
  as root), a dangling symlink not stopping it. Non-login shells (`--rcfile` with the 218 rcfile
  that runs the fake system bashrc): with and without a system bashrc, a Fedora-style
  `~/.bashrc` that sources it running it once, markers unchanged. A startup-file error is
  visible on stderr. `ENV` restored or unset, and an interactive `sh` started inside the
  session does not run the integration again.
- **219.3 — 218.C1: markers with `functrace` or `extdebug` (Lead).** *Scope:* the bash script,
  `marker_tests.rs`. The DEBUG trap returns at once when called from inside a function
  (`FUNCNAME[1]` set and not `main`). Tests: `set -T` and `shopt -s extdebug` before the hooks,
  markers equal to a bare bash's; each fails without the guard.
- **219.4 — Docs and changelog.** *Scope:* `docs/shell-integration.md`,
  `shell-integration/README.md`, `Documents/DESIGN_DECISIONS.md` ("Shell Integration
  Architecture", "Startup Failure and Teardown"), comments in `pty.rs` that describe the launch,
  a fragment in `changelog.d/`. Plainly: a bash user whose `~/.bash_profile` does not source
  `~/.bashrc` now gets the same files as with integration off; startup-file errors now show.
- **219.5 — Reviews.** A spec-conformance review against the bash manual and source (and the
  zsh/fish parity claim above) and an adversarial review (startup files that `exit`, set
  `PROMPT_COMMAND`/`PS0`/DEBUG traps or `set -u`, `--norc`, sudo, nested shells, an integration
  already loaded, bash-preexec now that non-login bash is not in POSIX mode at startup).
- **219.6 — Review fixes.** 219.C4–C9 and C13: POSIX-startup defaults reset on the login
  launch, `BASH_ARGV0`, file choice outside the `.` (top-level `break`/`continue` in a user
  file), `~` paths, an unexported recursion guard, a `nounset`-safe PS0 fragment, the `ENV`
  path escaped for bash's expansion, zsh's `.zshenv` errors shown, comments and docs.
- **219.7 — R219.4, Unix half (219.C10), and 219.C14 docs.** *Scope:* `pty.rs` (shell
  detection for a default-program builder from `get_shell()` after the pane env), its tests,
  `docs/shell-integration.md` and `DESIGN_DECISIONS.md` (the non-identifier function names).
  The Windows half (219.C11) followed the maintainer's ruling as 219.9.
- **219.9 — 219.C11, Windows.** *Scope:* `pty.rs` (`resolve_shell_program` uniform across
  platforms, Windows tests), `docs/shell-integration.md`, `DESIGN_DECISIONS.md`.
  **Done:** one `resolve_shell_program` applies the pane `env` to a copy of the builder with
  `apply_extra_env` and asks `get_shell()` (`ComSpec` on Windows); `TODO(219.C11)` removed;
  two `cfg(windows)` tests (default program gets no injection, explicit bash gets `--rcfile`).
- **219.10 — PR #713 review fixes, 219.C17–C20.** *Scope:* the bash script, `pty.rs` (the
  `BASHOPTS` sentinel), `startup_tests.rs`, and docs/changelog where they describe it.
  **Done:** `__FREMINAL_BASH_OPTS` (login only, from the builder after the pane env) re-applied
  by the script after the resets, then unset; `inherit_errexit` reset behind a feature test;
  `--noediting` and run-time tags in the tests, `tagged` reads the last match; `BASH_VERSINFO`
  skip below 4.4. The CI failure reproduced locally with a readline-enabled bash (nixpkgs'
  plain `bash` has no readline, which is why the lead's check did not echo); the fixed tests
  pass under it with and without `--noediting`.
- **219.11 — R219.5, 219.C21.** *Scope:* `pty.rs` (the macOS system-bash decision, tested with the
  OS as a parameter), `startup_tests.rs` (an echo-proof `$ENV` probe skipping the login tests),
  `docs/shell-integration.md`, `shell-integration/README.md`, a changelog line.
  **Done:** `HostOs` and a pure `is_apple_system_bash_login(os, launch, canonical)` (tested on
  Linux for every OS), canonicalized only for the macOS login launch; `plan_shell_integration`
  returns no plan and logs once at info. An explicit `/bin/bash` stays the `--rcfile` launch. A
  skipped plan still sets `TERM_PROGRAM` (gated only on `set_term_program`, as for `sh`) and
  clears `FREMINAL_SHELL_FEATURES`. The startup tests and the escaped-`ENV` test skip on an
  echo-proof `$ENV` probe on macOS only; elsewhere a failed probe fails the test (lead review
  fix, so the login tests cannot skip silently on Linux).

#### 219 — Done

- **219.1** — `BashLaunch` picks login for the Unix default program, otherwise `--rcfile`;
  `BashLogin` keeps the user's (or the pane's) `ENV` in the sentinel; Windows-separator review fix.
- **219.2** — the script restores `ENV`, reads the system profile and the first personal login
  file (login) or `~/.bashrc` (non-login) by bash's open rule, unsilenced, before the
  `TERM_PROGRAM` guard (219.C3); v7; `startup_tests.rs` (11 tests, each but the non-login
  matrix failing on the old script). Lead decision: the `-e` test differs from bash's open only
  when a directory on the path cannot be searched (bash stops with an error, the script goes
  on); recorded in the script's comment.
- **219.3** — 218.C1 fixed: the DEBUG trap returns inside a shell function (`FUNCNAME[1]` set,
  not `main`); three marker tests (`set -T`, `extdebug`, a user function call) each failing
  without the guard; shared test helpers moved to `test_shells.rs`.
- **219.4** — `docs/shell-integration.md` (both launches, the login-shell `~/.bashrc` point and
  its fix, the hidden-errors item replaced), `shell-integration/README.md`,
  `DESIGN_DECISIONS.md`, fragments `bash-startup-files.toml` (changed, with migration) and
  `bash-markers-functrace.toml` (fixed).
- **219.6** — 219.C4–C9 and C13 fixed, each with a test failing without it. Lead decision:
  `inherit_errexit` is reset unconditionally on the login launch, because an imported
  `BASHOPTS` reads back as the live state and a user's own request cannot be told apart.
- **219.7** — Unix half of R219.4 (219.C10): `resolve_shell_program` asks a copy of the builder,
  with the pane's `SHELL`, for `get_shell()`; Windows unchanged behind `TODO(219.C11)` (must
  go before merge). 219.C14 and the `POSIXLY_CORRECT` note documented (nested shells do import
  the functions, checked with fixtures).
- **219.8** — final-review fixes: `BashInjection` (`Login`/`NonLogin`) re-asserted after the pane
  env, `plan_shell_integration` shared by `run_terminal` and the tests (probe only when
  injecting), Windows-correct escaped `ENV` assertions, docs and changelog wording.

#### 219 — Review findings

- **Spec review (`20e840ec`)** S-R1–S-R14 and **adversarial review (`ef1285a7`)** A-R1–A-R11:
  dispositioned as cleanup entries 219.C4–C15 below (C4–C9, C13 fixed in 219.6; C10 in 219.7;
  C11 pending the maintainer; C12 to Task 237; C14 documented; C15 skill text for the
  maintainer). S-R14 (bash 3.2 `FUNCNAME` unknown): the guard treats unset and `main` alike.
- **Final branch review (`ecb8889f`).** R1 (a Windows unit test compares the unescaped `ENV`),
  R5 and R6 (changelog), R7, R8 and R15 (docs), R9 (pane sentinels on a non-login launch), R10
  and R11 (probe only when injecting; one helper shared by `run_terminal` and the tests), R12
  (stronger fallback assertion), R14 (module doc): fixed in 219.8. R2 (`TODO(219.C11)`): goes
  with the maintainer's Windows ruling. R4 (status rows): fixed, Task 219 `In progress`.
  **R3 (login launch does not export `SHELL`): no change, the premise is wrong.** portable-pty's
  `as_command` sets the child's `SHELL` to `get_shell()` for every spawn, default program or
  not, before the builder's own variables (`cmdbuilder.rs`, `cmd.env("SHELL", shell)` then
  `cmd.envs(...)`), so both launches export the same `SHELL`. **R13 (host files still run in
  tests): accepted.** A login bash runs the host's `SYS_BASH_LOGOUT` at exit and zsh always
  reads the global `zshenv` (zsh manual: "this cannot be overridden"); no assertion depends on
  either, as Task 218 recorded for zsh.
- **219.8 — Final-review fixes** (the items above marked fixed in 219.8).

#### 219 — Cleanup entries

- **219.C1 — The injected `ENV` leaks into every child (product).** *Surface:* activation. An
  interactive `sh` (bash as `sh` on Fedora, macOS, NixOS) or `bash --posix` started inside a
  session reads `ENV` and runs the integration again (second set of markers, literal `\[` `\]`
  in its prompt); the user's own `ENV` is overwritten. *Fix:* 219.1 and 219.2.
  *Verification:* the `sh` test in 219.2. *Scheduled:* this task.
- **219.C2 — A pane `env` `ENV` turns the integration off (product).** *Surface:* activation.
  The layout's per-pane `env` is applied after injection, so its `ENV` replaces the script's;
  `bash --posix` then reads only that file. *Fix:* 219.1 keeps the pane value in the sentinel.
  *Verification:* the pane-env test in 219.1. *Scheduled:* this task.
- **219.C3 — A pane `TERM_PROGRAM` override skips every startup file (product).** *Surface:*
  review of 219.2. The script's `TERM_PROGRAM` guard came before the startup-file step, and a
  pane `env` is applied after `TERM_PROGRAM`, so an injected bash whose pane renames
  `TERM_PROGRAM` read no startup file at all (a login bash in POSIX mode reads only `$ENV`).
  *Fix:* the startup files are read before the guard, which now gates only the integration.
  *Verification:* a login and a non-login test with another `TERM_PROGRAM`. *Scheduled:* this
  task (219.2 review round).
- **219.C4 — `set -u` in a startup file stops every command (product, since Task 145).**
  *Surface:* adversarial review (A-R2). The PS0 fragment's `${#FUNCNAME[@]}` is unbound at top
  level under `nounset`, so each submitted line errors in PS0 and never runs. *Fix:* a
  `nounset`-safe depth test. *Verification:* a marker test with `set -u` in a startup file.
  *Scheduled:* this task, 219.6.
- **219.C5 — The login bash keeps POSIX-mode startup defaults (product).** *Surface:* spec
  review S-R1 (blocking), adversarial A-R1. `--posix` at startup makes bash choose
  `HISTFILE=~/.sh_history`, `MAILCHECK=600` and `inherit_errexit` on; `set +o posix` undoes none
  of them, so history goes to another file and freminal's history palette reads nothing. It also
  skips importing exported functions whose names are not identifiers (see 219.C14). *Fix:* on
  the login launch only, reset each to bash's normal default unless it came from the
  environment. *Verification:* tests per default. *Scheduled:* this task, 219.6.
- **219.C6 — Sourcing the script by hand recurses (product).** *Surface:* A-R4. With startup
  files read before the `TERM_PROGRAM` guard, a `~/.bashrc` that sources the script crashes bash
  in any terminal (under freminal it already did). *Fix:* an unexported in-progress guard
  around the startup-file step. *Verification:* a test with such a `~/.bashrc`. *Scheduled:*
  this task, 219.6.
- **219.C7 — `$0` is the shell's path, not `-bash`, in the login shell (product).** *Surface:*
  S-R2, A-R5. Dot files testing `$0` for a leading `-`, the default prompt's `\s` and error
  prefixes differ. *Fix:* `BASH_ARGV0="-${0##*/}"` on the login launch (bash 5.0+; a plain
  variable before). `ps` still shows the path, and an unset `HOME` is not filled from the
  password database as bash does for `-bash` (the script's `~` expansion finds the files
  anyway): accepted, recorded in the script comment. *Scheduled:* this task, 219.6.
- **219.C8 — The injected `ENV` path is expanded by bash (product, since `ENV` injection).**
  *Surface:* S-R12. bash expands `$ENV` (parameter, command and arithmetic expansion) before
  opening it, so a resources path holding `$`, `` ` `` or `\` names another file. *Fix:* escape
  them for a double-quoted context in `BashLogin`. *Verification:* a unit test and a real bash
  test with such a path. *Scheduled:* this task, 219.6.
- **219.C9 — zsh hides errors from the user's `.zshenv` (product).** *Surface:* S-R5; R219.3
  applies to every startup file. *Fix:* drop the `2>/dev/null`. *Verification:* a zsh test.
  *Scheduled:* this task, 219.6.
- **219.C10 — The shell kind comes from freminal's `$SHELL`, not the program run (product,
  Unix).** *Surface:* S-R3, A-R11; R219.4. *Fix:* for a default-program builder, detect from
  `cmd.get_shell()` after the pane env is known (a pane `env` `SHELL` counts). *Verification:*
  tests with a builder or pane `SHELL` naming bash, zsh, fish and another shell while freminal's
  own `$SHELL` differs. *Scheduled:* this task, 219.7.
- **219.C11 — Windows: integration replaces `cmd.exe` with bash (product).** *Surface:* S-R3,
  A-R11; R219.4. **Ruled (maintainer, 2026-12-23): integration applies only to the program
  portable-pty runs, so with no shell configured Windows runs `cmd.exe` with integration on, as
  with it off.** *Fix:* 219.9 (one `resolve_shell_program` for every platform; the
  `TODO(219.C11)` goes).
- **219.C12 — zsh/fish parity gaps.** *Surface:* S-R4, S-R6, S-R13. *Scheduled:* Task 237.
- **219.C13 — Stale and imprecise comments and docs.** *Surface:* S-R7, S-R8, S-R10, A-R7,
  A-R8, A-R10. *Fix:* 219.6.
- **219.C14 — Exported functions with non-identifier names are not imported by the login
  bash.** *Surface:* S-R1. *Disposition:* documented in `docs/shell-integration.md` and
  `DESIGN_DECISIONS.md` (219.7).
- **219.C15 — The `freminal-shell-integration` skill names the old argv.** *Surface:* A-R7.
  `.opencode/skills/freminal-shell-integration/SKILL.md`, "Spawn-time injection", the second
  bullet. *Replacement text (for the maintainer, who applies skill edits):* "- Bash injection
  starts the same kind of shell as without integration. A login bash (the Unix default program)
  is `replace_default_prog([shell, "--posix", "--login"])` with `ENV` set to the script, which
  restores the user's `ENV` and reads the login files itself; any other bash gets
  `--rcfile <script>` and no `ENV`. Keep the shell as `args[0]`: pushing a flag as the first
  argument of a default-program builder makes bash unspawnable." *Scheduled:* the maintainer's
  hand-over list (orchestrator).
- **219.C16 — Invocation table padding (PR #713, thread 5039229749).** *Declined:* the table in
  "What bash reads" is already aligned; all six rows, header and separator included, are 126
  ASCII characters, and `cargo xtask lint-markdown` (MD060 enabled) passes.
- **219.C17 — Test tags and nested-shell sentinels could match echoed input (PR #713, threads
  5039229761, 5039229801).** **CI failure on `b027b449`** (Test on ubuntu-latest,
  ubuntu-26.04-arm and macos-latest, and Coverage): on the runners bash 5.3 runs readline on the
  piped stdin and echoes each typed line, with redraw noise, after the `133;B` marker (readline
  sets `_rl_echoing_p` when `tcgetattr` fails with `ENOTTY`, `rltty.c` `rl_prep_terminal`), so
  `tagged` read the command text (`%s\n' "$HISTFILE"`) and four or more startup tests failed.
  The lead's local run did not echo, so that check did not show the tests were safe. A nested
  shell that never ran could also have passed on the echoed sentinel. *Fix:* 219.10 starts the
  test shells with `--noediting` (no test checks readline; the markers come from PS0,
  `PROMPT_COMMAND` and the DEBUG trap, which run either way) and builds every parsed tag and
  sentinel at run time, so only command output holds the expanded text. *Verification:* the
  failure reproduced locally (or an injected echo), then passing; a scratch copy with the
  nested shell replaced by `true` fails.
- **219.C18 — The `inherit_errexit` tests fail on bash older than 4.4 (PR #713, thread
  5039229817).** The macOS `test` job runs `cargo xtask test` outside the dev shell, so the
  `bash` on `PATH` can be Apple's 3.2. That job failed on `b027b449`, through the echo defect
  (219.C17); on a 3.2 bash this test would fail on its own as well. *Follow-up (CodeRabbit, same
  thread):* `login_applies_exported_bashopts_before_the_startup_files` still typed the
  `inherit_errexit` query on every bash, and on bash before 4.4 its "invalid shell option
  name" fails the test's no-error assertion. The query is now typed only on 4.4 and later
  (`SKIP:` otherwise), and the `shift_verbose`, unknown-name and sentinel checks run on every
  bash. An audit of `startup_tests.rs` and `marker_tests.rs` found no other ungated use of a
  4.4+ feature (`BASH_ARGV0` is gated on 5.0, `PS0` and `${PS0@P}` on 4.4). *Fix:* 219.10 skips those assertions (`SKIP:`) when the
  bash's own `BASH_VERSINFO` is below 4.4; other tests stay active.
- **219.C19 — The `inherit_errexit` reset errors on bash older than 4.4 (PR #713, thread
  5039229827a).** *Fix:* 219.10 resets it only when the option exists (feature test).
- **219.C20 — An exported `BASHOPTS` is not honoured by the login launch (PR #713, thread
  5039229827b).** bash 5.3 runs `posix_initialize(1)` before `initialize_bashopts`, which only
  turns listed options on; after startup `$BASHOPTS` is the live state. Plain bash with
  `BASHOPTS=inherit_errexit` exported keeps it on (checked); the 219.6 reset turned it off, and
  bash's own `set +o posix` also clears an exported `shift_verbose`. This reverses the 219.6
  lead decision. *Fix:* 219.10: freminal passes the inherited `BASHOPTS` in a login-only
  sentinel; the script re-applies the options it names after the POSIX-mode resets and unsets
  the sentinel. *Verification:* a login test with `inherit_errexit:shift_verbose` exported, and
  unit tests for the sentinel.
- **219.C21 — Apple's bash 3.2 never reads `ENV` when started as `bash --posix` (product, since
  `ENV` injection; CI macOS failure on `a5b6b078`).** Apple's `bash-144` source
  (`bash-3.2/shell.c`, `run_startup_files`) wraps the interactive branch in
  `{ int posixly_correct = 0; ... }`, so an interactive `bash --posix` reads the normal bash files
  and reads `$ENV` only when invoked as `sh`. GNU bash 3.2.57 does read `$ENV` there. On `main`
  the launch was `bash --posix -i` with `ENV`: under `/bin/bash` that read `~/.bashrc` only, left
  the shell in POSIX mode and loaded no integration; `main`'s macOS job passed because no test
  ran that launch (the marker tests source the script directly). Under 219's login launch,
  Apple's bash reads `/etc/profile` and the first personal login file itself (as without
  integration), stays in POSIX mode and loads no integration. The `--rcfile` launch (an
  explicitly configured `/bin/bash`) works: the non-login tests pass on the runner. **Ruled
  R219.5 (b).** *Fix:* 219.11. Option (c) is `FUTURE_PLANS.md` B.70.
- **219.C22 — A flag-like name in an inherited `BASHOPTS` reaches `shopt` as a flag (PR #713,
  thread 5039899362).** With `BASHOPTS=-p:shift_verbose`, the script's option check ran
  `shopt -p -p` (prints the option list, so `-p` passed as known) and then `shopt -s -p`, which
  printed the enabled options at startup; bash's own `BASHOPTS` parser skips the unknown name.
  *Fix:* `shopt -p -- "$1"` and `shopt -s -- "$opt"`. `--` ends options in `internal_getopt`
  (`builtins/bashgetopt.c`, the same in GNU 3.2.57 and Apple's `bash-144`) and `shopt` parses
  with it, so it is safe on every bash; checked on bash 5.3 (`shopt -p -- -p` prints nothing,
  status 1). Validating names against an identifier pattern was not needed: with `--` bash
  itself decides what is a known option. *Verification:*
  `login_skips_a_flag_like_name_in_exported_bashopts` (`shift_verbose` on, no option list;
  fails on the old script in a scratch copy). The script is v7, unreleased: no marker bump.

---

## Task 220 — Line-Size Controls With Left/Right Margins (v0.13.4; activated 2026-12-22)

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

**Not in scope:** `FUTURE_PLANS.md` B.45 (command blocks and placements fuzzed through
splices). It was absorbed into Task 193 as 193.7 (R193.4, 2026-12-22).

**Verification.** A test per control under DECLRMM, each failing first; the existing
double-size tests that set the size before DECLRMM unchanged.

### Task 220 — activation findings (2026-12-22, against `13852bda`)

Sources read: the VT510 manual pages for DECLRMM, DECDWL, DECDHL, DECSWL, DECALN and DECCOLM
(vt100.net); xterm patch 415 (2026-12-22): `doublechr.c` (`repaint_line`, `xterm_DECDHL`,
`xterm_DECSWL`, `xterm_DECDWL`, `xterm_ResetDouble`), `charproc.c` (`CASE_DECALN`,
`set_left_right_margin_mode`, `set_column_mode`, `resetMargins`, `resetRendition`, the
`srm_DECLRMM` arms of `dpmodes`, `savemodes` and `restoremodes`); `ctlseqs.txt`, which says
nothing about line size under DECLRMM.

- **The stub's premise is half right.** `repaint_line` does nothing under DECLRMM, for all four
  controls. But the VT510 DECLRMM page is explicit about more: "When DECLRMM is set, ... All
  line attributes currently in page memory for the session are set to single width, single
  height. The terminal ignores any sequences to change the line attributes to double width or
  double height (DECDWL or DECDHL)." xterm does both: `set_left_right_margin_mode` (on every
  `CSI ? 69 h`) and `restoremodes` (XTRESTORE restoring it set) call `xterm_ResetDouble`. So a
  line made double before DECLRMM is set does **not** stay double. The stub said to keep it
  reachable unless xterm says otherwise; xterm and the manual both say otherwise.
- **Still reachable: the parked screen.** `xterm_ResetDouble` walks the current screen only, so
  a double line on the other screen (parked by `?47`, kept by freminal's parked-screen model)
  comes back under DECLRMM. The double-width-with-margins path ported from `dotext` (213.C6,
  194.5) and the margin guard of 194.12 stay live through it.
- **DECSWL under DECLRMM.** The manual names only DECDWL and DECDHL; `repaint_line` ignores
  DECSWL too. Observable only on a line that is double under DECLRMM (the parked screen).
- **xterm's reset skips the bottom row.** `xterm_ResetDouble` loops `row < screen->max_row`,
  and `max_row` is the last row's index, so the bottom row keeps its size. The manual says
  "all line attributes".
- **DECALN** calls `xterm_ResetDouble` (citing DEC STD 070 pp D-19 to D-20), `resetMargins`
  (top/bottom **and** left/right), clears origin mode and the wrap flag, and `resetRendition`
  (clears bold, blink, underline, inverse, faint, italic, strikeout, double underline, invisible
  and the direct-colour flags). The VT510 page: "DECALN sets the margins to the extremes of the
  page, and moves the cursor to the home position." freminal's `screen_alignment_test` resets
  top/bottom only, keeps line sizes (`Row::clear` leaves `line_width`), keeps DECOM and the SGR
  state (220.C1).
- **DECCOLM** (`set_column_mode`) calls `xterm_ResetDouble` and `resetMargins`. freminal's
  `Buffer::set_column_mode` resets top/bottom and DECOM but keeps line sizes and left/right
  margins (220.C2).
- **Where the rule goes.** `Buffer::set_cursor_line_width` and `Buffer::set_declrmm` are called
  by about 150 buffer-level tests and by the `multicell_ops` driver, many of which build a double
  line with margins set. Every such state is reachable from the byte stream through the parked
  screen, so the primitives stay as they are and the handler applies the controls' rules
  (R220.4). This keeps every existing buffer-level double-size test unchanged.
- **Tests, goldens and seeds that change meaning.** No vttest golden combines `?69` with a
  line-size control or DECALN. Terminal-level tests: `pending_wrap_xterm.rs`
  `text_right_of_the_margins_on_a_double_width_line_keeps_running_to_the_edge` makes the line
  double after `?69h` (now ignored; rewritten through the parked screen) and
  `with_margins_a_double_width_line_does_not_move_the_cursor` (its comment says the line still
  changes size). Seeds (`terminal_state`): `decdwl_bottom_row_with_margins` (all its `ESC # 3/4/6`
  come after `?69h`) and `pending_wrap_at_declrmm_right_margin` (`ESC # 8`, `ESC # 6`, `ESC # 5`
  while `?69` is set). No seed or regression of any other target is affected.
- **`multicell_ops` needs no oracle rule.** Its `LineWidth` op drives the raw primitive, and a
  double line under DECLRMM is reachable from the byte stream (above), so no state it builds is
  one the terminal cannot reach; its invariants hold for every line width. Its
  `LeftRightMarginMode(Enabled)` op does call the reset, as the handler does (R220.5), so the
  reset runs under the buffer oracle. Op decoding is unchanged, so `decoded_corpus.golden` is
  unchanged.
- **Performance.** The line-size arms gain one mode compare; `?69h`, DECALN and DECCOLM gain a
  walk over the screen rows. `Buffer::set_cursor_line_width` and the print path are unchanged.
  No benchmark covers mode sets; the 213 callgrind driver's `decdwl` mode covers the line-size
  path.

### Rulings (Task 220; orchestrator's delegation, spec rule: the DEC manual, then xterm's code)

- **R220.1 — the four line-size controls do nothing while DECLRMM is set.** DECDWL and DECDHL:
  the VT510 DECLRMM page. DECSWL: `repaint_line` (the manual is silent; xterm breaks the tie).
- **R220.2 — setting DECLRMM makes every row of the active screen single width, single
  height.** Every `CSI ? 69 h`, set or already set, and an XTRESTORE that restores it set. All
  screen rows, including the bottom one: the manual says "all", and xterm's `row < max_row`
  loop is a code slip against it (the manual wins; recorded). Scrollback rows keep their size
  (not page memory; xterm walks screen rows only). The parked screen keeps its rows (xterm resets
  the current screen only; the VT510 has no alternate screen). The cursor and its wrap state are
  untouched (`xterm_ResetDouble` touches neither `cur_col` nor `do_wrap`). Resetting DECLRMM
  changes no row.
  - **Sources.** The VT510 manual, `DECLRMM.html`: "When DECLRMM is set, DECSLRM can set the
    left and right margins. All line attributes currently in page memory for the session are
    set to single width, single height. The terminal ignores any sequences to change the line
    attributes to double width or double height (DECDWL or DECDHL)." xterm patch 415:
    `set_left_right_margin_mode` (`charproc.c`, comment "DEC 070, pp 5-29 to 5-30"), called
    from the `srm_DECLRMM` arm of `dpmodes` on every DECSET/DECRST of `?69`, calls
    `xterm_ResetDouble` (`doublechr.c`) when the mode ends up set; the `srm_DECLRMM` arm of
    `restoremodes` (`charproc.c`, XTRESTORE) does the same. `ctlseqs.txt` says nothing about
    line attributes under DECLRMM.
  - **Which rows.** Only the active screen's on-screen rows. `xterm_ResetDouble` walks
    `ROW2INX(screen, row)` for the screen rows of the current screen; it never touches
    scrollback or the other (alternate or primary) screen. `ROW2INX` is offset by `topline`,
    so with the view scrolled back xterm resets the rows in view, which can be scrollback rows;
    freminal resets the live window (`visible_window_start(0)`) whatever the view, the rows the
    manual's "page memory" names. freminal includes the bottom row.
  - **What it does to the ported double-width-with-margins path** (213.C6, 194.5: the halved
    right margin and the run to the halved last column from `dotext`). It stays reachable,
    so it is neither dead code nor dead tests. 194.12's margin condition in
    `set_cursor_line_width` is different: it is no longer reachable from the byte stream
    (220.C3). One way in is a double line on the parked screen (`?47`, `?1047` or `?1049`):
    `?47h`, `ESC # 6`, `?47l`, `?69h` (which resets only the primary screen), `?47h`. The other
    is a double row in the scrollback pulled back onto the screen by a resize that adds rows
    and keeps the width. xterm reaches the path the same ways.
    It also reaches it through its own bottom-row slip, which freminal does not copy. The
    code and its buffer-level tests stay. The one terminal-level test that built the state
    the old way is rewritten through the parked screen (220.1). No cleanup entry is needed.
- **R220.3 — DECALN makes every screen row single width, single height** (`CASE_DECALN`),
  the bottom row included (`xterm_ResetDouble`'s `row < max_row` slip is not copied, as in
  R220.2).
- **R220.4 — the raw buffer primitives keep their meaning.** `set_cursor_line_width` and
  `set_declrmm` are unchanged; a new `Buffer::reset_line_sizes` resets the active screen's rows;
  the handler gates the four controls and pairs `?69h` with the reset; DECALN and DECCOLM call
  the reset inside their buffer operations.
- **R220.5 — fuzzing.** `multicell_ops`: no oracle rule; the margin-mode op calls
  `reset_line_sizes` after enabling, as the handler does; decoding unchanged. `terminal_state`:
  the two seeds above are rewritten so each segment still does what its name says (the
  double-width segments reach the line through the parked screen), plus seeds for the reset by
  `?69h` and by DECALN.
- **R220.6 — DECALN's other resets follow xterm** (220.C1): left and right margins (the VT510
  page: "the margins to the extremes of the page"), origin mode, and the SGR rendition. For the
  rendition, every attribute `resetRendition` clears is cleared (bold, faint, italic, every
  underline style, blink, inverse, invisible, strikethrough) and the colours are kept. xterm
  also clears its direct-colour flags while keeping the colour value, which turns a 24-bit
  colour into an index into the palette. That is a side effect of how xterm stores colours, not
  a rule, so it is not copied (recorded).
- **R220.7 — DECCOLM resets line sizes and left/right margins** (220.C2; `set_column_mode`),
  the bottom row included (as R220.3), on every switch, same width or not (xterm's `dpmodes`
  calls `set_column_mode` unconditionally; the VT510 page's "If you change the DECCOLM
  setting" does not say an unchanged one does nothing).
- **R220.8 — DECCOLM turns DECLRMM off** (220.C7). The VT510 DECCOLM page is explicit: "DECCOLM
  resets vertical split screen mode (DECLRMM) to unavailable." xterm's `set_column_mode` leaves
  `LEFT_RIGHT` alone; its comment calls DEC STD 070's DECCOLM pseudo-code inconsistent with the
  DECLRMM description. The manual is explicit, so it wins; the difference from xterm's code is
  recorded here and in the `dec-mode-3` entry. Applied on every switch, as R220.7.
- **R220.9 — XTRESTORE of `?3` follows xterm's `restoremodes`, not a DECCOLM** (220.C5).
  XTRESTORE is xterm's, so xterm defines it: with `?40` set, clear the screen, home the cursor
  (`CursorSet` with the current flags), and only if the restored width differs from the current
  one, resize. The resize (`ScreenResize`) resets every margin and clears origin mode. No line-size
  reset, no DECLRMM change. freminal replayed the `?3` arm, which also reset DECOM and the margins
  at the same width, and after 220.3 line sizes; with R220.8 it would also turn DECLRMM off.
- **R220.10 — a same-width DECCOLM keeps origin mode** (220.C6). xterm's `set_column_mode` does not
  touch `ORIGIN`; only `ScreenResize`, on a width change, clears it. The VT510 page is silent.

### Subtasks (Task 220)

#### 220.1 — Line-size controls under DECLRMM, and the reset on setting it (R220.1, R220.2, R220.4, R220.5)

- **Scope:** `freminal-buffer/src/buffer/` (new `reset_line_sizes`, next to
  `set_cursor_line_width` in `cursor.rs`, with its unit tests); `freminal-terminal-emulator/src/terminal_handler/mod.rs`
  (the four line-size arms and the `Declrmm::Enabled` arm) and `saved_modes.rs` if XTRESTORE does
  not go through that arm; `freminal-terminal-emulator/tests/pending_wrap_xterm.rs` (the two
  tests above) and a new test file for the controls under DECLRMM; `fuzz/src/multicell_ops/driver.rs`;
  `fuzz/seeds/terminal_state/` (the two seeds, two new ones); the `esc-decdwl`,
  `esc-decdhl-top`, `esc-decdhl-bottom`, `esc-decswl` (194.C7) and `dec-mode-69` entries and the
  generated coverage files; one changelog fragment.
- **Tests, each failing first:** `ESC # 3`, `ESC # 4`, `ESC # 6` under DECLRMM leave a single
  line single (one test each); `ESC # 5` under DECLRMM leaves a double line (reached through the
  parked screen) double; `?69h` resets every screen row including the bottom one, leaves a
  scrollback row and a parked-screen row double, leaves the cursor and a pending wrap alone;
  `?69h` while already set resets again; XTRESTORE restoring `?69` set resets; `?69l` changes
  nothing. Guards: the controls without DECLRMM behave as before.
- **Done when:** the per-control tests fail on the base and pass; every existing buffer-level
  double-size test is unchanged; `cargo xtask test`, clippy, `vt check`, `changelog check`,
  `fuzz-replay` green.
- **Done (2026-12-22).** `Buffer::reset_line_sizes` (active screen's live window, bottom row
  included; changed rows marked dirty as `set_cursor_line_width` does); the handler's
  `set_line_size` gate and the reset on every `?69h` (XTRESTORE replays that arm through
  `replay_mode`, so `saved_modes.rs` is unchanged); `set_cursor_line_width`'s doc states the
  terminal never calls it under margins (220.C3). 15 terminal-level tests in
  `tests/line_size_left_right_margins.rs` and 3 buffer unit tests. Fail-first tests, checked by
  temporarily reverting the gate, the reset call, the bottom row and the scrollback bound: one
  per control (`ESC # 3`, `4`, `5`, `6`), each reset case, and the scrollback bound. Guards: the
  cursor, the parked screen, `?69l`, and no DECLRMM. The two `pending_wrap_xterm.rs` tests were
  updated as planned, with expected values unchanged. Every other existing test is unchanged
  (18422 pass). Seeds: `decdwl_bottom_row_with_margins` and the `ESC # 6`/`ESC # 5` part of
  `pending_wrap_at_declrmm_right_margin` reach the double row through the parked screen; new
  `declrmm_set_resets_double_lines` and `declrmm_ignores_line_size_controls`. `multicell_ops`
  resets on enable, with decoding unchanged. Fuzz runs: `terminal_state` 60 s, 10,504 runs at
  about 172 exec/s, cov 27425; `multicell_ops` 60 s, 22,896 runs at about 375 exec/s, cov 13986;
  no findings; `fuzz-replay` and `cargo test` in `fuzz/` (250) green. Entries: `esc-decdwl`,
  `esc-decdhl-*`, `esc-decswl` (194.C7, done), `dec-mode-69`. New fragment
  `line-size-left-right-margins.toml`; a sentence in the unreleased `pending-wrap-xterm.toml`
  corrected.

#### 220.2 — DECALN resets line sizes, margins, origin mode and rendition (R220.3, R220.6, 220.C1)

- **Scope:** `Buffer::screen_alignment_test` (`freminal-buffer/src/buffer/lines.rs`) and, if the
  SGR state lives in the handler, the `ScreenAlignmentTest` arm; tests; the `esc-decaln` entry;
  the changelog fragment.
- **Tests, each failing first:** after DECALN every screen row is single width; with DECLRMM and
  DECSLRM margins set, DECALN leaves the margins at the screen edges (text then wraps at the
  right edge); DECALN clears DECOM (CUP 1;1 goes to the screen's top left); text after DECALN
  carries none of the attributes set before it and keeps the colours.
- **Done when:** as 220.1; vttest goldens unchanged or each change explained.
- **Done (2026-12-22).** `screen_alignment_test` calls `reset_line_sizes`, resets the
  left/right margins (DECLRMM itself kept) and clears DECOM without homing (DECOM lives only in
  the buffer; DECRQM `?6` reports reset). The handler's `reset_rendition_attributes` clears
  weight, italic, faint, every underline style, strikethrough, blink and reverse video, and
  keeps the colours (24-bit included), the underline colour and the OSC 8 link. Conceal is not
  stored (SGR 8 is a stub), and the format holds no DECSCA or text-sizing state. Tests: 9
  terminal-level (`tests/decaln_resets.rs`) and 3 buffer tests. Each behaviour has a test that
  fails when its part is reverted (line sizes, margins, origin mode, rendition); 4 guards. No
  vttest golden changed. Seeds: `pending_wrap_at_declrmm_right_margin` sends `CSI 3;8 s` after
  its `ESC # 8` (DECLRMM is already off there, so that is SCOSC; corrected in 220.5); new `decaln_resets_margins_origin_and_line_sizes`. `esc-decaln` entry; new
  fragment `decaln-resets.toml`. 220.C1 fixed.

#### 220.3 — DECCOLM resets line sizes and left/right margins (R220.7, 220.C2)

- **Scope:** `Buffer::set_column_mode` (`freminal-buffer/src/buffer/resize_and_alt.rs`); tests;
  the `dec-mode-3` entry; the changelog fragment.
- **Tests, each failing first:** `?40h`, a double line, `?3h`: every row single; with DECLRMM
  margins set, `?3h` leaves them at the screen edges.
- **Done (2026-12-23).** `set_column_mode` calls `reset_scroll_region_left_right` and
  `reset_line_sizes` after the resize and erase, so both apply at the new width; DECLRMM kept.
  A switch that changes the width already lost the line sizes, because the reflow rebuilds the
  rows (220.C4), so the line-size reset matters only when the width stays the same (`?3h` at 132
  columns, `?3l` back to the current width, the DECCOLM restore of a full reset). Tests: 7
  terminal-level (`tests/deccolm_resets.rs`) and 2 buffer tests. Fail-first tests checked by
  revert: the same-width line-size cases and the margin cases. Guards: `?40l`, DECLRMM kept, and
  the width-changing cases. New seed `deccolm_resets_line_sizes_and_margins`; `dec-mode-3` entry;
  new fragment `deccolm-resets.toml`. 220.C2 fixed.

#### 220.5 — Review fixes (R220.8–R220.10, 220.C5–220.C7)

- **Scope:** `Buffer::set_column_mode`; the XTRESTORE path for `?3` (`state/internal.rs`
  `restore_modes`, `terminal_handler/saved_modes.rs`, a handler method for the restore); tests;
  the seeds `pending_wrap_at_declrmm_right_margin`, `decaln_resets_margins_origin_and_line_sizes`,
  `declrmm_set_resets_double_lines`; the `dec-mode-3`, `dec-mode-69`, `esc-decswl`, `esc-decaln`,
  `esc-decdwl`, `esc-decdhl-*` entries; the three new changelog fragments.
- **Code:** DECCOLM turns DECLRMM off (R220.8) and keeps DECOM on a same-width switch (R220.10).
  XTRESTORE of `?3` does what `restoremodes` does (R220.9).
- **Tests, each failing first:** `?69h`, DECSLRM, `?40h`, `?3h`: DECLRMM reset (DECRQM `?69`),
  a bare `CSI s` saves the cursor; a same-width `?3h` with DECOM set keeps DECOM; XTRESTORE of
  `?3` at the same width keeps a double line, the left/right margins, DECLRMM and DECOM, clears
  the screen and homes; XTRESTORE of `?3` to another width resizes and resets the margins and
  DECOM. Guards: a pending wrap on a double row, `?69h`, then a print wraps to the next row (as
  xterm's `do_wrap`); a reset of several rows bumps exactly those rows' epochs (flatten level);
  the DECALN colour assertions use exact values.
- **Seeds:** `pending_wrap_at_declrmm_right_margin` re-enables `?69` before each `CSI 3;8 s`
  after the `CSI ! p`, `ESC # 8` and `ESC c` segments; `decaln_resets_margins_origin_and_line_sizes`
  parks its double row before `?69h`; `declrmm_set_resets_double_lines` sends `?69s` while set.
- **Docs:** the parked-screen wording names `?47`/`?1047`/`?1049` and the scrollback route; stale
  line numbers in the touched entries go; `dec-mode-69`'s "(Task 20)" goes; the line-size fragment
  says DEC terminals ignore the double-size controls and xterm also DECSWL; `dec-mode-3` and its
  fragment state R220.8 and R220.10, with the xterm difference in `internal_notes`.
- **Done (2026-12-23).** `set_column_mode` turns DECLRMM off and clears DECOM only on a width
  change. New `Buffer::restore_column_mode` and `TerminalHandler::restore_column_mode`, which
  `restore_modes` calls for the `?3` key instead of replaying the arm. With `?40` set it clears
  and homes (origin-relative). On a width change it resizes, resets every margin and DECOM, refits
  the multi-cursor, records the reflow and resizes the PTY. `pre_deccolm_width` is updated as the
  DECCOLM arms update it. Tests failing first: DECLRMM off after a switch (DECRQM, and
  `CSI 3;6 s` no longer sets margins); a same-width switch keeps DECOM; XTRESTORE of `?3` at the
  same width and at another width. The planned "bare `CSI s` saves the cursor" test could not
  fail: freminal always parses a bare `CSI s` as save cursor (220.C8). Guards: the pending wrap
  through `?69h` wraps on the next print; a reset over several rows bumps exactly those rows'
  epochs; exact DECALN colours. Seeds as listed, plus new
  `xtrestore_column_mode_keeps_margins_and_line_sizes`. 220.C5, C6 and C7 fixed.

#### 220.6 — `CSI s` follows DECLRMM, not its parameter count (220.C8)

- **Scope:** `freminal-terminal-emulator/src/ansi_components/csi_dispatch.rs` (the `s` arm), the
  `TerminalOutput` variant(s) it emits, the handler arm(s); tests; the `csi-scosc` and
  `csi-decslrm` entries (or whatever the `CSI s` entries are called) and `dec-mode-69`; a
  changelog fragment.
- **Rule:** xterm `CASE_ANSI_SC` (`charproc.c`) and `ctlseqs.txt` ("CSI s — Save cursor,
  available only when DECLRMM is disabled (SCOSC)"; "CSI Pl ; Pr s — Set left and right margins
  (DECSLRM) ... available only when DECLRMM is enabled"). With DECLRMM set, `CSI s` with any
  parameters, including none, is DECSLRM: left defaults to 1; right defaults to the screen width
  when missing, 0 or past the width; only if right > left are the margins set and the cursor
  homed (`CursorSet(0, 0, flags)`), otherwise nothing happens. With DECLRMM reset, only a bare
  `CSI s` saves the cursor (`only_default()`); with parameters it does nothing, which is what
  freminal already does. `ESC 7` (DECSC) is unaffected. (Corrected 2026-12-23: the first
  wording said "a save cursor whatever its parameters", a misreading of `CASE_ANSI_SC`'s else
  branch, which the implementer caught.)
- **Tests, each failing first:** a bare `CSI s` with DECLRMM set resets the margins to full
  width and homes the cursor, and saves nothing; an invalid DECSLRM (right <= left after
  defaulting) under DECLRMM changes nothing and does not home, if freminal homes today. Guard:
  `CSI 3;6 s` with DECLRMM reset saves nothing.
- **Done (2026-12-23).** A bare `CSI s` emits the new `TerminalOutput::SaveCursorOrSetLeftAndRightMargins`.
  The handler runs DECSLRM with both parameters defaulted under DECLRMM, and SCOSC otherwise.
  `Buffer::set_left_right_margins` follows `CASE_ANSI_SC`: left 0 is 1; right 0 or past the width is
  the width; margins are set and the cursor homed only if right > left. Before, an invalid pair
  reset the margins and homed, and a right past the width counted as invalid. Tests: 6 in
  `tests/csi_s_left_right_margin_mode.rs`, 2 new buffer tests, plus existing tests updated to the
  xterm rule: the parser test for bare `s`, the `csi_dispatch_matrix` route, and three buffer
  margin tests, all renamed for the new behaviour. Fail-first: the bare form under DECLRMM, and
  invalid margins changing nothing. Guards: parameters with DECLRMM reset, and parameters under
  DECLRMM. Entries `csi-decslrm` and `csi-scosc`; seed `csi_s_with_and_without_declrmm`; fragment
  `csi-s-follows-left-right-margin-mode.toml`. 220.C8 fixed.

#### 220.4 — Reviews and gates

A spec-conformance review and an adversarial review of the branch; every finding fixed or
recorded as 220.Cn; the full gate list.

- **Done (2026-12-23).** After 220.3: the spec review (R1–R9) and the adversarial review (R1–R7).
  Each finding was fixed in 220.5 or recorded: R1 became R220.8/220.C7, R3/R6 became
  R220.9/220.C5, R4 became R220.10/220.C6, and the CSI s finding became 220.C8/220.6. The
  final whole-branch review after 220.6 (R1–R11) was fixed in the last commit: wording in
  `csi-decslrm`, `restore_left_right_margins`, `decslrm.rs`, `set_column_mode`, `dec-mode-3` and
  `dec-mode-69`; `Buffer::restore_column_mode` returns `ColumnRestore` instead of a bool; a seed
  re-enables `?69`; new tests for `pre_deccolm_width` on a restored 132, the cursor after a
  width-changing restore, and `Display` of the new output; 220.C4 scheduled to B.67. Gates on the
  final tree: `cargo xtask test` (18464), clippy `-D warnings`, fmt, machete, `check-docs`,
  `check-windows`, `check-macos`, `lint-markdown`, `changelog check`, `vt check`, `site-data`,
  `fuzz-replay` (`.#fuzz`), all green.

### Cleanup entries (Task 220)

Carried in: 194.C7 (220.1).

- **220.C1 — DECALN keeps the left/right margins, origin mode, line sizes and SGR state.**
  - **Surface:** activation, checking DECALN against xterm (`CASE_DECALN`) and the VT510 page.
  - **Impact:** after `ESC # 8` with DECLRMM margins set, text still wraps at the old right
    margin and CUP is still relative to the old origin; a double line stays double; text keeps
    the attributes set before.
  - **Scope of fix:** `screen_alignment_test` and its caller.
  - **Approach:** R220.3 and R220.6.
  - **Verification:** the 220.2 tests.
  - **Status:** fixed in 220.2.
- **220.C2 — DECCOLM keeps line sizes and left/right margins.**
  - **Surface:** activation, checking `set_column_mode` in xterm.
  - **Impact:** after a column switch the cleared screen can keep double rows (new text is drawn
    double) and DECSLRM margins.
  - **Scope of fix:** `Buffer::set_column_mode`.
  - **Approach:** R220.7.
  - **Verification:** the 220.3 tests.
  - **Status:** fixed in 220.3.
- **220.C3 — `set_cursor_line_width`'s DECLRMM condition is unreachable from the byte stream.**
  - **Surface:** the orchestrator's question on R220.2, 2026-12-22. 194.12 made the cursor
    clamp apply only when DECLRMM is off (`repaint_line`). After R220.1 the handler never calls
    `set_cursor_line_width` with DECLRMM set, so the terminal cannot take the "margins set"
    branch. Only the raw buffer API can: the `multicell_ops` `LineWidth` op, and the
    buffer-level guard test.
  - **Impact:** none on behaviour. The branch is reachable only by direct callers.
  - **Scope of fix:** the condition and its guard test in `freminal-buffer`, or none.
  - **Approach:** keep it. The primitive stays a faithful `repaint_line`, which skips the
    clamp under margins. Removing the condition would make `multicell_ops` move the cursor
    where xterm's primitive does not, and would change an existing double-size test, which
    this task keeps unchanged. The doc comment on `set_cursor_line_width` says the terminal
    does not call it under margins (220.1).
  - **Verification:** the existing guard test; the 220.1 handler tests.
  - **Status:** ruled no change (2026-12-22). The doc-comment line is part of 220.1's review.
- **220.C4 — a resize that changes the width makes every line single size.**
  - **Surface:** 220.3: the DECCOLM tests that change the width passed without the new reset.
    The reflow in `Buffer::set_size` rebuilds rows and never carries `line_width` (no reference
    to it in the reflow path). This predates the task.
  - **Impact:** after a window resize that changes the column count, every double-width or
    double-height line, on screen and in the scrollback, is drawn single size. xterm does not
    reflow, so its line attributes survive a resize.
  - **Scope of fix:** the reflow in `freminal-buffer` (`resize_and_alt.rs` and the row rebuild
    it uses), and possibly `ReflowRemap`.
  - **Approach:** decide how a double-size line reflows. Either keep it unwrapped as its own
    logical line at half the width, or keep the attribute on the first rebuilt row. kitty has no
    double-size lines to break the tie, and xterm does not reflow, so this is a design decision,
    not a port.
  - **Verification:** a narrowing and a widening resize keep a double line double, on screen
    and in scrollback.
  - **Status:** scheduled to `FUTURE_PLANS.md` B.67 (number from the orchestrator,
    2026-12-23). Not this task: the reflow rule is an open design decision.
- **220.C5 — XTRESTORE of `?3` replays a DECCOLM.**
  - **Surface:** both 220.4 reviews. `restore_modes` replays the `?3` arm, so a restore runs
    `set_column_mode`: margins, DECOM, line sizes and (R220.8) DECLRMM are reset even at the same
    width. xterm's `restoremodes` `srm_DECCOLM` clears, homes and resizes only on a width change.
    Predates the task; 220.3 widened it.
  - **Impact:** an application that saves and restores `?3` loses its margins, origin mode,
    double lines and left/right margin mode.
  - **Scope of fix:** the restore path for `?3`.
  - **Approach:** R220.9.
  - **Verification:** the 220.5 tests.
  - **Status:** fixed in 220.5.
- **220.C6 — a same-width DECCOLM clears origin mode.**
  - **Surface:** 220.4 spec review (R4). Predates the task.
  - **Impact:** `?3h` at 132 columns with DECOM set turns DECOM off; xterm keeps it.
  - **Scope of fix:** `Buffer::set_column_mode`.
  - **Approach:** R220.10.
  - **Verification:** the 220.5 test.
  - **Status:** fixed in 220.5.
- **220.C7 — DECCOLM keeps DECLRMM set.**
  - **Surface:** 220.4 spec review (R1): the VT510 DECCOLM page sentence the activation missed.
  - **Impact:** after a column switch, `CSI s` is still DECSLRM and margins can be set.
  - **Scope of fix:** `Buffer::set_column_mode`.
  - **Approach:** R220.8.
  - **Verification:** the 220.5 test.
  - **Status:** fixed in 220.5.
- **220.C8 — `CSI s` is decided by its parameter count, not by DECLRMM.**
  - **Surface:** 220.5: the planned bare `CSI s` test passed with the fix reverted.
    `csi_dispatch.rs` always emits a save cursor for a bare `CSI s` and DECSLRM for one with
    parameters, and the handler drops DECSLRM while DECLRMM is reset. xterm's `CASE_ANSI_SC`
    decides the bare form by the mode. The `dec-mode-69` entry already claims xterm's behaviour. Predates the
    task.
  - **Impact:** with DECLRMM set, a bare `CSI s` saves the cursor instead of resetting the
    margins. (With it reset, `CSI Pl;Pr s` is ignored, as in xterm.)
  - **Scope of fix:** the `s` arm of the CSI dispatch and its handler; reference entries.
  - **Approach:** 220.6.
  - **Verification:** the 220.6 tests.
  - **Status:** fixed in 220.6.
- **220.C9 — `reset_line_sizes` returns `()`** (PR #717 review, CodeRabbit thread 5042044110).
  - **Surface:** `freminal-buffer/src/buffer/cursor.rs` `Buffer::reset_line_sizes`. The finding cites
    the crate rule "all mutations return a structured description of what changed".
  - **Finding on the code:** the crate's line-size and screen-wide mutations, which are
    `reset_line_sizes`'s siblings, all return `()` and report what changed through each row's
    `dirty` flag. That flag feeds the per-row content epoch, which the snapshot and damage path
    read. The siblings: `set_cursor_line_width` (`cursor.rs`, DECDWL/DECDHL/DECSWL),
    `screen_alignment_test` (`lines.rs`, DECALN), `erase_display`, `erase_line`,
    `erase_chars`, `set_declrmm`, `set_left_right_margins` (`erase.rs`) and `set_column_mode`
    (`resize_and_alt.rs`). Only specialised operations whose caller needs the result return an
    outcome (`restore_rows_at_top`, `reclaim_clusters`, `compress_scrollback_block`,
    `restore_column_mode`). No caller of `reset_line_sizes` would use a return value: the handler's
    `?69h` arm, DECALN and DECCOLM all repaint through the epochs.
    `resetting_line_sizes_bumps_exactly_the_rows_that_changed` (`flatten.rs`) already covers both
    outcomes, changed rows and unchanged rows, at the level that consumes them.
  - **Status:** declined. `reset_line_sizes` follows the convention its siblings use. Changing the
    crate-wide convention would be its own task and belongs to the orchestrator.
- **220.C10 — a `?3` restore that changes the width clears the screen before it reflows**
  (PR #717 review, CodeRabbit thread 5042044114).
  - **Surface:** `Buffer::restore_column_mode` (220.5) ran `erase_display`, then `set_size`. When
    the top visible row continued a scrollback line, the cleared row kept its join, and the reflow
    put it back into that line, so the tail of the history line showed on the screen.
  - **Reproduced on the unchanged code:**
    - widening: a 60-letter line at 10 columns, restored to 80, left row 0 showing 20 letters;
    - narrowing: a 500-letter line at 100 columns, restored to 80, left row 0 full.
  - **Impact:** after XTRESTORE of `?3` at another width, the screen showed old text instead of
    being blank.
  - **Scope of fix:** the width-change path of `restore_column_mode`. The same-width path is
    unchanged. Plain `?3h`/`?3l` (`set_column_mode`) already resized before it cleared; a guard
    test confirms it.
  - **Approach:** home with the old margins and origin mode and record that position. Then
    resize, clear, reset the margins and DECOM, and put the cursor at the recorded home, clamped
    to the new width. xterm clears first, but xterm does not reflow, and its resize does not move
    the cursor. The handler records the `ReflowRemap` after the buffer call, as before.
  - **Verification:** three tests in `tests/deccolm_resets.rs`: a wider and a narrower restore,
    each failing on the old order, and the `?3h` guard. The existing cursor assertion (2,0) still
    holds.
  - **Status:** fixed (commit below).

---

## Task 221 — Triple-Click Selects the Logical Line (v0.13.4; activated 2026-12-22)

**Goal.** A triple-click selects the whole logical line: every row joined to the clicked one
by a soft wrap, above and below, including rows in scrollback and below the viewport, as
xterm and kitty do. Added on 2026-12-22 by the orchestrator (ruling R203.3). Depends on Task
203. Lane D, after 203.

**Background.** Task 203 fixed triple-click reaching line selection, and kept freminal's
visual-row line: `line_boundaries` (`freminal/src/gui/view_state.rs`) selects column 0 to the
last stored cell of the one row clicked, and the triple-click drag snaps per row. The GUI
cannot do better today because `TerminalSnapshot` carries no per-row soft-wrap state. xterm
(`button.c`, `Select_LINE`: `LineTstWrapped`, `isPrevWrapped`, `trimLastLine`) and kitty
(`screen.c`: `continue_line_upwards` / `continue_line_downwards` and their scrollback
variants) both extend over soft-wrapped rows.

**Scope.**

- Publish a per-row soft-wrap state in `TerminalSnapshot`, as a named domain enum (not a
  `bool`), per `freminal-architecture` and `freminal-state-representation`; it crosses the
  snapshot boundary. Rows outside the flattened window (scrollback above, rows below a
  scrolled-back viewport) need a way to be reached; decide at activation whether the
  snapshot carries enough rows or the selection end is resolved on the PTY side.
- Extend the triple-click press and the triple-click drag to the logical line's first and
  last rows.
- Decide the blank-trim rule (R203.4): xterm starts at column 0 and trims trailing blanks;
  kitty trims leading and trailing blanks; freminal today runs from column 0 to the last
  stored cell.
- Reverse Task 203's `a_triple_click_on_a_wrapped_row_selects_only_that_row`.

**Decide at activation.** The enum's name and where it lives; how off-window rows are
reached; the blank-trim rule; the `build_snapshot` benchmark impact (`freminal-bench-table`).

### Task 221 — activation findings (2026-12-22, against `42a40761`)

- **The buffer already records the soft wrap, for every row.** `Row::join`
  (`freminal-buffer/src/row.rs`, `RowJoin::ContinueLogicalLine` / `NewLogicalLine`) is the
  authoritative flag: reflow groups rows on it alone (`resize_and_alt.rs`), and
  `extract_text`, URL grouping and the wrap walk read it. `Row::origin` is copied alongside and
  is not consulted. A compacted or LZ4-compressed scrollback row keeps `join` on its
  placeholder `Row`, so reading it is O(1) with no decompression (`row.rs`, the
  `evicted_to_block` doc; `flatten.rs`).
- **Copying already treats a soft wrap as one line.** `Buffer::extract_text`
  (`flatten.rs`) emits no `\n` between rows joined by `ContinueLogicalLine`, pads a wrapping
  row to its wrap column, and trims trailing blanks only at a hard line end or the range end.
  So once the selection's endpoints span the logical line, the copied text is already right;
  the work is the extent, not the extraction.
- **The GUI cannot see the wrap.** `TerminalSnapshot` publishes no per-row join; it has
  `row_offsets`, `row_epochs` and `visible_line_widths` per window row. A per-row vector
  built like `visible_line_widths_extended` (`scroll.rs`) is the natural model.
- **Rows outside the flattened window are reachable only through the emulator.** The window
  is `visible_window_bounds` (including `window_extra_rows`); rows above it and rows below a
  scrolled-back viewport are not flattened. The selection stores `LogicalCell`s (stable
  `RowNumber`s) and extraction resolves them on the PTY side, so an endpoint off the window is
  already legal; only its position has to be published.
- **A join-only change does not bump a row's epoch** (`row_renders_identically` ignores
  `join`), so a published join vector cannot ride the clean-path `Arc` reuse keyed on epochs;
  it is rebuilt per snapshot, as `visible_line_widths` is.
- **Reflow.** A logical line's first cell and last cell map to the same line's first and last
  cell under `ReflowRemap::follow_cell`, so the existing `follow_reflow` translation of
  `SelectionState` (endpoints and `unit`) keeps a line selection whole. Tests pin it.
- **Reference behaviour (from the sources, fetched 2026-12-22).**
  - xterm (`button.c`, `ComputeSelect` `case Select_LINE`, `trimLastLine`; defaults in
    `charproc.c`): the end walks down while `LineTstWrapped`; with `cutToBeginningOfLine`
    (default `True`) the start is column 0 and walks up while `isPrevWrapped`;
    `trimLastLine` with `cutNewline` (default `True`) puts the end at column 0 of the next
    row, so the copy carries the line's newline; without it the end is `LastTextCol + 1`
    (after the last drawn cell). `isPrevWrapped` requires `row > 0`, so xterm's upward walk
    stops at the top screen row and does not enter scrollback; R203.3 already ruled that
    freminal follows kitty here.
  - kitty (`screen.c`, `screen_selection_range_for_line_`, `continue_line_upwards`,
    `continue_line_downwards`, `continue_line_upwards_scrollback`,
    `continue_line_downwards_offscreen`, the `EXTEND_LINE` arm of `screen_update_selection`):
    the start is the first non-blank cell of the line's first row and the end the last
    non-blank cell of its last row (a blank is an empty cell or a space); the line extends
    over continued rows, into scrollback above and below the viewport, on the main screen
    only. A blank row gives `0..0`. While extending, a pointer left of the top row's first
    text re-includes that row's leading whitespace.
  - **They disagree on leading blanks** (xterm keeps them, kitty drops them) **and on the
    newline** (xterm's default copies it, kitty's does not). They agree on the wrapped
    extent within the screen. This is R221.3, for the maintainer.
- **Word selection across a wrap is the same gap.** Both references extend a double-click word
  over a soft wrap (xterm `Select_WORD` with `isPrevWrapped` / `LineTstWrapped`; kitty
  `continue_word_upwards_scrollback` and its siblings). freminal's `word_boundaries` stops at
  the row edge. Outside the stub's scope; R221.4.
- **Performance.** `build_snapshot` gains a per-window-row join vector (O(window rows), like
  `visible_line_widths`) and, only when the window's top or bottom row belongs to a line that
  crosses the window edge, a walk over `join` flags to that line's end (O(rows of that line),
  no decompression), plus one row's cells for the trimmed column. Gate:
  `freminal-terminal-emulator/benches/buffer_benches.rs` `build_snapshot_80x24_dirty`,
  `build_snapshot_80x24_clean`, `build_snapshot_80x24_partial_dirty`,
  `bench_build_snapshot_with_scrollback`, and a new worst-case ID (a window inside one long
  wrapped line at full scrollback) added in 221.2. The maintainer runs callgrind against
  `main`.
- **Fuzzing.** Mouse clicks are the user's input; the snapshot additions are derived from
  buffer state the fuzz targets already drive. No target change; the `terminal_state` target
  builds snapshots, so a panic in the new walk would surface there.

### Rulings (Task 221)

- **R221.1 (task lead, at activation): the snapshot publishes the wrap, reusing `RowJoin`.**
  `TerminalSnapshot::row_joins: Arc<[RowJoin]>`, one entry per window row parallel to
  `row_offsets` (including `window_extra_rows`), each the row's own `join`. `RowJoin` is
  already a named two-state domain enum in `freminal-buffer` and the snapshot already carries
  `freminal_buffer::row::LineWidth`, so no new type or crate edge is needed.
- **R221.2 (task lead, at activation; refined 2026-12-22 for R221.3 and R221.4; the
  per-snapshot `WrapEdges` below is superseded by R221.6, which keeps "the PTY thread
  resolves, never the GUI"): off-window rows are resolved on the PTY thread at snapshot
  time, never by the GUI.** The snapshot
  carries one `WrapEdges` value (`Copy`, in `freminal-terminal-emulator/src/snapshot.rs`) with
  four fields, each `None` on the alternate screen (no scrollback there, as kitty) and
  whenever the window's edge row is not joined to the row beyond it:
  - `line_start_above: Option<RowNumber>` — the first row of the logical line that the
    window's top row continues (walking `join` upward; the oldest retained row if the line's
    head was evicted). The column is 0 by R221.3.
  - `line_end_below: Option<LineEdge>` — the last non-blank cell of the rows below the window
    that continue the window's bottom row's line; `None` when they are all blank (the end
    then lies inside the window).
  - `word_start_above: Option<LineEdge>` — the first cell of the run of word characters that
    ends at the last flattened cell of the row directly above the window and continues
    upward over wraps; `None` unless that cell is a word character.
  - `word_end_below: Option<LineEdge>` — the last cell of the run of word characters that
    starts at the first cell of the row directly below the window and continues downward
    over wraps; `None` unless that cell is a word character.

  `LineEdge { row: RowNumber, col: usize }` is the cell's first column for a start and its
  last column (a wide glyph's right half) for an end. Rejected: a request/reply round trip (a
  click would wait a frame and the highlight would lag), and a symbolic "to line start"
  endpoint resolved at extraction (it would change `ExtractSelection`, PRIMARY and the
  highlight renderer, and the GUI still could not draw the off-window rows when scrolled to).
- **R221.3 (orchestrator, 2026-12-22): (a).** The selection starts at column 0 of the
  logical line's first row (xterm: `button.c` `ComputeSelect` `Select_LINE` with
  `cutToBeginningOfLine`, default `True` in `charproc.c`), so indentation is kept and a
  copied indented line pastes correctly. It ends at the last non-blank cell of the line
  (kitty: `screen.c` `screen_selection_range_for_line_`, blank = empty cell or space), and
  the copy carries no trailing newline (kitty; freminal's current copy), so a paste into a
  shell does not run the line. The walk follows kitty into scrollback in both directions
  (`continue_line_upwards_scrollback`, `continue_line_downwards_offscreen`); xterm stops at
  the top screen row only because of its own storage (`isPrevWrapped` requires `row > 0`).
  Edge cases, each tested:
  - **An all-blank logical line.** The orchestrator asked for the full width "as today",
    but today a triple-click on an empty row selects `(0, 0)` (`line_boundaries`) and the
    release collapses that to no selection (`finalize_selection_drag`: anchor equal to end);
    a row holding written spaces selects column 0 to the last stored space. Following
    today's empty-row behaviour, as ruled: a logical line with no non-blank cell selects
    column 0 to column 0 of its first row, which collapses on release. The written-spaces
    row changes from "selects the spaces" to the same collapse, which is what "last
    non-blank cell" means; reported to the orchestrator.
  - **A trailing wide glyph** ends the selection at its right half, and a wide glyph that
    did not fit and wrapped leaves no stored cell behind (`wrapped_row_padding`), so the
    line continues past that column (Task 203's whole-unit rule).
- **R221.4 (orchestrator, 2026-12-22): yes, in this task (221.4).** A double-clicked word
  continues over a soft wrap in both directions and into scrollback, with the 221.2 data;
  the 203.C4 drag rule keeps the clicked word whole; a reflow test covers a word spanning
  the wrap. A word continues over a wrap when the two rows are joined, the upper row's last
  flattened cell and the lower row's first cell are both word characters (xterm
  `Select_WORD` with `LineTstWrapped` / `isPrevWrapped`; kitty
  `continue_word_upwards_scrollback` and its siblings).
- **R221.5 (task lead, 2026-12-22): one word-character predicate, in `freminal-common`.**
  The PTY thread must compute `word_start_above` / `word_end_below` with the same predicate
  the GUI uses (`is_word_char` in `freminal/src/gui/view_state.rs`, a pure function of
  `TChar`). It moves to `freminal-common` next to `TChar` and the GUI calls it there, so the
  two sides cannot drift. No new dependency edge.

- **R221.6 (task lead on the orchestrator's brief, 2026-12-22): off-window units are resolved
  on demand; this supersedes `WrapEdges` in R221.2.** Measured on the worst-case fixture (one
  10,024-row soft-wrapped line, compressed, view at offset 5000; release build, single
  timings): `row_joins` 15 ns; the join-only line walks 1.85 µs up and 1.91 µs down; the
  cell-reading part of `line_end_below` about 0 when the line's last row has text but 5.5 ms
  when it ends in ~5,000 blank continuation rows; the word walks 5.78 ms up and 5.81 ms down.
  So every snapshot paid up to ~11.6 ms for something used only by a double or triple click
  whose unit reaches the window edge. A cross-snapshot cache would make it cheap but adds a
  buffer invariant: the 221.2 audit (static read of every row writer plus a 500k-token
  differential fuzz) found scrollback rows change only through reflow, ED 3, RIS, eviction and
  compression, **and resize** (a height grow pulls scrollback rows onto the editable screen and
  a shrink pushes them back), so the cache would need a counter bumped on every resize and on
  every future scrollback-touching operation (unscroll, Task 142, is one) — the bug class
  `freminal-row-addressing` exists for. On demand needs no buffer invariant, only request
  identity. Design:
  - Every snapshot carries `row_joins` (R221.1) and `join_below_window: RowJoin` (the join of
    the row after the window, `NewLogicalLine` when there is none or on the alternate screen):
    O(window rows) + O(1), no walks.
  - When a double or triple click's unit, computed inside the window from `row_joins` and
    `visible_chars`, reaches the window's top row with `row_joins[0]` a continuation, or its
    bottom row's last cell (word) or the bottom row (line) with `join_below_window` a
    continuation, the GUI highlights the visible part at once and sends
    `InputEvent::ResolveSelectionUnit { request, kind, cell, reflow }` with the clicked cell.
  - The PTY thread resolves the whole unit with the buffer walks (R221.3 for lines, R221.4 for
    words, the `freminal-common` predicate from R221.5), translating the cell through any
    reflow since `reflow` as `ExtractSelection` does, and publishes the answer (logical
    `RowNumber`s) in the next snapshot. As built (221.3): the request names its slot
    (`UnitRequestSlot::{ClickedUnit, MovingEdge}`) and the snapshot carries the newest answer
    per slot (`resolved_units: ResolvedUnits`), so the click's and the drag's requests can
    never overwrite each other's answer and at most two answers are held.
  - The GUI applies an answer only if its `request` is the one still pending (any new click,
    dismissal or selection change drops the pending request), carries it through
    `reflow_since` like any held anchor (a gap drops it), widens the unit and the selection,
    and re-offers a settled selection to PRIMARY. The lag is at most one snapshot, only in
    that case, and only ever adds to the highlight. A drag whose pointer row's unit reaches the
    window edge sends a request the same way; a newer request replaces only its own slot's.
  - Cost: per snapshot O(window rows) + O(1); per request O(the unit's rows). The worst-case
    bench IDs stay as the regression check for the per-snapshot path. A later optimisation
    must not assume scrollback rows are immutable across a resize (the audit above).
- **R221.7 (task lead, 2026-12-22, from the spec review; accepted by the orchestrator): a word or line selection is kept
  when it holds text and collapses only when it is blank.** R221.3 collapses an all-blank
  line; the first implementation collapsed every unit whose ends coincide, so a line `x`, a
  prompt row holding `$` and a written trailing space, and a one-letter word selected nothing,
  though xterm (`ComputeSelect`) and kitty (`screen_selection_range_for_line_`, the word arm)
  both select them. The unit carries whether it holds text as a named enum, and the release,
  the interrupted-drag finalize and the answer path all use it; a plain single click keeps the
  anchor-equals-end collapse. This also changes Task 203's incidental collapse of a
  double-clicked one-letter word or single delimiter, which now stays selected.

### Questions for the maintainer (Task 221, ruled)

- **R221.3 — Blank cells at the logical line's ends.** Options:
  - (a) xterm's start, kitty's end: start at column 0 of the first row (leading
    indentation kept), end at the last non-blank cell of the last row, no newline in the
    copy. Today's start rule, today's copy (the extraction already trims), and the highlight
    stops at the text instead of at a written trailing space.
  - (b) kitty: first non-blank cell of the first row to the last non-blank cell of the last
    row. Indentation is dropped from the copy.
  - (c) xterm defaults: column 0 to column 0 of the next row, so the copy ends with the
    line's newline.

  Recommendation: (a). Keeping leading blanks preserves indentation when a user copies a
  line of indented code or output, which is the common reason to triple-click; xterm
  agrees. Dropping the newline keeps freminal's current copy, kitty agrees, and it keeps a
  triple-click paste into a shell from executing the line. The blank row stays `0..0`.
- **R221.4 — Does a double-click word also continue over a soft wrap?** Options: (a) yes, in
  this task: `word_boundaries` continues into the previous or next row when the word touches
  the row edge and the rows are joined, using the same `row_joins` and edge data (a word
  longer than the window is bounded by the edge data the same way); (b) no; record it as a
  cleanup entry and schedule it to a new task (needs a number from the maintainer).
  Recommendation: (a). It is the same gap, both references do it, and the snapshot data
  221.2 adds is all it needs; it is one more subtask (221.4).

### Execution model (Task 221)

Sequential, one implementer at a time, in `/home/fred/GitHub/freminal-221` (R221.3 and
R221.4 ruled 2026-12-22).

### Subtasks (Task 221)

#### 221.1 — Audit (READ-ONLY)

Done at activation: the findings above.

#### 221.2 — Publish the soft wrap; resolve off-window units on demand (R221.1, R221.5, R221.6)

Done: `row_joins`, `join_below_window`, `InputEvent::ResolveSelectionUnit` and the answer
in the snapshot (one slot at first; two slots from 221.3); bench IDs `bench_build_snapshot_wrapped_line/*` (the worst-case snapshot
and the per-request resolvers).

Scope: `freminal-common/src/buffer_states/tchar.rs` (the word-character predicate, moved
from the GUI with its tests), `freminal/src/gui/view_state.rs` (call it there; delete the
local copy), `freminal-buffer/src/buffer/selection_unit.rs` (named `logical_line.rs` until 221.7) (new: the whole-unit walks around a
cell, with tests), `freminal-buffer/src/buffer/flatten.rs` (`block_entry_text` made
`pub(super)`), `freminal-terminal-emulator/src/snapshot.rs` (`row_joins`,
`join_below_window`, `resolved_units` (`ResolvedUnits`)), `freminal-terminal-emulator/src/io/mod.rs`
(`InputEvent::ResolveSelectionUnit`, `SelectionUnitKind`, the request id type),
`freminal-terminal-emulator/src/interface.rs` (`build_snapshot`, the resolve entry point),
`freminal-terminal-emulator/src/lib.rs` (re-export `RowJoin`), `freminal/src/gui/pty.rs`
(handling the event), `freminal-terminal-emulator/benches/buffer_benches.rs` (the worst-case
bench).

What: per R221.1, R221.5 and R221.6, with the columns per R221.3 and R221.4. No walk runs in
`build_snapshot`. The first attempt (`WrapEdges` per snapshot, 2026-12-22) was replaced by
R221.6 before commit.

Tests: `row_joins` matches each window row's `join` with and without `window_extra_rows`;
`join_below_window` scrolled back, live, and on the alternate screen; the resolved line and
word for a unit that starts in compressed scrollback, runs below a scrolled-back viewport, is
wholly inside the window, after eviction trims the line's first rows (the oldest retained
row), after ED 3 (no answer), across a reflow between request and resolve, an all-blank line,
a blank tail, a space at the wrap, a wide glyph that did not fit at the wrap, a trailing wide
glyph; the answer carries the request id.

Verification: `cargo xtask test`; clippy `-D warnings`; the new bench compiles and runs.

#### 221.3 — Triple-click and its drag select the logical line (R203.3, R221.3, 203.C4)

Done. Review fixes folded in before commit: one blank predicate for both sides
(`TChar::is_selection_blank`: `Space` or `Ascii(b' ')`); the clicked-unit and moving-edge
requests have separate pending slots and, on the emulator side, separate answer slots
(`UnitRequestSlot`, `ResolvedUnits`), so two answers served in one PTY batch cannot
overwrite each other; a moving-edge request is sent once per row and side; a release does
not collapse a selection whose clicked-unit request is still pending.

Scope: a new module `freminal/src/gui/selection_unit.rs` (named `logical_line.rs` until 221.7) (the in-window logical-line extent of a
snapshot row from `row_joins`, `join_below_window` and `visible_chars`, and whether it reaches
past the window), `freminal/src/gui/view_state.rs` (the pending request),
`freminal/src/gui/terminal/input.rs` (the count-3 press branch, `unit_drag_endpoints`'s
`Line` arm and the drag arm's unit-less fallback, applying `resolved_units` (`ResolvedUnits`), tests),
`freminal/src/gui/panes/reflow_anchors.rs` (if the pending request needs translating),
`freminal/src/gui/mod.rs` (module declaration).

What: the press selects the extent of the clicked row's logical line and records it as the
`SelectionUnit`; when it reaches past the window it sends the request and widens on the answer
(R221.6); a line drag snaps the moving edge to the pointer row's logical line, keeping the
unit whole. Reverse `a_triple_click_on_a_wrapped_row_selects_only_that_row` into
`a_triple_click_on_a_wrapped_row_selects_the_whole_logical_line`.

Tests (handler-level through `write_input_to_terminal`, built from a real headless emulator
where wraps and scrollback matter): every row of a three-row wrapped line selects the whole
line; a line starting in scrollback above the window; a line continuing below a scrolled-back
viewport; with a fold's extra rows in the window; a hard break ends the line; the copied text
is the logical line with no inner newline; dragging up and down from a wrapped line keeps it
whole and snaps the far rows to their logical lines; a narrowing and a widening reflow keep a
held line selection on the same text (`follow_reflow`); eviction of the line's first rows;
the blank-trim cases ruled in R221.3.

Verification: `cargo xtask test`; clippy `-D warnings`.

#### 221.4 — Double-click words continue over a soft wrap (R221.4)

Done. Also in scope by necessity: `view_state.rs` (`EdgeWidening` records the unit kind; the
now-unused `word_boundaries` and its tests removed, their cases ported to `word_around` tests).

Scope: `freminal/src/gui/selection_unit.rs` (named `logical_line.rs` until 221.7) (the word extent across wraps),
`freminal/src/gui/terminal/input.rs` (the count-2 press branch, `unit_drag_endpoints`'s
`Word` arm and the unit-less fallback, tests).

What: a double-click selects the word extent continued over joined rows per R221.4, inside
the window from `row_joins` and `visible_chars`, beyond it through the R221.6 request; the
word drag snaps the moving edge to the pointer's continued word and keeps the clicked word
whole (203.C4).

Tests (handler-level, real headless emulator): a word split across a wrap selects whole from
either half; a word continuing into scrollback above the window and below a scrolled-back
viewport; a space at the wrap stops it; a wide glyph that did not fit; a drag back across the
word restores it; a narrowing and a widening reflow that move the wrap keep the selection on
the same word; the copied text is the word with no newline.

#### 221.5 — Changelog fragment

Done: `changelog.d/triple-click-logical-line.toml`.

`changelog.d/triple-click-logical-line.toml`, `kind = "changed"`, `area = "selection"`.
Verification: `cargo xtask changelog check`.

#### 221.6 — Reviews and full gates

Reviews done 2026-12-22 (findings below; fixes are 221.7). Gates on the 221.7 tree:
`cargo xtask test` (18228 passed), clippy, fmt, machete, `check-docs`, `check-windows`,
`check-macos`, `lint-markdown`, `changelog check`, `cargo bench --no-run --all`.

A spec-conformance review and an adversarial review; every finding fixed or recorded as
`221.C<n>` with a home. Gates: `cargo xtask test`, clippy, fmt, machete, `check-docs`,
`check-windows`, `check-macos`, `lint-markdown`, `changelog check`.

#### 221.7 — Review fixes

Done. `UnitText { Present, Blank }` on the buffer's and the GUI's units (R221.7);
`EdgeState::Failed`; one `RowReader` in `compression.rs` shared with `row_cells_for_read`;
answers settled for every pane during the reflow follow, with a deferred PRIMARY offer
(`PrimaryOffer`) for a pane not shown.

From the 221.6 reviews (below). Scope: the files 221.2–221.4 touched, plus
`freminal-buffer/src/buffer/compression.rs` (one shared block-caching row reader) and the
frame code that follows reflows per pane (answers for hidden panes). The two `logical_line.rs`
modules are renamed `selection_unit.rs`, since they hold words as well as lines.

#### 221.8 — Final-review fixes

Done. The PRIMARY debt lives on `SelectionState` (dropped with the selection), is owed only
when an answer changed the selection, and is settled without an offer for every pane but the
active pane of the active tab (those were offered on release; a non-focused split pane in the
shown tab therefore makes no late offer either; trade-off accepted by the orchestrator,
2026-12-22). Gates on this tree: `cargo xtask test`
(18236 passed) and every gate listed in 221.6.

From the final whole-branch review (F-findings below). Scope: the GUI selection-unit, input,
view-state, reflow-anchor and frame-dirty modules, and `compression.rs`.

#### 221.9 — The word walk's per-row cost

Raised by the orchestrator before the PR: `resolve_word_mid` measured about 9.8 ms per request
against about 4.1 µs for `resolve_line_mid`, on the same 10,024-row wrapped line, so the two
benches are already comparable. Callgrind (profiling profile, `--toggle-collect` on
`resolve_selection_unit`), 2026-12-22, on `bf162549`:

| Walk | Ir per request | Per row   | What it reads                                                    |
| ---- | -------------- | --------- | ---------------------------------------------------------------- |
| line | 75 k           | 7.5 Ir    | `Row::join` of every row, the cells of one row                   |
| word | 186 M          | 18.6 k Ir | every entry of every row (~230 Ir per cell, ~55 mallocs per row) |

Part of the gap is inherent: a word continues over a row only if the whole row is word
characters, so its walk is O(cells), where the line walk is O(rows) and never reads cells but
those of the row its end sits on. The rest was an inefficiency: `RowReader::cells` rebuilt every
compressed row as a full `Row` and `Vec<Cell>` (`CompactRow::to_row`, cloning each format tag),
and a live compacted row was read through `Row::characters`, which warms its decompaction memo,
so a walk also left a decompacted copy of every compacted row it passed resident. Fix: the walks
read entries in place (`CompactRow::cells` for compressed and compacted rows, borrowed cells for
live ones), with no per-row allocation and no memo warmed; the block decompress stays once per
block per walk.

Done. The walks fold over a `RowView` (borrowed cells, or a `CompactRow` read a run of one
column class at a time through the new `CompactRow::text_runs`; `row_entry` stays the one entry
rule), and the backward scans became forward passes. Callgrind after the fix, same method:

| Walk | Before (Ir per request) | After  | Note                                                        |
| ---- | ----------------------- | ------ | ----------------------------------------------------------- |
| word | 186.8 M                 | 79.1 M | 47.7 M block decompress, 30.5 M walk (about 38 Ir per cell) |
| line | 75.5 k                  | 78.6 k | +4 %: the end row's last non-blank cell is found forward    |

Of the walk's 38 Ir per cell, about 15 are `TChar::is_selection_word_char`; the remaining 60 %
of the request is decompressing the 39 compressed blocks the 10,024-row line spans, which a
walk over compressed scrollback cannot avoid. 79 M Ir is a pathological case (one word of
800,000 word characters over the whole scrollback); an ordinary word reads a handful of rows.
`CompactRow::cells` was tried first and kept about 100 Ir per cell in its iterator layering.
`a_word_walk_over_compacted_rows_decompacts_nothing` and
`walks_resolve_the_same_over_live_compacted_and_compressed_rows` pin the memo and the
equivalence of the three row forms.

The unconfirmed +16% on `snapshot_10k_wrapped_line_mid_dirty` after 221.7 is noise. Callgrind
(`--toggle-collect` on `TerminalEmulator::build_snapshot`, 818 calls each): 1,465,181 Ir per
snapshot on `3d5c423d` (before 221.7) against 1,464,416 on `bf162549` (−0.05 %).

### Review findings (Task 221)

Spec-conformance review (S) and adversarial review (A), 2026-12-22, over `42a40761..3d5c423d`.
Neither found a blocking defect.

- **S-R1 — a one-cell line or word selected nothing.** Fixed in 221.7 by R221.7.
- **S-R2 / A-R1 — an answer arriving mid-drag put the anchor on the wrong end** of a unit whose
  in-window part was one cell (side decided from anchor equality). Fixed in 221.7: the side
  comes from the moving end.
- **A-R2 — the widened moving edge flickered back on every row change** (the edge request's
  key was per row). Fixed in 221.7: keyed on the in-window extent.
- **A-R3 — the GUI walks scanned `visible_chars` from the start for every row.** Fixed in
  221.7: rows are indexed through `row_offsets`.
- **A-R4 / A-R5 — the buffer's block-caching reader duplicated `row_cells_for_read` and
  silently cached a failed decompress.** A-R4 fixed in 221.7: one reader in `compression.rs`
  for both. A-R5 partly: an unreadable block is remembered for the walk and its rows read as
  empty, as `row_cells_for_read` always did; no warning, because `freminal-buffer` carries no
  logging and a block that fails to decompress is one this process wrote itself.
- **A-R6 / S-R6 — docs said "line" where words share the code.** Fixed in 221.7 (and the
  module renames).
- **A-R7 — the plan named the superseded single answer field.** Fixed in the plan text.
- **A-R8 — a test name claimed more than it tested.** Fixed in 221.7: renamed, and the real
  word-then-line replacement path tested.
- **A-R9 — the interrupted-drag finalize ignored a pending request.** Fixed in 221.7.
- **A-R10 — an answer could be lost while its pane's tab was hidden** (a reflow acknowledged
  for the hidden pane pruned the log). Fixed in 221.7: answers are applied during the reflow
  follow for every pane, before the acknowledgement.
- **A-R11 — a `Gone` moving-edge answer re-requested on every move.** Fixed in 221.7.
- **A-R12 — a copy in the frame before the answer copies only the part in view.** Accepted
  as the R221.6 trade-off; the changelog fragment says so.
- **S-R3 — the changelog credited xterm with scrollback and repeated Task 203's drag text.**
  Fixed in the fragment.
- **S-R4 / S-R5 — attribution of the line-end rule (freminal's, from kitty's per-row trim)
  and of continuing a word past a wide glyph that did not fit (xterm `LastTextCol`; kitty
  tests the physical last column and stops).** Fixed in 221.7 comments.
- **S-R7 — the word predicate is narrower than both references** (xterm selects by character
  class, so a double-click on whitespace selects the run; kitty adds
  `select_by_word_characters`, default `@-./_~?&=%+#`). Pre-existing; 221.C1.
- **S-R8 — a unit touching a top row with nothing above it (an evicted head, the alternate
  screen) sends a request whose answer equals what is shown.** Accepted: one walk per click;
  commented in 221.7.

Final whole-branch review (F), 2026-12-22, over `42a40761..1fb198ce`. No blocking defect.

- **F-R1 — the deferred PRIMARY offer for a hidden pane could fire for a selection then
  auto-cleared, or after a newer selection elsewhere, and was set by answers that changed
  nothing.** Fixed in 221.8.
- **F-R2 — the 221.2–221.4 scopes still named `resolved_unit` and the old module paths
  (A-R7 incomplete).** Fixed in the plan text.
- **F-R3 — the edge request's key and generation could name different reflows after a
  settle.** Fixed in 221.8.
- **F-R4 — an answer mid-drag could leave the moving end inside the resolved unit.** Fixed in
  221.8: "inside" is tested against the resolved unit first.
- **F-R5 / F-R6 — two comments still described the anchor-not-equal-end rule.** Fixed in 221.8.
- **F-R7 — `collect_row_cells` widened to `pub(crate)` with no outside caller.** Fixed in 221.8.
- **F-R8 — `BlockCache::holds` compared inner fields.** Fixed in 221.8.
- **F-R9 — the `MASTER_PLAN.md` tracking row listed only R221.1–R221.5.** Fixed.
- **Test gap — a kept one-letter word dismissed by a single click and auto-cleared on a
  content change had no test.** Added in 221.8.

### Cleanup entries (Task 221)

- **221.C1 — The double-click word class is narrower than xterm's and kitty's.** Surface:
  221.6 spec review (S-R7). Impact: a double-click on whitespace or on a URL selects less than
  in xterm or kitty. Pre-existing; Task 221 only moved the predicate
  (`TChar::is_selection_word_char`). Scope: the predicate and, for kitty's behaviour, a
  configuration key. Approach: decide between xterm's character classes and kitty's
  `select_by_word_characters` list (a maintainer decision on behaviour and configuration).
  Verification: handler tests per class. Scheduling: `FUTURE_PLANS.md` B.56 (number from the
  orchestrator, 2026-12-22), which records both references and the open decision. Status:
  B.56 was promoted to Task 244 on 2026-12-23; R244.1–R244.5 settled the decision (kitty's
  model), and Task 244 fixes it.
- **221.C2 — `build_snapshot` allocated the window's joins twice on every snapshot.** Surface:
  the orchestrator's callgrind comparison against `main` (`846b31a1`) after merging it,
  2026-12-23, Ir inside `Bencher::iter`: `build_snapshot_80x24_clean` 1,958 → 2,793 (+42.65 %),
  `snapshot_10k_scrollback_clean` 2,094 → 2,866 (+36.87 %), `command_blocks/text_change/0`
  11,422 → 11,958 (+4.69 %); the dirty and parse paths moved by under 0.2 %. Impact: the
  "nothing changed" snapshot, built on every PTY batch and idle tick, cost about 40 % more.
  Cause: `row_joins` was collected into a `Vec` and copied into a fresh `Arc<[RowJoin]>` per
  snapshot (malloc Ir 233 → 593 on the clean path). Scope: `build_snapshot` and the buffer's
  window-join reader. Approach: keep the previous snapshot's `row_joins`, compare the window's
  joins against it without allocating, reuse the `Arc` when equal, and build a new one in one
  allocation when not (epochs do not cover a join-only change, so the comparison is by value).
  Verification: tests for a join-only change, `Arc` reuse across clean snapshots, scroll, folds
  and a buffer switch; callgrind against the same base binary. Status: fixed in part in
  `3c170994`; the remainder is accepted by the maintainer (ruling 2026-12-23: about 420 Ir,
  roughly 0.1 µs, per unchanged snapshot; the by-value comparison of the joins is needed for
  correctness, because a join can change without its row being marked dirty). After the fix (callgrind `--test`, one iteration,
  the same base binary for every row, Ir inside `Bencher::iter`):

  | Bench                           | `main`  | 221 before | 221 after          |
  | ------------------------------- | ------- | ---------- | ------------------ |
  | `build_snapshot_80x24_clean`    | 2,094   | 2,840      | 2,518 (+20.2 %)    |
  | `snapshot_10k_scrollback_clean` | 2,094   | 2,790      | 2,386 (+13.9 %)    |
  | `command_blocks/text_change/0`  | 11,679  | 11,557     | 11,469 (−1.8 %)    |
  | `build_snapshot_80x24_dirty`    | 996,832 | —          | 1,003,445 (+0.7 %) |

  The remaining ~420 Ir on the 80×24 clean path: 231 the by-value compare of 24 joins, 39
  `join_below_window`, 58 `build_snapshot` itself (the new fields, the `Arc` clone), 88 slower
  allocator paths for the same allocations as `main` (most likely the larger snapshot struct,
  unconfirmed). Reaching +2 % would need an O(1) "joins changed" signal on the buffer, which
  every writer of `Row::join` would have to maintain; not pursued, per the ruling.
- **221.C3 — The plan's benchmark tables were not padded.** Surface: CodeRabbit on PR #709.
  Impact: the repository's table rule (every column padded to one width on every row) was
  broken in the 221.9 and 221.C2 tables, though markdownlint passed. Fixed: the three tables
  padded. Verification: `lint-markdown`.
- **221.C4 — A double-click word continued over a soft wrap across an erased tail.** Surface:
  CodeRabbit on PR #709, both walks. Impact: after an erase left the upper row's trailing
  columns unstored, a double-click on the last word before the gap or the first word after the
  wrap selected both words, and the copy (which pads the gap with spaces,
  `wrapped_row_padding`) held the spaces inside the "word". Reference: xterm clears a row's
  wrap flag when its right part is erased (`ClearRight` in `util.c`: "with the right part
  cleared, we can't be wrapping"), so its `Select_WORD` never crosses such a gap. Fixed: both
  walks continue a word only when the upper row's last entry reaches the wrap column (the
  row's width, halved on a double-width or double-height row), or falls one column short
  before a wide glyph that moved whole, exactly the copy path's padding rule. The line walk is
  unchanged: a line still joins, as the copy does. Verification: buffer tests for both click
  directions (a four-column gap, no gap, one column before a wide head and before a narrow
  one, a filled and a short double-width row); a GUI test that drives a real emulator and
  checks the GUI walk against `resolve_word_around` for each case; every rule removed in turn
  fails them. `resolve_word_mid` after: 75.65 M Ir per request (79.1 M before).
- **221.C5 — `snapshot_10k_wrapped_line_mid_dirty` measured the buffer's teardown.** Surface:
  CodeRabbit on PR #709. Impact: the routine owned the emulator, so the 10,024-row buffer was
  dropped inside the measured interval. Fixed: the routine returns the emulator and the
  snapshot, which criterion drops outside the timing; 158.98 µs before, 109.00 µs after (one
  run). The plan's callgrind figures collect `build_snapshot` or `resolve_selection_unit`
  only and do not change; the criterion "+16 %" that 221.9 showed to be noise was measured
  with the teardown in.
- **221.C6 — A drag over the clicked line could settle the selection to one cell.** Surface:
  CodeRabbit on PR #709. Impact: with a triple-click's request pending and the pointer moved
  onto another row of the same logical line (an autoscroll brings it in), the clicked answer
  set the anchor to the line's start and the moving-edge answer then set the end to the same
  cell, so one cell was selected and offered to PRIMARY. Reproduced (a 60-character line
  settled to `a`). Fixed: settlement no longer patches each end; after either answer both
  ends are recomputed from the clicked unit and the moving edge with the drag's own rule
  (the whole clicked unit, the anchor on its edge away from the pointer, the moving end on the
  far side of the pointer's unit), so the order of the answers does not matter. Verification:
  clicked first, edge first and both in one snapshot, with the pointer above and below, each
  selecting and offering the whole line; fails on the old code.
- **221.C7 — CodeRabbit's fifth finding** is the same erased-tail gap on the GUI path
  (`freminal/src/gui/selection_unit.rs`), fixed with 221.C4 so the two walks agree.
- **221.C8 — A text sizing block that wrapped whole: the walks disagreed, and copy padded
  its gap.** Surface: CodeRabbit's reply on the 221.C7 thread of PR #709. Impact: the GUI walk
  joined a word over a one-column gap before any first entry two or more columns wide, the
  buffer walk only before a wide head, so the two disagreed for a block. Root cause in copy:
  `wrapped_row_padding` (`flatten.rs`) padded every short wrapped row except one column short
  before a wide head, but a block that does not fit also moves whole (kitty text sizing spec,
  "Wrapping and overwriting behavior": the cursor "is moved to the start of the next line and
  the character is drawn there"), leaving up to `s*w − 1` never-written columns that copy
  turned into spaces. Scope (extended to `flatten.rs` by the orchestrator, 2026-12-23): one
  shared rule for copy and both walks: a wrapped row short by fewer columns than the width of
  the next row's first entry, when that entry is a wide head (2) or a block's top-left cell
  (`s*w`), joins without padding; any other short row is an erased tail, padded in copy, and a
  word stops there. Limitation, recorded in the rule's doc comment: an erase just before a block
  that then wrapped cannot be told from the block's own gap and is treated as it, the same
  trade-off the wide-glyph rule accepts. Docs: the OSC 66 entry and
  `KITTY_PROTOCOL_REFERENCE.md` ("Copy, search and links"); the changelog fragment.
  Verification: copy tests (2-wide, `w=3`, `s=2` blocks; an erased tail before a block), the
  buffer walk from both click directions, and the GUI-versus-buffer comparison (CodeRabbit's
  case, `w=3` with a gap of 2, a scale-2 block); callgrind on the flatten, snapshot and copy
  benches against `main`. Status: fixed. The rule is `wrap_gap_joins` with `WrappedHead`
  (`freminal-common/src/buffer_states/wrap_gap.rs`), called by `wrapped_row_padding` and both
  walks. The GUI reads the head from the flattened entry: a wide glyph and a two-column block
  need the same two columns, and a lower row of a tall block flattens to a space, so it reads as
  ordinary. A block whose own text is blank also reads as ordinary there (the buffer reads it as
  a block origin), which no user can see: a blank entry is not a word character, so a word stops
  at it either way, and the GUI walk serves words only. No bench covers copy; callgrind
  (`Bencher::iter`, against `main`): `flatten_80x24` 357,578 → 356,305 (−0.4 %),
  `build_snapshot_80x24_dirty` +0.7 % (unchanged by this fix), `snapshot_10k_scrollback_dirty`
  236,716,450 → 237,175,781 (+0.2 %), `resolve_word_mid` 75.65 M → 76.07 M (+0.55 %).

---

## Task 241 — Clipboard Fuzz Oracle False Positive (v0.13.4; activated 2026-12-22)

**Goal.** The nightly fuzz run 51213903527 (a comment on issue #690) failed the
`kitty_clipboard_session` target with input `crash-c3d697c3561d2efc548116289bc12c8c429c8a10`:
`PayloadInLog { line: 8, needle: Data }`. The input reproduces on `main` (`ee713f8f`). Lane F.
Added and activated on 2026-12-22 by the orchestrator as "Kitty Clipboard Logs a Payload" and
renamed the same day after the root cause showed an oracle false positive. The orchestrator
accepted the analysis and ruled both questions: fix the oracle here, and audit the sibling log
calls as 241.2.

### 241 — Findings (2026-12-22, against `ee713f8f`)

- **Line 8 is the parser's recent-bytes trace**, the `debug!` "Invalid ANSI sequence: Invalid
  intermediate byte; recent=…" line in `freminal-terminal-emulator/src/ansi.rs`. The trace
  renders bytes with `escape_sequence_for_log` (`ansi_components/tracer.rs`): printable ASCII
  verbatim, every other byte as `\xNN`.
- **The bytes are the fuzzer's own.** Operation 0, the first of the run, is `Op::Raw`. No OSC
  5522 request had been sent, so no clipboard data existed. The raw bytes hold `0x14` followed by
  `6555a5a2d444154412d37663361`: the hex spelling of the data marker `FUZZ-DATA-7f3a`
  (`46555a5a2d444154412d37663361`) without its first digit. `break_spellings` looks for whole
  spellings in the raw bytes, so it left them alone.
- **The trace completes the spelling.** `0x14` is rendered `\x14`; its last digit `4` joins the
  verbatim text that follows and spells the whole marker. The oracle's own contract ("a log
  line that echoes the fuzzer's own bytes holds no payload even when it spells a marker",
  `break_spellings`) exempts this case; the helper does not model the escape boundary.
- **The emulator is correct.** The trace echoes bytes outside string sequences and redacts
  string sequences, OSC 5522 included, as designed (`freminal-trust-boundary`). No product
  change and no advisory: no clipboard data, MIME name, password or `name` reached any log.
- **The other log-capturing target has its own copy.** `file_transfer_session`
  (`fuzz/src/file_transfer_session/oracles.rs`) has a second `break_spellings` with the same
  gap, and it stops after 16 passes (241.C1). No other target captures logs
  (`terminal_state_host_media` has no payload-in-log oracle).

### 241 — Subtasks

#### 241.1 — Break needle spellings as the trace renders the raw bytes

**Done (2026-12-22, `1c2cb5a3`).** `fuzz/src/log_spellings.rs`, used by both session targets;
the four new fuzz-crate tests fail on the old helpers in a scratch copy.

- **Scope.** `fuzz/src/` only: a new shared module for the helper, both targets'
  `break_spellings`, their unit tests, and `fuzz/regressions/kitty_clipboard_session/`.
- **Change.** One shared helper, used by both targets, judges raw fuzzer bytes as
  `escape_sequence_for_log` renders them (called from `freminal_terminal_emulator`, never
  re-implemented): while the rendering holds a needle, replace one verbatim-rendered raw byte
  inside the match with a printable byte that is in no needle (and is not `\` or `"`), so every
  replacement removes a match and creates none, and the loop ends after at most one pass per
  byte. A needle may also be completed by up to three characters from what precedes the raw
  feed in the trace (an escape's digits, or `1bc` from RIS), so a needle suffix that drops
  one to three (five since 241.5) leading characters and keeps at least four is broken where it starts the
  rendering.
- **Tests.** An oracle unit test built from this case (`0x14` followed by the data marker's hex
  without its first digit) that fails on the old helper; one each for the start-anchored
  suffix and for a needle run longer than 16 copies in `file_transfer_session`; the existing
  `break_spellings` tests still pass. The input goes into
  `fuzz/regressions/kitty_clipboard_session/` in the same commit, and `repro/` is deleted.
- **No changelog fragment** (harness only; the PR carries `no-changelog`).
- **Verification.** `cargo xtask fuzz-replay`, the crate's tests, clippy, and a 300 s run of
  `kitty_clipboard_session`.

#### 241.2 — Audit: every log call on the OSC 5522, 5113, 52 and 99 paths (READ-ONLY)

**Done (2026-12-22, `320d738b`).** Findings below; 241.C2 and 241.C3 recorded.

Every log call (every level) and every `Debug`/`Display` they format, including what the
`{error}` and `{step}` types in `file_transfer/` print. Anything that can format a payload,
path, MIME name, password or `name` becomes a 241.Cn entry, fixed here if small, otherwise
brought to the orchestrator. Findings are recorded below.

**Findings (2026-12-22, against `ee713f8f`).** No log call on the four paths formats clipboard
data, a MIME name, a `name`, a `pw`, an issued paste password, a path, a symlink target, a URL
or notification text. What was checked:

- **OSC 5522** (about 40 sites, emulator, GUI and `freminal-clipboard`): fixed strings and
  counts. `?outcome` and `?listing` use hand-written redacting `Debug` (`<N types, M bytes>`);
  `%error` is `ClipboardError`, whose variants carry no free text, or an `io::Error` /
  `io::ErrorKind` from a pipe or thread spawn.
- **OSC 5113** (about 70 sites): every `{step}` is a `&'static str`; `{error:?}` is the
  fieldless `FtError` or `ConsentRefused`; `{error}` is `RsyncError` (fixed strings plus
  `io::ErrorKind`), `HostFileError` or `SingleLinkError`, whose `io::Error` comes from an OS
  call and prints no path; every other print is `error.kind()`. Paths are wrapped in
  `RedactedPath` / `RedactedName` / `RedactedBytes`.
- **OSC 52** (about 14 sites): lengths, policy enums, `ClipboardError`, and the fieldless
  `Osc52WriteIgnored`.
- **OSC 99** (about 60 sites): lengths, `Osc99ParseError` (sizes and counts), `selector_for_log`
  for keys, `&'static str` reject kinds, freminal-generated icon temp paths, and the fieldless
  `StandardIcon`, except the program's `i=` id (241.C2) and backend error text (241.C3).
- **Parser:** `ansi.rs` redacts every non-structural OSC (52, 99, 5113 and 5522 included) in
  the recent-bytes trace; no log on these paths calls `escape_sequence_for_log_bounded` or
  `lossy_sequence_for_log_bounded` on payload; the one `#[tracing::instrument]` uses
  `skip_all`.
- **Aside:** `freminal-windowing/src/event_loop.rs` traces unhandled viewport commands with
  `{cmd:?}`, but `ViewportCommand::Title` is handled before that arm, so a program's title never
  reaches it.

#### 241.4 — OSC 99 ids are logged as a length (241.C2)

**Done (2026-12-22, `78809fa4`).** Three captured-log tests in `freminal`; none for the untracked
backend (241.C9).

- **Scope.** `freminal/src/gui/notifications.rs`, `freminal/src/gui/osc99/registry.rs`,
  `freminal-notify/src/untracked.rs`: the log calls that format an OSC 99 notification's `i=`
  id, and their tests.
- **Change.** Each such call logs the id's byte length, or that there is none, instead of the
  id. Nothing else in those calls changes.
- **Tests.** Where the crate captures logs in tests, one test per changed call that the line
  holds no id text; otherwise the existing tests stay green. No changelog fragment.

#### 241.5 — More projections of raw bytes (241.C4–C6)

**Done (2026-12-22, `10fbb74a`; re-review nits R8–R10 in the following commit).** The helper is
now `break_shown_spellings`.

The review of 241.1 proved more false positives of the same kind. The shared helper also
judges the raw bytes with C0 and DEL removed (an OSC body drops them, so a needle reassembles in
a title or notification and fails `PayloadInCommand`), breaks each needle's hex encoding (an
XTGETTCAP name is hex-decoded and logged), and allows five leading characters from what precedes
a raw feed. Each case has a test through `break_spellings` and a whole-session check, and a test
per target pins that every needle is long enough to hold a verbatim byte.

#### 241.3 — Gates and review

**Done (2026-12-22, on `2c0f3a0b`).** Every gate below passed. Three 300 s
`kitty_clipboard_session` runs found nothing: on `78809fa4` (17,024 runs, `cov` 6510, `ft`
31605), `10fbb74a` (15,812 runs, `cov` 6749, `ft` 33763) and `2c0f3a0b` (19,623 runs, `cov`
6923, `ft` 35088); 50 to 130 exec/s, falling as the corpus grows, half the runs capturing trace
logs. Two review rounds (R1–R10) are dispositioned in 241.C4–C9.

`cargo xtask test`, clippy `-D warnings`, fmt, machete, deny, `check-docs`, `check-windows`,
`check-macos`, `lint-markdown`, `changelog check`, `fuzz-replay`, a 300 s
`kitty_clipboard_session` run, and one adversarial review focused on other payload-in-log
paths.

### 241 — Cleanup entries

- **241.C1 — `file_transfer_session`'s `break_spellings` stops after 16 passes.** Found in
  241.1's survey (`fuzz/src/file_transfer_session/oracles.rs`). Impact: a raw feed holding
  more than 16 copies of a needle keeps one, and an echo of it would be a false positive like
  this task's. Fix: the shared helper of 241.1, which runs until no match is left. Verified by
  a test with a longer run. Status: fixed in 241.1.
- **241.C2 — The OSC 99 `i=` id is logged whole.** Found in 241.2:
  `freminal/src/gui/notifications.rs` (`debug!` when `osc99_filters` drops a notification,
  `trace!` when one is registered), `freminal/src/gui/osc99/registry.rs` and
  `freminal-notify/src/untracked.rs` log `id = ?…` (`Option<String>`). `sanitise_id` limits it
  to `[A-Za-z0-9_+.-]` and 512 bytes, so it cannot inject anything, but it is up to 512 bytes of
  program-chosen text; the emulator side already logs keys through `selector_for_log`, which
  these crates cannot reach. Fix: log the id's length (or its absence) instead. Verified by the
  crates' tests (none asserts the id in a log line) and a test that the logged fields hold no id
  text where a capture is practical. No changelog fragment: the id is an identifier, not
  notification text, and appears only with debug or trace logging on. Status: fixed in this task
  (241.4).
- **241.C3 — Notification backend errors print the daemon's description.** Found in 241.2:
  `freminal-notify` logs `{e}` from `notify-rust` and `zbus`; a D-Bus method error carries the
  daemon's own description, which a daemon could in principle fill with notification text.
  Impact: low (a local daemon, not a program in the terminal). Fixing it trades away diagnostic
  value, so it is a separate decision. Status: scheduled to `FUTURE_PLANS.md` B.59.
- **241.C4 — Controls dropped from a string body reassemble a needle (review R1).** The OSC
  parser drops C0 and DEL inside a body (`ansi_components/osc.rs`), so raw
  `ESC]2;4655\x015a5a…` gives a title holding the data marker's hex and fails
  `PayloadInCommand`; `ESC]777;notify;FUZZ-DA\x01TA-7f3a;b` does the same through a
  notification. Both targets check window commands. Fix: the helper also judges the raw bytes
  with controls removed. Verified by both cases through `break_spellings` and a whole session.
  Status: fixed in this task (241.5).
- **241.C5 — XTGETTCAP logs a hex-decoded name (review R2).** `terminal_handler/dcs.rs` logs an
  unknown capability's decoded name through `selector_for_log`, so the uppercase hex of a marker
  (not a needle spelling) is logged as the marker, and the hex of a hex needle as that needle.
  Correct in production (the name is the program's own). Fix: the helper breaks each needle's
  hex encoding, in either case, in the bytes with controls removed (which hold every raw run
  without controls; a separate raw pass was dead code, review R8). Verified by both cases.
  Status: fixed in this task (241.5).
- **241.C6 — Up to five characters can precede a raw feed in the trace (review R4).** The trace
  is not cleared before a raw feed: a mode set leaves `5522h` or `5522l`, and RIS leaves
  `x1bc`. No fixed needle starts with those, but a random issued password could. Fix: the
  anchored suffix drops up to five characters, and the helper's doc lists what can precede.
  Status: fixed in this task (241.5).
- **241.C7 — One unexplained failure of `every_regression_input_passes_every_oracle` (review
  R3).** Seen once by the 241.1 implementer during development, right after `cargo fmt`
  rewrote files mid-run. Root cause: the run tested a stale build with the old helper. The
  failure was exactly the old helper's (`PayloadInLog { line: 8, needle: Data }`), and the input
  has no paste event, timer or other nondeterministic operation. Afterwards it passed 30 runs
  of the library test and 20 runs of the fuzz binary (lead), 30 more (reviewer), and the
  failing tests in a scratch copy with the old helper fail every time. Status: closed, no
  defect.
- **241.C8 — Paste passwords are random, so such inputs do not replay identically (review
  R3).** The issued paste password comes from the OS random source. Status: scheduled to
  `FUTURE_PLANS.md` B.69 (first routed to Task 217, which completed without it; moved after the
  PR #707 review); a seeded source behind `test-utils` is a production API change that needs the
  maintainer's ruling at activation. Promoted to Task 247 on 2026-12-23 (ruling R247.1).
- **241.C9 — Review nits.** R5 (nothing enforces that every needle can hold a verbatim byte):
  fixed in 241.5 by a test per target. R6 (`pub fn` in a private module): kept, because
  `clippy::redundant_pub_crate` rejects `pub(crate)` there. R7 (no test for the untracked
  backend's id log): `freminal-notify` has no log capture and does not depend on the emulator,
  so the existing tests cover it as 241.4 allows. Re-review of 241.5: R8 (the raw-shape pass was
  dead code, since the controls-removed shape holds every raw run) removed; R9 (the one-scan
  proof leaned on the shape order unstated) and R10 (241.C5's text) fixed in the docs.
  Status: closed.
- **241.C10 — The 2026-12-23 nightly found the same input again.** The run's
  `kitty_clipboard_session` artifact `crash-c3d697c3561d2efc548116289bc12c8c429c8a10` fails
  `main` and passes this branch. It is byte-identical to the regression input committed in
  241.1 (`raw-control-byte-digit-completes-a-hex-marker-in-the-log`, same SHA-1; libFuzzer names
  crash files by content hash), so no new file is added. The nightly keeps finding it until
  this branch merges. Status: closed, covered by 241.1.
- **241.C11 — B.59 called a D-Bus error name a fixed identifier (PR #707 review).** The daemon
  chooses the name (for example `org.example.Error.SecretTitle`); the D-Bus specification only
  restricts its syntax. Fix: B.59's approach logs a name only from an allowlist of well-known
  names and a fixed fallback otherwise. Status: fixed in the docs (`FUTURE_PLANS.md` B.59).
- **241.C12 — 241.C8 was routed to a task that completed without it (PR #707 review).** Task
  217 merged before this branch, so the seeded random source had no open owner. Fix: moved to
  `FUTURE_PLANS.md` B.69 with the maintainer-ruling requirement and a trigger; the Task 217
  paragraph, 241.C8 and the Completion Tracking row point there. Status: fixed in the docs.
- **241.C13 — Generic type names in `fuzz/src/log_spellings.rs` (PR #707 review).** `Case`,
  `Needle` and `Shape` read as generic, and `Needle` collides by name with the clipboard
  oracle's own `Needle`. Fix: renamed to `LogSpellingCase`, `LogSpellingNeedle` and
  `LogSpellingShape`. Verified by the fuzz crate's tests, clippy and `fuzz-replay`. Status:
  fixed.

---

## Task 242 — Typos Gate Clean on main (v0.13.4; activated 2026-12-22)

**Goal.** `typos` reports no errors on `main`, so `cargo xtask ci` (and `cargo xtask lint`)
gets past `lint_typos`. Hygiene only: no product change, no changelog fragment (the PR
carries `no-changelog`). Added and activated on 2026-12-22 by the orchestrator; Lane F.

**Evidence.** On `main` at `9ba5dec9`, `typos` reported 19 errors in six files: two real
misspellings in test names (the possessives "repository's" and "pass's" written without the
apostrophe), a false positive in a clipboard test whose claimed name runs the SGR sequence
`\x1b[31m` into "app", the DECID mnemonic in snake_case names (lower case, which the existing
`DECID` identifier pattern did not match), and, in the escaped text-sizing exerciser
script, cursor-position sequences such as `\x1b[8;2H` running into the mnemonics `ICH`, `EL`
and `ED`, so that typos reads the final `H` as the first letter of a word.

**Why nothing caught it.** The pre-commit hook bundle runs `codespell`, not `typos`; there is
no `typos` hook. CI's lint job runs `pre-commit run --all-files` plus `changelog check`,
`vt check` and `cargo-machete`, and no CI job runs `cargo xtask ci` or `cargo xtask lint`, so
`typos.toml` is read only by a local `cargo xtask ci`, `lint` or `lint-typos`. The `xtask pc`
doc comment claimed "typos / codespell (separate hook)", which was wrong.

### Subtasks (Task 242)

- **242.1 — Correct the misspellings and scope the deliberate ones.** Rename the two test
  functions (`the_changelog_directories_in_this_repository_pass`,
  `a_later_pass_that_reports_nothing_does_not_discard_the_damage_of_the_first_pass`). In
  `typos.toml`: exclude the escaped exerciser file; allow the word `decid` as the DECID
  mnemonic, replacing the `DECID` identifier pattern, which the word allow subsumes; and
  ignore the regex `\[31mapp` rather than allowing that fragment as a word everywhere.
  Verification: `typos` exits 0, and the three misspelled words are still reported in any
  other text. **Done** (2026-12-22).
- **242.2 — Typos in CI.** Approved by the orchestrator on 2026-12-22 (option 1 of the
  task's guard recommendation; the alternative, a repo-local `typos` pre-commit hook, was not
  taken). Add `cargo xtask lint-typos` to the "Run checks in devShell" step of the
  `build-and-check` job in `.github/workflows/ci.yml`, inside the existing `nix develop .#ci`
  block after `cargo xtask changelog check`. That step already builds xtask, and calling the
  xtask command keeps CI on the same invocation and `typos.toml` as `cargo xtask lint`.
  Verification:
  `actionlint`; `cargo xtask lint-typos` exits 0. **Done** (2026-12-22).
- **242.C1 — `xtask pc` doc comment.** Found during 242's investigation: the `precommit` doc
  comment in `xtask/src/main.rs` said typos ran as a separate hook. Impact: misleads anyone
  deciding what the hooks cover. Fix: say that codespell is the hook and typos runs only in
  `lint` / `lint-typos`, and so in `ci`. Verification: review; `cargo xtask lint` (rustdoc).
  **Done** (2026-12-22), with 242.1.
- **242.C2 — A regex instead of the exerciser exclusion (declined).** Found by the final
  review: `extend-ignore-re` with `\\x1b\[[0-9;?]*[A-Za-z]` passes the tree with the
  exclusion removed, keeps the exerciser's prose checked, and would also make the `hthe` word
  allow unnecessary. Impact: none today; the exclusion hides only that one escaped test
  script. Declined: the orchestrator directed a file exclusion for this file, and removing
  `hthe` is outside this task. The orchestrator may overturn this and schedule the swap.

---

## Task 244 — Double-Click Word Characters (v0.13.4; activated 2026-12-23)

**Goal.** A double-click selects what kitty selects: a run of Unicode letters and numbers plus
the characters of a configurable set, so a path or a URL selects whole. Promoted from
`FUTURE_PLANS.md` B.56 (cleanup entry 221.C1) by the maintainer on 2026-12-23.

**Before.** `TChar::is_selection_word_char` (`freminal-common/src/buffer_states/tchar.rs`)
counted ASCII letters, digits and `_`, and every non-ASCII grapheme, as word characters, with
no configuration. Since Task 221 both walks call it: the GUI's walk inside the snapshot window
(`freminal/src/gui/selection_unit.rs`) and the buffer's whole-word walk
(`freminal-buffer/src/buffer/selection_unit.rs`, `Buffer::resolve_word_around`), so they must
keep agreeing.

### Rulings (Task 244)

- **R244.1 (maintainer, 2026-12-23): follow kitty's model.** A double-click word is a run of
  alphanumerics plus the characters of a configurable set, default kitty's
  `select_by_word_characters` default `@-./_~?&=%+#` (confirmed in kitty's
  `kitty/options/definition.py`). New key `[selection] word_characters` with a Settings entry.
  Clean room: kitty's docs and options first, its code only as a tie-breaker.
- **R244.2 (maintainer, 2026-12-23): follow kitty exactly for non-ASCII.** Evidence: kitty's
  option text says "any character that is marked as an alphanumeric character in the Unicode
  database will be matched", and its generator (`gen/wcwidth.py`) defines that as General
  Category L or N, tested on the cell's first code point (`screen.c`,
  `is_char_ok_for_word_extension`). freminal counted every non-ASCII grapheme, so box drawing,
  emoji, dashes and CJK punctuation joined words. Ruling: a word character is in the configured
  set or is a Unicode L/N code point, tested on the cell's first code point; a generated
  letter-or-number table through `cargo xtask unicode-tables` from the vendored UCD, at the
  version the existing tables use; a cluster cell looks its first code point up through the
  `ClusterTable`.
- **R244.3 (maintainer, 2026-12-23): include `:` before `//`.** Evidence: kitty's code (not its
  docs) also counts `:` as a word character when the next two cells of the same line are `/`,
  so `https://host/path` selects whole (`is_char_ok_for_word_extension`, "pass : from :// so
  that common URLs are matched"). B.56 said `https://` breaks the word; that was wrong.
- **R244.4 (maintainer, 2026-12-23): add `[selection] word_characters_forward`.** Kitty's
  `select_by_word_characters_forward`: "Characters considered part of a word when extending the
  selection forward on double clicking … If empty (default) `select_by_word_characters` will be
  used for both directions." Its code is the tie-breaker for which cells are "forward": the
  cells right of the clicked cell and the rows a word continues down into use the forward set;
  the clicked cell itself, the cells left of it and the rows above use the main set; a
  non-empty forward set replaces the main set (it is not added to it). Letters and numbers
  count in both directions. A full config option with a Settings entry.
- **R244.5 (maintainer, 2026-12-23): keep freminal's behaviour on a non-word cell.** A
  double-click on a non-word cell selects that one cell (R221.7). Kitty selects nothing there.

### Design (Task 244)

- **One rule, one type.** A new module `freminal-common/src/buffer_states/word_characters.rs`
  holds `WordCharacterSet` (one set: the configured text, an ASCII bitmap and the sorted
  non-ASCII characters; serialised as a TOML string; capped at
  `WordCharacterSet::MAX_CHARACTERS` distinct characters, duplicates and control characters
  dropped) and `WordCharacters` (the main and forward sets, with precomputed per-direction ASCII
  bitmaps that include the letters and digits). Both config keys have type `WordCharacterSet`.
  The predicate is one method family on `WordCharacters`, used by both walks: the per-cell
  decision, the `://` rule with its two cells of lookahead, and a streaming adapter for the
  buffer's per-row walks that holds back at most two cells after a candidate `:`.
- **Transport (approved by the orchestrator, 2026-12-23).** The buffer keeps the rule as an
  `Arc<WordCharacters>`. A pane gets it at start through `PtyTabInitialState` (the same seed
  path `AutoDetectUrls` uses), and on Settings Apply or config reload through a new
  `InputEvent::WordCharactersChange(Arc<WordCharacters>)`. Refinement by the task lead: the
  snapshot carries the buffer's `Arc` (`TerminalSnapshot::word_characters`), and the GUI walk
  reads it from there instead of from its own config, so both walks use the same set even while
  an Apply is in flight. The event is classified `Repaint` (it changes a field the snapshot
  publishes) and `Keep` (not typing), and touches no scrollback. No crate-direction change:
  the type lives in `freminal-common`.
- **Not a visual preview.** The keys change no pixel, so they are not part of `VisualPreview`;
  they apply on Apply like `auto_detect_urls`.

### Subtasks (Task 244)

- **244.1 — Letter-or-number table.** The generator in `xtask/src/unicode_tables.rs` emits a
  sixth table, `LETTER_OR_NUMBER` (General Category L or N, every subcategory, from the vendored
  `DerivedGeneralCategory.txt`, Unicode 17.0.0; no new data file), and
  `unicode_cells::is_letter_or_number(char)` reads it. Tests: generator unit tests, real-data
  size counts, spot checks, the drift test.
- **244.2 — The word-character rule.** `word_characters.rs` as designed and
  `TChar::first_char_with`; no config key yet. Tests: the rule per default character, custom
  and empty sets, the forward set, `://`, non-ASCII letters, numbers and symbols, clusters, the
  streaming adapter against the indexed decision, the cap and serde.
- **244.3 — Both walks use the rule.** The buffer field and setter, the snapshot field, the
  input event and its handling and classifications, the pane seed (the default rule until
  244.4), both walks, and `TChar::is_selection_word_char` removed. Tests: both walks agree for
  every default character, a custom set, an empty set, a forward set and `://`, including words
  that continue over a soft wrap; the event reaches the buffer and the snapshot.
- **244.4 — The config keys and their Settings entries.** `[selection] word_characters` and
  `word_characters_forward` wired per `freminal-config-options` (`config_example.toml`, the
  home-manager module, the `config_reference` rows at `V0_13_4`), the pane seed and the
  Apply/reload broadcast from the config, and two text fields in the UI tab's selection group.
  Tests: the load path and partial merge, and the Settings Apply and reload round trip. The
  keys land together with what makes them work, so no commit has a key that does nothing.
- **244.5 — Changelog, benchmarks, B.56.** The changelog fragment, the callgrind comparison
  against `main` (below), and B.56 replaced by a pointer here.

### Done notes (Task 244)

- **244.1** done (`12b2abe9`). `LETTER_OR_NUMBER` selects the explicit `DerivedGeneralCategory`
  lines whose value starts with `L` or `N` (a prefix test, which is kitty's "top-level
  category" rule and keeps the two-letter subcategory names, one of which the spelling hooks
  reject, out of the source): 147,596 code points in 778 ranges, pinned.
- **244.2** done (`946d6dcd`). `WordCharacterSet`, `WordScan`, `WordCharacters` and the
  streaming `WordFlags` (it holds back only a candidate `:` and one `/`; the third cell decides
  the colon without being stored), and `TChar::first_char_with`.
- **244.3** done (`d1ed490b`). Both walks apply the rule with kitty's directions; the snapshot
  carries the buffer's `Arc`; `InputEvent::WordCharactersChange` is classified `Repaint`, `Keep`
  and `Untouched`; `TChar::is_selection_word_char` is gone. Two existing tests used `-` as a
  delimiter, which is now a default word character, and use `,` instead. Benchmark gate
  (callgrind Ir, one `--test` iteration, against `f9357e1d` built from a `git archive` export
  with its own target directory):

  | Bench (toggle)                                              | Base        | Head        | Change  |
  | ----------------------------------------------------------- | ----------- | ----------- | ------- |
  | `resolve_word_mid` (`resolve_selection_unit`)               | 75,837,072  | 77,230,333  | +1.84 % |
  | `resolve_line_mid` (`resolve_selection_unit`)               | 78,804      | 78,804      | 0.00 %  |
  | every `snapshot` bench (`TerminalEmulator::build_snapshot`) | 776,694,721 | 776,545,432 | −0.02 % |
  | every `flatten` bench (`*flatten*`)                         | 104,652,183 | 104,628,095 | −0.02 % |

  The first version was +51.6 % on `resolve_word_mid`: the streaming adapter's `push` and its
  callback were not inlined, so each of the 800,000 cells paid calls and copies of the row
  entry. The fix splits it into an inline `WordFlags::settled` (one bitmap test for an ASCII
  cell, using the direction's table chosen once per row) and a cold `push_held`, called
  directly from the walk's per-entry closure. The remaining +1.84 % is the per-direction table
  in place of a fixed predicate.
- **244.4** done (`7b7baaed`). Both keys, `SelectionConfig::word_characters()`, the pane seed at
  all five spawn sites, the Apply/reload broadcast (one shared `Arc`, only when a key changed)
  and the two Settings boxes. The boxes keep the text as typed and resynchronise from the draft
  only when the draft differs from the set they last produced, so nothing is normalised per
  frame. Four `selection_policy.rs` test literals gained `..SelectionConfig::default()` to
  compile. `nix/nixos-module.nix` mirrors no per-key settings, so it is unchanged. No page
  under `docs/` describes double-click selection; the keys reach users through the generated
  configuration reference (`cargo xtask site-data` exports both with descriptions and
  defaults).
- **244.5** done. The changelog fragment (`double-click-word-characters.toml`, `changed`,
  `selection`) landed with 244.4; the benchmark table is under 244.3; B.56 points here.

### Final review (Task 244)

The reviewer found two blocking issues, four should-fix and six nits. All are fixed in the review-fix commit
except R12, which is resolved when the branch is merged.

- **R1 (blocking).** The PTY-thread whole-word request probed the word's left end, so the
  buffer decided the cells between it and the click with the forward rule. With a forward
  set, the settled answer shrank the GUI's selection. Fixed: the probe is now the clicked
  cell, and drag widening uses the same probe. The regression test resolves the buffer at
  the cell `ask` returns; it failed before the fix.
- **R2 (blocking).** `cargo xtask check-docs` failed on intra-doc links in the
  `word_characters` module docs. Fixed with full-path links.
- **R3.** A `Break` inside `WordFlags`' release left the held `/` for the next push. Both
  slots are now taken before emitting. The test fails against the old code.
- **R4.** The plan bookkeeping is done: Done notes, and 221.C1's status points here.
- **R5.** The gap agreement cases also run under main `""` with forward `-`, and under a set
  that contains a space.
- **R6.** Opening the Settings window, a reload and a defaults restore now refill both boxes
  with the saved, normalised set. An over-cap box shows a note. Edits use
  `WordCharacterSet::new_counting`, which does not log, so only config load warns.
- **R7.** `SelectionConfig::word_characters()` is renamed `word_rule()`.
- **R8.** Tests check that the schema descriptions and `config_example.toml` state the real
  limit.
- **R9–R11.** Fixed the field order in the `Tables` literal, moved the test-module `use`
  lines to the top, and made one `emulator_with` helper.
- **R12.** The branch base is behind `main`, so the `MASTER_PLAN.md` and
  `PLAN_VERSION_130.md` tables will conflict. The orchestrator resolves this at merge; the
  branch changes none of the rows `main` changed.

After the fixes, `resolve_word_mid` is at +1.37 % (76,105,140 → 77,147,833 Ir).

### Cleanup entries (Task 244)

Every finding in the task itself was fixed in the task. The entries below were found by CI on
PR #722.

- **244.C1 — Rust 1.101 clippy fails `main` on the stable toolchain.** Found by the
  `Check * stable` jobs on PR #722: CI's stable toolchain moved to 1.101 while the dev shell's
  `flake.lock` still resolves 1.100.1, and 1.101's new `clippy::new_instead_of_clear` rejects
  three reassignments of a moved-from `Vec` in the reflow (`resize_and_alt.rs`). Pre-existing
  code, so every pull request failed. `.clear()`, the lint's suggestion, cannot apply to a
  moved-from value; the fix moves out with `std::mem::take`, which leaves the same empty,
  unallocated `Vec` as before. CI stopped at the first failing crate, so the rest of the
  workspace was checked with the 1.102 beta clippy (1.101 is not yet in rust-overlay), which
  also flagged `unnecessary_to_owned`, `assert_is_empty`, `unnecessary_lazy_evaluations`,
  `or_fun_call`, `empty_line_after_doc_comments`, `doc_markdown` and `ifs_as_logical_ops`;
  all are fixed, each an identical-result rewrite, and only `placement.rs` and `interface.rs`
  outside tests. The deliberate buffer releases in the ANSI parsers, the chunk assembler and
  the multi-cursor store (`= Vec::new()` to free a capped buffer) are not flagged and are
  unchanged. Rustdoc also changed: 1.101 resolves a module's intra-doc links inside the module
  even when the module also has an outer `///` comment on its `pub mod` line, where 1.100
  resolved them from the parent, so `check-docs` failed with `redundant_explicit_links` on
  the full-path self-links in five modules (`cluster_table`, `kitty_clipboard`,
  `word_characters`, `xtsave`, `config_reference`). No single link form satisfies both
  versions while a module has docs in both places, so each module's one-line outer summary
  moved to the top of its own `//!` block (the rendered text is unchanged) and its self-links
  are now short. Verified: clippy `-D warnings` and `cargo doc` with `-D warnings` clean on
  1.100.1 and on 1.102 beta, and the stable CI jobs. Status: fixed in this task.
- **244.C2 — The example-config limit test fails on Windows.** Found by `Test windows-latest`
  on PR #722: `the_example_config_states_the_word_character_size_limit` split
  `config_example.toml` on `"\n[selection]\n"`, which a CRLF checkout never contains. Fix:
  normalise CRLF to LF before searching. Verified by the Windows CI job. Status: fixed in this
  task.
- **244.C3 — `WordCharacterSet::new_counting` counted repeats of rejected characters.**
  Found by CodeRabbit on PR #722. Once the set was full, every occurrence of a rejected
  character counted, so 256 distinct characters followed by `→→` reported 2 dropped instead
  of 1, and the Settings note and the load warning over-stated what was lost. Fix: rejected
  ASCII is tracked in a second bitmap; rejected non-ASCII goes in a sorted list capped at
  `MAX_TRACKED_REJECTED` (`4 * MAX_CHARACTERS`, 1024), so hostile input cannot grow it.
  Past that bound each further untracked character is counted without being remembered,
  and the docs say so. Verified by tests: a repeated reject counts once, repeated kept
  characters count zero, mixed ASCII and non-ASCII rejects give the distinct count, and
  input past the bound stays bounded. Status: fixed in this task.
- **244.C4 — The streaming word adapter carried membership as a `bool`.** Found by
  CodeRabbit on PR #722, against `freminal-state-representation`. `WordFlags`' emit callback
  and `settled` passed `bool` / `Option<bool>`. Fix: a `WordMembership { Word, Boundary }`
  enum in the callback type and in `start`, `release_undecided`, `push`, `settled`,
  `push_held` and `finish`, and in the buffer walk's two closures. `is_word_char`,
  `is_word_at`, `contains` and `is_empty` stay `bool`: they are plain predicates that never
  cross the streaming interface. The GUI walk uses only those, so it is unchanged.
  Benchmark: callgrind Ir on `resolve_word_mid`, head against `c1be92ae` built the same way
  (profiling profile), interleaved: 76,193,004–76,579,872 before, 75,556,328–75,560,034
  after (−0.8 % to −1.3 %). Status: fixed in this task.

---

## Task 245 — Notification Backend Errors Logged by Kind (v0.13.4; activated 2026-12-23)

**Goal.** `freminal-notify` logs an error from its notification libraries (zbus on Linux/BSD,
`notify-rust` on macOS, `tauri-winrt-notification` on Windows) by its kind, never by its
`Display`, through one helper. A D-Bus error reply carries a name and a description that the
notification daemon chooses, so a daemon that echoed a notification's title or body in either
would put notification text in a freminal log line, against the payload-free-logs rule
(`freminal-trust-boundary`). Promoted from `FUTURE_PLANS.md` B.59 (first recorded as cleanup
entry 241.C3) by the maintainer on 2026-12-23; Lane F. Warn-level log lines a user can read
change (they lose the daemon's description), so the change carries a changelog fragment
(245.C2).

### Rulings (Task 245)

- **R245.1 (maintainer, 2026-12-23).** Log each error's kind (its variant), not its `Display`,
  through one helper. Log a D-Bus error name only when it is on an allowlist of well-known
  names (`org.freedesktop.DBus.Error.*`, plus any `org.freedesktop.Notifications.*` names the
  Desktop Notifications specification defines); log a fixed fallback for any other name. Keep
  the daemon's description, capped to a fixed length. The loss of diagnostic detail is
  accepted. The description cap is **superseded by R245.2**, and the allowlist's shape is
  settled by R245.3.
- **R245.2 (maintainer, 2026-12-23): option (b), the description's length only.** The task
  lead's evidence was that a cap bounds how much text is logged, not what it is: a daemon that
  echoed a title would still put its first N characters in the log, which is exactly the case
  B.59 is about, so a capped description does not meet the rule that notification text "is
  logged as a length or a failure kind". The daemon sources read on 2026-12-23:
  - mako (`dbus/xdg.c`) fails every method with an errno, which sd-bus turns into an
    `org.freedesktop.DBus.Error.*` reply carrying the OS error text: no notification content.
  - dunst (`src/dbus.c`) fails `Notify` with the fixed text "Cannot decode notification!" under
    the name `org.freedesktop.Notifications.Error`, which no specification defines. Its own
    control methods put the caller's argument into the description (`There is no rule named
    "%s"`), so echoing caller input in a description is a pattern real daemons use.
  - GNOME Shell (GJS) returns a JavaScript exception from a method handler as an
    `org.gnome.gjs.JSError.*` reply whose description is the exception message, which can
    quote values (from the task lead's knowledge of GJS, not read in source).

  No daemon is known to echo notification text from `Notify` today, but nothing stops one.
  The options put to the maintainer were (a) the cap as R245.1 said, as a documented exception
  to `freminal-trust-boundary`; (b) the length only; (c) the description for bus-driver errors
  only, which zbus cannot tell apart for its `FDO` errors. Ruled (b): the helper logs the
  error kind, the allowlisted name or the fixed fallback, and the description's length.
- **R245.3 (maintainer, 2026-12-23): the allowlist is an exact list.** Only the names the
  D-Bus specification defines, which is the set zbus 6.8's `fdo::Error` maps (48 names under
  `org.freedesktop.DBus.Error.`, the `Spawn.*` ones included). No prefix match: with one, a
  daemon could choose `org.freedesktop.DBus.Error.SecretTitle`. The Desktop Notifications
  Specification (version 1.3, 2024-08-18, section 9 "D-Bus Protocol") defines no error names;
  for `CloseNotification` it says only that "an empty D-Bus Error message is sent back". So
  the allowlist holds no `org.freedesktop.Notifications.*` name, and dunst's
  `org.freedesktop.Notifications.Error` logs the fixed fallback.
- **R245.4 (orchestrator, 2026-12-23): the notification libraries' own log records are
  capped.** The same rule, notification text in the log at any level, covers what the
  libraries log themselves through `tracing-log`. Fixed in this task (245.C6) rather than
  scheduled: the log filter caps their records at a level that cannot carry a notification,
  under any `RUST_LOG` and with `--show-all-debug`.
- **R245.5 (orchestrator, 2026-12-24): the end-to-end log tests are done in this task.** Both
  PR #719 review threads asked for them. Deferring them had been only about avoiding a new
  dependency, and a dev-dependency is acceptable for a trust-boundary regression test. They
  are 245.C7 and 245.C8, and the `FUTURE_PLANS.md` entry that held them is removed.

### Audit (Task 245)

Every log call in `freminal-notify` that formats an error was read (2026-12-23, `f9357e1d`).
The audit scope was approved by the orchestrator on 2026-12-23.

- **Changed: notification-library errors.** `linux/mod.rs` (the service failing to start or
  reconnect, which logs `StartError`; closing a connection; `Notify`; closing a replaced
  notification; `CloseNotification`; `GetCapabilities`; `GetNameOwner`), `linux/pump.rs` (the
  signal stream failing, which B.59 did not list), `linux/plain.rs` (a plain `Notify`),
  `plain_worker.rs` (the Windows and macOS plain show) and `untracked.rs` (the macOS and
  Windows OSC 99 show).
- **macOS.** `notify_rust::Error` keeps its kind private, so the helper logs a fixed kind.
  `notify-rust`'s macOS `show()` does not fail in practice (the send happens when the handle
  drops, and its error is discarded there).
- **Windows.** `tauri_winrt_notification::Error` is `Os` (a Windows API error, logged as its
  HRESULT) or `Io` (logged as its `std::io::ErrorKind` and OS error code).
- **Unchanged, with reasons.** `std::io::Error` from spawning a thread (`linux/mod.rs`,
  `plain_worker.rs`, `untracked.rs`, `icons/lookup.rs`): its text is the OS error message. The
  icon temp-file sites (`icons/tempfiles.rs`, `untracked.rs`): the paths are freminal's own
  temp directories and the error is an OS file error. The crossbeam send error in
  `linux/mod.rs`'s `EventSink::emit`: its text is fixed. The Windows icon path that cannot be a
  toast image source (`untracked.rs`): a temp file freminal wrote. None of these carries text
  that a daemon or a program in the terminal chose.

### Subtasks (Task 245)

- **245.1 — Plan bookkeeping and rulings.** Task rows in `MASTER_PLAN.md`,
  `PLAN_VERSION_130.md` and this document; this section; B.59 replaced by a pointer here.
  **Done** (2026-12-23).
- **245.2 — The helper and its callers.** A new module `freminal-notify/src/error_log.rs`
  holds `LoggedError`, a `Display` value made only of fixed text and numbers: the error's
  kind and, per kind, a well-known D-Bus error name or the fixed fallback, a description's or
  message's length in bytes, a `std::io::ErrorKind` and OS error code, or an HRESULT. Its
  constructors: one per zbus error (an `FDO` error under its name, an `fdo::Error::ZBus`
  through the error it wraps, a `MethodError` or `DBus` error under its name when that is on
  the allowlist), one for a `std::io::Error`, one for a Windows notification error, and a fixed
  kind for `notify-rust`. Every changed site logs through it; `StartError` gains `for_log()`
  and its `Display` no longer prints its source. Verification: a unit test per helper arm
  (each error kind, an allowlisted name, a non-allowlisted name, dunst's name, a prefix-only
  name, a long description logged as its length), a test that every allowlisted name arrives
  from zbus as an `FDO` error and that every `fdo::Error` variant's name is on the list, none
  needing a D-Bus daemon; `cargo xtask test`, clippy, `check-windows`. **Done** (2026-12-23):
  review sent back an inaccurate module doc and inconsistent imports, both fixed. The
  macOS-only lines (a fixed kind) are not compiled by any gate, because `check-macos` excludes
  `freminal-notify`; they were checked by reading against `notify-rust` 4.19.1.

### Cleanup entries (Task 245)

- **245.C1 — Library logging can still carry notification text (final review R2).** Found by
  the final review of the branch: `tracing-subscriber`'s default `tracing-log` feature
  forwards the `log` crate into freminal's log (`freminal/src/main.rs`), and on macOS
  `notify-rust` 4.19.1 logs the whole notification, title and body, at `log::trace!` when its
  handle drops (`macos/nsusernotifications.rs`). It shows under `RUST_LOG=trace` or
  `--show-all-debug`. First scheduled to `FUTURE_PLANS.md`; pulled into this task by R245.4.
  Status: fixed in this task as 245.C6.
- **245.C2 — The change is user-visible in the log (final review R1).** The goal first said
  no user-visible change and no fragment; warn-level lines such as `OSC 99: Notify failed:`
  lose the daemon's description, and `freminal-changelog` says to write the fragment when in
  doubt. Fix: `changelog.d/notification-errors-by-kind.toml` (`kind = "changed"`,
  `area = "notifications"`). Status: fixed in this task.
- **245.C3 — Review test gaps and a field name (final review R3, R6, R8).** `LoggedError::winrt`
  had no test; only three of the kind-only zbus arms were tested; `Detail::Io`'s field
  `kind` read like `LoggedError::kind`. Fix: a Windows-only test of `winrt`, a test over every
  kind-only arm (all 25), and the field renamed `io_kind`. The Windows test covers the `Io`
  arm; the `Os` arm needs a `windows::core::Error`, which `freminal-notify` does not depend on
  and `tauri-winrt-notification` does not re-export, so its formatting is pinned by the
  `hresult` test. The Windows test is compiled locally by `check-windows` (`--workspace
  --all-targets`) and runs on Windows CI. Status: fixed in this task.
- **245.C4 — No test guards the log calls themselves (final review R7).** The tests pin
  `LoggedError` and `StartError`, but nothing fails if a later change logs `{e}` again at one
  of the changed sites. A log-capture test needs `tracing-subscriber` (or a capture layer) as
  a `freminal-notify` dev-dependency and the fake daemon answering with an error that holds a
  marker. First scheduled to `FUTURE_PLANS.md`; pulled into this task by R245.5. Status: fixed
  in this task as 245.C7.
- **245.C5 — The dependency column disagreed (final review R5).** `MASTER_PLAN.md` gave
  "Task 241 (B.59)" where the version plans give none; B.59 is the task's origin, not a
  dependency. Fix: "None". Status: fixed in this task.
- **245.C6 — The notification libraries' own records are capped (R245.4, from 245.C1).** What
  they log, read in source on 2026-12-23:
  - `notify-rust` 4.19.1 is built on macOS only, with no features. It logs at trace the whole
    notification when its handle drops and the system's response. Its one warn record is
    fixed text, and its `error!` calls are behind `preview-macos-un`, which is off.
  - `mac-notification-sys` 0.6.16 logs at trace and debug only, including the response,
    which can carry an action button's label.
  - zbus prints messages through `Message`'s `Debug`, which shows the body's signature, not
    its contents. So zbus keeps its existing silencer, unchanged.
  - `tracing-log` 0.2 checks a forwarded record with its real `log` target
    (`notify_rust::macos::…`) before dispatching it, so a metadata-target filter sees it.

  Fix: `freminal/src/notification_log_cap.rs` holds `notification_library_cap()`. It is a
  per-layer filter that drops `notify_rust` and `mac_notification_sys` records (and their
  submodules') below warn. `freminal/src/main.rs` combines it with both layers' `EnvFilter`s
  in every branch. The framework silencers stay as they were: noise controls that
  `--show-all-debug` lifts. The cap is deliberately different, a trust-boundary rule that is
  never lifted. It is a separate filter rather than an `EnvFilter` directive, because a
  `RUST_LOG` directive with a more specific target (`notify_rust::macos=trace`) would
  override an added `notify_rust=warn`.

  Verification: unit tests of the predicate (both targets bare and with a submodule, every
  level, and a prefix-only target), and two tests that send events through a scoped
  subscriber into an in-memory writer. One uses `EnvFilter::new("trace")`, the other
  `trace,notify_rust::macos=trace`. Both drop the marker, keep the warn record and keep an
  unrelated trace record. The `log` forwarding path itself is not exercised, since neither
  `log` nor `tracing-log` is a dependency of `freminal`; it was checked in the `tracing-log`
  source. Status: fixed in this task.
- **245.C7 — Log-capture tests for the backend call sites (PR #719 review, R245.5).**
  `freminal-notify/src/linux/log_capture_tests.rs` captures the crate's log lines in memory,
  with a `tracing-subscriber` `fmt` layer under a thread-scoped subscriber. It drives each call
  site on the test thread. Capture is per thread, so a line logged on the dispatcher or a pump
  thread would not be seen.

  The fake daemon (`linux/test_rig.rs`) can now refuse a chosen member with an error whose
  name (`org.example.Error.SECRETMARKER`) and description hold a marker. Each test asserts
  exactly one line, holding the fixed message and the kind, and neither marker.

  Sites driven:
  - a plain `Notify` and the OSC 99 `Notify`;
  - closing a replaced notification, and `CloseNotification`;
  - both `GetCapabilities` arms (no daemon, and another error);
  - `GetNameOwner`;
  - the service failing to start, and failing to reconnect (`StartError` through
    `run_dispatcher` and `reconnect`);
  - the signal stream failing (`pump.rs`, fed bytes that are not D-Bus, so its error is
    `IncorrectEndian`, which holds no text).

  Not driven, see 245.C9: the three connection-close failures and `StartError::PumpThread`.
  The macOS and Windows sites call the operating system's notification APIs and run in no
  test. Windows CI compiles them, and runs the Windows-only `winrt` test. macOS CI compiles
  them.

  Mutation check: logging `e` instead of `LoggedError::dbus(&e)` in `show_plain` fails the
  plain test. Dev-dependency: `tracing-subscriber` (workspace 0.3.24, already in the lock
  file) in `freminal-notify`. Status: fixed in this task.
- **245.C8 — A real `log::Record` through `tracing-log` (PR #719 review, R245.5).** Two
  tests in `freminal/src/notification_log_cap.rs` forward real records through
  `tracing_log::format_trace`, under the filter composition `main.rs` builds (a permissive
  `EnvFilter`, `trace` and `trace,notify_rust::macos=trace`, combined with
  `notification_library_cap()`).

  `format_trace` checks `enabled` against the record's own target before dispatching it. So
  the marker record (`notify_rust::macos::nsusernotifications`, trace) is dropped, while a
  fixed warning (`notify_rust::macos`, warn) and an unrelated trace record are kept. This
  fails if the check moves to `event_enabled` or keys on the bridged event's `log` target.
  Removing the cap fails all four cap tests.

  Dev-dependencies: `log` (workspace 0.4.35) and `tracing-log` (workspace 0.2.0), both
  already in the lock file, in `freminal`. Status: fixed in this task.
- **245.C9 — Three close failures and `StartError::PumpThread` are not driven by a test.**
  - The connection-close failures: in `connect_and_subscribe` after a pump-spawn failure,
    and the two in `serve`.
  - `StartError::PumpThread`.

  zbus's `Connection::close` (a unix `shutdown`) returned `Ok` in every attempt, and a
  pump-thread spawn failure cannot be forced. Reaching these sites needs a test-only seam in
  production code (an injectable close or spawn).

  They log through the same `LoggedError::dbus` and `LoggedError::io` calls that the driven
  sites and the unit tests cover. `StartError::for_log` has its own unit test.

  The same holds for the macOS and Windows show-failure branches (`plain_worker.rs`,
  `untracked.rs`), raised in the PR #719 review: macOS logs a fixed kind with no error data,
  and Windows logs only `LoggedError::winrt`, whose format the `hresult` and `winrt` tests pin.

  Status: closed with no change (orchestrator, 2026-12-24): a production seam only for log
  coverage of identical calls costs more than it protects.

- **245.C10 — macOS-only clippy failure in the OSC 99 show path.** Found by CI (`Check macos-latest
  stable`) on PR #719: `show_on_platform` in `untracked.rs` matched `Ok`/`Err(_)` on the macOS
  `show()` result, which `clippy::single_match_else` rejects. Local gates cannot catch it:
  `check-macos` excludes `freminal-notify` and the default dev shell has no macOS target. Fix:
  `if let Ok(handle) … else`. Verified by the macOS CI job. Status: fixed in this task.

---

## Task 248 — File-Transfer Symlink mtime Panic (v0.13.4; activated 2026-12-23)

**Goal.** A kitty file transfer (OSC 5113) whose symlink carries an extreme `mod=` value no
longer panics the PTY thread. The modification time is handed to the system, which clamps or
refuses a value its file system cannot store, and is skipped when the platform's `timespec`
cannot hold it (a 32-bit `time_t`), the same way the regular-file and directory paths already skip a time
`SystemTime` cannot hold. Added and activated by the orchestrator on 2026-12-23, from a CI
fuzz-smoke crash in `file_transfer_session` (PR #715). The bug shipped in v0.13.3.

**Evidence.** `apply_symlink_mtime` in
`freminal-terminal-emulator/src/terminal_handler/file_transfer/fs_metadata.rs` built its
timestamp with `nix::sys::time::TimeSpec::nanoseconds(nanos)`. nix 0.32 asserts that the
floored seconds lie in `±(i64::MAX / 10^9 - 1)` (`sys/time.rs:303`), so a sender-supplied
`mod=` at or beyond about ±9.22 × 10^18 ns panics. The call path is `send.rs` `finish` →
`commit` → `commit.rs` `apply_metadata` → `apply_symlink_mtime`. The 90-byte reproducer
(`crash-8695148c…`) picks `mtime = i64::MAX` for a symlink. Replayed before the fix,
`fuzz-replay` fails in `every_regression_input_passes_every_oracle` with
`TimeSpec out of bounds`.

**Spec.** The kitty file-transfer page says only that a modification time is nanoseconds since
the UNIX epoch and that a file system which cannot store that precision uses the closest
approximation; `-1` means unspecified (already handled by the parser). It says nothing about
out-of-range values, so skipping an unrepresentable time is not a protocol decision: no reply
changes and the session still commits.

**Bookkeeping.** The activation commit also added Task 237, which was missing, to the v0.13.4
Tasks cell of `MASTER_PLAN.md`'s roadmap and to its References line.

### Subtasks (Task 248)

- **248.1 — Checked symlink timestamp, tests and reproducer.** Replace
  `TimeSpec::nanoseconds` with a checked conversion: split `nanos` with
  `div_euclid` / `rem_euclid` by 10^9, convert both parts to the platform `timespec` field
  types with `conv2`, and build the value with the non-panicking `TimeSpec::new`. Gate it on
  `system_time_from_nanos` so the symlink path accepts exactly the times the file and
  directory paths accept. When either step fails, skip `utimensat` and log through `ignored`
  (kind only). Unit tests on the conversion at `i64::MIN`, `i64::MAX`, nix's old bounds on
  each side, zero, and a negative value with a sub-second part (for example
  `-1_500_000_000` → seconds `-2`, nanoseconds `500_000_000`), plus a test that
  `apply_symlink_mtime` on a real symlink with `i64::MAX` and `i64::MIN` returns without
  panicking, and that a representable time is applied to the link and not its target.
  Commit the reproducer as
  `fuzz/regressions/file_transfer_session/symlink-mtime-out-of-timespec-range` in the same
  commit. Changelog fragment (`kind = "fixed"`). Verification: the new tests fail (panic) on
  the old code; `fuzz-replay` fails before and passes after; the full gate list. **Done**
  (2026-12-23): `timespec_from_nanos` in `fs_metadata.rs`; three tests; the extreme-time test
  panicked at nix `time.rs:303` with the old call restored; `fuzz-replay` failed before
  (`TimeSpec out of bounds`) and passes after. The `None` branch is reachable only on a 32-bit
  `time_t`, so it has no test on the 64-bit CI targets. Review fixes (comment, test names, a
  1 s tolerance on the link-time check, changelog wording) in the review-fix commit.
- **248.2 — Fuzz-coverage decision.** Record whether `file_transfer_session` reaches the fix
  and whether it should assert more than "no panic" here. Verification: the decision is
  written below and in the PR description; a 300 s `file_transfer_session` run when CPU
  pressure allows.

  **Decision (2026-12-23).** `file_transfer_session` reaches the fixed path: it builds send
  sessions with symlink entries whose `mod=` is picked from a list that already contains
  `i64::MAX` and `-1`, and drives them through `finish`. That is how the CI smoke found the bug
  within 30 s, and the committed regression input replays it. No new oracle. The
  meaningful invariant here (the session still ends with exactly one terminal status) is
  already asserted by the target's status oracle. An oracle that the link's stored mtime
  equals the request would depend on each file system's timestamp range and precision. The
  spec allows the "closest possible approximation", so such an oracle would be flaky rather
  than a check. The mtime pick list is left unchanged, because changing its length would
  remap every committed seed, regression input and corpus entry. `i64::MIN` and the old nix
  bounds are covered by the unit tests in `fs_metadata.rs`. Run on the fixed branch: 300 s of
  `file_transfer_session` (sandboxed), 19,681 runs at about 65 exec/s, `cov` 11615, `ft`
  47569, no findings. **Done** (2026-12-23).

### Audit (248.1, sender-reachable time and duration constructors)

Searched `freminal-terminal-emulator`, `freminal-buffer`, `freminal-common`, `freminal`,
`freminal-notify`, `freminal-windowing`, `freminal-clipboard` and the vendored crates for
`TimeSpec::` / `TimeVal::`, `Duration::from_secs_f*` / `try_from_secs_f*`, `mul_f*` /
`div_f*`, `Duration::new`, `UNIX_EPOCH +/-`, `SystemTime +/-` and `Instant +`. Outside
tests, the only sender-reachable panicking constructor was the symlink `TimeSpec`. The
others are safe: `system_time_from_nanos` uses `checked_add` / `checked_sub`; `fs_read`'s
`nanos_since_epoch` saturates; graphics-consent, draw-hold and OSC 99 expiry deadlines use
`checked_add`; kitty animation gaps are `u32` milliseconds (`Duration::from_millis` cannot
panic, and they are compared with `saturating_duration_since`); every other `Instant +` adds
a named constant or a clamped repaint delay. One panic reachable from the config file, not
from terminal output, was found and is 248.C1.

### Cleanup entries (Task 248)

- **248.C1 — Infinite command-block duration threshold panics the GUI.** Found by the 248.1
  audit. Surface: `freminal/src/gui/terminal/widget.rs` builds the command-block threshold
  with `Duration::from_secs_f32(duration_threshold_secs.max(0.0))`. TOML accepts `inf` (and
  values above `u64::MAX` seconds overflow too), and `from_secs_f32` panics on both. Impact: a
  config file with `duration_threshold_secs = inf` panics the GUI thread on the first frame
  that draws a command-block gutter. Not reachable from terminal output. Scope: give the
  conversion a home on `CommandBlocksConfig` in `freminal-common` (a method returning the
  threshold as a `Duration`, using `Duration::try_from_secs_f32` on the value clamped at zero,
  with an infinite or too-large value meaning `Duration::MAX`, so no block reaches it) and call
  it from the widget. Verification: unit tests in `freminal-common` for `2.0`, `0.0`,
  negative, NaN, `inf` and `f32::MAX`; the gate list. Scheduled: fixed in this task.
  **Done** (2026-12-23): `CommandBlocksConfig::duration_threshold`; four tests, including
  `inf` parsed from TOML; the old expression panicked on `inf`. The Settings slider is bounded
  to 0–60 s, so only the file could reach it.

---

## Task 252 — Kitty Clipboard Debug Test Fails on Counter Values (v0.13.4; activated 2026-12-24)

**Goal.** `debug_output_of_a_handler_with_an_unfinished_write_shows_no_content` in
`freminal-terminal-emulator/tests/kitty_clipboard.rs` passes whatever the other tests in its
binary have done. Added and activated by the orchestrator on 2026-12-24, from a failed
`freminal` package build in the nixos flake update to `0a2edba3` (nixos PR #3469).

**Evidence.** The test asserted that the pretty `Debug` output of the handler holds no
`"83,\n"`, meaning no pretty-printed byte list of the payload `SECRET…` (S is 83). The handler's
`Debug` output also prints `PlacementsGeneration` and `CommandBlocksGeneration`, whose values
come from process-wide counters (`placement_store.rs`, `command_block_log.rs`) that every
handler built in the same test binary advances. Running the whole binary twenty times printed
values from 0 to 146; the Nix package build, which runs every test in the binary in parallel,
landed on 83. Run alone the test always sees 0, so `cargo xtask test` did not catch it.

**Fix.** Assert on the payload's byte run instead (`83,69,67,82,69,84`, "SECRET") with
whitespace removed, which covers the compact and the pretty layout and cannot be produced by a
lone counter value. The compact `"[83, 69"` check it replaces is covered by the same run. No
production code changes.

### 252 Subtasks

- **252.1 — Assert on the payload's byte run.** Done: the assertion above. Verified by running
  the whole `kitty_clipboard` binary repeatedly and confirming the generation counters still
  vary while the test passes, and that the new check matches the payload in both `Debug`
  layouts.
- **252.C1 — The byte-list prefix check was dropped.** Raised in the PR #720 review: a `Debug`
  output that printed only `[83, 69` would have passed. Fix: also reject `[83,69` in the
  whitespace-free output; a counter prints as `Generation(83,)` and cannot match it. Status:
  fixed in this task.
- **252.C2 — The completion row said "PR pending".** Raised in the same review. Fix: the row
  names PR #720. Status: fixed in this task.

---

## Task 234 — Finish Recordings on Fatal Exits (stub, v0.13.4)

**Goal.** A recording running when freminal leaves through `std::process::exit` gets the same
ending as a normal quit: its open block is written and, where the handles can be released, its
footer too.

**Evidence (cleanup entry 210.C3).** Task 210 finishes recordings after `gui::run` returns and
flushes them from the panic hook. Several fatal paths call `std::process::exit(1)` directly and
skip both:

- the fatal-error window's Exit button (`freminal/src/gui/app_impl.rs`), shown when the shell
  fails to start, which is exactly when a user records a session for a bug report;
- another `app_impl.rs` exit, and the font-manager fatal paths in
  `freminal/src/gui/terminal/widget.rs`.

On those paths the file has no footer and loses up to about two seconds of events.

**Approach (decide at activation).** Either route each path through the normal event-loop exit,
so `normal_run`'s finish runs, or call one shared helper before `exit` that calls
`finish_recordings` (it clears the swap itself), or at least `flush_active_recordings`,
with a short bound. List every `process::exit` in the GUI first.

**Also: tell the user when a recording fails (210.C15).** When a recording writer fails after
the file was created (a header, block or footer write error), freminal only logs it. The
recording toggle still shows recording on, and nothing appears on screen.

- Surface the failure through the recording toast category (`freminal-toast-options`) and turn
  the toggle off.
- Decide at activation how the GUI learns of the failure: a GUI-side poll of the writer's
  outcome, or a message from the writer.

**Depends on.** Task 210 (`finish_recordings`, `flush_active_recordings`). Small, and a
user-visible fix, so it needs a changelog fragment.

Decomposed at activation.

---

## Task 228 — Lib-Only Cross-Platform Check (stub, v0.13.4)

**Goal.** A test-only item reached from non-test library code is caught on the developer's
machine, before the release package build in CI.

**Evidence (cleanup entries 201.C25, 201.C26).** PR #710's macOS Nix package build failed. The
`freminal` lib called `PlainSink::nowhere`, which exists outside `freminal-notify`'s
`test-utils` only on Linux and the BSDs. Nothing local caught it:

- `cargo xtask check-windows` runs clippy with `--all-targets`, which turns on the
  dev-dependency features (`test-utils`) for the lib.
- `cargo xtask check-macos` excludes `freminal` and `freminal-notify`, because
  `mac-notification-sys` needs the Apple SDK.
- The Windows CI job builds tests.

A lib-only check of `freminal` for `x86_64-pc-windows-gnu` reproduced the error. Today the
only gate that combines `test-utils` with a platform condition (`PlainSink::nowhere`) excludes
macOS and Windows alike. So that Windows pass also stands in for macOS, until a gate tells them
apart.

**Scope.**

1. **A lib-only pass in `check-windows`.**
   - Add a second pass to `cargo xtask check-windows`: clippy on the workspace's library
     targets only (`--lib`, not `--all-targets`) for `x86_64-pc-windows-gnu`, through the
     same cross cargo, with `-D warnings`.
   - Without test targets in the build, dev-dependency features stay off, as in a release
     package.
   - Decide at activation whether it is `--workspace --lib` or `-p freminal --lib` (the
     package CI builds), and whether a matching pass belongs in CI.
   - Update `check_windows`'s doc comment and the `agents.md` command table.
2. **The `rsync.rs` dead items (201.C26).**
   - That build warns that `UNKNOWN_SIZE_BLOCK_SIZE` and `default_block_size` in
     `freminal-terminal-emulator/src/terminal_handler/file_transfer/rsync.rs` are never used.
   - Find why no Windows non-test caller reaches them. Gate them with their callers, or
     remove them if they are dead everywhere outside tests. No `#[allow(dead_code)]`.
   - This must land before or with item 1, or the new pass fails at once.
3. **Skill line, for the maintainer to apply** (lanes do not edit skills). Proposed addition
   to `freminal-windows-crosscheck`, under what the gate catches:

   > `check-windows` also runs a lib-only pass with dev-dependency features off, the way a
   > release package builds. It catches non-test library code that reaches an item that
   > exists only under a crate's `test-utils` feature or under `cfg(test)` on some
   > platforms, which the `--all-targets` pass hides because test targets turn those
   > features on. It is also the only local check of `freminal`'s library code with
   > non-Linux cfgs, since `check-macos` excludes `freminal`.

**Out of scope.** Building `freminal-notify` or `freminal` for macOS from Linux (that needs the
Apple SDK).

**Depends on.** Task 201 (201.C25 found it). Small; no user-visible change, so no changelog
fragment.

Decomposed at activation.

---

## Task 247 — Seeded Random Source for the Clipboard Fuzz Harness (v0.13.4; activated 2026-12-23)

**Goal.** An input to the `kitty_clipboard_session` fuzz target that contains a paste event
replays byte-identically, so a nightly finding that involves a paste event reproduces, and a
replay that passes shows the bug is fixed. Promoted from `FUTURE_PLANS.md` B.69 (cleanup entry
241.C8) by the maintainer on 2026-12-23. No user-visible change, so no changelog fragment (the
PR takes the `no-changelog` label).

**Ruling R247.1 (maintainer, 2026-12-23).**

- The emulator's paste-password source
  (`freminal-terminal-emulator/src/terminal_handler/kitty_paste_event.rs`) becomes injectable
  behind the `test-utils` feature only.
- Release builds keep the OS random source with no behaviour change, and the injectable seam
  is not reachable without `test-utils`.
- `kitty_clipboard_session` uses a seeded source derived deterministically from the fuzz
  input.

### 247 — Findings (2026-12-23, against `f9357e1d`)

- **What the spec asks of the password.** The kitty clipboard specification ("Allowing
  terminal applications to respond to paste events") says the terminal *should* send a one
  time password with the listing, as the `pw` key, base64 encoded. It says nothing about how
  the password is generated. freminal's own rules (the module documentation of
  `kitty_paste_event.rs`) add that it is 16 bytes from the OS random source, single use,
  scoped to its location, short lived and compared in constant time, and that no event is sent
  when the random source fails. The release path keeps all of that; the seeded source exists
  only with `test-utils` and is only used by the fuzz harness and tests.
- **Where the source is used.** Two call sites take the OS source: `handle_kitty_paste_event`
  (a `GuiReply::KittyPasteEvent`) and `release_held_kitty_paste_event` (a paste event held
  while a read reply streamed). Both already go through a `fill` parameter that the unit tests
  pin; only the two public-facing entry points name `system_random`.
- **Where the source can live.** `PasteTokens` (one per pane, inside
  `KittyClipboardReads`) is created once with the handler and never replaced: RIS, DECSTR and
  `?5522 l` call `PasteTokens::clear`, which empties the live passwords and the held event. A
  source stored there survives a reset, so a seeded harness stays seeded after an `Op::Ris`.
- **How the harness reaches it.** The harness drives `TerminalEmulator` and already reaches
  `emulator.internal.handler`; a paste event enters through `write_gui_reply`. The fuzz crate
  enables the emulator's `test-utils`, so a `test-utils` method on `TerminalHandler` is
  reachable from it and from nowhere in a release build.
- **Seeds and regressions.** No committed input depends on a particular password: the harness
  reads the issued password back from the written packets (`Ledger::latest_password`). The
  existing seeds and regressions keep passing whatever the seed.

### 247 — Subtasks

#### 247.1 — An injectable paste-password source behind `test-utils`

**Done (2026-12-23).** The seeded state is an `AtomicU64`, so `PasteTokens` stays `Send + Sync`
in every feature set (lead review; a `Cell` made it `!Sync` only under `test-utils`). Seed 0
pins `r80dezmoIOL0Zbmhap54bg==`. A lib-only build and clippy without dev-dependency features
are clean, and `cargo tree -e normal,features -p freminal` shows no `test-utils` on the
emulator.

- **Scope.** `freminal-terminal-emulator/src/terminal_handler/kitty_paste_event.rs` only.
- **Change.**
  - A domain enum `PasteRandomSource` with a `System` variant (the OS source, the default)
    and, only under `#[cfg(feature = "test-utils")]`, a `Seeded` variant holding a small
    deterministic generator (SplitMix64, no new dependency). Drawing from `Seeded` never fails
    and advances its state, so successive passwords differ.
  - `PasteTokens` holds the source; `PasteTokens::clear` leaves it alone.
  - `handle_kitty_paste_event` and `release_held_kitty_paste_event` draw from the stored
    source instead of naming `system_random`.
  - `TerminalHandler::seed_paste_passwords(&mut self, seed: u64)`, public and only under
    `test-utils`, switches the pane to the seeded source.
  - `Debug` for `PasteTokens` still shows only the count.
- **Tests.** A new handler and `PasteTokens::default()` use `System`; the same seed gives the
  same password twice on two handlers, and a pinned password for a pinned seed; successive
  seeded passwords differ; the seed survives RIS; the existing pinned-source tests still pass.
- **Verification.** `cargo xtask test`; clippy `-D warnings`; and, with dev-dependency
  features off, `cargo check -p freminal-terminal-emulator --lib`,
  `cargo clippy -p freminal-terminal-emulator --lib -- -D warnings` and
  `cargo tree -e normal,features -p freminal` showing no `test-utils` on the emulator.

#### 247.2 — The harness seeds its passwords from the fuzz input

**Done (2026-12-23).** `Session::run_input` (decode, seed from `paste_seed`, run) is the one
path the fuzz target and the library tests that replay committed seeds and regressions share
(lead review: those tests used the fixed default seed, so a paste-event regression would have
replayed under a different password than in the target). A committed paste seed replays to
identical written bytes twice; seed 7 with the test ops pins `2iEeamY703MRqr7Lhr7aPw==`.
Fuzzing: `kitty_clipboard_session` itself is the reaching target; 120 s smoke, 17,045 runs,
cov 7270, ft 35223, about 154 exec/s, no findings; after the `run_input` change a 60 s run
reached cov 7498, ft 36282, 235 exec/s, no findings.

- **Scope.** `fuzz/src/kitty_clipboard_session/` (`mod.rs`, `ops.rs`, `session.rs`),
  `fuzz/fuzz_targets/kitty_clipboard_session.rs`, `fuzz/README.md`.
- **Change.**
  - `paste_seed(data: &[u8]) -> u64`: FNV-1a over the whole fuzz input.
  - `Session::with_paste_seed(seed)` seeds the emulator; `Session::new()` uses a fixed seed,
    so no harness path draws from the OS source.
  - `Session::run_input(data)` decodes the input, seeds from `paste_seed(data)` and runs it;
    the fuzz target and the library tests that replay committed inputs both call it.
  - `fuzz/README.md` says the target replays byte-identically, paste events included.
- **Tests.** The same ops with a paste event and a password read, run twice in one process,
  write the same bytes; a pinned password for a pinned input proves the value does not change
  between processes; `paste_seed` is pinned for a fixed input.
- **Verification.** The fuzz crate's tests (through `cargo xtask fuzz-replay`) and a short
  `cargo xtask fuzz kitty_clipboard_session --time 120` smoke.

#### 247.3 — Final-review fixes (247.C1–247.C6)

- **Scope.** `kitty_paste_event.rs` (C1, C2, C3, C5) and
  `fuzz/src/kitty_clipboard_session/session.rs` (C6).
- **Change and tests.** As each cleanup entry below describes.
- **Verification.** `cargo xtask test`, clippy, fmt, the lib-only clippy, `fuzz-replay`.

### 247 — Cleanup entries

All six are findings of the final branch review (2026-12-23).

- **247.C1 — The source was taken out of the pane for a whole paste-event call (R1).** Both
  entry points swapped the source out with `std::mem::take`, so `System` stood in while
  `send_kitty_paste_event` pumped the paced replies. A held paste event released inside that
  pump would have drawn from the OS source, breaking replay in the harness. An unwritten
  invariant (nothing is held while no stream runs) kept it from happening. Fix: the draw reads
  the pane's source in place at the draw point (`fill` takes `&PasteRandomSource`), with no
  take and restore. Status: fixed (247.3).
- **247.C2 — No test of the held-and-released paste event with a seed (R2).** Fix: a seeded
  test holds a paste event behind a read reply, releases it through the production path, and
  checks the first and then the second draw. Status: fixed (247.3).
- **247.C3 — `?5522 l` not covered by the seed-survives tests (R3).** Fix: the test turns
  the mode off and on through the mode handler. Status: fixed (247.3).
- **247.C4 — The 247.2 contract named `with_paste_seed` for the target (R4).** Fix: the
  bullet names `Session::run_input`. Status: fixed in the docs.
- **247.C5 — The `SeededPasteRandom::state` doc comment named the wrong type (R5).** Fix:
  it says the atomic keeps `PasteRandomSource` and `PasteTokens` `Send + Sync`. Status: fixed
  (247.3).
- **247.C6 — No cross-process pin through `run_input` (R6).** Fix: the committed
  `paste_event_then_password_read` seed, run through `run_input`, pins its issued password.
  Status: fixed (247.3).

---

## Task 237 — zsh and fish Integration Parity (stub, v0.13.4)

**Goal.** With shell integration on, zsh and fish start the same kind of shell, reading the same
files, as with it off: the principle Task 219 applied to bash. Added on 2026-12-22 by the
orchestrator (ruling on Task 219's spec review). Depends on Task 219. Lane E, after 219.

**Findings (Task 219 spec review, fixture experiments).**

- **`/etc/zshenv` setting `ZDOTDIR`.** With `: ${ZDOTDIR:=$HOME/.config/zsh}` in the global
  zshenv, zsh without integration reads `~/.config/zsh/.zshenv`; with integration, `ZDOTDIR` is
  still freminal's when the global file runs, so the default is not applied and the shipped
  `.zshenv` then unsets it and reads `~/.zshenv`. An unconditional `export ZDOTDIR=…` there
  turns the integration off without a message.
- **A pane `env` setting `ZDOTDIR` or `XDG_DATA_DIRS`** replaces the injection, because the
  pane env is applied after it (`run_terminal`), turning zsh or fish integration off (bash's
  equivalent was 219.C2).
- **Saved values come from freminal's own environment** (`std::env::var` for `ZDOTDIR` and
  `XDG_DATA_DIRS`), not the spawned one, and a non-UTF-8 value counts as unset.
- **fish leaves freminal's directory in `XDG_DATA_DIRS`** for every child process; bash now
  restores `ENV` (219.C1) and zsh restores `ZDOTDIR`.

**Scope.** `inject_shell_integration_env` and `run_terminal` in
`freminal-terminal-emulator/src/io/pty.rs`; `shell-integration/zsh/.zshenv`, the fish script;
tests with fixture system files only (Task 218's `HostStartup`); `docs/shell-integration.md`; a
changelog fragment; version marker bump (`freminal-shell-integration`).

**Open at activation.** How zsh can honour a global `ZDOTDIR` choice (for example, the shipped
`.zshenv` re-reads it after the global file, or the injection stops using `ZDOTDIR`); whether
fish removes its entry from `XDG_DATA_DIRS` after loading or restores the original.

**Carried in: 211.C3 (orchestrator, 2026-12-23).** The shell tests (the existing ones and Task
211's pty tests) skip in CI and partly in the dev shell: the `ci` dev shell has no zsh or fish,
and the `default` shell's `bash` is built without readline and has no zsh. This task adds
`pkgs.bashInteractive`, `pkgs.zsh` and `pkgs.fish` to the `default` and `ci` dev shells in
`flake.nix` (a maintainer `nix develop` step, `flake-dev-shell-discipline`), so the shell tests
run in CI. Verification: the CI test job's shell tests report no `SKIP:`.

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
