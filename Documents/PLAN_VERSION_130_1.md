# PLAN_VERSION_130_1.md — v0.13.1 "Shipped-Protocol Conformance"

Part of v0.13.x "Kitty: Full Protocol Compliance". The compliance audit, common-work
analysis, reference specs and cross-milestone design decisions live in the overview,
`PLAN_VERSION_130.md`. This document holds the v0.13.1 tasks only.

**Status:** In progress (activated 2026-11-21 on integration branch `v0.13.1-conformance`,
version `0.13.1-beta.1`).

The heavy conformance work on protocols freminal already ships: Unicode width and
segmentation, graphics, the graphics placement model, keyboard, and macOS Option as Alt.

**Tiering inside this milestone.** The Phase 1 work (Task 134, Task 135 part A, and the
keyboard seam: 137.1–137.4 and Task 152) is fully decomposed below, against the code at
`d44588e0`. Task 136, Task 135 part B and the Task 137 encoder work (K2–K14) are decomposed
when Phase 2 starts (Task 137 Phase 2: decomposed 2026-12-06, awaiting decisions), because Phase 1 rewrites the code they touch (`Buffer::insert_text`,
the `Cell` struct, the key-identity path). Their stubs keep every decision made so far.

## Tasks

| #   | Task                                     | Milestone | Scope | Status      | Depends on                     |
| --- | ---------------------------------------- | --------- | ----- | ----------- | ------------------------------ |
| 134 | Unicode Width & Segmentation Conformance | v0.13.1   | XL    | Complete    | None                           |
| 135 | Graphics Protocol Conformance            | v0.13.1   | L     | Complete    | 126.2, 129, 130, 131           |
| 136 | Graphics Placement Model & Z-Layers      | v0.13.1   | XL    | Complete    | 134, 135 part A                |
| 137 | Keyboard Protocol Conformance            | v0.13.1   | XL    | Complete    | 128, 131; option (b) (decided) |
| 152 | macOS Option as Alt & Per-Side Alt       | v0.13.1   | M     | Complete    | 147; 137.3–137.4 (the seam)    |
| 153 | Cursor-Trail Damage (#592)               | v0.13.1   | M     | Complete    | 134 (merge order only)         |
| 154 | xdg-terminal-exec: --app-id, --hold      | v0.13.1   | S     | Complete    | `main` merged (#594, #595)     |
| 155 | Missing-Repaint Audit & Fixes (#570)     | v0.13.1   | M     | Complete    | None                           |
| 156 | Steady-Load CPU Diagnosis & Fixes        | v0.13.1   | L     | Planned     | None (Phase 2: its Phase 1)    |
| 157 | Replies While a Window Is Hidden         | v0.13.1   | L     | Complete    | 155 (windowing scheduler)      |
| 158 | Hidden-Tab Sizing (first-switch flash)   | v0.13.1   | M     | Complete    | 154 (shared files)             |
| 159 | GUI Anchors Through Reflow               | v0.13.1   | S     | In progress | 158 (same lane)                |

## Activation record (2026-11-21)

### Maintainer decisions

| Question                                   | Decision                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Execution order                            | Three tracks (below). 135 is split into part A (before 136) and part B (deletes, folded into 136).                                                                                                                                                                                                                                                                                                                                |
| Branch topology                            | Integration branch `v0.13.1-conformance`; task branches cut from it and merged back after orchestrator review; one PR to `main` at the end.                                                                                                                                                                                                                                                                                       |
| 137 architecture                           | Option (b), widened: windowing emits a plain-data per-key record alongside egui; the GUI correlates. The Task 114 decision stands.                                                                                                                                                                                                                                                                                                |
| 134 width implementation                   | Revised 2026-11-21 after 134.1 (O1): a generated Unicode 17 width table (`cargo xtask` generator over vendored UCD files), not a `unicode-width` wrap; `unicode-width` is dropped.                                                                                                                                                                                                                                                |
| 134 D12                                    | Fixed in 134: with DECAWM off, text overwrites the last column.                                                                                                                                                                                                                                                                                                                                                                   |
| 134 Unicode version                        | Unicode 17 (the version the kitty algorithm names, and `unicode-segmentation` 1.13.3's version).                                                                                                                                                                                                                                                                                                                                  |
| 134 erased cell before a mark (O3)         | Only cells past the row's stored text count as "no previous cell"; a mark after an erased cell attaches. Recorded divergence from kitty.                                                                                                                                                                                                                                                                                          |
| 134 `U+1160` / `U+FFA0` (O4)               | Width 1, per the spec text (spec first). Recorded divergence from kitty, which gives 0.                                                                                                                                                                                                                                                                                                                                           |
| 134 cluster storage                        | Revised again 2026-11-21 after the 134.3 gate (`Arc` cost 2.5–5x on hot paths by removing `Copy`): `TChar` stays `Copy`; `TChar::Cluster(ClusterId)` (`u32`) indexes a per-pane, append-only, deduplicated, size-capped cluster table shared read-only with the GUI via the snapshot; inline limit 14 bytes; `TChar` 16, `Cell` 72; once a pane's table is full, new distinct long clusters become U+FFFD. 256-byte per-cell cap. |
| 134 benchmark captures                     | Gate captures (baseline and after) run on a quiet machine: the orchestrator pauses the other lane first. The 5% hot-path gate (re-run confirmed) applies.                                                                                                                                                                                                                                                                         |
| 134 snapshot width channel                 | `TerminalSnapshot::visible_widths: Arc<Vec<u8>>`, parallel to `visible_chars`; every GUI-side width recompute is deleted.                                                                                                                                                                                                                                                                                                         |
| 135 `c` + `r` together                     | Stretch (kitty's code; freminal's current behaviour).                                                                                                                                                                                                                                                                                                                                                                             |
| 135 `t=t` file whose read fails after open | Deleted on both platforms (matches Windows delete-on-close). 135.1 verifies against kitty; a disagreement is a stop.                                                                                                                                                                                                                                                                                                              |

### Corrections to the stubs found by activation recon

- egui is pinned at **0.37.0** (`Cargo.toml`), not 0.36. Its `Event::Key.physical_key` is a
  lossy `egui::Key`: numpad folded onto the main row, no location, no key-without-modifiers,
  no text-with-all-modifiers. Option (b) therefore needs the windowing record to carry winit's
  own identity; `physical_key` alone is insufficient.
- winit 0.30.13's `KeyEventExtModifierSupplement` (`text_with_all_modifiers`,
  `key_without_modifiers`) is available on Windows, macOS, X11 and Wayland, not only macOS.
- B12 (F13–F35 unreachable): egui-winit 0.37 already delivers F13–F35; freminal's GUI only
  matches F1–F12.
- `unicode-segmentation` 1.13.3 is Unicode 17; `unicode-width` 0.2.3 is Unicode 18.
- Several 135 transmission findings are already fixed by Tasks 129/147: bounded chunk
  accumulation, the `MAX_KITTY_DATA_BYTES` inflate cap, shm `S`/`O` bounds.
- No benchmark feeds non-ASCII text to the parser or buffer, and none covers image vertex
  build or image-bearing snapshots. 134 and 136 each add one before their captures.
- kitty has released 0.50.0 and 0.51.0 since the 0.49.2 baseline. Each Phase 1 audit subtask
  checks the changelog for changes to its protocol.

### Execution model

```text
Phase 1                                   Phase 2                          Phase 3
Lane A: 134 ─────────────────────────┐
Lane B: 135 part A ─► 137.1–137.4 ─► 152 ─► 137 K2–K14 ──────────────────► release
                                      └──► 153 ─► 136 + 135 part B (after 134 merges)
Lane C: 155 ─► 154 (after `main` is merged in)
Quiet slots: 156 Phase 1 ─► 156 Phase 2 (decomposed from its findings)
After 155 merges: 157; after 154: 158; after 158: 159
```

Tasks 153–156 were added on 2026-12-06; see "Tasks 153–156" below.

- At most two implementation agents run at once, each in its own worktree
  (`../freminal-<task>`, own `target/`). READ-ONLY audits may run at any time.
- 134 and 136 are strictly sequential: both rewrite `Buffer::insert_text`, the `Cell`
  struct and the handler's text and placeholder functions.
- 135 part A shares no files with 134 that either task edits behaviourally. The keyboard track
  shares no files with the Unicode or graphics tracks beyond `app_impl.rs` / `widget.rs`
  churn.
- Every subtask is implemented by a sub-agent, then reviewed in full by the orchestrator
  (whole diff against the subtask contract) before it is committed. Sub-agents never commit or
  merge. Task branches merge into `v0.13.1-conformance` one at a time, with the full
  verification suite run after each merge.
- Every subtask leaves `cargo xtask test` and
  `cargo clippy --all-targets --all-features -- -D warnings` green. Every task branch runs
  `cargo machete` and `cargo xtask check-windows` before it merges.

### Branches

| Branch                           | Holds                        |
| -------------------------------- | ---------------------------- |
| `v0.13.1-conformance`            | Integration; version bump    |
| `task-134/unicode-width`         | 134.1–134.15                 |
| `task-135/graphics-conformance`  | 135.1–135.12 (part A)        |
| `task-137/keyboard-seam`         | 137.1–137.4                  |
| `task-152/macos-option-as-alt`   | 152.1–152.4                  |
| `task-136/placement-model`       | 136 and 135 part B (Phase 2) |
| `task-137/keyboard-encoder`      | 137 K2–K14 (Phase 2)         |
| `task-153/cursor-trail-damage`   | 153 (after 134 merges)       |
| `task-154/xdg-terminal-exec`     | 154 (after `main` merge)     |
| `task-155/repaint-audit`         | 155                          |
| `task-156/steady-load-cpu`       | 156                          |
| `task-157/hidden-window-replies` | 157 (after 155 merges)       |
| `task-158/hidden-tab-sizing`     | 158 (after 154)              |
| `task-159/gui-reflow-anchors`    | 159 (after 158)              |

---

## Task 134 — Unicode Width & Segmentation Conformance (v0.13.1)

**Goal.** Ordinary text is split into cells exactly per kitty's algorithm ("The algorithm for
splitting text into cells", text-sizing spec). The buffer's stored cell width becomes the
single authority. This fixes ordinary-text bugs, and it is the foundation Task 104 needs.

**Audit findings (divergences D1–D12).**

- **D1, segmentation is per data chunk.** Segmentation runs inside one `TerminalOutput::Data`
  chunk (`tchar.rs:108-119`). A combining mark, VS15/VS16, ZWJ continuation or SARA AM
  arriving in a later read or after an SGR starts its own cell.
- **D2, zero-width graphemes take a column** (`row.rs:818` `.max(1)`).
- **D3, invalid UTF-8 drops the whole chunk** (`mod.rs:802-804`); kitty substitutes U+FFFD
  per maximal subpart. A grapheme over 16 bytes (`TChar` cap) drops the chunk the same way.
- **D4, a lone Regional Indicator gets width 1**; kitty gives 2.
- **D5, a standalone emoji modifier gets width 2**; kitty treats it as a zero-width mark.
- **D6, non-RGI ZWJ sequences** may sum to width 3.
- **D7, width 3 exists** (U+17D8); kitty never exceeds 2.
- **D8, `unicode-width` script ligature special cases** diverge.
- **D9, emoji wide-set edge differences.**
- **D10, explicit width cannot be expressed** (needed by OSC 66 `w=`).
- **D11, unlisted C0 controls and noncharacters become cells.**
- **D12, with DECAWM off, all remaining text is discarded** instead of overwriting the last
  column (`buffer/mod.rs:879-888`, pinned by `insert_text_no_auto_wrap_discards_excess`).
- **Width is recomputed from `TChar` at about 14 sites in two crates.** Three independent
  width implementations exist in the GUI crate alone.

**Scope sketch.**

- A stateful previous-cell attach in the buffer insert path.
- U+FFFD substitution; control and noncharacter filtering.
- Width stored on the cell (natural vs explicit, as an enum).
- Remove the recompute sites (`coords.rs`, `view_state.rs`, `search.rs`, `shaping.rs`).
- A vendored `GraphemeBreakTest.txt` plus a differential test.
- Parser, buffer and `build_snapshot` benchmarks before and after.

**Durable decisions.**

- The width algorithm lives in **one replaceable module**, because the upstream algorithm is
  volatile (#8533). Do not hand-copy kitty's tables without a conformance test.
- The cell's wide-char role becomes an enum: it replaces the `is_wide_head` /
  `is_wide_continuation` bool pair, which can currently represent an impossible state
  (`cell.rs:208`).

**Open questions.**

- Wrap `unicode-width` with overrides, or generate a kitty-identical table.
- Fix D12 (DECAWM-off overwrite) in this task: it changes ordinary-text behaviour and a test
  pins the current behaviour.
- The Unicode version pin.

All three were resolved at activation (see "Activation record").

### Design (decided at activation)

- **The algorithm is per code point and positional** (spec steps 1–9). The "previous cell" is
  the cell at `x-1` on the cursor's row, or the last cell of the previous row when the cursor
  is at `x = 0` and that row soft-wrapped into this one. In the pending-wrap state the
  previous cell is the last column. It is not "the last cell written", so no anchor state is
  kept and no cursor-motion reset is needed.
- **One replaceable module**, `freminal-common/src/buffer_states/unicode_cells/` (`mod.rs`
  plus the generated `tables.rs`), owns every Unicode decision: code point width, invalid and
  discarded code points, UAX29 boundary between a cell and a code point, the VS15 / VS16 /
  SpacingMark width effects, the 256-byte cell cap, and a pure `Segmenter`. Nothing else in the
  workspace calls `unicode-segmentation`, and nothing depends on `unicode-width` once 134.12
  lands.
- **Width source (rulings on 134.1's O1–O4).** Width comes from a generated Unicode 17 table
  that implements the spec's rules literally, in priority order: regional indicators 2; East
  Asian `W` / `F` and the CJK ranges unless `A` 2; `Basic_Emoji` not followed by `FE0F`, the
  leading code points of `RGI_Emoji_Modifier_Sequence` / `RGI_Emoji_Tag_Sequence`, and
  `RGI_Emoji_Flag_Sequence` code points 2; marks (`M*`, `Cf`, emoji modifiers) 0; everything
  else 1. The `Basic_Emoji`-followed-by-`FE0F` set (VS16 widens, VS15 does not narrow) and the
  VS15-eligible set are generated alongside. The generator is `cargo xtask unicode-tables`
  reading vendored Unicode 17 files in `freminal-common/data/unicode-17/`; the output is
  committed, and a drift test regenerates it in memory and asserts byte equality.
  `unicode-width` is dropped (O1; O2 moot). Cells with no stored text (past the row's stored
  cells) are "no previous cell"; an erased cell (`TChar::Space`) is a previous cell and accepts
  a mark (O3, **differs from kitty**, which discards a mark after an erased cell).
  `Other_Default_Ignorable_Code_Point` characters that are not `M*` / `Cf` (assigned: `U+1160`,
  `U+FFA0`) have width 1 per the spec text (O4, **differs from kitty**, whose generator gives
  them 0).
- **New common types** in `freminal-common/src/buffer_states/cell_width.rs`:
  `CellWidth { Single, Double }` (kitty never exceeds two) and
  `WidthSource { Natural, Explicit }`. `Explicit` has no producer until Task 104 (OSC 66
  `w=`); the rules that check "not set explicitly" are implemented and tested against it now.
- **Cell storage.** `TChar` gains `Cluster(Arc<str>)` for clusters longer than
  `TCHAR_MAX_UTF8_LEN` (16) bytes and loses `Copy`. `Cell` replaces `is_wide_head` /
  `is_wide_continuation` with `role: CellRole { Narrow, WideHead, WideContinuation }` and adds
  `width_source: WidthSource`. `size_of::<Cell>() == 72` stays pinned.
- **Segmenter output.** `Segmenter::segment(prev: Option<PrevCell<'_>>, chars) -> Segmented`
  where `Segmented { attach: Option<Attach>, clusters: Vec<Cluster> }`,
  `Attach { text: TChar, width: CellWidth }` is the previous cell's new full value and width,
  and `Cluster { text: TChar, width: CellWidth }` is a new cell. In-chunk width effects
  (VS15/VS16 on a cluster created in the same chunk) are applied inside the segmenter.
- **Buffer API.** `Buffer::previous_cell_for_attach() -> Option<PrevCellRef>` (positional,
  per above); `Buffer::apply_attach(Attach)` (rewrites the previous cell, applies a width
  change per 134.1's edge rules); `Buffer::insert_clusters(&[Cluster])` (the existing insert
  path, taking stored widths). `Buffer::insert_text(&[TChar])` stays as a convenience wrapper
  that computes natural widths through `unicode_cells`, for REP, placeholders and tests.
- **Snapshot.** `TerminalSnapshot::visible_widths: Arc<Vec<u8>>`, one column span per
  `visible_chars` entry (0 for the `NewLine` sentinel), produced in the same flatten loop and
  row cache as `visible_chars`.
- **Unicode placeholders.** 134 keeps today's placeholder behaviour for a placeholder whose
  diacritics arrive in the same cluster. A diacritic that arrives later attaches to the
  placeholder cell's text (per the algorithm) but does not re-stamp the image; re-stamping and
  inheritance belong to Task 136.

### Subtasks (Task 134)

Every implementation subtask's verification is:

```bash
cargo xtask test
cargo clippy --all-targets --all-features -- -D warnings
```

plus any subtask-specific command named below. Every subtask's prohibitions include: do not
touch files outside scope, do not commit, do not update plan documents, do not proceed to the
next subtask. Every subtask stops by reporting files changed and verification results.

#### 134.1 — Audit: width tables, edge semantics, data files (READ-ONLY)

Scope: read-only. `freminal-common`, `freminal-buffer`, `freminal-terminal-emulator`,
the `unicode-width` 0.2.3 and `unicode-segmentation` 1.13.3 sources in `~/.cargo/registry`,
the kitty text-sizing spec, the Unicode 17 UCD files, and kitty's source as tie-breaker only
(GPLv3: record behaviour in prose, copy no code).

Deliverable, a report that fixes every remaining parameter of 134.4–134.11:

1. For each kitty width rule (regional indicators, doublewidth incl. the CJK ranges unless
   `A`, wide emoji from `emoji-sequences.txt`, marks = `M*` + `Cf` + emoji modifiers, default
   1): which existing crate API provides it at Unicode 17, and the exact override set needed
   on top of `unicode_width::UnicodeWidthChar::width` (non-CJK). State whether a General
   Category source is required (`M*`, `Cf`) and recommend one: a dependency (name, version,
   Unicode version) or a generated table (size). Include U+17D8, lone RI, emoji modifiers,
   U+00AD, U+0600, U+200B.
2. The Basic_Emoji "followed by FE0F" set needed for the VS15/VS16 rules, and how to obtain it
   at Unicode 17 (generated const table from `emoji-sequences.txt` is the default).
3. Kitty tie-breaker behaviour, where the spec is silent, for: VS16 widening a cell in the
   last column; VS16 widening when the next column holds text; VS15 narrowing (what happens to
   the continuation cell, and to the cursor); the previous cell being a wide continuation (is
   the head the target?); the previous cell being an unwritten blank; the previous cell being
   an image cell; and the cursor after an attach that widens.
4. DECAWM-off semantics (D12) per xterm and kitty: a narrow character at the last column, a
   wide character when one column remains, and the pending-wrap flag.
5. Which C0 controls reach `TerminalOutput::Data` today (`ansi.rs`) and what each must do
   (rule 1: handle or ignore; NUL discarded); DEL; C1 handling unchanged.
6. Whether `String::from_utf8_lossy` / `Utf8Chunks` implement maximal-subpart substitution
   as the spec requires, with the test vectors that prove it.
7. kitty 0.50.0 and 0.51.0 changelog: any change to the splitting algorithm.
8. Licence and attribution requirements for vendoring `GraphemeBreakTest.txt` and
   `emoji-sequences.txt`, and where `ATTRIBUTIONS.md` records them.

Stop after reporting. The orchestrator writes the findings into 134.4–134.11 before spawning
them.

**Findings (134.1, 2026-11-21).** Sources: the spec page (Unicode 17); kitty v0.51.0 and master
`screen.c` / `gen/wcwidth.py` read for behaviour only; xterm `charproc.c` / `util.c`; Unicode
17.0.0 and 18.0.0 UCD files; measurements by a scratch program over every code point.

1. **Widths against `unicode-width` 0.2.3** (`UnicodeWidthChar::width`, non-CJK, Unicode 18
   tables). Of 1,111,933 valid code points, 5,531 disagree with the spec's rules at Unicode 17:
   - Regional indicators `1F1E6..1F1FF`: uw 1, spec 2 (D4). No crate provides this.
   - 438 marks uw gives 1, spec 0: 410 `Mc`, 27 `Cf` (`0600..0604`, `06DD`, `FFF9..FFFB`,
     `110BD`, `110CD`, `13430..1343F`), and `2D7F`.
   - 12 code points uw gives 0, spec 2 (East Asian `W` marks and fillers): `302A..302F`,
     `3099..309A`, `3164`, `16FE4`, `16FF0..16FF1`.
   - 9 text-default emoji modifier bases uw gives 1, spec 2 (the modifier-sequence lead
     clause): `261D`, `26F9`, `270C..270D`, `1F3CB..1F3CC`, `1F574..1F575`, `1F590`.
   - 4,054 code points uw gives 0 that are not marks, spec 1: Hangul jamo V/T `1160..11FF`,
     `D7B0..D7FB`; `FFA0`; Prepend `Lo` such as `0D4E`, `111C2..111C3`; unassigned
     Default_Ignorable code points.
   - `17A4` (uw 2) and `17D8` (uw 3, D7): spec 1.
   - 1,027 code points in 26 ranges unassigned at Unicode 17 that Unicode 18 makes 2 (990) or
     0 (37). Pinning to Unicode 17 needs them forced to 1. No assigned code point changes
     between 17 and 18.
   - Agree, no override needed: `00AD`, `0605`, `200B..200D`, `FE0E`, `FE0F`, `20E3`, tags
     `E0020..E007F` (all 0); `115F` (2); emoji modifiers `1F3FB..1F3FF` (2, by the spec's
     priority order, which kitty's generator also follows; D5's zero-width treatment comes from
     the modifier being `Extend`, so it attaches); `0E33`, `0EB3` (1).
   - The spec's CJK range clause adds no code point at Unicode 17 (all already `W`, none `A`).
   - `UnicodeWidthStr::width` must not be used: it applies ligature rules (`"#\u{FE0F}"` 2,
     Lam-Alef 1). The invalid set (rule 2) is 65 `Cc` plus 66 noncharacters; uw returns `None`
     only for the `Cc`.
   - A General Category source is required for marks (`M*` + `Cf`). Candidates:
     `unicode-properties` 0.1.5 (already in `Cargo.lock` via epaint, Unicode 18, 37 extra
     marks covered by the 26-range pin) or a generated table from `DerivedGeneralCategory.txt`
     17 (340 ranges). `unicode-general-category` 1.1.0 is Unicode 16 and misses 42 marks:
     rejected. The auditor recommended a standalone generated width table instead of wrapping
     uw (462 ranges, ~3.7 KB). See open decisions O1 and O2.
2. **VS15 / VS16 sets** come from `emoji-sequences.txt` `Basic_Emoji` (lines 41–542): 1,193
   code points (80 ranges) are width 2 and eligible for VS15 narrowing; 207 code points
   (116 ranges, the `XXXX FE0F ; Basic_Emoji` lines) are width 1 and widened by VS16. Not
   `emoji-variation-sequences.txt`: that would widen the keycap bases (`#` + FE0F stays 1 per
   the spec). The modifier leads (133, 41 ranges) come from `RGI_Emoji_Modifier_Sequence`.
   Generated const tables from the vendored file (about 1.5 KB). `unicode-segmentation` exposes
   no Grapheme_Cluster_Break property; the SpacingMark-with-width set is exactly
   `{0E33, 0EB3}` and is hard-coded.
3. **kitty tie-breakers** (spec silent; kitty v0.51.0 `screen.c`):
   - (a) VS16 widening a cell in the last column: the cell is cleared and the widened
     character is written at `x = 0` of the next row via a soft wrap (DECAWM on, a line feed
     possible; may scroll), cursor at `x = 2`; with DECAWM off, or on the last line below the
     bottom margin, it is written over `columns-2..columns-1` (losing the cell at
     `columns-2`) and the cursor is left pending-wrap.
   - (b) VS16 when the next column holds text: that cell is overwritten (a wide character
     there is erased whole). The new continuation takes the current SGR.
   - (c) VS15 narrowing (only a natural-width, width-2 emoji-presentation base): the
     continuation becomes a blank keeping its attributes and the row's soft-wrap marker; the
     cursor moves back one column only if it is on the same row at or after the old end.
   - (d) The previous cell is a wide continuation: the head is the attach target.
   - (e) The previous cell has no text (erased or never written): a zero-width code point is
     discarded; a code point with width starts its own cell. A cell holding a written space
     accepts marks. See open decision O3.
   - (f) Image / placeholder cells: no special case; U+10EEEE is an ordinary width-1 character
     and diacritics attach normally.
   - (g) Cursor after a widening attach: `+1` (the previous cell is adjacent); in case (a) as
     stated there. A non-widening attach does not move the cursor.
   - (h) A zero-width code point with no previous cell is discarded (spec step 5).
   - kitty also carries the segmentation state across a wrap (fixed in 0.50.0), which the
     positional previous-cell rule already gives freminal.
4. **DECAWM off** (D12). kitty (and the spec): a character that does not fit moves the cursor
   back to `columns - width` and is drawn there; the cursor ends pending-wrap. A narrow stream
   overwrites the last column, so the last character wins; a wide character with one column
   left is drawn over the last two columns. xterm agrees on narrow text but drops a wide
   character that does not fit; freminal follows kitty (the spec states it). Turning DECAWM off
   while pending-wrap leaves the pending state; the next character overwrites the last column
   (both terminals). freminal today discards all of these (`buffer/mod.rs:991-999`,
   `1064-1079`; `row.rs:803`, `828`).
5. **C0 routing** (`ansi.rs` ground state `ansi_parser_inner_empty`): 20 C0 bytes fall through
   to `TerminalOutput::Data` and become cells: `01..04`, `06`, `10..1F` except `1B`
   (including CAN `18` and SUB `1A`, which cancel sequences elsewhere but are data in ground).
   They must be ignored in ground state (rule 1). NUL and DEL are already ignored; BEL, BS, HT,
   LF/VT/FF, CR, SO, SI, ENQ and ESC are handled. Inside CSI/OSC/DCS/APC/VT52 no C0 reaches
   Data. C1 routing in the parser stays unchanged; U+0080..U+009F decoded as text are `Cc` and
   are discarded by rule 2, and raw 8-bit C1 bytes under S7C1T become U+FFFD under 134.9.
6. **Lossy decode.** `String::from_utf8_lossy` and `<[u8]>::utf8_chunks` implement U+FFFD per
   maximal subpart (verified on Unicode Table 3-8: `61 F1 80 80 E1 80 C2 62 80 63 80 BF 64` ->
   `a FFFD FFFD FFFD b FFFD c FFFD FFFD d`; `F0 80 80` -> 3; `ED A0 80` -> 3; `F4 90 80 80` ->
   4; `C0 AF` -> 2). Truncated tails at a chunk end are already held back by
   `state/internal.rs` (`leftover_data`, 723-767) before the handler sees them.
7. **kitty 0.50.0 / 0.51.0**: no change to the algorithm; robustness fixes only (segmentation
   preserved across wraps, VS15 cursor adjustment clamped, crash fixes). kitty uses Unicode
   17.0.0.
8. **Licences.** Unicode data files are Unicode License v3 (`Unicode-3.0`, already allowed in
   `deny.toml`); the notice must accompany copies. Vendored files keep their headers
   byte-exact; generated tables carry a header naming source files, version and licence. One
   `ATTRIBUTIONS.md` entry under "Data tables", "Unicode character data (Unicode 17.0.0)",
   following the X11 entry's pattern with the licence text in a `text` block.
   `GraphemeBreakTest.txt` (766 test lines) has trailing whitespace in its header, so it must
   be protected from the pre-commit fixers (`.gitattributes` or the flake excludes).

**Decisions found by 134.1** (settled by the maintainer on 2026-11-21: O1 generated table,
O2 moot, O3 option (i), O4 spec-first; see Design, "Width source", and the Activation record):

- **O1, width source.** Wrap `unicode-width` as decided, with an override set plus a mark
  table, or replace it with a generated Unicode 17 width table (the auditor's
  recommendation).
- **O2, mark table.** If wrapping: `unicode-properties` as a new direct dependency (Unicode 18,
  needs the 26-range pin anyway) or a generated mark table from `DerivedGeneralCategory.txt`
  17 (no new dependency).
- **O3, erased versus written space.** freminal stores erased, gap-filled and never-written
  cells as `TChar::Space`, indistinguishable from a written space; kitty discards a mark after
  a cell with no text but attaches it to a written space. Either treat only cells beyond the
  row's stored length as "no text" (differs from kitty for erased cells), or add an
  unwritten-cell representation.
- **O4, `Other_Default_Ignorable_Code_Point`.** kitty's generator gives these width 0 (for
  assigned code points only `1160` and `FFA0` are affected, plus unassigned ones); the spec
  text gives them 1. Spec first would mean 1, listed as a difference from kitty.

#### 134.2 — Non-ASCII benchmark workloads and baseline capture

Scope: `freminal-buffer/benches/buffer_row_bench.rs`,
`freminal-terminal-emulator/benches/buffer_benches.rs`,
`freminal/benches/render_loop_bench.rs`.

What: add workloads that exercise non-ASCII text: CJK (wide), Latin with combining marks,
emoji including ZWJ and flag sequences, and mixed. Add them to the insert benchmark
(`bench_insert_chunks` family), the parser/handler benchmarks (`bench_parse_plain_text`,
`bench_handle_incoming_data`), the snapshot benchmarks (`bench_build_snapshot`,
`bench_build_snapshot_after_feed`), reflow (`bench_resize`), and compact-row round trip
(`bench_compressed_block_round_trip`). Then capture the baseline for every benchmark the
`freminal-bench-table` skill lists for buffer, parser and `build_snapshot` on this commit,
per the `performance-benchmarks` procedure.

Deliverable: the new benchmark cases, and the baseline numbers recorded under
"134 benchmark record" at the end of this task section.

Verification: `cargo bench --no-run --all`, plus the captures.

**Done (134.2).** Commit `0a934c1d`: four corpora (`cjk`, `combining`, `emoji_zwj_flags`,
`mixed`) added to the seven named groups; baseline `before_134` recorded in the benchmark
record below.

#### 134.3 — `TChar::Cluster(Arc<Box<str>>)`; remove `Copy` (no behaviour change; benchmark gate)

Rewritten after the maintainer's ruling (option B, 2026-11-21): `Cluster(Arc<str>)` would make
`TChar` 24 bytes and `Cell` 80 (an 8-aligned fat pointer next to a 17-byte inline variant), so
the cluster is held behind a thin pointer and the inline capacity drops to 14 bytes.

Scope: `freminal-common/src/buffer_states/tchar.rs` and every file that fails to compile
once `Copy` is removed (mechanical `.clone()` / borrow changes only), plus
`freminal-buffer/src/compact_row.rs` and `fuzz/fuzz_targets/compact_row.rs`, plus every match
on `TChar` variants in the workspace that must treat `Cluster` the way it treats `Utf8`
(string conversion, placeholder detection, shaping, compact-row encoding) so that a 15–16-byte
grapheme, which now becomes `Cluster`, behaves exactly as it did as `Utf8`.

What: add `TChar::Cluster(Arc<Box<str>>)`; set `TCHAR_MAX_UTF8_LEN` to 14; implement
`as_bytes`, `Display`, `PartialEq`, `Hash`, `display_width` and every existing method for it;
remove `Copy`. Add the constructor `TChar::from_cluster(&str) -> TChar` that picks `Ascii` /
`Space` / `NewLine` / `Utf8` (at most 14 bytes) / `Cluster` (above 14) by length. The existing
grapheme constructors keep today's 16-byte acceptance limit (a longer grapheme is still an
error until 134.9) and produce `Cluster` for 15–16 bytes, so no input changes behaviour.
`CompactRow` serialisation encodes the variant with an explicit tag and length and rejects
malformed input in `from_bytes`. Doc comments that justified 16 bytes are corrected: a kitty
placeholder (U+10EEEE, 4 bytes) with three diacritics is up to 16 bytes, because some
diacritics (`U+10A0F`, `U+10A38`, `U+1D185..U+1D244`) are 4 bytes, so such placeholders are
now `Cluster`. Prefer borrowing over cloning where a clone is not needed; do not restructure
any code beyond what removing `Copy` forces, and do not optimise.

Deliverable: the variant, round-trip tests (`TChar`, `CompactRow`, `CompressedBlock`) for
clusters of 15, 17, 64 and 256 bytes, a test that a placeholder with three 4-byte diacritics
still stamps its image, and size assertions that `TChar` is 16 bytes and `Cell` 72.

**Done (134.3).** Commit `6eafd196`; the gate fired (see the benchmark record) and the storage
was superseded by 134.3b.

Verification: the standard suite, `cargo bench --no-run --all`, then re-run the 134.2
benchmarks and record them. **Gate:** if any benchmark regresses by more than 15% against
134.2, stop and report to the maintainer before 134.4 starts.

**Superseded by 134.3b** (the gate fired; see the benchmark record): the `Arc` storage is
replaced by a `Copy` cluster table.

**Tightened gate (maintainer, 2026-11-21; supersedes the 15% figure for 134.3 only).** For the
hot-path groups — parser/handler (`bench_parse_plain_text`, `bench_handle_incoming_data`,
including the non-ASCII variants), buffer insert (`bench_insert_*`, `softwrap_heavy`),
flatten/snapshot (`bench_visible_flatten`, `bench_build_snapshot*`,
`bench_data_and_format_for_gui`, `render_terminal_text_snapshot`), reflow (`buffer_resize`,
`reflow_full_depth`) and the compact/LZ4 round trip — any regression over 5% that reproduces
on a re-run is a stop: no optimisation attempt, 134.4 does not start, report to the
maintainer. Either way, the full before/after table (median and change per benchmark, flags
over 5%, re-runs noted) goes to the maintainer before 134.4; if nothing exceeds 5%, 134.4 may
start right after. Clone discipline: no restructuring to hide the cost of dropping `Copy`, and
no premature optimisation either; 134.3 measures the pure cost.

#### 134.3b — `Copy` cluster table (supersedes 134.3's `Arc` storage)

Added by the maintainer after the 134.3 gate fired (2026-11-21; the Activation record holds the
ruling). 134.3 stays committed as the measured `Arc` step; 134.3b replaces its storage.

Scope: `freminal-common/src/buffer_states/tchar.rs`, new
`freminal-common/src/buffer_states/cluster_table.rs`, `freminal-common/src/buffer_states/mod.rs`,
`freminal-common/src/buffer_states/error.rs`; `freminal-buffer` (the `Buffer` owning the table,
`compact_row.rs`, `compressed_block.rs`, every text-extraction / selection / search / URL site
that resolves cluster text, RIS in `buffer/lifecycle.rs`); `freminal-terminal-emulator`
(`handle_data` and the grapheme constructors' callers, `snapshot.rs`, `interface.rs` snapshot
assembly, `last_graphic_char` / REP); `freminal` GUI sites that read cell text (`shaping.rs`,
`view_state.rs`, `search.rs`, `coords.rs`, and any other found by the compiler); the three bench
files; `fuzz/fuzz_targets/compact_row.rs`; and the tests of all of these. Not
`graphics_kitty.rs` or `image_store.rs`.

What:

- `TChar` is `Copy` again. `TChar::Cluster(ClusterId)`; `ClusterId(u32)` is a newtype in
  `tchar.rs`. The inline `Utf8` limit stays 14 bytes; `size_of::<TChar>() == 16` and
  `size_of::<Cell>() == 72` are asserted. The `Arc<Box<str>>` variant is removed, and the
  `.clone()` calls 134.3 added for it revert to copies.
- New `cluster_table.rs`: `ClusterTable`, append-only and deduplicated. It holds a dedup map
  (string -> id) and `entries: Arc<Vec<Arc<str>>>`. `intern(&mut self, &str) ->
  Option<ClusterId>` (`None` when full, with `Arc::make_mut` on `entries` so an older view stays
  valid); `get(&self, ClusterId) -> Option<&str>`; `view(&self) -> ClusterTableView` (an `Arc`
  clone of `entries`, read-only). Caps: `MAX_CLUSTER_BYTES = 256` per entry and
  `MAX_CLUSTER_TABLE_BYTES = 1 MiB` per table, named constants with boundary tests. When
  `intern` returns `None` the caller stores U+FFFD as an inline `Utf8` and logs payload-free at
  debug.
- **Width without the table.** So that `TChar::display_width` (and every width site 134.6 later
  replaces) stays table-free, the natural width computed at intern time (the same
  `UnicodeWidthStr::width` rule `Utf8` uses today, saturated at 7) is packed into the top three
  bits of the `ClusterId`'s `u32`, the low 29 bits being the table index. This is internal to
  `ClusterId` (accessors `index()` and `width()`); the type stays `ClusterId(u32)`.
- Ownership: one `ClusterTable` per pane, owned by `Buffer`, shared by the primary and alternate
  screens (not parked or swapped on an alternate-screen switch). It never shrinks. RIS
  (`Buffer::full_reset`) resets it only if RIS discards every row on both screens including
  scrollback and every holder of a `ClusterId` outside the rows (`last_graphic_char`, saved
  cursors, any cache); otherwise never. The implementer verifies which and implements and tests
  accordingly.
- Resolution: a `ClusterLookup` trait (`fn cluster_str(&self, id: ClusterId) -> Option<&str>`)
  implemented by `ClusterTable` and `ClusterTableView`. `TChar::as_bytes_with(&self, &impl
  ClusterLookup) -> &[u8]` and a `display_with(&self, &impl ClusterLookup) -> impl Display`
  replace `as_bytes()` and `Display`, which are removed (a `Cluster` must never print its id).
  An unknown id resolves to U+FFFD. Buffer-side callers use the buffer's table; GUI callers use
  the snapshot's view.
- Snapshot: `TerminalSnapshot::clusters: ClusterTableView`, set from the buffer's table on every
  snapshot (an `Arc` clone; the clean path keeps the same `Arc`).
- `CompactRow` / LZ4: a `Cluster` serialises as its `u32` with an explicit tag; `from_bytes`
  validates the tag; an out-of-range id decodes, and resolving it yields U+FFFD (tested).
- The grapheme constructors (`from_vec`, `from_string`, `from_vec_of_graphemes`,
  `new_from_many_chars`, `from_cluster`) take `&mut ClusterTable` where they can produce a
  `Cluster`; their 16-byte acceptance limit (`TCHAR_MAX_GRAPHEME_LEN`) is unchanged until 134.9.

Deliverable: 15 / 17 / 64 / 256-byte clusters round-trip through the table; dedup (the same
cluster twice gives the same id); cap exhaustion (entry and table) gives U+FFFD; a view stays
valid after further interning; compact and LZ4 round trips; the alternate screen shares the
table; the RIS behaviour test; size assertions. No behaviour change for text of 14 bytes or
less; nothing from 134.4 onward.

Benchmarks (quiet-machine rule): when 134.3b is committed, the task-lead reports "ready for
capture" and waits for the maintainer to pause Task 135. Then the baseline is re-captured in
`/home/fred/GitHub/freminal-134-base` (detached at `f171cf67`) as `before_134_quiet`,
`after_134_3b` is captured here, and all benchmarks are compared (median, change, over 5%
flagged and re-run), with `size_of`s and compacted-scrollback memory. A hot-path regression over
5% confirmed on re-run is a stop; otherwise the table goes to the maintainer, who gives the go
for 134.4.

**Done (134.3b).** Commit `0797c336`; RIS keeps the table (snapshot-side holders of ids survive
RIS). The quiet-machine gate fired; 134.3c and 134.3d followed.

#### 134.3c — Profile and fix the 134.3b regressions

Added by the maintainer after the 134.3b quiet-machine gate fired (2026-11-21). Runs before
134.4.

Target rows (confirmed on re-run): `buffer_insert_chunks/insert_chunks_1000_combining/208`
(+26%), `bench_handle_incoming_data/handle_incoming_data_{cjk,combining,mixed}` (+11 / +6 /
+6%), `bench_compressed_block_round_trip/decompress/256` (+7%),
`bench_build_snapshot_command_blocks/text_change/0` (+5%); plus
`bench_alternate_screen_switch/alternate_reenter` and
`shaping_crossframe/shape_visible_scroll_by_one_line` (investigated, not gating).

Method: profile the base (`/home/fred/GitHub/freminal-134-base`, `f171cf67`) against 134.3b on
those benchmarks with `perf` (`perf record` / `report`, or `perf stat` plus a flamegraph if
available in the dev shell; a missing tool is a stop per `flake-dev-shell-discipline`). Identify
the cause or causes with evidence. Candidates: `TChar` alignment 1 -> 4 from `ClusterId(u32)`,
the hand-written `PartialEq` / `Hash`, the extra table argument and branch in `from_vec` /
`new_from_many_chars`, and anything else the profile shows. Findings are recorded here.

Fix within the ruled design: `TChar` stays `Copy` and 16 bytes, `Cell` 72, the cluster table
unchanged in behaviour. Allowed: layout changes (for example `ClusterId` stored as `[u8; 4]` to
restore alignment 1, if alignment is the cause), derived instead of hand-written impls, fast
paths, inlining. A fix that changes the ruled design is a stop with a proposal.

Gate: a quiet-machine capture (Task 135 paused on the task-lead's "ready for capture"), with
higher sample counts for the gated groups (for example `--sample-size 200` and a longer
`--measurement-time`, applied identically to base and after), comparing `before_134_quiet`
with `after_134_3c` for all benchmarks. A confirmed hot-path regression over 5% is a stop,
reported with the profile evidence; otherwise the table goes to the maintainer and 134.4
starts.

**Done (134.3c).** Commit `d70f47d9`; findings below. The gate fired on `compress/256` and the
pin check; 134.3d followed.

**Findings (134.3c).** Profiled with `perf record` / `annotate` / `stat` on release builds of
the base (`f171cf67`), 134.3b (`0797c336`) and the fix; wall times were noisy (Task 135 active),
so causes rest on symbol profiles and counters.

- `handle_incoming_data_{cjk,combining,mixed}`: a store-forwarding stall. Building a `Utf8`
  `TChar` on the stack (narrow stores) and moving it into the vector (wide loads) stalls; 76%
  of the hot `from_vec_of_graphemes` closure's samples sat on that load. Fix:
  `TChar::push_inline_bytes` / `push_grapheme` write the value in the vector's storage.
- `decompress/256`: the same stall in `CompactRow::from_bytes` (54.7% of its samples on one
  load). Fix: `decode_tchar_into` pushes per arm.
- `text_change/0` (and the clean rows): the extra atomic increment for the snapshot's
  `clusters` view (`build_snapshot` self time 6.88% base, 8.31% 134.3b). Fix: a view of an
  empty table holds no `Arc` (`ClusterTableView(Option<Arc<…>>)`); 6.95% after.
- `shape_visible_scroll_by_one_line`: three small helpers stopped being inlined once the shaping
  functions became generic over `ClusterLookup` (6.2% combined); `#[inline]` restores them. The
  rest of the row is SipHash in `FontManager::resolve_glyph`, untouched by 134.
- `alternate_reenter`: `size_of::<Buffer>()` grew 2064 -> 2128 bytes (inline `ClusterTable`);
  left as is, re-measured in the quiet gate capture.
- `insert_chunks_1000_combining`: not a code regression. In isolation 134.3b is faster and page
  faults per instruction are equal (4.13M / 113G base, 4.52M / 126G 134.3b). Run after the
  `cjk` row in the same process, glibc's dynamic trim threshold makes each iteration's
  `Buffer` drop trim and re-fault the heap: `perf stat -e page-faults:u` over
  `'insert_chunks_1000_cjk|insert_chunks_1000_combining' --profile-time 8` gives 4,155,381
  (base) / 8,322,393 (134.3b) / 7,392,667 (fix) faults with default malloc, and 124,039 /
  123,463 / 123,453 with `MALLOC_TRIM_THRESHOLD_=2147483648`; `brk` calls (`strace -c`) 41,174
  (102,574 in another run) / 168,912 / 168,961 default, 3,339 for all three pinned. **Ruling
  (maintainer):** the gate capture pins `MALLOC_TRIM_THRESHOLD_=2147483648` on both sides, and
  runs the `buffer_insert_chunks` group on both sides with and without the pin; if the pin
  shifts any other row's comparison by more than 5%, that is a stop. Real-use effect:
  134.C1.

#### 134.3d — Residual profile pass

Added by the maintainer after the 134.3c gate fired (2026-11-22). Runs before 134.C1 and 134.4.

- `bench_compressed_block_round_trip/compress/256` (ASCII encode path,
  `CompactRow::from_row` / `encode_tchar`): profile the base against HEAD. If `TChar`'s alignment
  change (1 -> 4, from `ClusterId(u32)`) is the cause, store `ClusterId`'s payload as `[u8; 4]`
  (alignment 1), keeping its API. Any other fix that changes the ruled design is proposed first.
- `buffer_insert_chunks/insert_chunks_1000_mixed`: page-fault counts, base against HEAD, with
  and without `MALLOC_TRIM_THRESHOLD_`, to establish whether it is the same glibc trim artifact
  as `_combining`. If it is, it is recorded and the pin stands for both rows; if not, the cause
  is found and fixed.
- Explain or fix each of `bench_parse_sgr_heavy/parser_push_sgr/4097` (+5.0%),
  `bench_lf_heavy_bce/lf_4100_times_bce` (+4.7%) and the `scrollback_memory_realworld_*` timings
  (+8.8% / +9.9% on re-run).

Gate: a quiet-machine capture scoped to `bench_compressed_block_round_trip`,
`buffer_insert_chunks` (with and without the pin), `bench_parse_sgr_heavy`,
`bench_lf_heavy_bce`, `scrollback_memory_realworld_*` and `bench_alternate_screen_switch`, both
sides, with 134.3c's settings. A confirmed hot-path regression over 5% is a stop.

**Done (134.3d).** Commit `62e0638f`; findings below; the scoped gate passed (benchmark record).

**Findings (134.3d).** Profiles and counters only (Task 135 active):

- `compress/256`: not the alignment. A standalone harness over the same 256x120 rows shows
  134.3c executing fewer instructions and cycles than the base in `CompressedBlock::from_rows`;
  in the bench the extra time is allocator work from growing a per-row `Vec<u8>`
  (`_int_realloc` 4.09% -> 4.85%, `_int_free_create_chunk` 1.19% -> 1.96%), which depends on
  heap layout. Fix: `CompactRow::write_bytes` serialises into a caller's buffer and
  `from_rows` pre-sizes one buffer for all rows (format unchanged); the harness now runs at
  969k instructions per iteration against 1.85M for the base. `ClusterId` unchanged.
- `insert_chunks_1000_mixed`: the same glibc trim artifact as `_combining`. Unpinned, its share
  of a whole-group run is about 2.7M page faults (base) against 4.2M (134.3c); pinned, 128,991
  against 128,064, and `brk` calls 3,336 on both. The largest freed corpus chunk is smaller with
  the 16-byte `TChar` (9.97 MB against 10.49 MB), which lowers glibc's dynamic thresholds. The
  pin stands for both rows.
- `parser_push_sgr`: no code change on the path since the base (`ansi.rs`, `ansi_components`
  untouched); instruction count per iteration equal, the only profile difference an inlining
  decision. Treated as layout noise.
- `lf_heavy_bce`: instructions per iteration 43.89M against 44.25M; the same profile shape; a
  cache-missing per-cell load in `Vec<Cell>::drop` in both. Memory layout, no code cause.
- `scrollback_memory_realworld_*`: 97% of samples in `Buffer::heap_bytes`, unchanged code over
  72-byte cells; pinned counters equal across three runs. Not reproduced.

#### 134.4 — The `unicode_cells` module and width types

Split into 134.4a (generator, vendored data, generated tables) and 134.4b (the module), each
its own commit, so the generated tables are reviewed against the data before any logic
consumes them.

##### 134.4a — `cargo xtask unicode-tables`, vendored Unicode 17 data, generated tables

Scope: new `xtask/src/unicode_tables.rs` (generator module), `xtask/src/main.rs` (subcommand
wiring), `xtask/Cargo.toml` (only if needed), vendored files under
`freminal-common/data/unicode-17/` (`EastAsianWidth.txt`, `emoji-sequences.txt`,
`DerivedGeneralCategory.txt`, `GraphemeBreakTest.txt`, byte-exact from
`https://www.unicode.org/Public/17.0.0/`), the generated
`freminal-common/src/buffer_states/unicode_cells/tables.rs` (plus a minimal
`unicode_cells/mod.rs` that declares it and `freminal-common/src/buffer_states/mod.rs` so it
compiles), `ATTRIBUTIONS.md` ("Data tables" entry), and the least-invasive exclusion that
keeps the pre-commit text fixers off `freminal-common/data/` (`flake.nix` `extraExcludes`
and/or `.gitattributes`), proved by committing the files through the hooks unmodified.

What:

- The generator reads the four vendored files and emits `tables.rs` with a header saying it is
  generated by `cargo xtask unicode-tables` and must not be edited, naming the source files,
  Unicode 17.0.0 and the Unicode-3.0 licence (pointing to `ATTRIBUTIONS.md`).
- Tables (sorted, non-overlapping, coalesced `(u32, u32)` ranges, looked up by binary search):
  - `WIDTH_ZERO` and `WIDTH_TWO`: the spec's rules applied literally in priority order (Design,
    "Width source"). Everything not listed is width 1. Expected at Unicode 17: about 336 zero
    ranges (2,702 code points) and 126 two ranges (182,911 code points). Wide marks
    (`302A..302F`, `3099..309A`, `16FE4`, `16FF0..16FF1`) and emoji modifiers `1F3FB..1F3FF`
    are width 2 by priority. `Other_Default_Ignorable_Code_Point` gets no special treatment
    (width 1 unless `M*` / `Cf`). The CJK range clause is applied (and adds nothing at 17).
  - `EMOJI_VS16_WIDENS`: the 207 code points of `XXXX FE0F ; Basic_Emoji` lines (116 ranges).
  - `EMOJI_VS15_NARROWS`: the 1,193 single code points of the other `Basic_Emoji` lines
    (80 ranges).
  - `INVALID`: `Cc` and `Cs` from `DerivedGeneralCategory.txt` plus the 66 noncharacters.
- `GraphemeBreakTest.txt` is vendored for 134.4b's conformance test; the generator does not
  read it.
- Drift guard: an xtask unit test (or a `freminal-common` test reading the vendored files)
  regenerates in memory and asserts byte equality with the committed `tables.rs`.
- Generator unit tests on tiny inline inputs: range parsing, coalescing, priority order.
- Spot-check test (in `freminal-common`, over the generated tables): `1F1E6` 2, `17D8` 1,
  `17A4` 1, `0903` 0, `0600` 0, `00AD` 0, `200B` 0, `3099` 2, `1F3FB` 2, `261D` 2, `1160` 1,
  `FFA0` 1, `115F` 2, `4E00` 2, `0041` 1; `2764` in VS16, `1F600` in VS15, `0023` in neither.

Verification adds: `cargo xtask unicode-tables` leaves the tree unchanged (`git status`
clean after running it).

**Done (134.4a).** Commit `0fff9540`. Table counts match 134.1 exactly (zero 336 ranges / 2,702
code points, two 126 / 182,911, VS16 116 / 207, VS15 80 / 1,193; invalid 21 / 2,179). Vendored
files committed byte-exact through the hooks (excluded in `flake.nix` `extraExcludes`,
`-text` in `.gitattributes`). Tables are `pub const` in the private `tables` module (clippy's
`redundant_pub_crate`).

##### 134.4b — The `unicode_cells` module and width types

Scope: `freminal-common/src/buffer_states/unicode_cells/mod.rs`, new
`freminal-common/src/buffer_states/cell_width.rs`, `freminal-common/src/buffer_states/mod.rs`,
new `freminal-common/tests/unicode_cells_conformance.rs`.

What: the types and pure functions from "Design": `CellWidth`, `WidthSource`,
`codepoint_width(char) -> CodepointWidth { Zero, One, Two }` (table lookup only),
`is_discarded(char) -> bool` (rule 2 `INVALID` plus NUL), `continues_cluster(cell_text: &str,
c: char) -> bool` (UAX29 C1-1 via `unicode-segmentation`), the VS15 / VS16 / SpacingMark
effects, `MAX_CELL_BYTES = 256`, and `Segmenter::segment` with `PrevCell`, `Attach`,
`Cluster`, `Segmented`. Nothing outside `freminal-common` uses the module yet; it is exercised
by tests only. Parameters from 134.1:

- VS16 (`FE0F`) widens a width-1 cell to 2 only when the cell's text ends in a code point of
  `EMOJI_VS16_WIDENS` immediately followed by the VS16, the cell is not already wide, and its
  width source is `Natural`. VS15 (`FE0E`) narrows a width-2 cell to 1 only when the cell's
  base is in `EMOJI_VS15_NARROWS` and its width source is `Natural`. Either selector is
  appended to the cell's text regardless.
- SpacingMark with width: exactly `U+0E33` and `U+0EB3` (hard-coded; `unicode-segmentation`
  exposes no Grapheme_Cluster_Break property). When either attaches to a narrow, natural-width
  cell, the cell widens to 2.
- `PrevCell` carries the cell's text, width and `WidthSource`; `Attach` carries the new text
  and width, so the buffer (134.10) knows whether a width change happened.
- A zero-width code point with no previous cell is discarded (spec step 5); a code point with
  a boundary but width 0 attaches (step 8).
- A cluster whose bytes would exceed `MAX_CELL_BYTES` does not grow: further code points that
  would attach are discarded (kitty drops combining characters past its per-cell limit).
- `TChar` construction for clusters uses `TChar::from_cluster` (134.3).
- Cluster table (134.3b): `Segmenter::segment` takes `&mut ClusterTable` and builds every
  `Attach` / `Cluster` text with `TChar::from_cluster(&str, &mut ClusterTable)`; a full table
  yields U+FFFD. `PrevCell` carries the previous cell's text already resolved to `&str` by the
  caller. `MAX_CELL_BYTES` is `cluster_table::MAX_CLUSTER_BYTES` (one constant, not two).

Deliverable: unit tests for every rule class and every D4–D9 case; a conformance test that
feeds every line of the vendored `freminal-common/data/unicode-17/GraphemeBreakTest.txt`
through `Segmenter` (with rule 8's zero-width attach disabled by a test-only entry point) and
compares boundaries; tests for the VS15/VS16/SARA AM rules with `WidthSource::Natural` and
`Explicit`; the 256-byte cap; a test asserting `unicode_segmentation::UNICODE_VERSION` is
`(17, 0, 0)`.

**Done (134.4b).** Commit `4fc456aa`. Conformance 766 / 766 vectors. `unicode-segmentation`
1.13.3's `GraphemeCursor` misses the boundary after a Prepend character when the new code point
is handed over alone with separate pre-context (U+06DD then CR / LF / NUL);
`continues_cluster` hands over the cell's last code point together with the new one, pinned by
`control_after_prepend_is_a_boundary`. A printable-ASCII tail is emitted in bulk once the
preceding cell ends in ASCII.

#### 134.5 — `CellRole` and `WidthSource` on `Cell` (refactor)

Scope: `freminal-buffer/src/cell.rs`, `freminal-buffer/src/compact_row.rs`,
`freminal-buffer/src/row.rs`, every `freminal-buffer` file using `is_head()` /
`is_continuation()` / `Cell::from_parts`, `freminal-buffer/tests/*`, and
`fuzz/fuzz_targets/compact_row.rs`.

What: replace the two bools with `role: CellRole` and add `width_source: WidthSource`.
`is_head()` / `is_continuation()` become methods over the role; add `Cell::columns() -> usize`
(Narrow 1, WideHead 2, WideContinuation 0). `Cell::new` still derives the role from
`TChar::display_width` in this subtask. `CompactRow`'s run byte encodes role and source and
`from_bytes` rejects unknown values. Delete the impossible-state test (`cell.rs:208`) and
rewrite the flag tests for the enum. No behaviour change.

#### 134.6 — The buffer reads stored widths

Scope: `freminal-buffer/src/cell.rs`, `freminal-buffer/src/row.rs`,
`freminal-buffer/src/buffer/mod.rs`, `freminal-buffer/src/buffer/resize_and_alt.rs`,
`freminal-terminal-emulator/src/terminal_handler/mod.rs` (`insert_text_irm_aware` only),
and their tests.

What: `Cell::new(value, format, width: CellWidth, source: WidthSource)`; add
`Buffer::insert_clusters(&[Cluster])`; keep `Buffer::insert_text(&[TChar])` as the wrapper
from "Design". Every width recompute site in `freminal-buffer` and `insert_text_irm_aware`
(`row.rs` `row_width`, `insert_text_with_limit`, erase range, delete-cell boundaries;
`buffer/mod.rs` `skip_unplaceable_glyphs`, `text_col_span`; reflow in `resize_and_alt.rs`)
reads `Cell::columns()` or the cluster's stored width. Natural widths still come from
`TChar::display_width` via the wrapper, so output is unchanged in this subtask.
Cluster table (134.3b): `insert_text`'s natural widths for a `Cluster` come from the width
packed in its `ClusterId`, so the wrapper needs no table; `insert_clusters` takes widths from
the clusters.

Interim width mapping (maintainer ruling, 2026-11-22): the wrapper maps a natural width of 0 or
1 to `Single` and 2 or more to `Double`. The only output change in 134.6 is U+17D8 (KHMER SIGN
BEYYAL), which `unicode-width` gives width 3: it goes from three columns to two, pinned by a
test. 134.10 takes it to 1 through the generated tables (D7).

**Done (134.6).** `Cell::new` takes the width; `Buffer::insert_clusters` /
`Row::insert_clusters` are the insert path and `insert_text` the wrapper (`natural_cluster`);
every listed width site reads `Cell::columns()` or the stored width. U+17D8 pinned at two
columns. Cleanup entries 134.C3 (wrapper allocation) and 134.C4 (`row_width`) recorded.

#### 134.7 — `TerminalSnapshot::visible_widths`

Scope: `freminal-buffer/src/buffer/flatten.rs`, `freminal-terminal-emulator/src/snapshot.rs`,
`freminal-terminal-emulator/src/interface.rs` (snapshot assembly only), and tests.

What: add `widths: Vec<u8>` to the row cache entry built by `flatten_row` alongside `chars`,
merged and cached exactly like `chars`; add `visible_widths: Arc<Vec<u8>>` to
`TerminalSnapshot`, shared on the clean path like `visible_chars`. Tests prove
`visible_widths.len() == visible_chars.len()` for mixed-width content, scrollback views and
the clean path.
Cluster table (134.3b): `TerminalSnapshot::clusters` already exists; `visible_widths` is
built beside it and needs no table.

**Done (134.7).** Widths are `Cell::columns()` per `visible_chars` entry (continuations are
not entries), 0 at `NewLine`; carried through the row cache, `MergeCache`, the incremental
paths and the alternate-screen stash; `heap_bytes` counts them; a width change re-stamps a row.
The owned-`Vec` test/bench APIs keep their four-element shape. 134.C5 recorded.

#### 134.8 — The GUI uses `visible_widths`

Scope: `freminal/src/gui/terminal/coords.rs`, `freminal/src/gui/view_state.rs`,
`freminal/src/gui/search.rs`, `freminal/src/gui/shaping.rs`, their callers' signatures, their
tests, `freminal/Cargo.toml`.

What: every width computation in the GUI crate reads `visible_widths` (`flat_index_for_cell`,
`collect_row_cells`, `extract_row_string`, `byte_range_to_display_cols`, the shaping run
builder). `shape_placeholder_line` (chrome text, not terminal cells) calls
`unicode_cells::codepoint_width`. `unicode-width` is removed from `freminal/Cargo.toml`
(134.1 ruling O1: the dependency is dropped from the workspace; `freminal-common` follows in
134.12).
Cluster table (134.3b): every GUI read of cell text resolves through `snapshot.clusters`
(`as_bytes_with` / `display_with`); widths never consult the table.

Scope extension (maintainer ruling, 2026-11-22): search runs over the `SearchCorpus`, not the
snapshot, so `SearchCorpus` gains `widths: Vec<u8>` (`freminal-terminal-emulator/src/io/mod.rs`;
one per `chars` entry, 0 at `NewLine`), filled from `Cell::columns()` in
`TerminalHandler::search_corpus()` (`terminal_handler/mod.rs`, that function only).
`search.rs` uses the corpus widths, `byte_range_to_display_cols` sums the matched cells' stored
widths, and a test shows a match after a wide cell and after a zero-width-attached cell
highlights the right columns.
Second extension (same day): `freminal-buffer/src/buffer/flatten.rs`, limited to two new `pub`
methods returning widths with chars and tags (`scrollback_as_tchars_tags_widths`,
`visible_as_tchars_tags_widths_full_merge`), the existing four-element methods delegating to
them. The shaping line cache now hashes widths: 134.13 calls out the shaping groups.

Verification adds: `cargo machete`.

**Done (134.8).** Every GUI width read uses `visible_widths` or the corpus widths;
`shape_placeholder_line` uses `codepoint_width` (Zero maps to 1 for chrome text); the shaping line
cache hashes widths; search columns come from stored widths (an undecodable cell advances its
columns and reads as U+FFFD); `unicode-width` removed from `freminal/Cargo.toml`.

#### 134.9 — Lossy decode and code point filtering (D3, D11)

Scope: `freminal-terminal-emulator/src/terminal_handler/mod.rs` (`handle_data`),
`freminal-terminal-emulator/src/ansi.rs` (only the C0 routing 134.1 names),
`freminal-common/src/buffer_states/unicode_cells/mod.rs` (decode helper), and tests.

What: invalid UTF-8 is replaced per maximal subpart with U+FFFD instead of dropping the chunk;
a grapheme over 16 bytes no longer drops the chunk (it becomes `Cluster`, bounded by the
256-byte cap); NUL, invalid code points and the C0 controls 134.1 lists are discarded rather
than becoming cells. The held-back partial UTF-8 sequence at a chunk boundary
(`state/internal.rs`) keeps working. Each fixed input gets a regression test and a reproducer
under `fuzz/regressions/` per `freminal-trust-boundary`. Parameters from 134.1:

- The decode helper uses `<[u8]>::utf8_chunks` (or `String::from_utf8_lossy`), which
  substitutes one U+FFFD per maximal subpart; tests use Unicode Table 3-8's vector
  (`61 F1 80 80 E1 80 C2 62 80 63 80 BF 64` -> `a FFFD FFFD FFFD b FFFD c FFFD FFFD d`) plus
  `F0 80 80` (3), `ED A0 80` (3), `F4 90 80 80` (4), `C0 AF` (2). Truncated tails never reach
  the handler (`state/internal.rs` holds them back), so the helper does not need a streaming
  mode.
- `ansi.rs` ground state (`ansi_parser_inner_empty`) ignores the 19 unassigned C0 bytes that
  currently fall through to `Data` (20 bytes; 134.1's count of 19 was an off-by-one): `01..04`,
  `06`, `10..17`, `18` (CAN), `19`, `1A` (SUB),
  `1C..1F`. CAN and SUB keep cancelling sequences in the states that already handle them.
  VT52 ground uses the same function and gets the same behaviour. C1 routing is unchanged.
- In the handler, after decoding, `unicode_cells::is_discarded` drops `Cc` (so UTF-8-encoded
  U+0080..U+009F), surrogates (cannot occur in a `str`), the 66 noncharacters and NUL. Raw
  8-bit C1 bytes that the parser passes as `Data` under S7C1T become U+FFFD via the lossy
  decode. Parser-level tests that pin `Data(b"\x9b6n")` stay as they are.
- Cluster table (134.3b): decoded clusters of 15–256 bytes are interned in the buffer's table;
  `TCHAR_MAX_GRAPHEME_LEN` (16) is removed and the 256-byte `MAX_CLUSTER_BYTES` is the only
  per-cell cap; a cluster over the cap, or a full table, stores U+FFFD (payload-free debug log).
  `fuzz/regressions/` reproducers cover a 257-byte cluster and table exhaustion.

**Done (134.9).** `unicode_cells::decode_terminal_text` (lossy, borrows when clean, drops
discarded code points); `TChar::from_str_lossy`; `TCHAR_MAX_GRAPHEME_LEN` removed; the 20
unassigned C0 bytes ignored in ground state; three `terminal_state` reproducers. 10 of the 12 new
handler tests fail on the previous code (the two others guard unchanged behaviour). Cleanup
entries 134.C6, 134.C7, 134.C8.

#### 134.10 — Per-code-point attach in the insert path (D1, D2, D4–D9)

Scope: `freminal-terminal-emulator/src/terminal_handler/mod.rs` (`handle_data`,
`handle_data_with_placeholders`, `last_graphic_char`), `freminal-terminal-emulator/src/terminal_handler/edit_ops.rs`
(REP), `freminal-buffer/src/buffer/mod.rs`, `freminal-buffer/src/row.rs`, new
`freminal-terminal-emulator/tests/unicode_cells_split_chunks.rs`, and tests.

What: `handle_data` runs `Segmenter` with `Buffer::previous_cell_for_attach()`, applies the
`Attach` with `Buffer::apply_attach`, then `Buffer::insert_clusters`. The ASCII fast path is
kept: an all-printable-ASCII chunk only consults the segmenter for its first byte (the
previous cell may end in a Prepend code point). `last_graphic_char` stores the cluster with
its width. Zero-width code points with no previous cell are discarded; a zero-width cell
never takes a column (D2). Edge semantics are 134.1 item 3's, fixed as:

- **Previous cell** (`previous_cell_for_attach`): `x-1` on the cursor row, the last column when
  pending-wrap, or the previous row's last cell when `x = 0` and that row soft-wrapped. A
  position past the row's stored cells is "no previous cell"; a stored `TChar::Space` (erased
  or written) is a previous cell (ruling O3, differs from kitty). If the previous position is a
  wide continuation, the target is its head.
- **Widening attach, room available** (`x+1 < limit` from the head): the cell becomes a wide
  head, the next column becomes its continuation, overwriting whatever was there (a wide
  character there is erased whole, its other half blanked). The new continuation takes the
  current format. The cursor moves `+1`.
- **Widening attach in the last column**, DECAWM on and a wrap possible: the old cell becomes a
  blank (default format), the row is marked soft-wrapped, the cursor moves to the next row
  (scrolling if needed) and the widened cluster is written at `x = 0..1`; cursor at `x = 2`.
  DECAWM off (or no line feed possible at the bottom of a non-scrolling region): the widened
  cluster is written over `limit-2..limit-1` and the cursor is left pending-wrap.
- **Narrowing attach (VS15)**: the head becomes narrow; the continuation becomes a blank that
  keeps its format and the row's soft-wrap state. The cursor moves back one column only if it
  is on the same row and at or after the old end of the character.
- **Non-widening attach**: the cursor does not move.
- **U+17D8**: 134.6 left it two columns wide (interim mapping); the generated tables give it
  width 1 here (D7), and a test pins the change.
- **Image / placeholder cells**: no special case; a later diacritic attaches to U+10EEEE's text
  without re-stamping the image (Design, "Unicode placeholders").
- **Cluster table (134.3b):** `previous_cell_for_attach` resolves the previous cell's text
  through the buffer's table; `apply_attach` interns the new text (so attaching to a 14-byte
  `Utf8` that grows past 14 bytes becomes a `Cluster`); `last_graphic_char` stores the `TChar`
  (a `Copy` id into the same table).

Deliverable: integration tests that split each of these across two `Data` chunks and across
an SGR: combining mark, VS16, VS15, ZWJ emoji, RI pair, SARA AM, Prepend + letter; plus a
soft-wrap previous-cell case, a CUP-then-combining-mark case and a DECAWM case.

**Done (134.10).** `Buffer::previous_cell_for_attach` / `apply_attach` and the
`Segmenter` in `handle_data`; `last_graphic_char` is a `Cluster`; REP repeats it with its width
and, after an attach-only chunk, repeats the attached cell's full cluster (maintainer ruling).
An attach onto an image cell leaves it unchanged (134.C9). An attach does not honour IRM (a
widening VS16 overwrites the next cell, as kitty does). A grapheme growing past the 256-byte cap
keeps the code points that fit. No production path calls the `insert_text` wrapper per chunk
(134.C3 done). U+17D8 is width 1. Cleanup entries 134.C10 and 134.C11.

#### 134.11 — DECAWM off overwrites the last column (D12)

Scope: `freminal-buffer/src/buffer/mod.rs` (`insert_text` / `insert_clusters` pre-wrap and
leftover paths) and tests.

What: with DECAWM off, each cluster that does not fit overwrites the last column(s) per
134.1 item 4, instead of the remaining text being discarded. Rewrite
`insert_text_no_auto_wrap_discards_excess` to pin the new behaviour under a new name.
Parameters from 134.1 (kitty and the spec; xterm differs only for the wide case):

- A cluster of width `w` that does not fit at the cursor is drawn at `limit - w` (the wrap
  limit honours DECLRMM and DECDWL/DECDHL halving as today), overwriting what is there (a wide
  character partly covered is erased whole). The cursor ends pending-wrap (`x = limit`).
- So a narrow stream past the margin leaves its last character in the last column, and a wide
  character with one column left covers the last two columns.
- A cluster wider than the whole line (width 2 on a 1-column line) is discarded.
- Turning DECAWM off while pending-wrap keeps the pending state; the next cluster overwrites
  the last column. Turning it back on before the next cluster wraps as usual.
- Tests: narrow stream, wide at one-remaining, pending-wrap then DECAWM off, DECLRMM margin,
  double-width line.

**Done (134.11).** `Buffer::overwrite_last_columns` replaces both `NoAutoWrap` discard exits:
constant cost per overflowing run (the last placeable cluster, plus the last wide one when the
last is narrow), proved equivalent to drawing each cluster in turn by an exhaustive test. Three
emulator tests that pinned the discard behaviour were rewritten.

#### 134.12 — Delete the remaining width recomputes

Scope: `freminal-common/src/buffer_states/tchar.rs` and any remaining caller found by
`grep -rn "display_width\|unicode_width\|unicode_segmentation"` outside `unicode_cells/`,
plus `freminal-common/Cargo.toml`, the workspace `Cargo.toml` and `Cargo.lock`.

What: `TChar::display_width` and `TChar::from_vec` / `from_vec_of_graphemes` are removed or
reduced to calls into `unicode_cells`; no crate other than `freminal-common` depends on
`unicode-segmentation`, and `unicode-width` is removed from `freminal-common/Cargo.toml` and
the workspace dependency table (ruling O1). It may remain in `Cargo.lock` only as a transitive
dependency of a third-party crate.

Verification adds: `cargo machete`; the grep above returns only `unicode_cells/`.
Cluster table (134.3b): once every cell carries its stored width (134.6), the width bits packed
into `ClusterId` are removed if nothing reads them, or kept and documented if `insert_text`'s
wrapper still does.

**Done (134.12).** `TChar::display_width` replaced by table-free `TChar::natural_width`
(`unicode_cells::natural_width`, sharing the `Segmenter`'s width-effect code); cluster ids pack
the kitty natural width; `unicode_cells::graphemes` is the only grapheme splitter;
`unicode-width` removed from the workspace and `Cargo.lock`; only `unicode_cells/` references
`unicode_segmentation`. 134.C4 and 134.C7 done.

#### 134.13 — After-capture and comparison

Scope: none edited except this plan's benchmark record (by the orchestrator).

Shaping groups (`shaping_ligatures`, `shaping_crossframe`, `shape_placeholder_line`) are called
out explicitly in the comparison: 134.8 added widths to the shaping line-cache hash.

What: re-run every benchmark captured in 134.2 and compare. **Gate (maintainer, 2026-11-22):**
the 5% hot-path rule of 134.3's tightened gate applies (parser/handler, buffer insert,
flatten/snapshot, reflow, compact/LZ4 groups): a regression over 5% confirmed on re-run is a stop,
reported with the numbers before the task merges. Settings as 134.3c (pinned
`MALLOC_TRIM_THRESHOLD_`, larger samples for the gated groups, `buffer_insert_chunks` also
unpinned), base re-captured at `f171cf67`.

#### 134.13b — Profile and fix the 134.13 regressions

Added by the maintainer after the 134.13 gate fired (2026-11-22). Run like 134.3c.

Targets (confirmed over 5% on both runs, gated groups): the snapshot clean path
(`build_snapshot_80x24_clean`, `snapshot_10k_scrollback_clean`, `command_blocks/clean/0`),
`command_blocks/text_change/*`, `render_terminal_text_snapshot` after-feed rows, flatten
(`lf_then_flatten_steady_state/24`, `scroll_into_compressed_region`, `flatten_url_heavy`),
`bench_handle_sgr_indexed`, `bench_sustained_output_at_capacity/seq_200_burst`,
`feed_data_ansi_heavy/240_lines`; plus `bench_alt_screen_transition_e2e` and the
`shaping_ligatures` rows (perf decides whether hashing widths in the shaping line cache costs
anything, separately from that group's noise).

Method: `perf` profiles of the base (`f171cf67`) against HEAD while Task 135 works; causes
recorded here with evidence. Fixes stay within the ruled design. Candidates named by the
maintainer: skip the previous-cell lookup when the chunk's first code point is printable ASCII
and the previous cell cannot be continued by it; no zeroed scratch copy of the previous cell's
text; share or reuse the widths vectors; avoid the second `Arc` clone where possible. Any design
change is proposed first.

Gate: a scoped quiet-machine capture of the affected groups, 134.3c's settings, the 5% hot-path
rule confirmed on re-run.

**Findings (134.13b).** User-mode instruction counts (`perf stat -e instructions:u`, repeatable
under load) and symbol profiles, base / 134.13 / fix:

- Snapshot clean path: one extra `Arc` pair for `visible_widths`, plus `visible_row_epochs`
  allocating twice per snapshot. `MergeCache::row_epochs` is now `Arc<[u64]>` (a refcount bump):
  `build_snapshot_80x24_clean` 1,872 / 1,901 / 1,562, 10k-scrollback clean 2,111 / 1,803 / 1,568.
  The widths `Arc` stays (removing it changes the snapshot type).
- Dirty merge and flatten: a per-row `widths` `Vec` and unsized growth. Rows now store
  `wide_heads` (indices of wide cells; no allocation for an all-narrow row) and the merge expands
  them; capacities are reserved. `text_change/500` 52,336 / 58,149 / 50,459;
  `lf_then_flatten/24` 31,303 / 35,200 / 31,472 (buffer-level harness; criterion's setup swamps
  this row); `flatten_url_heavy` 1.30M / 1.42M / 0.95M.
- Handler: per-chunk `codepoint_width` table search, a grapheme cursor for ASCII pairs, a full
  decode scan, a zeroed scratch copy. Printable-ASCII shortcuts in `codepoint_width`,
  `continues_cluster` and `decode_terminal_text` (each proved equal to the general path over
  every ASCII input / pair); an ASCII tail emitted straight to clusters; the previous-cell
  context skipped when the chunk starts with printable ASCII and the previous cell is a single
  ASCII cell (a Prepend previous cell still takes the general path; pinned by an exhaustive
  split test). `sgr_indexed` 1.61M / 1.78M / 1.56M, `ansi_heavy/240` 44.2M / 46.8M / 43.7M,
  `seq_200_burst` ~410M / ~418M / ~343M.
- `shaping_ligatures`: hashing widths costs nothing (`shape_visible_cache_hit` 99.8k / 99.1k /
  99.4k); the wall-time swing is per-iteration fontdb setup (about 65% of that group's profile).
  No shaping change.
- `Buffer::insert_text`'s per-call `Vec<Cluster>` (benches and tests only) leaves `lf24` at
  +0.5% instructions; not changed.

#### 134.13c — Profile `seq_200_burst` and `alt_screen_transition_e2e/leave`

Added by the maintainer after the 134.13b scoped gate fired (2026-11-23). No gate waiver.

Targets: `bench_sustained_output_at_capacity/seq_200_burst` (+7.4% / +11.0%, with ~16% fewer
instructions than the base) and `bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24`
(+6.8% / +6.1%).

Method: `perf stat` (cycles, instructions, cache and branch misses, page faults) and
`perf record -e cycles` on the base (`f171cf67`) and HEAD while Task 137 works; no gate numbers.
If the cause is an allocator or memory-layout effect, the evidence (page faults, counters, and a
demonstration that a `MALLOC_*` pin or a layout perturbation moves it) and a proposal go to the
maintainer; otherwise the fix stays within the ruled design.

Gate: a scoped quiet-machine capture of both groups, 134.3c's settings, the 5% hot-path rule
confirmed on re-run.

**Findings (134.13c).** No code cause; no code change. A standalone harness (fixed iterations,
counters gated to the timed region with `perf stat --control`) on the base and HEAD, pinned:
`seq_200_burst` instructions -0.4%, cycles -1.1%, cache misses -14%, L1 misses -10%, dTLB
misses -5%, page faults and allocations (610 / 610) equal; `leave_alt_to_primary` instructions
-0.3%, cycles +0.3%, cache misses -15%, dTLB misses -19%, live memory 11% lower. The
`leave_alt` timed region is about 85% the emulator drop (`Vec<Cell>` drop glue and glibc `free`),
because `iter_batched` drops the input inside the timed span. The criterion binaries show a
stable +3% on `leave_alt` that the harness does not, and it follows glibc's tcache setting
(`GLIBC_TUNABLES=glibc.malloc.tcache_count=0` -0.5%, `=65535` -27.7%) and not the `MALLOC_*`
pins or function alignment; `seq_200_burst`'s sign flips across settings (-7.7% to +5.4%).
Conclusion: free-list / heap-state sensitivity of the drop path. Proposal to the maintainer.

**Rulings (maintainer, 2026-11-23).** `bench_alt_screen_transition_e2e` (all three ids) moves
to `iter_batched_ref`, so the emulator drop leaves the timed span: the old figures measured
mostly the drop (about 85% of the timed region was `Vec<Cell>` drop glue and glibc `free`,
above). The identical edit is applied, uncommitted, to `freminal-terminal-emulator/benches/
buffer_benches.rs` in the base worktree (`f171cf67`) for the comparison; the diff is the
`test: 134.13c` commit's (both changes: `b.iter_batched(` -> `b.iter_batched_ref(` and
`|mut emulator| {` -> `|emulator| {` in the three ids, plus a three-line comment), verified
line-identical. `seq_200_burst` gets a scoped quiet re-capture with higher samples; if still over
5% confirmed, a deeper investigation of the criterion binary follows.

**Done (134.13 line).** 134.13 captured; 134.13b (`e236947d`) and 134.13c (`333eed19`) fixed
and re-measured; the final scoped gate passed (benchmark record).

#### 134.14 — Fuzz targets and corpus

Scope: `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/fuzz_targets/compact_row.rs`,
`fuzz/regressions/`, `fuzz/seeds/` (if present).

What: seeds for split clusters, invalid UTF-8, long clusters at the 256-byte cap and
`Cluster` round trips; a short fuzz run of both targets.
Cluster table (134.3b): `Cluster` round trips mean `u32` ids through `CompactRow`; seeds include
out-of-range ids and table exhaustion.

Verification adds: `nix develop .#fuzz --command cargo xtask fuzz-replay`, and
`nix develop .#fuzz --command cargo xtask fuzz <target> --time 300` for both targets.

**Done (134.14).** Nine `terminal_state` seeds (split clusters, invalid UTF-8, the cap, C0,
DECAWM off, DECLRMM), four `compact_row` seeds (u32 cluster ids incl. out of range, every
role/source class), one regression. `fuzz-replay` passes; 300 s runs: `terminal_state` 112,066
runs (cov 15,858, ft 68,859), `compact_row` 5,354,951 runs (cov 1,123, ft 4,961), no crashes.

#### 134.15 — Documentation

Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md`, `Documents/ESCAPE_SEQUENCE_COVERAGE.md`,
`Documents/ESCAPE_SEQUENCE_GAPS.md` (only rows for C0 handling and DECAWM that 134 changes).

What: the width algorithm's status (Unicode 17, kitty-conformant, the cap), and the changed
C0 / DECAWM rows per `freminal-escape-sequence-docs`. The deliberate differences from kitty
are listed: a mark after an erased cell attaches (ruling O3); `Other_Default_Ignorable` code
points that are not `M*` / `Cf` are width 1 (ruling O4).

Verification: `cargo xtask lint-markdown`.

**Done (134.15).** `KITTY_PROTOCOL_REFERENCE.md` "Splitting text into cells" (status, the four
differences from kitty, where it lives); `ESCAPE_SEQUENCE_COVERAGE.md` C0, DECAWM and a new
"Text and Width" subsection; `ESCAPE_SEQUENCE_GAPS.md` header only (no gap row covered these).

#### 134.16 — Unicode version drift guard

Added by the maintainer after activation; runs last.

Scope: the generator and generated tables (`xtask/src/unicode_tables.rs`,
`freminal-common/src/buffer_states/unicode_cells/tables.rs`; the version constant only), a new
test in `freminal-common/tests/` (or beside the existing drift test), new
`.github/workflows/unicode-version-watch.yaml` (plus a script it calls, if any), new
`.opencode/skills/freminal-unicode-tables/SKILL.md`, and `agents.md` (one row in "Skills you
will need in this repo").

What:

1. The generated table exposes `UNICODE_VERSION: (u8, u8, u8)`, emitted by the generator from
   its version parameter. A test asserts it equals `unicode_segmentation::UNICODE_VERSION`, so
   a dependency bump that changes segmentation's Unicode version fails until the tables are
   regenerated (or the bump is held).
2. A weekly scheduled workflow (plus `workflow_dispatch`) fetches the kitty text-sizing spec
   page and extracts its "based on Unicode version N", fetches the latest Unicode version
   (`https://www.unicode.org/Public/UCD/latest/ReadMe.txt`), compares both against the pinned
   version read from the repo (not hard-coded a second time), and opens a labelled GitHub
   issue, deduplicated by title, when either differs. `gh` via `GITHUB_TOKEN`, with
   `permissions:` `issues: write`, `contents: read`. A fetch or parse failure fails the job
   visibly and opens no issue. Scripts follow `shebang-env-discipline`; the workflow passes
   `actionlint`.
3. Skill `freminal-unicode-tables` (frontmatter in the existing skills' format, description
   "Use ONLY when working in the freminal repository AND ..."): why the version is pinned to
   kitty's spec (cursor desynchronisation if freminal is ahead of the application's idea of
   widths), the upgrade procedure (vendor new UCD files under `data/unicode-N/`, run
   `cargo xtask unicode-tables`, run the conformance and drift tests, re-check kitty's spec text
   for rule changes, update `KITTY_PROTOCOL_REFERENCE.md` and `ATTRIBUTIONS.md`, bump together
   with `unicode-segmentation`), and what a watcher issue means.

Verification: the standard suite, `cargo xtask lint-markdown`, the pre-commit hooks
(`actionlint`) on commit. The workflow itself cannot be run locally.

**Done (134.16).** `tables_and_segmentation_library_agree_on_unicode_version` compares the
tables' version with `unicode_segmentation::UNICODE_VERSION`; the watcher is
`.github/workflows/unicode-version-watch.yaml` calling `assets/ci/unicode-version-watch.sh`
(next to the repo's other CI scripts), with a `DRY_RUN=1` switch. Issues are deduplicated by
exact title across open and closed issues, so a deliberately closed issue is not reopened
weekly (titles carry both versions). The workflow was not run locally; a dry run against the
live pages reports kitty 17 and UCD 18.0.0, so its first run opens the "Unicode 18.0.0 is
released" issue. Skill `freminal-unicode-tables` and its `agents.md` row added.

#### 134.17 — Render a cell's whole cluster

Added by the maintainer after the final review (2026-12-05, from 134.C27). Contract sent to the
maintainer before implementation.

Problem: `shaping.rs` `tchar_to_char` hands the shaper only the first code point of each cell.
Before this branch a combining mark arriving in a later read got its own cell and was drawn;
now it attaches (correctly) and is not drawn. Attached Devanagari / Thai vowel signs, NFD
accents, Hebrew points, ZWJ emoji tails and Prepend + letter clusters lose everything after the
first code point on screen.

Scope: `freminal/src/gui/shaping.rs` (`segment_line`, `tchar_to_char` and its callers,
`build_shaped_glyphs`, the line hash if it needs to change), the glyph-to-vertex consumer of
`ShapedGlyph` in `freminal/src/gui/renderer/` only if per-glyph offsets need carrying, their
tests, and `freminal/benches/render_loop_bench.rs` (mechanical only). Reads the existing
`TerminalSnapshot::clusters` view and `visible_widths`; no snapshot, buffer or emulator change.
A need for anything beyond the GUI shaping input and glyph placement is a stop.

What:

- `segment_line` appends every code point of a cell (inline bytes or the cluster table, via
  `as_bytes_with`) to the run text. `char_widths` gets the cell's stored width for the cell's
  first code point and 0 for the rest, so column arithmetic (`cum_cols`) is unchanged and every
  glyph of a cell maps to that cell's columns.
- Face resolution stays per cell (the first code point picks the face, as today); the whole
  cluster is shaped in that face, so a mark stays with its base. No per-mark face switch inside
  a cell.
- Glyph placement: the first glyph of a cell sits at the cell's column as today; later glyphs of
  the same cell are placed at the cell origin plus the shaper's accumulated advances and its
  `x_offset` / `y_offset`, so marks land where the font positions them over their base.
  `source_char` / box-drawing routing applies only to single-code-point cells (unchanged).
- Ligatures across cells keep working (the shaper still sees the run as one string).
- Nothing changes for single-code-point cells: their run text, widths and glyphs are
  byte-identical to today (tested).

Deliverable tests (shaping level): `e` U+0301, `क` U+093F, Thai `ก` U+0E34, Hebrew `ש` U+05BC,
a ZWJ family emoji and `U+0600 a` each reach the shaper as all their code points (run text equal
to the cell text), map to the correct column span, and the mark glyph's position is the cell
origin plus the shaper's offset; a single-code-point line produces exactly today's runs and
glyphs; the line cache key distinguishes two cells that share a first code point.

Benchmarks (render path, `freminal-bench-table`): before/after on `shaping_ligatures`,
`shaping_crossframe`, `shape_placeholder_line`, `instanced_fg`, `instanced_fg_partial_dirty`,
`instanced_fg_atlas_rasterization`, `render_terminal_text_snapshot`, quiet machine, interleaved,
twice per side; the 5% hot-path gate confirmed on re-run.

Amendments (maintainer, 2026-12-05):

- A new render/shaping bench row whose lines contain clusters (marks, Indic and Thai vowel
  signs, ZWJ sequences, mixed with ASCII), added to `render_loop_bench.rs` and, uncommitted and
  identical, to the base worktree so the same workload runs on both sides. Its delta is
  reported as data (the base shapes first code points only, so it does less work); if over 5% it
  is reported with a profile, not a stop. The gate applies to the existing rows.
- A test confirms that selection copy (and search text, where it builds strings from cells)
  emits the full cluster, not the first code point. If it does not, the fix belongs to 134.17
  when it stays in the GUI text-extraction path; otherwise it becomes a scheduled cleanup entry.

Verification: the standard suite, `cargo xtask check-windows`, the captures above.

**Done (134.17; capture under 134.17b, gate passed).** `segment_line` appends every code point of a cell (width on
the first, 0 on the rest); a glyph belongs to the cell its cluster's char starts (handles merged
and unmerged harfrust clusters and right-to-left mark-before-base output); later glyphs of a
cell get width 0 and sit at the cell origin plus earlier advances and their own offsets (stored
in the run cache as em fractions, rebased with the rasterisation ppem); the renderer now applies
`ShapedGlyph::y_offset` on both glyph paths. Single-glyph cells are unchanged (pinned). Bench row
`shaping_ligatures/shape_visible_clusters` (50 rows of mark / Indic / Thai / Hebrew / ZWJ cells
alternating with ASCII), identical workload uncommitted in the base worktree (API-only
differences). Selection copy (`Buffer::extract_text`) and search (`extract_row_string`) already
emit whole clusters (tests added). Known limits: tall stacked marks can be clipped at the cell
top; a ZWJ sequence the face does not ligate draws its parts side by side.

#### 134.17b — Shaping cost of whole-cluster rendering

Added after the final capture (`c8a3442b`) failed the gate on shaping rows. Contract and record
in "134 benchmark record": the diagnosis, the user rulings for candidates A–D and E, the
`iter_batched_ref` methodology change, and the capture.

**Done.** A–D `abb1005a`, bench methodology `43823738`, E `e279ceae`; capture `50e190b9`
(gate passed), cluster-row profile `b8ddcbd3`.

### Cleanup entries (Task 134)

#### 134.C1 — Does the 18 -> 16-byte `TChar` change affect freminal's own heap trimming?

- **Surface point:** 134.3c (profiling `insert_chunks_1000_combining`); glibc's dynamic trim
  threshold shifted with the smaller `TChar`, doubling page faults in a benchmark sequence.
- **Impact:** unknown for real use. freminal runs its own `malloc_trim` discipline (idle-tick
  compaction, see `DESIGN_DECISIONS.md` on compact cell representation); if real workloads
  drop and regrow buffers the way the benchmark does, RSS churn or page-fault cost could rise.
- **Scope:** read-only investigation: where freminal calls `malloc_trim` and whether it sets
  `M_TRIM_THRESHOLD` / `M_MMAP_THRESHOLD`; whether any steady-state path frees and reallocates
  large `Vec<TChar>`s per frame or per batch (flatten caches, snapshot vectors, compaction).
- **Approach:** code reading plus, if needed, `perf stat -e page-faults` on
  `bench_sustained_output_at_capacity` and `render_terminal_text_bursty` at base and HEAD.
- **Verification:** findings recorded here. No code change; a real effect is a stop and report
  to the maintainer.
- **Schedule:** Task 134, immediately after the 134.3c gate capture and before 134.4.
- **Done (2026-11-22), no real-use effect.** Read-only finding: freminal calls `malloc_trim(0)`
  only from `release_freed_heap()` (`freminal/src/gui/pty.rs:54-68`), once per quiet settle
  after idle compaction and compression drain (`pty.rs:1424-1436`); no `mallopt`, no custom
  allocator. No steady-state path drops and rebuilds a multi-megabyte allocation the way the
  benchmark rebuilds a `Buffer` per iteration: the visible `Arc<Vec<TChar>>` (about 157 KiB at
  200x50) is rebuilt only when content changes and reused when idle; row caches and compact
  rows are small; LZ4 blocks are byte-encoded (independent of `size_of::<TChar>()`); the search
  corpus (up to about 32 MB) is built on demand while the search UI is open. glibc's dynamic
  thresholds adapt to whichever large allocation is freed first, which swamps an 11% size
  difference. No code change. The benchmark-methodology lesson is 134.C2.

#### 134.C2 — Document the glibc trim-threshold pin for buffer-rebuilding benchmarks

- **Surface point:** 134.3c / 134.3d / 134.C1. Benchmarks that drop and rebuild a large `Buffer`
  every iteration measure glibc's dynamic trim threshold as well as the code.
- **Impact:** future before/after comparisons on `buffer_insert_chunks` (and similar groups) can
  show allocator-layout swings of +25% unrelated to the change under test.
- **Scope:** documentation only: the before/after procedure note in `Documents/PROFILING.md`
  (or the `freminal-bench-table` skill, whichever holds bench methodology), stating when to pin
  `MALLOC_TRIM_THRESHOLD_` (identically on both sides) and how to check that the pin moves only
  the allocator-sensitive rows.
- **Verification:** `cargo xtask lint-markdown`.
- **Schedule:** Task 134, after 134.15 and before 134.16.
- **Done.** `Documents/PROFILING.md`, Tier 3, "Allocator-sensitive benchmarks": the pin, the
  pinned/unpinned check, instruction counts under load, and `iter_batched` dropping its input
  inside the timed span.

#### 134.C3 — `insert_text` wrapper allocates a `Vec<Cluster>` per call

- **Surface point:** 134.6. `Buffer::insert_text` / `Row::insert_text` map `&[TChar]` to a new
  `Vec<Cluster>` on every call; `handle_data` still reaches the buffer through it, so every text
  chunk pays one allocation it did not pay before.
- **Impact:** small per-chunk cost on the hot insert path until the handler produces clusters.
- **Scope:** `handle_data` (and REP / placeholder insertion) call `insert_clusters` with the
  `Segmenter`'s output directly; the wrapper stays for tests and convenience callers only.
- **Approach:** done by 134.10's rewrite of `handle_data`; 134.10's review checks that no
  production text path goes through the wrapper per chunk.
- **Verification:** `rg` for `insert_text(` in `freminal-terminal-emulator/src` production code;
  134.13's after-capture of `bench_handle_incoming_data` and `buffer_insert_chunks`.
- **Schedule:** Task 134, 134.10.
- **Done (134.10).** `handle_data` inserts the `Segmenter`'s clusters directly.

#### 134.C4 — `Row::row_width` counts only wide heads

- **Surface point:** 134.6 review. `Row::row_width` adds columns only for `is_head()` cells, so
  a row of narrow text reports 0 (`"ab"` -> 0); its tests pin that ("No wide glyphs -> 0").
- **Impact:** none in production today (only tests call it), but the name promises the row's
  column width and invites misuse.
- **Scope:** `freminal-buffer/src/row.rs` and its tests.
- **Approach:** if no production caller exists, rename it to what it computes
  (`wide_head_columns`) or delete it with its tests; otherwise make it count every cell's
  `columns()`. No behaviour change for production.
- **Verification:** standard suite; `rg row_width` shows no misleading caller.
- **Schedule:** Task 134, 134.12 (the width-site cleanup).
- **Done (134.12).** Deleted with its tests (no production caller).

#### 134.C5 — `cargo clippy --release` fails on `freminal-buffer`'s release-only debug stubs

- **Surface point:** 134.7 (implementer ran a release-profile clippy). Pre-existing: it fails
  identically on the base `f171cf67`.
- **Impact:** `cargo clippy --release -p freminal-buffer --all-targets -- -D warnings` reports
  six errors (`missing_const_for_fn`, `unused_self`) on the `#[cfg(not(debug_assertions))]`
  no-op stubs (`flatten.rs` `debug_verify_epochs`, `debug_verify_against_oracle`;
  `lifecycle.rs` two stubs). No CI job runs release clippy today, so `main` is green.
- **Scope:** `freminal-buffer/src/buffer/flatten.rs`, `freminal-buffer/src/buffer/lifecycle.rs`.
- **Approach:** make the release stubs satisfy the lints without an `allow` (for example
  `const fn` with the parameter kept for the debug signature, or move the `cfg` to the call
  sites so no release stub exists).
- **Verification:** the release clippy command above is clean; the standard suite.
- **Schedule:** Task 134, after 134.12 and before 134.13.
- **Done.** The four release stubs are `const fn`; the two lifecycle stubs keep `&self` (called
  as methods from about 150 sites) with `let _ = self;`. Release clippy is clean workspace-wide.

#### 134.C6 — Fuzz reproducers for an over-cap cluster and a full cluster table

- **Surface point:** 134.9. The contract asked for `fuzz/regressions/` reproducers covering a
  257-byte cluster and cluster-table exhaustion; neither is reachable yet. The `terminal_state`
  target delivers at most 256 bytes per `handle_data` call, and 134.9 still segments per chunk;
  exhaustion needs over 1 MiB of distinct clusters. Both are covered by unit tests
  (`from_str_lossy_replaces_an_over_cap_grapheme_and_keeps_the_rest` and the
  `cluster_table` cap tests).
- **Impact:** the fuzz corpus does not pin the over-cap path.
- **Scope:** `fuzz/regressions/terminal_state/` (and seeds).
- **Approach:** once 134.10 attaches across chunks, a cluster grown past 256 bytes over several
  chunks reaches the cap through the fuzz target; add that reproducer. Table exhaustion stays
  unit-tested only (a 1 MiB fuzz input is out of proportion), recorded in 134.14's note.
- **Verification:** `nix develop .#fuzz --command cargo xtask fuzz-replay`.
- **Schedule:** Task 134, 134.14.
- **Done (134.14).** Reproducer `fuzz/regressions/terminal_state/cluster-grown-past-cap-across-chunks`
  (257 bytes grown over 1–4-byte reads; capped at 255). Table exhaustion stays unit-tested only.

#### 134.C7 — Grapheme constructors that can no longer fail still return `Result`

- **Surface point:** 134.9. `TChar::from_string` and `from_vec_of_graphemes` never return `Err`
  now (long graphemes become U+FFFD), but keep `Result` because three bench files call
  `.unwrap()` on them.
- **Impact:** a misleading signature; callers handle an error that cannot happen.
- **Scope:** `freminal-common/src/buffer_states/tchar.rs` and their callers (benches, tests).
- **Approach:** make them return `Vec<TChar>` (or remove them in favour of `from_str_lossy`),
  updating callers mechanically.
- **Verification:** standard suite; `cargo bench --no-run --all`.
- **Schedule:** Task 134, 134.12 (the `TChar` constructor cleanup).
- **Done (134.12).** `from_string` / `from_vec_of_graphemes` removed in favour of
  `from_str_lossy`; `from_vec` keeps `Result` only for UTF-8 validation.

#### 134.C8 — `fuzz/Cargo.lock` lags the workspace version

- **Surface point:** 134.3 onward: every fuzz-crate build rewrites three workspace package
  versions in `fuzz/Cargo.lock` from `0.13.0` to `0.13.1-beta.1`; the integration branch's
  version bump did not regenerate it. Implementers have been reverting the rewrite by hand.
- **Impact:** a dirty tree after every fuzz run; a stale lockfile on the branch.
- **Scope:** `fuzz/Cargo.lock` (version lines only).
- **Approach:** commit the regenerated lockfile with 134.14, which runs the fuzz targets anyway.
- **Verification:** a fuzz build leaves `git status` clean.
- **Schedule:** Task 134, 134.14.
- **Resolved by `047ef8c3` on the integration branch** (lockfile refreshed for 0.13.1-beta.1;
  `cargo xtask bump-version` now refreshes it). Not committed on this branch; it lands at merge.

#### 134.C9 — A diacritic after an image placeholder cell is dropped

- **Surface point:** 134.10. freminal stores a kitty Unicode-placeholder cell as `Space` plus an
  image placement, not as U+10EEEE text, so a diacritic arriving in a later chunk has no text
  to attach to; the cell is left unchanged and the diacritic is dropped (maintainer ruling).
  **Differs from kitty**, which keeps U+10EEEE as the cell's text and attaches the diacritic.
- **Impact:** a placeholder whose row/column diacritics are split across reads loses the later
  diacritics (no re-stamp, which matches 134's design; the dropped text is the difference).
- **Scope:** the placeholder cell representation and re-stamping in the handler and buffer.
- **Approach:** decide in Task 136 whether placeholder cells keep their text so a later
  diacritic attaches and re-stamps (kitty behaviour).
- **Verification:** Task 136's placeholder tests; 134.10's test pinning today's behaviour is
  updated when the behaviour changes.
- **Schedule:** Task 136 (placeholder re-stamping and inheritance), which follows 134.
- **Closed in 136.12b:** placeholder cells keep their text, so a later diacritic attaches and
  changes the cell's tile.

#### 134.C10 — Previous cell at the soft-wrap start column under DECLRMM

- **Surface point:** 134.10 review. With DECLRMM and a left margin above 0, a soft-wrapped row
  continues at the left margin, but `previous_cell_for_attach` only looks at the row above when
  the cursor is at x = 0, so a mark arriving at the margin attaches to the cell left of the
  margin (outside the scrolling region) instead of the wrapped character.
- **Impact:** wrong attach target for a split cluster that wrapped inside left/right margins.
- **Scope:** `Buffer::previous_cell_for_attach` (after 134.C11, in `buffer/attach.rs`) and tests.
- **Approach (maintainer decision; the spec and kitty are silent, kitty has no left/right
  margins):** treat the cursor at the row's soft-wrap start column (the left margin when
  DECLRMM is set, else 0) like x = 0: the previous cell is the last cell, within the margins,
  of the row above when that row soft-wrapped into this one.
- **Verification:** a test with DECLRMM margins where a combining mark split across chunks
  after a wrap attaches to the previous row's last in-margin cell.
- **Schedule:** Task 134, right after 134.11 (with 134.C11).
- **Done.** The soft-wrap start column (from `row_wrap_bounds`, so DECDWL halving holds) is
  treated like x = 0. With a left margin above 0, column 0 (outside the margins) now has no
  previous cell (freminal decision: text never wraps to it); a cursor at the left margin of a hard-broken row
  has no previous cell either. Tests in `attach_cells.rs` and
  `unicode_cells_split_chunks.rs` fail on the old lookup.

#### 134.C11 — Extract the attach code to `buffer/attach.rs`

- **Surface point:** 134.10 review. `PrevCellRef`, `previous_cell_for_attach`, `apply_attach`
  and their helpers went into `freminal-buffer/src/buffer/mod.rs`, which is already very large;
  attach is one concept and gets its own module (`module-cohesion`).
- **Impact:** none on behaviour; maintainability.
- **Scope:** new `freminal-buffer/src/buffer/attach.rs`, `buffer/mod.rs`; no visibility widened
  beyond what the move needs.
- **Approach:** move the attach items and their unit tests; keep the public API path
  (`freminal_buffer::buffer::PrevCellRef`) via re-export.
- **Verification:** standard suite; no behaviour change.
- **Schedule:** Task 134, right after 134.11 (before 134.C10).
- **Done.** Pure move to `buffer/attach.rs` (`PrevCellRef` re-exported from `buffer`); no
  visibility widened.

#### 134.C12 — `seq_200_burst` attribution

- **Surface point:** 134.13b / 134.13c. `bench_sustained_output_at_capacity/seq_200_burst` was
  over 5% in three of four quiet runs (+7.4%, +11.0%, +7.6%, then -4.5%); the orchestrator does
  not accept the re-run rule's pass as attribution.
- **Impact:** a possible hot-path regression in sustained output at full scrollback.
- **Scope:** profiling of the criterion bench binary (no edits unless a code cause is found;
  then the fix stays within the ruled design).
- **Approach:** profile the criterion `buffer_benches` binary itself, base (`f171cf67`) against
  HEAD, cycles via `perf record` and `perf stat --control` scoped to the timed closure if
  feasible, to find where the cycles differ. If heap-state / tcache driven, demonstrate it in
  the bench binary itself and propose; if a code cause, fix it.
- **Verification:** evidence recorded here; re-measurement in a quiet slot (reported as "ready
  for capture"), never concurrent with an implementer in this worktree.
- **Schedule:** Task 134, after 134.16 and 134.C2, before the final reviewer pass.
- **Findings (2026-12-05).** Counters scoped to the criterion timed closure with an
  `LD_PRELOAD` shim reading a perf counter group at criterion's `clock_gettime` brackets
  (backtraces identify the closure), plus `perf record -k CLOCK_MONOTONIC` samples filtered to
  those windows; base `f171cf67` against HEAD, pinned, under load. Timed-routine cycles +3.9% to
  +6.2% with instructions +0.2% / -0.1%, no extra allocations. Cycle deltas sit in the eviction
  drop (`_int_free_create_chunk` +25k, `drop_glue<[Cell]>` +10k per iteration; identical cell size
  and row count) and in a load stall that moved from `handle_data` / `from_vec` to
  `decode_terminal_text` (same cache misses, about 400 per iteration). In the bench binary the
  gap follows glibc's allocator state: `tcache_count=0` -3.7%, `tcache_count=65535` +2.7%,
  `MALLOC_TOP_PAD_=256M` +1.0%, `MALLOC_ARENA_MAX=1` +2.4%, with instructions equal.
  Conclusion: heap-state sensitivity of the eviction drop, not a code cost. One real code cost was
  fixed: `decode_terminal_text` ran `String::from_utf8_lossy` before the printable-ASCII
  shortcut; the scan now runs first (covered by the exhaustive shortcut test); the timed gap
  moved from +4.1% to +3.5%. A quiet re-capture follows.
- **Quiet re-capture (2026-12-05, Task 137 paused).** Base `f171cf67` and HEAD `dd24090d`,
  `MALLOC_TRIM_THRESHOLD_=2147483648`, 200 samples, 20 s, two interleaved runs per side:
  126.267 -> 133.535 us (+5.8%), 123.592 -> 135.635 us (+9.7%). Still over 5% on both runs;
  stopped for the maintainer's ruling (options: judge under a pinned allocator setting such as
  `GLIBC_TUNABLES=glibc.malloc.tcache_count=0` on both sides, or make the eviction drop cheaper,
  a design change).
- **Second quiet re-capture (2026-12-05, no other lane running; load 1.6–2.6 throughout).**
  Same settings, interleaved, twice per side: 106.820 -> 95.549 us (-10.6%), 108.649 ->
  116.269 us (+7.0%). Across all eight quiet comparisons: +7.4, +11.0, +7.6, -4.5, +5.8, +9.7,
  -10.6, +7.0%.
- **Measurement finding.** The group sets `measurement_time(Duration::from_secs(3))` in code,
  which overrides the command line's `--measurement-time 20`, and uses
  `BatchSize::PerIteration` with an at-capacity emulator built in untimed setup; criterion fits
  only 200 iterations, one per sample (each run's log: "Collecting 200 samples ... (200
  iterations)"). Every capture of this row since 134.2 has compared 200 single ~100 µs bursts,
  each on a freshly built heap, which is the heap-state sensitivity seen above. Stopped for the
  maintainer's ruling.
- **Bench fix and third re-capture (2026-12-05, maintainer ruling: fix the sampling).**
  `bench_sustained_output_at_capacity` (its only row, `seq_200_burst`) now builds one
  at-capacity emulator outside the timed loop and times bursts with `b.iter`, so each burst
  evicts 200 rows from a full scrollback on a warmed heap; the group's 3 s override is removed,
  so the command line's measurement time applies; capacity is asserted before and after
  (`bb52df24`). The identical edit is applied, uncommitted, in the base worktree (the function
  is byte-identical in both trees; the rest of the file differs only by HEAD's corpus-helper
  API changes). Criterion now collects 200 samples of 643k–704k iterations in about 20 s (about
  3,500 bursts per sample). Interleaved, twice per side, `MALLOC_TRIM_THRESHOLD_=2147483648`,
  200 samples, 20 s: e 29.286 -> 30.546 us (+4.3%), f 29.093 -> 30.617 us (+5.2%). Load average 14.5
  at the start of the first base run, falling to 5 by the last (the bench binaries were rebuilt
  after the edit inside the first runs; nothing else was running). Read at the time as passing
  (not over 5% on both runs); superseded below. Earlier comparisons of this row (134.2 through this entry's previous captures)
  were single-burst samples on a freshly built heap.
- **Clean re-capture (2026-12-05, orchestrator ruling).** Run e above is **contaminated** (the
  bench binaries rebuilt inside it; load 14.5). Both binaries confirmed built (`cargo bench
  --no-run` recompiles nothing), each side started only once the 1-minute load was under 3
  (2.58–3.25 across g and h), interleaved, same pins and settings; 643k–704k iterations per run.
  Clean runs: f 29.093 -> 30.617 us (+5.2%), g 29.377 -> 30.975 us (+5.4%), h 29.147 ->
  31.181 us (+7.0%); mean +5.9%. **The gate fails:** all three clean runs are over 5%.
  Stopped; no fix applied. 134.C12 stays open.
- **Steady-state diagnosis (2026-12-05; profiling only, no code change).** Whole-process
  `perf stat` differenced over two criterion runs (setup cancels), 4 interleaved pairs, pinned:
  per burst cycles 157.8k -> 167.9k (+6.4%), instructions 667.2k -> 681.9k (+2.2%),
  L1-dcache-load misses 12.2k -> 15.5k (+27%), cache references +19%, branch and dTLB misses
  unchanged, allocations equal (602 / 603 malloc). More instructions plus the same work slower on
  memory. 200 `handle_data` chunks per burst: the per-chunk decode / previous-cell lookup /
  `Segmenter` path is about +72 cycles per chunk, offset by about -75 in the new insert path.
  Memory: `RowCacheEntry` grew 152 -> 176 bytes (`wide_heads: Vec<usize>` as a seventh `Vec`),
  so every eviction and push copies 16% more (`evict_front` and the `Drain` memmove x1.158;
  `RowStore::push` now an out-of-line `memcpy`, 206 calls per burst). A padded-base control
  (same 152 -> 176 growth) reproduces the L1 increase (+21%) but only +0.3–1.1% cycles; about 3%
  stays unattributed (HEAD shows occasional LLC-miss runs). Fix candidates, all within the
  ruled design: shrink `RowCacheEntry` back to 152 bytes or less (URL mirror fields behind
  `Option<Box<..>>`); box the cache entry; skip the previous-cell lookup and `assemble` for
  ASCII-on-ASCII chunks; keep `RowStore::push` from copying the entry out of line. Estimated a
  few percent combined; not shown to close the gap. `tcache_count=0`: no stable delta (counter
  sets disagree in sign). Decision is with the maintainer and user.
- **User ruling (2026-12-05): fix pass with candidates 1, 3 and 4**, after 134.17 is committed,
  one implementer at a time. (1) Row-cache entry back to 152 bytes or less: URL-mirror fields
  behind `Option<Box<..>>`, `wide_heads` compact (narrower element type, or folded into the same
  optional box when empty in the common case); a test pins the entry size. (3) ASCII fast
  path: skip the previous-cell lookup and `Segmenter` assembly when the chunk and the previous
  cell are both ASCII, with an equivalence test against the general path (attach / VS / mark
  at the chunk boundary, a previous `Cluster` cell, a wide previous cell). (4) `RowStore::push`
  must not copy the entry out of line (verified with perf or the assembly; no
  `inline(always)`). Not authorised: boxing the whole entry, allocator pins. Then per-burst
  counters (data) and a quiet capture of `bench_sustained_output_at_capacity`,
  `bench_lf_flatten_at_capacity`, `render_terminal_text/feed_data_incremental` and
  `bench_lf_eviction_*`, twice per side against `f171cf67`, same pins; a hot-path regression
  over 5% confirmed on clean runs is a stop.
- **Fix pass done (2026-12-05).** (1) `RowCacheEntry` is 152 bytes again: `wide_heads`,
  `auto_urls` and `images` became `Box<[T]>` (no allocation when empty, the common case).
  **Deviation from the ruling's method:** the URL-mirror fields `bytes` / `byte_to_char` were
  not boxed, because they are non-empty for every non-empty row whenever URL detection is on
  (the default), so boxing them adds an allocation per row rebuild; `wide_heads` keeps `usize`
  (the entry size does not depend on the element type, and nothing bounds row width to a
  `u16`). A test pins `size_of::<RowCacheEntry>() <= 152`. The deviation is orchestrator-approved
  (2026-12-05). (3) `handle_data` takes an ASCII
  shortcut when the chunk is printable ASCII and the previous cell is absent, a printable
  `Ascii` cell or a `Space`: one single-column cluster per byte into a reusable scratch vector,
  no decode, segmentation or previous-cell handle; the equivalence test runs 14 previous-cell
  kinds x 8 chunks x 7 setups against the general path (cells, roles, cursor, REP character).
  (4) `RowStore::push` no longer copies the entry out of line (0 `memcpy` per burst, was 206);
  `evict_front` assigns in place, removing 201 more copies per burst that the base also had.
  Per-burst counters (data, load ~4–5): cycles 154.6k base / 165.5k before / 134.3k fix;
  instructions 667.8k / 681.5k / 593.9k; L1 misses 10.8k / 15.5k / 11.1k; copy calls 884 / 1099
  / 671.
- **Closed (2026-12-05).** The final capture (`c8a3442b`) has the C12 rows faster than base
  (-11% to -22%); see "134 benchmark record".

#### Final review findings (reviewer pass, 2026-12-05) and proposed dispositions

Whole-branch review against this section (`6e02968a..HEAD`); nothing blocking. Each finding is a
cleanup entry; dispositions marked "proposed" await the maintainer's ruling together with 134.C12.

- **134.C13 (R1) — VS15 tests the cell's first code point; the spec says the last.**
  `unicode_cells::width_effect`. They differ when marks sit between the base and the VS15
  (`😀` U+0301 VS15: spec keeps two columns, freminal narrows). The 134.4b contract said "base",
  134.1 recorded kitty as checking the base. **Ruling (2026-12-05): spec text wins** ("the last code point in the previous cell" for both
  U+FE0E and U+FE0F). Both selectors test the last code point before the selector (VS16 already
  does; checked again in the fix); tests: base + mark + VS15 stays two columns, and the VS16
  equivalent. If kitty's code tests the base, that is recorded as a difference from kitty
  (spec-first). Schedule: Task 134.
  **Done.** VS15 tests the last code point like VS16; tests pin base + mark + VS15 (stays two
  columns) and the VS16 equivalent; the kitty reference corrected, with difference 5 (kitty
  tests the base, 134.1 finding 3(c)).
- **134.C14 (R2) — REP after a dropped attach repeats text that was never drawn.**
  `handle_data` sets `last_graphic_char` from the attach even when `apply_attach` leaves an
  image cell untouched. Proposed fix: `apply_attach` returns an outcome enum; update
  `last_graphic_char` only when applied; test placeholder + later diacritic + `CSI b`.
  Schedule: Task 134.
  **Done.** `apply_attach` returns `AttachOutcome { Applied, Ignored }` (image cell,
  continuation, missing row or cell); REP's character is updated only on `Applied`. See 134.C32.
- **134.C15 (R3) — untested widening branches in `apply_attach`.** Bottom row of a full primary
  screen (`push_row`), bottom of a partial scroll region, DECLRMM right margin, DECDWL row,
  cell outside the margins, line too narrow, scrollback limit after the wrap. Proposed: one
  buffer test per branch plus an emulator test (VS16 in the last column of the last row at full
  scrollback). Schedule: Task 134.
  **Done.** One buffer test per widening branch plus an emulator test (VS16 in the last column
  of the last row at full scrollback).
- **134.C16 (R4) — cluster-table exhaustion is permanent per pane, and 1 MiB is a text-byte cap.**
  Worst case roughly 70k entries and 5–7 MiB per pane including `Arc`, `Vec` and map overhead;
  after exhaustion every new long cluster in that pane is U+FFFD until the pane closes.
  Proposed: document both in `KITTY_PROTOCOL_REFERENCE.md`; add a named entry-count cap with
  a boundary test. Schedule: Task 134.
  **Done.** Exhaustion and the text-byte cap (with its 5–7 MiB worst case) documented in the
  kitty reference; `MAX_CLUSTER_TABLE_ENTRIES` (65,536, just under the text cap's ~69,900
  15-byte entries) with a boundary test.
- **134.C17 (R5) — copy-on-write copies the whole entries vector once per snapshot cycle while
  the table grows** (O(n^2) over a table's life, bounded by the cap). **Ruling: bound accepted for Task 134.** The
  copy-per-growing-snapshot cost and its cap-derived bound are documented with 134.C16 in
  `KITTY_PROTOCOL_REFERENCE.md`, and `FUTURE_PLANS.md` gets an entry for paged / chunked
  cluster storage, triggered when a profile shows cluster-table copy cost in a real workload or
  in a fuzz or trust-boundary finding. Schedule: Task 134 (docs), `FUTURE_PLANS.md` (paging).
  **Done.** Documented with 134.C16; `FUTURE_PLANS.md` B.17 holds paged storage and its trigger.
- **134.C18 (R6) — DECLRMM difference incomplete in the docs.** A cursor at the left margin of a
  hard-broken row has no previous cell although x-1 holds text. Proposed: add to the kitty
  reference's difference 4 and to 134.C10's note. Schedule: Task 134.
  **Done.** The kitty reference's difference 4 now covers the hard-broken row; 134.C10's note
  below is updated.
- **134.C19 (R7) — stale fast-path comment; previous-cell lookup always runs** (it can decompress
  a scrollback block per chunk at column 0 of the top row). Proposed: fix the comment; defer
  the previous-row lookup until the first code point needs it. Schedule: Task 134.
  **Done in part.** Comments corrected; the duplicate previous-cell lookup per chunk removed
  (one lookup, passed down). Deferring the lookup past the first code point is not safe (a
  Prepend cell continues with ASCII; a zero-width code point attaches regardless); a cheaper
  test would need a per-row "all ASCII" summary, a design change not taken.
- **134.C20 (R8) — test-only segmentation path in the public API** (`TChar::from_vec`,
  `from_str_lossy`, `new_from_many_chars`, the `insert_text` wrappers segment by pure UAX #29).
  Proposed: route them through `Segmenter` or gate them to tests / `test-utils`; benches move
  to the production path. Schedule: Task 134 (bench numbers then shift; record it).
  **Done.** `TChar::from_vec`, `from_str_lossy`, `new_from_many_chars` gated behind
  `cfg(any(test, feature = "test-utils"))` (routing through the segmenter would drop the
  control characters their fixtures rely on). The `insert_text` wrappers are kept: they take
  already-segmented characters and width them with `natural_cluster`, the terminal rule, and
  `Row::insert_text` has a production caller (DECALN).
- **134.C21 (R9) — new `#[allow(clippy::cast_precision_loss)]` and raw `as` casts in tests and
  benches.** Proposed: replace with `conv2` helpers. Schedule: Task 134.
  **Done.** The branch's new `cast_precision_loss` allows and `as` casts replaced with conv2;
  bench workloads and ids unchanged, setup-line edits mirrored in the base worktree.
- **134.C22 (R10) — `natural_cluster` placed between `CellRole` and its impl.** Proposed: move
  it after the impl. Schedule: Task 134.
  **Done.**
- **134.C23 (R11) — zeroed 256-byte scratch per chunk when the previous cell is a `Cluster`.**
  Proposed: copy without zeroing (`MaybeUninit`-free: a `String` with capacity or splitting the
  borrows). Schedule: Task 134.
  **Done.** The zeroed array is replaced by a copy sized to the cluster text (one allocation
  for a `Cluster` previous cell only).
- **134.C24 (R12) — stale bookkeeping:** the Task 134 heading says "(stub, v0.13.1)" and the
  Tasks table says `Planned`. The orchestrator updates the table at merge; the task-lead fixes the
  heading. Schedule: Task 134 (heading), orchestrator (table).
  **Done.** Heading fixed; the Tasks table is the orchestrator's.
- **134.C25 (R13) — checkout pin comment `# v7`; `ci-workflow-setup` wants the exact tag.**
  Proposed: `# v7.0.1` (verify the SHA's tag). Schedule: Task 134.
  **Done.** `# v7.0.1` (the same SHA is tagged `v7.0.1` in `update-flakes.yaml`).
- **134.C26 (R14) — the Unicode version is written twice in the generator** (`UNICODE_VERSION`
  and the `unicode-17` data path). Proposed: derive the path from the constant. Schedule:
  Task 134.
  **Done.** The xtask derives `freminal-common/data/unicode-<major>/` from `UNICODE_VERSION`;
  the conformance test path uses the crate's `UNICODE_VERSION` too, and the source docs and
  the kitty reference name it as `unicode-<major>` (`ATTRIBUTIONS.md` keeps the real path).
- **134.C27 (R15) — only a cell's first code point is drawn** (`shaping.rs` `tchar_to_char`); a
  mark that now attaches across reads is no longer drawn (it was drawn badly as its own cell),
  and Prepend + letter draws only the Prepend. Not a regression in cluster rendering itself.
  **Ruling: a regression of this branch that must not merge** (attached Devanagari / Thai
  vowel signs, NFD accents and Hebrew points would become invisible). New subtask 134.17.
- **134.C28 (134.17) — tall stacked marks clipped at the cell top.** Mono glyphs are still
  clipped to the cell's vertical extent, so a base with several marks above it (Vietnamese
  stacked diacritics, Thai tone over vowel) can lose the top of the stack. Fixing it means
  deciding how far a glyph may draw outside its cell vertically and how that interacts with
  the rows above (damage, clearing, z-order). Task 104 (OSC 66 text sizing) changes per-cell
  vertical extents and the glyph quad model for scaled cells, so the overflow rule belongs
  there rather than being decided twice. Schedule: Task 104.
  **Ruling (2026-12-05):** accepted.
- **134.C29 (134.17) — a ZWJ sequence the font does not fuse draws its parts side by side,
  spilling past the cell.** The cell keeps its stored width (2), but each unfused emoji glyph
  is fitted to its own cell width and placed at the cell origin plus the advances, so the parts
  draw into the neighbouring cells and over their content. That is not an acceptable fallback:
  it breaks grid integrity. Approach: confine a cell's glyphs to the cell's column span (draw
  the first glyph in the cell, clip or drop glyphs that start past the span), checked against
  kitty's observed rendering of an unfused sequence (behaviour only); a test with a synthetic
  multi-glyph colour cell shows nothing is drawn outside its columns. Schedule: Task 134,
  before the 134.17 capture is taken (it changes the render path being measured).
  **Ruling (2026-12-05):** accepted as scheduled; kitty's rendering may be observed as a
  tie-breaker, no kitty code copied (GPLv3 clean room); the spec-silent choice is recorded.
- **Done (134.C29).** Rule (spec-silent, chosen for grid integrity; documented on
  `build_shaped_glyphs`): a cell's first glyph is always drawn; a further colour glyph is
  never drawn (it is fitted to a cell and cannot be placed as a mark), so an unfused ZWJ
  sequence shows its first component inside the cell; a further non-colour glyph is drawn only
  if its pen position is strictly inside the cell's columns (checked at rebase, where the
  pixel width is known). Marks over their base are unaffected; single-glyph cells unchanged.
  kitty's rendering was not observed (no display in the session); the tie-breaker comparison
  is open for the maintainer by eye.
- **134.C30 (134.17) — real-font coverage for Thai, Devanagari and Hebrew.** The bundled font
  lacks these scripts, so the real-shaper test checks only what the host can shape. Proposal:
  test-only font fixtures, subset to the code points the tests use (a few kilobytes each),
  from Noto Sans Thai, Noto Sans Devanagari and Noto Sans Hebrew (SIL Open Font License 1.1,
  which permits redistribution of subsets with the licence text; an `ATTRIBUTIONS.md` entry
  with the licence; fixtures under a test-data directory, not shipped in the binary). The real
  shaper test then asserts each mark's placement on every host. Schedule: Task 134, after
  134.C29 (subject to the maintainer accepting the fixtures).
  **Ruling (2026-12-05):** approved. Subset fixtures under a test-data directory, the OFL 1.1
  text committed beside them, an `ATTRIBUTIONS.md` entry, the exact subset command and source
  font versions recorded so they can be regenerated, and proof that nothing outside
  `cfg(test)` / `tests/` reaches them (no `include_bytes!` in shipped code).
  **Done.** `freminal/tests/data/fonts/{NotoSansThai,NotoSansDevanagari,NotoSansHebrew}/`
  hold 2.3–2.4 KB subsets (U+0E01 U+0E34; U+0915 U+093F; U+05E9 U+05BC; layout tables kept)
  and each family's `OFL.txt`, from the `notofonts` releases `NotoSansThai-v2.002`,
  `NotoSansDevanagari-v2.007`, `NotoSansHebrew-v3.001`; sources, sha256s and the
  `nix develop ... --command pyftsubset` command are in `ATTRIBUTIONS.md`. `fonttools` is in the
  dev-only tools of `flake.nix` (maintainer's edit); the fixtures are excluded from the text
  fixers (`extraExcludes`) and binary in `.gitattributes`. They load only through
  `#[cfg(test)]` code (`FontManager::register_test_face`, `include_bytes!` in the test module);
  the test asserts each cluster's glyphs come from the fixture face and sit where the shaper
  puts them (Thai mark offset, Devanagari pre-base vowel, Hebrew right-to-left).
- **134.C31 (134.17b cluster-row profile) — units-per-em re-read per run-cache miss.**
  `run_units_per_em` asks swash for the face's metrics on every run-cache miss in a run with a
  zero-width entry (about 2.3% of the cluster row's cycles). Approach: cache units-per-em per
  `FaceId` in `FontManager`, cleared on rebuild like its other per-face caches; output
  identical. Verification: a test that the cached value equals the face's; the cluster row's
  counters. Schedule: Task 134, with the cleanups after 134.C30.
  **Done.** `FontManager::units_per_em` caches per face, cleared with the shaper cache.
- **134.C32 (from 134.C14) — widen / narrow attaches that do nothing still report `Applied`.**
  Paths inside `apply_attach` that end without a change (for example a widen with no room on
  a line too narrow) return `Applied`, so REP's character becomes the attached text. Approach:
  return `Ignored` from every path that leaves the cell unchanged; one test per such path,
  folded into 134.C15's branch tests. Schedule: Task 134, with 134.C15.
  **Done.** Widen paths where the pair cannot be written return `Ignored` (tested); a widen
  that stores the text but keeps the narrow width returns `Applied` (the text was drawn;
  documented); two unreachable paths return `Ignored` untested. See 134.C33, 134.C34.
- **134.C33 (from 134.C32) — REP width after a text-only widen.** When a widen can only store
  the text (cell outside the margins, line too narrow) the cell stays narrow, but the handler
  records `last_graphic_char` with the attach's `Double` width, so a following REP writes a
  wide cell. Approach: `apply_attach` reports the resulting width with `Applied` (extend the
  outcome enum), and the handler records that width. Test: text-only widen then `CSI b`.
  Schedule: Task 134, with the nits batch.
  **Done.** `AttachOutcome::Applied(CellWidth)` carries the cell's resulting width; REP
  records it (test: text-only widen then `CSI b` writes a narrow cell).
- **134.C34 (from 134.C32) — image cleared before a widen that then fails.** The in-place widen
  clears images at `col + 1` before `place_wide_pair` can fail, so a failed widen could remove
  an image and still return `Ignored` (only reachable with a row narrower than the buffer).
  Approach: check that the pair can be placed before clearing. Test via the attach unit
  module. Schedule: Task 134, with the nits batch.
  **Done.** Both widen paths check the pair fits before clearing images (two unit tests).
- **134.C35 (second final review, 2026-12-06; findings F1–F15).** No blocking findings.
  Docs and bookkeeping fixed in the same commit as this entry: F1 (both cluster-table caps in
  the kitty reference), F2 (VS15 difference 5), F8 (134.17 status), F9 (134.17b heading),
  F10 (134.C12 closed), F11 (C26 note). Code, in a follow-up batch in Task 134: F3 (line-level
  test mixing fast-path and general runs against a forced-general reference), F6 (wrap-path
  widen checks the fit before blanking or clearing, `Ignored` otherwise), F7
  (`AttachOutcome::Ignored` doc), F12 (no exact `Vec` capacity assertion), F13 (no caching of
  `None` units-per-em), F14 (placement code and its tests move to `shaping/placement.rs`), F15
  (`last().copied()` in the fast path). F4: a quiet capture of `handle_incoming_data`,
  `bench_sustained_output_at_capacity`, `shaping_*` and `shape_placeholder_line` against
  `f171cf67` after that batch, plus the C31 cluster-row counters. F5 (cross-references in the
  Task 136 stub for 134.C9 and in `PLAN_VERSION_130_3.md` Task 104 for 134.C28) is outside the
  Task 134 section: passed to the orchestrator; **done** on the integration branch (`bfed5c75`).
  **Code done.** F3 line-level test (ASCII/box-drawing runs on the fast path beside Thai and
  `e`+U+0301 runs on the general path, compared bit for bit with an all-general reference); F6
  check-first via a non-mutating `wrap_landing_row`; F7; F12 (`rebase_into` pointer/capacity
  unchanged); F13; F15; F14 `shaping.rs` 5,706 -> 3,891 lines, `shaping/placement.rs` (`pub(super)`
  only), shared test helpers in `gui/test_support.rs`.
- **134.C36 (F4 capture) — `shape_visible_cache_hit` over the gate from code layout.** The
  per-line hash dispatches each `TChar` through a jump table; its branch-miss count depends on
  the function's alignment (see the F4 capture). Candidates: (1) test `Ascii` / `Space` first
  with plain branches, the rest through the match, same hashed bytes (low risk, about 5–15% of
  the row, unmeasured); (2) skip hashing rows whose content cannot have changed (row epochs or
  `Arc` identity; a design decision). **User ruling (2026-12-06):** candidate 1 in Task 134,
  with a test that the key of a line covering every `TChar` variant is unchanged; candidate 2 →
  Task 156, user ruling 2026-12-06.
  **Candidate 1 done.** `Ascii` and `Space` are tested first in the loop; the other variants go
  to an out-of-line `hash_other_char` (`#[inline(never)]`, hasher passed by value) because the
  ruled `if let` / `else if` / `match` chain compiled back to the same jump table (objdump); the
  loop now has two conditional branches and a direct call. A test pins the pre-change keys of a
  line covering every variant (and an offset slice). The capture failed on `identical_redraw`
  (134.C37); `cache_hit` fixed.
- **134.C37 (C36 capture) — `shape_visible_identical_redraw` over the gate.** The ASCII line
  hash is latency-bound on `FxHasher`'s dependent multiply chain and sits at the threshold in
  every layout. Candidates: fold ASCII runs on a local state, bit-identical keys (relies on
  rustc-hash internals, guarded by the golden-key test); hash ASCII runs as length-prefixed
  byte slices (keys change, not persisted); two-lane hashing (keys change); Task 156's row-hash
  skip covers it only if `shape_visible` takes row identity and the bench passes it.
  **User ruling (2026-12-06):** candidate 2 only (length-prefixed ASCII runs through the
  hasher's public `write`, allocation-free; keys change, golden-key test replaced by distinctness,
  identity and a new golden constant). Candidate 1 not taken (made redundant by 2, depends on
  rustc-hash internals). Candidate 3 (two lanes) is a possible later pass only if 2 is measured
  insufficient.
  **Candidate 2 done.** `hash_ascii_run` (discriminant, whole-run length, bytes in 64-byte
  stack chunks through `Hasher::write`); tests: distinct keys (run boundaries across a non-ASCII
  char or a space, single char, widths, tags, offset, chunk boundaries), the write order through
  a recording hasher (the byte compressor already mixes each write's length, so key-level tests
  alone do not pin the prefix), content-only keys, and a new golden. Capture passed (134.C37
  capture).
- **Merge note (C8):** 134.12 removed `unicode-width` from `fuzz/Cargo.lock` on this branch;
  `047ef8c3` on the integration branch refreshed the same file, so the merge may conflict there.

### 134 benchmark record

Filled in by 134.2, 134.3 and 134.13.

Note: `shaping_ligatures/shape_visible/*`, `shaping_ligatures/shape_visible_clusters` and
`shape_placeholder_line/*` switched to `iter_batched_ref` in 134.17b (user-approved), so the
per-iteration `FontManager` drop is outside the timed span; earlier figures for these rows
included that teardown (about 95% of the placeholder rows' and 60% of the ligature rows'
timed work).

Note: every `bench_sustained_output_at_capacity/seq_200_burst` figure below until 134.C12's
bench fix (`bb52df24`) is a sample of one burst on a freshly built emulator (the group set
`BatchSize::PerIteration` and a 3 s measurement time), not a steady-state average.

Baseline `before_134` captured at `0a934c1d` (134.2) with `cargo bench -- --save-baseline`:
`buffer_row_bench` (all groups; `reflow_full_depth_100k` is opt-in and excluded), `buffer_benches`
(all groups), and `render_loop_bench` filtered to
`render_terminal_text|shaping_|shape_placeholder_line|instanced_fg`. Run sequentially on a quiet
worktree; Criterion median point estimates. Task 135 was running in another worktree on the same
machine at the time.

| Benchmark (group/id)                                                           | 134.2 baseline (median) |
| ------------------------------------------------------------------------------ | ----------------------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                            | 18.466 us               |
| bench_alt_screen_transition_e2e/enter_alt_80x24                                | 17.838 us               |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                     | 17.231 us               |
| bench_alternate_screen_switch/alternate_reenter                                | 177.9 ns                |
| bench_alternate_screen_switch/enter_alternate                                  | 875.9 ns                |
| bench_alternate_screen_switch/leave_alternate                                  | 195.2 ns                |
| bench_build_snapshot/build_snapshot_80x24_clean                                | 131.1 ns                |
| bench_build_snapshot/build_snapshot_80x24_dirty                                | 31.922 us               |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                            | 25.024 us               |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                      | 23.105 us               |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags                | 21.920 us               |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                          | 32.164 us               |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                        | 22.173 us               |
| bench_build_snapshot_command_blocks/clean/0                                    | 133.4 ns                |
| bench_build_snapshot_command_blocks/clean/10000                                | 805.5 ns                |
| bench_build_snapshot_command_blocks/clean/500                                  | 177.2 ns                |
| bench_build_snapshot_command_blocks/text_change/0                              | 628.1 ns                |
| bench_build_snapshot_command_blocks/text_change/10000                          | 3.191 us                |
| bench_build_snapshot_command_blocks/text_change/500                            | 2.463 us                |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean             | 130.1 ns                |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty             | 3.456 ms                |
| bench_compressed_block_round_trip/compress/256                                 | 79.875 us               |
| bench_compressed_block_round_trip/compress_cjk/256                             | 181.641 us              |
| bench_compressed_block_round_trip/compress_combining/256                       | 116.618 us              |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256                 | 147.761 us              |
| bench_compressed_block_round_trip/compress_mixed/256                           | 122.101 us              |
| bench_compressed_block_round_trip/decompress/256                               | 55.837 us               |
| bench_compressed_block_round_trip/decompress_cjk/256                           | 242.120 us              |
| bench_compressed_block_round_trip/decompress_combining/256                     | 199.919 us              |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256               | 198.136 us              |
| bench_compressed_block_round_trip/decompress_mixed/256                         | 93.888 us               |
| bench_cursor_ops/cup_then_data_24x80                                           | 39.876 us               |
| bench_data_and_format_for_gui/flatten_80x24                                    | 425.5 ns                |
| bench_erase_display/erase_to_end_of_display_80x24                              | 8.128 us                |
| bench_erase_display_bce/erase_display_80x24_bce                                | 19.741 us               |
| bench_erase_display_full/erase_display_200x50                                  | 40.902 us               |
| bench_flatten_url_heavy/visible_80x50_with_urls                                | 77.518 us               |
| bench_flatten_wrapped_url_heavy/visible_80x50_one_wrapped_url                  | 62.174 us               |
| bench_handle_incoming_data/handle_incoming_data_4096                           | 136.040 us              |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960                       | 144.001 us              |
| bench_handle_incoming_data/handle_incoming_data_combining/4028                 | 170.219 us              |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050           | 132.190 us              |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920                     | 157.697 us              |
| bench_handle_sgr_indexed/handle_incoming_data/4117                             | 79.179 us               |
| bench_idle_compaction_tick/compact/1024                                        | 1.310 ms                |
| bench_idle_compression_tick/compress/4096                                      | 2.991 ms                |
| bench_insert_with_color_changes/color_change_every_8_chars                     | 96.262 us               |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/1   | 27.899 us               |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/128 | 122.905 us              |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/32  | 53.268 us               |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/512 | 427.136 us              |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/8   | 39.025 us               |
| bench_lf_eviction_at_capacity/compressed                                       | 161.213 us              |
| bench_lf_eviction_at_capacity/image                                            | 289.410 us              |
| bench_lf_eviction_at_capacity/plain                                            | 248.004 us              |
| bench_lf_eviction_at_capacity/prompts                                          | 248.200 us              |
| bench_lf_eviction_long_run/plain/10000                                         | 21.485 ms               |
| bench_lf_eviction_scaling/plain/1000                                           | 166.510 us              |
| bench_lf_eviction_scaling/plain/10000                                          | 251.736 us              |
| bench_lf_eviction_scaling/plain/50000                                          | 273.151 us              |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                  | 35.388 us               |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                   | 8.989 us                |
| bench_lf_heavy/lf_4100_times                                                   | 4.354 ms                |
| bench_lf_heavy_bce/lf_4100_times_bce                                           | 4.481 ms                |
| bench_move_cursor_relative/alternating_dx_dy_80x24                             | 29.016 us               |
| bench_parse_bursty/bursty_10_small_plus_1_large                                | 136.748 us              |
| bench_parse_cup_writes/parse_and_handle_80x24                                  | 52.133 us               |
| bench_parse_kitty_apc_chunks/parser_push/65904                                 | 332.797 us              |
| bench_parse_osc9/parser_push/notification                                      | 1.036 us                |
| bench_parse_osc9/parser_push/progress                                          | 926.1 ns                |
| bench_parse_plain_text/parser_push/4096                                        | 35.584 us               |
| bench_parse_plain_text/parser_push_cjk/3960                                    | 34.186 us               |
| bench_parse_plain_text/parser_push_combining/4028                              | 19.286 us               |
| bench_parse_plain_text/parser_push_emoji_zwj_flags/4050                        | 19.393 us               |
| bench_parse_plain_text/parser_push_mixed/3920                                  | 17.918 us               |
| bench_parse_sgr_heavy/parser_push_sgr/4097                                     | 55.104 us               |
| bench_parse_sgr_indexed/parser_push_sgr/4117                                   | 49.587 us               |
| bench_parse_sixel/400x300                                                      | 213.377 us              |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows    | 2.248 ms                |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed   | 130.193 us              |
| bench_scrollback_flatten/scrollback_1024_rows                                  | 39.827 us               |
| bench_scrollback_render/visible_at_offset/0                                    | 415.6 ns                |
| bench_scrollback_render/visible_at_offset/1000                                 | 410.6 ns                |
| bench_scrollback_render/visible_at_offset/4000                                 | 410.6 ns                |
| bench_sustained_output_at_capacity/seq_200_burst                               | 142.090 us              |
| bench_to_payload/kkp_mix                                                       | 171.2 ns                |
| bench_to_payload/legacy_mix                                                    | 117.6 ns                |
| bench_visible_flatten/visible_200x50                                           | 1.404 us                |
| buffer_insert_chunks/insert_chunks_1000/500                                    | 19.362 ms               |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                                | 11.783 ms               |
| buffer_insert_chunks/insert_chunks_1000_combining/208                          | 6.157 ms                |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112                    | 4.173 ms                |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                              | 14.365 ms               |
| buffer_insert_large_line/insert_full/500000                                    | 19.197 ms               |
| buffer_resize/grow_height/200                                                  | 1.741 ms                |
| buffer_resize/reflow_width/40                                                  | 25.015 ms               |
| buffer_resize/reflow_width_cjk/40                                              | 19.198 ms               |
| buffer_resize/reflow_width_combining/40                                        | 8.539 ms                |
| buffer_resize/reflow_width_emoji_zwj_flags/40                                  | 3.599 ms                |
| buffer_resize/reflow_width_mixed/40                                            | 23.663 ms               |
| buffer_resize/shrink_height/20                                                 | 2.514 ms                |
| command_block_record_10k                                                       | 1.071 ms                |
| image_store_insert_at_quota                                                    | 23.866 us               |
| instanced_fg/build_fg_instances/200x50                                         | 937.251 us              |
| instanced_fg/build_fg_instances/80x24                                          | 762.842 us              |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50          | 933.234 us              |
| instanced_fg_indexed/build_fg_instances/200x50                                 | 1.953 ms                |
| instanced_fg_indexed/build_fg_instances/80x24                                  | 1.764 ms                |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50                  | 184.950 us              |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50                   | 3.788 us                |
| reflow_full_depth/compacted/narrow                                             | 22.849 ms               |
| reflow_full_depth/compacted/one_col                                            | 21.314 ms               |
| reflow_full_depth/compacted/widen                                              | 21.259 ms               |
| reflow_full_depth/compressed/narrow                                            | 28.855 ms               |
| reflow_full_depth/compressed/one_col                                           | 26.771 ms               |
| reflow_full_depth/compressed/widen                                             | 26.085 ms               |
| reflow_full_depth/live/narrow                                                  | 15.573 ms               |
| reflow_full_depth/live/one_col                                                 | 11.751 ms               |
| reflow_full_depth/live/widen                                                   | 11.979 ms               |
| render_terminal_text/feed_data_incremental/1000_lines                          | 1.899 ms                |
| render_terminal_text/feed_data_incremental/100_lines                           | 181.797 us              |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines                 | 1.757 ms                |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                  | 184.482 us              |
| render_terminal_text_arcswap/load_only                                         | 8.8 ns                  |
| render_terminal_text_arcswap/store_and_load                                    | 40.3 ns                 |
| render_terminal_text_bursty/feed_data_bursty_5_rounds                          | 715.093 us              |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                   | 35.082 us               |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                    | 52.539 us               |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining              | 50.828 us               |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags        | 45.529 us               |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                  | 63.702 us               |
| scrollback_memory_realworld_build_output                                       | 124.283 us              |
| scrollback_memory_realworld_ls_color                                           | 277.322 us              |
| shape_placeholder_line/typical_w80                                             | 740.225 us              |
| shape_placeholder_line/wide_w200                                               | 748.290 us              |
| shaping_crossframe/shape_visible_identical_redraw                              | 15.050 us               |
| shaping_crossframe/shape_visible_persistent_fm_cache                           | 392.991 us              |
| shaping_crossframe/shape_visible_scroll_by_one_line                            | 197.411 us              |
| shaping_ligatures/shape_visible/ligatures_off                                  | 738.841 us              |
| shaping_ligatures/shape_visible/ligatures_on                                   | 1.111 ms                |
| shaping_ligatures/shape_visible_cache_hit                                      | 5.880 us                |
| shaping_ligatures/shape_visible_partial_dirty_200x50                           | 30.988 us               |
| softwrap_heavy/wrap_long_line_to_width_10                                      | 173.946 us              |

**134.3 capture (`after_134_3`, commit `6eafd196`).** Same command set as the baseline. The
134.3 gate fired: hot-path regressions far above 5%, confirmed by a re-run of the flatten,
snapshot, handler, insert and compact groups (`after_134_3_rerun`; e.g. `bench_visible_flatten`
+495%, `bench_data_and_format_for_gui` +333%, `bench_build_snapshot` dirty +103%,
`bench_handle_incoming_data` 4096 +130%, `decompress/256` +161%). System load was 15–30 during
both runs (Task 135 working in parallel), which explains the noise in single figures such as
`parser_push` -50%, but not the reproducing multiples. Sizes: `TChar` 18 -> 16 bytes, `Cell`
72 -> 72. Compacted scrollback (`scrollback_memory_realworld`, settled): `build_output`
7,159,272 -> 6,753,192 bytes (1,438 -> 1,356 per line), `ls_color` 9,279,746 -> 8,704,368
(1,864 -> 1,748 per line). Reported to the maintainer; 134.4 has not started.

| Benchmark (group/id)                                                           | before_134 median | after_134_3 median | change  |
| ------------------------------------------------------------------------------ | ----------------- | ------------------ | ------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                            | 18.466 us         | 22.561 us          | +22.2%  |
| bench_alt_screen_transition_e2e/enter_alt_80x24                                | 17.838 us         | 21.203 us          | +18.9%  |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                     | 17.231 us         | 21.590 us          | +25.3%  |
| bench_alternate_screen_switch/alternate_reenter                                | 177.9 ns          | 167.5 ns           | -5.9%   |
| bench_alternate_screen_switch/enter_alternate                                  | 875.9 ns          | 865.2 ns           | -1.2%   |
| bench_alternate_screen_switch/leave_alternate                                  | 195.2 ns          | 190.6 ns           | -2.4%   |
| bench_build_snapshot/build_snapshot_80x24_clean                                | 131.1 ns          | 130.9 ns           | -0.2%   |
| bench_build_snapshot/build_snapshot_80x24_dirty                                | 31.922 us         | 35.469 us          | +11.1%  |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                            | 25.024 us         | 28.065 us          | +12.2%  |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                      | 23.105 us         | 22.746 us          | -1.6%   |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags                | 21.920 us         | 21.943 us          | +0.1%   |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                          | 32.164 us         | 37.496 us          | +16.6%  |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                        | 22.173 us         | 26.816 us          | +20.9%  |
| bench_build_snapshot_command_blocks/clean/0                                    | 133.4 ns          | 141.4 ns           | +6.0%   |
| bench_build_snapshot_command_blocks/clean/10000                                | 805.5 ns          | 802.7 ns           | -0.4%   |
| bench_build_snapshot_command_blocks/clean/500                                  | 177.2 ns          | 180.1 ns           | +1.6%   |
| bench_build_snapshot_command_blocks/text_change/0                              | 628.1 ns          | 638.4 ns           | +1.6%   |
| bench_build_snapshot_command_blocks/text_change/10000                          | 3.191 us          | 3.461 us           | +8.5%   |
| bench_build_snapshot_command_blocks/text_change/500                            | 2.463 us          | 2.761 us           | +12.1%  |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean             | 130.1 ns          | 128.5 ns           | -1.2%   |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty             | 3.456 ms          | 4.051 ms           | +17.2%  |
| bench_compressed_block_round_trip/compress/256                                 | 79.875 us         | 70.010 us          | -12.4%  |
| bench_compressed_block_round_trip/compress_cjk/256                             | 181.641 us        | 184.874 us         | +1.8%   |
| bench_compressed_block_round_trip/compress_combining/256                       | 116.618 us        | 125.864 us         | +7.9%   |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256                 | 147.761 us        | 154.691 us         | +4.7%   |
| bench_compressed_block_round_trip/compress_mixed/256                           | 122.101 us        | 125.611 us         | +2.9%   |
| bench_compressed_block_round_trip/decompress/256                               | 55.837 us         | 141.458 us         | +153.3% |
| bench_compressed_block_round_trip/decompress_cjk/256                           | 242.120 us        | 311.297 us         | +28.6%  |
| bench_compressed_block_round_trip/decompress_combining/256                     | 199.919 us        | 284.755 us         | +42.4%  |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256               | 198.136 us        | 304.298 us         | +53.6%  |
| bench_compressed_block_round_trip/decompress_mixed/256                         | 93.888 us         | 182.508 us         | +94.4%  |
| bench_cursor_ops/cup_then_data_24x80                                           | 39.876 us         | 44.573 us          | +11.8%  |
| bench_data_and_format_for_gui/flatten_80x24                                    | 425.5 ns          | 2.729 us           | +541.5% |
| bench_erase_display/erase_to_end_of_display_80x24                              | 8.128 us          | 10.275 us          | +26.4%  |
| bench_erase_display_bce/erase_display_80x24_bce                                | 19.741 us         | 27.274 us          | +38.2%  |
| bench_erase_display_full/erase_display_200x50                                  | 40.902 us         | 47.673 us          | +16.6%  |
| bench_flatten_url_heavy/visible_80x50_with_urls                                | 77.518 us         | 92.396 us          | +19.2%  |
| bench_flatten_wrapped_url_heavy/visible_80x50_one_wrapped_url                  | 62.174 us         | 76.646 us          | +23.3%  |
| bench_handle_incoming_data/handle_incoming_data_4096                           | 136.040 us        | 147.686 us         | +8.6%   |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960                       | 144.001 us        | 184.667 us         | +28.2%  |
| bench_handle_incoming_data/handle_incoming_data_combining/4028                 | 170.219 us        | 211.667 us         | +24.3%  |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050           | 132.190 us        | 166.275 us         | +25.8%  |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920                     | 157.697 us        | 417.780 us         | +164.9% |
| bench_handle_sgr_indexed/handle_incoming_data/4117                             | 79.179 us         | 85.471 us          | +7.9%   |
| bench_idle_compaction_tick/compact/1024                                        | 1.310 ms          | 1.942 ms           | +48.3%  |
| bench_idle_compression_tick/compress/4096                                      | 2.991 ms          | 3.243 ms           | +8.4%   |
| bench_insert_with_color_changes/color_change_every_8_chars                     | 96.262 us         | 105.354 us         | +9.4%   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/1   | 27.899 us         | 110.255 us         | +295.2% |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/128 | 122.905 us        | 1.071 ms           | +771.4% |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/32  | 53.268 us         | 84.538 us          | +58.7%  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/512 | 427.136 us        | 810.059 us         | +89.6%  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/8   | 39.025 us         | 66.147 us          | +69.5%  |
| bench_lf_eviction_at_capacity/compressed                                       | 161.213 us        | 158.853 us         | -1.5%   |
| bench_lf_eviction_at_capacity/image                                            | 289.410 us        | 272.471 us         | -5.9%   |
| bench_lf_eviction_at_capacity/plain                                            | 248.004 us        | 267.603 us         | +7.9%   |
| bench_lf_eviction_at_capacity/prompts                                          | 248.200 us        | 263.245 us         | +6.1%   |
| bench_lf_eviction_long_run/plain/10000                                         | 21.485 ms         | 23.076 ms          | +7.4%   |
| bench_lf_eviction_scaling/plain/1000                                           | 166.510 us        | 177.824 us         | +6.8%   |
| bench_lf_eviction_scaling/plain/10000                                          | 251.736 us        | 256.038 us         | +1.7%   |
| bench_lf_eviction_scaling/plain/50000                                          | 273.151 us        | 281.895 us         | +3.2%   |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                  | 35.388 us         | 104.713 us         | +195.9% |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                   | 8.989 us          | 15.458 us          | +72.0%  |
| bench_lf_heavy/lf_4100_times                                                   | 4.354 ms          | 5.667 ms           | +30.2%  |
| bench_lf_heavy_bce/lf_4100_times_bce                                           | 4.481 ms          | 4.677 ms           | +4.4%   |
| bench_move_cursor_relative/alternating_dx_dy_80x24                             | 29.016 us         | 29.299 us          | +1.0%   |
| bench_parse_bursty/bursty_10_small_plus_1_large                                | 136.748 us        | 148.882 us         | +8.9%   |
| bench_parse_cup_writes/parse_and_handle_80x24                                  | 52.133 us         | 56.087 us          | +7.6%   |
| bench_parse_kitty_apc_chunks/parser_push/65904                                 | 332.797 us        | 336.009 us         | +1.0%   |
| bench_parse_osc9/parser_push/notification                                      | 1.036 us          | 1.007 us           | -2.8%   |
| bench_parse_osc9/parser_push/progress                                          | 926.1 ns          | 1.001 us           | +8.1%   |
| bench_parse_plain_text/parser_push/4096                                        | 35.584 us         | 17.668 us          | -50.3%  |
| bench_parse_plain_text/parser_push_cjk/3960                                    | 34.186 us         | 16.671 us          | -51.2%  |
| bench_parse_plain_text/parser_push_combining/4028                              | 19.286 us         | 19.050 us          | -1.2%   |
| bench_parse_plain_text/parser_push_emoji_zwj_flags/4050                        | 19.393 us         | 19.608 us          | +1.1%   |
| bench_parse_plain_text/parser_push_mixed/3920                                  | 17.918 us         | 17.817 us          | -0.6%   |
| bench_parse_sgr_heavy/parser_push_sgr/4097                                     | 55.104 us         | 54.868 us          | -0.4%   |
| bench_parse_sgr_indexed/parser_push_sgr/4117                                   | 49.587 us         | 51.030 us          | +2.9%   |
| bench_parse_sixel/400x300                                                      | 213.377 us        | 221.005 us         | +3.6%   |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows    | 2.248 ms          | 2.767 ms           | +23.1%  |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed   | 130.193 us        | 215.418 us         | +65.5%  |
| bench_scrollback_flatten/scrollback_1024_rows                                  | 39.827 us         | 112.456 us         | +182.4% |
| bench_scrollback_render/visible_at_offset/0                                    | 415.6 ns          | 3.327 us           | +700.4% |
| bench_scrollback_render/visible_at_offset/1000                                 | 410.6 ns          | 3.340 us           | +713.4% |
| bench_scrollback_render/visible_at_offset/4000                                 | 410.6 ns          | 2.020 us           | +391.9% |
| bench_sustained_output_at_capacity/seq_200_burst                               | 142.090 us        | 152.778 us         | +7.5%   |
| bench_to_payload/kkp_mix                                                       | 171.2 ns          | 173.0 ns           | +1.1%   |
| bench_to_payload/legacy_mix                                                    | 117.6 ns          | 121.7 ns           | +3.5%   |
| bench_visible_flatten/visible_200x50                                           | 1.404 us          | 8.292 us           | +490.6% |
| buffer_insert_chunks/insert_chunks_1000/500                                    | 19.362 ms         | 21.011 ms          | +8.5%   |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                                | 11.783 ms         | 12.965 ms          | +10.0%  |
| buffer_insert_chunks/insert_chunks_1000_combining/208                          | 6.157 ms          | 17.481 ms          | +183.9% |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112                    | 4.173 ms          | 9.225 ms           | +121.0% |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                              | 14.365 ms         | 17.640 ms          | +22.8%  |
| buffer_insert_large_line/insert_full/500000                                    | 19.197 ms         | 37.432 ms          | +95.0%  |
| buffer_resize/grow_height/200                                                  | 1.741 ms          | 5.900 ms           | +238.9% |
| buffer_resize/reflow_width/40                                                  | 25.015 ms         | 25.102 ms          | +0.3%   |
| buffer_resize/reflow_width_cjk/40                                              | 19.198 ms         | 17.778 ms          | -7.4%   |
| buffer_resize/reflow_width_combining/40                                        | 8.539 ms          | 7.364 ms           | -13.8%  |
| buffer_resize/reflow_width_emoji_zwj_flags/40                                  | 3.599 ms          | 3.471 ms           | -3.6%   |
| buffer_resize/reflow_width_mixed/40                                            | 23.663 ms         | 21.955 ms          | -7.2%   |
| buffer_resize/shrink_height/20                                                 | 2.514 ms          | 3.655 ms           | +45.4%  |
| command_block_record_10k                                                       | 1.071 ms          | 1.095 ms           | +2.2%   |
| image_store_insert_at_quota                                                    | 23.866 us         | 24.463 us          | +2.5%   |
| instanced_fg/build_fg_instances/200x50                                         | 937.251 us        | 1.065 ms           | +13.6%  |
| instanced_fg/build_fg_instances/80x24                                          | 762.842 us        | 775.373 us         | +1.6%   |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50          | 933.234 us        | 971.056 us         | +4.1%   |
| instanced_fg_indexed/build_fg_instances/200x50                                 | 1.953 ms          | 2.359 ms           | +20.8%  |
| instanced_fg_indexed/build_fg_instances/80x24                                  | 1.764 ms          | 1.837 ms           | +4.1%   |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50                  | 184.950 us        | 193.044 us         | +4.4%   |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50                   | 3.788 us          | 4.022 us           | +6.2%   |
| reflow_full_depth/compacted/narrow                                             | 22.849 ms         | 23.394 ms          | +2.4%   |
| reflow_full_depth/compacted/one_col                                            | 21.314 ms         | 20.205 ms          | -5.2%   |
| reflow_full_depth/compacted/widen                                              | 21.259 ms         | 20.318 ms          | -4.4%   |
| reflow_full_depth/compressed/narrow                                            | 28.855 ms         | 29.986 ms          | +3.9%   |
| reflow_full_depth/compressed/one_col                                           | 26.771 ms         | 27.002 ms          | +0.9%   |
| reflow_full_depth/compressed/widen                                             | 26.085 ms         | 26.986 ms          | +3.5%   |
| reflow_full_depth/live/narrow                                                  | 15.573 ms         | 15.164 ms          | -2.6%   |
| reflow_full_depth/live/one_col                                                 | 11.751 ms         | 11.297 ms          | -3.9%   |
| reflow_full_depth/live/widen                                                   | 11.979 ms         | 11.203 ms          | -6.5%   |
| render_terminal_text/feed_data_incremental/1000_lines                          | 1.899 ms          | 2.012 ms           | +6.0%   |
| render_terminal_text/feed_data_incremental/100_lines                           | 181.797 us        | 197.013 us         | +8.4%   |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines                 | 1.757 ms          | 1.816 ms           | +3.4%   |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                  | 184.482 us        | 193.985 us         | +5.2%   |
| render_terminal_text_arcswap/load_only                                         | 8.8 ns            | 8.8 ns             | -0.2%   |
| render_terminal_text_arcswap/store_and_load                                    | 40.3 ns           | 40.9 ns            | +1.6%   |
| render_terminal_text_bursty/feed_data_bursty_5_rounds                          | 715.093 us        | 789.327 us         | +10.4%  |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                   | 35.082 us         | 40.200 us          | +14.6%  |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                    | 52.539 us         | 56.841 us          | +8.2%   |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining              | 50.828 us         | 59.165 us          | +16.4%  |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags        | 45.529 us         | 50.554 us          | +11.0%  |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                  | 63.702 us         | 68.140 us          | +7.0%   |
| scrollback_memory_realworld_build_output                                       | 124.283 us        | 121.296 us         | -2.4%   |
| scrollback_memory_realworld_ls_color                                           | 277.322 us        | 277.651 us         | +0.1%   |
| shape_placeholder_line/typical_w80                                             | 740.225 us        | 1.496 ms           | +102.1% |
| shape_placeholder_line/wide_w200                                               | 748.290 us        | 1.064 ms           | +42.2%  |
| shaping_crossframe/shape_visible_identical_redraw                              | 15.050 us         | 15.088 us          | +0.3%   |
| shaping_crossframe/shape_visible_persistent_fm_cache                           | 392.991 us        | 385.841 us         | -1.8%   |
| shaping_crossframe/shape_visible_scroll_by_one_line                            | 197.411 us        | 197.193 us         | -0.1%   |
| shaping_ligatures/shape_visible/ligatures_off                                  | 738.841 us        | 550.053 us         | -25.6%  |
| shaping_ligatures/shape_visible/ligatures_on                                   | 1.111 ms          | 3.245 ms           | +192.0% |
| shaping_ligatures/shape_visible_cache_hit                                      | 5.880 us          | 5.935 us           | +0.9%   |
| shaping_ligatures/shape_visible_partial_dirty_200x50                           | 30.988 us         | 31.744 us          | +2.4%   |
| softwrap_heavy/wrap_long_line_to_width_10                                      | 173.946 us        | 257.785 us         | +48.2%  |

**134.3b capture (quiet machine, Task 135 paused).** `before_134_quiet` re-captured in a
separate worktree at `f171cf67` (134.2's state), then `after_134_3b` at `0797c336`, sequentially
under a sleep inhibitor (a first attempt was discarded after the machine suspended mid-run).
Every benchmark over 5% was re-run on both sides (`*_rerun`). Confirmed over 5% on re-run, in
hot-path groups: `handle_incoming_data_cjk` (+12.2% / +11.2%), `_combining` (+8.9% / +6.3%),
`_mixed` (+6.3% / +5.6%), `insert_chunks_1000_combining` (+27.9% / +26.3%),
`decompress/256` (+7.7% / +6.6%), `build_snapshot_command_blocks/text_change/0`
(+7.1% / +5.2%). ASCII workloads are flat. The 134.3b gate fired; reported to the
maintainer. Sizes: `TChar` 18 -> 16 bytes, `Cell` 72 -> 72. Compacted scrollback (settled):
`build_output` 7,159,272 -> 6,753,192 bytes (1,438 -> 1,356 per line), `ls_color` 9,279,746 ->
8,704,368 (1,864 -> 1,748 per line).

| Benchmark (group/id)                                                           | before_134_quiet | after_134_3b | change      | re-run (base -> 134.3b)           |
| ------------------------------------------------------------------------------ | ---------------- | ------------ | ----------- | --------------------------------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                            | 17.146 us        | 17.537 us    | +2.3%       |                                   |
| bench_alt_screen_transition_e2e/enter_alt_80x24                                | 17.100 us        | 17.205 us    | +0.6%       |                                   |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                     | 17.469 us        | 16.525 us    | -5.4%       |                                   |
| bench_alternate_screen_switch/alternate_reenter                                | 143.1 ns         | 176.3 ns     | +23.2% OVER | 151.9 ns -> 169.6 ns (+11.7%)     |
| bench_alternate_screen_switch/enter_alternate                                  | 876.8 ns         | 892.4 ns     | +1.8%       |                                   |
| bench_alternate_screen_switch/leave_alternate                                  | 217.5 ns         | 201.8 ns     | -7.2%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_clean                                | 133.8 ns         | 138.5 ns     | +3.6%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_dirty                                | 31.365 us        | 29.596 us    | -5.6%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                            | 23.619 us        | 22.616 us    | -4.2%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                      | 19.843 us        | 18.317 us    | -7.7%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags                | 17.799 us        | 17.374 us    | -2.4%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                          | 30.619 us        | 28.946 us    | -5.5%       |                                   |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                        | 21.103 us        | 22.356 us    | +5.9% OVER  | 21.587 us -> 20.049 us (-7.1%)    |
| bench_build_snapshot_command_blocks/clean/0                                    | 131.6 ns         | 138.0 ns     | +4.9%       |                                   |
| bench_build_snapshot_command_blocks/clean/10000                                | 788.1 ns         | 809.2 ns     | +2.7%       |                                   |
| bench_build_snapshot_command_blocks/clean/500                                  | 171.8 ns         | 180.0 ns     | +4.8%       |                                   |
| bench_build_snapshot_command_blocks/text_change/0                              | 614.5 ns         | 658.0 ns     | +7.1% OVER  | 639.1 ns -> 672.1 ns (+5.2%)      |
| bench_build_snapshot_command_blocks/text_change/10000                          | 3.127 us         | 3.170 us     | +1.4%       |                                   |
| bench_build_snapshot_command_blocks/text_change/500                            | 2.472 us         | 2.497 us     | +1.0%       |                                   |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean             | 128.5 ns         | 137.4 ns     | +6.9% OVER  | 129.0 ns -> 134.1 ns (+4.0%)      |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty             | 3.277 ms         | 3.226 ms     | -1.6%       |                                   |
| bench_compressed_block_round_trip/compress/256                                 | 66.857 us        | 68.356 us    | +2.2%       |                                   |
| bench_compressed_block_round_trip/compress_cjk/256                             | 183.040 us       | 156.763 us   | -14.4%      |                                   |
| bench_compressed_block_round_trip/compress_combining/256                       | 118.790 us       | 97.448 us    | -18.0%      |                                   |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256                 | 147.445 us       | 131.728 us   | -10.7%      |                                   |
| bench_compressed_block_round_trip/compress_mixed/256                           | 118.679 us       | 118.064 us   | -0.5%       |                                   |
| bench_compressed_block_round_trip/decompress/256                               | 55.176 us        | 59.443 us    | +7.7% OVER  | 56.118 us -> 59.824 us (+6.6%)    |
| bench_compressed_block_round_trip/decompress_cjk/256                           | 245.874 us       | 196.716 us   | -20.0%      |                                   |
| bench_compressed_block_round_trip/decompress_combining/256                     | 202.729 us       | 148.097 us   | -26.9%      |                                   |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256               | 198.471 us       | 146.221 us   | -26.3%      |                                   |
| bench_compressed_block_round_trip/decompress_mixed/256                         | 90.658 us        | 85.259 us    | -6.0%       |                                   |
| bench_cursor_ops/cup_then_data_24x80                                           | 40.257 us        | 38.172 us    | -5.2%       |                                   |
| bench_data_and_format_for_gui/flatten_80x24                                    | 407.7 ns         | 385.9 ns     | -5.3%       |                                   |
| bench_erase_display/erase_to_end_of_display_80x24                              | 8.760 us         | 7.476 us     | -14.7%      |                                   |
| bench_erase_display_bce/erase_display_80x24_bce                                | 20.806 us        | 18.924 us    | -9.0%       |                                   |
| bench_erase_display_full/erase_display_200x50                                  | 40.703 us        | 39.371 us    | -3.3%       |                                   |
| bench_flatten_url_heavy/visible_80x50_with_urls                                | 81.101 us        | 77.370 us    | -4.6%       |                                   |
| bench_flatten_wrapped_url_heavy/visible_80x50_one_wrapped_url                  | 68.090 us        | 60.110 us    | -11.7%      |                                   |
| bench_handle_incoming_data/handle_incoming_data_4096                           | 134.536 us       | 132.802 us   | -1.3%       |                                   |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960                       | 144.373 us       | 162.059 us   | +12.2% OVER | 144.622 us -> 160.807 us (+11.2%) |
| bench_handle_incoming_data/handle_incoming_data_combining/4028                 | 170.807 us       | 186.046 us   | +8.9% OVER  | 173.271 us -> 184.158 us (+6.3%)  |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050           | 133.487 us       | 136.842 us   | +2.5%       |                                   |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920                     | 158.330 us       | 168.359 us   | +6.3% OVER  | 158.915 us -> 167.889 us (+5.6%)  |
| bench_handle_sgr_indexed/handle_incoming_data/4117                             | 79.566 us        | 77.815 us    | -2.2%       |                                   |
| bench_idle_compaction_tick/compact/1024                                        | 1.254 ms         | 1.146 ms     | -8.6%       |                                   |
| bench_idle_compression_tick/compress/4096                                      | 2.791 ms         | 2.676 ms     | -4.1%       |                                   |
| bench_insert_with_color_changes/color_change_every_8_chars                     | 96.381 us        | 93.053 us    | -3.5%       |                                   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/1   | 38.550 us        | 23.540 us    | -38.9%      |                                   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/128 | 125.299 us       | 118.323 us   | -5.6%       |                                   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/32  | 54.970 us        | 54.865 us    | -0.2%       |                                   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/512 | 436.242 us       | 434.101 us   | -0.5%       |                                   |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/8   | 45.004 us        | 34.215 us    | -24.0%      |                                   |
| bench_lf_eviction_at_capacity/compressed                                       | 149.929 us       | 152.918 us   | +2.0%       |                                   |
| bench_lf_eviction_at_capacity/image                                            | 255.520 us       | 249.026 us   | -2.5%       |                                   |
| bench_lf_eviction_at_capacity/plain                                            | 235.959 us       | 224.654 us   | -4.8%       |                                   |
| bench_lf_eviction_at_capacity/prompts                                          | 229.234 us       | 225.852 us   | -1.5%       |                                   |
| bench_lf_eviction_long_run/plain/10000                                         | 20.564 ms        | 20.114 ms    | -2.2%       |                                   |
| bench_lf_eviction_scaling/plain/1000                                           | 157.682 us       | 158.721 us   | +0.7%       |                                   |
| bench_lf_eviction_scaling/plain/10000                                          | 222.389 us       | 225.392 us   | +1.4%       |                                   |
| bench_lf_eviction_scaling/plain/50000                                          | 264.439 us       | 267.568 us   | +1.2%       |                                   |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                  | 38.920 us        | 24.160 us    | -37.9%      |                                   |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                   | 9.682 us         | 8.385 us     | -13.4%      |                                   |
| bench_lf_heavy/lf_4100_times                                                   | 4.470 ms         | 3.999 ms     | -10.5%      |                                   |
| bench_lf_heavy_bce/lf_4100_times_bce                                           | 4.273 ms         | 3.982 ms     | -6.8%       |                                   |
| bench_move_cursor_relative/alternating_dx_dy_80x24                             | 29.406 us        | 29.071 us    | -1.1%       |                                   |
| bench_parse_bursty/bursty_10_small_plus_1_large                                | 135.194 us       | 133.781 us   | -1.0%       |                                   |
| bench_parse_cup_writes/parse_and_handle_80x24                                  | 52.082 us        | 49.947 us    | -4.1%       |                                   |
| bench_parse_kitty_apc_chunks/parser_push/65904                                 | 330.407 us       | 327.410 us   | -0.9%       |                                   |
| bench_parse_osc9/parser_push/notification                                      | 992.8 ns         | 960.2 ns     | -3.3%       |                                   |
| bench_parse_osc9/parser_push/progress                                          | 912.5 ns         | 840.8 ns     | -7.9%       |                                   |
| bench_parse_plain_text/parser_push/4096                                        | 16.842 us        | 15.432 us    | -8.4%       |                                   |
| bench_parse_plain_text/parser_push_cjk/3960                                    | 16.463 us        | 15.608 us    | -5.2%       |                                   |
| bench_parse_plain_text/parser_push_combining/4028                              | 18.566 us        | 17.934 us    | -3.4%       |                                   |
| bench_parse_plain_text/parser_push_emoji_zwj_flags/4050                        | 18.640 us        | 18.256 us    | -2.1%       |                                   |
| bench_parse_plain_text/parser_push_mixed/3920                                  | 17.510 us        | 16.564 us    | -5.4%       |                                   |
| bench_parse_sgr_heavy/parser_push_sgr/4097                                     | 54.528 us        | 54.236 us    | -0.5%       |                                   |
| bench_parse_sgr_indexed/parser_push_sgr/4117                                   | 48.885 us        | 48.029 us    | -1.8%       |                                   |
| bench_parse_sixel/400x300                                                      | 212.174 us       | 215.336 us   | +1.5%       |                                   |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows    | 2.175 ms         | 2.059 ms     | -5.3%       |                                   |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed   | 131.119 us       | 132.452 us   | +1.0%       |                                   |
| bench_scrollback_flatten/scrollback_1024_rows                                  | 41.677 us        | 36.395 us    | -12.7%      |                                   |
| bench_scrollback_render/visible_at_offset/0                                    | 412.3 ns         | 452.5 ns     | +9.8% OVER  | 398.7 ns -> 364.5 ns (-8.6%)      |
| bench_scrollback_render/visible_at_offset/1000                                 | 412.3 ns         | 370.9 ns     | -10.1%      |                                   |
| bench_scrollback_render/visible_at_offset/4000                                 | 415.6 ns         | 453.4 ns     | +9.1% OVER  | 410.1 ns -> 372.1 ns (-9.3%)      |
| bench_sustained_output_at_capacity/seq_200_burst                               | 117.417 us       | 117.745 us   | +0.3%       |                                   |
| bench_to_payload/kkp_mix                                                       | 170.8 ns         | 170.4 ns     | -0.2%       |                                   |
| bench_to_payload/legacy_mix                                                    | 116.4 ns         | 119.2 ns     | +2.5%       |                                   |
| bench_visible_flatten/visible_200x50                                           | 1.427 us         | 1.442 us     | +1.0%       |                                   |
| buffer_insert_chunks/insert_chunks_1000/500                                    | 19.894 ms        | 18.464 ms    | -7.2%       |                                   |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                                | 11.948 ms        | 11.054 ms    | -7.5%       |                                   |
| buffer_insert_chunks/insert_chunks_1000_combining/208                          | 6.197 ms         | 7.925 ms     | +27.9% OVER | 6.155 ms -> 7.772 ms (+26.3%)     |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112                    | 4.164 ms         | 3.952 ms     | -5.1%       |                                   |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                              | 14.403 ms        | 15.037 ms    | +4.4%       |                                   |
| buffer_insert_large_line/insert_full/500000                                    | 19.484 ms        | 18.339 ms    | -5.9%       |                                   |
| buffer_resize/grow_height/200                                                  | 1.766 ms         | 2.583 ms     | +46.3% OVER | 1.669 ms -> 1.701 ms (+1.9%)      |
| buffer_resize/reflow_width/40                                                  | 24.635 ms        | 21.039 ms    | -14.6%      |                                   |
| buffer_resize/reflow_width_cjk/40                                              | 18.951 ms        | 16.494 ms    | -13.0%      |                                   |
| buffer_resize/reflow_width_combining/40                                        | 8.096 ms         | 6.977 ms     | -13.8%      |                                   |
| buffer_resize/reflow_width_emoji_zwj_flags/40                                  | 3.518 ms         | 3.173 ms     | -9.8%       |                                   |
| buffer_resize/reflow_width_mixed/40                                            | 23.876 ms        | 20.026 ms    | -16.1%      |                                   |
| buffer_resize/shrink_height/20                                                 | 2.476 ms         | 2.326 ms     | -6.1%       |                                   |
| command_block_record_10k                                                       | 1.082 ms         | 1.079 ms     | -0.3%       |                                   |
| image_store_insert_at_quota                                                    | 21.052 us        | 20.925 us    | -0.6%       |                                   |
| instanced_fg/build_fg_instances/200x50                                         | 925.130 us       | 904.964 us   | -2.2%       |                                   |
| instanced_fg/build_fg_instances/80x24                                          | 764.156 us       | 766.234 us   | +0.3%       |                                   |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50          | 915.430 us       | 910.435 us   | -0.5%       |                                   |
| instanced_fg_indexed/build_fg_instances/200x50                                 | 1.914 ms         | 1.904 ms     | -0.5%       |                                   |
| instanced_fg_indexed/build_fg_instances/80x24                                  | 1.736 ms         | 1.761 ms     | +1.5%       |                                   |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50                  | 186.902 us       | 167.455 us   | -10.4%      |                                   |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50                   | 3.771 us         | 3.345 us     | -11.3%      |                                   |
| reflow_full_depth/compacted/narrow                                             | 21.725 ms        | 21.224 ms    | -2.3%       |                                   |
| reflow_full_depth/compacted/one_col                                            | 20.765 ms        | 19.131 ms    | -7.9%       |                                   |
| reflow_full_depth/compacted/widen                                              | 19.654 ms        | 18.988 ms    | -3.4%       |                                   |
| reflow_full_depth/compressed/narrow                                            | 26.734 ms        | 25.354 ms    | -5.2%       |                                   |
| reflow_full_depth/compressed/one_col                                           | 24.205 ms        | 22.499 ms    | -7.0%       |                                   |
| reflow_full_depth/compressed/widen                                             | 24.703 ms        | 23.065 ms    | -6.6%       |                                   |
| reflow_full_depth/live/narrow                                                  | 15.090 ms        | 14.464 ms    | -4.1%       |                                   |
| reflow_full_depth/live/one_col                                                 | 11.136 ms        | 10.452 ms    | -6.1%       |                                   |
| reflow_full_depth/live/widen                                                   | 11.570 ms        | 10.767 ms    | -6.9%       |                                   |
| render_terminal_text/feed_data_incremental/1000_lines                          | 1.857 ms         | 1.852 ms     | -0.2%       |                                   |
| render_terminal_text/feed_data_incremental/100_lines                           | 180.342 us       | 180.725 us   | +0.2%       |                                   |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines                 | 1.828 ms         | 1.890 ms     | +3.4%       |                                   |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                  | 191.285 us       | 194.104 us   | +1.5%       |                                   |
| render_terminal_text_arcswap/load_only                                         | 8.7 ns           | 8.8 ns       | +1.0%       |                                   |
| render_terminal_text_arcswap/store_and_load                                    | 40.1 ns          | 37.6 ns      | -6.3%       |                                   |
| render_terminal_text_bursty/feed_data_bursty_5_rounds                          | 710.177 us       | 874.131 us   | +23.1% OVER | 694.100 us -> 693.547 us (-0.1%)  |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                   | 32.336 us        | 31.795 us    | -1.7%       |                                   |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                    | 49.101 us        | 47.887 us    | -2.5%       |                                   |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining              | 48.992 us        | 47.950 us    | -2.1%       |                                   |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags        | 44.186 us        | 43.383 us    | -1.8%       |                                   |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                  | 60.289 us        | 59.458 us    | -1.4%       |                                   |
| scrollback_memory_realworld_build_output                                       | 129.620 us       | 122.721 us   | -5.3%       |                                   |
| scrollback_memory_realworld_ls_color                                           | 244.900 us       | 255.281 us   | +4.2%       |                                   |
| shape_placeholder_line/typical_w80                                             | 410.509 us       | 370.796 us   | -9.7%       |                                   |
| shape_placeholder_line/wide_w200                                               | 411.198 us       | 363.184 us   | -11.7%      |                                   |
| shaping_crossframe/shape_visible_identical_redraw                              | 14.937 us        | 14.347 us    | -3.9%       |                                   |
| shaping_crossframe/shape_visible_persistent_fm_cache                           | 384.784 us       | 396.086 us   | +2.9%       |                                   |
| shaping_crossframe/shape_visible_scroll_by_one_line                            | 196.389 us       | 209.918 us   | +6.9% OVER  | 199.291 us -> 212.227 us (+6.5%)  |
| shaping_ligatures/shape_visible/ligatures_off                                  | 515.219 us       | 468.115 us   | -9.1%       |                                   |
| shaping_ligatures/shape_visible/ligatures_on                                   | 859.155 us       | 840.157 us   | -2.2%       |                                   |
| shaping_ligatures/shape_visible_cache_hit                                      | 5.728 us         | 5.702 us     | -0.5%       |                                   |
| shaping_ligatures/shape_visible_partial_dirty_200x50                           | 26.036 us        | 27.052 us    | +3.9%       |                                   |
| softwrap_heavy/wrap_long_line_to_width_10                                      | 180.777 us       | 163.289 us   | -9.7%       |                                   |

**134.3c capture (quiet machine, Task 135 paused).** Base re-captured at `f171cf67` as
`before_134_3c_pinned`, then `after_134_3c` at `d70f47d9`; both with
`MALLOC_TRIM_THRESHOLD_=2147483648`, every benchmark at default settings, then the gated
groups again with `--sample-size 200 --measurement-time 10` (fast groups) or
`--measurement-time 20` (millisecond-scale insert, reflow, compaction groups), identical on
both sides; sequential under `systemd-inhibit`. Rows over 5% re-run on both sides (`*_rr`).
Result: the gate fired. `bench_compressed_block_round_trip/compress/256` (ASCII rows) is
+7.9% / +6.6% (re-run). The pin condition also failed: unpinned `buffer_insert_chunks`
gives `insert_chunks_1000_mixed` +8.1% / +7.3% (re-run) against -1.2% pinned, a shift over 5%
on a row other than `_combining` (unpinned `_combining`: +25.4%, then -10.2% on re-run).
Not confirmed on re-run: `alternate_reenter` (+0.5%), `leave_alternate`, `lf_heavy_bce`,
`parser_push_sgr`, `shape_placeholder_line/wide_w200`. Over 5% on both runs but not a gated
group: `scrollback_memory_realworld_{build_output,ls_color}` timings (+8.8% / +9.9% re-run).
Memory unchanged from 134.3b (`build_output` 7,159,272 -> 6,753,192 bytes, `ls_color`
9,279,746 -> 8,704,368). Reported to the maintainer; 134.C1 and 134.4 have not started.

| Benchmark (group/id)                                                           | before_134_3c_pinned | after_134_3c | change      | re-run (base -> 134.3c)          |
| ------------------------------------------------------------------------------ | -------------------- | ------------ | ----------- | -------------------------------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                            | 17.200 us            | 17.712 us    | +3.0%       |                                  |
| bench_alt_screen_transition_e2e/enter_alt_80x24                                | 17.218 us            | 17.324 us    | +0.6%       |                                  |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                     | 16.049 us            | 16.389 us    | +2.1%       |                                  |
| bench_alternate_screen_switch/alternate_reenter                                | 150.8 ns             | 168.9 ns     | +12.0% OVER | 163.7 ns -> 164.5 ns (+0.5%)     |
| bench_alternate_screen_switch/enter_alternate                                  | 820.7 ns             | 824.5 ns     | +0.5%       |                                  |
| bench_alternate_screen_switch/leave_alternate                                  | 201.8 ns             | 216.7 ns     | +7.4% OVER  | 212.5 ns -> 209.9 ns (-1.2%)     |
| bench_build_snapshot/build_snapshot_80x24_clean                                | 129.0 ns             | 129.5 ns     | +0.4%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_dirty                                | 24.621 us            | 22.532 us    | -8.5%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                            | 15.184 us            | 14.705 us    | -3.2%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                      | 13.214 us            | 13.020 us    | -1.5%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags                | 12.001 us            | 12.048 us    | +0.4%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                          | 20.571 us            | 19.790 us    | -3.8%       |                                  |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                        | 9.420 us             | 9.775 us     | +3.8%       |                                  |
| bench_build_snapshot_command_blocks/clean/0                                    | 132.4 ns             | 133.5 ns     | +0.9%       |                                  |
| bench_build_snapshot_command_blocks/clean/10000                                | 803.3 ns             | 778.3 ns     | -3.1%       |                                  |
| bench_build_snapshot_command_blocks/clean/500                                  | 170.5 ns             | 174.9 ns     | +2.5%       |                                  |
| bench_build_snapshot_command_blocks/text_change/0                              | 611.3 ns             | 624.8 ns     | +2.2%       |                                  |
| bench_build_snapshot_command_blocks/text_change/10000                          | 3.172 us             | 3.135 us     | -1.2%       |                                  |
| bench_build_snapshot_command_blocks/text_change/500                            | 2.485 us             | 2.512 us     | +1.1%       |                                  |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean             | 129.6 ns             | 128.9 ns     | -0.6%       |                                  |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty             | 3.286 ms             | 3.106 ms     | -5.5%       |                                  |
| bench_compressed_block_round_trip/compress/256                                 | 69.057 us            | 74.497 us    | +7.9% OVER  | 63.308 us -> 67.512 us (+6.6%)   |
| bench_compressed_block_round_trip/compress_cjk/256                             | 179.823 us           | 158.697 us   | -11.7%      |                                  |
| bench_compressed_block_round_trip/compress_combining/256                       | 116.623 us           | 96.864 us    | -16.9%      |                                  |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256                 | 150.881 us           | 133.459 us   | -11.5%      |                                  |
| bench_compressed_block_round_trip/compress_mixed/256                           | 118.832 us           | 121.847 us   | +2.5%       |                                  |
| bench_compressed_block_round_trip/decompress/256                               | 55.682 us            | 52.693 us    | -5.4%       |                                  |
| bench_compressed_block_round_trip/decompress_cjk/256                           | 241.616 us           | 149.728 us   | -38.0%      |                                  |
| bench_compressed_block_round_trip/decompress_combining/256                     | 200.437 us           | 94.682 us    | -52.8%      |                                  |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256               | 193.638 us           | 106.498 us   | -45.0%      |                                  |
| bench_compressed_block_round_trip/decompress_mixed/256                         | 91.144 us            | 72.847 us    | -20.1%      |                                  |
| bench_cursor_ops/cup_then_data_24x80                                           | 40.168 us            | 38.666 us    | -3.7%       |                                  |
| bench_data_and_format_for_gui/flatten_80x24                                    | 417.1 ns             | 383.3 ns     | -8.1%       |                                  |
| bench_erase_display/erase_to_end_of_display_80x24                              | 7.879 us             | 8.027 us     | +1.9%       |                                  |
| bench_erase_display_bce/erase_display_80x24_bce                                | 19.727 us            | 19.638 us    | -0.5%       |                                  |
| bench_erase_display_full/erase_display_200x50                                  | 38.425 us            | 38.862 us    | +1.1%       |                                  |
| bench_flatten_url_heavy/visible_80x50_with_urls                                | 78.973 us            | 77.344 us    | -2.1%       |                                  |
| bench_flatten_wrapped_url_heavy/visible_80x50_one_wrapped_url                  | 65.037 us            | 63.097 us    | -3.0%       |                                  |
| bench_handle_incoming_data/handle_incoming_data_4096                           | 133.353 us           | 129.099 us   | -3.2%       |                                  |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960                       | 142.987 us           | 129.403 us   | -9.5%       |                                  |
| bench_handle_incoming_data/handle_incoming_data_combining/4028                 | 167.746 us           | 155.306 us   | -7.4%       |                                  |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050           | 129.656 us           | 120.687 us   | -6.9%       |                                  |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920                     | 156.156 us           | 144.084 us   | -7.7%       |                                  |
| bench_handle_sgr_indexed/handle_incoming_data/4117                             | 80.044 us            | 79.799 us    | -0.3%       |                                  |
| bench_idle_compaction_tick/compact/1024                                        | 1.230 ms             | 1.139 ms     | -7.4%       |                                  |
| bench_idle_compression_tick/compress/4096                                      | 2.970 ms             | 2.917 ms     | -1.8%       |                                  |
| bench_insert_with_color_changes/color_change_every_8_chars                     | 94.597 us            | 93.307 us    | -1.4%       |                                  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/1   | 38.251 us            | 30.715 us    | -19.7%      |                                  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/128 | 116.971 us           | 109.207 us   | -6.6%       |                                  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/32  | 67.499 us            | 53.690 us    | -20.5%      |                                  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/512 | 411.130 us           | 398.417 us   | -3.1%       |                                  |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/8   | 45.345 us            | 36.855 us    | -18.7%      |                                  |
| bench_lf_eviction_at_capacity/compressed                                       | 143.662 us           | 147.105 us   | +2.4%       |                                  |
| bench_lf_eviction_at_capacity/image                                            | 267.267 us           | 251.402 us   | -5.9%       |                                  |
| bench_lf_eviction_at_capacity/plain                                            | 217.325 us           | 220.932 us   | +1.7%       |                                  |
| bench_lf_eviction_at_capacity/prompts                                          | 235.664 us           | 228.787 us   | -2.9%       |                                  |
| bench_lf_eviction_long_run/plain/10000                                         | 21.161 ms            | 20.164 ms    | -4.7%       |                                  |
| bench_lf_eviction_scaling/plain/1000                                           | 161.076 us           | 156.540 us   | -2.8%       |                                  |
| bench_lf_eviction_scaling/plain/10000                                          | 232.802 us           | 222.552 us   | -4.4%       |                                  |
| bench_lf_eviction_scaling/plain/50000                                          | 268.312 us           | 258.340 us   | -3.7%       |                                  |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                  | 37.891 us            | 31.282 us    | -17.4%      |                                  |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                   | 8.223 us             | 7.575 us     | -7.9%       |                                  |
| bench_lf_heavy/lf_4100_times                                                   | 4.164 ms             | 4.135 ms     | -0.7%       |                                  |
| bench_lf_heavy_bce/lf_4100_times_bce                                           | 3.916 ms             | 4.174 ms     | +6.6% OVER  | 4.034 ms -> 4.222 ms (+4.7%)     |
| bench_move_cursor_relative/alternating_dx_dy_80x24                             | 28.853 us            | 28.915 us    | +0.2%       |                                  |
| bench_parse_bursty/bursty_10_small_plus_1_large                                | 137.457 us           | 134.006 us   | -2.5%       |                                  |
| bench_parse_cup_writes/parse_and_handle_80x24                                  | 51.962 us            | 51.049 us    | -1.8%       |                                  |
| bench_parse_kitty_apc_chunks/parser_push/65904                                 | 330.285 us           | 330.633 us   | +0.1%       |                                  |
| bench_parse_osc9/parser_push/notification                                      | 1.019 us             | 1.035 us     | +1.5%       |                                  |
| bench_parse_osc9/parser_push/progress                                          | 933.3 ns             | 945.1 ns     | +1.3%       |                                  |
| bench_parse_plain_text/parser_push/4096                                        | 17.161 us            | 15.847 us    | -7.7%       |                                  |
| bench_parse_plain_text/parser_push_cjk/3960                                    | 17.142 us            | 15.696 us    | -8.4%       |                                  |
| bench_parse_plain_text/parser_push_combining/4028                              | 18.200 us            | 17.365 us    | -4.6%       |                                  |
| bench_parse_plain_text/parser_push_emoji_zwj_flags/4050                        | 18.363 us            | 17.750 us    | -3.3%       |                                  |
| bench_parse_plain_text/parser_push_mixed/3920                                  | 17.602 us            | 16.604 us    | -5.7%       |                                  |
| bench_parse_sgr_heavy/parser_push_sgr/4097                                     | 54.168 us            | 57.553 us    | +6.2% OVER  | 52.564 us -> 55.179 us (+5.0%)   |
| bench_parse_sgr_indexed/parser_push_sgr/4117                                   | 49.224 us            | 50.228 us    | +2.0%       |                                  |
| bench_parse_sixel/400x300                                                      | 212.179 us           | 213.336 us   | +0.5%       |                                  |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows    | 2.121 ms             | 2.002 ms     | -5.6%       |                                  |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed   | 131.584 us           | 126.129 us   | -4.1%       |                                  |
| bench_scrollback_flatten/scrollback_1024_rows                                  | 195.507 us           | 174.290 us   | -10.9%      |                                  |
| bench_scrollback_render/visible_at_offset/0                                    | 416.0 ns             | 417.0 ns     | +0.2%       |                                  |
| bench_scrollback_render/visible_at_offset/1000                                 | 408.2 ns             | 372.8 ns     | -8.7%       |                                  |
| bench_scrollback_render/visible_at_offset/4000                                 | 409.6 ns             | 411.8 ns     | +0.5%       |                                  |
| bench_sustained_output_at_capacity/seq_200_burst                               | 116.632 us           | 117.862 us   | +1.1%       |                                  |
| bench_to_payload/kkp_mix                                                       | 169.1 ns             | 171.6 ns     | +1.5%       |                                  |
| bench_to_payload/legacy_mix                                                    | 117.6 ns             | 116.7 ns     | -0.7%       |                                  |
| bench_visible_flatten/visible_200x50                                           | 1.461 us             | 1.417 us     | -3.0%       |                                  |
| buffer_insert_chunks/insert_chunks_1000/500                                    | 12.266 ms            | 12.376 ms    | +0.9%       |                                  |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                                | 8.114 ms             | 7.911 ms     | -2.5%       |                                  |
| buffer_insert_chunks/insert_chunks_1000_combining/208                          | 6.041 ms             | 5.756 ms     | -4.7%       |                                  |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112                    | 4.141 ms             | 3.951 ms     | -4.6%       |                                  |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                              | 10.262 ms            | 10.140 ms    | -1.2%       |                                  |
| buffer_insert_large_line/insert_full/500000                                    | 12.151 ms            | 11.815 ms    | -2.8%       |                                  |
| buffer_resize/grow_height/200                                                  | 1.696 ms             | 1.696 ms     | -0.0%       |                                  |
| buffer_resize/reflow_width/40                                                  | 18.821 ms            | 17.965 ms    | -4.5%       |                                  |
| buffer_resize/reflow_width_cjk/40                                              | 14.328 ms            | 13.377 ms    | -6.6%       |                                  |
| buffer_resize/reflow_width_combining/40                                        | 4.284 ms             | 3.628 ms     | -15.3%      |                                  |
| buffer_resize/reflow_width_emoji_zwj_flags/40                                  | 3.343 ms             | 3.261 ms     | -2.5%       |                                  |
| buffer_resize/reflow_width_mixed/40                                            | 15.370 ms            | 14.396 ms    | -6.3%       |                                  |
| buffer_resize/shrink_height/20                                                 | 1.662 ms             | 1.677 ms     | +0.9%       |                                  |
| command_block_record_10k                                                       | 1.109 ms             | 1.097 ms     | -1.0%       |                                  |
| image_store_insert_at_quota                                                    | 20.963 us            | 20.646 us    | -1.5%       |                                  |
| instanced_fg/build_fg_instances/200x50                                         | 922.565 us           | 919.742 us   | -0.3%       |                                  |
| instanced_fg/build_fg_instances/80x24                                          | 762.145 us           | 773.081 us   | +1.4%       |                                  |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50          | 914.138 us           | 900.826 us   | -1.5%       |                                  |
| instanced_fg_indexed/build_fg_instances/200x50                                 | 1.923 ms             | 1.926 ms     | +0.2%       |                                  |
| instanced_fg_indexed/build_fg_instances/80x24                                  | 1.751 ms             | 1.763 ms     | +0.7%       |                                  |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50                  | 184.189 us           | 167.964 us   | -8.8%       |                                  |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50                   | 3.678 us             | 3.408 us     | -7.3%       |                                  |
| reflow_full_depth/compacted/narrow                                             | 21.855 ms            | 21.017 ms    | -3.8%       |                                  |
| reflow_full_depth/compacted/one_col                                            | 19.955 ms            | 18.823 ms    | -5.7%       |                                  |
| reflow_full_depth/compacted/widen                                              | 19.912 ms            | 18.646 ms    | -6.4%       |                                  |
| reflow_full_depth/compressed/narrow                                            | 26.996 ms            | 24.593 ms    | -8.9%       |                                  |
| reflow_full_depth/compressed/one_col                                           | 24.422 ms            | 22.233 ms    | -9.0%       |                                  |
| reflow_full_depth/compressed/widen                                             | 23.689 ms            | 22.344 ms    | -5.7%       |                                  |
| reflow_full_depth/live/narrow                                                  | 15.521 ms            | 14.540 ms    | -6.3%       |                                  |
| reflow_full_depth/live/one_col                                                 | 11.836 ms            | 10.581 ms    | -10.6%      |                                  |
| reflow_full_depth/live/widen                                                   | 11.818 ms            | 10.819 ms    | -8.4%       |                                  |
| render_terminal_text/feed_data_incremental/1000_lines                          | 1.859 ms             | 1.844 ms     | -0.8%       |                                  |
| render_terminal_text/feed_data_incremental/100_lines                           | 179.843 us           | 180.676 us   | +0.5%       |                                  |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines                 | 1.822 ms             | 1.764 ms     | -3.2%       |                                  |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                  | 189.381 us           | 180.727 us   | -4.6%       |                                  |
| render_terminal_text_arcswap/load_only                                         | 8.7 ns               | 8.7 ns       | -0.8%       |                                  |
| render_terminal_text_arcswap/store_and_load                                    | 40.1 ns              | 40.5 ns      | +0.8%       |                                  |
| render_terminal_text_bursty/feed_data_bursty_5_rounds                          | 717.507 us           | 710.138 us   | -1.0%       |                                  |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                   | 29.414 us            | 27.161 us    | -7.7%       |                                  |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                    | 43.781 us            | 42.114 us    | -3.8%       |                                  |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining              | 46.763 us            | 45.615 us    | -2.5%       |                                  |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags        | 42.274 us            | 40.771 us    | -3.6%       |                                  |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                  | 54.861 us            | 50.317 us    | -8.3%       |                                  |
| scrollback_memory_realworld_build_output                                       | 118.814 us           | 124.704 us   | +5.0%       |                                  |
| scrollback_memory_realworld_ls_color                                           | 247.460 us           | 260.750 us   | +5.4% OVER  | 242.681 us -> 266.639 us (+9.9%) |
| shape_placeholder_line/typical_w80                                             | 481.609 us           | 390.104 us   | -19.0%      |                                  |
| shape_placeholder_line/wide_w200                                               | 393.101 us           | 425.730 us   | +8.3% OVER  | 849.840 us -> 838.890 us (-1.3%) |
| shaping_crossframe/shape_visible_identical_redraw                              | 14.640 us            | 15.247 us    | +4.1%       |                                  |
| shaping_crossframe/shape_visible_persistent_fm_cache                           | 407.456 us           | 385.104 us   | -5.5%       |                                  |
| shaping_crossframe/shape_visible_scroll_by_one_line                            | 222.508 us           | 197.560 us   | -11.2%      |                                  |
| shaping_ligatures/shape_visible/ligatures_off                                  | 541.431 us           | 466.937 us   | -13.8%      |                                  |
| shaping_ligatures/shape_visible/ligatures_on                                   | 930.015 us           | 867.791 us   | -6.7%       |                                  |
| shaping_ligatures/shape_visible_cache_hit                                      | 5.846 us             | 5.705 us     | -2.4%       |                                  |
| shaping_ligatures/shape_visible_partial_dirty_200x50                           | 26.902 us            | 26.164 us    | -2.7%       |                                  |
| softwrap_heavy/wrap_long_line_to_width_10                                      | 161.515 us           | 149.205 us   | -7.6%       |                                  |

**134.3d capture (quiet machine, Task 135 paused; scoped).** `before_134_3d` at `f171cf67`,
`after_134_3d` at `62e0638f`, with 134.3c's settings and `MALLOC_TRIM_THRESHOLD_=2147483648`;
`buffer_insert_chunks` also unpinned. Passed: no pinned row over 5% (so no re-runs needed);
`compress/256` -51.1%. Unpinned, only the two accepted trim-artifact rows exceed 5%
(`_combining` +29.5%, `_mixed` +7.3%); the pin moves no other row's comparison by more than
4.1 points. The 134.3 storage line (134.3, 134.3b, 134.3c, 134.3d) is accepted.

| Benchmark (group/id)                                             | before_134_3d | after_134_3d | change (pinned) | change (unpinned)          |
| ---------------------------------------------------------------- | ------------- | ------------ | --------------- | -------------------------- |
| bench_alternate_screen_switch/alternate_reenter                  | 165.1 ns      | 173.2 ns     | +4.9%           |                            |
| bench_alternate_screen_switch/enter_alternate                    | 835.7 ns      | 769.1 ns     | -8.0%           |                            |
| bench_alternate_screen_switch/leave_alternate                    | 222.6 ns      | 232.9 ns     | +4.6%           |                            |
| bench_compressed_block_round_trip/compress/256                   | 64.203 us     | 31.427 us    | -51.1%          |                            |
| bench_compressed_block_round_trip/compress_cjk/256               | 190.816 us    | 107.166 us   | -43.8%          |                            |
| bench_compressed_block_round_trip/compress_combining/256         | 118.507 us    | 57.703 us    | -51.3%          |                            |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256   | 144.996 us    | 77.169 us    | -46.8%          |                            |
| bench_compressed_block_round_trip/compress_mixed/256             | 117.668 us    | 58.196 us    | -50.5%          |                            |
| bench_compressed_block_round_trip/decompress/256                 | 52.356 us     | 52.438 us    | +0.2%           |                            |
| bench_compressed_block_round_trip/decompress_cjk/256             | 242.057 us    | 145.793 us   | -39.8%          |                            |
| bench_compressed_block_round_trip/decompress_combining/256       | 202.925 us    | 98.754 us    | -51.3%          |                            |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256 | 197.485 us    | 110.989 us   | -43.8%          |                            |
| bench_compressed_block_round_trip/decompress_mixed/256           | 92.166 us     | 78.083 us    | -15.3%          |                            |
| bench_lf_heavy_bce/lf_4100_times_bce                             | 4.775 ms      | 4.262 ms     | -10.8%          |                            |
| bench_parse_sgr_heavy/parser_push_sgr/4097                       | 53.073 us     | 53.045 us    | -0.1%           |                            |
| buffer_insert_chunks/insert_chunks_1000/500                      | 12.585 ms     | 11.668 ms    | -7.3%           | -3.2%                      |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                  | 8.337 ms      | 8.187 ms     | -1.8%           | -5.3%                      |
| buffer_insert_chunks/insert_chunks_1000_combining/208            | 6.425 ms      | 5.760 ms     | -10.4%          | +29.5% (over 5%, unpinned) |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112      | 4.334 ms      | 3.853 ms     | -11.1%          | -7.1%                      |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                | 10.664 ms     | 10.199 ms    | -4.4%           | +7.3% (over 5%, unpinned)  |
| scrollback_memory_realworld_build_output                         | 130.623 us    | 135.658 us   | +3.9%           |                            |
| scrollback_memory_realworld_ls_color                             | 315.870 us    | 287.927 us   | -8.8%           |                            |

**134.13 capture (quiet machine, Task 135 paused).** `before_134_final` at `f171cf67`,
`after_134_13` at `077278cf` (code as of `569d440b`), 134.3c's settings, sequential under
`systemd-inhibit`; every group with a row over 5% re-run on both sides (`*_rr`). **The gate
fired.** Confirmed over 5% in hot-path groups: the snapshot clean path
(`build_snapshot_80x24_clean` +8.8% / +5.3%, `snapshot_10k_scrollback_clean` +7.1% / +13.3%,
`command_blocks/clean/0` +8.7% / +6.7%), `command_blocks/text_change/*` (+6.8% to +13.9%),
`render_terminal_text_snapshot` after-feed rows (`ansi_feed` +6.7%, `combining` +11.7%,
`emoji_zwj_flags` +8.4% on re-run), `bench_flatten_url_heavy` (+6.6%),
`lf_then_flatten_steady_state/24` (+20.7%), `scroll_into_compressed_region` (+13.4% / +5.5%),
`bench_handle_sgr_indexed` (+12.1%), `bench_sustained_output_at_capacity` (+13.6%),
`feed_data_ansi_heavy/240_lines` (+5.6%). Shaping: `shaping_ligatures/shape_visible`
`ligatures_off` +5.8% / +25.3%, `ligatures_on` +2.9% / +8.9%; `shaping_crossframe` and
`shape_placeholder_line` within 5%. Unpinned `buffer_insert_chunks`: only the accepted
`_combining` artifact over 5%. Reported to the maintainer; no optimisation attempted.

| Benchmark (group/id)                                                           | before_134_final | after_134_13 | change      | re-run (base -> HEAD)                  | unpinned    |
| ------------------------------------------------------------------------------ | ---------------- | ------------ | ----------- | -------------------------------------- | ----------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                            | 18.953 us        | 20.075 us    | +5.9% OVER  | 18.371 us -> 19.854 us (+8.1% OVER)    |             |
| bench_alt_screen_transition_e2e/enter_alt_80x24                                | 19.236 us        | 20.806 us    | +8.2% OVER  | 18.354 us -> 19.804 us (+7.9% OVER)    |             |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                     | 17.713 us        | 20.032 us    | +13.1% OVER | 17.321 us -> 18.792 us (+8.5% OVER)    |             |
| bench_alternate_screen_switch/alternate_reenter                                | 192.5 ns         | 200.7 ns     | +4.3%       |                                        |             |
| bench_alternate_screen_switch/enter_alternate                                  | 872.3 ns         | 987.7 ns     | +13.2% OVER | 979.8 ns -> 885.9 ns (-9.6%)           |             |
| bench_alternate_screen_switch/leave_alternate                                  | 230.2 ns         | 292.6 ns     | +27.1% OVER | 286.5 ns -> 273.4 ns (-4.6%)           |             |
| bench_build_snapshot/build_snapshot_80x24_clean                                | 132.0 ns         | 143.6 ns     | +8.8% OVER  | 129.2 ns -> 136.0 ns (+5.3% OVER)      |             |
| bench_build_snapshot/build_snapshot_80x24_dirty                                | 26.787 us        | 27.803 us    | +3.8%       |                                        |             |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                            | 19.131 us        | 18.277 us    | -4.5%       |                                        |             |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                      | 16.780 us        | 15.955 us    | -4.9%       |                                        |             |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags                | 14.154 us        | 13.691 us    | -3.3%       |                                        |             |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                          | 24.249 us        | 23.493 us    | -3.1%       |                                        |             |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                        | 15.900 us        | 15.747 us    | -1.0%       |                                        |             |
| bench_build_snapshot_command_blocks/clean/0                                    | 129.9 ns         | 141.2 ns     | +8.7% OVER  | 131.9 ns -> 140.8 ns (+6.7% OVER)      |             |
| bench_build_snapshot_command_blocks/clean/10000                                | 819.1 ns         | 806.3 ns     | -1.6%       |                                        |             |
| bench_build_snapshot_command_blocks/clean/500                                  | 182.2 ns         | 182.7 ns     | +0.3%       |                                        |             |
| bench_build_snapshot_command_blocks/text_change/0                              | 659.6 ns         | 706.4 ns     | +7.1% OVER  | 644.1 ns -> 702.9 ns (+9.1% OVER)      |             |
| bench_build_snapshot_command_blocks/text_change/10000                          | 3.276 us         | 3.500 us     | +6.8% OVER  | 3.257 us -> 3.477 us (+6.8% OVER)      |             |
| bench_build_snapshot_command_blocks/text_change/500                            | 2.535 us         | 2.778 us     | +9.6% OVER  | 2.529 us -> 2.880 us (+13.9% OVER)     |             |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean             | 130.1 ns         | 139.4 ns     | +7.1% OVER  | 130.9 ns -> 148.3 ns (+13.3% OVER)     |             |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty             | 3.675 ms         | 3.698 ms     | +0.6%       |                                        |             |
| bench_compressed_block_round_trip/compress/256                                 | 69.787 us        | 33.041 us    | -52.7%      |                                        |             |
| bench_compressed_block_round_trip/compress_cjk/256                             | 187.973 us       | 111.436 us   | -40.7%      |                                        |             |
| bench_compressed_block_round_trip/compress_combining/256                       | 118.019 us       | 59.146 us    | -49.9%      |                                        |             |
| bench_compressed_block_round_trip/compress_emoji_zwj_flags/256                 | 152.203 us       | 79.400 us    | -47.8%      |                                        |             |
| bench_compressed_block_round_trip/compress_mixed/256                           | 119.694 us       | 60.274 us    | -49.6%      |                                        |             |
| bench_compressed_block_round_trip/decompress/256                               | 56.182 us        | 53.322 us    | -5.1%       |                                        |             |
| bench_compressed_block_round_trip/decompress_cjk/256                           | 244.860 us       | 158.307 us   | -35.3%      |                                        |             |
| bench_compressed_block_round_trip/decompress_combining/256                     | 203.122 us       | 91.557 us    | -54.9%      |                                        |             |
| bench_compressed_block_round_trip/decompress_emoji_zwj_flags/256               | 197.338 us       | 117.287 us   | -40.6%      |                                        |             |
| bench_compressed_block_round_trip/decompress_mixed/256                         | 92.149 us        | 74.011 us    | -19.7%      |                                        |             |
| bench_cursor_ops/cup_then_data_24x80                                           | 39.589 us        | 31.238 us    | -21.1%      |                                        |             |
| bench_data_and_format_for_gui/flatten_80x24                                    | 438.2 ns         | 398.7 ns     | -9.0%       |                                        |             |
| bench_erase_display/erase_to_end_of_display_80x24                              | 8.291 us         | 8.379 us     | +1.1%       |                                        |             |
| bench_erase_display_bce/erase_display_80x24_bce                                | 19.615 us        | 24.722 us    | +26.0% OVER | 22.130 us -> 22.276 us (+0.7%)         |             |
| bench_erase_display_full/erase_display_200x50                                  | 41.834 us        | 49.942 us    | +19.4% OVER | 45.335 us -> 46.456 us (+2.5%)         |             |
| bench_flatten_url_heavy/visible_80x50_with_urls                                | 81.888 us        | 87.180 us    | +6.5% OVER  | 77.807 us -> 82.933 us (+6.6% OVER)    |             |
| bench_flatten_wrapped_url_heavy/visible_80x50_one_wrapped_url                  | 69.449 us        | 72.057 us    | +3.8%       |                                        |             |
| bench_handle_incoming_data/handle_incoming_data_4096                           | 134.970 us       | 131.952 us   | -2.2%       |                                        |             |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960                       | 144.962 us       | 134.364 us   | -7.3%       |                                        |             |
| bench_handle_incoming_data/handle_incoming_data_combining/4028                 | 171.517 us       | 173.576 us   | +1.2%       |                                        |             |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050           | 131.515 us       | 131.446 us   | -0.1%       |                                        |             |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920                     | 157.323 us       | 152.142 us   | -3.3%       |                                        |             |
| bench_handle_sgr_indexed/handle_incoming_data/4117                             | 82.121 us        | 88.609 us    | +7.9% OVER  | 78.971 us -> 88.520 us (+12.1% OVER)   |             |
| bench_idle_compaction_tick/compact/1024                                        | 1.371 ms         | 1.430 ms     | +4.3%       |                                        |             |
| bench_idle_compression_tick/compress/4096                                      | 3.107 ms         | 2.750 ms     | -11.5%      |                                        |             |
| bench_insert_with_color_changes/color_change_every_8_chars                     | 95.443 us        | 79.997 us    | -16.2%      |                                        |             |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/1   | 52.997 us        | 61.529 us    | +16.1% OVER | 49.238 us -> 37.616 us (-23.6%)        |             |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/128 | 125.107 us       | 150.185 us   | +20.0% OVER | 133.450 us -> 126.989 us (-4.8%)       |             |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/32  | 64.749 us        | 71.428 us    | +10.3% OVER | 73.827 us -> 67.730 us (-8.3%)         |             |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/512 | 405.823 us       | 471.678 us   | +16.2% OVER | 441.557 us -> 438.904 us (-0.6%)       |             |
| bench_lf_batch_then_flatten_at_capacity/lf_batch_then_flatten_steady_state/8   | 48.190 us        | 57.833 us    | +20.0% OVER | 54.507 us -> 43.228 us (-20.7%)        |             |
| bench_lf_eviction_at_capacity/compressed                                       | 154.529 us       | 138.580 us   | -10.3%      |                                        |             |
| bench_lf_eviction_at_capacity/image                                            | 274.821 us       | 269.198 us   | -2.0%       |                                        |             |
| bench_lf_eviction_at_capacity/plain                                            | 242.222 us       | 225.749 us   | -6.8%       |                                        |             |
| bench_lf_eviction_at_capacity/prompts                                          | 242.270 us       | 240.684 us   | -0.7%       |                                        |             |
| bench_lf_eviction_long_run/plain/10000                                         | 22.300 ms        | 19.655 ms    | -11.9%      |                                        |             |
| bench_lf_eviction_scaling/plain/1000                                           | 169.689 us       | 150.198 us   | -11.5%      |                                        |             |
| bench_lf_eviction_scaling/plain/10000                                          | 244.976 us       | 243.899 us   | -0.4%       |                                        |             |
| bench_lf_eviction_scaling/plain/50000                                          | 271.361 us       | 253.525 us   | -6.6%       |                                        |             |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                  | 56.283 us        | 43.600 us    | -22.5%      |                                        |             |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                   | 9.994 us         | 12.472 us    | +24.8% OVER | 10.112 us -> 12.210 us (+20.7% OVER)   |             |
| bench_lf_heavy/lf_4100_times                                                   | 4.700 ms         | 4.126 ms     | -12.2%      |                                        |             |
| bench_lf_heavy_bce/lf_4100_times_bce                                           | 4.393 ms         | 4.319 ms     | -1.7%       |                                        |             |
| bench_move_cursor_relative/alternating_dx_dy_80x24                             | 29.576 us        | 29.781 us    | +0.7%       |                                        |             |
| bench_parse_bursty/bursty_10_small_plus_1_large                                | 139.978 us       | 139.204 us   | -0.6%       |                                        |             |
| bench_parse_cup_writes/parse_and_handle_80x24                                  | 52.821 us        | 54.142 us    | +2.5%       |                                        |             |
| bench_parse_kitty_apc_chunks/parser_push/65904                                 | 336.558 us       | 332.378 us   | -1.2%       |                                        |             |
| bench_parse_osc9/parser_push/notification                                      | 1.050 us         | 1.066 us     | +1.5%       |                                        |             |
| bench_parse_osc9/parser_push/progress                                          | 967.5 ns         | 956.9 ns     | -1.1%       |                                        |             |
| bench_parse_plain_text/parser_push/4096                                        | 17.166 us        | 17.793 us    | +3.7%       |                                        |             |
| bench_parse_plain_text/parser_push_cjk/3960                                    | 16.581 us        | 17.643 us    | +6.4% OVER  | 17.274 us -> 17.402 us (+0.7%)         |             |
| bench_parse_plain_text/parser_push_combining/4028                              | 19.004 us        | 19.173 us    | +0.9%       |                                        |             |
| bench_parse_plain_text/parser_push_emoji_zwj_flags/4050                        | 18.913 us        | 19.144 us    | +1.2%       |                                        |             |
| bench_parse_plain_text/parser_push_mixed/3920                                  | 17.864 us        | 17.781 us    | -0.5%       |                                        |             |
| bench_parse_sgr_heavy/parser_push_sgr/4097                                     | 55.005 us        | 55.502 us    | +0.9%       |                                        |             |
| bench_parse_sgr_indexed/parser_push_sgr/4117                                   | 51.153 us        | 49.818 us    | -2.6%       |                                        |             |
| bench_parse_sixel/400x300                                                      | 215.339 us       | 218.251 us   | +1.4%       |                                        |             |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows    | 2.108 ms         | 2.504 ms     | +18.8% OVER | 2.159 ms -> 2.448 ms (+13.4% OVER)     |             |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed   | 130.871 us       | 142.471 us   | +8.9% OVER  | 131.061 us -> 138.291 us (+5.5% OVER)  |             |
| bench_scrollback_flatten/scrollback_1024_rows                                  | 201.255 us       | 190.448 us   | -5.4%       |                                        |             |
| bench_scrollback_render/visible_at_offset/0                                    | 401.3 ns         | 436.4 ns     | +8.8% OVER  | 386.9 ns -> 361.7 ns (-6.5%)           |             |
| bench_scrollback_render/visible_at_offset/1000                                 | 408.6 ns         | 375.5 ns     | -8.1%       |                                        |             |
| bench_scrollback_render/visible_at_offset/4000                                 | 404.3 ns         | 437.6 ns     | +8.2% OVER  | 400.4 ns -> 365.5 ns (-8.7%)           |             |
| bench_sustained_output_at_capacity/seq_200_burst                               | 138.306 us       | 161.377 us   | +16.7% OVER | 112.256 us -> 127.571 us (+13.6% OVER) |             |
| bench_to_payload/kkp_mix                                                       | 174.8 ns         | 175.3 ns     | +0.3%       |                                        |             |
| bench_to_payload/legacy_mix                                                    | 119.1 ns         | 118.0 ns     | -0.9%       |                                        |             |
| bench_visible_flatten/visible_200x50                                           | 1.711 us         | 1.441 us     | -15.8%      |                                        |             |
| buffer_insert_chunks/insert_chunks_1000/500                                    | 12.887 ms        | 10.444 ms    | -19.0%      |                                        | -13.5%      |
| buffer_insert_chunks/insert_chunks_1000_cjk/192                                | 8.732 ms         | 7.885 ms     | -9.7%       |                                        | -7.2%       |
| buffer_insert_chunks/insert_chunks_1000_combining/208                          | 6.548 ms         | 4.905 ms     | -25.1%      |                                        | +20.5% OVER |
| buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112                    | 4.499 ms         | 3.146 ms     | -30.1%      |                                        | -29.3%      |
| buffer_insert_chunks/insert_chunks_1000_mixed/370                              | 11.058 ms        | 8.589 ms     | -22.3%      |                                        | -6.3%       |
| buffer_insert_large_line/insert_full/500000                                    | 12.856 ms        | 10.938 ms    | -14.9%      |                                        |             |
| buffer_resize/grow_height/200                                                  | 1.753 ms         | 1.861 ms     | +6.2% OVER  | 1.769 ms -> 1.763 ms (-0.3%)           |             |
| buffer_resize/reflow_width/40                                                  | 18.063 ms        | 19.071 ms    | +5.6% OVER  | 19.435 ms -> 18.190 ms (-6.4%)         |             |
| buffer_resize/reflow_width_cjk/40                                              | 14.087 ms        | 14.159 ms    | +0.5%       |                                        |             |
| buffer_resize/reflow_width_combining/40                                        | 5.046 ms         | 4.414 ms     | -12.5%      |                                        |             |
| buffer_resize/reflow_width_emoji_zwj_flags/40                                  | 4.125 ms         | 2.979 ms     | -27.8%      |                                        |             |
| buffer_resize/reflow_width_mixed/40                                            | 16.863 ms        | 14.742 ms    | -12.6%      |                                        |             |
| buffer_resize/shrink_height/20                                                 | 2.071 ms         | 1.826 ms     | -11.8%      |                                        |             |
| command_block_record_10k                                                       | 1.118 ms         | 1.122 ms     | +0.3%       |                                        |             |
| image_store_insert_at_quota                                                    | 22.064 us        | 28.207 us    | +27.8% OVER | 26.492 us -> 24.852 us (-6.2%)         |             |
| instanced_fg/build_fg_instances/200x50                                         | 951.395 us       | 924.975 us   | -2.8%       |                                        |             |
| instanced_fg/build_fg_instances/80x24                                          | 792.317 us       | 776.013 us   | -2.1%       |                                        |             |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50          | 945.965 us       | 902.947 us   | -4.5%       |                                        |             |
| instanced_fg_indexed/build_fg_instances/200x50                                 | 1.972 ms         | 1.932 ms     | -2.1%       |                                        |             |
| instanced_fg_indexed/build_fg_instances/80x24                                  | 1.797 ms         | 1.790 ms     | -0.4%       |                                        |             |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50                  | 187.976 us       | 167.389 us   | -11.0%      |                                        |             |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50                   | 3.741 us         | 3.314 us     | -11.4%      |                                        |             |
| reflow_full_depth/compacted/narrow                                             | 23.080 ms        | 24.565 ms    | +6.4% OVER  | 23.255 ms -> 23.450 ms (+0.8%)         |             |
| reflow_full_depth/compacted/one_col                                            | 20.902 ms        | 21.502 ms    | +2.9%       |                                        |             |
| reflow_full_depth/compacted/widen                                              | 20.903 ms        | 21.641 ms    | +3.5%       |                                        |             |
| reflow_full_depth/compressed/narrow                                            | 28.845 ms        | 28.800 ms    | -0.2%       |                                        |             |
| reflow_full_depth/compressed/one_col                                           | 26.968 ms        | 26.188 ms    | -2.9%       |                                        |             |
| reflow_full_depth/compressed/widen                                             | 26.730 ms        | 26.261 ms    | -1.8%       |                                        |             |
| reflow_full_depth/live/narrow                                                  | 16.290 ms        | 15.420 ms    | -5.3%       |                                        |             |
| reflow_full_depth/live/one_col                                                 | 12.197 ms        | 11.449 ms    | -6.1%       |                                        |             |
| reflow_full_depth/live/widen                                                   | 12.518 ms        | 11.765 ms    | -6.0%       |                                        |             |
| render_terminal_text/feed_data_incremental/1000_lines                          | 1.873 ms         | 2.035 ms     | +8.6% OVER  | 1.898 ms -> 1.915 ms (+0.9%)           |             |
| render_terminal_text/feed_data_incremental/100_lines                           | 183.089 us       | 193.787 us   | +5.8% OVER  | 183.788 us -> 184.272 us (+0.3%)       |             |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines                 | 1.758 ms         | 1.978 ms     | +12.6% OVER | 1.800 ms -> 1.900 ms (+5.6% OVER)      |             |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                  | 184.441 us       | 201.959 us   | +9.5% OVER  | 190.582 us -> 197.512 us (+3.6%)       |             |
| render_terminal_text_arcswap/load_only                                         | 8.9 ns           | 8.7 ns       | -2.1%       |                                        |             |
| render_terminal_text_arcswap/store_and_load                                    | 41.0 ns          | 41.0 ns      | -0.0%       |                                        |             |
| render_terminal_text_bursty/feed_data_bursty_5_rounds                          | 728.712 us       | 741.032 us   | +1.7%       |                                        |             |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                   | 31.674 us        | 35.305 us    | +11.5% OVER | 30.017 us -> 32.038 us (+6.7% OVER)    |             |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                    | 46.389 us        | 51.793 us    | +11.6% OVER | 45.911 us -> 48.195 us (+5.0%)         |             |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining              | 48.186 us        | 54.977 us    | +14.1% OVER | 46.780 us -> 52.234 us (+11.7% OVER)   |             |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags        | 43.679 us        | 48.280 us    | +10.5% OVER | 42.522 us -> 46.090 us (+8.4% OVER)    |             |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                  | 58.190 us        | 63.556 us    | +9.2% OVER  | 56.194 us -> 58.851 us (+4.7%)         |             |
| scrollback_memory_realworld_build_output                                       | 141.122 us       | 144.204 us   | +2.2%       |                                        |             |
| scrollback_memory_realworld_ls_color                                           | 344.272 us       | 331.361 us   | -3.8%       |                                        |             |
| shape_placeholder_line/typical_w80                                             | 546.610 us       | 530.675 us   | -2.9%       |                                        |             |
| shape_placeholder_line/wide_w200                                               | 538.586 us       | 528.326 us   | -1.9%       |                                        |             |
| shaping_crossframe/shape_visible_identical_redraw                              | 14.838 us        | 15.463 us    | +4.2%       |                                        |             |
| shaping_crossframe/shape_visible_persistent_fm_cache                           | 394.779 us       | 399.241 us   | +1.1%       |                                        |             |
| shaping_crossframe/shape_visible_scroll_by_one_line                            | 204.981 us       | 196.887 us   | -3.9%       |                                        |             |
| shaping_ligatures/shape_visible/ligatures_off                                  | 590.115 us       | 624.333 us   | +5.8% OVER  | 849.268 us -> 1.064 ms (+25.3% OVER)   |             |
| shaping_ligatures/shape_visible/ligatures_on                                   | 968.005 us       | 996.022 us   | +2.9%       | 1.294 ms -> 1.409 ms (+8.9% OVER)      |             |
| shaping_ligatures/shape_visible_cache_hit                                      | 5.861 us         | 5.970 us     | +1.9%       | 5.907 us -> 5.991 us (+1.4%)           |             |
| shaping_ligatures/shape_visible_partial_dirty_200x50                           | 26.615 us        | 27.664 us    | +3.9%       | 27.047 us -> 27.286 us (+0.9%)         |             |
| softwrap_heavy/wrap_long_line_to_width_10                                      | 164.412 us       | 130.346 us   | -20.7%      |                                        |             |

**134.13b capture (quiet machine, Task 137 paused; scoped).** `before_134_13b` at `f171cf67`,
`after_134_13b` at `e236947d`, 134.3c's settings; the two groups with a row over 5% re-run on
both sides (200 samples, 15 s). **The gate fired on one row:**
`bench_sustained_output_at_capacity/seq_200_burst` +7.4% / +11.0%, although its instruction
count fell (~410M base, ~343M after; 134.13b findings). `alt_screen_transition_e2e/leave`
+6.8% / +6.1% (not a gated group). Every other targeted row is flat or faster: dirty snapshots
-17% to -42%, after-feed snapshots -13% to -34%, `flatten_url_heavy` -27%, `ansi_heavy` -8% /
-10%. Reported to the maintainer.

| Benchmark (group/id)                                                         | before_134_13b | after_134_13b | change     | re-run (base -> HEAD)                 |
| ---------------------------------------------------------------------------- | -------------- | ------------- | ---------- | ------------------------------------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24                          | 17.175 us      | 17.852 us     | +3.9%      |                                       |
| bench_alt_screen_transition_e2e/enter_alt_80x24                              | 17.367 us      | 17.688 us     | +1.8%      |                                       |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24                   | 16.038 us      | 17.134 us     | +6.8% OVER | 11.110 us -> 11.784 us (+6.1% OVER)   |
| bench_build_snapshot/build_snapshot_80x24_clean                              | 128.7 ns       | 126.8 ns      | -1.4%      |                                       |
| bench_build_snapshot/build_snapshot_80x24_dirty                              | 24.472 us      | 14.271 us     | -41.7%     |                                       |
| bench_build_snapshot/build_snapshot_80x24_dirty_cjk                          | 16.155 us      | 12.253 us     | -24.2%     |                                       |
| bench_build_snapshot/build_snapshot_80x24_dirty_combining                    | 13.873 us      | 10.036 us     | -27.7%     |                                       |
| bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags              | 12.370 us      | 10.326 us     | -16.5%     |                                       |
| bench_build_snapshot/build_snapshot_80x24_dirty_mixed                        | 22.060 us      | 15.076 us     | -31.7%     |                                       |
| bench_build_snapshot/build_snapshot_80x24_partial_dirty                      | 10.536 us      | 10.006 us     | -5.0%      |                                       |
| bench_build_snapshot_command_blocks/clean/0                                  | 131.6 ns       | 127.6 ns      | -3.1%      |                                       |
| bench_build_snapshot_command_blocks/clean/10000                              | 770.2 ns       | 775.1 ns      | +0.6%      |                                       |
| bench_build_snapshot_command_blocks/clean/500                                | 174.4 ns       | 168.2 ns      | -3.5%      |                                       |
| bench_build_snapshot_command_blocks/text_change/0                            | 619.7 ns       | 643.0 ns      | +3.8%      |                                       |
| bench_build_snapshot_command_blocks/text_change/10000                        | 3.245 us       | 2.969 us      | -8.5%      |                                       |
| bench_build_snapshot_command_blocks/text_change/500                          | 2.451 us       | 2.315 us      | -5.5%      |                                       |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean           | 130.1 ns       | 125.0 ns      | -3.9%      |                                       |
| bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty           | 3.316 ms       | 3.120 ms      | -5.9%      |                                       |
| bench_flatten_url_heavy/visible_80x50_with_urls                              | 73.806 us      | 54.080 us     | -26.7%     |                                       |
| bench_handle_sgr_indexed/handle_incoming_data/4117                           | 77.952 us      | 75.207 us     | -3.5%      |                                       |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100                | 42.274 us      | 28.166 us     | -33.4%     |                                       |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24                 | 9.756 us       | 9.517 us      | -2.5%      |                                       |
| bench_scroll_into_compressed_region/scrollback_flatten_1024_compressed_rows  | 2.047 ms       | 1.764 ms      | -13.8%     |                                       |
| bench_scroll_into_compressed_region/visible_flatten_scrolled_into_compressed | 130.721 us     | 121.344 us    | -7.2%      |                                       |
| bench_sustained_output_at_capacity/seq_200_burst                             | 103.212 us     | 110.803 us    | +7.4% OVER | 99.542 us -> 110.478 us (+11.0% OVER) |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines               | 1.804 ms       | 1.666 ms      | -7.6%      |                                       |
| render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines                | 187.821 us     | 169.383 us    | -9.8%      |                                       |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed                 | 29.490 us      | 19.359 us     | -34.4%     |                                       |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk                  | 43.863 us      | 37.311 us     | -14.9%     |                                       |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining            | 46.494 us      | 33.717 us     | -27.5%     |                                       |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags      | 41.949 us      | 36.561 us     | -12.8%     |                                       |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed                | 54.533 us      | 36.661 us     | -32.8%     |                                       |
| shaping_ligatures/shape_visible/ligatures_off                                | 1.161 ms       | 1.045 ms      | -10.0%     |                                       |
| shaping_ligatures/shape_visible/ligatures_on                                 | 1.555 ms       | 1.466 ms      | -5.8%      |                                       |
| shaping_ligatures/shape_visible_cache_hit                                    | 5.877 us       | 5.964 us      | +1.5%      |                                       |
| shaping_ligatures/shape_visible_partial_dirty_200x50                         | 26.351 us      | 26.765 us     | +1.6%      |                                       |

**134.13c capture (quiet machine, Task 137 paused; scoped).** Both sides with the corrected
alternate-screen bench (`iter_batched_ref`), `MALLOC_TRIM_THRESHOLD_=2147483648`, 200 samples,
20 s; `before_134_13c` at `f171cf67` (+ the identical bench edit), `after_134_13c` at
`333eed19`.

| Benchmark (group/id)                                       | before    | after      | change | re-run (base -> HEAD)            |
| ---------------------------------------------------------- | --------- | ---------- | ------ | -------------------------------- |
| bench_alt_screen_transition_e2e/alt_roundtrip_80x24        | 3.652 us  | 3.358 us   | -8.1%  |                                  |
| bench_alt_screen_transition_e2e/enter_alt_80x24            | 3.061 us  | 2.919 us   | -4.6%  |                                  |
| bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24 | 838.9 ns  | 869.9 ns   | +3.7%  |                                  |
| bench_sustained_output_at_capacity/seq_200_burst           | 96.489 us | 103.813 us | +7.6%  | 104.841 us -> 100.121 us (-4.5%) |

Gate passed: no row over 5% on both runs. `seq_200_burst` is not confirmed on re-run (+7.6%
then -4.5%); together with 134.13b's +7.4% / +11.0% and 134.13c's counters (equal instructions
and allocations, fewer cache misses, sign flipping with glibc's tcache setting), it is recorded
as heap-state-sensitive. The 134.13 regression line (134.13, 134.13b, 134.13c) is closed.

**Final capture (134.17 + 134.C12 + 134.C29; 2026-12-05, no other lane).** Base `f171cf67` (with
the identical uncommitted bench edits: alternate-screen, steady-state sustained output, the
cluster row) against HEAD `9e688148`; the prebuilt bench executables were run directly (cargo
recompiled crates when switching packages); each side started at load under 3 (2.3–2.8);
interleaved, twice per side (`j`, `k`); `MALLOC_TRIM_THRESHOLD_=2147483648`, 200 samples, 20 s.
C12 rows pass with large wins (`seq_200_burst` -11.1% / -10.7%, `lf_eviction_*` -11% to -22%,
`feed_data_incremental` -20%). **The gate fires on the shaping rows** (over 5% on both clean
runs): `shape_placeholder_line` +48.8% / +24.2% and +45.6% / +18.6%,
`shaping_crossframe/shape_visible_persistent_fm_cache` +12.9% / +13.0%,
`shape_visible_scroll_by_one_line` +16.0% / +17.7%, `shaping_ligatures/shape_visible`
`ligatures_off` +42.8% / +16.3% and `ligatures_on` +25.6% / +19.5%, `partial_dirty` +13.0% /
+9.3%. The cluster row (data) is bimodal on both sides (88 ms or ~305 ms per run), so its delta
is not meaningful. Stopped and reported; no fix applied.

**134.17b diagnosis (2026-12-05; counters scoped to criterion's timed windows by a clock-bracket
shim, three builds: base, `9f6c9d9a` (134.17 only, a `git archive` export), HEAD; under load,
data only).** Cycles base -> HEAD (134.17 + C29): `persistent_fm_cache` +8.3% + 3.0%,
`scroll_by_one_line` +4.4% + 9.7%, `ligatures_off` +0.4% + 3.5%, `ligatures_on` -0.5% + 2.2%,
`partial_dirty` +4.3% + 1.9%. 134.17's share is per-cell glyph grouping in
`shape_run_canonical` (`RunCells` vectors, `cell_of_glyph` lookups) and a larger
`TemplateGlyph` (L1 misses up 15–30%); C29's share is the rebase collecting through
`.filter().map()` (a `Filter` has a zero size hint: +300 mallocs per frame, `Vec::from_iter` +
`realloc`) and a libm `fmaf` per glyph (`f32::mul_add` without an FMA target feature).
`shape_placeholder_line` is **not** a code regression: instructions within 0.1% and cycles flat
or lower; about 95% of its timed span is dropping the `FontManager`, which `iter_batched` passes
by value (the ligature rows spend about 60% there), so its wall time tracks heap state.
Fix candidates (none applied): rebase with an exact-size `Vec` (or filter only templates that
hold a confined glyph), about -4% to -10% on the cached rows, removes the +300 mallocs; skip
`mul_add` when the em offset is zero (bit-identical), about -2% to -4%; a fast path for runs
with no zero-width entries emitting the old glyphs, about -5% (medium risk); shrink
`TemplateGlyph`; reuse per-run scratch vectors. Bench method: `shape_visible_clusters` loaded
the system fallback fonts inside the timed span (~340 ms, bimodal); its setup now resolves every
code point of the workload before timing (identical edit in both trees, uncommitted in the base
worktree): 1.80–1.85 ms base, 1.89–2.00 ms HEAD, spread under 3%. Switching the ligature and
placeholder rows to `iter_batched_ref` would remove the timed `FontManager` drop but changes
what they measure; not applied, decision with the maintainer.

**User ruling (2026-12-05): 134.17b fix pass with candidates A–D.** (A) exact-size `Vec` for
template re-placement, or filter only templates that hold a confined glyph; identical output.
(B) skip `mul_add` when the em offset is zero; bit-identical, tested. (C) a fast path for runs
with no zero-width entries emitting the old glyphs, with an equivalence test against the
general path (single-code-point lines including wide cells, ligatures on and off, box drawing,
and a line mixing both kinds so the dispatch boundary is covered). (D) reuse per-run scratch
vectors. Not authorised: shrinking `TemplateGlyph`. The `iter_batched_ref` change to the
ligature and placeholder rows awaits the user; those benches stay unchanged. After the pass:
counters on the seven rows (data), then "ready for capture"; the capture waits for the bench
answer.

**Fix pass done (134.17b).** (A) the rebase pushes into `Vec::with_capacity(template.len())`;
(B) `rebased_x` skips `mul_add` for a zero offset (bit-identical, tested over 8 x 8 x 7 x 6
values); (C) `build_shaped_glyphs` dispatches runs with no zero-width entry to
`place_single_code_point_cells` (the pre-cluster placement), which declines when two
consecutive glyphs share a code point; everything else goes to `place_glyphs_by_cell`; an
equivalence test compares the paths field for field on ASCII, operators, box drawing, block
elements and CJK with ligatures off and on, plus a mixed line; (D) `GlyphScratch` owned by the
`ShapingCache` is cleared and refilled per run. Each shortcut was broken deliberately and a test
failed. Counters (data, per iteration, cycles base / before / fix): `persistent_fm_cache` 2.15M
/ 2.41M / 2.18M, `scroll_by_one_line` 1.10M / 1.27M / 1.16M, `ligatures_off` 3.00M / 3.07M /
2.92M, `ligatures_on` 5.18M / 5.19M / 5.16M, `partial_dirty` 153.8k / 162.6k / 155.4k;
mallocs now at or below base; instructions still +5.5% / +8.8% above base on the two
crossframe rows (the larger `TemplateGlyph`, not authorised to change).

**Candidate E (user ruling, 2026-12-06).** `TemplateGlyph` shrank from 64 to 48 bytes: the
`ShapedGlyph` plus `placement: Option<Box<CellPlacement>>` (em offsets and confinement), `None`
for every glyph alone in its cell; a test pins the size. Output identical (all equivalence and
bit-identity tests pass unchanged). Counters with the current bench files (data; cycles base /
before / fix): `persistent_fm_cache` 2.147M / 2.198M / 2.157M, `scroll_by_one_line` 1.106M /
1.174M / 1.147M, `ligatures_off` 1.117M / 1.144M / 1.102M, `ligatures_on` 3.197M / 3.228M /
3.230M, `partial_dirty` 149.3k / 152.7k / 152.7k; placeholder rows flat (instructions +1%).

| Benchmark (group/id)                                                    | base j     | HEAD j     | change j    | base k     | HEAD k     | change k     |
| ----------------------------------------------------------------------- | ---------- | ---------- | ----------- | ---------- | ---------- | ------------ |
| bench_lf_eviction_at_capacity/compressed                                | 154.415 us | 120.742 us | -21.8%      | 148.007 us | 129.548 us | -12.5%       |
| bench_lf_eviction_at_capacity/image                                     | 239.394 us | 211.537 us | -11.6%      | 243.528 us | 208.662 us | -14.3%       |
| bench_lf_eviction_at_capacity/plain                                     | 220.950 us | 192.111 us | -13.1%      | 219.637 us | 189.483 us | -13.7%       |
| bench_lf_eviction_at_capacity/prompts                                   | 216.738 us | 192.419 us | -11.2%      | 223.470 us | 186.087 us | -16.7%       |
| bench_lf_eviction_long_run/plain/10000                                  | 21.014 ms  | 16.873 ms  | -19.7%      | 20.921 ms  | 17.302 ms  | -17.3%       |
| bench_lf_eviction_scaling/plain/1000                                    | 160.643 us | 128.382 us | -20.1%      | 162.614 us | 127.748 us | -21.4%       |
| bench_lf_eviction_scaling/plain/10000                                   | 228.970 us | 184.802 us | -19.3%      | 218.906 us | 183.585 us | -16.1%       |
| bench_lf_eviction_scaling/plain/50000                                   | 257.313 us | 223.560 us | -13.1%      | 256.582 us | 222.453 us | -13.3%       |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/100           | 64.481 us  | 16.560 us  | -74.3%      | 77.230 us  | 16.272 us  | -78.9%       |
| bench_lf_flatten_at_capacity/lf_then_flatten_steady_state/24            | 5.881 us   | 5.921 us   | +0.7%       | 5.663 us   | 5.698 us   | +0.6%        |
| bench_sustained_output_at_capacity/seq_200_burst                        | 28.399 us  | 25.234 us  | -11.1%      | 28.648 us  | 25.586 us  | -10.7%       |
| instanced_fg/build_fg_instances/200x50                                  | 927.646 us | 897.841 us | -3.2%       | 938.638 us | 898.381 us | -4.3%        |
| instanced_fg/build_fg_instances/80x24                                   | 768.351 us | 752.656 us | -2.0%       | 765.642 us | 765.205 us | -0.1%        |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50   | 930.903 us | 880.777 us | -5.4%       | 931.319 us | 883.913 us | -5.1%        |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50           | 184.974 us | 151.472 us | -18.1%      | 186.427 us | 153.862 us | -17.5%       |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50            | 3.717 us   | 3.032 us   | -18.4%      | 3.669 us   | 3.027 us   | -17.5%       |
| render_terminal_text/feed_data_incremental/1000_lines                   | 1.839 ms   | 1.458 ms   | -20.7%      | 1.843 ms   | 1.465 ms   | -20.5%       |
| render_terminal_text/feed_data_incremental/100_lines                    | 179.864 us | 144.208 us | -19.8%      | 179.186 us | 144.724 us | -19.2%       |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed            | 31.123 us  | 19.910 us  | -36.0%      | 30.594 us  | 20.490 us  | -33.0%       |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk             | 44.952 us  | 37.455 us  | -16.7%      | 43.621 us  | 38.395 us  | -12.0%       |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining       | 46.958 us  | 34.865 us  | -25.8%      | 46.606 us  | 33.000 us  | -29.2%       |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags | 42.074 us  | 36.583 us  | -13.1%      | 41.750 us  | 36.647 us  | -12.2%       |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed           | 55.765 us  | 38.410 us  | -31.1%      | 56.334 us  | 35.001 us  | -37.9%       |
| shape_placeholder_line/typical_w80                                      | 410.385 us | 610.852 us | +48.8% OVER | 537.314 us | 667.462 us | +24.2% OVER  |
| shape_placeholder_line/wide_w200                                        | 416.217 us | 605.985 us | +45.6% OVER | 582.504 us | 690.681 us | +18.6% OVER  |
| shaping_crossframe/shape_visible_identical_redraw                       | 15.479 us  | 15.791 us  | +2.0%       | 15.350 us  | 15.898 us  | +3.6%        |
| shaping_crossframe/shape_visible_persistent_fm_cache                    | 390.008 us | 440.355 us | +12.9% OVER | 388.413 us | 438.716 us | +13.0% OVER  |
| shaping_crossframe/shape_visible_scroll_by_one_line                     | 198.163 us | 229.859 us | +16.0% OVER | 198.063 us | 233.056 us | +17.7% OVER  |
| shaping_ligatures/shape_visible/ligatures_off                           | 514.974 us | 735.448 us | +42.8% OVER | 669.976 us | 779.274 us | +16.3% OVER  |
| shaping_ligatures/shape_visible/ligatures_on                            | 909.146 us | 1.142 ms   | +25.6% OVER | 1.094 ms   | 1.307 ms   | +19.5% OVER  |
| shaping_ligatures/shape_visible_cache_hit                               | 5.799 us   | 6.006 us   | +3.6%       | 5.844 us   | 5.925 us   | +1.4%        |
| shaping_ligatures/shape_visible_clusters                                | 306.010 ms | 88.131 ms  | -71.2%      | 88.188 ms  | 303.009 ms | +243.6% OVER |
| shaping_ligatures/shape_visible_partial_dirty_200x50                    | 26.688 us  | 30.145 us  | +13.0% OVER | 27.181 us  | 29.704 us  | +9.3% OVER   |

**134.17b capture (2026-12-06).** Base `f171cf67` (identical uncommitted bench edits) against
HEAD `e279ceae`, prebuilt executables, interleaved, twice per side (`p`, `q`), pinned, 200
samples, 20 s. Quiet test per side: CPU pressure (`/proc/pressure/cpu` some avg10) under 2.00
and `vmstat` idle at least 90% over 2 s; measured avg10 0.00–0.12, idle 92–96%. The load
average stayed at 4–6 throughout from I/O-blocked tasks of a desktop file indexer writing about
240 MB/s (`vmstat` bo 300k–790k blocks/s), accepted by the user as background. **The gate
passes:** no gated row over 5% on both runs. Tightest: `shape_visible_scroll_by_one_line`
+4.6% / +5.1%, `shape_visible_identical_redraw` +4.7% / +5.9%, `ligatures_off` +7.1% / +1.7%,
`shape_placeholder_line/wide_w200` -4.2% / +13.2%. The cluster row (data; the base shapes only
first code points) is +23.2% / +26.1%. Regression checks: `instanced_fg*` -0.2% to -10.6%,
`render_terminal_text_snapshot` -6% to -34%.
Cluster-row profile (data): cycles 2.61M -> 3.19M (+22.5%), instructions +21.6%, mallocs -1.6%.
About 93% of the delta is the shaping engine processing ~70% more code points (harfrust GSUB /
GPOS for marks and vowel signs, +560k of +605k profile cycles); freminal's per-cell grouping and
placement about +75k; the one avoidable item is re-reading units-per-em per run-cache miss
(about +75k, 134.C31).

| Benchmark (group/id)                                                    | base p     | HEAD p     | change p    | base q     | HEAD q     | change q    |
| ----------------------------------------------------------------------- | ---------- | ---------- | ----------- | ---------- | ---------- | ----------- |
| instanced_fg/build_fg_instances/200x50                                  | 942.190 us | 940.349 us | -0.2%       | 940.378 us | 922.453 us | -1.9%       |
| instanced_fg/build_fg_instances/80x24                                   | 773.176 us | 770.552 us | -0.3%       | 776.124 us | 768.104 us | -1.0%       |
| instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50   | 940.558 us | 912.141 us | -3.0%       | 928.377 us | 913.726 us | -1.6%       |
| instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50           | 187.249 us | 170.478 us | -9.0%       | 188.259 us | 168.317 us | -10.6%      |
| instanced_fg_partial_dirty/build_fg_instances_one_row/200x50            | 3.705 us   | 3.374 us   | -8.9%       | 3.723 us   | 3.369 us   | -9.5%       |
| render_terminal_text_snapshot/build_snapshot_after_ansi_feed            | 31.944 us  | 21.171 us  | -33.7%      | 33.198 us  | 21.813 us  | -34.3%      |
| render_terminal_text_snapshot/build_snapshot_after_feed_cjk             | 48.773 us  | 42.417 us  | -13.0%      | 48.265 us  | 41.552 us  | -13.9%      |
| render_terminal_text_snapshot/build_snapshot_after_feed_combining       | 50.153 us  | 37.615 us  | -25.0%      | 49.090 us  | 35.686 us  | -27.3%      |
| render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags | 43.785 us  | 40.994 us  | -6.4%       | 44.151 us  | 41.085 us  | -6.9%       |
| render_terminal_text_snapshot/build_snapshot_after_feed_mixed           | 61.378 us  | 44.712 us  | -27.2%      | 58.568 us  | 41.155 us  | -29.7%      |
| shape_placeholder_line/typical_w80                                      | 60.729 us  | 63.422 us  | +4.4%       | 61.489 us  | 63.820 us  | +3.8%       |
| shape_placeholder_line/wide_w200                                        | 63.419 us  | 60.754 us  | -4.2%       | 60.290 us  | 68.277 us  | +13.2% OVER |
| shaping_crossframe/shape_visible_identical_redraw                       | 15.147 us  | 15.859 us  | +4.7%       | 15.171 us  | 16.066 us  | +5.9% OVER  |
| shaping_crossframe/shape_visible_persistent_fm_cache                    | 392.604 us | 396.402 us | +1.0%       | 393.129 us | 392.054 us | -0.3%       |
| shaping_crossframe/shape_visible_scroll_by_one_line                     | 201.808 us | 211.023 us | +4.6%       | 201.086 us | 211.267 us | +5.1% OVER  |
| shaping_ligatures/shape_visible/ligatures_off                           | 190.660 us | 204.257 us | +7.1% OVER  | 200.426 us | 203.818 us | +1.7%       |
| shaping_ligatures/shape_visible/ligatures_on                            | 591.267 us | 598.449 us | +1.2%       | 594.096 us | 601.672 us | +1.3%       |
| shaping_ligatures/shape_visible_cache_hit                               | 5.999 us   | 6.003 us   | +0.1%       | 5.812 us   | 6.043 us   | +4.0%       |
| shaping_ligatures/shape_visible_clusters                                | 466.101 us | 574.133 us | +23.2% OVER | 461.281 us | 581.727 us | +26.1% OVER |
| shaping_ligatures/shape_visible_partial_dirty_200x50                    | 26.650 us  | 27.325 us  | +2.5%       | 26.651 us  | 27.718 us  | +4.0%       |

**134.C35 F4 capture (2026-12-06).** Base `f171cf67` against HEAD `0ac90256`, prebuilt
executables, interleaved, twice per side (`u`, `v`), 200 samples, 20 s, in an orchestrator-scheduled
quiet slot (an earlier side `s` started while another lane was building and is discarded). Every
side started and ended at CPU pressure avg10 0.00–0.19 and `vmstat` idle 95–96%; load 3.5–7 from
the file indexer's I/O. `handle_incoming_data` -24% to +2%, `seq_200_burst` -13.5% / -9.7%.
**The gate fails on `shaping_ligatures/shape_visible_cache_hit`: +9.8% / +10.2%** (5.79 -> 6.35 us;
+0.1% / +4.0% at `e279ceae`). Stopped; no fix applied.

Profile (data; counters per iteration, median of 3; builds of `e279ceae` and `d82a652a` exported
with `git archive`): `cache_hit` cycles 32.3k base / 33.3k `e279ceae` / 35.4k `d82a652a` / 35.1k
HEAD, with instructions (99.2k vs 99.7k base), L1 misses and mallocs unchanged. The hot function
(`ShapingCache::shape_visible`, the per-line hash inlined) is byte-identical at all three commits;
only its start address mod 64 moved (0, 48, 32), and branch misses went 11 -> 56 -> 55 (base 62)
on the per-`TChar` jump-table dispatch in the line hash. A code-layout effect, not added work;
`e279ceae` was the favourable layout. The placement-module move, the `rebase_into` split and the
C31 lookup are not on the hit path. `partial_dirty` is -0.3% at HEAD (within spread);
`scroll_by_one`'s +7% is the 134.17 work, unchanged since `e279ceae`. C31 on the cluster row:
swash metrics share about 80k -> 10k profile cycles; end to end 3.19M -> 3.18M cycles (within
spread). Fix candidates are with the orchestrator (134.C36).

| Benchmark (group/id)                                                 | base u     | HEAD u     | change u    | base v     | HEAD v     | change v    |
| -------------------------------------------------------------------- | ---------- | ---------- | ----------- | ---------- | ---------- | ----------- |
| bench_handle_incoming_data/handle_incoming_data_4096                 | 132.266 us | 100.211 us | -24.2%      | 132.161 us | 99.790 us  | -24.5%      |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960             | 143.583 us | 142.508 us | -0.7%       | 144.571 us | 143.431 us | -0.8%       |
| bench_handle_incoming_data/handle_incoming_data_combining/4028       | 170.138 us | 163.152 us | -4.1%       | 171.037 us | 164.636 us | -3.7%       |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050 | 130.019 us | 132.810 us | +2.1%       | 130.869 us | 130.993 us | +0.1%       |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920           | 156.591 us | 135.152 us | -13.7%      | 156.734 us | 134.439 us | -14.2%      |
| bench_sustained_output_at_capacity/seq_200_burst                     | 31.071 us  | 26.864 us  | -13.5%      | 30.360 us  | 27.426 us  | -9.7%       |
| shape_placeholder_line/typical_w80                                   | 63.002 us  | 63.119 us  | +0.2%       | 62.280 us  | 60.617 us  | -2.7%       |
| shape_placeholder_line/wide_w200                                     | 61.666 us  | 61.051 us  | -1.0%       | 61.544 us  | 64.291 us  | +4.5%       |
| shaping_crossframe/shape_visible_identical_redraw                    | 14.839 us  | 15.397 us  | +3.8%       | 14.819 us  | 15.283 us  | +3.1%       |
| shaping_crossframe/shape_visible_persistent_fm_cache                 | 389.070 us | 401.301 us | +3.1%       | 390.386 us | 403.435 us | +3.3%       |
| shaping_crossframe/shape_visible_scroll_by_one_line                  | 206.286 us | 211.282 us | +2.4%       | 203.363 us | 213.947 us | +5.2% OVER  |
| shaping_ligatures/shape_visible/ligatures_off                        | 192.378 us | 198.344 us | +3.1%       | 191.947 us | 195.442 us | +1.8%       |
| shaping_ligatures/shape_visible/ligatures_on                         | 581.452 us | 585.687 us | +0.7%       | 581.925 us | 596.264 us | +2.5%       |
| shaping_ligatures/shape_visible_cache_hit                            | 5.787 us   | 6.352 us   | +9.8% OVER  | 5.849 us   | 6.447 us   | +10.2% OVER |
| shaping_ligatures/shape_visible_clusters                             | 465.038 us | 576.563 us | +24.0% OVER | 459.223 us | 572.670 us | +24.7% OVER |
| shaping_ligatures/shape_visible_partial_dirty_200x50                 | 27.637 us  | 28.560 us  | +3.3%       | 26.864 us  | 29.139 us  | +8.5% OVER  |

**134.C36 capture (2026-12-06).** Base `f171cf67` against HEAD `884764b8`, same method and
groups as the F4 capture, scheduled quiet slot, runs `w` and `x`; every side started and ended at
CPU pressure avg10 0.00–0.18 and `vmstat` idle 94–96%. `shape_visible_cache_hit` +0.2% / +1.1%
(fixed). **The gate fails on `shaping_crossframe/shape_visible_identical_redraw`: +5.1% / +6.6%**
(+4.7% / +5.9% at `e279ceae`, +3.8% / +3.1% at `0ac90256`). Stopped; no fix applied.

Profile (data; counters per iteration, median of 3): the workload is ASCII only and never reaches
`hash_other_char` (0 samples). `identical_redraw` cycles 82.95k base / 86.11k `0ac90256` / 88.79k
HEAD with instructions 231.8k / 228.2k / 218.2k (-5.9%) and branch misses, L1 misses and mallocs
unchanged; control `cache_hit` 32.30k / 35.48k / 32.32k cycles, branch misses 62 / 55 / 11. The
line-hash loop is bound by `FxHasher`'s dependent `add`/`imul` chain (about 7 cycles per character,
roughly 70k of the row's cycles); the new loop layout schedules that chain about 0.6 cycles per
character worse. Layout and scheduling, not added work. Fix candidates are with the
orchestrator (134.C37).

| Benchmark (group/id)                                                 | base w     | HEAD w     | change w    | base x     | HEAD x     | change x    |
| -------------------------------------------------------------------- | ---------- | ---------- | ----------- | ---------- | ---------- | ----------- |
| bench_handle_incoming_data/handle_incoming_data_4096                 | 132.024 us | 99.668 us  | -24.5%      | 130.949 us | 100.551 us | -23.2%      |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960             | 145.141 us | 142.228 us | -2.0%       | 143.645 us | 142.268 us | -1.0%       |
| bench_handle_incoming_data/handle_incoming_data_combining/4028       | 172.248 us | 163.447 us | -5.1%       | 169.260 us | 164.161 us | -3.0%       |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050 | 131.348 us | 131.946 us | +0.5%       | 130.024 us | 131.981 us | +1.5%       |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920           | 156.287 us | 134.570 us | -13.9%      | 156.821 us | 134.318 us | -14.3%      |
| bench_sustained_output_at_capacity/seq_200_burst                     | 32.442 us  | 26.524 us  | -18.2%      | 30.689 us  | 27.190 us  | -11.4%      |
| shape_placeholder_line/typical_w80                                   | 62.653 us  | 62.380 us  | -0.4%       | 63.698 us  | 61.248 us  | -3.8%       |
| shape_placeholder_line/wide_w200                                     | 65.704 us  | 62.159 us  | -5.4%       | 62.908 us  | 60.939 us  | -3.1%       |
| shaping_crossframe/shape_visible_identical_redraw                    | 15.142 us  | 15.907 us  | +5.1% OVER  | 14.794 us  | 15.776 us  | +6.6% OVER  |
| shaping_crossframe/shape_visible_persistent_fm_cache                 | 393.179 us | 398.138 us | +1.3%       | 394.922 us | 393.168 us | -0.4%       |
| shaping_crossframe/shape_visible_scroll_by_one_line                  | 200.867 us | 210.172 us | +4.6%       | 202.307 us | 208.935 us | +3.3%       |
| shaping_ligatures/shape_visible/ligatures_off                        | 193.459 us | 197.653 us | +2.2%       | 190.633 us | 198.463 us | +4.1%       |
| shaping_ligatures/shape_visible/ligatures_on                         | 578.100 us | 590.005 us | +2.1%       | 581.319 us | 582.429 us | +0.2%       |
| shaping_ligatures/shape_visible_cache_hit                            | 5.819 us   | 5.829 us   | +0.2%       | 5.762 us   | 5.822 us   | +1.1%       |
| shaping_ligatures/shape_visible_clusters                             | 459.668 us | 560.763 us | +22.0% OVER | 462.964 us | 571.940 us | +23.5% OVER |
| shaping_ligatures/shape_visible_partial_dirty_200x50                 | 27.712 us  | 27.211 us  | -1.8%       | 26.989 us  | 28.231 us  | +4.6%       |

**134.C37 capture (2026-12-06).** Base `f171cf67` against HEAD `c3bbdabb`, same method and groups,
scheduled quiet slot, runs `y` and `z`; every side started and ended at CPU pressure avg10
0.00–0.12 and `vmstat` idle 95–96%. **The gate passes:** no gated row over 5% on both runs.
`identical_redraw` -39.8% / -40.4%, `cache_hit` -38.4% / -39.0%, `partial_dirty` -22.5% / -19.4%;
the placeholder rows are over 5% in one run each with the other run below base (`typical_w80`
+12.1% / -8.4%, `wide_w200` +1.7% / +10.4%), the bimodal spread these rows have shown since the
`iter_batched_ref` change. The cluster row (data) is +24.8% / +24.2%.

| Benchmark (group/id)                                                 | base y     | HEAD y     | change y    | base z     | HEAD z     | change z    |
| -------------------------------------------------------------------- | ---------- | ---------- | ----------- | ---------- | ---------- | ----------- |
| bench_handle_incoming_data/handle_incoming_data_4096                 | 132.257 us | 99.171 us  | -25.0%      | 131.440 us | 99.412 us  | -24.4%      |
| bench_handle_incoming_data/handle_incoming_data_cjk/3960             | 143.714 us | 140.242 us | -2.4%       | 142.729 us | 141.401 us | -0.9%       |
| bench_handle_incoming_data/handle_incoming_data_combining/4028       | 168.368 us | 163.407 us | -2.9%       | 168.494 us | 164.739 us | -2.2%       |
| bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050 | 130.061 us | 131.994 us | +1.5%       | 131.706 us | 133.098 us | +1.1%       |
| bench_handle_incoming_data/handle_incoming_data_mixed/3920           | 155.923 us | 135.054 us | -13.4%      | 157.995 us | 133.315 us | -15.6%      |
| bench_sustained_output_at_capacity/seq_200_burst                     | 30.179 us  | 27.791 us  | -7.9%       | 31.446 us  | 27.297 us  | -13.2%      |
| shape_placeholder_line/typical_w80                                   | 58.014 us  | 65.039 us  | +12.1% OVER | 63.122 us  | 57.827 us  | -8.4%       |
| shape_placeholder_line/wide_w200                                     | 59.459 us  | 60.454 us  | +1.7%       | 59.794 us  | 65.983 us  | +10.4% OVER |
| shaping_crossframe/shape_visible_identical_redraw                    | 14.847 us  | 8.938 us   | -39.8%      | 15.023 us  | 8.947 us   | -40.4%      |
| shaping_crossframe/shape_visible_persistent_fm_cache                 | 385.530 us | 395.479 us | +2.6%       | 389.509 us | 394.123 us | +1.2%       |
| shaping_crossframe/shape_visible_scroll_by_one_line                  | 201.073 us | 205.771 us | +2.3%       | 198.746 us | 204.734 us | +3.0%       |
| shaping_ligatures/shape_visible/ligatures_off                        | 191.203 us | 198.200 us | +3.7%       | 197.905 us | 200.902 us | +1.5%       |
| shaping_ligatures/shape_visible/ligatures_on                         | 586.470 us | 608.679 us | +3.8%       | 586.456 us | 593.222 us | +1.2%       |
| shaping_ligatures/shape_visible_cache_hit                            | 5.795 us   | 3.571 us   | -38.4%      | 5.834 us   | 3.561 us   | -39.0%      |
| shaping_ligatures/shape_visible_clusters                             | 460.796 us | 575.174 us | +24.8% OVER | 459.769 us | 571.018 us | +24.2% OVER |
| shaping_ligatures/shape_visible_partial_dirty_200x50                 | 26.916 us  | 20.849 us  | -22.5%      | 27.056 us  | 21.811 us  | -19.4%      |

## Task 135 — Graphics Protocol Conformance (v0.13.1)

**Goal.** Fix every protocol-level graphics deviation that does not need the placement-model
rewrite.

**Audit findings (items not covered by 126.2 or Task 136).**

- **Responses.** Freminal replies to commands carrying neither `i` nor `I`; kitty is silent
  (`graphics_kitty.rs:1450-1454, 1526-1538, 2528-2539`). Parse errors get no response.
  `i`+`I` together is not rejected with `EINVAL`. `r=` is not echoed on `a=f`/`a=a`. The
  last chunk's `q` is ignored. The error codes `EPERM`, `EIO` and `ENOTSUP` are invented,
  while `EBADF`, `EFBIG`, `ENOSPC`, `ENOMEM` and `EILSEQ` are missing.
- **Ids.** Auto-assigned ids come from a process-global counter shared with sixel, iTerm2 and
  all panes, so they can collide with client ids (`image_store.rs:21,49`). Re-transmitting an
  existing id does not delete its placements.
- **Transmission.**
  - `a=q` checks only the format and never tries the medium.
  - `S=`/`O=` are ignored for files.
  - A shm name without a leading `/` is accepted.
  - Limits are absent: unbounded inflate, unbounded chunk accumulation, a client-supplied
    `S` trusted as capacity, and no 10000 px / 400 MB limits.
  - `o=z` inflation is capped at `MAX_KITTY_DATA_BYTES` only (Task 129), not at the size
    implied by `s`/`v`/`f` (129 review; written here by Task 147).
  - A chunked `a=f` continuation carrying `a=f` (required by spec) restarts the transfer
    (`graphics_kitty.rs:271-285`; the test uses a non-conformant shape).
- **Animation.**
  - An `a=f,r=N` edit does not use the existing frame as its canvas.
  - `a=a`/`a=c` ignore `I=`.
  - A forced current frame (`c=`) re-snaps every tick.
  - Gapless frames show for 40 ms.
  - `s=1` doesn't reset loops.
- **Deletes.**
  - `d=a/A` wipes virtual placements and all relative-placement records.
  - `d=n/N` ignores `p` and the "newest only" rule.
  - `d=f/F` deletes all frames instead of frame `r`.
- **Window size.**
  - `CSI 14 t` reports the OS window's outer rectangle (`rendering.rs:412-434`;
    `window_manipulation.rs:236-237` maps `14` to the window rather than the text area).
  - TIOCGWINSZ pixel size is 0 at first spawn and after DECCOLM.
- **Tests that enshrine deviations** must be rewritten: `kitty_delete_all_clears_virtual_placements`,
  `kitty_animation_frame_chunked_transfer_reassembles`, and
  `kitty_query_*` (format only).

**Scope sketch.** Work items G1, G2 (the remainder after 126.2), G3, G7, G8, G10 and G11 from
the audit:

- a typed `KittyGraphicsError` with a wire-code `Display`;
- id-model separation;
- `a=q` running the full load path without storing;
- limits via the Task 129 assembler;
- animation and delete parity;
- `CSI 14 t` semantics;
- a conformance suite ported from kitty's `kitty_tests/graphics.py`.

**Open questions.**

- Silence for id-less commands: follow kitty's code (silent) or the spec's "when specifying
  an id" reading; the two agree.
- `c`+`r` given together: stretch (kitty code; freminal today) or letterbox (spec prose).

**Routed from 147.14 (2026-11-20).** Decide, against kitty's source, whether a marked `t=t`
file is deleted when the read fails after the open (over the size cap, read error). Today
Windows deletes it (delete-on-close is requested at open) and unix keeps it. Align both.

**Routed from the Task 147 review (2026-11-20), A13.** On Windows, the delete-on-close open
has no check that the opened object is the canonicalised file (unix binds `(dev, ino)`); a
path swapped for a reparse point between `canonicalize` and the open could be deleted. The
std file-ID accessors are unstable; decide together with the read-failure question above.

### Split (decided at activation)

- **Part A (Phase 1, below):** responses and the typed error, ids, transmission and limits,
  animation, `d=f/F`, `CSI 14 t` / TIOCGWINSZ, the `t=t` decisions, conformance tests.
  None of it depends on the placement model.
- **Part B (Phase 2, folded into Task 136):** `d=a/A` (virtual placements and relative
  records), `d=n/N` (`p` and newest-only), the remaining `d=i`/`d=p` details, and the rewrite
  of `kitty_delete_all_clears_virtual_placements`. These operate on placements, which 136
  replaces; doing them first would be done twice.

Recon facts that fix the part A scope (code at `d44588e0`; `GK` is
`freminal-terminal-emulator/src/terminal_handler/graphics_kitty.rs`, `IS` is
`freminal-buffer/src/image_store.rs`):

- Replies are `&'static str` literals (`"ECODE:text"`) sent through `send_kitty_error`,
  `send_kitty_medium_error` and `medium_error_reply`, with the `quiet` policy duplicated at
  each call site. `medium_error_reply` deliberately collapses every host-medium failure to one
  `EBADF` reply (trust-boundary rule from Tasks 129/147); the typed error keeps that collapse.
- `NEXT_IMAGE_ID` (`IS:21,49`) is one process-global counter used by kitty, sixel and iTerm2
  in every pane. `ImageStore` is per buffer and swaps with the alternate screen.
- Already fixed by 129/147: bounded chunk accumulation (`BoundedChunkAssembler`), the inflate
  cap at `MAX_KITTY_DATA_BYTES`, shm `S`/`O` bounds via `shm_read_bounds`, store quotas.
- `c` + `r` together: stretch (maintainer decision). `t=t` whose read fails after open:
  deleted on both platforms (maintainer decision; 135.1 verifies against kitty).

### Subtasks (part A)

Verification, prohibitions and stop condition are as for Task 134's subtasks.

#### 135.1 — Audit: the response matrix and remaining semantics (READ-ONLY)

Scope: read-only. `GK`, `IS`, `freminal-common/src/buffer_states/kitty_graphics.rs`,
`window_manipulation.rs`, `rendering.rs`, the PTY resize paths, the GUI texture cache, the
kitty graphics spec, and kitty's source as tie-breaker only (GPLv3: prose, no code).

Deliverable, a report that fixes every remaining parameter of 135.2–135.11:

1. The response matrix: for every action (`t`, `T`, `q`, `p`, `f`, `a`, `c`, `d`) and every
   outcome (success, each failure), whether a reply is sent, which code, which ids are
   echoed (`i`, `I`, `p`, `r`), how `q=1` / `q=2` apply, and which chunk's `q` governs a
   chunked command. Include parse-error replies and `i`+`I` together (`EINVAL`). Map every
   code freminal sends today to the matrix and list the codes to add and remove.
2. How the GUI texture cache keys images (by id alone, or by pane and id), and therefore
   whether a per-store id allocator can collide across panes. Recommend the allocator
   design: scope, and how it avoids client-chosen ids.
3. `a=q` semantics: which parts of the load path run (medium, decode, limits) and what is
   stored (nothing).
4. Limits: the 10000-pixel dimension limit and the 400 MB total, where kitty applies them,
   and the `image` crate `Limits` API for PNG.
5. Animation: the expected behaviour for each of the five animation findings.
6. `CSI 14 t`, `CSI 14;2 t` and TIOCGWINSZ pixel sizes per xterm `ctlseqs` and kitty, and the
   first-spawn and DECCOLM paths that send 0.
7. Kitty's `t=t` deletion when the read fails after open. If kitty keeps the file, stop: the
   maintainer decision assumed deletion.
8. Windows file identity for the delete-on-close open: whether `windows-sys` (already in the
   tree or not) offers `GetFileInformationByHandle`, and the minimal safe check.
9. kitty 0.50.0 and 0.51.0 changelog: any graphics protocol change.

Stop after reporting. The orchestrator writes the findings into 135.2–135.11.

**Done (2026-11-21).** Findings below; their parameters are folded into 135.2–135.10, and
135.13–135.14 were added by orchestrator decision.

**Findings (2026-11-21, against kitty master after 0.51.0 and the code at `6e02968a`).**
kitty was read for behaviour only; everything below is prose. kitty functions are cited by
name (`graphics.c` unless noted). Every kitty choice below is a tie-breaker where the spec is
silent, so it is binding for 135.2–135.11 unless marked "(differs from kitty)".

_Item 1, the response matrix._

- **Reply gate.** A reply is built only when `i` or `I` is non-zero. With neither, every
  action is silent, errors included. Freminal today replies `i=0;…` everywhere and
  `i=<auto id>;OK` on an id-less `a=t`.
- **Quiet.** `q=1` suppresses `OK` only; `q>=2` suppresses errors too (freminal already does
  this). For a chunked command the first chunk's `q` applies, replaced by the last chunk's
  `q` when that is non-zero. The reply ids (`i`, `I`, `p`) come from the first chunk.
- **Wire form.** `G` + `i=<i>` + `,I=<I>` + `,p=<p>` + `,r=<r>` + `;` + `OK` or
  `CODE:text`. Each key appears only when non-zero. kitty emits a stray leading comma when
  only `I` is set (`G,I=94;…`); freminal emits `GI=94;…` (differs from kitty). `r=` appears
  only on `a=f` (the resolved 1-based frame number) and on `a=a` errors.
- **`i` and `I` together**, on any action (including `a=d` and a continuation chunk):
  `EINVAL:…`, echoing `i`, `I` and `p`, subject to `q=2`. It is checked first.
- **Parse errors in the control data** (unknown key, bad value, bad flag letter, bad base64)
  drop the command silently in kitty (`parse_graphics_code`). Freminal is already silent; no
  change. 135.3's "parse errors replied where the matrix says so" is therefore empty.
- **Intermediate chunks** get no reply on success; they reply on an error (`EFBIG` overflow,
  `EILSEQ` when the continuation's target is gone). Freminal abandons an over-cap transfer
  silently; it replies `EFBIG` instead (subject to the first chunk's `q`).

| Action  | Success reply                                 | Failure codes (kitty)                                                                    |
| ------- | --------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `t`/`T` | `OK` once fully loaded; ids `i`,`I`,`p`       | `EINVAL`, `EFBIG`, `ENOMEM`, `ENODATA`, `EILSEQ`, `EBADF`, `EBADPNG`, `ENOSPC`           |
| `q`     | `OK`; only when `i` is given; echoes `i` only | as `t`, without `ENOSPC`; with `I` only or neither id, silent                            |
| `p`     | `OK`; ids `i`,`I`,`p`                         | `ENOENT`, `ENOPARENT`, `EINVAL` (virtual with parent, self parent), `ECYCLE`, `ETOODEEP` |
| `f`     | `OK` with `r=<frame>`                         | `ENOENT`, `EINVAL`, `ENODATA`, `ENOSPC`, `ENOMEM`, plus the file codes                   |
| `a`     | none, ever                                    | `ENOENT` (echoes `i`,`I`,`p`,`r`); bad `r`/`c`/`s` ignored silently                      |
| `c`     | `OK`; echoes `I` if given, never `r`          | `ENOENT` (image, source `r`, destination `c`; 0 counts as missing), `EINVAL`             |
| `d`     | none, ever                                    | none (only the both-ids `EINVAL`)                                                        |

- `a=T` replies with the transmit result; a placement failure after a successful transmit is
  not reported.
- **Codes.** Freminal sends `EBADF`, `ENODATA`, `ENOENT`, `EINVAL`, `EFBIG`, `ENOPARENT`,
  `ECYCLE`, `ETOODEEP` (kept); `EPERM`, `EIO` and `ENOTSUP` (removed: kitty never sends them;
  `ENOTSUP` is unreachable, `EPERM`/`EIO` only arise in shm paths that the `EBADF` collapse
  already hides). To add: `EFBIG` for chunk overflow, `ENOMEM` for a PNG over the dimension
  limit, `EILSEQ` for a continuation whose target is gone, `EBADPNG` for an image decode
  failure on direct transmission, `ENODATA` for too little raw data (kitty; freminal sends
  `EINVAL:payload size mismatch`) with `EFBIG` for too much.
- **The host-medium collapse stays.** kitty collapses only read failures to
  `EBADF:Failed to read image file` and reports a decode failure of a file it read as
  `EBADPNG`/`EINVAL`. Freminal keeps collapsing every `t=f`/`t=t`/`t=s` failure, decode
  included, so a remote party cannot tell "exists and readable" from "missing" (differs from
  kitty; trust boundary).
- Message text after the colon is free-form; only the code, `OK`, and the exact
  `EBADF:Failed to read image file` are contract.

_Item 2, ids._ The GUI texture cache (`freminal/src/gui/renderer/gpu.rs`,
`image_textures: HashMap<u64, ImageTexture>`) and the animation clocks (`view_state.rs`) are
per pane and keyed by the image id alone. A per-store numeric allocator would therefore not
collide across panes, but it would let the primary and alternate stores of one pane hold the
same id, which the cache can only tell apart by `Arc` address (an ABA hazard) and the
animation clocks cannot tell apart at all. **Decision: separate the two id spaces instead of
moving the counter.** The store's internal key stays a process-unique `u64` from the global
counter (never reused, never client-chosen; sixel and iTerm2 use only this). Kitty's
client-visible id becomes a separate `u32` mapped to the internal id per `ImageStore`
(`client_id -> internal id`). A client `i=` can then never overwrite a sixel, iTerm2 or other
store's image, and the GUI keying is unchanged (no GUI file is touched). An `I=`-only
transmit gets the smallest positive client id not in use in that store (kitty's
`get_free_client_id`), never a value from the global counter, so the echoed `i=` is always a
`u32`. "Newest image with number N" is the greatest internal id associated with N.
Re-transmitting an existing client id (`a=t`/`a=T`, not `a=q`) frees the old image's
placements (cells, real and virtual placements), frames and animation state before the new
data is validated, so a failed re-transmit leaves the id gone (kitty, `free_image_resources`).
(Superseded in mechanism by the revised 135.4 parameters: the spaces are separated by id
range, not by a map, so the placeholder path needs no change.)

_Item 3, `a=q`._ kitty runs the full load: path policy, open, read with `S`/`O`, inflate,
decode, dimension and size checks; it stores nothing (the image has id 0 and cannot replace an
existing one). A marked `t=t` file and a `t=s` object are consumed exactly as for a transmit.
The reply is `i=N;OK` or `i=N;<code>`, silent without `i`. An ordinary load query arriving
mid-transfer keeps freminal's current behaviour (it discards the transfer); a feature query
(`e=`, 135.14) must not touch it (spec).

_Item 4, limits._

- **Dimensions:** `s` or `v` over 10000 is `EINVAL` for raw formats and for `a=f`; exactly
  10000 is allowed. A PNG whose header exceeds 10000 in either dimension is `ENOMEM` (use
  `image::ImageReader` with `Limits { max_image_width: Some(10000), max_image_height:
Some(10000), .. }`, which rejects before allocation).
- **Data size:** kitty's single-image cap is 400,000,000 bytes; freminal's
  `MAX_KITTY_DATA_BYTES` is 400 MiB (419,430,400). Kept (differs from kitty; the difference
  is under 5% and only loosens nothing that matters).
- **`o=z`:** inflate into at most the expected size: `s × v × bpp` for raw data, `S` (if
  given, else `MAX_KITTY_DATA_BYTES`) for PNG. Overflow or a size that differs from the
  expected raw size is `EINVAL`. (kitty assumes 100 KB for PNG without `S`; freminal keeps
  the larger cap, differs from kitty.)
- **`S`/`O` for `t=f`/`t=t`:** read from offset `O`; `S=0` means to end of file; raw reads
  are clamped to the expected size. A short read, or `O` at or past end of file, fails with
  the collapsed `EBADF`.
- **Shared memory names without a leading `/`:** kitty **accepts** them (0.50.0 restored this
  deliberately for sandboxed macOS clients), and so does the spec. Freminal accepts them but
  rejects an interior `/` (`shm_name_is_safe`), which the spec allows. See Q2 below.
- Storage quota: kitty's is 320 MiB per screen, evicting, as freminal's already is. The frame
  pool (5× quota) is a rejection in kitty (`ENOSPC` for a new frame); freminal evicts.
  Unchanged in part A.

_Item 5, animation._

1. **`a=f,r=N` (edit):** the canvas is frame N itself, fully composed; `c=` and `Y=` are not
   used. The edited frame becomes a standalone full frame. A non-zero `z` changes its gap.
   `r` beyond frame count + 1 is clamped (creates a new frame); `r=1` edits the root. A new
   frame (no `r`) uses frame `c` as base, else a `Y` canvas, else transparent black (freminal
   already does this).
2. **`I=` on `a=a` and `a=c`:** resolves to the newest image with that number, as for `a=f`.
3. **`a=a,c=N`:** a one-shot seek. It sets the current frame and restarts its timer only when
   `N` is in range and differs from the current frame. A running animation continues from N
   after N's gap; a stopped one stays on N. Order within one command: gap (`r`+`z`), then
   `c`, then `s`, then `v`. Freminal's sticky `AnimationControl.current_frame` makes the GUI
   tick snap back to N on every tick; the fix conveys the seek as a one-shot (a seek
   generation the tick compares, not a sticky frame).
4. **Gaps:** a new frame gets 40 ms when `z` is absent or 0, `z>0` ms, and 0 (gapless) for
   `z<0`. On an edit or `a=a`, `z=0` leaves the gap unchanged. **Gapless frames are skipped
   during playback** (still reachable by `a=a,c=`); freminal plays them for 40 ms. Playback
   advances one gapful frame per tick (no catch-up). The root frame's default gap: see the
   follow-up note below.
5. **`s` and `v`:** any non-zero `s` resets the loop counter (so `s=1` stops and resets
   loops without moving the frame). `s=2` stops at the last frame and resumes when frames
   arrive; `s=3` loops. `v=0` is ignored; `v=1` is infinite, `v=N` plays N−1 loops (freminal's
   `loop_count` arithmetic already matches).

`d=f`/`d=F` (`handle_delete_frame_command`): needs `i` or `I` and an existing image,
otherwise nothing happens and nothing is replied. The target is frame `r`, clamped to the last
frame; `r` absent or 0 means frame 1 (the root). Deleting the root promotes frame 2. Later
frames renumber down by one; a frame composed on the deleted one is first made standalone. The
gap total shrinks. The current frame clamps to the last frame if past the end, decrements if
after the deleted one, and redisplays if equal. Placements are untouched. With only the root
frame, `d=F` deletes the whole image and its placements and `d=f` does nothing; otherwise case
makes no difference.

_Item 6, window size._ xterm `ctlseqs`: `CSI 14 t` is the **text area** in pixels;
`CSI 14 ; 2 t` is the whole window. Both reply `CSI 4 ; height ; width t`. kitty
(`screen_report_size`): `14` = cell height × rows by cell width × columns of the pane, `14;2`
= the OS window framebuffer size. TIOCGWINSZ (`window.py` `set_geometry`): pixel size =
columns × cell width by rows × cell height, the same as `CSI 14 t`. Freminal today:

- `freminal-common/src/buffer_states/window_manipulation.rs:199` maps `14`/`14;0`/`14;1` to
  `ReportWindowSizeInPixels` and `14;2` to `ReportWindowTextAreaSizeInPixels`: reversed.
- `freminal/src/gui/rendering.rs:669-704` answers `14` from the OS outer rectangle in egui
  points (not physical pixels, not per pane) and `14;2` from `content_rect().max`.
- Paths sending a zero pixel size: DECCOLM via `send_pty_resize`
  (`terminal_handler/scroll_ops.rs:319-326`, called from `terminal_handler/mod.rs` at the
  132-column switch, its restore and `full_reset`); first spawn in
  `freminal/src/gui/tab_spawning.rs` (no `last_sent_size`), `layout_ops.rs:530`, and
  `compute_initial_size` (`gui/mod.rs:848-875`, which uses the window size rather than
  columns × cell); the fallback in `freminal-terminal-emulator/src/io/pty.rs:792-796`.

_Item 7, `t=t` read failure._ kitty (`load_image_data`) deletes a marked temp file whenever
`open()` succeeded, whatever the read's outcome: short read, size cap, read error, recheck
denial, offset past end, and later decode errors. It does not delete when the path policy
refuses before the open or the open fails. **This matches the maintainer decision**; no stop.
Freminal unix keeps the file on any failure after the open (`read_kitty_file`); Windows
deletes it (delete-on-close).

_Item 8, Windows file identity._ No new dependency is needed. `winapi` 0.3.9 is already a
dependency of `freminal-terminal-emulator` (features `handleapi`, `memoryapi`, `winbase`,
`winnt`); `GetFileInformationByHandle` and `GetFinalPathNameByHandleW` are in its `fileapi`
feature, `SetFileInformationByHandle` / `FILE_DISPOSITION_INFO` in `winbase`, and
`FileDispositionInfo` in `minwinbase`. `windows-sys` is not a direct dependency of any crate.
**The minimal safe check:** open with `DELETE | GENERIC_READ` and
`FILE_FLAG_OPEN_REPARSE_POINT` but **without** `FILE_FLAG_DELETE_ON_CLOSE` (a delete-on-close
flag cannot be withdrawn once the open succeeded). Require a regular, non-reparse-point file,
then compare `GetFinalPathNameByHandleW` on the handle with the canonicalised path. Only when
they match, and the read has run (whatever its outcome), mark the handle for deletion with
`SetFileInformationByHandle(FileDispositionInfo, DeleteFile = TRUE)` before it is closed. The
object deleted is then by construction the object read, which is what unix's `(dev, ino)` check
guarantees.

_Item 9, kitty changelog since 0.49.2._ 0.51.0 changes no graphics semantics (rendering fixes,
RIS clearing the alternate screen). **0.50.0 changes the protocol:** two new indexed-colour
formats `f=8` and `f=16` (palette indices that recolour with the colour scheme), a new `e=`
key on `a=q` for querying which keys an action supports, and shared-memory names without a
leading `/` accepted again. Neither new feature exists in freminal. See the open questions.

The spec agrees with kitty on the root frame: it "has no gap" until `a=a,r=1,z=…` sets one,
so in a running animation the root is gapless and skipped (spec, "Controlling animations";
the `z` row of the key table). After `a=a,c=N` onto a gapless frame of a running animation,
the next tick advances past it at once.

**Questions raised by 135.1, and the orchestrator decision 2026-11-21 (maintainer-approved,
binding).**

- **Q1, the 0.50.0 additions.** `f=8`/`f=16` and `a=q,e=` were in neither part A nor any
  other task. Today freminal's parser drops `f=8`/`f=16` as an unknown format and treats
  `a=q,e=…` as an ordinary load query. **Decision: in scope for part A**, as new subtasks
  135.13 (indexed pixel formats) and 135.14 (`e=` feature query), written from the current
  spec. They run **before** 135.11 and 135.12, so the conformance suite and the docs cover
  them. Execution order: 135.2–135.10, 135.13, 135.14, 135.11, 135.12 (135.15, added later, runs
  after 135.14).
- **Q2, shared-memory names (135.6).** 135.6 said to reject a name without a leading `/`.
  kitty 0.50.0 deliberately accepts one, and freminal already does. **Decision: follow the
  spec.** Its `t=s` row requires terminals to accept names with or without a leading `/`
  (for example the macOS sandbox form `app-group-id/name`) and to pass the name unmodified
  to `shm_open()` and `shm_unlink()`. Names must be no longer than the OS maximum. 135.6 is
  rewritten to match. Its "leading `/` rejected" clause is withdrawn and kept struck through,
  with the reason.

**Maintainer decision 2026-11-21 (binding) on the questions raised while writing 135.13 and
135.14, and on the recorded divergences.**

- **135.13, index 254:** ANSI blue, `palette[4]` of the pane's active palette (follows theme
  and OSC 4). Divergence from kitty (its `url_color` config).
- **135.14, host media in a feature-query reply:** `t=f`/`t=t` are omitted while the
  `[security]` policy refuses kitty file transmission and reported when it allows it, tested
  in both states. Divergence from the spec and kitty, for the truthful-capability rule.
- **Every divergence recorded above is accepted as written:** no stray comma on an `I`-only
  reply; the uniform `EBADF` for host-medium failures including decode errors; the 400 MiB
  data cap; the `MAX_KITTY_DATA_BYTES` inflate cap for PNG without `S`; default-valued keys
  omitted from feature-query replies; a `..` path component rejected in shm names.

#### 135.2 — `KittyGraphicsError` (refactor, no behaviour change)

Scope: `GK`, `freminal-common/src/buffer_states/kitty_graphics.rs`, and tests.

What: a typed `KittyGraphicsError` enum, one variant per wire code currently sent, with a
`Display` that produces today's exact wire text, and one `send_kitty_reply` path that owns the
`quiet` policy. Every string literal call site moves to it. The host-medium collapse to one
`EBADF` reply is a single variant used by every host-medium failure. Byte-for-byte identical
replies; existing tests pass unchanged.

Parameters (from 135.1): the variants cover today's wire strings, including the ones 135.3
removes (`EPERM`, `EIO`, `ENOTSUP`), so this subtask changes no byte. Message text stays
free-form per variant; the code before the colon is the contract. `send_kitty_reply` takes
the reply ids (`i`, `I`, `p`, and an `r` slot that 135.3 starts filling) and an
`Ok`/`Err(KittyGraphicsError)` outcome, and applies `q` (`q>=1` drops `OK`, `q>=2` drops
errors) in one place; `a=q`'s special quiet rule moves into it unchanged.

**Done.** 33-variant `KittyGraphicsError` (`thiserror` Display = wire text), `send_kitty_reply`
owns `q`; no reply byte changed. One test-only string (`ENOENT:file not found`) became the
real `ImageNotFound` text.

#### 135.3 — Response policy conformance

Scope: `GK`, `freminal-terminal-emulator/src/ansi_components/` (the kitty APC parse-error
path only), `kitty_graphics.rs`, and tests.

What: the matrix from 135.1 item 1: silence for commands with neither `i` nor `I`, `EINVAL`
for `i`+`I`, `r=` echoed on `a=f` / `a=a`, the final chunk's `q` governs, parse errors
replied where the matrix says so, and the code set corrected (invented codes removed, missing
ones added as variants). Tests that pinned the old replies are rewritten to the matrix.

Parameters (from 135.1, item 1 table and bullets):

- No reply at all when both `i` and `I` are zero (every action, success and error).
- `i` and `I` both non-zero: `EINVAL`, checked before anything else on every action
  (including `a=d` and a continuation chunk), echoing `i`, `I`, `p`, subject to `q=2`.
- Key order `i`, `I`, `p`, `r`; each only when non-zero; no stray leading comma when `i` is
  zero (differs from kitty).
- `a=f` `OK` carries `r=<resolved 1-based frame number>`; `a=a` never replies `OK`, its
  `ENOENT` echoes `r` when given; `a=c` `OK` echoes `I` but not `r`; `a=d` never replies
  (except the both-ids `EINVAL`); `a=q` replies only when `i` is given and echoes `i` only;
  `a=T` replies with the transmit result only.
- Chunked: reply ids from the first chunk; `q` from the first chunk, replaced by the last
  chunk's when that is non-zero. An over-cap transfer replies `EFBIG` (once, subject to
  `q`) instead of abandoning silently.
- Codes: remove `EPERM`, `EIO`, `ENOTSUP`; add `ENODATA` (too little raw data), `EFBIG` (too
  much raw data, chunk overflow), `EBADPNG` (image decode failure, direct medium only),
  `ENOMEM` (used by 135.6 for the PNG dimension limit), `EILSEQ` (continuation whose target
  is gone). The host-medium collapse to `EBADF:Failed to read image file` covers decode
  failures too (differs from kitty, trust boundary).
- Parse errors stay silent; the `ansi_components/` part of the scope is not needed.

**Done.** Reply gate on client-sent ids (`KittyResponseId::for_command`), both-ids `EINVAL`
first on every action, `r=` on `a=f`, chunk `q` rule, `EFBIG` on chunk overflow, codes
corrected (`ENODATA`/`EFBIG` raw length, `EBADPNG`; `EPERM`/`EIO`/`ENOTSUP` removed). Zero
`s`/`v` is `EINVAL` before the length check. `EILSEQ` not added: no reachable site (a
transfer's target cannot vanish between chunks in freminal's model).

#### 135.4 — Image id model

Scope: `IS`, `GK`, `freminal-terminal-emulator/src/terminal_handler/graphics_sixel.rs`,
`freminal-terminal-emulator/src/terminal_handler/graphics_iterm2.rs`, the GUI texture cache
file(s) 135.1 names (only if the allocator design requires a key change), and tests.

What: the allocator 135.1 recommends replaces `NEXT_IMAGE_ID`, so auto-assigned ids never
collide with client-chosen ids; re-transmitting an existing id deletes that id's placements
(through the current cell-level clear, which Task 136 later replaces).

Parameters (from 135.1 item 2; **revised by the task lead before implementation**). The
client-id map design in the 135.1 finding needs the placeholder path to translate ids:
`handle_placeholder_char` in `terminal_handler/mod.rs` stamps the client id it decodes from
the foreground colour straight into the cell. That function is outside this scope and is
rewritten by Tasks 134 and 136. The allocator therefore separates the two spaces by **range**
instead of by map, which keeps the store key equal to the kitty client id:

- Kitty client ids are the store keys `1..=u32::MAX` (`u64::from(i)`), as today.
- The global counter (`NEXT_IMAGE_ID`, used by sixel, iTerm2 and nothing else) starts at
  `2^32` (a named constant), so its ids can never equal a client id.
- An `I`-only transmit gets the smallest positive `u32` not in use as a key in that
  `ImageStore` (kitty's `get_free_client_id`), never a counter id, so the echoed `i=` is always
  a `u32`. Freed ids are reusable. `number_to_id` keeps "newest id for `I`".
- A re-transmit of an existing client id (`a=t`/`a=T`, never `a=q`) clears that image's cells,
  real and virtual placements, frames and animation before the new data is validated
  (kitty's order; a failed re-transmit leaves the id gone).

No GUI or `mod.rs` change. Tests: a client `i=1` cannot replace a sixel or iTerm2 image (their
ids are at or above `2^32`); `I`-only allocation fills gaps and reuses freed ids; re-transmit
clears cells and placements, and a failed re-transmit leaves the id gone. The primary and
alternate stores of one pane can still hold the same client id, as today; see 135.C1.

**Done.** `FIRST_AUTO_IMAGE_ID = 1 << 32` for the counter (sixel, iTerm2, id-less kitty);
`ImageStore::smallest_free_client_id` for `I`-only; re-transmit runs the `d=I` clear first.
Placeholder cells are wiped by it as by `d=i` (135.C9, Task 136).

#### 135.5 — `a=q` full load path; `a=f` continuation

Scope: `GK` and tests (including `kitty_query_*` and
`kitty_animation_frame_chunked_transfer_reassembles`).

What: `a=q` runs the medium, decode and limits of 135.1 item 3 without storing. A chunked
`a=f` continuation chunk that carries `a=f` continues the transfer instead of restarting it
(the dispatch at `GK` ~1036–1060). The two enshrining tests are rewritten to the spec shape.

Parameters (from 135.1 item 3): `a=q` runs consent, the medium read (with `S`/`O` once
135.6 lands), inflate, decode, and the size and dimension checks, then drops the result
without touching the store, the quota or any existing image with that id. A marked `t=t`
file and a `t=s` object are consumed as for a transmit. Reply per 135.3 (only with `i`).
`query_for_an_allowed_or_direct_medium_still_answers_ok` and `kitty_query_rgb_format_*`
are rewritten: a missing file answers the collapsed `EBADF`, a short raw payload answers
`ENODATA`. Continuation: while `Receiving`, a chunk whose action equals the transfer's
action (`a=f` here, and likewise `a=t`/`a=T`) continues the transfer; a different explicit
action still discards it.

**Done.** `a=q` (including chunked) goes through `decode_kitty_payload` and stores nothing;
`continues_kitty_transfer` accepts an actionless or same-action chunk. Decision (spec
silent, kitty as tie-breaker): a mid-transfer chunk repeating the transfer's action is
appended to it even when it carries other keys, including a different `i=`; kitty's
`handle_add_command` likewise appends a direct transmit that arrives mid-load. Two integration
tests (`string_bare_esc.rs`, `tmux_passthrough.rs`) now send a valid query. The
`Discarding` tail gap found in review is 135.C10.

#### 135.6 — Transmission limits

Scope: `GK`, `kitty_graphics.rs`, and tests; `fuzz/regressions/` for each new limit.

What: `S` / `O` honoured for `t=f` / `t=t`; ~~a shm name without a leading `/`
rejected~~ (**withdrawn** by the orchestrator decision of 2026-11-21: the spec requires
terminals to accept names without a leading `/` and kitty 0.50.0 does; replaced by the
shm-name item below); the 10000-pixel dimension limit for raw and PNG data (PNG through
`image` `Limits`); `o=z` inflation capped at the size implied by `s`, `v` and `f`. Each with
a regression test and a fuzz reproducer.

Parameters (from 135.1 item 4 and 6):

- `S`/`O` for `t=f`/`t=t`: read from offset `O`; `S=0` (or absent) reads to end of file;
  raw formats read at most `s × v × bpp`; everything stays under `MAX_KITTY_FILE_BYTES`. A
  short read or `O` at or past end of file fails with the collapsed `EBADF`. No allocation
  sized from `S` before the read confirms the bytes exist.
- Dimensions: `MAX_KITTY_IMAGE_DIMENSION = 10000` (kitty's value); `s` or `v` above it is
  `EINVAL` for raw formats and for `a=f`; exactly 10000 is accepted. PNG (and the other
  `f=100` decoders) decode through `image::ImageReader` with `Limits` setting
  `max_image_width` and `max_image_height` to 10000, so the header is rejected before
  allocation, with `ENOMEM` (kitty's code) on direct transmission and the collapsed `EBADF`
  on a host medium.
- `o=z`: the inflate limit is `s × v × bpp` for raw formats (a result of any other length is
  `EINVAL`), and `S` when given (else `MAX_KITTY_DATA_BYTES`) for PNG.
- Shared-memory names (`shm_name_is_safe`): accept a name with or without a leading `/`,
  including an interior `/` (the macOS sandbox form `app-group-id/name`), and pass it to
  `shm_open()` / `shm_unlink()` (and the Windows mapping open) unmodified. Keep rejecting an
  empty name, a name containing NUL, a name with a `..` path component (defence in depth;
  no sandbox form needs one), and a name longer than the platform maximum: a named constant
  per platform (Linux `NAME_MAX` 255 bytes after the optional leading `/`, macOS
  `PSHMNAMLEN` 31, Windows `MAX_PATH` 260), cited in its doc comment. Tests: `/name`,
  `name`, `group/name` accepted by the check; empty, NUL, `..` component, at the limit and
  one past it rejected. A rejected name answers the collapsed `EBADF`.

**Done (with 135.C7).** `MAX_KITTY_IMAGE_DIMENSION = 10_000` (`EINVAL:image dimensions too
large`, raw and `a=f`); PNG decoded as PNG only (`ImageReader::with_format`) with `Limits`
(10000 per side, `max_alloc` 512 MiB, the `image` default made explicit), over-limit
`ENOMEM:image too large to decode`; `o=z` inflates to at most `s × v × bpp` (raw) or `S`
(PNG); `t=f`/`t=t` honour `S`/`O` through `Read::take` on the verified handle; shm names per
the orchestrator decision (`MAX_SHM_NAME_BYTES` 255 / 31 / 260). Decisions: raw dimensions
are now checked before the medium is read (they bound the read); for `o=z` the file read is
bounded by `S` and the file cap only (a compressed stream is not bounded by the pixel count);
for PNG + `o=z` from a file, `S` is both the read length and the inflate bound, as in kitty
(the spec defines `S` as the PNG size under compression and as the read size for files,
without reconciling them). Five reproducers in `fuzz/regressions/terminal_state/`; see
135.C11 and 135.C12.

Verification adds: `nix develop .#fuzz --command cargo xtask fuzz-replay`.

#### 135.7 — Animation parity

Scope: `GK`, `IS` (animation state only), `freminal/src/gui/view_state.rs` (animation tick
only), and tests.

What: the five animation behaviours exactly as 135.1 item 5 fixes them: `a=f,r=N` edits use
the existing frame as canvas; `a=a` / `a=c` honour `I=`; a forced current frame does not
re-snap each tick; gapless frames are skipped rather than shown for 40 ms; `s=1` resets
loops.

Parameters (from 135.1 item 5): an edit (`r=N`, N ≤ frame count) composes onto frame N
itself and stores the result as a full frame; `r` beyond count + 1 appends; `z=0` on an edit
or `a=a` leaves the gap unchanged. A stored gap of 0 means gapless (the root's default, and
`z<0`); the tick skips gapless frames (bounded by the frame count, so an all-gapless image
does not spin) and advances one gapful frame per tick; the 40 ms default applies only when a
new frame is created without `z`, so the GUI's `0 → 40 ms` mapping and the duplicate
constant in `view_state.rs` go. `a=a,c=N` is a one-shot seek (a seek generation on
`AnimationControl` that the tick consumes once), applied only when N is in range and
different; processing order gap, `c`, `s`, `v`. Any non-zero `s` resets the loop counter
(the GUI clock's `loops_done` too, through the same generation or an equivalent one-shot).
`I=` on `a=a`/`a=c` resolves to the newest image with that number.

Verification adds: the `bench_image_animation_tick` benchmark before and after (15% rule).

**Rulings (orchestrator, 2026-11-21).** Catch-up: the GUI tick advances at most one gapful
frame per tick, with no wall-clock catch-up (spec silent, kitty as tie-breaker: kitty's
`scan_active_animations` advances one frame per scan); a test pins it. Scope extensions:
`..AnimationControl::default()` in three test literals (`freminal/src/gui/terminal/frame_dirty.rs`
twice, `widget.rs` once), and a setup-only rewrite of two `frame_dirty.rs` tests
(`image_frame_change_alongside_a_row_change_still_yields_reevaluate_not_rows`,
`image_frame_change_beats_cursor_change`) so each still tests what its name says. Runs after
135.10 is committed (both edit `GK`).

**Baseline (2026-11-21, quiet machine, `systemd-inhibit --what=sleep:idle`).** Captured at
`bcc7d130` with the uncommitted 135.9 diff in the tree; that diff touches only window-size and
PTY-resize files, none on the bench's path (`ViewState::tick_image_animations`,
`image_store.rs`). Command: `cargo bench -p freminal --bench render_loop_bench --
image_animation_tick --sample-size 200 --measurement-time 20 --save-baseline before_135_7`.

| Benchmark                                      | Baseline (mean, 95% CI)    | No-op re-run                 |
| ---------------------------------------------- | -------------------------- | ---------------------------- |
| `image_animation_tick/tick_8_images_10_frames` | 276.71 ns [273.73, 279.51] | 273.41 ns (−0.44%, p = 0.34) |

**Done (with 135.C8, 135.C14); benchmark after-capture pending a quiet slot.**
`FrameWrite::{Edit, Append}` for `a=f`; gaps per the parameters (40 ms only in `GK`); the GUI
tick takes at most one step to the next gapful frame (no catch-up, all-gapless holds);
`AnimationControl` carries one-shot `seek`, `loop_reset_generation` and `deletion`
(`FrameDeletion::renumber` shared by both sides) instead of the sticky `current_frame`;
`a=a`/`a=c` resolve `I=`; frame data no longer evicts other images and a growing change past
the frame pool answers `ENOSPC:animation frame storage is full`. Mechanical literal fixes in
`frame_dirty.rs`, `widget.rs` and the bench; the two `frame_dirty.rs` tests changed setup only
(50 ms back-date, frame-2 pointer). Only the latest deletion is carried to the GUI: 135.C17.

**After-capture (2026-11-21, quiet machine, at `1d55c292`, which includes 135.C17):**
`image_animation_tick/tick_8_images_10_frames` 342.55 ns [341.90, 343.23], +28.3% against
`before_135_7`; re-run 342.31 ns, +28.9%. **Over the 15% gate: stopped and reported.** Attribution
(detached worktree at `0ed1625f`, 135.7 without 135.C17, same flags): 311.39 ns and 317.79 ns
(+12.5% and +14.8% on the baseline mean). So 135.7 alone costs about 35-40 ns and 135.C17
adds about 25-30 ns more. Remediation: 135.C23. After 135.C23: 278.7 ns (+3%), **within the gate**.

#### 135.8 — `d=f` / `d=F` delete frame `r`

Scope: `GK` (the `d=f/F` arm) and tests.

What: delete only frame `r` (and renumber per 135.1), instead of every frame.

Parameters (from 135.1, `d=f`/`d=F`): needs `i` or `I` and an existing image, else nothing
(no reply). Frame `r`, clamped to the last frame; `r` absent or 0 is frame 1. Deleting the
root promotes frame 2 to root (keeping its own gap). Later frames renumber down; frames are
already stored as full canvases in freminal, so no re-basing is needed. Current frame: clamp
to the last if past the end, decrement if after the deleted one, redisplay if equal.
Placements untouched. With only the root frame left, `d=F` deletes the image (through the
existing free path) and `d=f` does nothing.

**Done.** `remove_image_frame` / `frame_after_delete`; `AnimationControl` is no longer reset
(run mode and loops survive; a forced frame shifts). With only the root, `d=F` runs the
`d=I` clear. The GUI animation clock does not follow a deleted frame: 135.C14.

#### 135.9 — `CSI 14 t` and TIOCGWINSZ pixel sizes

Scope: `freminal-terminal-emulator/src/terminal_handler/window_manipulation.rs`,
`freminal/src/gui/rendering.rs`, the spawn and DECCOLM resize paths 135.1 names
(`tab_spawning.rs`, `layout_ops.rs`, `scroll_ops.rs`), and tests.

What: `CSI 14 t` reports the pane's text area; `CSI 14;2 t` the window; TIOCGWINSZ carries
real pixel sizes at first spawn and after DECCOLM.

Parameters (from 135.1 item 6). Scope correction: the parse table is
`freminal-common/src/buffer_states/window_manipulation.rs` and the PTY-side answers are in
`freminal-terminal-emulator/src/terminal_handler/window_ops.rs` (the path above does not
exist); the zero-pixel paths are `terminal_handler/scroll_ops.rs` (`send_pty_resize`) with
its callers in `terminal_handler/mod.rs`, `freminal/src/gui/tab_spawning.rs`,
`freminal/src/gui/layout_ops.rs`, `compute_initial_size` in `freminal/src/gui/mod.rs`, and
the fallback in `freminal-terminal-emulator/src/io/pty.rs`. All are in scope.

- `CSI 14 t`, `CSI 14;0 t`, `CSI 14;1 t`: the pane's text area, `CSI 4 ; rows × cell height ;
columns × cell width t`, answered on the PTY thread from the handler's cell pixel size and
  grid (like `CSI 16 t`), so it is ordered before a following DA1.
- `CSI 14;2 t`: the OS window's inner (framebuffer) size in physical pixels, answered by the
  GUI as today but from the physical inner size, not egui points or the outer rectangle.
- TIOCGWINSZ pixel size is always columns × cell width by rows × cell height (the same as
  `CSI 14 t`): at first spawn, on splits and new tabs, and after DECCOLM (the handler
  computes it from its cell size; zero only when the cell size is genuinely unknown).
- `CSI 15 t` is out of scope (record only if it is wrong, as a cleanup entry).

**Done (with 135.C4, 135.C6).** Parse table corrected (`14`/`14;0`/`14;1` text area,
`14;2` window); the text area is answered on the PTY thread (`grid_pixel_size`), `14;2` and
`15` by the GUI in physical pixels (`window_inner_physical_size`, `screen_physical_size`);
`send_pty_resize`, the spawn paths and `compute_initial_size` send columns × cell by rows ×
cell; an over-`u16` pixel size is sent as 0. No change to `terminal_handler/mod.rs`; one
test and one classification entry in `freminal/src/gui/pty.rs`. Placeholder cell size:
135.C15; in-band resize overflow: 135.C16.

#### 135.10 — `t=t` deletion on read failure; Windows file identity

Scope: `GK` (`load_kitty_file`, `read_kitty_file`, the Windows open), `Cargo.toml` /
`freminal-terminal-emulator/Cargo.toml` only if 135.1 item 8 requires a dependency, and tests.

What: unix deletes a marked `t=t` file when the read fails after the open, matching Windows.
The Windows delete-on-close open verifies the opened file's identity as 135.1 item 8 fixes.

Parameters (from 135.1 items 7 and 8): unix deletes a marked file (fate `Delete`) on every
failure after a successful open (too large, read error, `ChangedDuringOpen`), through the
existing identity-checked `delete_kitty_temp_file`; nothing is deleted when the policy
refuses before the open or the open fails. Windows: no new crate; add the `fileapi` and
`minwinbase` features to the existing `winapi` dependency in
`freminal-terminal-emulator/Cargo.toml`. Open with `GENERIC_READ | DELETE` and
`FILE_FLAG_OPEN_REPARSE_POINT`, **without** `FILE_FLAG_DELETE_ON_CLOSE`; require a regular,
non-reparse-point file; compare `GetFinalPathNameByHandleW` on the handle with the
canonicalised path; after the read has run (any outcome), and only if the paths matched,
set `FILE_DISPOSITION_INFO { DeleteFile: TRUE }` with `SetFileInformationByHandle` before
the handle closes. A mismatch reads nothing and deletes nothing (collapsed `EBADF`). The
`ACCESS_DENIED` / `SHARING_VIOLATION` fallback to a plain read with `Keep` stays.

Verification adds: `cargo xtask check-windows`.

**Done.** Unix `read_opened_kitty_file` deletes a `Delete`-fate file on any failure after
the open through the identity-checked `delete_kitty_temp_entry` (a swapped entry is not
deleted); the read cap is a parameter so too-large is tested. Windows opens without
`FILE_FLAG_DELETE_ON_CLOSE`, compares `GetFinalPathNameByHandleW` (exact, case-sensitive)
with the canonical path, and marks the handle for deletion with `FILE_DISPOSITION_INFO` after
the read. `winapi` gains `fileapi` and `minwinbase`. The Windows path is compiled and linted
locally (`check-windows`); it first runs in the Windows CI job.

#### 135.11 — Conformance suite

Scope: new `freminal-terminal-emulator/tests/kitty_graphics_conformance.rs`.

What: an integration suite written from the spec (clean room: kitty's
`kitty_tests/graphics.py` may be read for expected behaviour, never copied) covering the
response matrix, ids, transmission, limits, animation and `d=f`. Part B adds its delete cases
later.

Rulings (orchestrator, 2026-11-22): a short-inflated raw payload answers `ENODATA` (135.C29,
fixed if needed before this suite is committed, and pinned by it); the self-parent mismatch is
135.C30 (Task 136; not pinned here). Not testable through the byte path, and named with their
unit-test coverage in the suite's header: base-quota eviction order for transient images (the
320 MiB quota; `image_store.rs` tests), the chunked-total `EFBIG` over 400 MiB (the oversize-APC
`EFBIG` is tested instead), and GUI-side playback (gapless skip, no catch-up, seek
continuation; `view_state.rs` tests).

**Done.** `tests/kitty_graphics_conformance.rs`, 209 cases in 11 areas (response matrix 43, ids
12, transmission 24, host media 21, shared memory 9 (unix), limits 7, feature query 21, usage
hint 10, animation 40, `d=f` 12, framing and ordering 10); all pass against the code, so 135.C29
needs no code change (a short inflate already answers `ENODATA`). Unix-only cases (symlinks,
`/proc`, `/dev`, shm) are gated; `check-windows` is clean.

#### 135.12 — Documentation

Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md`, `Documents/ESCAPE_SEQUENCE_COVERAGE.md`,
`Documents/ESCAPE_SEQUENCE_GAPS.md`.

What: refresh the graphics section to the 135.1 baseline; the `CSI 14 t` rows.

Verification: `cargo xtask lint-markdown`.

**Done.** The graphics section of `KITTY_PROTOCOL_REFERENCE.md` rewritten against kitty 0.51.0
(as-built behaviour, "Documented differences from kitty (graphics)", "Known gaps (placement
model)"); the APC `_G`, CSI `t` and XTSMGRAPHICS rows and the gaps table updated. No plan/code
contradiction found; one wrong source comment: 135.C33.

#### Execution order of the 0.50.0 subtasks

**Reorder (orchestrator, 2026-11-21):** the 135.7 benchmark baseline needs a quiet machine
while Task 134 is compiling, so 135.8, 135.9, 135.10 and 135.C13 run before 135.7; the 135.7
baseline is the state just before 135.7's own changes.

135.13 and 135.14 were added after activation (orchestrator decision 2026-11-21, under
135.1). They run after 135.10 and **before** 135.11 and 135.12, so the conformance suite and
the documentation cover them: 135.2–135.10, 135.13, 135.14, 135.15, 135.11, 135.12. 135.11's suite
and 135.12's docs include indexed formats and feature queries.

#### 135.13 — Indexed pixel formats `f=8` / `f=16`

Scope: `kitty_graphics.rs` (the format enum), `GK`, `IS` (pixel storage and quota), the
snapshot image hand-off (`freminal-terminal-emulator/src/interface.rs`
`collect_visible_images`, `snapshot.rs`), the GUI image texture upload
(`freminal/src/gui/renderer/gpu.rs` `sync_image_textures` and its caller), and tests.

**Scope and design (orchestrator rulings 2026-11-21, after the scope audit).** Committed as two
commits: storage and protocol, then GUI.

- **File list W.** Core: `IS`, `kitty_graphics.rs`, `GK`, the re-export in
  `freminal-terminal-emulator/src/lib.rs`. Struct literals (a typed pixel-format field on
  `InlineImage`, which has no `Default`): `graphics_sixel.rs`, `graphics_iterm2.rs`, the test
  literal in `terminal_handler/mod.rs` (only that), the `freminal-buffer` test and source files
  holding literals, `freminal/benches/render_loop_bench.rs`,
  `freminal-buffer/benches/buffer_row_bench.rs`, and the test literals in `view_state.rs`,
  `renderer/vertex.rs` and `renderer/gpu.rs`. GUI: `renderer/gpu.rs`, `renderer/headless.rs`,
  `terminal/widget.rs` (render-state colours, cache baseline, `decide_full_rebuild`, the two
  draw call sites), `terminal/frame_dirty.rs` (one new signal), and a new
  `freminal/src/gui/renderer/image_palette.rs` (index to RGBA).
- **D1:** the colours reach the renderer as a bundle struct next to `PaneBackground`
  (`ImagePaletteColors`); headless and pixel-harness callers pass a trivial value. The texture
  cache keeps a colour fingerprint and re-uploads indexed images when it changes.
- **D2:** a new `frame_dirty` signal fires only when a visible indexed image exists and the
  cursor or cursor-text colour changed since the last full rebuild; it forces a whole-pane
  rebuild, vetoing the cursor-only and bounded paths. `freminal-damage-model` classification:
  BOUNDABLE-WITH-WORK (could be bounded to the image quads); whole-pane chosen on cost (OSC 12
  is rare, and the signal is gated on indexed images being present). A test pins that panes
  without indexed images keep the cursor-only path.
- Index 248 needs no shader change (images draw last and are not scaled by window opacity).
- **Interim guard (orchestrator ruling 2026-11-21, option (a)):** the storage-and-protocol commit
  also adds a minimal guard in `renderer/gpu.rs` that skips uploading any image whose pixel
  format is not RGBA (with a test), because the uploader hands `img.pixels` to `tex_image_2d`
  as `w × h × 4` bytes with no length check (an out-of-bounds read for 1- or 2-byte pixels).
  The GUI commit replaces the guard with the resolver.

What (spec, "Indexed color data"): `f=8` is one byte per pixel, a palette index, fully
opaque; `f=16` is two bytes per pixel, index then straight alpha. `s` and `v` are required
and data must be exactly `s × v × 1` or `× 2` bytes (`ENODATA` short, `EFBIG` long, as for
raw formats). Every medium, `o=z`, `S`/`O`, the dimension limit and `a=q` work as for raw
formats (an `a=q` with valid `f=8` data answers `OK`). The image is drawn with the pane's
**current** colours and redrawn when they change (theme switch, OSC 4/10/11/12/17/19):

| Index | Colour                                                     |
| ----- | ---------------------------------------------------------- |
| 0–247 | `ResolvedColors.palette[index]` (OSC 4 overrides apply)    |
| 248   | default background (always opaque, ignores window opacity) |
| 249   | default foreground                                         |
| 250   | selection background                                       |
| 251   | selection foreground                                       |
| 252   | cursor colour (OSC 12 override, else the theme's cursor)   |
| 253   | the theme's cursor text colour                             |
| 254   | ANSI blue, `palette[4]` (see below)                        |
| 255   | default foreground (reserved)                              |

Freminal has no "none" setting for the selection or cursor colours, so the spec's
taken-from-the-cell fallback never applies. Design: the store keeps the indices (quota
counts 1 or 2 bytes per pixel); the snapshot carries them unchanged; the GUI resolves them to
RGBA at texture upload from the pane's colours and re-uploads when the resolved colour set
changes. Animation and composition are refused (kitty's codes): `a=f` onto an indexed image
or with `f=8`/`f=16` data is `EINVAL`; `a=c` on an indexed image is `EINVAL` after the
`ENOENT` check. Re-transmitting an indexed id with a non-indexed format (and the reverse)
replaces it normally. Tests: byte-exact length checks, each medium, recolour on a palette and
a default-colour change, refusal codes, quota accounting.

Index 254 (maintainer decision 2026-11-21): ANSI blue, `palette[4]` of the pane's active
palette, so it follows theme and OSC 4 changes like any palette entry. The spec names "the
color used to highlight URLs on mouse hover"; freminal has no such colour (a hovered URL
gets a tooltip and pointer only), and blue is the colour its chrome already uses for
hyperlinks (differs from kitty, which uses its `url_color` config).

**Done** (two commits). Storage and protocol: `ImagePixelFormat` on `InlineImage`,
`KittyFormat::{Indexed8, IndexedAlpha16}`, the raw-format decode path for both, `EINVAL`
refusals for `a=f`/`a=c` (`IndexedAnimationUnsupported`, `IndexedCompositionUnsupported`), the
interim upload guard. GUI: `image_palette.rs` (`ImagePaletteColors`, `ImagePalette` with an
exact-equality generation, `resolve_indexed`), indexed textures re-uploaded when the
generation changes, `indexed_image_colors_changed` in `frame_dirty.rs` (D2). A file holding
more than `s × v × bpp` is read up to that length (as for RGB/RGBA); a longer direct payload is
`EFBIG`. `draw_with_verts` grew to 17 parameters: 135.C25.
Benchmark confirmation pending (orchestrator, 2026-11-21): the RGBA image path is claimed
unchanged; `render_loop_bench` instanced, shaping and render groups are to be captured before
(parent of `e9adbdf0`) and after on the next quiet slot.
Captured 2026-11-22 (quiet machine; base worktree at `84fd1138`, HEAD `f5121cdc`): every
group within ±5% after re-runs except `instanced_bg_decorated` (80x24 18.07 → 22.78 µs, 200x50
99.95 → 120.24 µs) and `instanced_bg_decorated_dhl` (24.84 → 29.43 µs, 136.16 → 157.00 µs),
+15–26%, confirmed on re-run. **Over the 5% gate: stopped and reported.** No production line
of `vertex.rs` or `decorations.rs` changed in that range. Bisected to `dd5a9dd4`: 135.C26,
whose fix passes (see that entry).

#### 135.14 — `e=` feature query

Scope: `kitty_graphics.rs` (the `e` key), `GK` (the query branch), and tests.

What (spec, "Querying support for protocol features"): `a=q` with `e=<action letter>` is a
feature query. It requires `i` (with `I` only, or neither, it is silent; `i` and `I` both is
the 135.3 `EINVAL`), honours `q`, ignores the payload and `m`, performs no action, and leaves
the store and any in-progress chunked transfer untouched. The reply is `i=N,e=X,<keys>;OK`:
`e` itself plus every other key of the query whose value is not the default and that
freminal supports for action X with that value, the other keys interpreted as for action X.
`a`, `i`, `I`, `m`, `q` and default-valued keys are never echoed. Decisions:

- Default-valued keys are omitted even when sent explicitly (`t=d`, `f=32`, `x=0`): the spec
  says so; kitty echoes an explicit `t=d`/`f=32` (differs from kitty).
- `e` with an ASCII letter that is not an action freminal supports: `i=N;OK` without `e`
  (kitty; consistent with the spec's "missing `e` means unsupported"). A non-letter value is
  a parse error and the command is dropped silently (kitty's parser).
- `e` on any action other than `q` is ignored and the command runs normally (kitty; the spec
  only says `e` is allowed in queries).
- The supported-key table is truthful to the code at the time 135.14 starts: before the
  implementer is launched, the task lead audits each action's keys and values against the
  implementation (after 135.2–135.13) and writes the table into this subtask. A key whose
  behaviour Task 136 has not yet delivered (for example placement `z` layering, if still
  approximate) is not reported.

**Supported-key table (task-lead audit 2026-11-21, code at `95b8dec3`; evidence in the audit
report).** Keys never echoed: `a`, `i`, `I`, `m`, `q`, and default-valued keys.

| `e=`     | Reported keys and values                                                                                                                             |
| -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `t`, `q` | `f` (8, 16, 24, 32, 100), `t` (`f`, `t`, `s` only while the policy allows host media), `o=z`, `s`, `v`, `S`, `O`, `N=1` (after 135.15)               |
| `T`      | the `t` set, plus `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`, `p`, and `c`, `r`, `U=1`, `P`, `Q`, `H`, `V`; never `z`                                       |
| `p`      | `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`, `p`, and `c`, `r`, `U=1`, `P`, `Q`, `H`, `V`; never `z`, never `N`                                              |
| `f`      | `f` (24, 32, 100; not 8 or 16), `t` (policy as above), `o=z`, `s`, `v`, `S`, `O`, `x`, `y`, `c`, `r`, `z` (signed), `X=1`, `Y`, `N=1` (after 135.15) |
| `a`      | `s` (1-3), `r`, `z` (signed), `c`, `v`                                                                                                               |
| `c`      | `r`, `c`, `x`, `y`, `w`, `h`, `X`, `Y`, `C=1`                                                                                                        |
| `d`      | `d` (all eleven targets, both cases), `x`, `y`, `z`                                                                                                  |

Placement `z` is withheld: layering against text is not implemented until Task 136 (images
always draw over text). (**Superseded by 136.17:** `z` is reported for `e=p` and `e=T`.) The `d=` docstring in `GK` that calls some targets unsupported is
stale (every target is implemented) and is corrected in 135.14.

Ruling (orchestrator, 2026-11-21, option (a)): `c`/`r`, `U=1` and `P`/`Q`/`H`/`V` are
reported on `T`/`p`: they are understood and functional, and their conformance gaps are owned
by Task 136, which must re-audit this table when it closes them. `z` stays withheld (ignored,
not partial). The gaps: Each works, but with gaps Task 136 owns: `c` or `r` alone does not derive
the other axis from the aspect ratio (`c` and `r` together stretch, as ruled); `U=1` stretches
instead of aspect-fitting and inherits placeholder diacritics from the last placeholder rather
than the cell to the left; relative children do not follow a moved parent and lowercase
deletes do not cascade.

Host media under the `[security]` policy (maintainer decision 2026-11-21): while the policy
refuses kitty file transmission, `t=f` and `t=t` are omitted from an `e=t`/`e=T`/`e=q`/`e=f`
reply; when it allows it, they are reported. `t=s` is gated by the same policy in freminal
(`medium_reads_host`), so it follows the same rule. Reason: the truthful-capability rule
(`freminal-kitty-protocol-work`): a value the running config always refuses is not
supported (differs from the spec's "understood" reading and from kitty, which reports them
unconditionally). Tests cover both policy states.

**Done.** `FeatureQueryTarget` on `KittyControlData.feature_query`; the reply body is built by
`format_feature_query_reply_body` (the table above) and sent through
`send_kitty_reply_formatted`, the single owner of `q`. Order: `i`, `e`, then the keys in ASCII
order, uppercase first (matches the spec example). `N`, `C`, `U` (and `X` on `e=f`) are reported
only when sent as exactly 1 (`SentFlagValues` keeps the raw values). The query runs before any
chunk handling and leaves a transfer untouched; a continuation chunk carrying `e=` or raw
flag values still continues the transfer. Stale `d=` docstring fixed.

#### 135.15 — Usage hint `N` (transient)

Added by orchestrator ruling 2026-11-21 (option (c), maintainer-approved). Runs before 135.14 (reorder approved
by the orchestrator 2026-11-21, so 135.14's table can report `N=1`), and before 135.11 and 135.12.

Scope: `kitty_graphics.rs` (the `N` key), `IS` (the hint on images and frames, eviction
order), `GK` (transmit, `a=f`, `a=c`, the `e=` table), and tests.

What (spec, "Usage hints"): `N` is a bitmask given when image or frame data is transmitted;
the only defined bit is transient (`N == 1`). Freminal:

- parses `N` into a typed value on the control data (a named domain enum or bitflag newtype,
  never a `bool`); a non-numeric `N` is a parse error like any other bad numeric value;
- stores the hint on the image (root frame) and on each frame; `N` has no effect on
  placement commands;
- base-quota eviction order becomes: transient images without placements first, then other
  images without placements, then the oldest (the spec's existing order otherwise
  unchanged; the just-inserted image stays protected);
- a frame composited by `a=f` with a base frame, or by `a=c`, is transient if any frame
  involved is transient;
- the `e=` reply (135.14) reports `N=1` for `t`, `T`, `q` and `f`, never for `p` (other `N`
  values are not reported);
- the hint never bypasses 135.C8's frame-pool rule: a transient frame (composited or new)
  that does not fit is refused with `ENOSPC` like any other.

Storage (orchestrator ruling 2026-11-21, option (a)): a typed hint field on `InlineImage` and
on `ImageFrame`; the scope extends to their struct-literal sites, field addition only.

**Done** (`e=` reporting left to 135.14). `ImageUsageHint { Persistent, Transient }` (bit 0 of
`N`; other bits ignored); `EvictionTier` orders unplaced transient, unplaced persistent, then
placed, oldest first in each; `a=f` merges `N` with the base or edited frame's hint, `a=c`
merges source and destination; `a=p` ignores `N`; deleting the root carries the promoted
frame's hint. (A report that `cargo clippy --workspace --all-targets --all-features` fails was
checked and does not reproduce; 135.C3 stays closed.)

Tests: `N=1` on a transmit still stores the image; under base-quota pressure a transient
unplaced image is evicted before an older non-transient unplaced one, and a placed transient
image is not preferred; a composited frame inherits the hint (both `a=f`-with-base and
`a=c`); the `e=` reply includes `N=1` for `e=t`/`e=T`/`e=q`/`e=f` and not for `e=p`; a
transient frame over the frame pool is `ENOSPC`; `N=x` drops the command like other bad
numerics.

### Cleanup entries (Task 135)

#### 135.C1 — Same image id in a pane's primary and alternate stores

- **Surfaced:** 135.1 audit and the 135.4 design (task-135/graphics-conformance).
- **Impact:** a kitty client may use the same `i=` on both screens of one pane. The GUI
  texture cache (`freminal/src/gui/renderer/gpu.rs`) tells the two apart only by the pixel
  `Arc` address and dimensions (an ABA case if an allocation is reused), and the per-pane
  animation clocks (`freminal/src/gui/view_state.rs`) are keyed by id alone, so a screen
  switch can carry one image's current frame and loop count over to the other. Pre-existing;
  135.4 does not make it worse.
- **Scope of fix:** key the GUI cache and the animation clocks by screen and id, or carry a
  per-image generation in the snapshot that the GUI compares.
- **Verification:** a test that switches screens between two animated images with the same
  id and checks each keeps its own frame; a texture re-upload test across the switch.
- **Scheduling:** Task 136 (not Task 135), which rewrites the placement model and the image
  snapshot and is the next task to touch both GUI files.
- **Closed in 136.9c:** textures, clocks and pixel pointers keyed by screen and id.

#### 135.C2 — `format_kitty_response_body` takes a bare `bool`

- **Surfaced:** 135.2 review (`6c9488a6`).
- **Impact:** `format_kitty_response_body(id, ok: bool, message)` is a bool parameter, which
  `freminal-state-representation` forbids; call sites pass bare `true`/`false`.
- **Scope:** `freminal-common/src/buffer_states/kitty_graphics.rs` and its callers in `GK`.
- **Approach:** take `Result<(), KittyGraphicsError>` (the outcome `send_kitty_reply`
  already has) and derive `OK` or the error text from it.
- **Verification:** reply bytes unchanged; existing format tests pass.
- **Scheduling:** Task 135, executed after 135.14 and before the final review.

- **Done.** `format_kitty_response_body(id, Result<(), KittyGraphicsError>)`; bytes unchanged.

#### 135.C3 — `cargo test -p freminal-terminal-emulator` does not compile alone

- **Surfaced:** 135.2 and 135.3 implementer reports.
- **Impact:** building the crate's tests on their own fails with type-inference errors in test
  code (`assert_eq!(x, [])`, `serde_json`) in `ansi.rs` / `dcs.rs` tests, apparently through
  feature unification; `cargo xtask test` (workspace) passes. A developer iterating on one
  crate gets a red build. Pre-existing.
- **Scope:** the failing test assertions only.
- **Approach:** reproduce, then give the ambiguous assertions explicit types.
- **Verification:** `cargo test -p freminal-terminal-emulator --no-run` and `cargo xtask test`
  both pass.
- **Scheduling:** Task 135, executed after 135.14 and before the final review.

- **Closed, not reproducible** at `605ac1ec`: `cargo test -p freminal-terminal-emulator`
  (with and without `--no-run`, a fresh target dir, `--all-features`, `--release`) and
  `cargo test -p freminal-common -p freminal-terminal-emulator --no-run` all compile and pass;
  `serde_json` is not in that crate's graph. The reports came from intermediate states of
  135.2/135.3/135.7.

#### 135.C4 — `CSI 15 t` reports the window, not the screen

- **Surfaced:** 135.1 audit (`freminal/src/gui/rendering.rs` ~705-727).
- **Impact:** `CSI 15 t` (xterm: size of the screen in pixels) answers the window's outer
  rectangle in egui points.
- **Scope:** `freminal/src/gui/rendering.rs`, the `ReportRootWindowSizeInPixels` arm.
- **Approach:** answer the current monitor's size in physical pixels where winit/egui expose
  it; if it is unavailable, the window's physical inner size (documented fallback).
- **Verification:** a unit test of the size computation; manual check.
- **Scheduling:** Task 135, executed with 135.9 (same file and reply path).

- **Done** with 135.9.

#### 135.C5 — An oversize kitty APC mid-transfer leaves the transfer receiving

- **Surfaced:** 135.1 audit (`ansi_components/apc.rs` ~101-153, `GK` chunk state).
- **Impact:** an APC over `MAX_APC_BYTES` is dropped by the parser before the handler sees it,
  so a chunked transfer stays `Receiving` and the next chunk is appended after a hole: the
  image is assembled from non-adjacent data (or fails its length check with a misleading
  code).
- **Scope:** the APC drop path and `GK`'s transfer state.
- **Approach:** have the parser report a dropped oversize kitty APC to the handler (a typed
  event, no payload), which abandons the transfer with `EFBIG` under the transfer's ids and
  `q`, and swallows its remaining chunks.
- **Verification:** a test that sends chunk 1, an oversize chunk 2 and a final chunk 3, and
  checks one `EFBIG`, no stored image, and that the next command works.
- **Scope extension approved** (orchestrator, 2026-11-21): `freminal-terminal-emulator/src/ansi_components/apc.rs`,
  only for this change. A fuzz reproducer goes in `fuzz/regressions/` if the stuck state is
  reachable from raw bytes (`freminal-trust-boundary`).
- **Wider scope approved** (orchestrator, 2026-11-21): `freminal-common/src/buffer_states/terminal_output.rs`
  (one payload-free variant), `apc.rs` (remember the `G` introducer across overflow),
  `terminal_handler/mod.rs` (one arm in `process_outputs` only), `GK`, and a mechanical arm in
  any exhaustive `TerminalOutput` match that stops compiling. Fuzz reproducer for the
  oversize-mid-transfer case.
- **Scheduling:** Task 135, executed after 135.C10 and before 135.7.
- **Done.** `TerminalOutput::KittyGraphicsDropped` (payload-free) is emitted at the terminator of an
  oversize `_G` APC; `handle_kitty_graphics_dropped` answers one `EFBIG` under the transfer's
  ids and first-chunk `q` and enters `Discarding` (the dropped chunk may have been the last);
  while idle or discarding it does nothing. `mod.rs`: one arm in `process_output_in_batch`.
  Reproducer `kitty-oversize-chunk-mid-transfer` (1 MiB+; replay-only, since fuzzing runs with
  `-max_len=65536`). Two tmux paths can still drop a wrapped chunk silently: 135.C13.

#### 135.C6 — A pixel size over 65535 drops the whole PTY resize

- **Surfaced:** 135.1 audit (`freminal-terminal-emulator/src/io/pty.rs`
  `pty_size_from_terminal_size`).
- **Impact:** if either pixel dimension exceeds `u16::MAX` the conversion fails and the
  rows/columns change is lost too, so the child keeps the old grid.
- **Scope:** `pty_size_from_terminal_size`.
- **Approach:** a pixel dimension that does not fit is sent as 0 (unknown), never failing the
  resize; rows and columns keep their checked conversion.
- **Verification:** unit test with a 70000-pixel width: rows/cols set, pixel width 0.
- **Scheduling:** Task 135, executed with 135.9 (same file).

- **Done** with 135.9.

#### 135.C7 — `f=100` decodes any format the `image` crate sniffs

- **Surfaced:** 135.1 audit (`GK` `image::load_from_memory`).
- **Impact:** the spec defines `f=100` as PNG; freminal also decodes GIF, JPEG and WebP sent
  as `f=100`, widening the decoder attack surface reachable from terminal output.
- **Scope:** `GK`'s PNG decode.
- **Approach:** decode with the format fixed to PNG (`ImageReader::with_format`), in the same
  change that adds 135.6's `Limits`; a non-PNG payload answers `EBADPNG` (direct) or the
  collapsed `EBADF`.
- **Verification:** a JPEG payload sent with `f=100` is refused.
- **Scheduling:** Task 135, executed with 135.6.

- **Done** with 135.6 (`26ff9eef`): `f=100` decodes as PNG only (`ImageReader::with_format`).

#### 135.C8 — Animation-frame pool: refuse with `ENOSPC` instead of evicting

- **Surfaced:** 135.1 audit (item 4). Ruled a defect by the orchestrator, 2026-11-21: the spec
  describes only kitty's `ENOSPC` for frame storage, so kitty's behaviour is the tie-breaker.
- **Impact:** when frames 2..N would exceed the frame pool (five times the base quota),
  freminal evicts other images and answers `OK`; kitty refuses the new frame with `ENOSPC`.
- **Scope:** `IS` (the animation pool accounting) and `GK` (`a=f`, `a=c`).
- **Approach:** an `a=f` that would add a frame, or an `a=c` that would grow the stored frame
  data, beyond the frame pool answers `ENOSPC` (a new `KittyGraphicsError` variant) and stores
  nothing; other images are not evicted for frame data. Base-image quota eviction stays as
  is: it matches the spec's "Image persistence and storage quotas" ("delete older images to
  make space for the new one") and its delete-command note that images without placements
  are deleted preferentially (freminal evicts unplaced images first, then the oldest).
- **Verification:** tests at the pool boundary: a frame that exactly fills the pool is stored;
  one byte over is `ENOSPC` with no image evicted; the same for a growing `a=c`.
- **Scheduling:** Task 135, executed with 135.7 (animation).

- **Done** with 135.7 (`0ed1625f`): a growing frame change past the pool answers `ENOSPC`;
  frame data never evicts other images.

#### 135.C9 — Deleting an image wipes its Unicode-placeholder cells

- **Surfaced:** 135.4 implementer report (re-transmit reuses the `d=I` clear).
- **Impact:** freminal stamps a U+10EEEE placeholder as an image cell, so `d=i`/`d=I` and a
  re-transmit erase the placeholder cells. In kitty they stay text and show the image again
  once a new virtual placement for that id exists. Pre-existing for `d=i`; 135.4 extends it
  to re-transmit.
- **Scope:** the placeholder representation in the handler and buffer.
- **Approach:** keep placeholder cells as text that resolves against the virtual placement
  at render time (part of 136's placement model).
- **Verification:** place via placeholders, re-transmit the id, add a new `a=p,U=1`, and the
  old placeholder cells show the new image.
- **Scheduling:** Task 136 (not Task 135); it replaces placeholder stamping.

- **Closed in 136.12b:** placeholders are text; deleting or re-transmitting the image leaves them,
  and a new virtual placement shows them again (tested).

#### 135.C10 — An abandoned transfer's spec-shaped tail chunks are not swallowed

- **Surfaced:** 135.5 review.
- **Impact:** `KittyTransfer::Discarding` swallows only actionless continuations. After an
  abandoned transfer (chunk overflow, both-ids `EINVAL`), tail chunks that repeat the action
  (`a=f,m=1` ... `a=f,m=0`, the spec's shape for frames) are taken as new commands, and the
  last can store a partial frame or image.
- **Scope:** `freminal-terminal-emulator/src/terminal_handler/mod.rs` (the `KittyTransfer`
  enum: `Discarding` carries the abandoned `KittyAction`) and `GK` (the four abandon sites and
  the dispatch). `mod.rs` is outside 135.5's scope; **approved by the orchestrator (2026-11-21)**, limited to
  the `KittyTransfer` enum definition and any direct construction/match sites in `mod.rs`;
  nothing else in `mod.rs` (Task 134 edits its text path concurrently).
- **Approach:** `Discarding(KittyAction)`; swallow a chunk `continues_kitty_transfer` would
  accept for that action, through its `m=0` chunk; a different explicit action is processed
  normally.
- **Verification:** after an over-cap `a=f` transfer (one `EFBIG`), tail chunks `a=f,m=1` and
  `a=f,m=0` give no reply and no frame, and the next command works; the same for `a=t`.
- **Scheduling:** Task 135, executed together with 135.C5 (same abandonment path), after 135.6.
- **Done.** `KittyTransfer::Discarding(KittyAction)`; `continues_discarded_transfer` swallows a
  chunk that is bare apart from a repeated `a=` of the abandoned action. `mod.rs`: the import
  and the enum only.

#### 135.C11 — Host-medium limits are not reachable from the fuzz targets

- **Surfaced:** 135.6 (two of its five reproducers, `kitty-shm-name-over-max` and
  `kitty-file-window-past-end`, replay only the refusal path, because `terminal_state` runs
  with the default capabilities, which refuse `t=f`/`t=t`/`t=s`).
- **Impact:** the shm-name and file-window limits are covered by unit tests only, not by
  fuzzing.
- **Scope:** the `terminal_state` fuzz target (or a new target) and its corpus.
- **Approach:** a fuzz target that allows host media against a sandboxed fixture (a private
  temporary directory and shm namespace created by the harness), never the real filesystem.
- **Verification:** the two reproducers reach `read_file_window` / `shm_name_is_safe` under
  coverage; `fuzz-replay` green.
- **Scope** (orchestrator, 2026-11-21): `fuzz/fuzz_targets/`, `fuzz/Cargo.toml`, the fuzz
  target registry in xtask if one exists, `fuzz/README.md`. A sandboxing design choice (for
  example how to isolate shm names in CI) is a stop-and-propose.
- **Scheduling:** Task 135 (orchestrator ruling 2026-11-21), executed before the final review.

- **Design (orchestrator ruling 2026-11-22).** The required CI `fuzz-replay` runs with
  `--sandbox none`, and a raw stream under `Allowed` chooses its own paths, so the sandbox
  cannot be relied on. A new target `terminal_state_host_media` never feeds raw stream bytes:
  it enables host media through `set_host_capabilities`, builds the kitty commands itself from
  the decoded input (medium, fixture slot, `S`/`O`/`s`/`v`/`f`), and names only files and shm
  objects inside a private per-iteration fixture (RAII guard; names limited to `[a-z0-9-]`),
  so it is safe under `--sandbox none` by construction. Unit tests in the fuzz crate gate CI.
  The two reproducers are re-expressed for it; the raw originals stay. Scope extension:
  `terminal_state_host_media 10` in `fuzz/nightly-plan.txt`. No dictionary. Verification adds a
  300 s run of the new target.
- **Done.** `fuzz/src/host_media.rs` (decoder, `Fixture` RAII guard, 11 unit tests) and the
  `terminal_state_host_media` target; reproducers re-expressed; 300 s run: 740,082 execs, no
  crash, `cov: 7928`; PC-level coverage confirms `read_file_window` and `shm_name_is_safe` are
  reached; no fixture files left behind. Raw-byte path traversal is deliberately not fuzzed by
  this target (documented in `fuzz/README.md`).

#### 135.C12 — `fuzz/Cargo.lock` still names version 0.13.0

- **Surfaced:** 135.6 verification: `cargo xtask fuzz-replay` rewrites `fuzz/Cargo.lock`
  (the `freminal-*` package versions) from `0.13.0` to `0.13.1-beta.1`.
- **Impact:** every fuzz run leaves a modified tracked file; the version bump on the
  integration branch did not refresh the fuzz lock file. Not caused by Task 135.
- **Scope:** `fuzz/Cargo.lock`.
- **Approach:** commit the regenerated lock file with the version bump.
- **Verification:** `fuzz-replay` leaves the tree clean.
- **Scheduling:** the integration branch `v0.13.1-conformance`, by the orchestrator (it
  belongs with the version bump, not with a task branch); Task 135 restores the file after
  each fuzz run meanwhile.
- **Resolved** on the integration branch in `047ef8c3` (lock refreshed; `cargo xtask
bump-version` now refreshes it). Task 135 keeps restoring the file after fuzz runs until the
  integration branch is merged into it.

#### 135.C13 — A wrapped kitty chunk dropped on the tmux path leaves the transfer receiving

- **Surfaced:** 135.C5 implementer report.
- **Impact:** the 135.C5 fix covers an oversize kitty APC wherever the APC parser sees it,
  including inside tmux passthrough (the unwrapped payload is re-parsed). Two other drops are
  still silent: a `DCS tmux;` wrapper over `MAX_DCS_BYTES` (64 MiB) is dropped by the DCS
  parser, and a payload nested deeper than `MAX_TMUX_PASSTHROUGH_DEPTH` is dropped in
  `process_tmux_passthrough_queue`. A chunked transfer then appends the next chunk after a
  hole, as in 135.C5.
- **Scope** (approved by the orchestrator, 2026-11-21): the DCS parser's overflow path and
  `state/internal.rs` (the dropped-wrapper path only).
- **Approach:** when a dropped DCS is a tmux wrapper whose inner sequence starts with a kitty
  APC (`ESC ESC _ G` after `tmux;`), or a too-deep passthrough payload is a kitty APC, emit
  the same `TerminalOutput::KittyGraphicsDropped` event in stream order.
- **Verification:** the 135.C5 handler tests repeated through a tmux wrapper over the DCS cap
  and through over-deep nesting: one `EFBIG`, no image, the next command works; a fuzz
  reproducer for each.
- **Scheduling:** Task 135, after 135.7 and before 135.11, subject to the scope approval.

- **Done.** `DcsKind` recorded at DCS overflow (bounded 4096-byte prefix, nested wrappers
  followed); the depth drop in `process_tmux_passthrough_queue` emits `KittyGraphicsDropped`
  for a kitty payload. Reproducer `kitty-chunk-dropped-for-tmux-nesting-depth`. The >64 MiB
  case is covered at parser level only (the cap is a plain `const`). Follow-ups: 135.C18
  (duplicate `undouble_esc`).

#### 135.C14 — The GUI animation clock does not follow a deleted frame

- **Surfaced:** 135.8 implementer report (`freminal/src/gui/view_state.rs`,
  `tick_image_animations`).
- **Impact:** the displayed frame lives in the GUI's per-image clock. After `d=f` removes an
  earlier frame, the clock keeps its frame number, so it shows the wrong logical frame (the
  old frame N+1); after a shrink it can also sit past the new last frame (a stopped image
  then selects a frame that no longer exists). Only a forced frame (`a=a,c=`) is corrected,
  because the tick re-snaps to it.
- **Scope:** `IS` (`AnimationControl`) and `view_state.rs` (animation tick only), both already
  in 135.7's scope.
- **Approach:** with 135.7's one-shot seek generation, also publish a one-shot "frame deleted"
  event (generation plus the deleted frame number) that the tick applies with the same rule
  as the PTY side (shift down if after, keep if equal, clamp to the last); and clamp the clock
  to the frame count on every tick.
- **Verification:** tick tests: a clock on frame 4, frame 2 deleted, shows the old frame 4
  (now 3); a clock on the last frame, that frame deleted, clamps; a stopped image never
  selects a missing frame.
- **Scheduling:** Task 135, executed with 135.7.

- **Done** with 135.7 (`0ed1625f`): one-shot deletion events and a per-tick clamp; the
  pending-deletion history followed in 135.C17.

#### 135.C15 — The handler's cell size is a placeholder until the GUI's first resize

- **Surfaced:** 135.9 implementer report.
- **Impact:** `cell_pixel_width` / `cell_pixel_height` start at 8 × 16 and are replaced by
  the GUI's first resize. A `CSI 14 t`, `CSI 16 t` or DECCOLM handled before that frame
  reports pixel sizes computed from the placeholder instead of 0 (unknown).
- **Scope** (approved by the orchestrator, 2026-11-21): one typed field on the handler struct
  in `terminal_handler/mod.rs` (an enum, cell size known or unknown; no `bool`) and its uses
  (`window_ops.rs`, `scroll_ops.rs`, the resize handler); nothing else in `mod.rs`.
- **Approach:** the cell size is unknown until the first resize carries one; while unknown,
  pixel sizes in replies and in the PTY size are 0.
- **Verification:** a handler that has not been resized answers `CSI 14 t` with `4;0;0` and
  sends a 0 pixel size on DECCOLM; after a resize both carry real values.
- **Scheduling:** Task 135, executed after 135.10.

- **Done.** `CellSizeKnowledge { Unknown, Reported }` (set when one resize carries both
  dimensions non-zero; survives RIS/DECSTR like the metrics); `grid_pixel_size` is `(0, 0)`
  while unknown, so `CSI 14 t`, DECCOLM and the in-band report send 0; image layout keeps the
  8 × 16 fallback. `mod.rs`: the field and its initialiser only. `CSI 16 t` and the
  XTSMGRAPHICS sixel geometry still use the placeholder: 135.C21.

#### 135.C16 — `send_in_band_resize` multiplies without saturating

- **Surfaced:** 135.9 implementer report (`terminal_handler/scroll_ops.rs`).
- **Impact:** the in-band resize report (`CSI 48 ; …`) computes pixel sizes with unchecked
  `u32` multiplication; a large grid times a large cell size could overflow (a panic in debug
  builds, a wrapped value in release).
- **Scope:** `send_in_band_resize` in `scroll_ops.rs`.
- **Approach:** reuse the saturating `grid_pixel_size` helper 135.9 added.
- **Verification:** a unit test with values whose product exceeds `u32::MAX` reports a
  saturated value and does not panic.
- **Scheduling:** Task 135, executed with 135.C15.

- **Done** with 135.C15 (`send_in_band_resize` uses `grid_pixel_size`, saturating to
  `u32::MAX`).

#### 135.C17 — Two frame deletions between GUI ticks lose the first renumbering

- **Surfaced:** 135.7 implementer report.
- **Impact:** `AnimationControl.deletion` holds only the latest `d=f`. If two arrive before
  the GUI ticks, the clock applies only the second renumbering; the per-tick clamp keeps it in
  range, but it can show the wrong logical frame until the next seek or loop.
- **Scope:** `IS` (`AnimationControl`) and `view_state.rs` (the tick).
- **Approach:** carry a small bounded list of pending deletions (generation and frame each,
  capped with a named constant; on overflow fall back to a reset to frame 1), applied in
  order by the tick.
- **Verification:** two deletions before one tick leave the clock on the same logical frame
  as two ticks would; the overflow case resets to frame 1.
- **Scheduling:** Task 135, executed after 135.C16.

- **Done.** `AnimationControl` stays `Copy`: `deletion` plus `earlier_deletions` (the last
  `MAX_PENDING_FRAME_DELETIONS` = 8), `record_deletion` / `pending_deletions(seen)`; the clock
  replays them in order with a seek at its position, and resets to frame 1 when more than 8
  behind (a seek issued after the newest deletion is still applied then; an older one is
  dropped as unplaceable).

#### 135.C18 — `undouble_esc` exists twice

- **Surfaced:** 135.C13 implementer report.
- **Impact:** a private copy of the tmux ESC-undoubling helper was added in
  `ansi_components/dcs.rs` because the handler's (`terminal_handler/dcs.rs`, `pub(super)`) was
  out of scope; two copies of one rule can drift.
- **Scope:** both files; the shared helper moves to `ansi_components/dcs.rs` (`pub(crate)`)
  and the handler uses it.
- **Approach:** delete the handler copy and import the parser one; no behaviour change.
- **Verification:** tmux passthrough tests and `fuzz-replay` unchanged.
- **Scheduling:** Task 135, executed with 135.C19 and 135.C20, after 135.15 and before 135.C2.

- **Done.** One `pub(crate) undouble_esc` in `ansi_components/dcs.rs`; the handler copy and
  its tests moved there.

#### 135.C19 — The dropped-chunk detectors miss an 8-bit C1 APC

- **Surfaced:** 135.C13 implementer report; made a numbered entry by the orchestrator,
  2026-11-21 (trust-boundary detector gap of the same class as 135.C13).
- **Impact:** the APC overflow kind (`ApcKind`), the DCS overflow kind (`DcsKind`) and
  `passthrough_payload_is_kitty_graphics` recognise a kitty command only as `ESC _ G`. A kitty
  chunk introduced by the 8-bit C1 APC (`0x9F G`, accepted when 8-bit controls are in force)
  inside a tmux payload or an oversize wrapper is dropped silently, leaving the transfer
  receiving.
- **Scope:** `ansi_components/dcs.rs` (`DcsKind`, `passthrough_payload_is_kitty_graphics`),
  `ansi_components/apc.rs` if its kind detection is affected, and tests.
- **Approach:** recognise both introducers wherever the parser itself would accept them as an
  APC in that context (check how the re-parsed tmux payload handles C1: if the payload parser
  does not accept `0x9F` as APC, a `0x9F G` payload is not a kitty command and must not be
  reported; document the result).
- **Verification:** tests for the 7-bit and 8-bit forms in both detectors (oversize wrapper and
  depth drop), each asserting exactly one `EFBIG` where the parser would have run the chunk and
  no event where it would not.
- **Scheduling:** Task 135, executed with 135.C18.

- **Done.** Finding (accepted by the orchestrator): no 8-bit detection is needed at a payload's
  start (the handler requires a payload to start with ESC, and `ESC 0x9F` is not an APC to the
  replay parser); the top-level 8-bit APC and `0x90 tmux;` were already covered. Tests pin
  both. An 8-bit APC later in a payload under S8C1T: 135.C24.

#### 135.C20 — No end-to-end test of the over-cap DCS drop

- **Surfaced:** 135.C13 (the `DCS tmux;` wrapper over `MAX_DCS_BYTES` is tested only at the
  parser level, because the 64 MiB cap is a plain `const`); made a numbered entry by the
  orchestrator, 2026-11-21.
- **Impact:** the handler's reaction to a wrapper dropped for size is untested end to end.
- **Scope:** `ansi_components/dcs.rs` (the cap becomes injectable: a parameter or a test-only
  constructor, production unchanged), the code that constructs the DCS parser if needed, and
  a new end-to-end test (`tests/tmux_passthrough.rs` or `state/internal.rs` tests).
- **Approach:** as 135.10 did for the file-read cap: production passes `MAX_DCS_BYTES`; a test
  builds the parser chain with a small cap and runs chunk 1, an over-cap tmux-wrapped chunk, and
  the final chunk through the handler.
- **Verification:** exactly one `i=7;EFBIG:…` reply, no image, the next command works;
  production cap unchanged (a test asserts the default).
- **Scheduling:** Task 135, executed with 135.C18 and 135.C19.

- **Done.** `DcsParser::with_cap` and a `#[cfg(test)]` cap on `FreminalAnsiParser`
  (`ansi.rs`, approved; production unchanged, a test asserts the 64 MiB default); end-to-end
  test with a 256-byte cap.
- `bench_parse_sixel/400x300` (the DCS parser's per-byte `cap()`): 217.59 µs before
  (`cb22a145^` sources), 215.16 µs and 214.65 µs after (−1.2%, −1.5%); no regression.

#### 135.C21 — `CSI 16 t` and XTSMGRAPHICS geometry answer from the placeholder cell size

- **Surfaced:** 135.C15 implementer report.
- **Impact:** before the GUI's first resize, `CSI 16 t` answers `6;16;8` and the
  XTSMGRAPHICS sixel-geometry read (`reports.rs`) answers a text-area size from the 8 × 16
  placeholder, so a fast client can size images from invented metrics.
- **Scope:** `terminal_handler/window_ops.rs` (`ReportCharacterSizeInPixels`) and
  `terminal_handler/reports.rs` (sixel geometry).
- **Approach** (orchestrator ruling 2026-11-21, option (a)): while the cell size is unknown,
  `CSI 16 t` replies `CSI 6;0;0 t` and the XTSMGRAPHICS sixel-geometry read returns its failure
  status; both use real values after the first resize. (Rejected: silence until known, and the
  placeholder.)
- **Verification:** for both replies, a test on an unresized handler and one after a resize.
- **Scheduling:** Task 135, executed with 135.C17 once decided.

- **Done** (`14d53733`): `CSI 16 t` answers `6;0;0` and the XTSMGRAPHICS geometry read `?2;3S` until
  the cell size is known.

#### 135.C22 — Dropped-chunk detection looks only at the start of a tmux payload

- **Surfaced:** 135.C18–C20 implementer analysis.
- **Impact:** `passthrough_payload_is_kitty_graphics` and `DcsKind` test only the payload's
  first sequence. A kitty chunk that follows another sequence in the same tmux payload
  (`ESC [ m ESC _ G…`) is not reported when that payload is dropped (depth or size), so the
  transfer is left receiving with a hole.
- **Scope:** `ansi_components/dcs.rs` (both detectors) and tests.
- **Approach:** scan a bounded prefix of the payload for an `ESC _ G` (as the un-doubling for
  its depth leaves it) at any sequence start, not only at offset 0; the bound is a named
  constant.
- **Verification:** a dropped payload `ESC [ m` + kitty chunk reports one drop; a payload with
  no kitty APC within the bound reports none.
- **Scheduling:** Task 135, executed with 135.C18–C20.

- **Done.** Both detectors scan the first `KIND_PREFIX_BYTES` (4096) for `ESC _ G` at any
  sequence start, following nested wrappers; bound tests at and past the prefix.

#### 135.C23 — The animation tick regressed 28% on `image_animation_tick`

- **Surfaced:** the 135.7 after-capture (see the numbers under 135.7). Gate: 15%.
- **Impact:** about +13% from 135.7 (per-tick one-shot event checks and the gapful-frame
  scan) and about +9% from 135.C17 (`AnimationControl` grew by the 7-entry deletion history
  and is copied per image per tick).
- **Scope:** `IS` (`AnimationControl` layout) and `freminal/src/gui/view_state.rs` (the tick),
  plus `GK` if the deletion history moves.
- **Approach:** borrow `AnimationControl` instead of copying it; short-circuit the event
  checks when no generation changed (the common case); compute gaps only when a frame is due;
  keep the deletion history out of the per-tick hot data if borrowing alone is not enough. Any
  approach that changes ruled behaviour is proposed first.
- **Verification:** all animation tests unchanged and green; `image_animation_tick` within 15%
  of `before_135_7` (276.71 ns) on a quiet machine.
- **Scheduling:** Task 135, next (before 135.C18–C20); the re-capture waits for a quiet slot.

- **Done** (`40bb6598`). Re-capture (2026-11-21, quiet machine, HEAD `652b764a` code):
  278.72 ns and 278.69 ns, +3.2% / +2.8% against `before_135_7` (276.71 ns); within the gate.
  The gap is not cached in the clock (a stored gap can change with no generation change).

#### 135.C24 — An 8-bit APC later in a dropped tmux payload is not detected under S8C1T

- **Surfaced:** 135.C18–C22 implementer report.
- **Impact:** a dropped payload such as `ESC [ m` + `0x9F G…`, replayed under S8C1T, would
  have run the kitty chunk, but the detectors do not know the 8-bit mode, so the drop is not
  reported and the transfer is left receiving.
- **Scope:** `ansi_components/dcs.rs` (`passthrough_payload_is_kitty_graphics`, `DcsKind`),
  `state/internal.rs` (pass the wire modes into the depth-drop check), and the DCS parser's
  view of the S8C1T state for the oversize case; tests.
- **Approach:** pass the 8-bit-controls state in force into both detectors; recognise `0x9F G`
  at a sequence start after the first only when 8-bit controls are in force and the byte is
  not a UTF-8 continuation, as the replay parser does.
- **Ruling (orchestrator, 2026-11-22):** the detectors carry the DECANM (VT52) state as well
  as S8C1T (VT52 mode disables 8-bit C1 controls), as a small `Copy` pair of the existing
  typed enums. The 8-bit check replays the bounded prefix through a fresh parser seeded with
  the modes in force, so it matches the replay parser exactly; it runs only when a chunk is
  dropped.
- **Verification:** under S8C1T a dropped `ESC [ m` + `0x9F G` payload reports one drop; in
  7-bit mode it reports none; both detectors.
- **Scheduling:** Task 135, executed after 135.15 and before 135.C2.

- **Done.** `ReplayModes { vt52_mode, s8c1t_mode }`; the 8-bit scan replays the prefix through a
  seeded parser (only when it holds a `0x9F`); `DcsParser::with_replay_modes`, set from
  `new_dcs_parser` (`ansi.rs`); the depth drop passes `wire_modes`. Reproducer
  `kitty-8bit-apc-dropped-for-tmux-nesting-depth`. Follow-ups: 135.C27.

#### 135.C25 — `draw_with_verts` has 17 parameters

- **Surfaced:** 135.13 GUI half (the image-palette argument made it 17, under an existing
  `too_many_arguments` allow).
- **Impact:** `freminal-extend-or-extract`: the draw entry point keeps growing in place; every
  new per-frame input adds a parameter to it and its callers (`widget.rs` twice, `headless.rs`).
- **Scope:** `freminal/src/gui/renderer/gpu.rs` (`draw_with_verts` and its tests),
  `renderer/headless.rs`, `terminal/widget.rs` (the two call sites).
- **Approach:** group the per-frame inputs into one borrowed struct (vertex slices, viewport and
  cell size, background, image palette, images), remove the allow; no behaviour change.
- **Verification:** tests unchanged and green; `check-gl-pixel` green; the allow is gone.
- **Scheduling:** Task 135, executed after 135.C11 and before 135.11.
- **Done** (no behaviour change): `FrameDrawInputs<'a>` (`Copy`, 14 fields); the allow is gone.
  **Pending render-path confirmation** (`render_loop_bench` instanced and render groups, parent
  of the C25 commit against HEAD, 5% gate) in the next quiet slot. `draw_with_cursor_only_update`
  (15 parameters, same allow): 135.C28.
- **Render-path confirmation (2026-11-22, quiet, base `1a6d0f06^`, HEAD `2ef811b8`, two interleaved
  passes + a confirming pair):** all `render_terminal_text*` and `instanced_*` groups within ±3%
  except `instanced_bg_partial_dirty` sparse 10% all rows 5.31 → 5.76 µs (+8%) and one row 110 →
  120 ns (+8%), and `instanced_bg` 80x24 ~50 → ~55 ns (+10%, nanosecond-scale). **Over the 5%
  gate: stopped and reported.** `vertex.rs` (the benchmarked builder) is unchanged in the range;
  the same sparse cases moved the other way (5.80 → 5.32 µs) at 135.C26, so this looks like the
  same layout/codegen sensitivity.
- **Render-path confirmation passed** (see 135.C31).

#### 135.C26 — `instanced_bg_decorated` regressed about 20% at the 135.13 GUI commit

- **Surfaced:** the 135.13 render-path confirmation (2026-11-22). Interleaved bisection, two
  passes, same session (µs; 80x24 / 200x50 / dhl 80x24 / dhl 200x50):
  base `84fd1138` 19.41/99.11/25.09/132.71 and 18.38/101.54/24.90/138.27; storage half
  `e9adbdf0` 18.70/100.75/24.94/136.46 and 18.17/98.99/24.65/133.51; GUI half `dd5a9dd4`
  22.51/118.46/29.40/159.40 and 22.33/119.24/29.72/157.41; `23aa164d` and HEAD equal to
  `dd5a9dd4`. The step is at `dd5a9dd4`, the 135.13 GUI commit.
- **Attribution:** that commit changes no line of the bench's code path
  (`decorations::push_run_decorations`, `vertex.rs` production, `colors.rs`). `perf record`
  shows a codegen change in the unchanged function: `internal_color_to_gl` is no longer a
  separate symbol (inlined), and the libm `fmaf` share doubles (4.5% to 9.6%) — the
  `f32::mul_add` calls in `decorations.rs` compile to software `fmaf` calls on this target,
  and the new inlining around them costs more. A layout/codegen artifact of crate-level
  inlining decisions, not new work. (`perf stat` with `--profile-time` was inconclusive:
  instructions include setup and the iteration count differs.)
- **Impact:** about +20% on decorated background-instance builds (underlines, strikethrough,
  curly underlines), a render hot path; RGBA images and plain text are unaffected.
- **Scope:** `freminal/src/gui/renderer/decorations.rs` (and `colors.rs` if inlining
  attributes are needed).
- **Approach** (orchestrator ruling 2026-11-22; `clippy::nursery` is denied, so
  `suboptimal_flops` is a hard lint and no `#[expect]`/`#[allow]` is added for it), in order:
  (1) stabilise inlining: `#[inline]` on `internal_color_to_gl` and the decoration helpers, or
  restructure so the hot loop does not depend on that inlining decision; (2) if the profile
  shows the software `fmaf` call itself dominates, restructure the geometry so it needs fewer
  fused operations (hoist invariant products out of the loop), clippy-clean. A remedy needing a
  lint suppression or changing rendered output is proposed first. Re-measure all `instanced_*`
  groups in a quiet slot (requested from the orchestrator).
- **Verification:** `instanced_bg_decorated` and `_dhl` within 5% of base on a quiet machine;
  decoration tests, `check-gl-pixel` and the pixel-harness output unchanged.
- **Scheduling:** Task 135, next after 135.14, needs a quiet slot to verify.

- **Done** (`ec6c56d4`): the four underline-style helpers are `#[inline(never)]`; curly strips reuse
  each edge; dotted offsets are cached per run; output bit-identical. Re-measured 2026-11-22 against
  `84fd1138`: `instanced_bg_decorated` −7.1% / −9.0%, `_dhl` −6.1% / −6.5%, every other
  `instanced_*` group within ±3%. Passes the gate.

#### 135.C27 — Dropped-chunk detector mode tracking: VT52, nested wrappers, duplicate type

- **Surfaced:** 135.C24 implementer report (three findings, one entry, one fix).
- **Impact:**
  - The 7-bit `ESC _ G` scan ignores VT52 mode, where `ESC _` is not an APC: a dropped payload
    in VT52 mode can abandon a transfer the replay would never have touched (false positive).
  - A nested `DCS tmux;` wrapper inside a payload is classified under the modes at the outer
    payload's start; an S8C1T or DECANM change earlier in the same payload is not carried in.
  - `ReplayModes` (`ansi_components/dcs.rs`) duplicates the private `WireModes`
    (`state/internal.rs`).
- **Scope:** `ansi_components/dcs.rs` (the scans), `state/internal.rs` (`WireModes`), tests.
- **Approach:** make the 7-bit scan honour `Decanm` (no APC in VT52); classify a nested wrapper
  with the modes the seeded replay parser holds at that point (the 8-bit scan already runs
  one; extend it to report the nested wrapper's start state); replace `WireModes` with
  `ReplayModes` (or the reverse) so one type carries the pair.
- **Verification:** a VT52-mode dropped `ESC _ G` payload reports nothing; a payload that sets
  S8C1T and then nests a wrapper around `0x9F G` reports one drop; existing tests green.
- **Scheduling:** Task 135, executed after 135.C25 and before 135.11.
- **Done.** `ModesAlongStream` tracks DECANM/S8C1T through the payload for the 7-bit scan and
  nested wrappers; `WireModes` removed in favour of `ReplayModes`. Mode changes inside an earlier
  wrapper's own payload are not applied to a later sibling, which matches the replay parser
  (it does not read into a wrapper's payload either).

#### 135.C28 — `draw_with_cursor_only_update` has 15 parameters

- **Surfaced:** 135.C25 implementer report.
- **Impact:** the cursor-only draw path keeps a `too_many_arguments` allow, as do the test
  helpers `draw` / `draw_with_colors` in `gpu.rs`'s `upload_byte_attribution_tests`.
- **Scope:** `freminal/src/gui/renderer/gpu.rs` (the function, the test helpers),
  `terminal/widget.rs` (its two call sites), `renderer/headless.rs` if it calls it.
- **Approach:** its own borrowed `CursorOnlyDrawInputs<'a>` (it shares only `deco_verts` and
  `image_draw_order` with `FrameDrawInputs`, and adds three float totals); the test helpers
  take `FrameDrawInputs`; remove the three allows. No behaviour change.
- **Verification:** tests and `check-gl-pixel` green; no `too_many_arguments` allow left in
  `gpu.rs`; included in the C25 render-path confirmation run.
- **Scheduling:** Task 135, executed after 135.C27 and before 135.11.
- **Render-path confirmation passed** (see 135.C31).
- **Done** (no behaviour change): `CursorOnlyDrawInputs`, `BackgroundInstanceUniforms`, test helpers
  on `FrameDrawInputs`, the stale `draw_images` allow removed; no `too_many_arguments` left in
  `gpu.rs`.

#### 135.C29 — A compressed raw payload that inflates short: `ENODATA`

- **Surfaced:** 135.11 audit: the plan said `ENODATA` in the 135.3 matrix and "any other length
  is `EINVAL`" in the 135.6 parameters.
- **Ruling (orchestrator, 2026-11-22):** `ENODATA` (the 135.3 matrix, and kitty's "insufficient
  image data"); an inflate past the `s × v × bpp` limit stays `EINVAL`. The 135.6 parameter text
  is superseded on this point.
- **Scope:** `GK` (the `o=z` raw path) and its tests, only if the code does not already answer
  `ENODATA` for a short result (the 135.13 report says it does; verify).
- **Verification:** a unit test, and the 135.11 suite pins it (direct medium: `ENODATA`; host
  medium: the collapsed `EBADF`).
- **Scheduling:** Task 135, before 135.11 is committed.
- **Closed, no code change:** the code already answers `ENODATA` for a short inflate on a
  direct medium; pinned by `compressed_data_that_inflates_short_is_enodata` in the 135.11 suite.

#### 135.C30 — A self-parent relative placement answers `ECYCLE`, not `EINVAL`

- **Surfaced:** 135.11 audit (the 135.1 matrix lists a placement made its own parent as
  `EINVAL`; the code reports `ECYCLE`, because the case falls out of the ancestor-chain walk).
- **Impact:** a client sees the wrong error code for one relative-placement misuse.
- **Scope:** the relative-placement validation in `GK`, which Task 136 rewrites.
- **Approach:** check `P`/`Q` against the placement's own image and placement id before the
  cycle walk and answer `EINVAL`.
- **Verification:** a test for `a=p,i=1,p=1,P=1,Q=1` answering `EINVAL`.
- **Scheduling:** Task 136 (not Task 135), with the placement model rewrite; 135.11 does not pin
  this case.
- **Done in 136.11:** a self-parent answers `EINVAL` before the cycle walk, pinned in the
  conformance suite (closed by 136.C23).

#### 135.C31 — Background-instance build regressed about 8% at the 135.C28 commit

- **Surfaced:** the 135.C25/C28 render-path confirmation. Interleaved bisection (2026-11-22,
  quiet; base `1a6d0f06^`, C25 `1a6d0f06`, C28's parent `0cdedc43^`, HEAD; two passes):
  `instanced_bg_partial_dirty` sparse 10% all rows 5.38/5.34, 5.45/5.40, 5.42/5.40,
  5.83/5.75 µs: the step is at `0cdedc43` (135.C28). The one-row sparse case and
  `instanced_bg` 80x24 (nanoseconds) move by a few ns between every point and are within noise
  of the step.
- **Attribution:** C28 changes no line of `vertex.rs`. `perf record` on the sparse case: at
  C28's parent `internal_color_to_gl` is inlined into `build_background_instances` (90.7%) with
  `ResolvedColors::rgb` out of line (5.7%); at HEAD `internal_color_to_gl` is an out-of-line call
  taking 21.3% (`build_background_instances` 75.0%). A crate-level inlining decision flipped, as
  in 135.C26, not new work.
- **Impact:** about +8% on sparse background-instance builds (the common case of a mostly
  default-background screen with some coloured cells).
- **Scope:** `freminal/src/gui/colors.rs` (`internal_color_to_gl`) and
  `freminal/src/gui/renderer/vertex.rs` (`build_background_instances`), with their tests.
- **Approach** (no lint suppression, no behaviour change): (1) `#[inline]` on
  `internal_color_to_gl`, then confirm the decorated benches do not regress (135.C26 measured
  `#[inline]` there as worse, but before the decoration style loops were taken out of line);
  (2) if that is not stable, make `build_background_instances` independent of the decision:
  convert a run's colour once (the previous cell's colour and its converted value are reused
  when unchanged) so the call leaves the per-cell hot path. Output bit-identical.
- **Verification:** `instanced_*` and `render_terminal_text*` within 5% of base `1a6d0f06^` on a
  quiet machine (decorated cases included); vertex tests unchanged and green.
- **Scheduling:** Task 135, now (before 135.11 is resumed); the confirmation needs a quiet slot.
- **Implemented** (step 2; `#[inline]` alone made the decorated build +9.7% in instructions, as
  in 135.C26, and was reverted): `build_background_instances` converts a run's colour only when
  the colour or faintness changes; bit-identical (a test compares against per-cell conversion).
  Instructions per iteration: sparse −6.0%, decorated −1.8%, decorated DHL −0.4%; the decorated
  profile keeps its C26 shape. **Pending the quiet-slot confirmation** with 135.C25 and C28.
- **Confirmation (2026-11-22, quiet; base `1a6d0f06^`, HEAD `8ff26afc`; two interleaved passes plus a
  confirming pair):** sparse −8.8% / −8.6% and the decorated cases −1.4% to −2.0% (fixed), but
  `instanced_bg_indexed` 80x24 4.21 → 4.42 µs (+5.0%) and 200x50 20.81 → 22.14 µs (+6.4%), and
  `instanced_bg` 80x24 50.6 → 54.0 ns (+6.8%, nanosecond-scale, the step bisected to C25).
  Everything else within ±5% after the confirming pair (`ansi_heavy`/`bursty` first-pass outliers
  did not repeat). **Over the 5% gate: stopped and reported.**
- **Amendment (orchestrator ruling 2026-11-22):** profile `instanced_bg_indexed` and
  `instanced_bg` 80x24 at base and HEAD with `perf` (no quiet slot needed); if the memo is the
  cause, replace it with a small per-call palette cache (option (b)) unless the profile shows a
  per-row memo (option (a)) is clearly better, with the evidence reported; no lint suppression,
  bit-identical output (the equivalence test extended to indexed palettes). Runs after 135.11 is
  committed (one implementer at a time); then one quiet slot for the full `instanced`/`render`
  confirmation against `1a6d0f06^`.
- **Profile and ruling (2026-11-22):** at base `internal_color_to_gl` is inlined into
  `build_background_instances`; at HEAD it is an out-of-line call (2.9% of `instanced_bg_indexed`,
  whose runs change colour almost every run), so the memo saves nothing there and adds a
  compare-and-store. Fix (orchestrator ruling, option c′): a private `#[inline]` core conversion
  holding the body; `pub fn internal_color_to_gl` stays out of line as a thin wrapper (the
  decoration path keeps its 135.C26 shape); `build_background_instances` calls the core directly.
  `perf` must show it inlined into the background builder; if the compiler declines the hint, stop
  and report (no `#[inline(always)]`: `clippy::inline_always` is denied). The memo stays only if
  the profile shows it still pays on the sparse case.
- **Amendment done** (`63f2b7e4`): `internal_color_to_gl_core` (`pub(super)`, `#[inline]`) holds the
  body; `pub fn internal_color_to_gl` is an `#[inline(never)]` wrapper (without it LLVM inlined
  the wrapper into `push_run_decorations`, +2.5% instructions on the decorated build). `perf`: no
  conversion symbol left in `instanced_bg_indexed` or sparse. Instructions per iteration against
  the previous HEAD: sparse −8.8%, indexed 200x50 −4.5%, indexed 80x24 −4.3%, `instanced_bg`
  80x24 −3.1%, decorated +0.1%. The memo is kept (it pays about 9% on sparse; without it indexed
  would be about 4% lower still). Equivalence test covers all 256 palette indices, faint and not.
  Wall-clock confirmation against `1a6d0f06^` pending a quiet slot.

**Confirmed (2026-11-22, quiet machine; base `1a6d0f06^`, HEAD `bd3a85cb`, two interleaved passes):** every
`render_terminal_text*` and `instanced_*` group within ±5% or faster; `bg_partial_dirty` sparse
−23.0% (all rows) and −24.7% (one row), `instanced_bg_indexed` −4.8% / −3.4%, `instanced_bg`
80x24 +0.3%, decorated −1.6% to −2.8%. 135.C25, 135.C28 and 135.C31 pass the gate.

#### 135.C32 — `cargo xtask check-docs` failed on the feature-query docs

- **Surfaced:** 135.C31 amendment implementer report; introduced by 135.14.
- **Impact:** the public doc of `format_feature_query_reply_body` linked the private
  `FEATURE_REPORT_KEYS` and `feature_query_value`, so `check-docs` (`-D warnings`) failed.
- **Done:** the two links became code spans; `check-docs` clean.

#### 135.C33 — `MAX_KITTY_DATA_BYTES` docs claim to match kitty's value

- **Surfaced:** 135.12 implementer report.
- **Impact:** the doc comments on `MAX_KITTY_DATA_BYTES` and `MAX_KITTY_FILE_BYTES` in `GK` say
  they match kitty's `MAX_DATA_SZ` (400 MiB); kitty's value is 400,000,000 bytes and freminal's
  400 MiB (419,430,400) is a recorded, accepted difference.
- **Scope:** the two doc comments in `GK`.
- **Approach:** state freminal's value and that kitty's is 400,000,000 bytes (the difference is
  under 5% and only loosens the cap slightly); cite the spec/kitty limit, no plan reference.
- **Verification:** `check-docs` and clippy clean.
- **Scheduling:** Task 135, right after 135.12.
- **Done.** Both comments state 400 MiB against kitty's 400,000,000 bytes; the file-cap comment
  also says the read is limited to the `S` window or the raw pixel size first.

#### 135.C34 — Older images with the same number become unreachable by `I=`

- **Surfaced:** the final branch review (R10); pre-existing.
- **Impact:** `ImageStore::remove` drops the `number_to_id` entry, so deleting or replacing the
  newest image with number N leaves older stored images with that number unreachable by `I=N`;
  kitty finds the newest image that still exists with that number.
- **Scope:** `freminal-buffer/src/image_store.rs` (`number_to_id`, `remove`,
  `newest_id_for_number`) and the delete-by-number paths in `GK`.
- **Approach:** keep every image's number on the image (or a number-to-ids multimap) and resolve
  "newest existing" at lookup time.
- **Verification:** two images with `I=7`; delete the newer; `a=p,I=7` places the older.
- **Scheduling:** Task 136 (not Task 135): it rewrites the delete family (`d=n/N`) and the
  placement lookups that depend on this.
- **Closed in 136.13.**

### Final review (2026-11-23)

A reviewer over `6e02968a..HEAD` against this section found no blocking defects. Dispositions:
R1 (chunked `a=q` failure reply ids), R2 (chunked re-transmit frees the old image at the first
chunk), R3 (`t=s` raw reads capped at the pixel size), R4 (`t=s,S=0` reads the whole object, per
the spec's single `S` definition; Windows still requires `S`), R6, R7, R11 and R12 fixed in the
final-review commit; R5 (closing notes for C7, C8, C14, C21, C26) and R8 (heading) fixed in this
section; R9 linked in Task 136's activation note (orchestrator-authorised); R10 is 135.C34
(Task 136).

## Task 136 — Graphics Placement Model & Z-Layers (v0.13.1)

**Status:** In progress. Decomposed 2026-12-06 on `task-136/placement-model` (cut from
`v0.13.1-conformance` at `2eb2e1da`); the maintainer ruled D1–D6 on 2026-12-06 (see
"Maintainer rulings" below) and implementation started from 136.1. Absorbs Task 135 part B.

**Goal.** Give kitty placements a first-class model, independent of text cells, so that
text and images coexist, erases leave images alone, z-index layering works and placements
size themselves per placement.

**Audit findings.**

- **Text and erase destroy tiles.** Writing text over a kitty tile removes it, and
  EL/ED0/ED1/ECH/ICH/DCH erase tiles (`buffer/mod.rs:925-952`, `erase.rs`, `lines.rs`). The
  spec says other erase commands must not affect graphics.
- **Placement pre-clears unrelated images.** Placing an image clears image cells in the
  overlapping columns of **every row below the cursor** (`images.rs:219-244`).
- **No z-layering.** Negative z is not drawn under text, and `z < -1,073,741,824` is not
  drawn under backgrounds: images are always drawn last (`gpu.rs:767-787`).
- **Overlapping placements cannot coexist**: there is one `ImagePlacement` per cell.
- **Display size and mode are shared per image**, not per placement
  (`image_store.rs:158-168`).
- **Missing `c` or `r` is not derived from the aspect ratio.**
- **Cursor after placement** goes to column 0 of the row below. The spec and kitty move it
  right by the image's columns and down by rows−1.
- **Relative placements** only partially follow their parent:
  - real-parent children are stamped once and don't follow parent moves;
  - lowercase deletes don't cascade;
  - cascades work per image id rather than per placement;
  - re-putting a child leaves stale cells.
- **Unicode placeholders.**
  - The image is stretched rather than aspect-fit and centred.
  - Placement id 0 does not match any virtual placement.
  - 16-colour ids are not accepted.
  - Inheritance resolves from the last placeholder processed
    (`TerminalHandler::prev_placeholder`, `resolve_placeholder_diacritics`), not from the
    cell to the left on the same row as the kitty spec says, and it is not cleared on
    cursor motion: CR, LF and CUP leave it in place (`scroll_ops.rs` `handle_newline` /
    `handle_carriage_return`). A placeholder after CR LF or a cursor move inherits from an
    unrelated cell. Reported by frext plan 08.11, whose kitty icons write explicit row and
    column diacritics on every cell and so do not depend on the fix.

**Scope sketch.** Work items G4, G5, G6 and G9:

- a placement store with stable `RowNumber` anchors (Task 125 `RowStore`);
- a snapshot placement list (sparse);
- `build_image_verts` consuming placements;
- three render passes (below-background, below-text, above-text);
- margin-aware scroll containment, including the room an image placement makes below itself:
  today `Buffer::place_image` scrolls the whole screen (primary and alternate) whatever the
  DECSTBM margins (routed from Task 131 adversarial-review finding 3 / 131.C5).

**Durable decisions.**

- The snapshot carries a **sparse placement list**, not a per-cell parallel `Arc<Vec<…>>`.
- Every placement mutation bumps `row_epochs` for every row the placement covers. Damage is
  classified per `freminal-damage-model`; a placement change is BOUNDABLE-NOW over its
  covered rows.
- Mandatory benchmarks: `build_snapshot` and vertex build.

**Open questions.**

- Whether sixel and iTerm2 images move onto the same placement model or stay cell tiles.
- Reflow behaviour of placements.

**Routed from the Task 147 review (2026-11-20).** B9: at `background_opacity < 1`,
explicit-background cells are composited over the translucent pane base fill (under DECSCNM
since 147.27, under an OSC 11 override since 132.11), so they are tinted and their alpha is
too high; characterisation tests in `pixel_harness.rs` (`translucent_base_fill_pixel_tests`)
pin today's values. Also: an `Inline` image placement clears same-column image cells below
the new image's own rows when the cursor is mid-screen.

**Absorbs 134.C9 (scheduled 2026-12-06).** A diacritic arriving after a Unicode-placeholder
cell is dropped. Keep U+10EEEE as the cell's text so the diacritic can attach (kitty
difference 3 in `KITTY_PROTOCOL_REFERENCE.md`).

**Activation note (2026-11-21).** Decomposed when Phase 2 starts, after Task 134 merges: both
rewrite `Buffer::insert_text` (the text-over-image sweep at `buffer/mod.rs` ~1039–1052), the
`Cell` struct (`image` field) and the handler's placeholder path. 136 absorbs Task 135 part B
(the delete family). Recon facts to carry into the decomposition: It must also re-audit the 135.14 feature-query table (`c`/`r`, `U=1`, `P`/`Q`/`H`/`V`, and
placement `z`) once it closes their gaps (added with orchestrator authorisation, 2026-11-21). Its decomposition must also take up cleanup entries 135.C1, 135.C9, 135.C30 and 135.C34,
recorded in Task 135's section and scheduled here (added with orchestrator authorisation,
2026-11-23).

- A partial handler-side placement store already exists: `RealPlacement` and
  `VirtualPlacement` in `real_placements` / `virtual_placements`
  (`ScreenScoped<HashMap<(u64, u32), …>>`), keyed so that two `p=0` placements of one image
  overwrite each other.
- `RowRenderBasis` already folds per-row image cells into the row epoch (`flatten.rs`); a
  placement store must keep bumping covered rows or feed an equivalent basis.
- Nothing benchmarks `build_image_verts`, `collect_visible_images` with images, or
  `place_image`; 136's first subtask adds those benchmarks. (**Corrected** below: a
  `build_image_verts` group exists.)

### Corrections to the stub found by decomposition recon (2026-12-06, code at `2eb2e1da`)

Three read-only recon passes (buffer, handler, snapshot and GUI) checked every stub claim.
The stub's premise holds; these details were wrong or incomplete. Abbreviations: `B/` is
`freminal-buffer/src/`, `T/` is `freminal-terminal-emulator/src/`, `GK` is
`T/terminal_handler/graphics_kitty.rs`, `MOD` is `T/terminal_handler/mod.rs`.

- **Text and erase.** For **kitty**, text, EL, ED 0/1/2, ECH and DCH remove only the cells
  they cover; the rest of the placement stays. For **sixel and iTerm2** the same operations
  delete the whole image, buffer-wide (`collect_and_clear_image_ids_in_rows`,
  `B/buffer/erase.rs:356-404`). ICH/DCH shift kitty cells with the text. IL/DL and SU/SD
  move image cells with their rows.
- **The placement pre-clear is wider than stated.** `place_image` (`B/buffer/images.rs:773-911`)
  clears image cells of **every protocol** in the placement's columns from the cursor row
  to the end of the buffer, not only "rows below the cursor" of unrelated images.
- **Display size.** Per image, at `B/image_store.rs:377-387` (`display_cols`,
  `display_rows`, `size_mode` on `InlineImage`), not 158-168. An `a=p` with `c`/`r`
  rewrites the stored image's size (`GK` `apply_put_display_overrides`, 2120-2161), and the
  renderer reads it from the image (`vertex.rs:1043-1050`).
- **DECSTBM.** `place_image` never consults the scroll region: it grows the row store
  (`push_row`) and, on the alternate screen, trims with `evict_front_rows`.
- **Placement id 0 on a placeholder** looks up only the exact key `(id, 0)`; a non-zero
  underline id falls back to `(id, 0)`. So pid 0 never matches a virtual placement made with
  `p=N` (MOD 1225-1236). The stub's "matches no virtual placement" is too strong.
- **16-colour ids.** `38;5;0`–`38;5;15` are accepted (`PaletteIndex`); SGR 30–37 / 90–97
  (named colours) decode to id 0 (`color_to_image_id`, `freminal-common/.../unicode_placeholder.rs`).
- **Self-parent** answers `ECYCLE` only when `(i, p)` already exists; otherwise `ENOPARENT`.
- **`d=n` / `d=N`** clears cells of **every** image stamped with that number
  (`clear_image_placements_by_number`, `B/buffer/images.rs:463`), not only the newest, and
  never clears placeholder cells. **`d=i,p=N`** still drops every virtual placement of the
  image. **`d=z,z=0`** erases placeholder cells (they carry `z_index: 0`).
- **`VirtualPlacement.cols` / `rows` are never read** in production: placeholder tiles are
  stretched over the image's `display_cols × display_rows`, not over the virtual placement's.
- **Benchmarks.** `render_loop_bench.rs` has `build_image_verts/8_images_4x4_cells` (2050-2138,
  per-cell input) and `image_animation_tick`. Not benchmarked: `build_snapshot` /
  `collect_visible_images` with images visible, a timed `place_image`.
- **Production renderer code never sets GL blend state**; it inherits egui's premultiplied
  blend inside the paint callback, and `gl_facade` has no blend, stencil or depth entry
  (`gl_facade/surface.rs:40-97`). B9 cannot be fixed with blend control without a reviewed
  facade extension (decision D4).
- **Image-bearing logical lines are never rewrapped by reflow** (`B/buffer/resize_and_alt.rs:603-678`):
  they are clipped and carried one row per row. Placement reflow (decision D2) replaces this.

New defects found by recon are cleanup entries 136.C1–136.C9 below.

### Design (decided at decomposition, subject to D1–D6)

- **One placement store per screen, in the buffer.** New module
  `B/placement_store.rs`. `Buffer` owns a `PlacementStore` next to its `ImageStore`; it is
  parked and swapped with the screen (`ParkedScreen`), cleared by RIS and the `?1049` clear,
  and pruned by eviction. It replaces the handler's `real_placements` / `virtual_placements`
  maps (`MOD` 196-240, 411-422) and the per-cell `Cell::image` field. The handler keeps the
  protocol logic (validation, delete targets, replies) and calls the store through `Buffer`.
- **Types** (in `B/placement_store.rs`, re-exported by the emulator like `ImagePlacement`):
  - `PlacementInstance(u64)`: from the existing `next_placement_instance_id()`.
  - `PlacementKey { image_id: u64, placement_id: u32 }` (`placement_id` 0 = unnamed;
    unnamed placements never collide, they are told apart by instance).
  - `PlacementAnchor`: `Absolute { origin_row: RowNumber, origin_col: u32 }`,
    `RelativeToPlacement { parent: PlacementInstance, h: i32, v: i32 }`,
    `RelativeToVirtual { parent: PlacementKey, h: i32, v: i32 }`.
  - `PlacementSize { cols: u32, rows: u32, mode: ImageSizeMode }` (moved off `InlineImage`).
  - `ImageLayer { BelowBackground, BelowText, AboveText }` with `ImageLayer::from_z(i32)`:
    `z < -1_073_741_824` is `BelowBackground`, other negative `z` is `BelowText`, `z >= 0` is
    `AboveText` (spec, "Controlling displayed image layout").
  - `Placement { key, instance, protocol, image_number, anchor, size, z_index, source_crop,
    subcell_offset, revision: PlacementsGeneration }`; `revision` is set from the store's
    generation by every mutation of that placement. A margin clip is permanent (136.1), but the
    buffer knows no cell pixel size, so it cannot rewrite a pixel crop the way kitty does: it
    records `clip: RowClip { top: u32, bottom: u32 }`, the rectangle's rows cut from the top and
    bottom (136.6), and the GUI crops the source to the remaining rows.
  - `VirtualPlacement { key, instance, size, z_index }`.
  - `PlacementsGeneration`: a process-global monotonic counter stamped on every store
    mutation (the `command_block_log.rs` `CommandBlocksGeneration` pattern).
  - `ResolvedPlacement { instance, image_id, layer, z_index, origin_row: RowNumber,
    origin_col: i64, size, source_crop, subcell_offset, clip }`: an absolute placement after
    relative anchors are followed; the snapshot and the row basis are built from these.
- **Every input is capped** (`freminal-trust-boundary`): `MAX_PLACEMENTS_PER_SCREEN` and
  `MAX_VIRTUAL_PLACEMENTS_PER_SCREEN` (values and over-cap policy: decision D3), each with a
  test at the cap and one past it.
- **Snapshot.** `TerminalSnapshot::image_placements: Arc<[SnapshotPlacement]>`, the resolved
  placements that intersect the extended window (`window_extra_rows` included), each carrying
  its `origin_row: RowNumber` so the GUI translates through the same row mapping as text
  (folds, `render_skip`, extra rows). It is cached behind `(PlacementsGeneration, window
  start, window rows)`. Placeholder-derived images are entries of the same list. The dense
  `visible_image_placements` vector is deleted. `snapshot.images` holds `Arc<InlineImage>`
  values so neither the snapshot nor the GUI deep-clones `frames` (136.C7).
- **Damage** (durable decision kept). `RowRenderBasis` gains a per-row placement basis: the
  sorted `(PlacementInstance, revision, resolved origin, size)` of every resolved placement
  covering the row (its cell rows, plus one row when a `Y` sub-cell offset spills). A
  placement change therefore changes the epoch of every row it covers, old and new
  (BOUNDABLE-NOW, `freminal-damage-model` §6). Rows whose cache records a placeholder cell are
  re-flattened when the virtual placements change. Pixel and frame changes keep the existing
  `image_pixels_changed` / `image_frame_changed` signals (unchanged classification).
- **Draw order** (`gpu.rs` full and cursor-only paths): base fill, background image,
  `BelowBackground` images, cell backgrounds, `BelowText` images, decorations (selection,
  cursor, underlines), foreground glyphs, `AboveText` images. Within a layer the sort key is
  `(z_index, image_id, instance)` (spec: equal z, lower id is lower). `draw_images` takes a
  range of the draw order so each pass binds its state once.
- **Spec rules adopted without a decision** (spec text, "Interaction with other terminal
  actions" and "Unicode placeholders"): only ED 2 (and RIS, the `?1049` clear) remove
  placements among the text commands; every other erase leaves graphics alone. Scrolling moves
  placements with the text; with margins, only placements entirely inside the page area
  scroll, clipped as they leave it. Virtual placements are touched only by `d=` `i I r R n N`.
  A placeholder's missing diacritics inherit from the placeholder cell to its left on the same
  row. Placeholders aspect-fit and centre in the virtual placement's rectangle, in the
  `BelowText` layer (136.1).
- **Unicode placeholders are text** (134.C9, 135.C9). A U+10EEEE cell keeps its cluster
  (U+10EEEE plus diacritics) as ordinary text with its SGR colours, so a later diacritic
  attaches through the 134 path. The images are resolved when a row is flattened, from the
  row's own cells (fg, underline colour, diacritics, the cell to the left) and the virtual
  placements; `TerminalHandler::prev_placeholder` and `resolve_placeholder_diacritics` are
  deleted. The GUI draws no glyph for U+10EEEE.

### Decisions needed before implementation

Each needs the maintainer. Options, spec text, and the recommendation are given. 136.1's
audit supplies the kitty behaviour where marked; a kitty finding that contradicts the
recommendation is reported back before implementation.

- **D1, sixel and iTerm2 on the placement model** (stub open question 1). (a) All protocols
  use the store; sixel and iTerm2 keep today's observable rule through a per-protocol policy:
  text or an erase over any cell of their placement deletes the whole placement (and frees
  its data, as today). `Cell::image` is then deleted outright (`size_of::<Cell>()` 72 → 64,
  pinned in `B/compact_row.rs:911-917`). (b) Kitty only; sixel and iTerm2 stay cell tiles,
  keeping `Cell::image`, the sweep and a second draw input. **Recommend (a)**: one model,
  one snapshot list, no behaviour change for sixel and iTerm2, and an 8-byte smaller cell.
- **D2, reflow of placements** (stub open question 2; the spec is silent). (a) The anchor
  follows its origin cell through `ReflowRemap::map_cell`; text rewraps freely; the image
  keeps its size and is clipped at the right edge when drawn. (b) Keep today's rule (lines
  under an image are not rewrapped), now driven by the store's covered rows. (c) kitty's
  behaviour, which 136.1 reports. **Recommend (a)** unless 136.1 shows kitty does something
  materially different, in which case (c).
- **D3, placement caps and over-cap policy** (new; trust boundary; spec silent). Today one
  placement per cell bounds the count; a store needs a cap, since `p=0` puts accumulate.
  (a) Cap and evict the oldest placement (no reply change, `debug!` log). (b) Cap and refuse
  with `ENOSPC`. **Recommend (a)**, with `MAX_PLACEMENTS_PER_SCREEN = 4096` and
  `MAX_VIRTUAL_PLACEMENTS_PER_SCREEN = 4096`: refusing breaks long-running viewers that
  re-put with `p=0`, and quota eviction is already the store's model for image data.
- **D4, B9** (routed from the Task 147 review). (a) Add a blend entry to `gl_facade` (a
  reviewed 57th surface entry) and draw explicit-background cells so they replace, not
  re-composite over, the base fill. (b) Per-cell base fill: the full-viewport base fill is
  drawn only outside the cell grid and under default-background cells, from the background
  instance pass; no facade change. (c) Take B9 out of 136 to a later task. **Recommend
  (b)**, after 136.1 reports how kitty applies `background_opacity` to non-default cell
  backgrounds (if kitty leaves them opaque, the option text is revised before 136.16).
- **D5, cursor after a placement.** Spec: "moved to the right by the number of cols in the
  image placement rectangle and down by the number of rows"; leaving the screen or scroll
  area is undefined. The stub records kitty as right by cols and down by rows − 1 (the
  cursor ends right of the image on its last row). (a) kitty's rule (differs from the spec
  prose). (b) The spec prose (the row below the image, column `x + cols`). **Recommend (a)**
  for compatibility with programs written against kitty; 136.1 confirms kitty's exact rule,
  including the right-edge and bottom-margin cases. Room below the scroll area is made by
  scrolling the scroll region (DECSTBM-aware) by the overflow, as line feeds at the bottom
  margin would (131.C5).
- **D6, DECLRMM as page area** (freminal-only; kitty has no left/right margins). (a) The
  page area for scroll containment and clipping is the DECSTBM rows intersected with the
  DECLRMM columns when DECLRMM is set. (b) Rows only. **Recommend (a)**, which matches how
  freminal already confines SU/SD/IND/RI to DECSLRM columns (Task 117).

### Maintainer rulings (2026-12-06, binding)

- **D1:** (a). Sixel and iTerm2 move onto the placement store with a per-protocol policy that keeps today's whole-image deletion on text and erase; `Cell::image` is deleted.
- **D2:** (c). The spec is silent, so kitty's observed behaviour is the tie-breaker; 136.1 establishes it from kitty's docs and observable behaviour (clean room, no copied code). If kitty has no clear rule, fall back to (a): the anchor follows its origin cell through `ReflowRemap::map_cell` and the image is clipped at the right edge.
- **D3:** (a). Over the cap the oldest placement is evicted; `MAX_PLACEMENTS_PER_SCREEN = 4096`, `MAX_VIRTUAL_PLACEMENTS_PER_SCREEN = 4096`.
- **D4:** (b). The base fill is drawn per cell, only under default-background cells and outside the grid. Revisit if 136.1 shows kitty's opacity handling differs.
  **Revised by the user (2026-12-06), after 136.1:** kitty's behaviour. At `background_opacity < 1` only default-background cells are translucent; cells with any other background are opaque. The base fill stays per cell, under default-background cells and outside the grid. kitty's `transparent_background_colors` list (OSC 21) is a follow-up absorbed by Task 144 (v0.13.2).
- **D5:** (b). **The spec's rule wins over kitty's:** after a placement the cursor moves right by the placement rectangle's columns and down by its rows (spec, "Controlling displayed image layout": "the cursor must be moved to the right by the number of cols in the image placement rectangle and down by the number of rows"). kitty's down-by-rows − 1 is recorded as a deliberate difference in `KITTY_PROTOCOL_REFERENCE.md`. `C=1` and relative placements still do not move the cursor.
- **D6:** (a). The page area is the DECSTBM rows intersected with the DECLRMM columns (when DECLRMM is set).

Benchmarks: the 136.2 baseline and the 136.20 after-capture each need a quiet slot; the task
lead reports "ready for capture" and waits for the orchestrator's go.

### Subtasks (Task 136)

Every implementation subtask's verification is

```bash
cargo xtask test
cargo clippy --all-targets --all-features -- -D warnings
```

plus the commands it names. Every subtask's prohibitions include: do not touch files outside
scope, do not commit, do not update plan documents, do not proceed to the next subtask, do
not change a decided rule. Every subtask stops by reporting files changed and verification
results. Tests named "rewritten" are rewritten to the new rule in the same subtask and
listed in its report. Every behaviour change adds cases to
`freminal-terminal-emulator/tests/kitty_graphics_conformance.rs` (the 135.11 suite) where reachable through bytes.

Order is types, then behaviour, then transport, then render; the cell-stamping path stays
live (dual-write) until 136.14 so every commit keeps images on screen.

```text
136.1 audit ─► 136.2 benches ─► 136.3 types ─► 136.4 store in Buffer ─► 136.5 handler maps
  ─► 136.6 row movement ─► 136.7 per-placement size ─► 136.8 snapshot list + row basis
  ─► 136.9 GUI layers ─► 136.10 cursor rule ─► 136.11 relative ─► 136.12 placeholders
  ─► 136.13 deletes (135 part B) ─► 136.14 stop stamping kitty ─► 136.15 sixel/iTerm2, Cell::image
  ─► 136.16 B9 ─► 136.17 feature-query table ─► 136.18 cleanups ─► 136.19 fuzz
  ─► 136.20 after-capture ─► 136.21 docs
```

All strictly sequential: they share `B/buffer/images.rs`, `GK`, `MOD` and the snapshot.

#### 136.1 — Audit: kitty tie-breakers and remaining parameters (READ-ONLY)

Scope: read-only. The kitty graphics spec; kitty's source for observable behaviour only
(GPLv3: prose, no code, no test vectors); kitty 0.51.1 changelog; the freminal files named
in the recon above.

Deliverable, a report fixing every parameter 136.4–136.17 leave to it:

1. Cursor after a placement (D5 rules the spec's rule): kitty's behaviour only where the spec says "undefined": the right-edge case (`x + cols` past the
   last column); a placement taller than the space below the cursor, with and without DECSTBM;
   `C=1`; `a=T` versus `a=p`.
2. Scrolling: which of IND, RI, LF, SU, SD, IL, DL move placements in kitty, the "entirely
   within the page area" test, and how clipping is represented (per-placement clip rows) and
   when a clipped placement is deleted.
3. ED 2 and ED 3, DECALN, RIS, `?1049`/`?1047`/`?47`: which placements each removes
   (visible-intersecting, all on screen, scrollback) and whether image data is freed.
4. Reflow: what kitty does to placements on a width change (input to D2).
5. `c`/`r`: deriving the missing axis from the source rectangle's aspect ratio and the cell
   size (rounding direction), with and without a crop; `c`+`r` stays stretch (decided).
6. Placeholders: aspect fit and centring in the virtual rectangle (including a virtual
   placement without `c`/`r`); which virtual placement pid 0 selects when several exist;
   named SGR colours (30–37, 90–97) as ids 0–15; the `z` and layer of a placeholder image; a
   diacritic outside the table; an id byte of 0.
7. Deletes: the scope of `d=a/A` (visible-intersecting non-virtual placements); whether a
   lowercase delete of a parent deletes relative children; whether an image whose last
   placement is a deleted relative child is freed under lowercase; `d=c/p/q/x/y/z` on relative
   children; `d=n,p=N`; `d=i,p=N` and virtual placements; uppercase "not referenced elsewhere
   such as the scrollback".
8. Relative: self-parent (`EINVAL` before the existence check, 135.C30); `Q=0` or absent (which
   parent placement); a virtual parent's position from "all actual placeholder images" when
   some are in the scrollback or off-screen; a relative child of an evicted parent.
9. B9 (D4): how kitty applies `background_opacity` to non-default cell backgrounds, and where
   cursor and selection draw relative to `z >= 0` images.
10. The existing `BufferType` enum (`freminal-common/src/buffer_states/buffer_type.rs`) as the
    screen key for 135.C1, and any snapshot field that already carries the active screen.

Stop after reporting. The task lead writes the findings into 136.4–136.17; a finding that
contradicts a decision or recommendation is reported to the orchestrator first.

**Done (2026-12-06).** Two read-only passes against kitty 0.51.1 and master (behaviour only,
read from code, kitty not run; prose, no code). The findings below are binding parameters for
136.4–136.17. "(kitty)" marks a tie-breaker where the spec is silent; "(differs from kitty)"
marks a freminal choice, to be listed in `KITTY_PROTOCOL_REFERENCE.md` by 136.21.

_Cursor (D5, spec rule)._ kitty moves right by the effective columns and down by rows − 1
(`handle_put_command`), wraps to column 0 of the next row when `x` reaches the last column,
and when the cursor passes the bottom margin scrolls the region up by the overshoot
(`scroll_past_image`, fixed for tall images in 0.51.1) and clamps the cursor to the bottom
row. `C=1`, `U=1` and relative placements never move it. Freminal (spec): `y = origin_row +
rows`, `x = origin_col + cols`. If `x` is past the last column, `x = 0` on that row: this is the
position kitty itself ends at (its rows − 1 plus the wrap's extra row), so it matches kitty. If
`y` passes the bottom of the scroll region, the region scrolls up by the overshoot first
(placements move per the scrolling rule below) and the cursor ends on the bottom margin row,
as kitty does. **One difference, with its reason:** when DECSTBM margins are set, kitty tests
"cursor inside the margins" after the move, so a cursor that started inside the region can end
below it, and a placement made with the cursor below the region still scrolls the region.
Freminal keeps a cursor that started inside the region on the bottom margin (as LF/IND at the
bottom margin do, DEC STD 070) and makes no region scroll for a cursor that started outside it
(it scrolls the screen instead). kitty's result there follows from the order of its checks, not
from a stated rule, and the spec calls the case undefined. **Accepted by the user (2026-12-06)** as a documented difference.

_Scrolling._ kitty moves placements on index-up (LF/IND at the bottom margin, SU, ED 22's
scroll) and index-down (RI at the top margin, SD); **IL and DL do not move placements**
(kitty; the spec names only index commands). Without margins every placement moves, including
scrollback ones (freminal: automatic, rows carry `RowNumber`s). With margins only placements
entirely inside the page area (first row ≥ top margin, last row ≤ bottom margin; D6 adds the
DECLRMM columns) move; one moved wholly outside is deleted; one moved partly outside is
**clipped permanently** (its source rectangle, rows and origin are rewritten; it never
regrows); placements straddling or outside the page area are untouched. Without margins, a
placement scrolled wholly off the bottom is **kept** and shows again if a later scroll brings it
back (kitty; its count is bounded by the D3 cap, so keeping it costs nothing unbounded). Image
data freed by a scroll-out (off the top past the scrollback, or wholly outside the page area
with margins): only for images the client cannot name (no `i`, no `I`; kitty).

_Erase and reset._ ED 0, ED 1, EL, ECH, ICH, DCH, DECALN and text writes do nothing to
placements. ED 2 removes every non-virtual placement not wholly in the scrollback; ED 3 removes
all non-virtual placements, scrollback included; both then free **every image left with no
placement**, client-id images included (kitty, `grman_clear`; spec: ED 2 "should also clear all
images"). RIS clears both screens (freminal already clears both stores; kitty 0.51.0 also
clears the alternate). `?1049` entry clears the alternate's placements and data; leaving and
`?47`/`?1047` clear nothing (already freminal's behaviour). DECSTR clears nothing.

_Reflow (D2)._ kitty has **no clear rule**: a width change leaves placements at their numeric
screen position (they do not follow the text, are not clipped or deleted), and a same-width
shrink shifts all placements up by the content difference (`grman_resize`; medium confidence).
Per the D2 ruling, freminal falls back to (a): the anchor follows its origin cell through
`ReflowRemap::map_cell`; the image keeps its size and is clipped at the right edge when drawn
(differs from kitty).

_`c`/`r`._ Footprint (`update_dest_rect`): from the source rectangle after the crop; only `r`
→ columns = ceil(r × cell height × crop width / crop height / cell width); only `c` mirrors it;
neither → ceil(crop pixels / cell pixels). kitty adds the `X`/`Y` offset into the footprint;
the spec says an offset "is not added to the number of rows/columns", so freminal adds it only
when the axis was derived or natural, never to an explicit `c`/`r` (differs from kitty). Both
given: stretch (kitty; maintainer decision at activation). Drawn quad: explicit axes fill their
cells; a derived axis follows the aspect ratio; neither → native pixel size.

_Placeholders._ Contain fit: the whole image scaled uniformly to fit the virtual placement's
`c × r` cells, centred on the other axis; each run shows its slice. A virtual placement without
`c` or `r` takes each missing axis from ceil(image pixels / cell pixels) independently (no
aspect derivation), and its crop and `X`/`Y` are ignored (kitty). Underline id 0: kitty takes
an arbitrary virtual placement; freminal takes the **most recently created** virtual placement
of the image (deterministic; the spec allows any). A non-zero id with no match draws nothing
(no fallback to `(id, 0)`; kitty). SGR 30–37 and 90–97 give ids 0–15, `38;5;N` gives N,
truecolour the 24-bit value, default 0 (kitty). The third diacritic's 0-based table index is the id's most significant byte (`index << 24`; the spec's example is 42 + (2 << 24); corrected in 136.21, this audit first said `(value − 1) << 24`).
**Layer: always `z = -1` (`BelowText`)**, ignoring the virtual placement's `z` (kitty).
A combining mark not in the diacritic table leaves only that slot unknown (the placeholder
survives; positions still count; marks after the third are ignored). A missing image or virtual
placement draws nothing; creating the virtual placement later shows it. U+10EEEE has no glyph.

_Deletes._ `d=a`/`d=A`: every non-virtual placement not wholly in the scrollback (any that
touches the screen or lies below it). Freminal judges a relative child by its **resolved**
position (differs from kitty, which uses the child's stored creation position; the spec says
"visible on screen"). Positional targets (`c p q x y z`) also use resolved positions (same
difference) and never touch virtual placements. Parent deletion (any case, any cause: delete,
eviction, re-transmit) deletes its relative children, and an image whose last placement goes
with a cascade is freed (kitty; spec "If the image … has no more placements, the image is
deleted as well"). A re-put of the same non-zero `(i, p)` keeps the placement's identity, so
children follow; a parent deleted and re-created does not re-adopt them. `d=i`/`d=n` with `p`
remove that placement, virtual or not; without `p` every placement of the image, virtual
included. Lowercase frees image data only for images the client cannot name (no `i`, no `I`);
uppercase frees an image when it has no placement left (of any kind, scrollback included).

_Relative._ Order (kitty): `EINVAL` for `U=1` with `P`; `ENOENT` for a missing image; `ENOPARENT`
(parent image missing, or without placements, or `Q` not found); **then** `EINVAL` for a
self-parent; then `ECYCLE`, `ETOODEEP` (8). So a self-parent naming a placement that does not
exist yet answers `ENOPARENT` (135.C30 revised accordingly). `Q` absent or 0: kitty takes the
first placement in its per-image hash table's iteration order, which is not a defined order
(neither creation order nor lowest id), so there is nothing to match; freminal takes the parent
image's **oldest** placement (lowest instance, virtual included; 136.C4). A virtual parent's
position is the minimum row and minimum column over its placeholder cells. kitty keeps the
placeholder cells it has rendered (its cell refs) after they scroll into the scrollback, until
they are evicted, and takes the minimum over those. Freminal takes it over the placeholder cells
in the snapshot's extended window, so a child whose parent's placeholders have all left that
window is not drawn (**differs from kitty**). Reason: matching kitty means keeping rendering-
derived state for rows after they leave the window, or scanning the whole scrollback for
placeholder cells on every resolution (O(scrollback rows) per snapshot); the bound is cost, and
the case only arises once the parent itself is scrolled out of view (**accepted by the user,
2026-12-06**, as a documented difference). A child of an evicted
non-virtual parent is deleted (kitty).

_B9 and draw order (D4 revisit trigger)._ kitty's `background_opacity` applies **only to cells
whose background is the default background**; non-default backgrounds are opaque, except colours
listed in `transparent_background_colors` (settable by OSC 21). Draw order: default-background
cells, logo, images below `INT32_MIN/2`, non-default backgrounds, negative-`z` images, text
(cursor and selection are in the cell pass), `z >= 0` images. Within a layer kitty sorts by z,
then creation order; freminal keeps the spec's "lower id" (client id; differs from kitty). This
shows kitty's opacity handling differs from D4 (b) as ruled (which keeps explicit backgrounds
translucent once): **reported to the orchestrator for a revisit before 136.16**.

_Screen key._ `BufferType { Primary, Alternate }` (`freminal-common/src/buffer_states/buffer_type.rs`)
keys the texture cache and animation clocks (135.C1). The snapshot carries the active screen
only as `is_alternate_screen: bool` (`snapshot.rs:149`), a transported bool: 136.C10.

#### 136.2 — Benchmarks and baseline capture

Scope: `freminal-terminal-emulator/benches/buffer_benches.rs`,
`freminal-buffer/benches/buffer_row_bench.rs` (136.C6 only), `freminal/benches/render_loop_bench.rs`
(no change; its groups are captured), `.opencode/skills/freminal-bench-table/SKILL.md`.

What:

- `bench_build_snapshot_images` (buffer_benches): `clean/{0,8,64}` and
  `text_change/{0,8,64}` visible kitty placements, plus `placeholder/1x{10x5}` (one virtual
  placement shown through a 10 × 5 placeholder block). Built only through
  `handle_incoming_data` bytes, so it compiles across the refactor.
- `bench_kitty_place` (buffer_benches): 64 `a=p` puts of a stored image through
  `handle_incoming_data` (`p=0` and `p=N` variants), timed end to end.
- `bench_insert_text_over_images` (buffer_benches): a screenful of text written over rows
  holding 8 placements (the text-over-image sweep path).
- 136.C6: correct the stale comment at `buffer_row_bench.rs:556`.
- Register the groups in the bench-table skill.
- Capture baselines on a quiet machine, `--save-baseline before_136`, for: the new groups,
  `build_image_verts`, `image_animation_tick`, `bench_build_snapshot`,
  `bench_build_snapshot_with_scrollback`, `bench_parse_plain_text`, `bench_parse_kitty_apc_chunks`,
  `bench_lf_eviction_at_capacity`, `image_store_insert_at_quota`, `render_terminal_text*`,
  `instanced_*`. Record the table in this section.

**Implemented (benches only; baseline capture pending a quiet slot).** The three groups feed
kitty APC and CUP bytes through `handle_incoming_data` on an 80x24 emulator and assert, outside
timing, the expected visible image cells. Their assertion helper reads
`snapshot.visible_image_placements`, which 136.9 deletes: 136.9's scope includes switching that
helper (`freminal-terminal-emulator/benches/buffer_benches.rs`, `assert_image_cells` and
`visible_image_cells`) to the placement list.

**Baseline captured (2026-12-06, 14:30–14:35, at `b63d2343`).** Tasks 137 and 155 paused; before
every group the CPU quiet test passed (PSI `some avg10` < 2.00 and `vmstat` idle ≥ 90%; all 13
checks passed first time, PSI 0.00, idle 95–96%); prebuilt bench binaries;
`systemd-inhibit --what=sleep:idle`; `cargo bench -p <crate> --bench <bench> -- '<group regex>'
--save-baseline before_136`. Clean snapshots with images cost 5–20x the image-free clean path
(`clean/64` 2.56 µs against `clean/0` 131 ns) because the per-cell placement vector is rebuilt
on every snapshot.

| Benchmark                                                                         | `before_136` (mean, 95% CI)      |
| --------------------------------------------------------------------------------- | -------------------------------- |
| `bench_build_snapshot_images/clean/0`                                             | 131.19 ns [130.78 ns, 131.48 ns] |
| `bench_build_snapshot_images/text_change/0`                                       | 1.1415 µs [1.1401 µs, 1.1430 µs] |
| `bench_build_snapshot_images/clean/8`                                             | 728.38 ns [727.42 ns, 729.34 ns] |
| `bench_build_snapshot_images/text_change/8`                                       | 4.7906 µs [4.7887 µs, 4.7941 µs] |
| `bench_build_snapshot_images/clean/64`                                            | 2.5558 µs [2.5486 µs, 2.5649 µs] |
| `bench_build_snapshot_images/text_change/64`                                      | 5.9908 µs [5.9797 µs, 6.0023 µs] |
| `bench_build_snapshot_images/placeholder/1x10x5`                                  | 5.1687 µs [5.1655 µs, 5.1716 µs] |
| `bench_kitty_place/p0`                                                            | 39.359 µs [38.354 µs, 40.012 µs] |
| `bench_kitty_place/pN`                                                            | 49.582 µs [48.939 µs, 50.048 µs] |
| `bench_insert_text_over_images/full_screen_8_placements`                          | 47.233 µs [42.114 µs, 50.788 µs] |
| `bench_build_snapshot/build_snapshot_80x24_dirty`                                 | 21.378 µs [20.995 µs, 21.537 µs] |
| `bench_build_snapshot/build_snapshot_80x24_clean`                                 | 126.09 ns [125.93 ns, 126.41 ns] |
| `bench_build_snapshot/build_snapshot_80x24_partial_dirty`                         | 20.041 µs [19.435 µs, 20.294 µs] |
| `bench_build_snapshot/build_snapshot_80x24_dirty_cjk`                             | 22.566 µs [21.118 µs, 23.150 µs] |
| `bench_build_snapshot/build_snapshot_80x24_dirty_combining`                       | 18.164 µs [16.667 µs, 18.752 µs] |
| `bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags`                 | 18.259 µs [16.585 µs, 19.010 µs] |
| `bench_build_snapshot/build_snapshot_80x24_dirty_mixed`                           | 26.455 µs [25.295 µs, 26.927 µs] |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty`              | 6.9741 ms [6.8877 ms, 7.0860 ms] |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean`              | 126.21 ns [126.07 ns, 126.43 ns] |
| `bench_parse_plain_text/parser_push/4096`                                         | 17.281 µs [17.150 µs, 17.376 µs] |
| `bench_parse_plain_text/parser_push_cjk/3960`                                     | 17.363 µs [17.291 µs, 17.451 µs] |
| `bench_parse_plain_text/parser_push_combining/4028`                               | 19.491 µs [19.447 µs, 19.539 µs] |
| `bench_parse_plain_text/parser_push_emoji_zwj_flags/4050`                         | 19.927 µs [19.891 µs, 19.992 µs] |
| `bench_parse_plain_text/parser_push_mixed/3920`                                   | 18.353 µs [18.301 µs, 18.396 µs] |
| `bench_parse_kitty_apc_chunks/parser_push/65904`                                  | 327.03 µs [326.28 µs, 328.28 µs] |
| `bench_lf_eviction_at_capacity/plain`                                             | 198.38 µs [197.09 µs, 199.49 µs] |
| `bench_lf_eviction_at_capacity/compressed`                                        | 137.69 µs [135.28 µs, 141.17 µs] |
| `bench_lf_eviction_at_capacity/prompts`                                           | 206.27 µs [203.59 µs, 208.24 µs] |
| `bench_lf_eviction_at_capacity/image`                                             | 213.12 µs [207.78 µs, 218.92 µs] |
| `image_store_insert_at_quota`                                                     | 24.758 µs [23.566 µs, 25.566 µs] |
| `build_image_verts/8_images_4x4_cells`                                            | 1.9113 µs [1.9038 µs, 1.9192 µs] |
| `image_animation_tick/tick_8_images_10_frames`                                    | 318.98 ns [313.59 ns, 321.17 ns] |
| `render_terminal_text/feed_data_incremental/100_lines`                            | 141.56 µs [140.92 µs, 141.99 µs] |
| `render_terminal_text/feed_data_incremental/1000_lines`                           | 1.4543 ms [1.4486 ms, 1.4572 ms] |
| `render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines`                   | 173.78 µs [173.07 µs, 174.90 µs] |
| `render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines`                  | 1.6873 ms [1.6835 ms, 1.6932 ms] |
| `render_terminal_text_bursty/feed_data_bursty_5_rounds`                           | 552.27 µs [550.65 µs, 553.66 µs] |
| `render_terminal_text_snapshot/build_snapshot_after_ansi_feed`                    | 24.127 µs [21.032 µs, 25.589 µs] |
| `render_terminal_text_snapshot/build_snapshot_after_feed_cjk`                     | 45.572 µs [43.595 µs, 46.448 µs] |
| `render_terminal_text_snapshot/build_snapshot_after_feed_combining`               | 39.485 µs [37.734 µs, 40.219 µs] |
| `render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags`         | 42.706 µs [40.985 µs, 43.446 µs] |
| `render_terminal_text_snapshot/build_snapshot_after_feed_mixed`                   | 47.422 µs [45.800 µs, 48.064 µs] |
| `render_terminal_text_arcswap/store_and_load`                                     | 38.665 ns [38.566 ns, 38.749 ns] |
| `render_terminal_text_arcswap/load_only`                                          | 8.7377 ns [8.7249 ns, 8.7506 ns] |
| `instanced_bg/build_bg_instances/80x24`                                           | 53.689 ns [53.537 ns, 53.917 ns] |
| `instanced_bg/build_bg_instances/200x50`                                          | 97.869 ns [96.378 ns, 98.770 ns] |
| `instanced_bg_decorated/build_bg_instances/80x24`                                 | 17.030 µs [17.000 µs, 17.080 µs] |
| `instanced_bg_decorated/build_bg_instances/200x50`                                | 91.652 µs [91.533 µs, 91.861 µs] |
| `instanced_bg_decorated_dhl/build_bg_instances/80x24`                             | 23.958 µs [23.879 µs, 24.044 µs] |
| `instanced_bg_decorated_dhl/build_bg_instances/200x50`                            | 128.12 µs [127.64 µs, 128.85 µs] |
| `instanced_fg/build_fg_instances/80x24`                                           | 772.69 µs [769.65 µs, 774.79 µs] |
| `instanced_fg/build_fg_instances/200x50`                                          | 899.83 µs [895.61 µs, 909.45 µs] |
| `instanced_bg_indexed/build_bg_instances/80x24`                                   | 3.9430 µs [3.9305 µs, 3.9528 µs] |
| `instanced_bg_indexed/build_bg_instances/200x50`                                  | 19.508 µs [19.482 µs, 19.541 µs] |
| `instanced_fg_indexed/build_fg_instances/80x24`                                   | 1.7671 ms [1.7638 ms, 1.7719 ms] |
| `instanced_fg_indexed/build_fg_instances/200x50`                                  | 1.9453 ms [1.9425 ms, 1.9516 ms] |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50`                   | 92.460 ns [92.292 ns, 92.728 ns] |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50`                    | 9.5898 ns [9.5820 ns, 9.5995 ns] |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50_sparse_10_percent` | 4.2253 µs [4.1963 µs, 4.2581 µs] |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50_sparse_10_percent`  | 86.583 ns [86.219 ns, 87.487 ns] |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50_dense_100_percent` | 17.962 µs [17.920 µs, 18.033 µs] |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50_dense_100_percent`  | 353.86 ns [353.28 ns, 354.82 ns] |
| `instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50`                   | 166.45 µs [166.15 µs, 166.82 µs] |
| `instanced_fg_partial_dirty/build_fg_instances_one_row/200x50`                    | 3.3128 µs [3.3012 µs, 3.3276 µs] |
| `instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50`           | 962.29 µs [956.84 µs, 966.12 µs] |

Verification adds `cargo bench --no-run --all`. Gate rule for 136.20 (user's rule, restated by the
orchestrator 2026-12-07): **5% on every hot path, confirmed on a re-run**. The image paths that
run per frame or per snapshot (`bench_build_snapshot_images`, `build_image_verts`,
`image_animation_tick`) are hot paths, as are the unscaled text path (`bench_parse_plain_text`,
`bench_build_snapshot*`, `render_terminal_text*`, `instanced_*`). Noisy rows are reported with
their confidence intervals.

#### 136.3 — Placement types

Scope: new `B/placement_store.rs`, `B/lib.rs` (module), `T/lib.rs` (re-exports).

What: the types in "Design" with their unit tests, and `PlacementStore` with: insert (replacing
the same non-zero `PlacementKey` in place, keeping its `PlacementInstance` so relative children
follow; unnamed placements coexist), remove by instance, by key, by
image id, by number set; virtual insert/remove; lookups; `resolve()` following relative
anchors (depth bounded by the existing `MAX_RELATIVE_PLACEMENT_DEPTH`; a dangling parent
resolves to nothing); the caps and over-cap policy from D3; generation stamping. No caller yet.

Tests: each operation; the cap and one past it; resolution of a chain of 8; a cycle cannot be
inserted (the store refuses; the handler maps it to `ECYCLE` in 136.11).

**Done.** `freminal-buffer/src/placement_store.rs` (types, caps, `PlacementStore`), re-exported by
the emulator; no caller. Choices made in implementation: eviction never picks the inserted
placement's ancestors (evicting one would cascade-remove the new placement); `update` validates a
changed anchor and leaves the placement untouched on refusal; resolution walks at most
`MAX_RELATIVE_PLACEMENT_DEPTH + 1` hops (the handler enforces `ETOODEEP`). Review fix: cascade
removal builds a parent-to-children index once per call instead of rescanning per removal.

#### 136.4 — The store in `Buffer`; lifecycle (dual-write)

Scope: `B/buffer/mod.rs` (fields), `B/buffer/images.rs`, `B/buffer/eviction.rs`,
`B/buffer/lifecycle.rs`, `B/buffer/resize_and_alt.rs` (park, swap, `?1049` clear), and their
tests.

What: `Buffer` owns a `PlacementStore` per screen. `place_image`, `place_image_fixed_origin`
and `place_image_at` also record a `Placement` (absolute anchor at the origin row number) and
return its instance; the existing `clear_image_*` helpers also remove the matching
placements. Eviction drops placements whose last covered row falls below `row_base`; RIS and
the `?1049` clear empty the store; parking moves it with the screen. Cells are still stamped.
`debug_assert_invariants` checks that every stamped instance has a placement.

Tests: store contents after place, clear, eviction at capacity, RIS, park and switch, `?1049`.

**Done.** `Buffer::placements` (and `ParkedScreen::placements`) travel with the image store; the
three place functions record under the cells' instance (a named re-put removes the old placement
first, so the instances stay equal); the kitty delete helpers remove the placements whose cells
they clear (by id, key, number or z where that is the meaning); text and ED 0/1, EL, ECH, ICH,
DCH leave the store alone; ED 2 removes placements not wholly in the scrollback; eviction,
RIS, `?1049` and reflow (`map_start`) maintain it. Also: freeing an unreferenced sixel/iTerm2
image removes its placements. No stamped-instance invariant: the cap can evict a placement whose
cells remain in this phase. Note for 136.13: the cell-driven delete helpers (`d=a`, positional
targets) find placements through their cells, so a kitty placement whose cells text has
overwritten is not found by them until 136.13 makes every target geometric on the store.

#### 136.5 — Virtual placements onto the store

**Re-scoped by the task lead (2026-12-06), before implementation.** Moving the handler's
`real_placements` map now would need its parent links, which the store only represents as
following anchors (136.11's behaviour); keeping behaviour unchanged here means keeping that map
until 136.11. So 136.5 moves the **virtual** placements only, and 136.11 deletes
`real_placements` and `placement_prune_base` when relative anchors become real.

Scope: `GK`, `MOD` (the `virtual_placements` field, its accessors, `handle_placeholder_char`'s
lookup), `T/terminal_handler/reset.rs`, `T/terminal_handler/scroll_ops.rs`,
`freminal-common/src/buffer_states/unicode_placeholder.rs` (its `VirtualPlacement` is deleted),
`B/buffer/images.rs` (Buffer methods for virtual placements), and tests.

What: delete `TerminalHandler::virtual_placements`; register, look up and remove virtual
placements through new `Buffer` methods over the active `PlacementStore` (the store's virtual
cap and replace-in-place rules apply). The placeholder lookup uses `PlacementStore::virtual_for`,
so it follows the 136.1 rule now: underline id 0 takes the image's most recent virtual placement,
a non-zero id matches exactly with no fallback to `(id, 0)`; tests pinning the old fallback are
rewritten. Everything else is unchanged; the alternate-screen and RIS clears are the buffer's.

**Done.** `TerminalHandler::virtual_placements` and the common crate's `VirtualPlacement` are gone;
`Buffer::register_virtual_placement`, `virtual_placement_for`, `virtual_placement_on_screen` (the
parked-screen prune needs it), `has_virtual_placements`, `remove_virtual_placements_of_image` and
`remove_all_virtual_placements` front the store. Each handler clear of the virtual map was checked
against a buffer clear of the same store (`?1049`, `?1047`, RIS). No existing test pinned the old
lookup fallback; four tests pin the new rule. Behaviour changes, from the store's rules: unnamed
virtual registrations now coexist (underline id 0 takes the newest), a named re-registration keeps
its instance, and `resolve_kitty_parent_key` with `Q=0` can now pick a named virtual parent
(136.11 replaces that lookup with the 136.1 rule).

#### 136.6 — Row movement: reflow and margin scrolling

Scope: `B/placement_store.rs` (the `RowClip` type and field), `B/buffer/images.rs`,
`B/buffer/resize_and_alt.rs` (reflow), `B/buffer/scroll.rs`, `B/buffer/lines.rs`, struct-literal
sites of `Placement` / `ResolvedPlacement`, and tests.

What (136.1 "Scrolling" and "Reflow", D2 fallback (a), D6):

- `RowClip { top: u32, bottom: u32 }` on `Placement` and `ResolvedPlacement` (default zero); the
  covered rows are `origin + top .. origin + rows - bottom`; a placement whose clip reaches its
  height is deleted.
- Reflow: an absolute origin follows its origin **cell** through `ReflowRemap::map_cell` (row and
  column), replacing 136.4's `map_start`; the size is unchanged (clipped at the right edge when
  drawn). The cell-side "image lines are not rewrapped" special case stays until 136.15 (sixel and
  iTerm2 still draw from cells until then); 136.15 removes it and `OldRowMeta.new_row`.
- Index-up and index-down with margins (LF/IND at the bottom margin, RI at the top margin, SU,
  SD, inside DECSTBM, and inside the DECLRMM columns when set): placements entirely inside the
  page area move by the scroll; one moved wholly outside is deleted; one moved partly outside
  gains a permanent `RowClip`; others are untouched.
- Without margins: scrolling up already moves placements (rows carry `RowNumber`s); scrolling down
  (RI at the top, SD) moves every placement that touches the screen down by the scroll, keeping
  one pushed wholly below the screen (kitty).
- IL and DL never move placements (kitty). The shared row-shift helpers serve both IL/DL and the
  index commands, so the placement move lives in the index-command entry points, not in them.

Tests (`freminal-row-addressing`): narrowing and widening reflow keep the origin on its cell;
eviction at full capacity; ED 3, RIS, other screen; SU/SD/IND/RI with DECSTBM inside, straddling
and outside; a partial move clips and a second scroll clips further; a wholly-out move deletes;
DECLRMM columns (a placement crossing the left margin does not move); IL/DL leave placements; SD
without margins keeps a placement pushed below the screen and LF brings it back.

**Done.** `RowClip` on `Placement`/`ResolvedPlacement`; reflow follows the origin cell
(`map_cell`); placements move in `scroll_region_up_primary`, `scroll_region_down_primary`,
`scroll_region_up_n`/`scroll_region_down_n` (SU/SD), the alternate-screen LF/RI branches and the
autowrap scrolls (which scroll the region exactly as LF at the bottom margin does); IL/DL and the
shared row-shift helpers are not hooked. "Margins active" includes DECLRMM only when its margins
are narrower than the screen. Review fix: full-screen up-scrolls that shift text between fixed
slots (SU, the alternate LF) discard the line leaving the top instead of adding it to the
scrollback, so a placement moved off the top is clipped or removed on both screens (kitty keeps
it, because its SU adds the line to the scrollback; freminal's does not). The primary LF push
path leaves the store untouched (rows carry their numbers).

#### 136.7 — Per-placement size; `c`/`r` aspect derivation

Scope: `B/image_store.rs` (`InlineImage` loses `display_cols`, `display_rows`, `size_mode`;
`ImageSizeMode` gains the one-axis modes), `B/buffer/images.rs` (`PlaceImageRequest` carries the
size), `GK` (`apply_put_display_overrides`, `compute_display_size_from_pixels`, the virtual-size
computation), `graphics_sixel.rs`, `graphics_iterm2.rs`,
`freminal/src/gui/renderer/image_geometry.rs` (the one-axis modes), struct-literal sites (benches,
tests).

What (136.1 "`c`/`r`" binding, `freminal-numeric-conversions` for every pixel computation):

- The size lives on the placement (`PlacementSize`); `a=p` and `a=T` never rewrite the stored
  image; sixel and iTerm2 pass their size in the request. Two placements of one image with
  different sizes coexist.
- `ImageSizeMode` becomes `NativePixels` (neither `c` nor `r`), `ExplicitCells` (both: stretch),
  `ExplicitRows` (only `r`: drawn `r × cell height` tall, width from the source aspect ratio) and
  `ExplicitColumns` (only `c`: mirror).
- Footprint in cells (cursor movement, deletes, damage): from the source rectangle after the crop;
  only `r` → `cols = ceil(r × cell_h × crop_w / crop_h / cell_w)`; only `c` → `rows =
  ceil(c × cell_w × crop_h / crop_w / cell_h)`; neither → `ceil(crop px / cell px)` per axis. The
  `X`/`Y` offset is added to a derived or natural axis before the ceiling, never to an explicit
  `c`/`r` (spec sentence; differs from kitty). Clamps as today.
- A virtual placement's size: each missing axis from `ceil(image px / cell px)` independently,
  ignoring crop and offset (136.1 "Placeholders").
- The renderer draws the one-axis modes at their aspect-correct pixel size anchored at the origin
  cell (the footprint may be a fraction of a cell larger).

Tests: two sizes of one image; `c` only, `r` only, each with a crop and with an offset; a
non-square image's derived axis; re-put changes only its own placement; a virtual placement with
only `c`; the renderer's one-axis quads.

**Done.** `InlineImage` has no size; `PlaceImageRequest.size`; the pure sizing in new
`T/terminal_handler/kitty_placement_size.rs` (`kitty_placement_size`,
`kitty_virtual_placement_size`; u128 saturating arithmetic; cell size held to at least 1) and the
handler's `kitty_display_size`; the renderer draws `ExplicitRows`/`ExplicitColumns` at their
aspect-correct size. Review fixes: `c=0`/`r=0` mean "not specified" (spec default 0), and the
sizing moved out of `GK`. Behaviour change by design: `a=p` without `c`/`r` sizes from its own
crop, offset and the current cell size instead of reusing the transmit-time cell count. New
cleanup: 136.C14.

#### 136.8 — Snapshot placement list and row basis

**Execution order revised by the task lead (2026-12-06), before 136.7.** 136.7 removes the size
from `InlineImage`, which today's per-cell renderer path needs (`vertex.rs` reads
`display_cols`/`display_rows` for UVs), so it runs after the GUI switch. Placeholders and
virtual-parent relatives exist only as cells (or snapshot-time injection) until 136.12 and
136.11, so the GUI switches to the list only once they are list entries. Order from here:
136.8, 136.11, 136.12 (a then b), 136.9, 136.7, 136.10, 136.13, 136.14, 136.15, 136.16 onward. The
per-cell vector stays in the snapshot, unchanged, until 136.9. 136.C7 (the `frames` deep clone)
moves to 136.18: fixing it changes the GUI's image-map type and the image store's ownership,
which is its own change with its own measurement.

Scope: `B/buffer/flatten.rs` (`RowRenderBasis`, the merge cache), `B/buffer/images.rs`
(a generation-cached resolved list), `B/buffer/scroll.rs` (`has_visible_images`),
`T/interface.rs` (`build_snapshot`, `collect_visible_images`), `T/snapshot.rs`, `MOD` (the
handler pass-throughs), and tests.

What:

- `TerminalSnapshot::image_placements: Arc<[ResolvedPlacement]>`: the active store's resolved
  placements whose covered rows intersect the extended window (`window_extra_rows` included),
  creation order, cached behind `(PlacementsGeneration, window start RowNumber, window rows)`.
  Relative-to-virtual anchors resolve to nothing for now (136.11 supplies their origins).
- `snapshot.images` holds every image referenced by a visible cell **or** a list entry.
- The row basis: `RowRenderBasis` gains the per-row placement marks `(instance, revision,
  origin_row, origin_col, size, clip)` of every list entry covering the row (its covered rows,
  plus one row below when a `Y` sub-cell offset is set), computed per merge from the cached list,
  never stored in the per-row cache. A `PlacementsGeneration` change since the last merge makes
  the visible window dirty, so a placement-only change re-runs the merge and bumps exactly the
  rows whose marks changed. `debug_verify_epochs` covers the new component.
- 136.C2: the image gate covers the extended window.

Tests: list contents with scrollback, extra rows, both screens; a cache hit when nothing changed;
an epoch bump on every covered row (old and new) for a placement-only change (move by a margin
scroll, z, crop, clip, delete), with no bump for other rows; an image visible only in the extra
rows reaches the snapshot. Benchmark: none here (the gate is 136.20).

**Done.** `TerminalSnapshot::image_placements` (cached in the emulator behind generation, window
start and window rows, like the command blocks; the resolved list is computed uncached by the
buffer, only when the store is non-empty); `snapshot.images` includes listed images; the row
basis compares per-row placement marks, held in the merge cache. A generation change makes the
window dirty, disables the no-op fast path and forces `carried_prefix` to 0 so reused-prefix rows
are compared. One helper (`resolved_touched_rows`: covered rows after the clip, plus the spill row
for a `Y` offset) defines a placement's extent for both the list and the marks (review fix: they
first disagreed on the spill row). 136.C2 closed (`has_visible_images` takes `extra_rows`). The
tests fail with each mechanism disabled.

#### 136.9 — GUI: placement list, three layers, keying

Scope: `freminal/src/gui/renderer/vertex.rs` (`build_image_verts`), `gpu.rs` (draw passes,
`FrameDrawInputs`, `CursorOnlyDrawInputs`, `image_textures`), `headless.rs`,
`freminal/src/gui/terminal/widget.rs` (call sites, row translation, `snap_images`),
`freminal/src/gui/view_state.rs` (animation clocks), `freminal/benches/render_loop_bench.rs`
(`build_image_verts` input), `T/snapshot.rs` (delete `visible_image_placements`), and tests.

What: `build_image_verts(&[SnapshotPlacement], images, row_map, …)` emits one quad per entry
into three draw-order ranges, sorted `(z, image_id, instance)`; quads translate through the
same snapshot-to-screen row map as text (136.C1). The draw order in "Design" in both paths.
Texture cache and animation clocks keyed by `(BufferType, image id)` (135.C1), read from a
new `TerminalSnapshot::active_screen: BufferType` that replaces `is_alternate_screen` and its
readers (136.C10; scope extends to those reader files). The
`build_image_verts` bench keeps its 8 × 4 × 4 workload in the new shape.

Tests: draw order per layer (recording harness call order); equal-z tie by id; row
translation under folds and extra rows; a screen switch between same-id animated images keeps
each clock; pixel-harness tests for an image under text, under backgrounds and over text.
Verification adds `cargo xtask check-gl-pixel`.

**Split by the task lead (2026-12-07), before implementation**, into three commits, each green:

- **136.9a — Geometry from the lists.** `build_image_verts` reads `image_placements` and
  `image_placeholder_runs` instead of the per-cell vector; the per-cell vector, its buffer
  rasterization, `has_visible_images`' cell scan where nothing else needs it, and
  `inject_virtual_parent_relatives` are deleted (136.C9). Quads keep today's single pass after the
  glyphs. Geometry per entry: origin cell to pixels through the GUI's snapshot-to-screen row
  mapping (136.C1); an explicit size fills `cols × rows` cells, a native size draws the source
  rectangle at its pixel size; `RowClip` cuts its rows from the top and bottom (UVs cut in
  proportion); `subcell_offset` translates; every quad is clipped on the CPU to the pane's cell
  grid (UVs adjusted), since a quad may reach past the grid's right or bottom edge. Runs: the
  contain fit of the image in the virtual rectangle (`virtual_size` cells), centred, and the run's
  tile slice of it (136.12 design). Sort key `(z, image_id, instance)`, runs at `z = -1`. The two
  benches move to the new inputs (the `build_image_verts` workload stays 8 placements of 4 × 4
  cells; the buffer_benches helper counts list entries).
- **136.9b — Three passes.** `ImageDrawEntry` carries its `ImageLayer`; the draw order is
  partitioned by layer; `draw_images` draws one range; both draw paths draw the three ranges at
  the "Design" positions. Headless and the pixel harness gain enough image support for one image
  quad; pixel tests for an image under backgrounds, under text and over text; recording-harness
  call-order tests.
- **136.9c — Screen keying.** `TerminalSnapshot::active_screen: BufferType` replaces
  `is_alternate_screen` and its readers (136.C10); the texture cache and the animation clocks are
  keyed by `(BufferType, image id)` (135.C1), with the screen-switch test.

**136.9a done.** New `freminal/src/gui/renderer/image_geometry.rs` (`build_image_verts` over an
`ImageVertsInput` of the two lists, the images, `ScreenRows` and a `CellGrid`; 33 geometry tests);
the row mapping is `FoldLayout`'s, exposed as `snapshot_to_screen` (signed, so a placement starting
above the window is positioned and clipped). Native size draws the source rectangle at its pixel
size as before; a `RowClip` cuts 1:1. A placement split by a fold draws only the contiguous part
from its first shown row (documented limitation; pinned). Deleted: the per-cell vector, the buffer
raster, `has_visible_images` (the image map comes from the lists), `inject_virtual_parent_relatives`
(136.C9) and `signed_cell_offset`. Text over a kitty image no longer hides it on screen (the stamps
no longer feed rendering). One draw call per placeholder run. 136.C1, 136.C9 closed.

**136.9b done.** `ImageDrawEntry.layer` and `ImageLayerRanges` (the sorted order is already
partitioned, since layers are monotonic in z); `draw_images` draws one `ImagePass`; a new
`draw_pane_layers` holds the layer sequence once for both the full and the cursor-only paths
(base fill, background image, below-background images, cell backgrounds, below-text images,
decorations, glyphs, above-text images). Headless gained `SyntheticImage` (solid-colour 1×1
textures through the real `build_image_verts`); call-order tests and pixel tests for each layer
(run with `nix develop .#gl-pixel --command bash -c 'FREMINAL_REQUIRE_GL=1 xvfb-run -a cargo test
-p freminal --features gl-pixel pixel_harness'`, 41 passed); a mutation drawing below-text images
before the backgrounds fails five of them.

**136.9c done.** `TerminalSnapshot::active_screen: BufferType` replaces `is_alternate_screen`
(readers updated; `BufferType` now derives `Hash`); one `ImageKey { screen, id }` keys the texture
cache, the animation clocks and the pixel-pointer map. A screen switch drops the other screen's
textures and clocks (the cache holds one screen's at a time), uploads the same id afresh, starts
a fresh clock, and still fires `image_pixels_changed`. The emulator's private
`previous_was_alternate` became `previous_screen: BufferType`. 135.C1 and 136.C10 closed.

#### 136.10 — Cursor after a placement; room below

Scope: `B/buffer/images.rs` (`park_cursor_below_image`, room-making), `GK` (`C=1`),
`graphics_sixel.rs` / `graphics_iterm2.rs` only if D5 applies to them (136.1 states whether
it does), and tests.

What: D5's rule; room is made by scrolling the scroll region (DECSTBM-aware) by the overflow
(131.C5). The `Inline` mid-screen pre-clear (B1's sibling) is gone here for placement; any
remaining pre-clear call is deleted.

Tests (rewritten): `place_image_moves_cursor_below_image`,
`place_image_at_buffer_tail_leaves_blank_row_so_next_text_write_does_not_destroy_it`,
`place_image_scrolls_when_image_exceeds_visible_area`, `image_alt_screen_tests.rs`; new: inside
DECSTBM margins, at the right edge, `C=1`.

**Parameters (task lead, before implementation; 136.1 "Cursor" and D5 binding).**

- Kitty only. D5 is the kitty spec's rule; sixel and iTerm2 keep today's cursor rule (column 0 of
  the row below the image), which their own protocols define (136.1 did not find them in scope of
  D5).
- Kitty, `C=0`, not relative: the cursor goes to `x = origin_col + cols`, `y = origin_row + rows`
  (footprint cells). If `x` is past the last column, `x = 0` on that row. If `y` lies below the
  bottom margin and the cursor started inside the scroll region, the region scrolls up by the
  overshoot first (placements move per 136.6) and the cursor ends on the bottom margin; if the
  cursor started outside the region (or there are no margins), the screen scrolls (line feeds at
  the bottom of the screen: scrollback on the primary, discarded rows on the alternate) and the
  cursor ends on the last row. Room is made before the image is stamped, so the placement is
  recorded at its final row.
- No pre-clear outside the new image's own rectangle, for any protocol (the "every row below"
  clear is deleted). Inside its rectangle a kitty image removes nothing; a sixel or iTerm2 image
  deletes the sixel or iTerm2 placements whose cells it overwrites, whole (the D1 policy, as
  today inside the rectangle).

**Done.** `PlacementCursor { AfterRectangle, BelowImage, Unmoved, RestoreAfterPlacing }` passed to
`Buffer::place_image_with_cursor` (`place_image` keeps meaning `BelowImage`; a request field would
have touched the benches and ten out-of-scope test files). Kitty `C=0` uses the spec rule with
room made before stamping (region scroll through the SU path when the cursor started inside a
narrowed region, ending on the bottom margin; otherwise line-feed growth); kitty `C=1` makes no
room at all (review fix: kitty scrolls only as a result of moving the cursor), the placement is
recorded at the cursor row with its full size and clipped when drawn; iTerm2 `doNotMoveCursor`
keeps today's flow (`RestoreAfterPlacing`); sixel keeps `BelowImage`. The "every row below" clear
is gone; a sixel or iTerm2 image deletes the sixel or iTerm2 placements it overlaps, whole (a
partly overwritten sixel is now deleted whole: one test rewritten). 131.C5 closed.

#### 136.11 — Relative placements follow their parent

Scope: `GK` (`handle_kitty_relative_placement` and helpers, the `real_placements` users),
`B/placement_store.rs`, `B/buffer/images.rs` (`place_image_at` callers), `MOD`
(`real_placements`, `placement_prune_base`, `RealPlacement` and
`inject_virtual_parent_relatives` deleted), `T/terminal_handler/reset.rs`, and tests.

What: children are `RelativeToPlacement` / `RelativeToVirtual` anchors resolved at flatten
time, so they follow a moved or re-put parent; re-putting a child replaces it (no stale
cells); validation order per 136.1 (`EINVAL` for `U=1` with `P`, `ENOENT`, `ENOPARENT`,
then `EINVAL` for a self-parent (135.C30), `ECYCLE`, `ETOODEEP`); `Q=0` resolves deterministically per 136.1 (136.C4); a
virtual parent's position follows 136.1 item 8.

Tests: parent moved, re-put, scrolled, reflowed; child re-put; self-parent `EINVAL`; chain of
8 and 9; virtual parent partly scrolled off.

**Parameters (task lead, before implementation).** The GUI still draws from cells until 136.9,
so the cell side stays in step: a child is still stamped once at its position at creation (and
its old cells are cleared when it is re-put or its parent's removal cascades to it), while the
store holds the real anchor. `inject_virtual_parent_relatives` stays for the per-cell vector
until 136.9 deletes that vector, rewritten to read the store's `RelativeToVirtual` placements
(136.C9 closes in 136.9). A virtual parent's origin comes, until 136.12, from the image cells in
the window carrying the parent's image id (and placement id when non-zero), minimum row and
minimum column, through one buffer resolution function shared by the snapshot list and the row
basis. `Q` absent or 0 names the parent image's oldest placement or virtual placement (lowest
instance). Cascade-deleting a child no longer goes through the handler: every store removal
returns its cascaded children and the buffer clears their cells. Freeing an image left without
placements after a cascade is 136.13's.

**Done.** The handler's `RealPlacement` bookkeeping (map, prune base, ancestor chain, cascades,
reflow remap, prunes) is deleted; relative children are `RelativeToPlacement` /
`RelativeToVirtual` store anchors inserted through `Buffer::place_relative_image` (validates in
the store, keeps a named key's instance, clears the old cells, stamps once at the resolved
position); every store removal clears the cells of the children it cascaded; one
`Buffer::resolve_placements` serves the snapshot list and the row basis (virtual parents from
window image cells until 136.12). Validation order per 136.1 with a new
`KittyGraphicsError::RelativePlacementSelfParent` (`EINVAL`, approved scope extension); the depth
boundary is unchanged (root plus 8 links accepted, the 9th `ETOODEEP`). A named absolute re-put
also keeps its instance now. `finish_output_batch` became empty and was deleted with its call
(clippy refuses an empty `&mut self` hook). Two cleanup entries: 136.C11, 136.C12.

#### 136.12 — Unicode placeholders as text

**Split by the task lead (2026-12-07), before implementation**, into 136.12a (resolution from text,
transport) and 136.12b (the handler stops stamping; text storage; glyph). Each leaves the suite
green: after 136.12a, placeholder cells are still stamped, so the text resolver finds none and
nothing changes; 136.12b switches the input side.

**Design parameters (binding).** The contain fit and a missing virtual axis need the cell's pixel
size, which only the handler and the GUI know. So the transport carries tiles, not pixel crops:
`PlaceholderRun { image_id, virtual_instance, origin_row: RowNumber, origin_col: u32, len: u32,
tile_row: u32, tile_col: u32, virtual_size: (u32, u32) }` (the virtual placement's columns and rows
as the handler computed them at registration, which already covers a missing `c`/`r` from the
image size and the cell size), in `TerminalSnapshot::image_placeholder_runs: Arc<[PlaceholderRun]>`;
always `BelowText`. The GUI (136.9) computes the contain-fit slice per run. Until 136.9 the
runs are rasterized into the per-cell vector exactly as stamping produced it (tile row and column
per cell, the virtual placement's instance), so the GUI is unchanged. A run is a maximal sequence
of resolved placeholder cells on one row with the same image, virtual placement and tile row and
consecutive tile columns.

Resolution per row (pure, in `freminal-common/src/buffer_states/unicode_placeholder.rs`): a cell
whose cluster starts with U+10EEEE decodes its foreground colour (SGR 30–37 and 90–97 as ids 0–15,
`38;5;N` as N, truecolour as 24 bits, default 0), its underline colour (placement id, same rules),
and its diacritics positionally (row, column, high byte; a mark outside the table leaves only that
slot unknown; marks after the third are ignored). Missing values inherit from the cell immediately
to the left when it is a placeholder, under the spec's three rules; otherwise they start at 0. The
image id is `low 24 bits | (high byte) << 24` (the table index is the value). The virtual placement
is `PlacementStore::virtual_for(image_id, placement_id)`; none draws nothing.

#### 136.12a — Placeholder resolution from text, and its transport

Scope: `freminal-common/src/buffer_states/unicode_placeholder.rs` (the pure row resolver),
`B/placement_store.rs` (`PlaceholderRun`), `B/buffer/flatten.rs` (resolved tiles cached per row in
`RowCacheEntry`; runs and their marks per merge), `B/buffer/images.rs` (runs, virtual-parent origins
from runs, rasterizing runs into the per-cell vector), `B/buffer/scroll.rs`, `T/interface.rs` (the
list caches also invalidate on a merge that produced new row epochs; `snapshot.images` includes run
images), `T/snapshot.rs`, `T/lib.rs` (re-export), and tests.

What: the resolver, runs and marks as above; a row whose tiles change bumps its epoch through the
text, and a virtual placement change bumps the rows of the runs naming it (run marks carry the
virtual instance and size). Virtual-parent origins (136.11) come from the runs: the minimum row and
minimum column over the runs naming the parent (136.C12, with its test).

**Done.** `resolve_placeholder_row` (pure, `freminal-common`): positional marks, a mark outside
the table leaves its slot absent (review fix; it was first taken as a given 0); the spec's three
shapes use its rules, other shapes continue each absent slot from a matching left placeholder
(kitty's per-slot behaviour), else 0. Rows cache their resolved placeholders (`RowCacheEntry`
moved its image data into a boxed `RowGraphics`, so the entry shrank under its size pin);
`Buffer::placeholder_runs_for` is the one builder for the snapshot runs, the run marks, the
virtual-parent origins and the per-cell raster. `store_merge` stops carrying epochs from the first
row whose marks changed (a child above an edited parent placeholder). The snapshot caches key on
the row-epochs `Arc` only while a virtual placement exists. The cell-scan origin fallback stays
until 136.12b. 136.C12 closed. New cleanup: 136.C13.

#### 136.12b — The handler stops stamping placeholders

Scope: `MOD` (`handle_data_with_placeholders`, `handle_placeholder_char`,
`resolve_placeholder_diacritics`, `prev_placeholder` deleted; placeholders take the ordinary text
path), `T/terminal_handler/reset.rs`, `T/terminal_handler/scroll_ops.rs`, `GK` (tests),
`freminal/src/gui/renderer/shaping.rs` or the glyph path (no glyph for U+10EEEE), and tests.

What: U+10EEEE clusters are stored as text with their SGR attributes (wrapping like any text);
a later diacritic attaches (134.C9); deleting or re-transmitting the image leaves the text, and a
new virtual placement shows it again (135.C9); `d=z` never touches them (136.C8); 136.C3 closes.

Tests (rewritten): 134.10's pinning test, `kitty_placeholder_new_row_resets_col` and the handler's
stamping tests (now asserting the snapshot's runs and per-cell vector); new: CR LF and CUP between
placeholders do not inherit; split-chunk diacritic; the 135.C9 verification; pid 0 with a `p=N`
virtual placement; SGR 31 id; an unknown mark in the row slot; a placeholder before its virtual
placement exists shows once it is registered.

**Done.** The handler's placeholder routing, `handle_placeholder_char`,
`resolve_placeholder_diacritics`, `prev_placeholder` and the common crate's unused helpers are
deleted; U+10EEEE clusters take the ordinary text path; the virtual-parent cell-scan fallback is
gone (origins come from runs only); `freminal/src/gui/shaping.rs` shapes a placeholder cell as a
space of its width (background kept). A parent key with placement id 0 now follows the image's
newest virtual placement (the store's rule), so a placeholder naming an unregistered placement id
contributes nothing (one test rewritten for that). `set_image_cell_at` has no production caller
left; it goes with `Cell::image` in 136.15. `d=a` still removes virtual placements until 136.13.
136.C3, 136.C8 (for `d=z`) and 134.C9 closed. Shaping changed: 136.20 adds `shaping_ligatures`
and `shaping_crossframe`, measured against the base worktree.

#### 136.13 — The delete family on the store (Task 135 part B)

Scope: `GK` (`handle_kitty_delete*`, `free_image_if_unreferenced`, cascade helpers),
`B/image_store.rs` (`number_to_id` multimap, 135.C34), `B/placement_store.rs`,
`B/buffer/images.rs`, and tests including `freminal-terminal-emulator/tests/kitty_graphics_conformance.rs`.

What: every `d=` target acts on placements: `a/A` the visible-intersecting non-virtual
placements, leaving virtual placements and relatives of surviving parents; `i/I` with `p`
only that placement, virtual placements only when `p` is absent or matches; `n/N` the newest
image with the number, honouring `p` (135.C34: the newest image that still exists);
positional targets per placement, never virtual; cascades per placement instance and in the
cases 136.1 item 7 fixes for lowercase; uppercase frees data only when no placement
(scrollback included) still references the image. A delete still aborts a partial upload.

Tests (rewritten): `kitty_delete_all_clears_virtual_placements`,
`kitty_delete_by_id_clears_matching_virtual_placements`,
`kitty_delete_by_id_cascades_to_relative_children`,
`kitty_delete_by_number_prunes_virtual_placement`; conformance delete cases for every target.

**Parameters (task lead, before implementation; 136.1 "Deletes" binding).**

- Every target is decided on the store, by geometry, never through cells: an intersection test
  uses a resolved placement's covered rows (after its `RowClip`) and its footprint columns, in
  screen coordinates of the unscrolled window (`x=1,y=1` is the top-left cell). Relative children
  are judged at their resolved position. Placeholder images are not placements: no target removes
  them, and only removing their virtual placement stops them showing.
- `a`/`A`: every non-virtual placement not wholly in the scrollback (last covered row at or after
  the window's first row). `c`/`C`, `p`/`P`, `q`/`Q` (with `z`), `x`/`X`, `y`/`Y`: the non-virtual
  placements intersecting the cursor cell, cell, cell with z, column, row. `z`/`Z`: the non-virtual
  placements with that z. `i`/`I`: with a non-zero `p`, that placement (real or virtual); without,
  every placement of the image, virtual included. `n`/`N`: the same, for the newest image that
  still exists with number `I` (135.C34: the store keeps every image's number; "newest" is
  resolved at lookup). `r`/`R`: every placement, virtual included, of every image with id in
  `[x, y]`.
- Removal cascades to relative children in every case (the store does this); the cells of every
  removed placement are cleared while kitty cells are still stamped (136.14 removes them).
- Image data afterwards, for every image that lost a placement (cascaded children's images
  included): uppercase frees it when it has no placement left (real or virtual); lowercase frees it
  only when it has no placement left **and** the client cannot name it (no `i`, no `I`: an id from
  the terminal's own counter); an image whose last placement went through a cascade is freed in
  either case (spec: "If the image that the relative placement is a placement of, has no more
  placements, the image is deleted as well"). `i`/`I`/`n`/`N`/`r`/`R` without `p` on an image that
  already has no placement: uppercase frees it.
- The cell-driven `clear_image_placements_*` helpers that only kitty deletes used are deleted; the
  ones the sixel/iTerm2 sweep still needs stay. Freeing on eviction and on ED 2 / ED 3 is 136.14's.

**Done.** `Buffer::remove_placements_matching(PlacementSelector, VirtualPolicy)` (types in
`placement_store.rs`; geometric selectors use resolved placements and never match virtual ones;
the result marks each removal `Selected` or `Cascaded`); kitty numbers kept per image with a
store-wide creation order (client ids are reused, so the id is not creation order), so the newest
existing image wins (135.C34 closed); `settle_deleted_images` applies the freeing rules. Ten
kitty-only cell helpers and `free_image_if_unreferenced` deleted; tests in `buffer/mod.rs` and
`compression.rs` moved to selectors (approved). Review fix: re-transmit runs cascaded children's
images through the same freeing (136.1 binds over "as before"). Accepted as implemented: a
`d=I,i=N,p=P` matching nothing does not free N; `d=a`/`d=p` still select sixel and iTerm2
placements; row targets may match a placement pushed below the screen. 18 conformance cases.
Task 135 part B complete. `clear_all_image_placements` has no production caller left: 136.15
deletes it with the cell model.

#### 136.14 — Stop stamping kitty cells; text and erase leave graphics

Scope: `B/buffer/images.rs`, `B/buffer/mod.rs` (insert paths), `B/buffer/erase.rs`,
`B/buffer/lines.rs`, `B/buffer/scroll.rs`, `B/buffer/flatten.rs` (cell images leave the basis),
`GK`, and tests.

What: kitty placements live only in the store. Text, EL, ED 0/1, ECH, ICH, DCH, IL, DL never
remove them; ED 2 removes visible placements per 136.1 item 3. The kitty arms of
`clear_image_*`, the text-over-image sweep and the `place_image` pre-clear are deleted for
kitty.

Tests (rewritten): the kitty cases in `image_cell_trim_tests.rs`, `erase_bce_tests.rs`, the
`mod.rs` kitty erase tests; new: text over an image (image survives, text drawn per layer),
each erase command, ED 2.

**Parameters (task lead, before implementation; 136.1 "Erase and reset" and "Scrolling" binding).**
Kitty placements (absolute and relative) stamp no cells; the kitty arms of the sweep and of the
place functions go (sixel and iTerm2 keep cells until 136.15). ED 2 removes the non-virtual
placements not wholly in the scrollback (as since 136.4), ED 3 every non-virtual placement; both
then free every image of that screen's store with no placement left (real or virtual), client
ids and never-placed images included. A placement removed by eviction or by a margin scroll frees
its image when the image has no placement left and the client cannot name it (an id from the
terminal's counter). DECALN, text and the other erases do nothing to placements.

**Done.** Kitty puts (absolute, fixed origin, relative) record in the store only; the kitty arms of
the sweep, the insert paths, ICH/DCH and the DECLRMM scrolls are gone; ED 2 and ED 3 free every
kitty image left with no placement (ED 3 now also acts on the alternate screen, as kitty's does);
eviction and margin-scroll removals free an unnameable kitty image left with no placement.
Transitional, until sixel and iTerm2 leave the cells in 136.15 (accepted): those freeing rules
and ED 3's placement removal apply to kitty placements only, and sixel/iTerm2 images still go
through the cell-scan release (IL/DL move sixel cells but not their placements, so freeing on a
stale placement would drop a sixel still on screen).

#### 136.15 — Sixel and iTerm2 on the store; delete `Cell::image`

Scope (D1 (a)): `B/cell.rs`, `B/row.rs`, `B/compact_row.rs` (size pin 72 → 64),
`B/buffer/*` image paths, `B/image_store.rs` (`retain_referenced`, horizons, cell-owned
release), `graphics_sixel.rs`, `graphics_iterm2.rs`, benches and tests with struct literals.

What: sixel and iTerm2 placements in the store with the per-protocol policy (text or an erase
over any covered cell deletes the whole placement and frees its data); `Cell::image`,
`image_cell_count`, the sweep helpers and the image-row compaction opt-out are deleted, as are reflow's
"image lines are not rewrapped" special case and `OldRowMeta.new_row` (136.6). If D1
is (b), this subtask is replaced by keeping the cell path for sixel and iTerm2 only.

Also (from 136.13 and 136.14): delete `clear_all_image_placements`, `attach.rs`'s now-always-zero
image count in `clear_images_for_attach`, `Row::count_image_cells_in_range`, the unreachable
`restamp_image_horizons` DECLRMM path and `set_image_cell_at` (test users moved); switch the
`attach_cells.rs` and `resize_and_insert_tests` fixtures off hand-stamped kitty cells; make the
136.14 freeing rules (eviction, margin scroll, ED 2, ED 3) uniform across protocols; and decide
IL/DL for sixel/iTerm2 placements (decided below).

Tests (rewritten): the sixel tests in `B/buffer/mod.rs`, `eviction.rs`,
`image_cell_trim_tests.rs`, `image_fixed_origin_tests.rs`, `attach_cells.rs:369`,
`row.rs` image tests. Benchmark spot check: `bench_lf_eviction_at_capacity`, `buffer_insert_*`.

**Split and parameters (task lead, 2026-12-07, before implementation).** Two commits, each green.

- **136.15a — Sixel and iTerm2 behaviour on the store.** They stop stamping cells; every
  behaviour that read their cells reads their placements instead, keeping today's observable rules
  (D1): a text write (including a widening attach), ED 0, ED 1, EL, ECH, ICH and DCH whose cell
  range touches a cell a sixel or iTerm2 placement covers delete that placement whole (same ranges
  as today's sweep); IL and DL move a sixel or iTerm2 placement that lies wholly inside the shifted
  rows with the text (their cells moved with IL/DL), and delete one that crosses the shifted
  range's edge or is pushed out of the region (a placement cannot be torn, as cells were); a
  DECLRMM-confined scroll deletes those intersecting its column band (as today's sweep); index
  scrolls use the 136.6 rule for every protocol; reflow follows the origin cell for every protocol
  (the "image lines are not rewrapped" special case and `OldRowMeta.new_row` go); eviction, margin
  scroll, ED 2 and ED 3 freeing become uniform (an image with no placement left is freed when
  unnameable; ED 2/ED 3 free every placement-less image). `ImageStore`'s stamp horizons,
  `retain_referenced`, `remove_cell_owned` and the cell-owned release go; quota eviction's "placed"
  tier comes from the placement store.
- **136.15b — Delete `Cell::image`.** `Cell::image`, `image_cell_count`, the sweep helpers, the
  image-row compaction opt-out, the row-basis cell-image component, `set_image_cell_at`,
  `clear_all_image_placements`, `Row::count_image_cells_in_range`, the attach image clearing and the
  unreachable horizon restamp are deleted; fixtures move to placements; `size_of::<Cell>()` pinned
  at its new value (64 expected).

**136.15a done.** No production path sets `Cell::image`; sixel and iTerm2 behaviour reads their
placements (overwrite ranges as today's sweep; IL/DL move wholly-inside placements and delete
crossing or pushed-out ones; the DECLRMM sweep is now a true column band on every row; DECALN and
the recycled-row wipe delete the sixel/iTerm2 placements they overwrite; a width change deletes a
sixel/iTerm2 placement left wholly past the new width, as its data was freed before). Reflow's
image-line special case and `OldRowMeta.new_row` are gone. `ImageStore` lost its stamp horizons,
`retain_referenced`, `remove_cell_owned` and `protocol_retained`; quota eviction's "placed" tier
comes from the placement store (a snapshot refreshed by generation in `Buffer::insert_image`).
Freeing is uniform across protocols. Review fixes: sixel/iTerm2 puts still blank their cells with
the current format tag (pinned), and the store counts non-kitty placements (`cell_owned_len`) so
text and erase paths skip the store when there are none. `buffer_row_bench.rs`'s image-scenario
assertion now checks placements (the base side of 136.20 carries the same edit). Left for 136.15b:
`insert_protocol_retained` (now identical to `insert`), the kitty handler inserting through
`Buffer::insert_image` (so its quota tier is current), a plain `Row::set_blank_cell` replacing the
throwaway-placement probe in `blank_covered_cells`, and stale `row.rs` comments.

**136.15b done.** `Cell::image` and its accessors, `ImagePlacement` (and its re-export),
`image_cell_count`, `has_any_image_cell`, `set_image_cell_at`, `Row::set_image_cell` and the
image-cell counters, `clear_image_placements_by_id`, `clear_all_image_placements`, the compaction
opt-out (`CompactRow::from_row` now returns `Self`), the row-basis cell-image component and
`RowGraphics::images`, attach's image clearing, and `insert_protocol_retained` are deleted;
`Row::set_blank_cell` serves `blank_covered_cells`; the kitty handler inserts through
`Buffer::insert_image`. `size_of::<Cell>()` is pinned at 64 (was 72). Outside the listed scope,
mechanical: `buffer_row_bench.rs` (two `.expect(...)` calls on `CompactRow::from_row` dropped:
an API change, so the base side of 136.20 keeps its own `.expect`) and
`fuzz/fuzz_targets/compact_row.rs` (same signature change; `fuzz-replay` passes).

#### 136.16 — B9

Scope (D4 as revised): `freminal/src/gui/renderer/gpu.rs` (base fill), `bg_inst.frag` (opacity applies to default backgrounds only), `vertex.rs` (background
instances), `pixel_harness.rs` (`translucent_base_fill_pixel_tests`), and tests.

What (D4 as revised): at `background_opacity < 1` only default-background cells are
translucent; every explicit (non-default) background is drawn opaque, under DECSCNM and under an
OSC 11 override too; the base fill is drawn only under default-background cells and outside the
grid, so nothing composites twice. The B9 characterisation test is rewritten to the corrected value.
Verification adds `cargo xtask check-gl-pixel`; `instanced_bg*` within the 5% gate.

**Done.** A cell whose effective background (after SGR 7 and DECSCNM) is the pane's default
background stays translucent; every other background is opaque at any opacity, under DECSCNM and
an OSC 11 override too (the sign of the instance alpha marks the translucent ones; no extra draw
or allocation). The base fill is unchanged (an opaque cell over it reads back its own colour).
Review fix: the double-reversed cell under DECSCNM below full opacity is drawn opaque (it is not
the pane's default while DECSCNM is set); the skip rule became its own
`skipped_background_color`. B9 characterisation test rewritten to the corrected value; 43 pixel
tests pass. Follow-ups: 136.C15; `DESIGN_DECISIONS.md` still describes opacity as one uniform on
every background (136.21).

#### 136.17 — Feature-query table re-audit

Scope: `freminal-common/src/buffer_states/kitty_graphics.rs` (`feature_query_value`),
`freminal-terminal-emulator/tests/kitty_feature_query.rs`, the conformance suite.

What: report `z` (signed) for `e=p` and `e=T`; re-audit `c`/`r`, `U=1`, `P`/`Q`/`H`/`V`
against the delivered behaviour (135.14 ruling) and record the table here.

**Done.** `z` (signed, non-zero) is reported for `e=p` and `e=T`; the audit confirmed every other
placement key reported since 135.14 is now delivered (`c`/`r` with aspect derivation and `c=0`/`r=0`
as absent, `U=1` placeholders, `P`/`Q`/`H`/`V` following, crop, sub-cell offset, `C=1`, `p`), so the
135.14 table's "never `z`" and its listed gaps are superseded. The reply stays per action, not per
key combination: a `U=1` query that also sends `z` reports it, although placeholder images always
use the below-text layer (as 135.14 already did for crop and offset with `U=1`); 136.21 documents
this.

#### 136.18 — Cleanup entries

Scope: per entry (136.C5, 136.C7, 136.C13, 136.C14, 136.C15; 136.C11 withdrawn).

**Done.** 136.C5, 136.C13, 136.C15, 136.C7 with 136.C14 each in its own commit; 136.C11 withdrawn
(the remap is kept for 136.C16, scheduled to Task 159).

#### 136.19 — Fuzz coverage

Scope: `fuzz/` (dictionary or seeds for `terminal_state` only), `fuzz/regressions/` for any
finding.

What: seeds exercising placement, relative, placeholder and delete paths; a 300 s
`terminal_state` run and `fuzz-replay`. Each finding is a cleanup entry with its reproducer.
Verification: `nix develop .#fuzz --command cargo xtask fuzz-replay`.

**Done.** 17 `terminal_state` seeds and 7 `kitty_graphics_parse` seeds covering every placement key
and z layer, `C=1` and margins (DECSTBM, DECLRMM), relative chains/cycles/self-parent, virtual
placements and placeholder text (diacritics, colours, wraps, CR LF), every `d=` target in both
cases, re-transmit, the erase and scroll commands with placements, eviction, the alternate screen
and RIS, tiny terminals; 19 kitty tokens added to `fuzz/dict/ansi.dict`. `fuzz-replay` passes; a
300 s `terminal_state` run (58,433 execs, coverage 13,119 to 18,009 edges) found nothing.

#### 136.20 — After-capture and comparison

Scope: none edited except this plan section.

What: every `before_136` group re-run on a quiet machine (the task lead reports "ready for
capture" and waits for the orchestrator's go); table with means and 95% CIs, verdicts per the
136.2 gate (5%, confirmed on a re-run). Over the gate is a stop.

**Method note (orchestrator, 2026-12-07).** Task 137 (`039efb19` on `task-137`) changed
`bench_build_snapshot`'s seven `iter_batched` ids to `BatchSize::PerIteration` with
`sample_size(100)` and a 5 s measurement time, because the batched form drifted 12–24% per sample.
Every image-bearing snapshot comparison here uses the same method on both sides: the
`before_136` numbers for those groups are re-measured from a base worktree (`2eb2e1da`) carrying
the same bench code as HEAD, not taken from the 136.2 table.
Groups absent from `before_136` whose code changed in this task (`shaping_ligatures`,
`shaping_crossframe`, from 136.12b's placeholder shaping) are measured against that base worktree
too.

**Capture (2026-12-07, 08:18–08:44).** Orchestrator GO with Tasks 137 and 158 idle. Driver
`target/bench136/capture136.py`: for each of 26 group filters, base (worktree
`freminal-136-base` at `2eb2e1da`, bench-only edits: the 136.2 groups and `039efb19`) then HEAD
(`02a4432f` plus the same `039efb19` hunks, uncommitted and dropped afterwards), each run preceded
by the CPU quiet test (90 of 90 passed first time: PSI `some avg10` < 2.00, `vmstat` idle ≥ 90%);
every group with a row beyond 5% got a second interleaved pair. `systemd-inhibit` was refused
(it now needs interactive authentication), so the run had no sleep inhibitor. The `build_image_verts`
and `image_animation_tick` inputs differ only by API (per-cell vector and plain images on base;
the placement list and `Arc` images on HEAD), same workload.

**Verdict: 12 rows over the 5% gate on both passes. Stopped and reported** (options: trim, re-measure,
report; the user decides). Three more rows passed once and failed once
(`bench_build_snapshot/build_snapshot_80x24_dirty_cjk` +2.3%/+5.8%,
`.../dirty_combining` +3.5%/+7.5%, `shaping_ligatures/shape_visible_partial_dirty_200x50`
−0.3%/+15.8%). Large improvements: `build_image_verts` −83%, `bench_build_snapshot_images` −49% to
−77%, `bench_lf_heavy` −49%, `bench_erase_display*` −18% to −30%, `bench_kitty_place` −17% to
−23%, text insert and `handle_incoming_data` −7% to −18%, `render_terminal_text` −9% to −13%.

| Benchmark                                                                         | Base mean [95% CI]         | HEAD mean [95% CI]         | Δ       | Re-run Δ | Gate          |
| --------------------------------------------------------------------------------- | -------------------------- | -------------------------- | ------- | -------- | ------------- |
| `bench_build_snapshot_images/clean/0`                                             | 126 ns [126 ns, 126 ns]    | 135 ns [135 ns, 136 ns]    | +7.29%  | +7.68%   | OVER          |
| `bench_build_snapshot_images/text_change/0`                                       | 1.11 µs [1.1 µs, 1.11 µs]  | 1.06 µs [1.05 µs, 1.06 µs] | -4.62%  | -5.97%   |               |
| `bench_build_snapshot_images/clean/8`                                             | 720 ns [714 ns, 726 ns]    | 215 ns [214 ns, 216 ns]    | -70.11% | -70.91%  |               |
| `bench_build_snapshot_images/text_change/8`                                       | 4.79 µs [4.78 µs, 4.79 µs] | 1.43 µs [1.42 µs, 1.43 µs] | -70.22% | -70.85%  |               |
| `bench_build_snapshot_images/clean/64`                                            | 2.57 µs [2.56 µs, 2.57 µs] | 582 ns [579 ns, 584 ns]    | -77.34% | -77.05%  |               |
| `bench_build_snapshot_images/text_change/64`                                      | 6.01 µs [6 µs, 6.01 µs]    | 2.96 µs [2.96 µs, 2.97 µs] | -50.73% | -50.99%  |               |
| `bench_build_snapshot_images/placeholder/1x10x5`                                  | 5.23 µs [5.22 µs, 5.24 µs] | 2.67 µs [2.65 µs, 2.68 µs] | -49.02% | -48.82%  |               |
| `bench_kitty_place/p0`                                                            | 37.5 µs [37 µs, 37.8 µs]   | 31 µs [29.9 µs, 31.6 µs]   | -17.17% | -20.07%  |               |
| `bench_kitty_place/pN`                                                            | 48.3 µs [47.7 µs, 48.8 µs] | 37.5 µs [36.4 µs, 38.5 µs] | -22.53% | -19.92%  |               |
| `bench_insert_text_over_images/full_screen_8_placements`                          | 60.3 µs [57.5 µs, 61.8 µs] | 66.5 µs [64 µs, 67.8 µs]   | +10.32% | +8.76%   | OVER          |
| `bench_build_snapshot/build_snapshot_80x24_dirty`                                 | 12.1 µs [12.1 µs, 12.1 µs] | 14.2 µs [14.2 µs, 14.3 µs] | +17.71% | +17.59%  | OVER          |
| `bench_build_snapshot/build_snapshot_80x24_clean`                                 | 126 ns [126 ns, 126 ns]    | 134 ns [134 ns, 134 ns]    | +6.00%  | +6.49%   | OVER          |
| `bench_build_snapshot/build_snapshot_80x24_partial_dirty`                         | 5.68 µs [5.63 µs, 5.73 µs] | 5.45 µs [5.45 µs, 5.46 µs] | -4.00%  | -2.08%   |               |
| `bench_build_snapshot/build_snapshot_80x24_dirty_cjk`                             | 11 µs [10.9 µs, 11 µs]     | 11.2 µs [11.2 µs, 11.2 µs] | +2.28%  | +5.75%   |               |
| `bench_build_snapshot/build_snapshot_80x24_dirty_combining`                       | 8.84 µs [8.82 µs, 8.85 µs] | 9.15 µs [9.12 µs, 9.18 µs] | +3.54%  | +7.48%   |               |
| `bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags`                 | 8.95 µs [8.93 µs, 8.96 µs] | 9.56 µs [9.54 µs, 9.58 µs] | +6.92%  | -3.24%   | not confirmed |
| `bench_build_snapshot/build_snapshot_80x24_dirty_mixed`                           | 13.4 µs [13.4 µs, 13.4 µs] | 14.8 µs [14.6 µs, 15 µs]   | +10.05% | +13.19%  | OVER          |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty`              | 3.96 ms [3.93 ms, 4.04 ms] | 6.07 ms [5.99 ms, 6.18 ms] | +53.22% | +52.79%  | OVER          |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean`              | 126 ns [125 ns, 127 ns]    | 135 ns [134 ns, 135 ns]    | +6.92%  | +5.10%   | OVER          |
| `bench_parse_plain_text/parser_push/4096`                                         | 17.6 µs [17.4 µs, 17.7 µs] | 18.1 µs [18 µs, 18.3 µs]   | +2.68%  |          |               |
| `bench_parse_plain_text/parser_push_cjk/3960`                                     | 17.5 µs [17.5 µs, 17.6 µs] | 17.6 µs [17.5 µs, 17.7 µs] | +0.28%  |          |               |
| `bench_parse_plain_text/parser_push_combining/4028`                               | 20 µs [19.7 µs, 20.2 µs]   | 20.2 µs [20.1 µs, 20.3 µs] | +1.01%  |          |               |
| `bench_parse_plain_text/parser_push_emoji_zwj_flags/4050`                         | 20.1 µs [20 µs, 20.2 µs]   | 20 µs [20 µs, 20.1 µs]     | -0.20%  |          |               |
| `bench_parse_plain_text/parser_push_mixed/3920`                                   | 18.4 µs [18.3 µs, 18.4 µs] | 19.1 µs [18.8 µs, 19.2 µs] | +3.85%  |          |               |
| `bench_parse_kitty_apc_chunks/parser_push/65904`                                  | 326 µs [326 µs, 327 µs]    | 326 µs [326 µs, 327 µs]    | -0.05%  |          |               |
| `bench_handle_incoming_data/handle_incoming_data_4096`                            | 102 µs [101 µs, 103 µs]    | 92.6 µs [92.1 µs, 93 µs]   | -9.11%  | -11.87%  |               |
| `bench_handle_incoming_data/handle_incoming_data_cjk/3960`                        | 144 µs [144 µs, 145 µs]    | 128 µs [128 µs, 129 µs]    | -11.06% | -10.64%  |               |
| `bench_handle_incoming_data/handle_incoming_data_combining/4028`                  | 164 µs [164 µs, 164 µs]    | 150 µs [150 µs, 151 µs]    | -8.28%  | -8.30%   |               |
| `bench_handle_incoming_data/handle_incoming_data_emoji_zwj_flags/4050`            | 133 µs [133 µs, 134 µs]    | 119 µs [119 µs, 120 µs]    | -10.37% | -11.15%  |               |
| `bench_handle_incoming_data/handle_incoming_data_mixed/3920`                      | 134 µs [133 µs, 134 µs]    | 124 µs [124 µs, 125 µs]    | -7.16%  | -7.97%   |               |
| `bench_sustained_output_at_capacity/seq_200_burst`                                | 24.8 µs [24.8 µs, 24.8 µs] | 25.1 µs [25.1 µs, 25.2 µs] | +1.35%  |          |               |
| `bench_alt_screen_transition_e2e/enter_alt_80x24`                                 | 3.06 µs [2.97 µs, 3.1 µs]  | 2.95 µs [2.68 µs, 3.09 µs] | -3.60%  |          |               |
| `bench_alt_screen_transition_e2e/leave_alt_to_primary_80x24`                      | 1.25 µs [1.18 µs, 1.28 µs] | 1.21 µs [1.14 µs, 1.23 µs] | -3.50%  |          |               |
| `bench_alt_screen_transition_e2e/alt_roundtrip_80x24`                             | 3.81 µs [3.69 µs, 3.89 µs] | 3.62 µs [3.46 µs, 3.72 µs] | -4.95%  |          |               |
| `bench_lf_eviction_at_capacity/plain`                                             | 192 µs [190 µs, 193 µs]    | 181 µs [180 µs, 182 µs]    | -5.64%  | -4.58%   |               |
| `bench_lf_eviction_at_capacity/compressed`                                        | 132 µs [130 µs, 134 µs]    | 125 µs [124 µs, 126 µs]    | -5.45%  | -6.39%   |               |
| `bench_lf_eviction_at_capacity/prompts`                                           | 200 µs [199 µs, 202 µs]    | 186 µs [183 µs, 192 µs]    | -6.91%  | -6.77%   |               |
| `bench_lf_eviction_at_capacity/image`                                             | 216 µs [214 µs, 218 µs]    | 194 µs [193 µs, 196 µs]    | -10.13% | -13.61%  |               |
| `image_store_insert_at_quota`                                                     | 24.6 µs [23.1 µs, 25.3 µs] | 44.4 µs [42.9 µs, 45.1 µs] | +80.79% | +80.38%  | OVER          |
| `buffer_insert_large_line/insert_full/500000`                                     | 17.6 ms [17.5 ms, 17.7 ms] | 16.1 ms [16.1 ms, 16.2 ms] | -8.41%  | -6.33%   |               |
| `buffer_insert_chunks/insert_chunks_1000/500`                                     | 15.8 ms [15.6 ms, 15.9 ms] | 15 ms [15 ms, 15.1 ms]     | -4.63%  | -9.32%   |               |
| `buffer_insert_chunks/insert_chunks_1000_cjk/192`                                 | 10.1 ms [10.1 ms, 10.2 ms] | 8.96 ms [8.93 ms, 8.98 ms] | -11.28% | -18.14%  |               |
| `buffer_insert_chunks/insert_chunks_1000_combining/208`                           | 6.13 ms [6.08 ms, 6.16 ms] | 6.12 ms [6.08 ms, 6.15 ms] | -0.10%  | -8.29%   |               |
| `buffer_insert_chunks/insert_chunks_1000_emoji_zwj_flags/112`                     | 2.83 ms [2.82 ms, 2.84 ms] | 2.52 ms [2.52 ms, 2.53 ms] | -10.70% | -14.23%  |               |
| `buffer_insert_chunks/insert_chunks_1000_mixed/370`                               | 12.9 ms [12.6 ms, 13.1 ms] | 10.9 ms [10.9 ms, 10.9 ms] | -15.56% | -17.76%  |               |
| `bench_cursor_ops/cup_then_data_24x80`                                            | 30 µs [29.7 µs, 30.4 µs]   | 28.8 µs [28.7 µs, 28.8 µs] | -3.98%  |          |               |
| `bench_erase_display/erase_to_end_of_display_80x24`                               | 8.95 µs [8.6 µs, 9.14 µs]  | 7.37 µs [7.01 µs, 7.54 µs] | -17.67% | -20.44%  |               |
| `bench_erase_display_full/erase_display_200x50`                                   | 48.2 µs [43.2 µs, 50.4 µs] | 36 µs [33.7 µs, 37.2 µs]   | -25.29% | -30.03%  |               |
| `bench_lf_heavy/lf_4100_times`                                                    | 9.08 ms [8.96 ms, 9.19 ms] | 4.62 ms [4.57 ms, 4.65 ms] | -49.11% | -47.44%  |               |
| `bench_visible_flatten/visible_200x50`                                            | 1.42 µs [1.41 µs, 1.43 µs] | 1.43 µs [1.43 µs, 1.43 µs] | +0.56%  |          |               |
| `buffer_resize/reflow_width/40`                                                   | 19.7 ms [19.1 ms, 20 ms]   | 19.8 ms [18.9 ms, 21.3 ms] | +0.85%  | -3.20%   |               |
| `buffer_resize/shrink_height/20`                                                  | 2.73 ms [2.71 ms, 2.78 ms] | 2.67 ms [2.64 ms, 2.7 ms]  | -2.17%  | -17.40%  |               |
| `buffer_resize/reflow_width_cjk/40`                                               | 17 ms [16.8 ms, 17.2 ms]   | 16.7 ms [16.6 ms, 16.8 ms] | -1.80%  | -10.84%  |               |
| `buffer_resize/reflow_width_combining/40`                                         | 6.79 ms [6.75 ms, 6.85 ms] | 7.06 ms [6.98 ms, 7.16 ms] | +4.02%  | -8.67%   |               |
| `buffer_resize/reflow_width_emoji_zwj_flags/40`                                   | 5.02 ms [4.75 ms, 5.24 ms] | 4.93 ms [4.85 ms, 4.98 ms] | -1.84%  | -14.53%  |               |
| `buffer_resize/reflow_width_mixed/40`                                             | 22.4 ms [22 ms, 22.5 ms]   | 19.2 ms [19.1 ms, 19.2 ms] | -14.25% | -16.47%  |               |
| `buffer_resize/grow_height/200`                                                   | 3.18 ms [3.11 ms, 3.24 ms] | 2.71 ms [2.67 ms, 2.75 ms] | -14.53% | -20.16%  |               |
| `build_image_verts/8_images_4x4_cells`                                            | 1.91 µs [1.91 µs, 1.92 µs] | 322 ns [321 ns, 322 ns]    | -83.17% | -83.37%  |               |
| `image_animation_tick/tick_8_images_10_frames`                                    | 309 ns [303 ns, 311 ns]    | 413 ns [403 ns, 417 ns]    | +33.65% | +34.37%  | OVER          |
| `render_terminal_text/feed_data_incremental/100_lines`                            | 145 µs [144 µs, 146 µs]    | 130 µs [129 µs, 131 µs]    | -10.18% | -11.40%  |               |
| `render_terminal_text/feed_data_incremental/1000_lines`                           | 1.53 ms [1.48 ms, 1.59 ms] | 1.34 ms [1.32 ms, 1.34 ms] | -12.72% | -11.05%  |               |
| `render_terminal_text_ansi_heavy/feed_data_ansi_heavy/24_lines`                   | 173 µs [173 µs, 173 µs]    | 169 µs [169 µs, 169 µs]    | -2.27%  | -3.03%   |               |
| `render_terminal_text_ansi_heavy/feed_data_ansi_heavy/240_lines`                  | 1.67 ms [1.66 ms, 1.67 ms] | 1.63 ms [1.62 ms, 1.63 ms] | -2.38%  | -3.35%   |               |
| `render_terminal_text_bursty/feed_data_bursty_5_rounds`                           | 557 µs [553 µs, 560 µs]    | 504 µs [502 µs, 506 µs]    | -9.45%  | -10.96%  |               |
| `render_terminal_text_snapshot/build_snapshot_after_ansi_feed`                    | 24.7 µs [22.9 µs, 25.6 µs] | 25.7 µs [24.3 µs, 26.3 µs] | +3.78%  | +2.41%   |               |
| `render_terminal_text_snapshot/build_snapshot_after_feed_cjk`                     | 44.5 µs [42.7 µs, 45.3 µs] | 43.9 µs [42.2 µs, 44.7 µs] | -1.39%  | -0.03%   |               |
| `render_terminal_text_snapshot/build_snapshot_after_feed_combining`               | 38.5 µs [36.7 µs, 39.3 µs] | 38.8 µs [37.5 µs, 39.3 µs] | +0.69%  | -1.72%   |               |
| `render_terminal_text_snapshot/build_snapshot_after_feed_emoji_zwj_flags`         | 41.5 µs [39.4 µs, 42.5 µs] | 39.4 µs [37.9 µs, 40.1 µs] | -5.06%  | -6.08%   |               |
| `render_terminal_text_snapshot/build_snapshot_after_feed_mixed`                   | 46.4 µs [44.8 µs, 47.1 µs] | 48.8 µs [46.9 µs, 49.5 µs] | +5.16%  | +6.47%   | OVER          |
| `render_terminal_text_arcswap/store_and_load`                                     | 38.1 ns [38.1 ns, 38.2 ns] | 38 ns [38 ns, 38.2 ns]     | -0.27%  | -0.73%   |               |
| `render_terminal_text_arcswap/load_only`                                          | 8.56 ns [8.51 ns, 8.6 ns]  | 8.75 ns [8.74 ns, 8.76 ns] | +2.29%  | +2.14%   |               |
| `instanced_bg/build_bg_instances/80x24`                                           | 53.7 ns [53.6 ns, 53.8 ns] | 54.7 ns [54.5 ns, 54.9 ns] | +1.87%  |          |               |
| `instanced_bg/build_bg_instances/200x50`                                          | 97.6 ns [97.4 ns, 97.9 ns] | 99.3 ns [99.1 ns, 99.5 ns] | +1.71%  |          |               |
| `instanced_bg_decorated/build_bg_instances/80x24`                                 | 17.1 µs [17 µs, 17.2 µs]   | 16.5 µs [16.5 µs, 16.5 µs] | -3.11%  |          |               |
| `instanced_bg_decorated/build_bg_instances/200x50`                                | 90.7 µs [90.5 µs, 91 µs]   | 89.7 µs [89.4 µs, 90 µs]   | -1.14%  |          |               |
| `instanced_bg_decorated_dhl/build_bg_instances/80x24`                             | 23.4 µs [23.4 µs, 23.5 µs] | 23.4 µs [23.3 µs, 23.5 µs] | -0.08%  |          |               |
| `instanced_bg_decorated_dhl/build_bg_instances/200x50`                            | 125 µs [125 µs, 126 µs]    | 126 µs [125 µs, 127 µs]    | +0.57%  |          |               |
| `instanced_fg/build_fg_instances/80x24`                                           | 756 µs [750 µs, 762 µs]    | 756 µs [755 µs, 759 µs]    | +0.02%  |          |               |
| `instanced_fg/build_fg_instances/200x50`                                          | 887 µs [885 µs, 888 µs]    | 899 µs [898 µs, 901 µs]    | +1.39%  |          |               |
| `instanced_bg_indexed/build_bg_instances/80x24`                                   | 3.93 µs [3.92 µs, 3.95 µs] | 3.89 µs [3.88 µs, 3.9 µs]  | -1.10%  |          |               |
| `instanced_bg_indexed/build_bg_instances/200x50`                                  | 19.6 µs [19.5 µs, 19.6 µs] | 19.6 µs [19.5 µs, 19.6 µs] | -0.04%  |          |               |
| `instanced_fg_indexed/build_fg_instances/80x24`                                   | 1.75 ms [1.75 ms, 1.75 ms] | 1.75 ms [1.75 ms, 1.75 ms] | +0.06%  |          |               |
| `instanced_fg_indexed/build_fg_instances/200x50`                                  | 1.9 ms [1.9 ms, 1.91 ms]   | 1.9 ms [1.89 ms, 1.9 ms]   | -0.36%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50`                   | 92.9 ns [92.7 ns, 93.1 ns] | 94.5 ns [94.2 ns, 95.2 ns] | +1.73%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50`                    | 9.71 ns [9.71 ns, 9.72 ns] | 9.43 ns [9.42 ns, 9.45 ns] | -2.89%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50_sparse_10_percent` | 4.16 µs [4.13 µs, 4.18 µs] | 4.05 µs [4.04 µs, 4.07 µs] | -2.47%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50_sparse_10_percent`  | 89.3 ns [86.9 ns, 90.7 ns] | 85 ns [84.6 ns, 86 ns]     | -4.80%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_all_rows/200x50_dense_100_percent` | 18.2 µs [18 µs, 18.3 µs]   | 17.9 µs [17.8 µs, 17.9 µs] | -1.84%  |          |               |
| `instanced_bg_partial_dirty/build_bg_instances_one_row/200x50_dense_100_percent`  | 357 ns [356 ns, 360 ns]    | 352 ns [351 ns, 352 ns]    | -1.56%  |          |               |
| `instanced_fg_partial_dirty/build_fg_instances_all_rows/200x50`                   | 166 µs [166 µs, 166 µs]    | 164 µs [164 µs, 164 µs]    | -1.25%  |          |               |
| `instanced_fg_partial_dirty/build_fg_instances_one_row/200x50`                    | 3.32 µs [3.31 µs, 3.34 µs] | 3.29 µs [3.29 µs, 3.29 µs] | -1.10%  |          |               |
| `instanced_fg_atlas_rasterization/build_fg_instances_cold_atlas/200x50`           | 970 µs [960 µs, 976 µs]    | 962 µs [955 µs, 965 µs]    | -0.84%  |          |               |
| `shaping_ligatures/shape_visible/ligatures_off`                                   | 194 µs [189 µs, 202 µs]    | 198 µs [196 µs, 200 µs]    | +1.97%  | +3.88%   |               |
| `shaping_ligatures/shape_visible/ligatures_on`                                    | 563 µs [555 µs, 574 µs]    | 570 µs [558 µs, 583 µs]    | +1.24%  | -5.09%   |               |
| `shaping_ligatures/shape_visible_cache_hit`                                       | 3.51 µs [3.44 µs, 3.57 µs] | 3.7 µs [3.68 µs, 3.74 µs]  | +5.54%  | +8.28%   | OVER          |
| `shaping_ligatures/shape_visible_partial_dirty_200x50`                            | 20.3 µs [19.8 µs, 20.6 µs] | 20.2 µs [19.9 µs, 20.7 µs] | -0.28%  | +15.79%  |               |
| `shaping_ligatures/shape_visible_clusters`                                        | 549 µs [539 µs, 559 µs]    | 530 µs [524 µs, 537 µs]    | -3.38%  | +2.35%   |               |
| `shaping_crossframe/shape_visible_persistent_fm_cache`                            | 382 µs [381 µs, 383 µs]    | 391 µs [390 µs, 392 µs]    | +2.31%  | +3.33%   |               |
| `shaping_crossframe/shape_visible_identical_redraw`                               | 8.21 µs [8.08 µs, 8.35 µs] | 8.88 µs [8.74 µs, 8.99 µs] | +8.19%  | +7.44%   | OVER          |
| `shaping_crossframe/shape_visible_scroll_by_one_line`                             | 204 µs [203 µs, 206 µs]    | 211 µs [211 µs, 213 µs]    | +3.38%  | +4.96%   |               |

#### 136.20a — Profile the over-gate rows (attribution)

Orchestrator ruling 2026-12-07 (the user's standing pattern): trim, re-measure, report; the user
decides on any row that remains. Scope: no source change; `perf` against the prebuilt criterion
binaries of both worktrees (`--profile-time`), per regressed group: the 12 confirmed rows and the 3
that failed one pass. May run while other lanes work (attribution, not the gate). Deliverable: per
row, the functions that gained (self and inclusive %, instructions per iteration where `perf stat`
is usable), the source change responsible, and a proposed fix with no behaviour change. The task
lead turns each proposed fix into a numbered 136.20 fix subtask (one commit each); then all 15 rows
are re-captured in a quiet slot (two interleaved passes, base worktree unchanged) and reported
against the 5% gate with the residual per row.

**136.20a done.** Profiles (frame-pointer builds of both worktrees' bench binaries; raw data under
`target/bench136/profile/` in each worktree) give five causes and two noise rows:

| Cause | Rows | Fix subtask |
| ----- | ---- | ----------- |
| A: `flatten_row` tests every non-continuation cell for U+10EEEE through an out-of-line `is_placeholder` (136.12a/b) | `bs_dirty`, `dirty_mixed`, `10k_scrollback_dirty`, `after_feed_mixed`; part of `dirty_cjk`, `dirty_combining` | 136.20b |
| B: a clean snapshot clones and drops two more cached `Arc`s (`image_placements`, `image_placeholder_runs`) | the three clean rows | 136.20c |
| C: animation clocks keyed by the derived-`Hash` `ImageKey` (two SipHash writes per key) | `image_animation_tick` | 136.20d |
| D: the routine drops the whole 257-image store inside the timed region, and `Arc<InlineImage>` adds a third allocation per image (the insert itself is 24× faster) | `image_store_insert_at_quota` | 136.20e |
| E: text over images now grows empty rows cell by cell (placements are no longer cells) | `text_over_images` | 136.20f |
| Noise: no changed code on the measured path (ASCII cache hit), atomics-bound loop with identical layout; `partial_dirty`'s variance is its own setup | `shape_visible_cache_hit`, `identical_redraw`, `partial_dirty` | re-measured only |

Fix subtasks, one commit each, no behaviour change, tests unchanged or added:

- **136.20b:** `flatten.rs`'s `is_placeholder_cell` returns early unless the cell is `Utf8` or
  `Cluster` (U+10EEEE is four UTF-8 bytes); `is_placeholder` becomes `#[inline]` and tests the
  first byte `0xF4` before the four-byte compare.
- **136.20c:** the snapshot's `image_placements`, `image_placeholder_runs` and `images` become
  `Option`s that are `None` when empty (no refcount, no allocation on an image-free snapshot), read
  through slice/map accessors; the images map stays uncached (an edited image's `Arc` changes without
  a placements-generation change).
- **136.20d:** `ImageKey`'s `Hash` feeds one `write_u64` (the id with the screen folded into the top
  bit); `Eq` unchanged.
- **136.20e:** `InlineImage.pixels` (and frame pixels) become `Arc<[u8]>`, removing one allocation
  and free per image (production fix; no bench-method change).
- **136.20f:** `Row::insert_clusters_with_limit` reserves the destination length once before its
  cluster loop.

Condition on the "noise" rows (orchestrator, 2026-12-07): `shape_visible_cache_hit` and
`identical_redraw` were over the gate on both passes with tight CIs. If the re-capture confirms them
again they are attributed before they reach the user (codegen, inlining or layout changed on the
shaping path by this branch, a struct or enum size change there, or a changed dependency), not
reported as noise; `partial_dirty` likewise if it confirms.

**136.20b done.** `flatten.rs`'s `is_placeholder_cell` matches the `TChar` first (`Ascii`/`Space`/
`NewLine` false; inline `Utf8` tests its first byte against the new
`unicode_placeholder::PLACEHOLDER_LEAD_BYTE` before any slice; only `Cluster` reads the table);
`is_placeholder` is `#[inline]` and checks the lead byte first. Results unchanged (tests for each
storage form).

**136.20c done.** `images`, `image_placements` and `image_placeholder_runs` are `Option`s, `None`
exactly when empty (documented invariant; fields stay `pub` because GUI tests assign them), read
through `images()` (a static empty map when `None`), `image_placements()` and
`image_placeholder_runs()`; the snapshot caches return `None` for an empty list without touching an
`Arc`. `buffer_benches.rs`'s assertion helpers use the accessors (outside timing; the base side keeps
its fields).

**136.20d done.** `ImageKey` hashes with one `write_u64(id ^ screen bit)` (the alternate screen sets
bit 63); derived `Eq` unchanged; tests cover equal-key hashing and a colliding pair staying distinct.

**136.20e done.** `InlineImage::pixels` and `ImageFrame::pixels` are `Arc<[u8]>` (producers convert
with `Arc::from(vec)`, which frees the `Vec` buffer at once, so one allocation per image or frame
instead of two); pixel-pointer identity for damage and texture caching is unchanged (`addr()` of the
slice's data pointer). Bench literals follow the type (`buffer_row_bench.rs:1465`,
`render_loop_bench.rs:1997`, `:2006`, `:2068`: `Arc::new(vec![..])` to `Arc::from(vec![..])`;
setup only). `fuzz-replay` passes.

**136.20f done.** `Row::insert_clusters_with_limit` sums the clusters' stored widths (stopping at the
limit) and reserves `min(limit, start_col + columns) - len` once before the loop; cell writing is
unchanged. Tests pin unchanged cells for every case; two capacity tests assert the exact reserved
capacity, which relies on `Vec::reserve` from an empty vector allocating exactly the request (true
of std today; they would need loosening if std's growth strategy changed).

**136.20 re-capture after 136.20b–f (2026-12-07, two interleaved passes, quiet-checked; base `2eb2e1da`
and HEAD `f573c4e0`, both with the `039efb19` hunks applied uncommitted).** Mean ns with the
Criterion CI; pass 2 is the re-run delta.

| Row | Base | HEAD | Pass 1 | Pass 2 |
| --- | ---- | ---- | ------ | ------ |
| `image_store_insert_at_quota` | 25548.0 [23940.0, 26366.0] | 34720.0 [33417.0, 35286.0] | +35.90% | +29.26% |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_dirty` | 3765600.0 [3725800.0, 3851100.0] | 3430200.0 [3392200.0, 3495200.0] | -8.91% | -10.86% |
| `bench_build_snapshot_with_scrollback/snapshot_10k_scrollback_clean` | 128.0 [126.8, 129.6] | 106.7 [106.5, 107.2] | -16.65% | -15.70% |
| `bench_build_snapshot/build_snapshot_80x24_dirty` | 12213.0 [12194.0, 12234.0] | 12642.0 [12591.0, 12706.0] | +3.51% | +2.73% |
| `bench_build_snapshot/build_snapshot_80x24_clean` | 125.8 [125.6, 125.9] | 106.5 [106.1, 106.8] | -15.35% | -16.69% |
| `bench_build_snapshot/build_snapshot_80x24_partial_dirty` | 5921.8 [5895.0, 5949.9] | 5310.9 [5271.9, 5345.7] | -10.32% | -5.77% |
| `bench_build_snapshot/build_snapshot_80x24_dirty_cjk` | 11178.0 [11135.0, 11222.0] | 10630.0 [10619.0, 10641.0] | -4.90% | +2.21% |
| `bench_build_snapshot/build_snapshot_80x24_dirty_combining` | 8737.5 [8726.7, 8748.9] | 8769.2 [8756.3, 8782.2] | +0.36% | -2.37% |
| `bench_build_snapshot/build_snapshot_80x24_dirty_emoji_zwj_flags` | 9428.6 [9414.9, 9442.6] | 8671.3 [8662.0, 8681.6] | -8.03% | +0.20% |
| `bench_build_snapshot/build_snapshot_80x24_dirty_mixed` | 13257.0 [13236.0, 13282.0] | 13457.0 [13436.0, 13480.0] | +1.51% | +0.72% |
| `bench_build_snapshot_images/clean/0` | 127.5 [127.1, 127.9] | 105.8 [105.7, 106.2] | -17.00% | -17.04% |
| `bench_insert_text_over_images/full_screen_8_placements` | 58330.0 [56542.0, 59072.0] | 50269.0 [48082.0, 51174.0] | -13.82% | -10.63% |
| `image_animation_tick/tick_8_images_10_frames` | 309.0 [301.5, 311.9] | 340.9 [332.8, 344.3] | +10.34% | +12.80% |
| `shaping_crossframe/shape_visible_identical_redraw` | 8489.6 [8280.0, 8689.2] | 8758.8 [8260.1, 9422.2] | +3.17% | +1.12% |
| `shaping_ligatures/shape_visible/ligatures_off` | 199270.0 [193280.0, 205000.0] | 198670.0 [194110.0, 203580.0] | -0.30% | +1.35% |
| `shaping_ligatures/shape_visible/ligatures_on` | 566690.0 [555440.0, 579410.0] | 566690.0 [557510.0, 573390.0] | +0.00% | +0.18% |
| `shaping_ligatures/shape_visible_cache_hit` | 3554.1 [3428.4, 3608.7] | 3446.4 [3391.2, 3510.1] | -3.03% | +1.13% |
| `shaping_ligatures/shape_visible_partial_dirty_200x50` | 20163.0 [19957.0, 20328.0] | 20406.0 [19810.0, 20941.0] | +1.21% | +8.94% |
| `shaping_ligatures/shape_visible_clusters` | 543460.0 [539000.0, 547890.0] | 544490.0 [540300.0, 548640.0] | +0.19% | +1.13% |
| `render_terminal_text_snapshot/build_snapshot_after_feed_mixed` | 45621.0 [43919.0, 46353.0] | 38406.0 [36717.0, 39290.0] | -15.82% | -14.29% |

Over the gate on both passes: `image_store_insert_at_quota` (+35.9%/+29.3%) and
`image_animation_tick` (+10.3%/+12.8%). One pass only: `shape_visible_partial_dirty_200x50`
(+1.2%/+8.9%, HEAD CI ±2.8%). Every other row is within the gate or faster; the two shaping rows the
orchestrator flagged did not confirm (+3.2%/+1.1% and -3.0%/+1.1%).

**136.20g attribution of the two remaining rows** (frame-pointer profiles plus a counting `malloc`
shim; data under `target/bench136/profile/h2` and the base worktree's `target/profile/b2`):

- `image_store_insert_at_quota`: the timed region is 13% insert and 86% store drop on base, and 0.3%
  and 99.5% on HEAD. Insert went from 3367 ns to 99 ns; drop went from 22042 ns to 34553 ns. Allocation
  counts are equal (two per image on both sides), as are instructions (-4%) and LLC misses (-11%);
  IPC falls from 0.67 to 0.47. Base stores `InlineImage` inline in the table, so the drop walks
  contiguous memory with two lock-prefixed decrements per image. HEAD stores `Arc<InlineImage>`
  (needed so a snapshot keeps the exact image it was built from without a deep clone), so each image
  costs four serialized cold `lock dec`s on separate lines, about 177 cycles more. No production
  path drops a full store on a hot path. Pane close and RIS are rare. The alternate-screen clear is
  per TUI launch and the store is normally empty then. ED 2/ED 3, `a=d` and quota eviction remove one
  image at a time. The per-snapshot images map holds a few warm `Arc`s, and that path is 49-77% faster
  than base. This is a **bench-shape artefact**: no production fix. A bench-only alternative (drop
  outside the timing on both sides) is for the maintainer to decide.
- `image_animation_tick` (+170 cycles, +196 instructions per iteration): `ImageKey::hash` is not
  inlined (its own symbol, about 38 cycles per hash, SipHash state round-tripping through memory),
  and the clock map grows from empty on every iteration (about 10 rehashes, `reserve_rehash` about
  372 cycles on both sides). Fixes: **136.20h** `#[inline]` on `impl Hash for ImageKey`;
  **136.20i** `tick_image_animations` reserves for the visible image count before its loop (a
  no-op once capacity suffices). The key stays (screen, id) with the keyed default hasher, because
  image ids are chosen by the application.

**136.20h done.** `#[inline]` on `ImageKey`'s `hash`; body and tests unchanged.

**136.20i done.** `tick_image_animations` reserves `images.len()` clocks after its prune (a capacity
check once room exists). The new test pins the clock count over repeated ticks; the reserve itself has
no observable behaviour, so the animation-tick bench is its check.

**136.20j done (maintainer ruling).** The store bench is split identically on both sides (base edit
uncommitted, as with the other bench-only edits). `image_store_insert_at_quota` now returns the store
so Criterion drops it outside the timed region, and is gated at 5% as normal. The new
`image_store_teardown_full` (`bench_image_store_teardown`) times dropping a full 257-image store and
is catalogued in `freminal-bench-table`. **Teardown's regression is the accepted cost of sharing
images with snapshots.** HEAD keeps each image behind `Arc<InlineImage>`, so a snapshot keeps the exact
image it was built from without a deep clone (the per-snapshot image rows are 49-77% faster than
base). The cost is four serialized cold refcount decrements per image on teardown against two. The
136.20g profile, with the drop timed: 22042 ns base against 34553 ns HEAD, equal allocation counts,
instructions -4%, IPC 0.67 against 0.47. No hot production path drops a full store: pane close and
RIS are rare, the alternate-screen clear's store is normally empty, and every other removal path
drops one image at a time.

**136.20 final re-capture (2026-12-07, two interleaved passes, quiet-checked; base `2eb2e1da` plus
the bench edits, HEAD `a9c9f707`).** Mean ns with the Criterion CI:

| Row | Base | HEAD | Pass 1 | Pass 2 | Gate |
| --- | ---- | ---- | ------ | ------ | ---- |
| `image_store_insert_at_quota` | 4397.3 [4072.3, 4540.3] | 970.7 [894.4, 1039.3] | -77.92% | -77.93% | pass |
| `image_store_teardown_full` | 66792 [60451, 69530] | 70967 [64991, 73369] | +6.25% | -1.36% | accepted cost |
| `image_animation_tick/tick_8_images_10_frames` | 314.5 [306.6, 318.2] | 227.9 [221.5, 231.0] | -27.55% | -26.93% | pass |

With the earlier re-capture, every gated row of the 136.20 table is within the 5% gate or faster.
Teardown's CIs overlap and its two passes disagree in sign; it stays recorded as accepted.
**136.20 done.**

#### 136.21 — Documentation

Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md` (graphics: the "Known gaps (placement model)"
section emptied or rewritten as differences, the feature-query table, as-built rules),
`Documents/ESCAPE_SEQUENCE_COVERAGE.md` (APC `_G` row, summary row), `Documents/DESIGN_DECISIONS.md` (the background-opacity paragraph, from 136.16), `Documents/ESCAPE_SEQUENCE_GAPS.md`
(the "Kitty graphics placement model and z-layers" row closed or reduced, header date),
`test-scripts/kitty_graphics.py` (cases for z layers, text over images, relative follow,
placeholders after CR LF), `config_example.toml` only if a cap became configurable (it does
not under D3 (a)).

Verification: `cargo xtask lint-markdown`.

**136.21 done.** `KITTY_PROTOCOL_REFERENCE.md`: the "Known gaps (placement model)" section is gone.
The as-built placement, placeholder, relative and delete rules are written up, the feature-query
table reports `z` for `e=p`/`e=T`, and a "Placement model" group of documented differences covers
every accepted difference above. It also lists four more that are already recorded in this plan: a
scroll that discards the top line clips an image over it (136.6), `c` with `r` stretches (ruled at
activation), a placement split by a fold draws only its first part (136.9a), and the `d=` targets act
on sixel and iTerm2 placements too (D1). COVERAGE: the APC `_G` and summary rows are `done`. GAPS: the
placement-model row is closed and only the kitten-transport row remains. DESIGN_DECISIONS: the
background-opacity paragraph follows D4 revised; a new "Graphics Placement Model (Task 136)" entry;
and six stale references to the deleted image-cell model are corrected. `kitty_graphics.py` has
steps 17–20 (z layers, text and erases over images, relative follow and cascade, placeholders after
CR LF).

Two script cases were wrong against the as-built code and the conformance tests, and are fixed:

- `ECYCLE`: step 10 placed image 5 with no placement id, so `(5,2)` could not be an ancestor. It now
  names `p=1`.
- `ETOODEEP`: the chain was a root plus 8 links, which is accepted. It is now ten placements.

The depth rule: the spec says _"It is implementation dependent how long a chain of such placements
is allowed, but implementation must allow a chain of length at least 8. If the implementation max
depth is exceeded, the terminal must respond with the ETOODEEP error code."_ (graphics protocol,
"Relative placements"). The maximum is the implementation's, so kitty's behaviour is the tie-breaker.
kitty counts the links from the new placement up to its root and rejects the 9th. Its
`test_image_parents` requires `ETOODEEP` by the 9th link at the latest. This is behaviour only;
nothing was copied. freminal matches: `MAX_RELATIVE_PLACEMENT_DEPTH = 8`
(`freminal-buffer/src/placement_store.rs:67`), checked in
`terminal_handler/graphics_kitty.rs:3123`, and pinned by
`a_chain_of_eight_relative_links_is_accepted_and_a_ninth_is_etoodeep`
(`freminal-terminal-emulator/tests/kitty_graphics_conformance.rs:790`). A root plus 8 links meets
"at least 8" whether the spec counts links or placements. Not a difference.

The new script steps were not run in a freminal window; manual verification is still to do.

### Cleanup entries (Task 136)

#### 136.C1 — Images are not translated through the fold and extra-row mapping (closed in 136.9a)

- **Surfaced:** 136 decomposition recon (`freminal/src/gui/terminal/widget.rs:4101`).
- **Impact:** text, search and selection are remapped to screen rows when folds,
  `render_skip` or `window_extra_rows` are active (`widget.rs:3890-4004`); `build_image_verts`
  derives `y` from the raw snapshot index, so images are drawn at the wrong rows then. Read,
  not run.
- **Scope / approach:** the GUI translates placements through the text row map.
- **Verification:** a test with a fold above an image and with `window_extra_rows > 0`.
- **Scheduling:** 136.9.

#### 136.C2 — `has_visible_images` ignores the extra rows (closed in 136.8)

- **Surfaced:** recon (`B/buffer/scroll.rs:250`, `T/interface.rs:1231`). An image only in the
  fold-extra rows is gated out of the snapshot.
- **Scheduling:** 136.8 (the gate is replaced by the generation-cached list; a test pins it).

#### 136.C3 — `prev_placeholder` doc claims a reset on newline and cursor motion (closed in 136.12b)

- **Surfaced:** recon (`MOD` 424-427). Wrong doc on state that 136.12 deletes.
- **Scheduling:** 136.12 (closed by deletion).

#### 136.C4 — A `Q=0` parent lookup picks a placement nondeterministically

- **Surfaced:** recon (`GK` `resolve_kitty_parent_key`, 3554-3578: `HashMap::keys().find`).
- **Scheduling:** 136.11 (deterministic choice per 136.1 item 8, tested).
- **Done in 136.11:** `Q=0` takes the image's oldest placement (lowest instance, virtual included),
  tested; listed among the documented differences.

#### 136.C5 — `ImageStore::insert` re-sums every image on each insert

- **Surfaced:** recon (`B/image_store.rs:826-828`, `enforce_base_quota`): O(images) per insert
  even far under quota.
- **Approach:** keep a running byte total updated on insert, remove and frame change; assert
  it in `debug_assert_invariants`.
- **Verification:** `image_store_insert_at_quota` improves or holds; quota tests unchanged.
- **Scheduling:** 136.18.
- **Done in 136.18:** running `base_bytes` and `animation_total`, kept by every mutator (the store
  hands out no `&mut InlineImage`), checked against a recount in debug builds.

#### 136.C6 — Stale eviction bench comment

- **Surfaced:** recon (`freminal-buffer/benches/buffer_row_bench.rs:556` says every LF rescans
  all cells; eviction now uses `evict_below`).
- **Scheduling:** 136.2.

#### 136.C7 — The snapshot and the GUI deep-clone `InlineImage::frames`

- **Surfaced:** recon (`T/interface.rs:1230-1253`; `widget.rs:4112` `snap_images.clone_from`
  on every full or bounded rebuild).
- **Scheduling:** 136.18 (images as `Arc<InlineImage>` in the store, the snapshot and the GUI),
  measured by `bench_build_snapshot_images` and `build_image_verts`; moved from 136.8 (see its
  execution-order note).
- **Done in 136.18 (with 136.C14):** `ImageStore` holds `Arc<InlineImage>` (edits build a new image
  and replace it, so a snapshot keeps the data it saw); `TerminalSnapshot::images` holds the
  store's `Arc`s; the GUI keeps the animation's selected-frame pixels in a separate
  `selected_pixels` map (passed with the images as `SceneImages`), so no shared image is mutated
  and damage and uploads resolve the same buffers. `render_loop_bench.rs` wraps its images in
  `Arc::new` (setup only; the timed paths gain one indirection per image).

#### 136.C8 — `d=z,z=0` erases placeholder cells

- **Surfaced:** recon (placeholders stamped with `z_index: 0`, `MOD` 1263). The spec says
  positional and z deletes never affect virtual placements or placeholder images.
- **Scheduling:** 136.12 / 136.13 (placeholders are text; a test pins it).

#### 136.C9 — Virtual-parent relatives are injected into the snapshot vector (closed in 136.9a)

- **Surfaced:** recon (`MOD` `inject_virtual_parent_relatives`, 1730-1850): the parent
  position is the minimum over the visible window only, the child overwrites other cells'
  placements, and the change never reaches the row epoch.
- **Scheduling:** 136.11 (deleted; children resolve from anchors and join the row basis).

#### 136.C10 — The snapshot's active screen is a transported `bool` (closed in 136.9c)

- **Surfaced:** 136.1 (`T/snapshot.rs:149`, `is_alternate_screen: bool`), which
  `freminal-state-representation` forbids across the snapshot boundary; `BufferType` exists.
- **Approach:** replace it with `active_screen: BufferType` and update its readers.
- **Verification:** standard suite; the 135.C1 keying (136.9) reads it.
- **Scheduling:** 136.9.

#### 136.C11 — The reflow remap is produced only to be dropped

- **Surfaced:** 136.11 (the handler's only consumer of `Buffer::take_reflow_remap` was its
  placement map; it now calls `discard_reflow_remap`).
- **Impact:** every reflow builds and chains a `ReflowRemap` that nothing reads after the buffer
  has applied it to its own row numbers; wasted work and memory until the next take.
- **Approach:** stop keeping `pending_reflow_remap` once the buffer has applied the remap
  internally (or keep it only under `cfg(test)` for the tests that inspect it), and delete
  `discard_reflow_remap`.
- **Verification:** reflow tests unchanged; `reflow_full_depth` holds.
- **Scheduling:** 136.18.
- **Withdrawn (orchestrator ruling, 2026-12-07):** an audit of every `ReflowRemap` consumer found
  the pending remap unread by production code today, but it is the source a fix for 136.C16 needs
  (the GUI anchors must be translated through it), so it stays.

#### 136.C12 — A virtual-parent child's list entry lags a placeholder-only change (closed in 136.12a)

- **Surfaced:** 136.11 report. The snapshot list and the row basis are refreshed on a store
  generation or window change; a virtual parent's origin comes from window cells, so text written
  over its placeholders (no generation change) leaves the child's entry and marks stale until the
  next generation or window change. The GUI still draws from cells (which update), so nothing is
  visible yet.
- **Approach:** 136.12 derives virtual origins from flattened placeholder text, which re-runs with
  the row merge; add a test that overwriting a parent's placeholder moves its child's list entry
  and bumps the child's rows.
- **Scheduling:** 136.12 (must be closed before 136.9 switches the GUI to the list).

#### 136.C13 — `virtual_for` with placement id 0 scans every virtual placement

- **Surfaced:** 136.12a report. A placeholder with no placement id resolves through
  `PlacementStore::virtual_for(image, 0)`, a reverse scan over up to 4096 virtual placements per
  distinct image per resolution (memoized within one call).
- **Approach:** keep a per-image index (newest virtual instance per image id) maintained by the
  store's virtual mutators.
- **Verification:** store unit tests; `bench_build_snapshot_images/placeholder/1x10x5` holds.
- **Scheduling:** 136.18.
- **Done in 136.18:** `virtuals_by_image` (image id to its virtual instances, oldest first) kept by
  every virtual mutator; `virtual_for(id, 0)` and `oldest_of_image` read it; checked against a
  recount in the store's tests.

#### 136.C14 — `a=p` deep-clones the stored image and re-inserts it

- **Surfaced:** 136.7 report. `handle_kitty_put` clones the stored `InlineImage` (its `frames`
  `Vec` included) and passes it to `place_image`, which inserts it again unchanged.
- **Approach:** place by image id (the image is already stored) without cloning or re-inserting;
  together with 136.C7's `Arc<InlineImage>`.
- **Verification:** `bench_kitty_place` improves or holds; placement tests unchanged.
- **Scheduling:** 136.18 (with 136.C7).
- **Done in 136.18:** `Buffer::place_stored_image_with_cursor` places a stored image by id; it
  refreshes the image's eviction age (`ImageStore::touch`) instead of re-inserting, so the stored
  `Arc` and the quota totals are unchanged.

#### 136.C15 — `pane_base_color`'s DECSCNM exception may now be redundant

- **Surfaced:** 136.16 report. Below full opacity under DECSCNM the base fill stays the
  normal-video colour and the reversed default cells are drawn as translucent instances; with the
  136.16 rule the exception in `pane_base_color` may no longer be needed.
- **Approach:** check whether dropping it gives pixel-identical output in every
  `translucent_base_fill_pixel_tests` case; drop it if so, otherwise record why it stays.
- **Verification:** the pixel harness; `instanced_bg*` hold.
- **Scheduling:** 136.18.
- **Done in 136.18:** the exception is removed: under DECSCNM the base fill is the reversed default at
  every opacity, and `pane_base_color` alone decides the skipped default backgrounds, so no
  background instance is translucent any more. The one pixel change is the sub-cell remainder strip
  below full opacity, now the reversed default at the pane opacity (as at full opacity and as the
  adjacent cells; accepted). Made dead and removed: `BackgroundFrame.opacity`, `base_fill_for`'s
  opacity, the background-instance `u_bg_opacity` uniform and the shader's translucent branch (the
  base fill keeps its opacity). `render_loop_bench.rs` loses `opacity: 1.0,` in five
  `BackgroundFrame` literals (API change; the 136.20 base side keeps its own).

#### 136.C16 — GUI anchors are not translated through `ReflowRemap` on a width change

- **Surfaced:** 136.C11 audit (code at `cda9ec5c`). The GUI selection (`SelectionState` anchor and
  end, `freminal/src/gui/view_state.rs:76`, `432-434`), the last click (`:1165`) and the
  context-menu cell (`:1186`) hold `RowNumber`s across time but never receive a reflow remap: no GUI
  file references `ReflowRemap`. A width-changing reflow renumbers every row, so they fall below the
  new `row_base`; `SelectionState::reconcile` (`view_state.rs:566-593`) then clears the selection or
  clamps an end to the top row, and the last click and the context-menu cell have no reconcile.
  Pre-existing (not caused by Task 136). It contradicts `freminal-row-addressing` and
  `DESIGN_DECISIONS.md` (~L1932), which say every logical anchor is translated through the remap.
  No test covers a selection across a reflow.
- **Impact:** a selection made before a window resize that changes the width is lost or moved; a
  pending context menu or a click-drag can address the wrong cell.
- **Approach:** carry the reflow remap (the buffer's pending remap, kept for this) to the GUI with
  the snapshot (a sparse, generation-stamped field), and translate the selection, last click and
  context-menu cell through `map_cell` when it changes; tests for a selection, a block selection
  and a context-menu target across a narrowing and a widening reflow.
- **Scheduled: Task 159 (v0.13.1)** ("GUI anchors follow a reflow", Lane C after Task 158; user
  ruling 2026-12-07; the stub is on the integration branch).

#### Final-review findings (2026-12-07)

The final adversarial review over `2eb2e1da..HEAD` reported R1–R15. Each one is fixed below in
this task, before the final report, except 136.C27 and 136.C31, which are scheduled where stated. Test, clippy, docs, markdown, the Windows check and fuzz replay
were green at review time.

#### 136.C17 — A virtual parent's removal leaves its relative children (R1, R2, R15)

- **Surfaced:** final review R1 (blocking) and R2. `remove_virtual_where`
  (`placement_store.rs:983-1007`) touches only `virtuals`, and `cascade_remove` follows only
  `RelativeToPlacement`. A `RelativeToVirtual` child names a key, not an instance, so it survives
  `d=i/I/n/N/r/R`, a re-transmit and virtual-cap eviction, and is re-adopted by any later virtual
  placement matching the key. With `Q=0`, `oldest_of_image` picks the oldest virtual placement, but
  resolution reads `virtual_for(img, 0)`, which returns the newest.
- **Impact:** this contradicts the spec ("If its parent is deleted, it is deleted as well"), the
  136.1 parameter (no re-adoption) and the documentation. Children are drawn at the wrong virtual
  placement, and their images are never freed.
- **Approach:** anchor `RelativeToVirtual` by the virtual `PlacementInstance`. Every virtual removal
  cascades into its real descendants and reports them as `Cascaded`, so `settle_deleted_images`
  frees their images. KITTY_PROTOCOL_REFERENCE and COVERAGE are revised to match (R15).
- **Verification:** tests for `d=i`, `d=I,p=N`, a re-transmit, the virtual cap, no re-adoption by
  a re-created parent, and `Q=0` with two unnamed virtual placements following the oldest.
- **Done:** `RelativeToVirtual { parent: PlacementInstance }` and `PlacementRef::Virtual(instance)`.
  `remove_virtual_where` and cap eviction cascade through the children (`RemovedVirtuals`,
  `VirtualInsertOutcome::cascaded`), and deletes report them as `Cascaded`, so their images are
  freed. A re-transmit already went through `settle_deleted_images`. A child's origin comes from
  the runs of its own virtual instance, so a child of an older unnamed virtual placement draws nothing
  while pid-0 placeholders show the newest one. The store invariant check covers the new anchor.
  Fourteen new tests fail with the cascade disabled, and three fail with `Q=0` taking the newest.

#### 136.C18 — Placement resolution is O(P×V) under program control (R3)

- **Surfaced:** final review R3. `resolve_placements` (`images.rs:509-526`) does linear
  `parents.contains` and `origins.iter().find` per placement, and `virtual_parent_origins` scans
  every run per parent. It runs on every merge while placements exist, on every list rebuild and on
  every geometric delete. 4096 virtual parents with 4096 children cost about 16.7M comparisons twice.
- **Approach:** a `HashMap` of the parents and their origins, and the runs grouped by virtual
  instance in one pass.
- **Verification:** a unit test at the caps (`virtual × children`), behaviour unchanged; the merge and
  snapshot bench rows hold.
- **Done:** the parents are a `HashSet`, and their origins come from one pass over the runs into a
  `HashMap` (minimum row and column per instance, the same rule). The no-virtual-child fast path is
  unchanged. The caps test (4096 × 4096) passes on both the old and the new code (task lead ran it
  against the previous `images.rs`). The bench rows are in the post-cleanup re-capture.

#### 136.C19 — Geometric deletes and ED 2 judge relative children off the drawn rule (R4, R8)

- **Surfaced:** final review R4 and R8. `select_by_geometry` (`images.rs:1286-1294`) resolves
  virtual-parent children from runs over the whole buffer and calls `row.cells()` on compact rows.
  That decompacts all compacted scrollback for one `d=p`, and the answer depends on compression
  state. `drop_placements_from` (ED 2) uses `last_covered_row`, which is `None` for any relative
  anchor, so on-screen children survive ED 2.
- **Approach:** deletes and ED 2 resolve children over the live screen rows (the rows a delete's
  cell coordinates name), from runs read without decompacting compact rows. ED 2 removes every
  non-virtual placement, relative ones included, that is not wholly in the scrollback by its resolved
  position (136.1).
- **Verification:** tests for `d=p` at a virtual-parent child's drawn cell; ED 2 with an on-screen
  child of a scrolled-back parent and of a virtual parent; a delete over compacted scrollback leaves
  those rows compact.
- **Done:** deletes and ED 2 use `resolve_placements_on_live_screen`. Virtual-parent children are
  placed from the runs on the visible window at offset 0, read without materialising a row (a
  compact live-screen row is read from its flatten-cache entry when it has one, else reports none:
  136.C30). ED 2 resolves before it blanks the rows, keeps only placements that resolve wholly into
  the scrollback, and removes the rest, relative ones included. An unresolvable child cannot be
  wholly in the scrollback, so it goes (the 136.1 rule). KITTY_PROTOCOL_REFERENCE and COVERAGE say
  that deletes judge by the live screen and drawing by the viewed window. 7 of the 11 new tests fail
  on the old code, and the ordering test fails with the old `erase.rs`. The other 3 are guards.

#### 136.C30 — A compact live-screen row's placeholders are invisible to deletes until re-flattened

- **Surfaced:** 136.C19 report. A compact row can be on the live screen only after a resize pulls
  scrollback into view. Without a valid flatten-cache entry, `placeholders_of_row_without_materialising`
  reports none for it, so a delete or ED 2 misses a virtual-parent child placed from it until the
  next flatten.
- **Approach:** read placeholder cells straight from `CompactRow`, through a read-only accessor that
  yields text and foreground and underline colour per cell without building `Cell`s.
- **Verification:** a test that resizes scrollback into view and deletes a child placed from a
  compact row's placeholders, with the row still compact afterwards.
- **Scheduling:** this task, after 136.C22.
- **Done:** `CompactRow::cells()` is a read-only iterator of `CompactCell` views: text, tag, role,
  width, foreground and underline. It never fills `decompacted`. `flatten.rs`'s `row_placeholders`
  reads compact rows through it, and that path serves drawing, whole-buffer resolution, deletes and
  ED 2. So no placement path decompacts a compact row any more, and the 136.C19 helpers are gone.
  `flatten_row` is untouched, and the shared `is_placeholder_cell` and `resolve_placeholder_cells`
  are now the only copies. Agreement tests: 300 random rows against `Row::cells()`, and 200 random
  placeholder layouts, compact against live. Disabling the compact branch fails 3 tests.

#### 136.C20 — Cap eviction neither logs nor frees (R5)

- **Surfaced:** final review R5. `record_placement`, `place_relative_image` and
  `register_virtual_placement` drop `evicted`, and the D3 `debug!` log is missing.
- **Approach:** a payload-free `debug!` with the count. Evicted placements (and their cascaded
  children) go through the same image-freeing rule as deletes.
- **Verification:** tests that an image left without placements by eviction is freed, and that a
  cascaded child's image is freed too.
- **Done:** `freminal-buffer` stays log-free. Its placement entry points return a
  `PlacementEvictions` summary (counts of evicted real and virtual placements and of cascaded
  children), and the emulator's `log_placement_evictions` emits one payload-free `debug!` per
  evicting put (kitty, sixel, iTerm2), pinned through `log_capture`. `InsertOutcome` separates
  `evicted` from `cascaded` the way `VirtualInsertOutcome` does. Evictions free images by the
  lowercase-delete rule (an auto-id image with no placement, or a cascaded child's image whatever
  its name). The emulator's `settle_deleted_images` now calls the buffer's
  `free_images_left_without_placements`, so the rule is written once. Mutation checks: freeing no-op
  (5 tests fail), log no-op (4 fail), cause swapped (10 fail).

#### 136.C21 — Damage and list extent miss a native-size image after the cell size changes (R6)

- **Surfaced:** final review R6 (read, not run). `NativePixels` placements draw at their pixel size
  and `row_clip_window` leaves them uncut, but the marks and the window filter use
  `resolved_touched_rows` (`size.rows`). After a font shrink, moving or deleting one repaints only its
  footprint rows. `ExplicitColumns` has the same problem when the cell aspect changes.
- **Maintainer ruling (2026-12-07): do not clip.** As in the spec and kitty, an image placed without
  `c`/`r` keeps its native pixel size. After a cell-size change, its covered columns and rows are
  recomputed from the pixel size (plus the cell offsets) and the current cell size. Damage,
  deletes-by-geometry, z and text interaction and the spill row all use the recomputed extent: one
  region for draw, clip and damage (`freminal-damage-model`). Placements with explicit `c`/`r` keep
  scaling to their cells. The recompute happens where the cell pixel size is already known (the PTY
  thread: CSI 14/16 t and placement). If that needs a new path across a crate boundary, the design is
  reported before implementation.
- **Derived axis (orchestrator: spec first, kitty breaks ties; the spec is silent):** kitty keeps the
  client's `c`/`r` as given, 0 meaning absent. On a cell-size change it re-derives every non-virtual
  placement's extent from them:
  - neither given: ceil((pixel size + cell offset) / cell);
  - one given: the other axis from the image aspect at the new cell size, ceil((given cells × cell +
    that axis's offset) × aspect / cell);
  - both given: unchanged.
  It also clamps `X`/`Y` to the new cell size minus one. Virtual placements are not rescaled; their
  placeholders define them. Established from kitty's behaviour (its rescale path), clean room, no
  text copied. freminal follows it: a derived axis follows the cell size.
- **Verification:** pixel tests for a cell shrink and a cell grow; unit tests that the extent follows
  the cell size for native placements and stays fixed for explicit ones.

- **Design approved (orchestrator, 2026-12-07):**
  - **Rescale:** `Buffer::rescale_placements(f)` (emulator to buffer, the existing direction) walks
    the real placements of the active and both parked screens and applies changes through
    `PlacementStore::update`. The handler's closure (new `terminal_handler/placement_rescale.rs`)
    re-runs `kitty_placement_size` from the stored mode, given axis, crop or pixel size and offset
    (the 136.7 put-time formula, so put and rescale agree) and clamps `X`/`Y`. It runs from
    `handle_resize`, and only when the cell size changed.
  - **Clip:** `RowClip` converts through pixels at the old cell height, rounded up and clamped.
  - **Which placements:** chosen by the stored mode alone. Sixel and iTerm2 `NativePixels` follow
    the cell size. iTerm2 sizes given in any unit are stored as `ExplicitCells` and keep scaling to
    their cells, because the original `px`/percent is not kept. Documented.
  - **GUI:** it sends `Resize` when the cell pixel size changed even though the grid did not. The
    last-sent cell size is kept beside `last_sent_size`, and the resize overlay keeps today's
    trigger.
- **Done:** `Buffer::rescale_placements` (new `buffer/placement_rescale.rs`) and the handler's
  `rescale_placements_to_cell` (new `terminal_handler/placement_rescale.rs`), called from
  `handle_resize` only when the cell size changed. That includes the first report after the 8×16
  default. The 136.7 formula re-runs from the stored fields: a fixpoint for all 16 mode, crop and
  offset combinations, and agreement with a put made at the new cell. `ExplicitCells` is untouched.
  A stored given axis keeps its clamped value, not the client's raw value (documented difference).
  Clip cuts convert as `ceil(cut × old_h / new_h)`, held to the rows. GUI:
  `Pane::send_size_if_changed` returns `Grid`, `CellSizeOnly` or `Unchanged`. Only `Grid` feeds the
  overlay. `last_sent_cell_px` sits beside `last_sent_size`, whose type is unchanged, and
  `forget_sent_size` resets both. `row_clip_window`'s leniency stays, because a terminal-clamped
  footprint can still be shorter than the picture; its comment was reworded. Pixel tests cover
  shrink, grow and `c`/`r` keep-cells (46 pass). Each mechanism was mutation-checked.

#### 136.C31 — Hidden panes are not re-sized on a cell-size-only change (merge with Task 158)

- **Surfaced:** 136.C21 design (orchestrator, 2026-12-07). Task 158's hidden-tab sizing
  (`freminal/src/gui/hidden_sizing.rs`, `HiddenPaneTarget`, keyed on `last_sent_size`) is on the
  integration branch, not on this branch. It re-sends only when a hidden pane's grid differs, so after
  a font or DPI change a hidden tab's images keep the old extent until the tab is shown.
- **Approach:** at the merge, the hidden-pane path compares the last-sent cell pixel size (the field
  136.C21 adds beside `last_sent_size`) as well as the grid, and sends `Resize` when either differs.
  158's `spawn_grid` seeding sets the new field from the same cell size it seeds with.
- **Verification:** a test that a cell-only change re-sends to a hidden pane, and that an unchanged
  grid and cell send nothing.
- **Scheduled:** the orchestrator's merge resolution of this branch into the integration branch (or
  a follow-up commit there). It cannot be done on this branch, where that code is absent.
- **Done (the merge of `v0.13.1-conformance`):** `hidden_sizing::send_resize` records the cell size with
  the grid (`ViewState::record_sent_size`). A new pass, `resend_changed_cell_sizes`, runs on the
  targets: a hidden pane whose grid is already the target but whose last-sent cell size
  differs is sent through `Pane::send_size_if_changed`, the active loop's own comparison. It is not
  batched or settled: the grid does not move, so there is no reflow to spread out.
  It runs only when the cell size differs from the last run's or the layout decision is not `Keep`
  (a pane that becomes a target later, such as a tab zoomed back to the shown font size, is a
  retarget, and can be stale at an unchanged cell size). It finds each pane through its target's tab.
  A pane whose grid must change is left to the scheduler, which sends the cell size with it. The spawn seed is the cell
  size the GUI measured at the spawn site, carried with the PTY size as `pty::SpawnSize` into
  `TabChannels::spawn_cell_px` and `Pane::from_channels`; it is not recovered from the PTY's pixel
  size. A zero spawn grid seeds `(0, 0)`. Tests: a cell-only change re-sends once, an unchanged grid
  and cell send nothing, grid and cell together are one scheduler resize, a hidden pane spawned at the
  target sends nothing, and a freshly spawned pane sends no first `Resize`. Each fails with its change
  reverted.
- **Bench capture of the merged tree (2026-12-07 18:29, `target/bench136/hs_after/`).** Base is the
  integration branch `8945bc96`; head is the merged tree with the gated pass. Two interleaved passes,
  quiet-checked. Mean ns with the Criterion CI:

  | Row                           | Pass | Base                        | Head                        | Head vs base |
  | ----------------------------- | ---- | --------------------------- | --------------------------- | ------------ |
  | `hidden_sizing/steady/1x1`    | p1   | 12.9[12.9,13.0]             | 14.0[13.9,14.0]             | +7.89%       |
  | `hidden_sizing/steady/1x1`    | p2   | 13.0[13.0,13.0]             | 13.9[13.9,14.0]             | +7.14%       |
  | `hidden_sizing/steady/16x4`   | p1   | 1410.3[1408.3,1412.4]       | 1508.2[1506.7,1509.4]       | +6.94%       |
  | `hidden_sizing/steady/16x4`   | p2   | 1432.7[1429.6,1435.9]       | 1490.9[1487.6,1494.8]       | +4.06%       |
  | `hidden_sizing/drag/16x4`     | p1   | 310330.0[308950.0,311800.0] | 333970.0[333300.0,334650.0] | +7.62%       |
  | `hidden_sizing/drag/16x4`     | p2   | 315820.0[315120.0,316470.0] | 333710.0[333130.0,334300.0] | +5.66%       |
  | `hidden_sizing/active_grid/4` | p1   | 58.0[57.6,58.2]             | 58.6[58.0,59.1]             | +1.09%       |
  | `hidden_sizing/active_grid/4` | p2   | 57.9[57.7,58.2]             | 58.5[58.3,58.8]             | +1.14%       |

  Over the 5% gate on both passes: `steady/1x1` (+7.9% / +7.1%, about 1 ns) and `drag/16x4`
  (+7.6% / +5.7%). `steady/16x4` is over on one pass only (+6.9% / +4.1%). Attribution pending (orchestrator: trim, re-measure,
  report). Do not run prettier over this plan file: the pre-commit hook excludes `.md` from prettier,
  and a whole-file run reformats unrelated sections (it did once during the merge; rebuilt from the
  index stages).
- **Re-capture after the trim (2026-12-07 18:48, `target/bench136/hs_after2/`).** The gate reuses the
  layout decision (no target copy or second compare), and the pass finds each pane through its tab.
  Base is `8945bc96`. Two interleaved passes, quiet-checked:

  | Row | Pass | Base | Head | Head vs base |
  | --- | ---- | ---- | ---- | ------------ |
  | `hidden_sizing/steady/1x1` | p1 | 12.9[12.9,13.0] | 13.5[13.3,13.7] | +4.55% |
  | `hidden_sizing/steady/1x1` | p2 | 13.0[13.0,13.0] | 14.0[14.0,14.1] | +8.15% |
  | `hidden_sizing/steady/16x4` | p1 | 1418.4[1414.5,1422.4] | 1401.5[1399.8,1404.1] | -1.19% |
  | `hidden_sizing/steady/16x4` | p2 | 1422.8[1420.6,1424.7] | 1460.2[1456.9,1464.1] | +2.63% |
  | `hidden_sizing/drag/16x4` | p1 | 309900.0[307890.0,312450.0] | 313890.0[312090.0,315210.0] | +1.29% |
  | `hidden_sizing/drag/16x4` | p2 | 314610.0[314340.0,314880.0] | 316840.0[316000.0,317850.0] | +0.71% |
  | `hidden_sizing/active_grid/4` | p1 | 57.0[56.9,57.2] | 58.1[57.9,58.4] | +1.94% |
  | `hidden_sizing/active_grid/4` | p2 | 57.7[57.4,57.9] | 58.3[58.1,58.5] | +1.13% |

  Within the gate on both passes: `steady/16x4` (-1.2% / +2.6%), `drag/16x4` (+1.3% / +0.7%) and
  `active_grid/4` (+1.9% / +1.1%). `steady/1x1` is over on pass 2 only (+4.6% / +8.2%; 0.6–1.0 ns on
  a 13 ns row with no hidden panes, where the profile put the whole delta in the gate's match and
  `cell_px` compare). Not confirmed by the re-run rule.

#### 136.C22 — A re-put mid-chain placement can push its descendants past the depth cap (R7)

- **Surfaced:** final review R7. The depth check (`graphics_kitty.rs:3117-3125`) counts only the
  parent's chain. Re-putting a named placement that has descendants under a deeper chain leaves them
  unresolvable and undeletable by geometry, with no error.
- **Approach:** the check adds the re-put placement's subtree height and answers `ETOODEEP`.
- **kitty (established, behaviour only):** a named re-put reuses the same ref, so its children
  follow it. Only its ancestors are checked, so too-deep descendants are accepted and silently not
  drawn.
- **Maintainer ruling (2026-12-07): follow the spec.** _"If the implementation max depth is
  exceeded, the terminal must respond with the ETOODEEP error code."_ A re-put that would push any
  descendant past the maximum answers `ETOODEEP` and leaves the placement and its subtree unchanged.
  Order: `EINVAL`, `ECYCLE`, `ETOODEEP`. Listed as a documented difference from kitty, with the
  spec quote as the reason.
- **Verification:** a test re-putting a placement with descendants under a chain that would exceed
  the cap.
- **Done:** `PlacementStore::relative_subtree_height` (one indexing pass, walk bounded at the cap
  plus one). The handler answers `ETOODEEP` when parent links + 1 + subtree height exceed the cap, after
  `EINVAL` and `ECYCLE`, before anything is stored. Documented difference added. The two too-deep
  tests fail with the subtree term zeroed.

#### 136.C23 — 135.C30 not marked closed (R9)

- **Done (this commit):** 135.C30 carries its "Done in 136.11" line.

#### 136.C24 — The placeholder's third diacritic can exceed a byte (R10)

- **Surfaced:** final review R10 (`unicode_placeholder.rs:281`). A table index up to 296 shifted by
  24 yields ids of 2^32 or more.
- **Approach:** an index above 255 is treated as absent (the spec defines a byte). Tested.
- **Done (`d2de424d`):** a third mark whose index is above 255 is absent, so it inherits like a
  missing one. Tests cover index 255, 256 and 296.

#### 136.C25 — std `try_from` instead of `conv2` (R11)

- **Surfaced:** final review R11 (`kitty_placement_size.rs:59-60`, `unicode_placeholder.rs:70`).
- **Approach:** `conv2` per `freminal-numeric-conversions`; behaviour unchanged.
- **Done (`d2de424d`):** `conv2` in `unicode_placeholder.rs`, `kitty_placement_size.rs`,
  `graphics_iterm2.rs` and `graphics_sixel.rs`. The one `u64::try_from(u128)` stays, with a comment,
  because conv2 0.4.2 has no `u128` conversions. No other production sites in the Task 136 diff.

#### 136.C26 — `cascade_remove` scans with nothing to remove, and its doc is wrong (R12, R13)

- **Surfaced:** final review R12 and R13 (`placement_store.rs:742-752`). It runs on every line
  feed at scrollback capacity.
- **Approach:** return early when `roots` is empty, and correct the doc comment.
- **Done (`d20821bd`):** an early return with no roots, and the doc rewritten. The added test pins
  the empty-roots result but passes on the old code too (cost-only change). The LF-eviction bench row
  is the real check (136.C35).

#### 136.C28 — Two virtual-removal helpers have no production caller

- **Surfaced:** 136.C17 report. `Buffer::remove_virtual_placements_of_image` and
  `remove_all_virtual_placements` (`buffer/images.rs:796`, `:816`) are called only from tests. They
  cascade in the store, but they do not free image data.
- **Approach:** delete them and move their tests to the store-level API they wrap; or keep them
  `#[cfg(test)]` if only tests need the shape.
- **Scheduling:** this task, with 136.C26.
- **Done (`4b3be5e2`):** both deleted. Their tests now use `remove_virtual_where`.

#### 136.C29 — `cargo clippy --release` flags `debug_assert_totals`

- **Surfaced:** 136.C17 report (`image_store.rs:835`, `missing_const_for_fn` / `unused_self` in
  release, where the body compiles out). Not part of CI, but it is a lint finding.
- **Approach:** put the whole method behind `cfg(debug_assertions)`, with a release no-op that
  clippy accepts (the same pattern as the placement store's invariant check).
- **Scheduling:** this task, with 136.C26.
- **Done:** a `cfg(debug_assertions)` method plus a release `const fn` no-op. Workspace
  `clippy --release` is clean.

#### Post-cleanup bench capture (2026-12-07)

Full 136.20 set: 26 groups, the store row split into insert and teardown, two interleaved passes,
quiet-checked. Base is `2eb2e1da` plus the bench edits; HEAD is `e09eacce`; both carry the `039efb19`
hunks, uncommitted. 101 rows. Every row is within the 5% gate or faster, except these:

| Row | Base mean [CI] | HEAD mean [CI] | Pass 1 | Pass 2 | Status |
| --- | -------------- | -------------- | ------ | ------ | ------ |
| `image_store_teardown_full` | 60609.0 [56440.0, 62612.0] | 65104.0 [59684.0, 68160.0] | +7.42% | +92.10% | accepted cost (136.20j); base bimodal (60609 then 32624) |
| `instanced_bg_decorated/build_bg_instances/80x24` | 16731.0 [16669.0, 16775.0] | 17878.0 [17843.0, 17937.0] | +6.86% | +4.23% | one pass over; attribution |
| `shaping_ligatures/shape_visible_cache_hit` | 3406.9 [3392.7, 3422.7] | 3647.8 [3639.2, 3662.5] | +7.07% | +12.11% | over on both; attribution |
| `shaping_ligatures/shape_visible_partial_dirty_200x50` | 20203.0 [19707.0, 21072.0] | 21498.0 [21296.0, 21763.0] | +6.41% | +7.82% | over on both; attribution |

The full table is in `target/bench136/after4/summary.tsv`. Notable improvements: images snapshot
-17% to -77%, LF eviction at capacity -16% to -22%, `handle_incoming_data` -15% to -21%,
`build_image_verts` -83%, `image_animation_tick` -27%, and every `bench_build_snapshot` row within the
gate or faster. Per the orchestrator's condition, the shaping rows (and the one-pass
`instanced_bg_decorated` row) are attributed before they go to the maintainer.

**Attribution of the over-gate rows (136.20h-style pass, 2026-12-07; data in `h3/`/`b3/`).** None
comes from a source change on the measured path, apart from the branch's placeholder check in shaping.
Type sizes and `Cargo.lock` are identical on both sides.

- `instanced_bg_decorated/80x24`: LLVM stopped unrolling the curly segment loop
  (`push_curly_underline` is 0xe84 bytes on base and 0x77f on HEAD); the unrolled base had folded the
  last `fmaf` into an add. Fix: **136.20k**.
- `shape_visible_partial_dirty_200x50`: +6.6% instructions per iteration. About 1% of the row is the
  placeholder check enlarging `tchar_to_char` and `push_cell_to_run`; the rest is codegen in
  unchanged functions. Fix: **136.20l** (the branch's share), plus 136.C37.
- `shape_visible_cache_hit`: the layout of an unchanged hot loop. The frame-pointer build of the same
  source closes the gap; instructions are +0.6%; branch mispredicts are +36%, sitting in
  byte-identical blocks. Fix: **136.20m**, speculative. Kept only if both re-capture passes show it
  helps; otherwise it is reverted and the row's residual goes to the maintainer as code layout, with
  this evidence.
- `image_store_teardown_full` (accepted cost): base's two runs were 60.6 µs [56.4, 62.6] and then
  32.6 µs [25.9, 36.8]. The capture log shows no timestamp gap beyond each bench's own length (the
  largest is 61 s, the `instanced_` group). The journal for 13:50–14:25 holds no suspend, sleep or
  resume entry, so no run overlapped a suspend. The swing is the row's own variance: 10 samples, and
  a wide CI on the second run.

**136.20k done (`66d1b0fe`).** The last curly strip ends at `cell_width + cx`. That is exact, because
`gl_f32(8)/8.0 == 1.0` and `fma(w, 1.0, cx) == w + cx`, and a bit-identical test pins it. The loop
is still not unrolled (0x7bf bytes); the saving is one software fma per cell.

**136.20l done (`1356c25b`).** `tchar_to_char` and `push_cell_to_run` keep `Ascii`/`Space`/`NewLine`
inline, and the `Utf8`/`Cluster` arms (including the placeholder test) are `#[inline(never)]` helpers.
Not `#[cold]`, because non-ASCII text is ordinary output. Both now inline into `shape_visible`.

**136.20m (speculative).** `split_into_lines` is `#[inline(never)]` (its own 645-byte symbol) and is
pre-sized from the previous call's line count. It is kept only if the re-capture shows it helps on
both passes.

**Re-capture after 136.20k–m (2026-12-07, 16:30; `target/bench136/after5/`).** Three-way and
interleaved over the `instanced_` and `shaping_ligatures` groups, two passes, quiet-checked:
`base` (`2eb2e1da`), `head_m` (HEAD `e0cd3a17`) and `head_nom` (HEAD without 136.20m).

| Row | Pass | Base | HEAD | HEAD vs base | 20m effect (m vs nom) |
| --- | ---- | ---- | ---- | ------------ | --------------------- |
| `shape_visible_cache_hit` | 1 | 3416.3 [3405.7, 3440.3] | 3323.6 [3258.5, 3379.5] | -2.71% | -5.02% |
| `shape_visible_cache_hit` | 2 | 3435.4 [3388.7, 3489.0] | 3261.4 [3249.1, 3274.4] | -5.06% | -6.64% |
| `shape_visible_partial_dirty_200x50` | 1 | 19885 [19742, 20101] | 19902 [19337, 20950] | +0.09% | -6.16% |
| `shape_visible_partial_dirty_200x50` | 2 | 19733 [19515, 19921] | 19204 [18794, 19659] | -2.68% | -4.60% |
| `instanced_bg_decorated/80x24` | 1 | 16816 [16778, 16841] | 17292 [17279, 17318] | +2.83% | -0.17% |
| `instanced_bg_decorated/80x24` | 2 | 17407 [17329, 17443] | 17104 [17057, 17135] | -1.74% | -1.16% |
| `instanced_bg/200x50` | 1 | 92.8 [92.5, 93.0] | 103.9 [102.6, 105.6] | +12.00% | +8.27% |
| `instanced_bg/200x50` | 2 | 93.7 [93.2, 94.0] | 92.5 [92.3, 92.7] | -1.29% | -5.36% |
| `bg_partial_dirty/all_rows/200x50` | 1 | 92.5 [92.3, 92.6] | 98.4 [97.2, 100.6] | +6.42% | +6.92% |
| `bg_partial_dirty/all_rows/200x50` | 2 | 92.8 [92.5, 93.2] | 93.4 [93.2, 93.7] | +0.69% | -2.58% |

- **136.20m kept.** It helps both shaping rows on both passes, by 4.6–6.6%.
- **Gate (HEAD vs base):** no row in either group is over 5% on both passes. The only one-pass
  outliers are the two ~93 ns rows above, both in HEAD's first pass. Neither row confirms, and they
  do not use shaping, so 20m cannot be the cause. Their m-vs-nom deltas flip sign between passes;
  this is one-pass variance on very short rows.
- **`instanced_bg_decorated`** is back within the gate (+2.8% / -1.7%).
- **`ligatures_on`** is +4.7% on pass 2 only; it was -4.4% on pass 1.

The full table is in `after5/summary.tsv`. Every gated row of Task 136 is now within the gate on
confirmation, except `image_store_teardown_full`, which is an accepted cost.

#### 136.C37 — `FontManager`'s glyph cache hashes with SipHash

- **Surfaced:** the post-cleanup attribution. `glyph_cache: HashMap<(char, GlyphStyle), (FaceId,
  u16)>` (`freminal/src/gui/font_manager.rs:460`) spends about 20k of
  `shape_visible_partial_dirty_200x50`'s 91k cycles per iteration (about 21%) in `sip::write` and
  `hash_one`. This predates the branch.
- **Approach:** an unkeyed fast hasher (`FxHasher`; `rustc_hash` is already a dependency), expected
  to recover 15–20% of the row. The trade-off is HashDoS resistance: the keys come from terminal
  output, though the cache is bounded by distinct glyphs.
- **Scheduled (maintainer ruling, 2026-12-07):** Task 156 Phase 2, together with its structural
  "skip hashing and splitting unchanged rows" work.

#### Follow-up review findings (2026-12-07)

The reviewer's second pass over `3b9026b8..HEAD` confirmed R1–R5 and R7–R15 fixed (C27 and C31
scheduled). It found R6 only partly fixed (N1), plus N2–N5.

#### 136.C32 — A native image taller than the screen draws outside its damage extent (N1)

- **Surfaced:** follow-up review N1. `clamp_cells` (`kitty_placement_size.rs:57-61`, and the sixel
  and iTerm2 equivalents) holds the row count to the terminal at put and at rescale. `NativePixels`
  draws at its pixel height and `row_clip_window` does not trim it. A 50-row image on a 24-row
  screen stores 24 rows and draws 50, so the rows past the footprint have no damage mark and drop out
  of the list once the footprint is in the scrollback.
- **Impact:** stale pixels after a move or delete. The one-region docs are untrue in this case.
- **Options:** (a) do not clamp the row axis for native and derived sizes. kitty does not clamp:
  the image scrolls by its full height and the cursor ends below it. That changes the cursor and
  scroll behaviour of 136.10. (b) clip the drawn quad to the stored rows when the footprint was
  clamped, so the image is cut at the screen height.
- **Maintainer ruling (2026-12-07): option (a), no clamp, like kitty.** Native and derived row
  counts are stored in full. The cursor and scroll follow kitty: the screen scrolls by the full
  height and the cursor ends below the image. `C=1` still leaves the cursor alone. Draw, clip and
  damage use the full extent, bounded by the existing pixel limit. Tests:
  - kitty's four-screens-tall case (behaviour only);
  - a delete or move of a tall image repaints every row it covered;
  - scrollback eviction of a tall image's origin.
  Checked against the C21 rescale (a font change can change a tall image's row count) and D6 (the
  DECSTBM ∩ DECLRMM cursor rule). Scheduled in this task, after 136.C33.
- **kitty (established, behaviour only):**
  - rows and columns are not clamped, and the drawing is clipped by the screen;
  - the screen scrolls by the full excess and text above goes to the scrollback in order;
  - past one screen, kitty adds only blank history lines (bounded) and then shifts image positions,
    so `r=2³¹` does not hang;
  - with margins, the region scrolls by the full count and the image is clipped to the page area,
    so its bottom part shows.
- **Further rulings (maintainer, 2026-12-07):**
  1. **Margins, M3.** A tall image in a narrowed region is aligned to the region bottom, and the rows
     above the region top are cut (`clip.top`). The cursor goes on the bottom margin. If that origin
     cannot be represented as a `RowNumber`, the fallback is M2: origin at the region top, bottom
     cut. Both are documented.
  2. **`MAX_PLACEMENT_EXTENT = 10_000`** for rows and columns. A given `r`/`c` above it is cut to it
     (documented difference). Boundary tests per `freminal-trust-boundary`.
  3. **Columns** are not clamped to the terminal, only by the cap. Drawing is clipped at the right
     edge.
  4. **Which protocols:** only iTerm2 auto-sized images and sixel lose the row clamp. iTerm2 sizes
     given in any unit stay clamped cells. D5 stays (cursor on the row below; the tall-image test
     asserts D5 and notes kitty's row).
- **Report required:** the worst-case bound of every loop that walks a placement's rows.
- **Done:** placements are held to `[1, MAX_PLACEMENT_EXTENT]` on both axes, not to the terminal
  (virtual placements stay held to the terminal). The same rule applies at put and at rescale. Sixel
  and iTerm2 auto-sized images lose the row clamp; explicit iTerm2 sizes keep it. Margins use M3 (the
  image aligned to the bottom margin, with `clip.top`), falling back to M2 (`clip.bottom`) when the top
  row cannot be numbered; both stay inside the page area. `park_cursor_below_image` finds the cursor
  row from the row number. A font change that grows a tall image's rows makes no room, like `C=1`.
  Loop bounds:
  - put: at most cap + h rows pushed and evicted;
  - sixel/iTerm2 cell blanking: at most cap × w cells, which needs 1 px cells (at 8 px it is 1250
    rows);
  - per merge: marks are placements × window rows, unchanged;
  - per frame: `screen_run` is window-clamped;
  - everything else is O(placements).
  `r=2³¹` is cut to the cap and runs in milliseconds. Mutation checks per mechanism; 47 pixel tests
  pass.

#### 136.C33 — Cascaded children's images are not freed on the buffer's other removal paths (N2)

- **Surfaced:** follow-up review N2. Row eviction (`drop_placements_below`), margin scrolls
  (`scroll_placements`), a reflow that loses an origin (`remap_placements`) and the sixel/iTerm2
  whole deletes (`delete_placements_whole`) remove through `remove_where` and then free with
  `cascaded = []`. So a child with a client-named image whose parent leaves this way keeps its
  image, against the spec ("the image is deleted as well").
- **Approach:** `remove_where` reports each removal's cause, as `insert` now does. Every one of these
  paths passes the cascaded children's image ids to `free_images_left_without_placements`.
- **Verification:** one test per path in which a named child image is freed when its parent leaves.
- **Scheduling:** this task.
- **Done:** `remove_where` returns `RemovedPlacement`s marked `Selected` or `Cascaded`.
  `settle_removed_images` frees by cause on row eviction, scrolls, reflow loss, sixel/iTerm2 whole
  deletes and `remove_placements_of_image`. ED 2 and ED 3 already freed every unplaced image, and
  kitty deletes take their causes from the store. 9 tests; each path's mutation fails its own test.

#### 136.C34 — `d=a` and ED 2 treat an unpositionable child differently (N3)

- **Surfaced:** follow-up review N3. `d=a` skips a child it cannot position, because it is not
  visible. ED 2 removes it, because it is not wholly in the scrollback.
- **Approach:** keep both, since each follows its own rule: `d=a` deletes what is visible on
  screen, and ED 2 clears everything not in the scrollback. Document the difference in
  KITTY_PROTOCOL_REFERENCE's delete and ED 2 descriptions, with a test for each.
- **Scheduling:** this task, with 136.C33.
- **Done:** documented in the `a`/`A` delete bullet and the ED 2 line. Pinned by
  `a_delete_misses_a_child_whose_parents_placeholders_are_only_in_the_scrollback` and
  `ed2_removes_a_virtual_parents_child_with_no_placeholder_on_the_live_screen`.

#### 136.C35 — The C26 test is cost-only (N4)

- **Done (this commit):** the C26 note is reworded. The LF-eviction row of the post-cleanup bench
  capture is the check.

#### 136.C36 — A cell-size-only change now resizes the child's tty (N5)

- **Surfaced:** follow-up review N5. A font or display-scale change now sends `Resize`, so the child
  gets a window-size change with new pixel dimensions even when the grid is unchanged. This is
  correct (`ws_xpixel`/`ws_ypixel` change) but undocumented.
- **Approach:** one sentence in DESIGN_DECISIONS' "The extent follows the cell size" and in the C21
  note.
- **Scheduling:** this task, with 136.C33.
- **Done:** a sentence in DESIGN_DECISIONS' "The extent follows the cell size".

#### Last review findings (2026-12-07)

The third pass over `499df90b..HEAD` confirmed N1–N5 fixed, the bench trims free of behaviour
change, and C37 recorded. It found S1–S5.

#### 136.C38 — A tall placement is lost on reflow once its origin row is gone (S1)

- **Surfaced:** last review S1. `remap_placements` (`buffer/images.rs:1137-1166`) maps the origin row
  through `map_cell`, which returns `None` for a row before the old base, and then drops the
  placement. After C32, an image taller than the screen routinely outlives its evicted origin; a
  width change then deletes it (and frees an unnameable image) while its rows are still shown. An
  M3 origin (`region_top - clip.top`) names a row the image does not occupy, so a reflow moves it
  with unrelated text.
- **Approach:** remap through the first row the placement still shows (`origin + clip.top`, or the
  first retained covered row), then subtract the same offset.
- **Verification:** reflow tests for an evicted-origin tall image and for an M3 image.
- **Scheduling:** this task.
- **Done:** `remap_placements` maps through the first shown row, `origin + clip.top`, moved up to
  the oldest retained row when that row was evicted (`ReflowRemap::first_retained`). It then moves
  back by the same distance and keeps `clip`. A placement is lost when no shown row is retained, or,
  by the implementer's choice, when the new origin would fall before row 0 (the alternative was a
  misaligned clamp). `reflow_frees_the_sixel_whose_origin_row_was_already_evicted` asserted the old
  behaviour and is renamed and inverted. Mutation-checked.
- **The drop is accepted (orchestrator, 2026-12-07).** Moving the origin down and raising
  `clip.top` by the same amount would draw each shown row that many rows below its text, because the
  renderer draws image row `k` at `origin + k` (`image_geometry.rs:361`, `:490-491`). An aligned
  version needs an offset `RowClip` cannot express; M3 has the same limit and falls back to M2. No
  offset field is added.

#### 136.C39 — A derived row count cut to the cap is shorter than what is drawn (S2)

- **Surfaced:** last review S2. For `ExplicitColumns`, `kitty_placement_size` cuts the derived rows
  to `MAX_PLACEMENT_EXTENT`, but `image_geometry.rs:452-454` draws the height from the aspect,
  uncut. A 1×10000 px image with `c=10` on 8×16 cells derives 50 000 rows, stores 10 000 and draws
  about 50 000 rows' worth. The overflow is undamaged and drops out of the list.
- **Options:** (i) when a derived axis is cut, scale the given axis down in proportion, so the image
  keeps its aspect within the cap and `c` shrinks; (ii) clip the drawn quad to `size.rows ×
  cell_height` when the derived axis was cut, so the image keeps `c` and is cut at the cap.
- **Maintainer ruling (2026-12-07): (ii) clip.** The client's `c` is kept; a derived row count above
  the cap is cut to 10 000 and the drawn quad is clipped to the stored rows (one region for draw, clip
  and damage). Added to the cap's documented-difference entry.
- **Done:** `shown_window` (it replaces `row_clip_window`) cuts the quad at `rows × cell_height` when
  `size.rows` reached the cap, and at `cols × cell_width` when `size.cols` did. `ExplicitRows` can
  derive 40 000 columns from a wide image, so the width cut is real. `Quad::clipped` cuts the source
  in proportion, so the top or left of the image shows at its own scale. The Y offset spills after the
  clip. The clip applies only at the cap: below it the stored count is the picture rounded up, so the
  picture fits. Clipping every mode would truncate the picture for the frame or two between a GUI
  cell-size change and the terminal's rescaled snapshot. The only leniency left is that frame. Tests:
  both axes, the spill, a real put, the cap boundary, below-cap unchanged, and a pixel test.
  Mutation-checked.

#### 136.C40 — `Buffer::remove_placements_of_image` has no production caller (S3)

- **Approach:** make it `#[cfg(test)]`, or delete it and move its tests to the store API, as
  136.C28 did.
- **Scheduling:** this task.
- **Done:** `#[cfg(test)]`, with `drop_placements_of_images` inlined into it; its six test callers
  are unchanged.

#### 136.C41 — The "a font change makes no room" rule is only in the plan (S4)

- **Approach:** one sentence in KITTY_PROTOCOL_REFERENCE's cell-size paragraph.
- **Scheduling:** this task.
- **Done:** a sentence in the cell-size paragraph, and a "No room is made" bullet in
  DESIGN_DECISIONS.

#### 136.C42 — A rescaled margin clip can leave the page area in row terms (S5)

- **Surfaced:** last review S5. The C21 rescale converts an M3 or margin clip through pixels, so
  after a font change the shown rows of a region-aligned placement can reach outside the page area.
  Later margin scrolls then leave it alone. It stays consistent in pixels and bounded.
- **Approach:** document it (KITTY_PROTOCOL_REFERENCE cell-size paragraph and DESIGN_DECISIONS).
- **Scheduling:** this task.
- **Done:** in both documents.

#### Final reviewer check (2026-12-07)

The fourth pass over `e6f6cd98..HEAD` confirmed S1–S5 fixed. It found one nit: in
KITTY_PROTOCOL_REFERENCE's cap entry, "the client's `c` or `r` is kept" read as contradicting the
cut. Reworded to "a given `c` or `r` within the cap is kept" (this commit). Nothing else is open.
Scheduled: 136.C27 (manual test before merge), 136.C31 (the merge with Task 158) and 136.C37
(Task 156 Phase 2).

#### 136.C27 — `kitty_graphics.py` steps 17–20 not run in freminal (R14)

- **Scheduled:** the maintainer's manual test of the Task 136 branch before merge. The steps print
  their expected result. A GUI run is not possible from the task lane.
- **Maintainer run (2026-12-07):** every delete in the script lacked `a=d`, so it was a transmit
  (`a=t` is the default action) and freminal correctly answered `ENODATA:no payload`; nothing was
  deleted. Fixed in steps 15, 19 and 20 (`a=d,d=...`); no other control string relies on an unstated
  action. kitty sends no reply to a delete (its delete path returns no response), and freminal
  matches (`delete_never_answers`); the steps' expectations hold. No automated test or authored
  fuzz seed omits `a=d` (the `a=q,e=d,d=...` feature queries are correct as written). Step 13 now
  says it needs `[security] allow_kitty_file_transfer = true`. Steps 15, 19 and 20 to be re-run.
- **Step 15 `d=a` report (2026-12-08):** not a bug. A headless replay of the real step 2–4 and 15
  byte stream shows `d=a`/`d=A` take every placement on the live screen. At 31 rows both green
  images were already in the scrollback, which `d=a` leaves, as kitty does (its `d=a` filter keeps
  only placements reaching the live screen). Step 15 is now self-contained: it clears the screen,
  places its own three images (id 81 for `d=i`/`d=I`, ids 82 and 83 for `d=a`) on the live screen,
  and says that scrolled-back placements stay.
- **Done (2026-12-08):** the maintainer re-ran steps 15 (self-contained), 17, 18, 19 and 20 on
  `cedae1a1`; all behave as their descriptions say.

### Size

XL: 21 subtasks, of which 136.4–136.9 and 136.12–136.15 are each a full implementer pass
across two or three crates. About the size of Task 134.

## Task 137 — Keyboard Protocol Conformance (stub, v0.13.1)

**Goal.** The bytes emitted for every key event match the kitty keyboard protocol spec for every
flag combination, in legacy mode as well, with kitty's behaviour (`key_encoding.c`) as the
tie-breaker only where the spec is silent. (Reworded 2026-12-06 from "match kitty's
`key_encoding.c`", which contradicted the spec-first rule the 137.1 vectors follow.)

**Audit findings (B1–B18).**

- **B1 (high), Alt and Super never apply to text keys** (egui delivers `Event::Text`).
  Legacy Alt+text (ESC prefix, `?1036`/`?1039`, macOS Option as Alt) moved to Task 147.24.
  Super on text keys, Alt+Backspace (B3) and the kitty-protocol encoding remain here.
- **B2 (high), modified Enter is dropped entirely** (`gui/terminal/input.rs:1894-1899`).
- **B3 (high), Enter/Tab/Backspace/Escape carry no modifiers.** Shift+Tab sends HT instead of
  `CSI Z`. The terminfo entry declares `kcbt=\E[Z` (Task 151), so fixing B3 makes it
  true; the Task 151 table-of-truth test then moves `kcbt` out of `DECLARED_NOT_SENT`.
- **B4 (high), key identity comes from typed text.**
  - Non-ASCII text is emitted as one `CSI u` per UTF-8 byte. (Fixed for flag 8 by the Task 147
    review, A5: one `CSI codepoint u` per character. The flag-4 shifted key for non-ASCII is
    still missing.)
  - Shifted symbols lose Shift and use the wrong code.
  - Caps Lock is inferred as Shift.
  - Text-key repeat is reported as press.
- **B5, the flag-4 shifted key is always emitted.** The base-layout key is faked, and the
  shifted table is hard-coded US-QWERTY. Tests pin the wrong output.
- **B6, `Ctrl(c)` hard-codes modifier 5.**
- **B7, Ctrl+digit and Ctrl+punctuation** emit raw C0 bytes under flag 1, or are dropped.
- **B8, unmodified F1–F4 and DECCKM arrows** keep SS3 under flags 1 and 8.
- **B9, Enter/Tab/Backspace emit release/repeat without flag 8.**
- **B10, flag 2 alone is inert.**
- **B11, keypad regressions** from the raw intercept: NumLock-off navigation keys and
  text-producing keypad keys sent as `CSI u`. The "DECKPAM ignored" half moved to Task 147.5
  (legacy application keypad sends SS3).
- **B12, F13–F35 are unreachable from the GUI.**
- **B13, legacy modified F3 is sent as `CSI 1;mR`.**
- **B14, modifier-key events** likely carry stale modifier bits on Wayland.
- **B15, double alt-screen entry loses the main stack** (fixed in Task 131).
- **B16, the release path reconstructs inputs lossily.**
- **Missing keys:** hyper/meta bits and keys, AltGr (ISO_LEVEL3), and six media keys.
  These are available as winit logical keys.
- **Lock bits remain reverted** (114.11). winit still exposes no lock state (PR #4244 is
  open).

**Scope sketch.** Work items K0–K14:

- K0, a characterisation harness first: synthetic egui events across a flag matrix, with
  golden vectors from `key_encoding.c`;
- K1, a key-event model;
- K2–K11, fixes to the encoder and the GUI layer;
- K12, docs;
- K13, IME, coordinated with Task 88;
- K14, lock-key events (the event half only).

**Hard gate: architecture sign-off required before decomposition.** The fix needs key
identity at the GUI boundary (logical key without modifiers, text with all modifiers,
location, physical key). There are two options:

- (a) widen the Task 114 raw-winit intercept to all key events, reversing a Task 114 durable
  decision;
- (b) stay on egui (pinned at 0.37.0; `Event::Key.physical_key`) plus a small windowing side-channel.

This is a `freminal-architecture` and `autonomy-boundaries` stop.

**Open questions.**

- (a) vs (b) above.
- Ctrl+`-` maps to 0x1F (xterm) or `-` (kitty spec).
- Shipping CapsLock/NumLock/ScrollLock key events under flag 8 without the lock bits.

**Routed from the Task 147 review (2026-11-20).** A12/B5: the application keypad sends
`SS3 <final>` with no modifier parameter (xterm adds one, `input.c:1394-1396`), and VT52
keypad keys need `ESC ? <final>` (`input.c:855-859`). B10: under `modifyOtherKeys`, xterm sends
some Alt+letter combinations as `CSI 27 ; mod ; code ~`; freminal always uses the ESC prefix.

**Routed from PR #589 review (R33, 2026-11-20):** broadcast input encodes a key once, with the
active pane's modes, and sends those bytes to every target pane. A target in a different mode
(DECCKM, keypad, kitty flags, and since 147.4 S8C1T framing) gets bytes for the wrong mode.
The fix is to send the logical key and encode it per destination, which is the same
key-identity boundary this task decides.

**Also routed (2026-11-20):** under kitty flags 1 and 8, Alt+text is sent as `CSI <cp> u`
without the Alt modifier (`;3`). Under flags 8 and 16, `associated_text` is the whole `Event::Text`
(`gui/terminal/input.rs`), so a multi-character commit (`ab`, an IME string) repeats the full
text on every per-character `CSI u`.

### Architecture (decided at activation: option (b), widened)

`freminal-windowing` builds a plain-data `KeyRecord` for every `WindowEvent::KeyboardInput`
it forwards to egui-winit, and hands it to the app through a new `App::on_key_record` hook
(default no-op). The record carries winit's identity: physical key code, location, logical
key, key without modifiers, text, text with all modifiers, press/release, repeat, and
per-side modifier state. Windowing makes no input-policy decision. The GUI queues records on
`PerWindowState` and correlates them with the frame's egui `Event::Key` / `Event::Text`.
egui stays the translator for the binding map, overlays, IME and text widgets; the Task 114
raw intercept for egui-blocked keys is unchanged and those keys get no record.

Broadcast input (R33) is fixed in Phase 2 by encoding per destination pane on the GUI thread,
from each pane's own snapshot modes. No new PTY channel is needed.

Phase 1 covers 137.1–137.4 below. K2–K14 (the encoder and GUI fixes) are decomposed in
Phase 2 against the seam as built, on `task-137/keyboard-encoder`.

### Subtasks (Phase 1: harness and seam)

Verification, prohibitions and stop condition are as for Task 134's subtasks.

#### 137.1 — Audit: golden vectors, egui-winit emission, side modifiers (READ-ONLY)

Scope: read-only. `freminal-terminal-emulator/src/input.rs`, `freminal/src/gui/terminal/`,
`freminal-windowing/src/`, the `egui-winit` 0.37.0 and `winit` 0.30.13 sources, the kitty
keyboard spec, xterm `ctlseqs`, and kitty's `key_encoding.c` as tie-breaker only (GPLv3:
record expected bytes as data, copy no code).

Deliverable:

1. A golden-vector table: key × modifiers × event type × kitty flags (0, 1, 2, 4, 8, 16 and
   the combinations kitty tests) × relevant legacy modes (DECCKM, DECKPAM, `?1036`) →
   expected bytes. Cover text keys (ASCII, shifted symbols, non-ASCII), Enter / Tab /
   Backspace / Escape, F1–F35, arrows, keypad, modifier keys, media keys and the Ctrl
   mapping table. Each row cites its source (spec section, or kitty code as tie-breaker).
2. egui-winit 0.37's emission rules per `KeyboardInput`: when it emits `Event::Key`,
   `Event::Text`, both or neither (IME, Ctrl/Command text suppression, copy/cut/paste
   events), their order, and whether its winit-key-to-`egui::Key` translation is public.
   From this, the exact correlation rule between a `KeyRecord` and egui's events.
3. The per-side modifier source: tracking AltLeft/AltRight (and Shift, Control, Super) from
   physical key events, versus winit's `Modifiers::lalt_state()` etc., per platform; and the
   reset rules (focus loss, `ModifiersChanged` clearing an aggregate modifier).
4. kitty 0.50.0 and 0.51.0 changelog: any keyboard protocol change.

Stop after reporting. The orchestrator writes the findings into 137.2–137.4.

**Done** (2026-11-23): findings below. A stop condition was raised for D1–D4 and resolved by
the orchestrator decision that follows.

**Orchestrator decision 2026-11-23 (binding):**

- **D1, approved.**
  - **The mechanism.** Windowing records which egui events each forwarded `KeyboardInput`
    produced. It measures the event-count delta around `winit_state.on_window_event` in
    `EguiState::on_window_event`, and stores the results as indices into that pass's
    `RawInput::events`.
  - **The record.** `KeyRecord` gains `emitted`: typed optional `Key`, `Text` and
    Copy/Cut/Paste indices, as typed fields or an enum, with no bools. It also gains
    `origin: KeyOrigin { Physical, FocusSynthesized }`.
  - **Coverage.** Every forwarded event gets one record, even when it emitted nothing.
  - **Test.** A windowing test proves the indices for:
    - a plain key;
    - a key with text;
    - Ctrl+C (Copy);
    - an unmapped key (Text only);
    - an IME-processed key (nothing).
  - **Stop condition.** If the count delta proves unsound, stop and report. An example would
    be egui-winit emitting an event for one winit event while handling another.
- **D2.** `ModifierSide::Unknown`, counted as held.
- **D3.** The state is window-level. The three fixes are deliberate, separately tested
  behaviour changes: inactive pane, suppressor frames, and a Super already held at
  focus-in. Every sequence today handles correctly is unchanged, pinned by the existing
  Super tests left as they are.
- **D4, approved as recommended.**
  - A test-local key-event description, with `lower_today` reproducing what the GUI sends
    now.
  - The four lists: `KNOWN_DEVIATIONS`, `OPEN`, `ACCEPTED_DIVERGENCES` and
    `UNREPRESENTABLE`.
  - An empty modifier field (`;;`) is compared as `1`.
- **Scope widenings, approved.**
  - **137.3:** `freminal-windowing/src/egui_integration.rs`.
  - **137.4:**
    - Matching Copy, Cut and Paste.
    - Taking the record queue at the top of `update`, once per window per pass.
    - Switching the raw-key path's `super_pressed()` read in `app_impl.rs` to the
      window-level state.

**Findings (2026-11-23).** Read from source: egui 0.37.0, egui-winit 0.37.0 and winit 0.30.13
(the lockfile). The golden vectors are
in "137.1 golden vectors" below.

_Item 2: egui-winit 0.37 emission per `KeyboardInput`_ (`State::on_window_event`,
`on_keyboard_input`).

- A synthetic press (X11 and Windows focus-in) emits nothing. Synthetic releases are
  forwarded. Wayland and macOS never send synthetic key events.
- On Windows, while a focused egui `TextEdit` has IME allowed, a `Named::Process` press and
  its release emit nothing. The terminal widget never enables IME.
- Clipboard shortcuts (`clipboard_shortcuts` defaults to on and freminal never changes it)
  emit `Event::Cut`, `Event::Copy`, `Event::Paste`, `Event::PasteImage` or nothing (paste with
  an empty clipboard). They never emit `Event::Key` or `Event::Text`. This covers Ctrl/Cmd+X,
  C and V with no other modifier, the named Cut/Copy/Paste keys, and on Windows Shift+Delete,
  Ctrl+Insert and Shift+Insert.
- Otherwise `Event::Key` is pushed for every press, repeat and release that has a mapping.
  The key is the logical key, falling back to the physical key. egui computes `repeat`
  itself.
- `Event::Text` follows the `Key` only on a press or repeat with no Ctrl or Command held,
  and only when the text (`text`, falling back to `logical_key.to_text()`) is non-empty and
  printable. Alt does not suppress it. An unmapped key with printable text yields
  `Event::Text` alone.
- IME produces `Event::Ime` from `WindowEvent::Ime`, never from a `KeyboardInput`.
- `Event::Key` carries nothing that identifies the winit event (no serial, scancode or
  location). The winit-to-`egui::Key` tables and the predicates (`is_printable_char`,
  `is_*_command`) are private. `State::egui_input()` is public.
- `freminal` reads `input.raw.events`, which widgets cannot consume, so a focused widget
  never hides an event.

_Consequence: positional correlation is not reliable._ Matching records to events in order
needs a predictor of the rules above. That predictor depends on private tables, `allow_ime`
and whether the clipboard held text, and it desynchronises permanently after one miss.
Matching on (`egui::Key`, pressed) is ambiguous within a frame. Matching text by string fails
because the text can come from `logical_key.to_text()`. **This is a stop condition for 137.2,
reported 2026-11-23.** The recommended fix (decision D1 below) makes windowing record which
egui events each forwarded `KeyboardInput` produced, by index into the frame's
`RawInput::events`. It reads the length before and after `winit_state.on_window_event` in
`EguiState::on_window_event` (`egui_integration.rs`). Windowing still makes no policy
decision; it reports what egui-winit did.

The GUI-side failure modes the 137.4 design must handle:

- **Frames where the widget does not run its input path.** These are suppressors (modal,
  context menu, search, history, scrollbar drag), inactive panes, and early returns in
  `update`.
- **Multi-pass frames.** `App::update` runs once per egui pass, and later passes see an empty
  `events`.
- **Multiple windows.** The settings window has no `PerWindowState`.
- **Unbounded growth.** Records accumulate for a window whose frames do not run.

The queue is therefore taken once per window per frame, at the top of `update` before any
early return. It is resolved into `Vec<Option<KeyIdentity>>` parallel to `raw.events` and
dropped at the end of the frame.

_Item 3: per-side modifiers._ winit's `Modifiers::l*_state()` / `r*_state()` is populated
only on macOS (and Orbital). On X11, Wayland and Windows it is always `Unknown`, and winit's
docs say it is not a source of truth. On X11, Wayland and macOS a modifier key's own event is
ordered before its `ModifiersChanged`, which is the root of B14. **No new dependency is
needed on any platform:** per-side state is tracked from physical key events. The tracker
algorithm, pinned for 137.3:

1. **Every `KeyboardInput` before it is forwarded, synthetic events included.**
   - Synthetic presses repopulate the state on focus-in on X11 and Windows.
   - A press sets the bit, a release clears it, and a repeat changes nothing.
   - Classify by the logical key: `Named::{Shift, Control, Alt, Super}`.
   - `Named::AltGraph` is not Alt. On Windows and X11, the aggregate Alt and Control are
     false while AltGr is held, so tracking it as Alt would be reconciled away.
   - The side comes from the physical code, or from `KeyLocation` when the code is
     `Unidentified`.
2. **`ModifiersChanged(state)`.**
   - A modifier whose aggregate is false clears both sides. This handles a release that
     happened outside the window.
   - Sides are never set from the aggregate.
   - On macOS only, a modifier whose `l*`/`r*_state()` is `Pressed` takes its sides from
     winit.
3. **`Focused(false)`** clears everything. `Focused(true)` clears nothing.
4. **Timing.** The record's `SideModifiers` is the state after the record's own event, so a
   modifier press shows itself held.
5. **Aggregate held, side unknown.** Example: Wayland, with Super pressed before focus
   arrived. `ModifierSide { None, Left, Right, Both }` cannot say this. See decision D2.

`winit::event::KeyEvent` cannot be constructed in tests (private `platform_specific`). The
tracker and the record builder are therefore pure functions over plain data, and only a thin
`from_winit` adapter stays untested.

_Hook shape (137.3)._

- The hook follows the existing `raw_input_hook` / `on_raw_key_event` style:
  `fn on_key_record(&mut self, _window_id: WindowId, _record: KeyRecord) {}`.
- `KeyRecord` is `Clone` plain data, exported from `lib.rs` beside `RawKeyEvent`.
- It is built only on the forward path, `event_loop.rs` "forward to egui-winit". That excludes
  the pointer fast path, the Wayland paste intercept that injected a paste, and the Task 114
  blocked-key intercept.
- `EguiState::on_window_event` returns the record with its `EventResponse`, and the event
  loop calls the hook in the same block.

_`SuperKeyState` today (137.4)._

- **Storage.** It is two bools (`left`, `right`) read only through `any()`. It is held per
  pane in `PaneRenderCache`, carried through `InputCarryState`, and set from
  `Event::Key { SuperLeft | SuperRight }` in event order, so a Super press sees its own bit.
- **Focus loss** resets it.
- **Readers.**
  - Every `egui_mods_to_key_modifiers` call in `input.rs`.
  - `PaneRenderCache::super_pressed()`, which feeds `drain_pending_raw_keys` from
    `app_impl.rs`.
- **Behaviours it gets wrong today.**
  - It is updated only for the active pane, so a pane activated while Super is held starts
    stale.
  - It is not updated during suppressor frames.
  - On X11 and Windows it misses a Super that was already held at focus-in, because
    egui-winit drops synthetic presses.
- A window-level, key-event-driven source fixes all three. That conflicts with "identical
  behaviour"; see decision D3.

_Item 4: kitty 0.50.0, 0.51.0 and 0.51.1._ No entry changes the keyboard protocol or key
encoding. The IME entries are candidate-window UI. The keyboard-protocol page changed once
since 0.49.2: an implementers-list addition. The last substantive `key_encoding.c` change
(2026-08-04, a buffer clamp) predates the baseline.

_Decisions needed before 137.2 (reported to the orchestrator 2026-11-23)._

- **D1, correlation by emitted-event index.**
  - `KeyRecord` gains `emitted: EmittedEvents`, holding optional indices of the `Key`, the
    `Text`, and a clipboard event (`ClipboardEvent { Cut, Copy, Paste }`).
  - Each index is a position in the next `take_egui_input()` events.
  - It also gains `origin: KeyOrigin { Physical, FocusSynthesized }`.
  - A record is still emitted for every forwarded `KeyboardInput`, including those that
    produced no egui event. Recommended.
  - Rejected alternatives: mirroring egui-winit's rules (drifts on every egui upgrade);
    building egui events ourselves (that is option (a)); a heuristic FIFO with resync.
- **D2, side unknown.**
  - Recommended: add a fifth variant, `ModifierSide::Unknown`, meaning "held per the
    aggregate, side not observed". `held()` treats it as held.
  - The alternative keeps the four variants and reports `None`, which matches today's Super
    behaviour on Wayland.
- **D3, what "identical" means for 137.4.**
  - Recommended: state becomes window-level and record-driven. It must agree with today on
    every sequence today's path gets right: same-frame ordering, a press seeing its own bit,
    focus loss clearing, and one side's release keeping `any()` true.
  - The three fixes above are recorded as deliberate deltas, each with a test.
  - The alternative keeps per-pane, active-pane-only semantics bit for bit.
- **D4, vector representation in 137.2.**
  - Recommended: a harness-local key-event description, independent of freminal types,
    plus a `lower_today` function that reproduces what the GUI sends today. Its outcomes
    are inputs, dropped, or unrepresentable.
  - About 40% of the vectors cannot be expressed as a `TerminalInput` today. A
    `TerminalInput`-native table would silently drop them from the ratchet.
  - Three more lists sit beside `KNOWN_DEVIATIONS`:
    - `OPEN`: vectors whose expected bytes are an open question (Q1–Q14 below). The test
      records which candidate freminal produces.
    - `ACCEPTED_DIVERGENCES`: spec-permitted policy (Q13).
    - `UNREPRESENTABLE`: asserted as unrepresentable, tagged, never skipped.
  - Each `KNOWN_DEVIATIONS` entry stores today's bytes, so a change that is still wrong is
    visible.
  - Bytes are compared after normalising an empty modifier field (`;;`) to `1`, which the
    spec defines as equivalent.
- **D5, the open semantic questions (Q1–Q14).** These do not block 137.2, which lists them
  under `OPEN`. They are Phase 2 decisions.

**137.1 golden vectors.** The tables below are the vectors.

Sources:

- **S** is the kitty keyboard spec.
- **K** is a kitty tie-breaker. Bytes were observed from `key_encoding.c` and
  `kitty_tests/keys.py` and recorded as data only (GPLv3; nothing copied).
- **X** is xterm ctlseqs, which governs flags 0.

Notation:

- Events: P press, R repeat, L release.
- Modifiers: S shift, A alt, C ctrl, U super, H hyper, M meta, cl caps lock, nl num lock.
  The modifier parameter is 1 plus the bits.
- Modes: `DK` DECCKM set, `KP` DECKPAM set.

The "today" column is freminal's output read from code. ✓ is a match; ✗ is a mismatch,
followed by its audit tag. Tags N1–N6 are new findings, listed after the tables. In the
"expr" column, `N-*` means the event cannot be expressed as a `TerminalInput` today:

- `N-mods`: no modifiers on text keys.
- `N-id`: no unshifted, shifted or base-layout key identity.
- `N-nav`: Enter, Tab, Backspace and Escape carry no modifiers.
- `N-text0`: no pure-text (key number 0) event.
- `N-lock`: the GUI has no source for lock state.
- `N-key`: the GUI cannot deliver the key.

Text keys (US QWERTY):

| id  | event                   | flags      | expected                   | src    | today                    | expr   |
| --- | ----------------------- | ---------- | -------------------------- | ------ | ------------------------ | ------ |
| A01 | a P t=a                 | 0, 1, 2, 4 | `a`                        | S      | ✓                        | Y      |
| A04 | a P                     | 8, 4\|8    | `\e[97u`                   | S      | ✓                        | Y      |
| A05 | a P t=a                 | 8\|16      | `\e[97;;97u`               | S      | ✓ (`;1;`, normalised)    | Y      |
| A07 | S+a P t=A               | 0, 1, 1\|4 | `A`                        | S      | ✓                        | Y      |
| A09 | S+a P t=A               | 8          | `\e[97;2u`                 | S      | ✓                        | Y      |
| A10 | S+a P t=A               | 8\|16      | `\e[97;2;65u`              | S      | ✓                        | Y      |
| A11 | S+a P t=A               | 4\|8       | `\e[97:65;2u`              | S, K   | `\e[97:65:97;2u` ✗B5     | Y~     |
| A12 | S+a P t=A               | 4\|8\|16   | `\e[97:65;2;65u`           | S, K   | ✗B5                      | Y~     |
| A13 | S+a R                   | 2\|8       | `\e[97;2:2u`               | S      | GUI sends press ✗B4      | Y      |
| A14 | a R                     | 2\|8       | `\e[97;1:2u`               | S      | GUI sends press ✗B4      | Y      |
| A15 | a L                     | 2\|8       | `\e[97;1:3u`               | S      | ✓                        | Y      |
| A16 | a R t=a                 | 1\|2       | `a`                        | S, K   | encoder `\e[97;1:2u` ✗B4 | Y      |
| A17 | a L                     | 1\|2, 2    | open Q3                    | S vs K | —                        | Y      |
| A19 | a L                     | 8, 1       | nothing                    | K      | encoder press bytes ✗N2  | Y      |
| A21 | C+a P                   | 0, 2       | `\x01`                     | S, X   | ✓                        | Y      |
| A22 | C+a P                   | 1, 8, 1\|4 | `\e[97;5u`                 | S      | ✓                        | Y      |
| A25 | C+a R, L                | 1\|2       | `\e[97;5:2u`, `\e[97;5:3u` | S      | ✓                        | Y      |
| A26 | C+S+a P                 | 0          | `\e[97;6u`                 | S, K   | `\x01` ✗B6               | N-mods |
| A27 | C+S+a P                 | 1, 8       | `\e[97;6u`                 | S      | `\e[97;5u` ✗B6           | N-mods |
| A28 | C+S+a P                 | 1\|4, 4    | `\e[97:65;6u`              | S, K   | ✗B6                      | N-mods |
| A30 | A+a P                   | 0          | `\ea`                      | S, X   | ✓                        | Y      |
| A31 | A+a P                   | 1, 1\|4    | `\e[97;3u`                 | S      | `a` ✗B1                  | N-mods |
| A32 | A+a P                   | 8, 4\|8    | `\e[97;3u`                 | S      | `\e[97u` ✗B1             | N-mods |
| A34 | S+A+a P t=A             | 0          | `\eA`                      | S      | ✓                        | Y      |
| A35 | S+A+a P                 | 1          | `\e[97;4u`                 | S      | `A` ✗B1                  | N-mods |
| A36 | S+A+a P                 | 1\|4       | `\e[97:65;4u`              | S      | `A` ✗B1                  | N-mods |
| A37 | C+A+a P                 | 0          | `\e\x01`                   | S, K   | `\x01` ✗B6               | N-mods |
| A38 | C+A+a P                 | 1, 8       | `\e[97;7u`                 | S      | `\e[97;5u` ✗B6           | N-mods |
| A39 | U+a P                   | 0, 1, 8    | `\e[97;9u`                 | S, K   | `a` / `\e[97u` ✗B1       | N-mods |
| A41 | U+S+a P                 | 1          | `\e[97;10u`                | S      | `A` ✗B1                  | N-mods |
| A42 | H+a P, M+a P            | 1          | `\e[97;17u`, `\e[97;33u`   | S      | no source ✗MISSING-KEYS  | N-key  |
| A44 | cl+a P t=A              | 0, 1       | `A`                        | S      | ✓                        | Y      |
| A46 | cl+a P t=A              | 8          | `\e[97;65u`                | S, K   | `\e[97;2u` ✗B4           | N-lock |
| A47 | cl+a P t=A              | 8\|16      | `\e[97;65;65u`             | S, K   | `\e[97;2;65u` ✗B4        | N-lock |
| A48 | cl+S+a P t=a            | 8          | `\e[97;66u`                | S      | `\e[97u` ✗B4             | N-lock |
| A49 | cl+C+a P                | 1          | `\e[97;69u`                | S, K   | `\e[97;5u` ✗LOCK-114.11  | N-lock |
| A50 | S+1 P t=!               | 0, 1       | `!`                        | S      | ✓                        | Y      |
| A51 | S+1 P t=!               | 8          | `\e[49;2u`                 | S      | `\e[33u` ✗B4             | N-id   |
| A52 | S+1 P t=!               | 8\|16      | `\e[49;2;33u`              | S      | `\e[33;1;33u` ✗B4        | N-id   |
| A53 | S+1 P                   | 4\|8       | `\e[49:33;2u`              | S      | `\e[33u` ✗B4             | N-id   |
| A54 | S+; P t=:               | 8          | `\e[59;2u`                 | S      | `\e[58u` ✗B4             | N-id   |
| A56 | C+S+= P (US)            | 1\|4       | `\e[61:43;6u`              | S      | dropped ✗B7              | N-id   |
| A57 | C++ (QWERTZ, unshifted) | 1\|4       | `\e[43;5u`                 | S      | dropped ✗B7              | N-id   |
| A58 | Space P                 | 0, 1       | space                      | S      | ✓                        | Y      |
| A59 | Space P                 | 8          | `\e[32u`                   | S      | ✓                        | Y      |
| A60 | S+Space P               | 8          | `\e[32;2u`                 | S      | `\e[32u` ✗B4             | N-mods |
| A61 | A+Space P               | 0          | `\e` space                 | S      | ✓                        | Y      |
| A62 | C+A+Space P             | 0          | `\e\x00`                   | S      | `\x00` ✗B6               | N-mods |
| A63 | C+Space P               | 0          | `\x00`                     | S      | ✓                        | Y      |
| A64 | C+Space P               | 1          | `\e[32;5u`                 | S, K   | ✓                        | Y      |
| A66 | C+S+Space P             | 1          | `\e[32;6u`                 | S      | `\e[32;5u` ✗B6           | N-mods |

Ctrl mapping (flags 1 and 8 expect `\e[<unshifted code point>;5u`):

| id  | key (C+)                      | legacy expected                                   | today legacy | today flag 1 |
| --- | ----------------------------- | ------------------------------------------------- | ------------ | ------------ |
| C01 | a–z (incl. i, m, h)           | 0x01–0x1A                                         | ✓            | ✓            |
| C03 | j                             | 0x0A                                              | ✓            | `\n` ✗N1     |
| C04 | `[` `\` `]` Space             | 0x1B 0x1C 0x1D 0x00                               | ✓            | ✓            |
| C08 | 0, 1, 9                       | the digit itself                                  | dropped ✗B7  | dropped ✗B7  |
| C10 | 2–8                           | 0x00 0x1B 0x1C 0x1D 0x1E 0x1F 0x7F                | ✓            | raw C0 ✗B7   |
| C18 | `/`                           | 0x1F                                              | ✓            | raw ✗B7      |
| C19 | `-`                           | open Q1 (`-` per S/K; 0x1F per X)                 | 0x1F         | raw 0x1F ✗B7 |
| C20 | `=` `;` `'` `,` `.` `` ` ``   | the character itself (S, K)                       | dropped ✗B7  | dropped ✗B7  |
| C21 | S+`/` S+2 S+6 S+`-` S+`` ` `` | open Q2 (C0 per S table/K; CSI u `;6` per S rule) | varies ✗B7   | raw ✗B7      |
| C26 | C+A+`[`                       | `\e\x1b`                                          | `\x1b` ✗B6   | `;5u` ✗B6    |
| C27 | C+S+x                         | `\e[120;6u`                                       | dropped ✗B6  | dropped ✗B6  |
| C28 | C+c, C+x (Copy/Cut events)    | 0x03, 0x18                                        | ✓            | ✓            |

Enter, Tab, Backspace and Escape (DECBKM reset), legacy flag 0. Today: Enter with any modifier
is dropped (✗B2); Escape and Backspace ignore modifiers (✗B3); Tab with Ctrl is ✓ and every
other modified Tab sends `\t` (✗B3). Every modified case is `N-nav`.

| key       | none   | C      | A        | S      | C+S    | A+S      | C+A      |
| --------- | ------ | ------ | -------- | ------ | ------ | -------- | -------- |
| Enter     | `\r`   | `\r`   | `\e\r`   | `\r`   | `\r`   | `\e\r`   | `\e\r`   |
| Escape    | `\e`   | `\e`   | `\e\e`   | `\e`   | `\e`   | `\e\e`   | `\e\e`   |
| Backspace | `\x7f` | `\x08` | `\e\x7f` | `\x7f` | `\x08` | `\e\x7f` | `\e\x08` |
| Tab       | `\t`   | `\t`   | `\e\t`   | `\e[Z` | `\e[Z` | `\e\e[Z` | `\e\t`   |

| id  | event                                        | flags  | expected                                                           | src  | today             |
| --- | -------------------------------------------- | ------ | ------------------------------------------------------------------ | ---- | ----------------- |
| E00 | Enter/Tab/BS/Esc with S, C, A, C+S, A+S, C+A | 1, 8   | `\e[13;Mu` / `\e[9;Mu` / `\e[127;Mu` / `\e[27;Mu` (Q14 for flag 1) | S, K | ✗B2 / ✗B3         |
| E01 | Enter, Tab, Backspace P unmodified           | 1\|2   | `\r`, `\t`, `\x7f`                                                 | S    | ✓                 |
| E02 | Enter R                                      | 1\|2   | `\r`                                                               | K    | `\e[13u` ✗B9      |
| E03 | Enter L                                      | 1\|2   | nothing                                                            | S    | `\e[13;1:3u` ✗B9  |
| E04 | Enter L                                      | 1, 8   | nothing                                                            | K    | `\e[13u` ✗B9      |
| E05 | Enter P, R, L                                | 2\|8   | `\e[13u`, `\e[13;1:2u`, `\e[13;1:3u`                               | S    | ✓                 |
| E07 | Tab, Backspace as E02–E04                    | as E02 | as E02–E04                                                         | S, K | ✗B9               |
| E08 | Escape P, R, L                               | 1\|2   | `\e[27u`, `\e[27;1:2u`, `\e[27;1:3u`                               | S    | ✓                 |
| E09 | S+Enter L                                    | 2\|8   | `\e[13;2:3u`                                                       | S    | `\e[13;1:3u` ✗B16 |
| E10 | Backspace, DECBKM set                        | 0, 1   | `\x08`                                                             | X, S | ✓                 |
| E12 | Backspace, DECBKM set                        | 8      | `\e[127u`                                                          | S, K | ✓                 |
| E13 | C+Backspace, DECBKM set                      | 0      | open Q9                                                            | S    | ✗B3               |
| E14 | Enter, LNM set                               | 0, 1   | `\r\n`                                                             | X    | ✓                 |
| E15 | Escape, `?7727` set                          | 0      | `\e[27;1;27~`                                                      | —    | ✓                 |
| E16 | Enter with only cl or nl                     | 1\|2   | `\r`                                                               | K    | N-lock            |

Function keys:

| id  | event                     | flags      | expected                               | src    | today               |
| --- | ------------------------- | ---------- | -------------------------------------- | ------ | ------------------- |
| F01 | F1, F2, F3, F4            | 0          | `\eOP`, `\eOQ`, `\eOR`, `\eOS`         | S, X   | ✓                   |
| F03 | F1, F2, F4                | 1, 8, 1\|2 | `\e[P`, `\e[Q`, `\e[S`                 | S      | SS3 ✗B8             |
| F04 | F3                        | 1, 8       | `\e[13~`                               | S      | ✓                   |
| F05 | F5–F12                    | 0, 1, 8    | `\e[15~` 17 18 19 20 21 23 24          | S      | ✓                   |
| F06 | S+F1, S+F2, S+F4          | 0          | `\e[1;2P`, `\e[1;2Q`, `\e[1;2S`        | S, X   | ✓                   |
| F07 | S+F3                      | 0          | open Q10 (`\e[13;2~` S/K; `\e[1;2R` X) | S vs X | `\e[1;2R` ✗B13      |
| F08 | C+F3                      | 1, 8       | `\e[13;5~`                             | S      | ✓                   |
| F09 | S+F5; C+S+F12; C+A+S+U+F5 | 1          | `\e[15;2~`; `\e[24;6~`; `\e[15;16~`    | S      | ✓                   |
| F11 | F1 R, L                   | 1\|2       | `\e[1;1:2P`, `\e[1;1:3P`               | S      | ✓                   |
| F12 | F3 L; F5 L                | 1\|2       | `\e[13;1:3~`; `\e[15;1:3~`             | S      | ✓                   |
| F13 | F1 P, L                   | 2          | `\e[P`, `\e[1;1:3P` (Q6)               | K      | `\eOP` ✗B10         |
| F14 | F1 P                      | 4, 16      | `\eOP`                                 | K      | ✓                   |
| F15 | F13, F20, F35             | 1, 8       | `\e[57376u`, `\e[57383u`, `\e[57398u`  | S      | encoder ✓; GUI ✗B12 |
| F17 | S+F13; F13 L              | 1; 1\|2    | `\e[57376;2u`; `\e[57376;1:3u`         | S      | encoder ✓; GUI ✗B12 |
| F19 | F13                       | 0          | policy Q13 (K sends `\e[57376u`)       | S/K    | nothing             |

Navigation:

| id  | event                                | flags      | modes | expected                                | src  | today    |
| --- | ------------------------------------ | ---------- | ----- | --------------------------------------- | ---- | -------- |
| N01 | Up, Down, Right, Left                | 0          | —     | `\e[A` `\e[B` `\e[C` `\e[D`             | S, X | ✓        |
| N02 | same                                 | 0          | DK    | `\eOA` `\eOB` `\eOC` `\eOD`             | S, X | ✓        |
| N03 | same                                 | 1, 8       | —     | `\e[A` …                                | S    | ✓        |
| N04 | same                                 | 1, 8, 1\|2 | DK    | `\e[A` …                                | S, K | SS3 ✗B8  |
| N05 | same                                 | 2          | DK    | `\e[A` … (Q6)                           | K    | SS3 ✗B10 |
| N06 | same                                 | 4, 16      | DK    | `\eOA` …                                | K    | ✓        |
| N07 | Home, End                            | 0          | —, DK | `\e[H` `\e[F`; `\eOH` `\eOF`            | S, X | ✓        |
| N08 | Home, End                            | 1, 8       | DK    | `\e[H`, `\e[F`                          | S    | SS3 ✗B8  |
| N09 | C+Up                                 | any        | any   | `\e[1;5A`                               | S, X | ✓        |
| N10 | S+Right, A+Right, C+S+Right, U+Right | any        | any   | `\e[1;2C` `\e[1;3C` `\e[1;6C` `\e[1;9C` | S    | ✓        |
| N11 | Up R, L; C+Up R                      | 1\|2       | any   | `\e[1;1:2A`, `\e[1;1:3A`; `\e[1;5:2A`   | S    | ✓        |
| N13 | Insert, Delete, PageUp, PageDown     | 0, 1, 8    | any   | `\e[2~` `\e[3~` `\e[5~` `\e[6~`         | S    | ✓        |
| N14 | S+Delete; C+PageUp                   | any        | any   | `\e[3;2~`; `\e[5;5~`                    | S    | ✓        |
| N15 | Delete R, L                          | 1\|2       | any   | `\e[3;1:2~`, `\e[3;1:3~`                | S    | ✓        |

Keypad:

| id  | event                                       | flags / modes | expected                                         | src  | today                    |
| --- | ------------------------------------------- | ------------- | ------------------------------------------------ | ---- | ------------------------ |
| P01 | KP5 nl t=5                                  | 0             | `5`                                              | S    | ✓                        |
| P02 | KP5 nl                                      | 0, KP         | open Q4 (X: NumLock overrides KP)                | X    | `\eOu`; N-lock           |
| P03 | KP5 nl t=5                                  | 1             | `5`                                              | S, K | `\e[57404u` ✗B11         |
| P04 | KP5 NumLock off (Begin)                     | 0             | `\e[E`                                           | X    | `5` ✗B11                 |
| P05 | KP5 nl                                      | 8             | `\e[57404;129u`                                  | S    | `\e[57404u` ✗LOCK-114.11 |
| P07 | S+KP5                                       | 1             | `\e[57404;2u`                                    | S    | ✓                        |
| P08 | KP Enter                                    | 0; 0 KP; 1, 8 | `\r`; `\eOM`; `\e[57414u`                        | S, X | ✓                        |
| P10 | KP8 NumLock off (KP Up)                     | 0; 0 DK       | `\e[A`; `\eOA`                                   | S, K | `8` ✗B11                 |
| P11 | KP8 NumLock off (KP Up)                     | 1, 8          | `\e[57419u`                                      | S    | `\e[57407u` ✗B11         |
| P12 | KP Home End PgUp PgDn Ins Del (NumLock off) | 1             | `\e[57423u` 57424 57421 57422 57425 57426        | S    | digit code points ✗B11   |
| P13 | KP Delete (NumLock off)                     | 0             | `\e[3~`                                          | S, X | `.` ✗B11                 |
| P14 | KP + - * / . = ,                            | 0             | the character                                    | S    | ✓                        |
| P15 | same                                        | 0, KP         | `\eOk` `\eOm` `\eOj` `\eOo` `\eOn` `\eOX` `\eOl` | X    | ✓                        |
| P16 | same                                        | 1, 8          | `\e[57413u` 57412 57411 57410 57409 57415 57416  | S    | ✓                        |
| P17 | modified KP key                             | 0, KP         | xterm adds a modifier parameter                  | X    | ✗R-A12/B5-keypad-mod     |
| P18 | KP key                                      | VT52          | `ESC ? <final>`                                  | X    | ✗R-A12/B5-keypad-mod     |

Modifier, lock, media and system keys (the modifier bits include the event's own effect):

| id  | event                                        | flags | expected                                                | src  | today                       |
| --- | -------------------------------------------- | ----- | ------------------------------------------------------- | ---- | --------------------------- |
| M01 | LShift P; RShift P                           | 8     | `\e[57441;2u`; `\e[57447;2u`                            | S    | ✓                           |
| M02 | LShift P                                     | 0, 1  | nothing                                                 | S    | ✓                           |
| M03 | LShift L                                     | 2\|8  | `\e[57441;1:3u`                                         | S    | encoder ✓; GUI ✗B14         |
| M05 | LCtrl, RCtrl, LAlt, RAlt, LSuper, RSuper P   | 8     | `;5u` 57442/57448, `;3u` 57443/57449, `;9u` 57444/57450 | S    | ✓                           |
| M08 | both Ctrl held, left L                       | 2\|8  | `\e[57442;5:3u`                                         | S    | GUI depends on sides ✗B14   |
| M09 | LHyper LMeta RHyper RMeta P                  | 8     | `\e[57445;17u` 57446;33 57451;17 57452;33               | S    | no source ✗MISSING-KEYS     |
| M10 | ISO Level3, Level5 shift P                   | 8     | `\e[57453u`, `\e[57454u`                                | S    | no GUI source ✗MISSING-KEYS |
| L01 | CapsLock P                                   | 8     | open Q12 (`\e[57358;65u` or `\e[57358u`)                | S    | no source (K14)             |
| L02 | CapsLock, NumLock, ScrollLock P              | 1     | nothing                                                 | K    | encoder `\e[57358u` ✗N3     |
| Y01 | PlayPause Stop Next Prev VolUp VolDown Mute  | 1, 8  | `\e[57430u` 57432 57435 57436 57439 57438 57440         | S    | ✓                           |
| Y02 | same                                         | 0     | policy Q13                                              | S/K  | nothing                     |
| Y03 | Play Pause Reverse FastForward Rewind Record | 1, 8  | `\e[57428u` 57429 57431 57433 57434 57437               | S    | no source ✗MISSING-KEYS     |
| Y04 | PrintScreen, Pause, Menu                     | 1, 8  | `\e[57361u`, `\e[57362u`, `\e[57363u`                   | S    | ✓                           |
| Y06 | Menu; S+Menu                                 | 0     | `\e[29~`; `\e[29;2~`                                    | S, K | nothing ✗N4                 |

Non-ASCII and IME:

| id  | event                         | flags   | expected                   | src | today                                     | expr    |
| --- | ----------------------------- | ------- | -------------------------- | --- | ----------------------------------------- | ------- |
| U01 | é P t=é                       | 0, 1    | `\xc3\xa9`                 | S   | ✓                                         | Y       |
| U02 | é P                           | 8       | `\e[233u`                  | S   | ✓                                         | Y       |
| U03 | é P t=é                       | 8\|16   | `\e[233;;233u`             | S   | ✓ (normalised)                            | Y       |
| U04 | S+é P t=É                     | 8       | `\e[233;2u`                | S   | ✓                                         | Y       |
| U05 | S+é P t=É                     | 4\|8    | `\e[233:201;2u`            | S   | `\e[233;2u` ✗B4                           | N-id    |
| U06 | é on AZERTY (physical Digit2) | 4\|8    | `\e[233::50u`              | S   | `\e[233u` ✗B5                             | N-id    |
| U07 | C+Cyrillic с                  | 1\|4    | `\e[1089::99;5u`           | S   | ✗B4/B5                                    | N-id    |
| U08 | Cyrillic с P                  | 8; 4\|8 | `\e[1089u`; `\e[1089::99u` | S   | ✓; ✗B5                                    | Y; N-id |
| U10 | あ (Japanese layout key)      | 8       | `\e[12354u`                | S   | ✓                                         | Y       |
| U11 | 你 IME commit                 | 0, 1    | `\xe4\xbd\xa0`             | S   | ✓                                         | Y       |
| U12 | 你 IME commit                 | 8\|16   | `\e[0;;20320u`             | S   | `\e[20320;1;20320u` ✗B4                   | N-text0 |
| U13 | 你 IME commit                 | 8       | open Q7                    | —   | `\e[20320u`                               | N-text0 |
| U14 | 😀 emoji picker               | 8\|16   | `\e[0;;128512u`            | S   | ✗B4                                       | N-text0 |
| U15 | IME commit "ab"               | 8\|16   | `\e[0;;97:98u`             | S   | per-char, text repeated ✗R-text-multichar | N-text0 |
| U16 | A+é (Linux) t=é               | 1       | `\e[233;3u`                | S   | `\xc3\xa9` ✗B1                            | N-mods  |

Releases (B16) and flag combinations:

| id  | event                 | flags              | expected                            | today             |
| --- | --------------------- | ------------------ | ----------------------------------- | ----------------- |
| R01 | A+a L                 | 2\|8               | `\e[97;3:3u`                        | `\e[97;1:3u` ✗B16 |
| R02 | S+1 L                 | 2\|8               | `\e[49;2:3u`                        | `\e[49;1:3u` ✗B16 |
| R03 | U+a L                 | 2\|8               | `\e[97;9:3u`                        | `\e[97;1:3u` ✗B16 |
| R04 | C+S+a L               | 1\|2               | `\e[97;6:3u`                        | `\e[97;5:3u` ✗B16 |
| R05 | S+a L; Space L        | 2\|8               | `\e[97;2:3u`; `\e[32;1:3u`          | ✓                 |
| R07 | C+Up L                | 1\|2               | `\e[1;5:3A`                         | ✓                 |
| X01 | S+a P t=A             | 31                 | `\e[97:65;2;65u`                    | ✗B5               |
| X02 | a R t=a               | 31                 | `\e[97;1:2;97u`                     | ✓                 |
| X03 | C+a P                 | 31                 | `\e[97;5u`                          | ✓                 |
| X04 | S+1 P t=!             | 31                 | `\e[49:33;2;33u`                    | `\e[33;1;33u` ✗B4 |
| X05 | Enter P, L            | 31                 | `\e[13u`, `\e[13;1:3u`              | ✓                 |
| X06 | Up P, R               | 31                 | `\e[A`, `\e[1;1:2A`                 | ✓                 |
| X07 | F1 P                  | 31                 | `\e[P`                              | `\eOP` ✗B8        |
| X08 | A+a P                 | 31                 | `\e[97;3u`                          | `\e[97u` ✗B1      |
| X09 | a P; Up P             | 1\|2\|4; 1\|2      | `a`; `\e[A`                         | ✓                 |
| X11 | a P t=a; S+a P; C+a P | 1\|8; 8\|16; 8\|16 | `\e[97u`; `\e[97;2;65u`; `\e[97;5u` | ✓                 |

modifyOtherKeys (X):

| id  | event      | mok | expected                                | today                |
| --- | ---------- | --- | --------------------------------------- | -------------------- |
| O01 | C+a; C+`[` | 2   | `\e[27;5;97~`; `\e[27;5;91~`            | ✓                    |
| O03 | A+Tab      | 1   | `\e[27;3;9~`                            | ✗R-B10-mok-alt       |
| O04 | S+Tab      | 2   | `\e[27;2;9~`                            | `\t` ✗B3             |
| O05 | C+S+a      | 2   | `\e[27;6;<65 or 97>~` (code unverified) | `\e[27;5;97~` ✗B6    |
| O06 | A+a        | 1   | `\e[27;3;97~`                           | `\ea` ✗R-B10-mok-alt |

New findings, all scheduled to Phase 2 (`task-137/keyboard-encoder`) as K-items and listed in
`KNOWN_DEVIATIONS` by 137.2:

- **N1.** Ctrl+J maps to `TerminalInput::LineFeed`, which bypasses the kitty path and sends
  `\n` under every flag.
- **N2.** `to_payload` returns press bytes for a release or repeat without flag 2. The GUI
  guards this at its call sites, but the encoder is unsafe for any new caller, including
  per-destination broadcast encoding.
- **N3.** `KittyFunctional` lock and modifier codepoints are encoded under flag 1. Modifier
  and lock keys report only under flag 8.
- **N4.** Menu has the spec's legacy encoding `CSI 29 ~`; freminal sends nothing at flags 0.
- **N5.** The GUI drops Ctrl+Escape, Ctrl+Enter, Ctrl+Shift+X and other Ctrl keys without a
  control mapping. This is part of B2, B3 and B7.
- **N6.** `associated_text` holds the whole `Event::Text`. The spec forbids control codes
  in it and treats a multi-character commit as one text event.

Existing tests that pin spec-contradicting bytes and must change with their fix:

- B5:
  - `terminal_input_payload.rs::kkp_flag_4_uppercase_a`
  - `kkp_flags_8_4_16_uppercase_a_with_text`
  - `input.rs::build_csi_u_reports_the_shifted_key_only_when_shift_is_held`
  - `alt_text_with_all_kitty_flags_reports_alternates_for_ascii_only`
- B8:
  - `kkp_function_keys_f1_f4_ss3_form`
  - `kkp_f1_no_modifier`
  - `kkp_f1_no_mods`
  - `kkp_arrow_right_application_mode` and the other `kkp_*_application_mode` tests
- B13: `f3_with_modifier_legacy`
- Q1: `ctrl_minus_ascii_is_0x1f`

Open semantic questions (Phase 2 decisions; 137.2 lists them under `OPEN`):

- **Q1.** Legacy Ctrl+`-` and the other unlisted punctuation: the key itself (S, K) or
  0x1F (X).
- **Q2.** Legacy Ctrl+Shift+digit or punctuation: a C0 byte (S's table, K) or `CSI u`
  with modifier 6 (S's legacy rule).
- **Q3.** Text-key release under flag 2 without flag 8.
- **Q4.** DECKPAM with NumLock on.
- **Q6.** Flag 2 alone on functional keys (K treats it as non-legacy).
- **Q7.** A pure-text event under flag 8 without flag 16.
- **Q8.** Omitting the base-layout key when it equals the key (K omits it).
- **Q9.** Ctrl+Backspace with DECBKM.
- **Q10.** Modified F3: `CSI 13;m~` (S, K) or `CSI 1;mR` (X).
- **Q11.** Shift+Tab under flag 1 (K: `CSI 9;2u`).
- **Q12.** A lock key's own event carrying its lock bit.
- **Q13.** Legacy F13–F35, media, print and pause (a policy: K sends `CSI u`, S allows
  ignoring).
- **Q14.** Modified Enter, Tab and Backspace under flag 1.

- **Q15.** A lone Ctrl+V: the paste shortcut consumes it (today), or under the active
  encoding the key reaches the application. Found by 137.2.
- **Q16.** The exact bytes xterm sends for a modified application-keypad key (P17); not
  recorded by 137.1.
- **Q17.** The code xterm reports for Ctrl+Shift+a under `modifyOtherKeys` 2 (O05): 65 or
  97; unverified.

(Q5, the empty-modifier normalisation, is resolved above.)

Checked and not a defect: `modifier_tracker::to_egui_modifiers` decides the `command` split
with `cfg!(target_os = "macos")`, where egui-winit uses `Context::os()`. On native targets
`Context::os()` defaults to `OperatingSystem::from_target_os()`, and freminal never calls
`set_os`, so the two always agree.

#### 137.2 — K0: golden-vector harness with a deviation ratchet

Scope: new `freminal-terminal-emulator/tests/kitty_keyboard_vectors.rs` (and a data module
beside it if the table is large).

What: a table-driven test that feeds every 137.1 vector to `TerminalInput::to_payload` with
the stated `InputModes`. Vectors freminal fails today are listed in `KNOWN_DEVIATIONS`, each
tagged with its audit item (B1–B16 or a routed item). The test asserts that every vector not
in the list matches, and that every vector in the list still mismatches, so a fix must remove
its entry. No encoder change.

Parameters from 137.1 (D4):

- **Vector type.** A vector is a test-local key-event description, independent of freminal
  types. It carries:
  - the key identity: a text key (unshifted, shifted and base-layout characters), a named key,
    `F(n)`, a keypad key, a modifier key with its side, a media key, or pure text (an IME
    commit);
  - the event's text;
  - the modifiers: shift, alt, ctrl, super, hyper, meta, caps lock and num lock;
  - the event type: press, repeat or release;
  - the kitty flags and the legacy modes;
  - the expected bytes and the source (`Spec`, `KittyTieBreak` or `Xterm`).
- **`lower_today`.** It reproduces what the GUI's `write_input_to_terminal` and raw-key drain
  send today, read from `freminal/src/gui/terminal/input.rs`. That includes its call-site
  guards, such as dropping a release without flag 2. It returns one of:
  - `Inputs(Vec<TerminalInput>, KeyEventMeta)`;
  - `Dropped(reason)`;
  - `Unrepresentable(reason)`.

  The `Inputs` are encoded with `to_payload`.

- **Encoder-direct vectors.** A small section feeds `to_payload` directly for the
  encoder-only findings N2 and N3, which the GUI guards hide.
- **Lists.**
  - `KNOWN_DEVIATIONS` holds `{id, tag, today_bytes}`. Every listed vector must still
    mismatch and still produce exactly `today_bytes`.
  - `OPEN` holds `{id, question, candidates, today_bytes}`. Today's bytes are pinned, and
    expected is not asserted.
  - `ACCEPTED_DIVERGENCES` holds `{id, policy}`.
  - `UNREPRESENTABLE` holds `{id, tag}`. Each is asserted to lower to `Unrepresentable`.
- **Rules.**
  - Every vector not in a list must match.
  - Every id in a list must exist in the table.
  - Allowed tags are B1–B16, N1–N6 and the routed labels: `R-A12/B5-keypad-mod`,
    `R-B10-mok-alt`, `R-text-multichar`, `LOCK-114.11` and `MISSING-KEYS`.
  - Bytes are compared after normalising an empty modifier field (`;;`) to `;1;`.
- **Coverage.** Every row of "137.1 golden vectors" appears. A row that lists several keys or
  flags expands to one vector each.

**Done** (2026-11-23).

- **The harness.** `tests/kitty_keyboard_vectors.rs` plus `model`, `lowering`, `vectors`
  and `deviations` beside it.
  - 722 vectors, of which 20 are encoder-direct.
  - The lists:

    | List                   | Entries |
    | ---------------------- | ------- |
    | `KNOWN_DEVIATIONS`     | 238     |
    | `OPEN`                 | 43      |
    | `ACCEPTED_DIVERGENCES` | 8       |
    | `UNREPRESENTABLE`      | 20      |

  - Two tests check that every audit row is present and that no other row exists.
  - The ratchet is self-tested on fake tables.
- **The test is now the source of truth for today's bytes.** Corrections to the "today"
  column above:
  - E02 and E07 repeat send `\e[13;1:2u` and similar.
  - R02 sends nothing (egui names the `!` key with several characters).
  - X02 is a press under flags 31 (B4).
  - X08 is `\e[97;1;97u`.
  - C27 is an ordinary `Event::Key` (`\x18` legacy, `\e[120;5u` under flags 1 and 8).
  - C10 under flag 8 sends code points.
  - C21 falls back to the physical key.
  - U07 is reported as Copy (`\e[99;5u`).
  - A16, A19, E04 and E07 release: the GUI matches. The plan's bytes there are
    encoder-only, now tagged N2 or B9 as encoder-direct vectors.
- **Reclassified.** F13 and N05 under flag 2 alone are open question Q6, and E13 is Q9.
- **B14 stays.** M03 and M08 pass, because plain data cannot express the stale-modifier
  ordering. B14 remains open for the seam tests (137.3's tracker) and Phase 2.
- **Default bindings ignored.** The lowering assumes the binding map consumes nothing.
  Default bindings on Ctrl+0, Ctrl+`-`, Ctrl+`=`, Ctrl+Tab and others are deliberately
  ignored, so the vectors test encoding rather than configuration.

#### 137.3 — The windowing `KeyRecord` seam

Scope: new `freminal-windowing/src/key_record.rs`, `freminal-windowing/src/lib.rs`,
`freminal-windowing/src/event_loop.rs`, `freminal-windowing/src/modifier_tracker.rs`, and
windowing tests.

What: `KeyRecord` (plain data; `KeyTransition { Press, Release }`,
`KeyRepeat { First, Repeat }`, `SideModifiers` holding a `ModifierSide { None, Left, Right,
Both }` per modifier; no bools), the per-side tracker per 137.1 item 3, and
`App::on_key_record(window_id, KeyRecord)` called for exactly the `KeyboardInput` events
forwarded to egui-winit. No GUI code consumes it yet except a no-op default.

Parameters from 137.1 (D1, D2; scope adds `freminal-windowing/src/egui_integration.rs`):

- **`KeyRecord` fields** (`Clone`, plain winit data, exported from `lib.rs` beside
  `RawKeyEvent`):
  - `physical_key`, `location`, `logical_key`, `key_without_modifiers`, `text` and
    `text_with_all_modifiers`;
  - `transition: KeyTransition` and `repeat: KeyRepeat`;
  - `origin: KeyOrigin { Physical, FocusSynthesized }`;
  - `sides: SideModifiers`, holding a `ModifierSide { None, Left, Right, Both, Unknown }` for
    each of shift, control, alt and super. `Unknown` means held per the aggregate with the
    side not observed, and is counted as held;
  - `emitted: EmittedEvents`.
- **`EmittedEvents`.** It holds the indices into the `RawInput::events` that the next
  `App::update` pass receives:
  - `key: Option<EventIndex>`;
  - `text: Option<EventIndex>`;
  - `clipboard: Option<(ClipboardEvent, EventIndex)>`, with
    `ClipboardEvent { Cut, Copy, Paste, PasteImage }`.

  It is derived from the event-count delta around `winit_state.on_window_event` in
  `EguiState::on_window_event`, by a pure classifier over the new tail of the events. Any
  other event type in the tail is a stop-and-report, per the D1 soundness clause.

- **Delivery.**
  - `EguiState` buffers a window's records and hands them to `App::on_key_record` in order,
    immediately before the `App::update` pass whose `RawInput` contains their events.
  - Records whose events were taken without an `update` are dropped at that take.
  - The implementer lists every `take_egui_input` call site to prove the alignment. If it
    cannot be made exact, stop and report.
  - Every `KeyboardInput` forwarded to egui-winit gets a record, including synthetic and
    no-emission events. The paste-intercepted and Task 114 blocked keys get none.
- **The side tracker** follows "Item 3" in the 137.1 findings. It is a pure function over
  plain data: logical key, physical code, location, state, origin, `ModifiersChanged`
  aggregate, and focus. The existing `ModifierTracker::current()` keeps its behaviour.
- **Tests.**
  - The tracker: press, release, repeat, both sides, AltGr not being Alt, the
    `ModifiersChanged` clear, focus loss, `Unknown`, and the macOS overwrite as a pure input.
  - The classifier, for the five D1 cases: a plain key `[Key]`, a key with text
    `[Key, Text]`, Ctrl+C `[Copy]`, an unmapped key `[Text]`, and an IME-processed key `[]`.
    The tail starts at a non-zero offset so the indices are absolute.
  - Delivery ordering and the drop-at-take rule.
  - `winit::event::KeyEvent` cannot be constructed in tests, so egui-winit itself is not
    driven. The thin `from_winit` adapter is the only untested code.

**Done** (2026-11-23).

- **Code.**
  - `freminal-windowing/src/key_record.rs`: the record types, `classify_emitted`,
    `KeyRecorder` / `KeyRecordBatch` and the adapter `KeyRecord::from_window_event`.
  - `modifier_tracker.rs`: `ModifierSide`, `SideModifiers`, the pure `next_sides` and
    `SideModifierTracker`.
  - `EguiState::on_window_event` measures the event-count delta.
  - `take_egui_input` returns `TakenInput`, which carries the events and the records
    together.
  - The event loop delivers the records with `deliver_once`, inside the first egui pass,
    before `App::update`.
  - `App::on_key_record` defaults to a no-op.
- **Soundness (D1).** egui-winit pushes only `Key`, `Text` and the clipboard events while
  handling a `KeyboardInput`. accesskit is off. The only in-repo mutation of `events` is
  `inject_paste`, which appends. freminal's `raw_input_hook` touches only `predicted_dt`, and
  the trait doc now forbids reordering.
- **Delivery.** The only `take_egui_input` call site is the `RedrawRequested` arm, which always
  runs the UI closure. A window that fails `make_current` returns before the take, so its
  events and records stay queued together.
- **Tracker refinements.**
  - An observed side replaces `Unknown`. This covers Windows, where `ModifiersChanged`
    arrives first.
  - A side-named release clears `Unknown`, and the next aggregate restores it if the
    modifier is still held.
  - A modifier key event that names no side yields `Unknown`.
- **Visibility.** Crate-internal items in the private modules stay `pub`, because clippy's
  `redundant_pub_crate` (nursery, denied) rejects `pub(crate)` and `pub(super)` there. This
  is the repository's convention, as in `monitor_size.rs` and `frame_paint.rs`.
- **Tests.** 35 new, including the X11 stale-aggregate ordering.

#### 137.4 — GUI correlation; per-side state from records

Scope: new `freminal/src/gui/terminal/key_identity.rs`, `freminal/src/gui/window.rs`
(`pending_key_records`), `freminal/src/gui/app_impl.rs` (the hook impl and drain),
`freminal/src/gui/terminal/input.rs`, `freminal/src/gui/terminal/widget.rs`
(`InputCarryState` / `PaneRenderCache` plumbing only), and tests.

What: queue records per window; correlate them with the frame's egui events per 137.1
item 2, exposing a `KeyIdentity` for each matched `Event::Key` / `Event::Text`. Its first
consumer replaces `SuperKeyState`'s egui-derived left/right tracking with the records'
`SideModifiers`, with identical behaviour. Unmatched records are dropped at the end of the
frame.

Parameters from 137.1 (D1, D3, and the approved scope widenings):

- **Building the identity table.**
  - At the top of `update`, before any early return, the window's queued records are taken
    once per pass. Later passes find an empty queue, matching egui's empty `events`.
  - The records resolve into a per-window `Vec<Option<KeyIdentity>>` parallel to
    `raw.events`, by each record's `emitted` indices. A `Key`, `Text`, `Cut`, `Copy`,
    `Paste` or `PasteImage` event at the recorded index gets the record's identity.
  - An index that is out of range, or that points at a different event type, yields `None`,
    with a `debug!` log carrying the event kind only.
  - The table is passed read-only to every pane's input path through `WriteInputParams`. It
    is not popped per pane.
- **Window-level side state.**
  - `PerWindowState` gains the window's last `SideModifiers`, updated from every record in
    order, whether or not its events were matched.
  - The value the encoder sees for an event is the state of that event's own record,
    including its own transition. For an event with no record, it is the state as of the
    preceding record in the frame.
  - `SuperKeyState`'s egui-derived tracking is removed.
  - Super is held when the side is `Left`, `Right`, `Both` or `Unknown`.
  - The raw-key drain (`app_impl.rs`, today `PaneRenderCache::super_pressed()`) reads the
    window-level state.
- **Behaviour (D3).** These pass unchanged:
  - `super_key_state_tracks_sides_independently`;
  - the `held_keys_after_focus_change` tests;
  - the `egui_key_to_terminal_input(Key::SuperLeft, …)` tests;
  - the fixtures.

  A fixture may change only in how it constructs state. Its asserted behaviour may not
  change.

- **Deliberate changes (D3).** Each gets its own test:
  - (a) A pane activated while Super is held sees it held.
  - (b) A Super press or release during a suppressor frame is not lost.
  - (c) On X11 and Windows, a Super already held at focus-in is held, via the synthetic
    press record.
- **Clipboard events.** `Event::Copy`, `Event::Cut` and `Event::Paste` get identities. No
  consumer changes in 137.4.

**Orchestrator decision 2026-11-23 (137.4, refines D3).** `SuperKeyState { left, right }`
cannot represent `ModifierSide::Unknown`. Once the source is `SideModifiers` it would be test-only
dead code, so it is deleted:

- **Delete `SuperKeyState`.** The window-level `SideModifiers` is the source. Super is held
  when its side is `Left`, `Right`, `Both` or `Unknown`.
- **`held_keys_after_focus_change`** takes and returns `SideModifiers`: focus loss clears,
  focus gain keeps.
- **Ported tests, same event sequences and assertions:**
  - `super_key_state_tracks_sides_independently`
  - `focus_loss_clears_held_super`
  - `focus_gain_preserves_held_super`

  The review diffs each against its original and records the equivalence in the done note.

- **Unchanged.** Every other Super test: the `egui_key_to_terminal_input(Key::SuperLeft, …)`
  tests and the fixtures. A fixture changes only in how it constructs default state.
- **New tests.** Separate tests for the three D3 changes and for `Unknown` counting as held.

**Done** (2026-12-05).

- **`KeyIdentityTable`** (`gui/terminal/key_identity.rs`).
  - `resolve_pass` takes the window's `pending_key_records` at the top of `update`, after the
    terminal window is found and before any later early return. It builds `identities` and
    per-event `sides`, parallel to `raw.events`, and advances `PerWindowState::key_side_modifiers`
    to the pass's final state.
  - A record that matched no event, such as a synthetic focus-in press, still reaches the
    final state. It takes effect after the previous record's events.
  - `WindowFocused` applies `held_keys_after_focus_change`.
  - The table is installed on the window's `FreminalTerminalWidget` and read by every pane
    through `WriteInputParams::key_identities`. It is a field, not a 26th parameter on `show`.
  - The raw-key drain reads `win.key_side_modifiers`.
- **`SuperKeyState` is deleted.** So are `InputCarryState::super_state`,
  `PaneRenderCache::super_state` and `super_pressed()`, and the egui-derived Super tracking.
  The layout window literal in `layout_ops.rs` gained the two initialisers (approved).
- **Ported tests: sequence and assertion equivalence, checked line by line against the
  originals.**
  - `focus_loss_clears_held_super`:
    - Original: `!f(false, true)` and `!f(false, false)`.
    - Ported: `!f(false, held_super()).super_key.is_held()` and
      `!f(false, default).super_key.is_held()`.
    - Same two inputs (held → Left, not held → default) and the same expected values.
  - `focus_gain_preserves_held_super`:
    - Original: `f(true, true)` and `!f(true, false)`.
    - Ported: the same with `held_super()` and the default.
    - Same two cases and the same expected values.
  - `super_key_state_tracks_sides_independently`:
    - Original sequence: default, not held; left and right set, held; left cleared, still
      held ("right Super still held"); right cleared, not held.
    - Ported sequence: `None`, not held; `Both`, held; `Right`, held (same message); `None`,
      not held.
    - The same four states and four assertions.
  - Other existing Super tests are unchanged.
  - Fixture changes: seven `super_state: SuperKeyState::default()` lines deleted, and nine
    `key_identities: &KeyIdentityTable::default()` lines added. Only construction changed.
- **New tests.**
  - 16 table tests, covering:
    - Key, Text, Copy, Cut and Paste matching;
    - an out-of-range or wrong-type index;
    - an empty second pass;
    - same-frame press-then-key and release-then-key;
    - an event with no record;
    - focus;
    - a no-emission record;
    - `Unknown`.
  - 9 `super_hold_state_tests` through the real `write_input_to_terminal`, covering D3 (a),
    (b) and (c), `Unknown`, and focus loss.
  - 2 `on_key_record` hook tests: per-window queueing, and ignoring a window with no state.
- **Behaviour differences beyond D3 (a)–(c) and `Unknown`.**
  - Focus-loss clearing is window-level, not dependent on the active pane.
  - A Super released outside the window clears at the next record, through the tracker's
    `ModifiersChanged` rule.
  - A `Key::SuperLeft`/`Right` egui event with no record no longer sets Super. In production
    every such event has a record.
- **Visibility.** `key_identity` is `pub mod`, because the identity accessors have no
  production consumer until Phase 2.
- **Benchmarks.** The encoder (`bench_to_payload`'s subject) is unchanged. The per-frame input
  loop gained one table build and one lookup per event. Orchestrator ruling at merge: no
  capture. `freminal-terminal-emulator/src` is unchanged on the branch, so `bench_to_payload`
  measures identical code, and the GUI loop's added work grows only with the pass's events.

### Cleanup entries (Task 137)

#### 137.C1 — Task 135 notes sit in the Task 137 subtasks section

- **Surface:** found by the 137.1 review of the plan, at `eb1fc553`.
- **What:** seven bullets about Task 135 follow-ups sit under "Subtasks (Phase 1: harness
  and seam)", between its preamble and 137.1. They are the `CSI 16 t` placeholder answer,
  the underline helpers, `CursorOnlyDrawInputs`, the background-instance colour memo and its
  confirmation and profile, and the 400 MiB comment. They read as Task 137 items but belong
  to the Task 135 cleanup entries they report on (`CSI 16 t`, underline, draw-input,
  colour-memo and `MAX_KITTY_DATA_BYTES` entries).
- **Impact:** a reader of Task 137 sees unrelated "Done" items.
- **Fix:** move each bullet to its 135.C entry. The verification is that no Task 135 text
  remains in the Task 137 section.
- **Scheduling:** the orchestrator moves them at merge time (decision 2026-11-23). The move
  edits the Task 135 section, which is outside this lane's edit scope.
- **Done** (orchestrator, at the phase 1 merge): the `CSI 16 t` and underline bullets duplicated
  the existing done notes on 135.C21 and 135.C26 and were deleted; the draw-input bullet moved to
  135.C28, the colour-memo history to 135.C31 and the 400 MiB note to 135.C33.

#### Final review dispositions (2026-12-05)

Orchestrator decision: the `freminal-source-comments` rule overrides the 137.2 contract's tag
names. In the harness:

| Contract tag          | Renamed           |
| --------------------- | ----------------- |
| `LOCK-114.11`         | `LOCK-STATE`      |
| `R-A12/B5-keypad-mod` | `KEYPAD-MODIFIER` |
| `R-B10-mok-alt`       | `MOK-ALT`         |
| `R-text-multichar`    | `TEXT-MULTICHAR`  |

Each tag and question constant carries a one-line meaning in source, so the labels outlive
this plan.

The other findings:

- **Fixed on the branch:** R1, R2, R3, R5, R6, R9 and R11.
- **Scheduled to Phase 2:** R7 is 137.C2, R8 is 137.C3 and R10 is 137.C4.
- **Conditional on R3:** if `App::update` cannot be driven in a test, the update-path test
  becomes a numbered entry scheduled to Phase 2.

**Done** (2026-12-05).

- **R1.** `KeyRecord::queued_at`, which is the event-list length at forward time. A record
  that matched no event is applied at that position, so a focus-out earlier in the frame no
  longer wipes a later synthetic press. It has four table tests and one recorder test.
- **R2.** An OPEN or ACCEPTED vector with expected bytes fails the ratchet. `C01.v` is
  rebuilt as undecided rows (Q15).
- **R3.** The two-pane D3(a) test was added. Driving `App::update` in a test is impossible
  today: it needs a real `glow::Context` and an event-loop `WindowHandle` with private
  fields. That part is 137.C5.
- **R4.** The renames, with a `(label, meaning)` table for every tag and question and a test
  that each label is unique and has a meaning.
- **R5.** `classify_emitted` logs the kind of an unexpected event at debug level, through an
  exhaustive kind-name match, so a new egui variant fails to compile. egui's
  `Plugin::input_hook` also runs on `RawInput` before the pass. freminal registers no plugin,
  so nothing reorders `events`.
- **R6.** The drain comments are corrected.
- **R9.** `;;` is normalised only inside CSI sequences.
- **R11.** A comment on the two focus-loss clears.
- **Also.** A rustdoc link from the public `key_identity` docs to the private
  `held_keys_after_focus_change`, from 137.4, was reduced to plain code; it had failed
  `cargo xtask check-docs`.

#### 137.C2 — The key-identity table is a widget field

- **Surface:** final review of `task-137/keyboard-seam` (R7), at `94511d6f`.
- **What:** `FreminalTerminalWidget::key_identities` is installed per pass by
  `set_key_identities` instead of travelling as a `show` parameter, because `show` already
  has 25 parameters.
- **Impact:** a `show` without a prior `set_key_identities` would read the previous pass's
  table. Only tests do that today. The table keeps cloned records alive between passes.
- **Fix:** when the Phase 2 encoder consumes identities, pass the table through a parameter
  struct for `show`, or clear it at the end of each pass.
- **Verification:** no stale table is readable after a pass, with a test.
- **Scheduling:** Phase 2 (`task-137/keyboard-encoder`), the first K-item that consumes
  `KeyIdentity`. Placed in 137.17.

#### 137.C3 — `key_identity` is `pub mod` only for unused accessors

- **Surface:** final review (R8), at `94511d6f`.
- **What:** `identity_at`, `KeyIdentity::record`, `len` and `is_empty` have no production
  consumer, so the module is `pub` to avoid `dead_code`. Every matched event's record is
  cloned into the table each frame.
- **Fix:** restore `pub(crate)` visibility once Phase 2 consumes the accessors. Reconsider the
  clone (an index into the record list instead).
- **Verification:** clippy is clean at `pub(crate)`.
- **Scheduling:** Phase 2, with 137.C2. Placed in 137.17.

#### 137.C4 — Windows AltGr's fake LCtrl in the side tracker

- **Surface:** final review (R10), at `94511d6f`.
- **What:** on Windows, AltGr arrives as a fake LCtrl press plus RAlt. If winit 0.30 forwards
  the LCtrl as `Named::Control`, `next_sides` marks Control Left until the next
  `ModifiersChanged`.
- **Impact:** none yet; nothing consumes Control sides.
- **Fix:** check winit 0.30's behaviour on Windows, and add a tracker test and any rule it
  needs.
- **Verification:** the tracker test.
- **Scheduling:** Phase 2, with B14. Placed in 137.6 (recon: winit drops the fake LCtrl
  except on `WM_SETFOCUS`; a pinning test only).
- **Done** in 137.6.

#### 137.C5 — No test drives `App::update`'s key-identity resolution

- **Surface:** final review (R3), at `94511d6f`.
- **What:** the table must be built at the top of `FreminalGui::update`, before any early
  return and whether or not a suppressor is open. No test drives `update`, which needs a real
  `glow::Context` and an event-loop `WindowHandle` (private fields, no test constructor), so a
  refactor moving the block below a suppressor check would stay green.
- **Fix:** extract the pass prologue (the table build and the window-state advance) into a
  method on `FreminalGui` that `update` calls first, and test that method with
  `gui_with_windows`. Alternatively, add a test constructor for `WindowHandle` and an
  offscreen-GL `update` test behind the `gl-offscreen` feature.
- **Verification:** a test queues records through `on_key_record`, runs the prologue with an
  overlay open, and asserts that `key_side_modifiers` advanced and the queue is empty.
- **Scheduling:** Phase 2 (`task-137/keyboard-encoder`), before the first K-item that
  consumes `KeyIdentity`. Placed in 137.5 (narrowed seam; see the Phase 2 findings).
- **Done** in 137.5.

#### 137.C6 — AltGr sends the right-Alt code; Hyper, Meta and extra media keys send nothing

- **Surface:** 137.8, the first run of the golden vectors through the real GUI path.
- **What:** 17 vectors that the hand-written model called unrepresentable reach the GUI:
  - Hyper or Meta held on a text key (A42/H, A42/M): winit and egui carry no Hyper or Meta
    modifier, so `a` is sent instead of `CSI 97;17u` / `CSI 97;33u`.
  - The Hyper and Meta keys alone (M09 ×4): no egui key, so nothing is sent.
  - AltGr / ISO Level 3 (M10.Level3): winit names it `AltGraph` on physical `AltRight`; egui
    falls back to `Key::AltRight`, so `CSI 57449u` (right Alt) is sent instead of `CSI 57453u`.
  - Media Play, Pause, FastForward, Rewind and Record (Y03 ×10): no egui key and no blocked-key
    physical code, so nothing is sent.
- **Impact:** applications using kitty flags see a wrong or missing event for these keys.
- **Fix:** 137.19 (Hyper and Meta tracked in `SideModifiers`; records with no egui emission and
  `AltGraph` encoded from the record).
- **Verification:** the 17 GUI-level `KNOWN_DEVIATIONS` entries (tag `MISSING-KEYS`) flip.
- **Scheduling:** 137.19.
- **Done** in 137.19.

#### 137.C7 — The GUI-level pure-text vectors do not drive the real IME path

- **Surface:** 137.8.
- **What:** the GUI driver models a pure-text event (IME or emoji commit) as a record-less
  `Event::Text`. A real commit arrives as `Event::Ime`, which the terminal widget neither
  enables nor handles.
- **Impact:** none in v0.13.1 (no IME on the terminal widget); the U11–U15 GUI-level vectors
  test the record-less text path, not IME.
- **Fix and verification:** Task 88 routes IME commits to the encoder's pure-text path and adds
  the vectors on the real `Event::Ime` path (recorded in its stub, `PLAN_VERSION_160.md`).
- **Scheduling:** Task 88 (v0.16.0), per P2-D11.

#### 137.C8 — VT52 mode sends ANSI cursor and PF keys

- **Surface:** 137.13 launch, reading every encoder path for the VT52 mode.
- **What:** neither `to_payload` nor the GUI reads DECANM (it is not even in the snapshot),
  so in VT52 mode the arrows send `CSI A` and F1–F4 send `SS3 P` instead of `ESC A` and
  `ESC P` (xterm ctlseqs, "VT52-Style Function Keys").
- **Impact:** applications in VT52 mode (vttest's VT52 tests) see ANSI key sequences.
- **Fix and verification:** 137.13 encodes the VT52 key table in `KeyEvent::encode`, with tests;
  the GUI sends it from 137.17 (`EncodeModes::from_snapshot` reads `vt52_mode`).
- **Scheduling:** 137.13 (encoder) and 137.17 (GUI).

#### 137.C9 — A trace span on every parsed CSI byte

- **Surface:** 137.13b profile of the failed 137.13 `bench_build_snapshot` gate.
- **What:** `AnsiCsiParser::push` and `ansiparser_inner_csi` (`ansi_components/csi.rs`), both
  called once per CSI byte, carried `#[tracing::instrument(level = "trace", skip_all)]`. When
  137.13 added code to the crate, codegen-unit partitioning changed: `push` stopped being
  inlined (0.14% → 5.71% of cycles on `command_blocks/text_change/0`) and the span machinery
  (`Span::record_all`, `Span::log`, the span drop; symbols the base binary does not even
  contain) ran on the hot path, about 10.5% of cycles in total. Struct sizes were unchanged
  (`TerminalSnapshot` 320 bytes, `SnapshotModeFields` 40 at both commits).
- **Fix (maintainer ruling, option 1):** remove both attributes. Byte output and every emitted
  event are unchanged; only the per-byte span context goes from trace-level logs.
- **Verification:** the existing tests unchanged, the fuzz replay, and a re-run of the 137.13
  gate (two interleaved pairs, base `fd237d8c` against the fix).
- **Scheduling:** done now, before 137.14 (scope widened to `csi.rs` for this).
- **Done** (2026-12-06): both attributes removed, no other change; `csi.rs` had no other
  `#[tracing::instrument]`. Tests (11,724), clippy and the fuzz replay (11 targets) pass. The
  gate re-run is recorded in "137 benchmark record".

#### 137.C10 — VT52 text keys whose legacy form is `CSI u` still use `to_payload`

- **Surface:** 137.15 review.
- **What:** in VT52 mode a text key whose legacy encoding is a `CSI` form (Ctrl+Shift,
  Super/Hyper/Meta chords, `modifyOtherKeys` level 2) is lowered to `TerminalInput` and
  encoded by `to_payload` (`KeyEvent::encode_vt52_text_key`, `lower_text_key`, `ctrl_input`),
  because the contract named no native VT52 rule for it. VT52 does not parse `CSI`, and xterm
  sends no modifier parameter in VT52 mode (`allowModifierParm`).
- **Impact:** none today (same bytes as before); it blocks deleting `to_payload` in 137.23.
- **Fix:** a native VT52 rule in `text.rs`: in VT52 mode, the modifiers that only a `CSI`
  form can carry are dropped before the legacy table (Super, Hyper and Meta; Shift under Ctrl,
  so Ctrl+Shift+a sends `0x01`), and `modifyOtherKeys` is ignored. Then delete the adapter.
- **Verification:** tests pinning VT52 Ctrl+Shift+a, Super+a and `modifyOtherKeys` 2 Ctrl+a;
  no caller of `to_payload` left in `key_event`.
- **Scheduling:** 137.23, before `to_payload`'s key arms are removed.
- **Done** in 137.23.

#### 137.C11 — A bound key's release is forwarded when the binding switched panes

- **Surface:** 137.17 stage A review.
- **What:** the keys whose press a binding consumed are remembered per pane
  (`InputCarryState::bound_keys`). If the binding moves focus to another pane (pane navigation,
  a new split), the release arrives at the new active pane, which does not know the press was
  bound, so under kitty flag 2 it forwards a release with no press.
- **Impact:** an application with flag 2 sees an unmatched release after a pane switch.
- **Fix:** hold the bound-key list per window (beside `key_side_modifiers`), read by every pane's
  key path; clear it on focus loss.
- **Verification:** a test where a pane-switch binding's release is not forwarded to the new
  pane under flag 2.
- **Scheduling:** 137.18 (it reworks the window-level raw-key state in the same files).

#### 137.C12 — Encoder-era helpers left unused by the switch

- **Surface:** 137.17 stage A review.
- **What:** `collect_text` and `collect_alt_text` (emulator crate, public) and the off-macOS branch
  of `alt_text::text_modifier` have no production caller after the switch; a record-less
  `Event::Copy` / `Event::Cut` sends nothing (production events always have records).
- **Fix:** delete `collect_text` / `collect_alt_text` and their tests with the `TerminalInput`
  key variants; reduce `text_modifier` to the macOS rule (or fold it into the builder) and move
  its off-macOS tests; leave record-less Copy/Cut as is and pin it with a test.
- **Verification:** clippy and machete clean; the pinned test.
- **Scheduling:** 137.23.
- **Done** in 137.23.

#### 137.C14 — Two windowing paste paths have no direct test

- **Surface:** 137.21 review.
- **What:** `WindowHandle::request_paste` (that `WindowOp::RequestPaste` injects into the
  window it names) and `EguiState::forward_paste_shortcut` (that the record claims both the
  forwarded `Event::Key` and the appended `Event::Paste`, and that the clipboard-shortcut
  setting is restored after the one event) are covered only through the key-vector model,
  because a `WindowHandle` needs a live `EventLoopProxy` and the forward needs a winit `Window`.
- **Impact:** a regression in either (wrong window, the setting left off, the paste not claimed)
  would not fail a test.
- **Fix:** extract what can be pure and test it directly — the op routing (`WindowOp` to target
  window) as a function over the window map, and the forward's event-tail claim and setting
  restore over a recorder and a fake event list — leaving only the egui-winit call itself
  untested; if the `gl-pixel` offscreen harness can host a winit window and an egui-winit
  `State`, drive the real forward there instead.
- **Verification:** tests that fail if the op injects into another window, if the setting is not
  restored, or if the record does not claim the paste.
- **Scheduling:** 137.26 (a new subtask after 137.25, before the final review).
- **Done** in 137.26.

#### 137.C15 — Broadcast sends mouse reports and not pastes, against its design

- **Surface:** 137.22 review, against `DESIGN_DECISIONS.md`, "Paste, Broadcast and Close
  Guards" ("Broadcast is per tab and keyboard-only. Mouse, … mouse-tracking reports, … are
  pane-local. A key or paste is broadcast …").
- **What:** `write_input_to_terminal` broadcasts the active pane's mouse-tracking reports to
  every target (its bytes, in its encoding, whether or not the target tracks the mouse), and no
  paste path broadcasts at all.
- **Impact:** with broadcast on, a click or wheel in an application that tracks the mouse injects
  mouse reports into the other panes; a paste reaches only the active pane.
- **Fix (maintainer ruling, 2026-12-07):** mouse reports are not broadcast; they stay in their own
  pane. With broadcast on, a paste goes to every broadcast target (the other leaf panes of the
  same tab, the same set as typed keys, never a pane outside it), each wrapped for bracketed
  paste from its own snapshot; the paste guard runs once on the active pane's paste and its
  decision applies to every target. With broadcast off, a paste stays in the active pane.
- **Verification:** tests for whichever rule is ruled.
- **Scheduling:** 137.22b (directly after 137.22), once ruled.
- **Done** in 137.22b (2026-12-07): the mouse-report broadcast and `broadcast_mouse_report` are
  deleted; `send_paste_to_active_pane` and `send_paste_to_target` (now `&PerWindowState`) send
  to `paste_destinations(tab, source)`: the source pane, then the tab's other leaf panes when
  that tab has broadcast on at send time, each wrapped from its own snapshot. Ten tests (mouse
  stays local; Safe, bypassed and confirmed pastes fan out per pane; broadcast off; never into
  another tab; one dialog; a closed target), shown to fail with the fan-out or the old mouse
  broadcast restored.

#### 137.C16 — Windows Ctrl+Alt+Shift+symbol is taken for AltGr

- **Surface:** final review fix R1 (2026-12-07).
- **Impact:** on Windows only, a real Ctrl+Alt+Shift chord on a key whose shifted character is not
  a case change (Ctrl+Alt+Shift+`1`, text `!`) is read as the AltGr aggregate, so Ctrl and Alt are
  dropped and `!` is sent instead of the chord. Linux, the BSDs and macOS are unaffected, and so are
  Ctrl+Alt+letter, Ctrl+Alt+Space and Ctrl+Alt+digit without Shift on Windows.
- **Scope of fix:** `freminal/src/gui/terminal/key_event_builder.rs` (`modifiers`,
  `text_is_the_key`). The text alone cannot tell this chord from AltGr+Shift+`1`; the decision
  needs what winit's Windows layout cache reports for a key with no AltGr level under Ctrl+Alt
  (absent text, or the Shift-level character), which can only be confirmed on a Windows machine.
- **Approach:** on Windows, check the record's `logical_key` / `text` for an unmapped Ctrl+Alt key
  against `key_without_modifiers` and the layout's Shift level, then decide AltGr only when the
  text is neither the key nor its Shift level.
- **Verification:** the Windows run of the 137.25 manual checklist, plus a builder test with a
  Windows-shaped record of the confirmed shape.
- **Scheduling:** Task 88 (IME / CJK input, v0.16.0), which owns Windows text-input composition
  and needs the same Windows verification. Not this task: no Windows machine is available to the
  task, the chord is rare, and guessing winit's behaviour would trade one wrong case for another.

#### 137.C17 — macOS Ctrl/Cmd+Option drops Alt under the kitty flags

- **Surface:** re-review of the final review fixes (N1, 2026-12-07).
- **Impact:** with `[keyboard] macos_option_as_alt` naming the held Option side, Ctrl+Option+a and
  Cmd+Option+b lose the Alt bit in every encoding (`CSI 97;5u` under a kitty flag, not
  `CSI 97;7u`). The legacy half is the Task 152 rule (no `ESC` prefix with Ctrl or Cmd held); it is
  applied to the one modifier set every family reads. winit itself applies the policy only with
  neither Control nor Command held, and reports the key with Option ignored.
- **Scope of fix:** `freminal/src/gui/terminal/key_event_builder.rs` (`modifiers`, macOS arm) and
  `alt_text.rs`; documented today as a difference in `KITTY_PROTOCOL_REFERENCE.md`.
- **Approach:** a maintainer decision: keep the shipped behaviour (documented), or keep Alt for the
  kitty family when the policy names that Option side (legacy unchanged). Changing it changes
  user-visible bytes, so it is not done without a ruling.
- **Verification:** builder tests for the ruled shape; the macOS checklist run.
- **Scheduling:** decided with the 152.C2 macOS checklist run (maintainer), which is where the
  behaviour can be observed; a change, if ruled, ships in the same post-v0.13.1 follow-up PR as
  any 152.C2 fix.

#### 137.C18 — Broadcast input reaches a held pane's ended program

- **Surface:** merge of `v0.13.1-conformance` (Task 154's `--hold`) into the Task 137 branch,
  2026-12-07; raised by the orchestrator.
- **Impact:** with broadcast on, a key typed or a paste made in a running pane is also sent to
  every other leaf pane of the tab. A held destination (its program has exited and `--hold`
  keeps it open with the exit status) is not gated: the bytes go to a PTY whose child is gone, so
  they are discarded, and the held pane stays open. Typing into the held pane directly closes it.
  The merge keeps this behaviour unchanged: it is what the integration side did (its
  `broadcast_key_bytes` wrote to every target sender without a gate), and the Task 137 per-pane
  encoding and paste fan-out preserve it.
- **Scope of fix:** `freminal/src/gui/terminal/key_input.rs` (`KeySender`, the broadcast
  targets), `freminal/src/gui/actions.rs` (`paste_destinations`, `send_paste_from`), and the
  broadcast target list built in `widget.rs` / `app_impl.rs`, with the close follow-up frame.
- **Options (a maintainer ruling is needed):**
  1. Close the held destination, as typing into it would: a broadcast key or paste that would
     send bytes to a held pane marks it `CloseRequested` and requests the close frame. Consistent
     with the direct-input rule; one broadcast keystroke can close several held panes at once.
  2. Skip held destinations: they are left out of the broadcast target list, receive nothing and
     stay open showing their exit status. Nothing is discarded silently into a dead PTY, and a
     held pane closes only by input aimed at it.
- **Verification:** tests that a broadcast key and a broadcast paste with a held destination
  follow the ruled option, with the running destinations unaffected, and that a held source
  still closes and sends nothing.
- **Ruling (maintainer, 2026-12-07):** option 2. Held destinations are skipped: left out of the
  broadcast target list, they receive nothing and stay open; a held pane closes only by input
  aimed at it.
- **Scheduling:** Task 159 (v0.13.1).

### Phase 2: activation (2026-12-06)

Decomposed on `task-137/keyboard-encoder` at `2eb2e1da`. That commit contains the Phase 1 seam,
Tasks 152, 153 and 134, and `main`. Four READ-ONLY recon passes fed it: the encoder, the GUI
key path, windowing with the frame-path harness, and xterm and kitty behaviour. kitty was read
for behaviour only, and nothing was copied.

**Status: decided.** The maintainer ruled every P2-D1 to P2-D12 as recommended on 2026-12-06
(see "Maintainer rulings" below the table). Implementation starts at 137.5. Where a subtask
says "if P2-Dn is (b) …", the condition is moot: every decision is (a), or (b) for P2-D8.

#### Phase 2 findings

**The encoder (`freminal-terminal-emulator/src/input.rs`, 4,169 lines).**

- `TerminalInput::to_payload` takes eight positional mode arguments, under a
  `too_many_arguments` allow.
- The kitty path runs only when flag 1 or 8 is set (`:608`). Flags 2, 4 and 16 alone take the
  legacy branch, which ignores `KeyEventMeta`. That is B10.
- `TerminalInput` cannot express:
  - modifiers on a text key (`Ascii`, `NonAscii`; `Ctrl(u8)` hard-codes modifier 5);
  - modifiers on Enter, Tab, Backspace or Escape (unit variants);
  - unshifted, shifted or base-layout identity (`us_qwerty_shifted`, and `base = codepoint`
    at `:856`);
  - a pure-text event (key number 0).
- `InputModes` lives in the GUI (`gui/terminal/input.rs:1136`, `pub(super)`). The VT52 mode is
  not in `TerminalSnapshot` at all, so P18 needs a snapshot field.
- Locations, for the contracts below:
  - B5: `build_csi_u` at `:842-863`.
  - B6: `:644` and `:1054-1062`.
  - B8: `:1136-1183` and `:1217-1225`.
  - B9: `:1067`, `:1086` and `:1102`.
  - B13: `:755`.
  - N1: `:668` and `:1082`, with the GUI at `input.rs:~1995`.
  - N2: the legacy branch, and `functional_event_code`.
  - N3: the `KittyFunctional` arm at `:1378`.
  - N4: no Menu encoding exists.
  - N6: `:866-877`.
  - `modifyOtherKeys`: only `Ctrl(c)` at `:641-647`.

**The GUI path (`freminal/src/gui/terminal/input.rs`).**

- `write_input_to_terminal` (`:1687-2979`, about 1,290 lines, `too_many_lines` allow) is one
  loop over `raw.events`.
- The only production reads of the identity table are `sides_at` at `:1780` (Super) and
  `:1959` (macOS Option).
- Where each finding lives:
  - B2: modified Enter `continue`s at `:1970`.
  - B3: the bare variants at `:2000`, `:2105` and `:2346`.
  - B4: there is no text-key `Event::Key` arm, so identity comes only from `Event::Text`, and
    every `Event::Text` is a Press.
  - B7 and N5: `control_key` at `:998` drops Ctrl+0, Ctrl+1, Ctrl+9 and most punctuation.
  - B12: only F1–F12 are matched. egui 0.37 has F13–F35.
  - B16: `egui_key_to_terminal_input` at `:1064` rebuilds releases. It runs before the binding
    check, so the release of a bound key is still forwarded.
  - N6: the whole `Event::Text` is the associated text, at `:1926`.
- The Task 114 raw path (keypad, media, print, pause, menu) gets no `KeyRecord`. It has no text,
  location or sides, and it is drained after the pane's other input. B11 needs its identity.
- **Broadcast (R33).** `broadcast_key_bytes` replays bytes encoded once with the active pane's
  modes. Its doc comment ("each pane applies its own … mode") is wrong. Every pane's `arc_swap`
  is readable on the GUI thread, so encoding per target needs no new channel.
- **Paste (Q15).** The windowing paste intercept (`event_loop.rs:906-952`) consumes
  `command` + `v` before egui-winit sees it, and builds no record.
  - On Linux and Windows `command` is Ctrl, so a lone Ctrl+V always pastes, even though the
    binding map's Paste is Ctrl+Shift+V.
  - That is a hard-coded shortcut outside `BindingMap`, and it takes Ctrl+V from vim's
    visual-block mode and readline's quoted-insert.
- **IME.** The terminal widget never sets `PlatformOutput.ime`, so egui-winit never enables
  IME and `Event::Ime` never reaches the terminal. K13 therefore has no production trigger in
  v0.13.1.

**Windowing.**

- The tracker already gives a record the state after its own event. B14 is a GUI defect: the
  modifier-key arms (`input.rs:2245-2324`) read egui's aggregate, which on X11, Wayland and macOS
  is stale until the following `ModifiersChanged`.
- **152.C1.** `ModifiersChanged.platform` cannot distinguish "not macOS" from "macOS named no
  side". Both are `None`, so the tracker keeps the side it carried. The fix needs a typed
  `PlatformSides { NotReported, Reported(SideModifiers) }` input.
- **137.C4.** winit 0.30.13 drops AltGr's fake LCtrl (`windows/keyboard.rs:711-722`, on both the
  down and up paths). The exception is `WM_SETFOCUS`, which synthesises a `ControlLeft` press
  with AltGr held (`:94-98`, `:379-397`). The next `ModifiersChanged` (Control false while AltGr
  is held) clears it. `next_sides` is already correct, and only a pinning test is needed.
- **winit 0.30 has:**
  - logical `Hyper`, `Meta`, `AltGraph` (xkb maps ISO_Level3 to it), `CapsLock`, `NumLock`,
    `ScrollLock` and F13–F35;
  - media Play, Pause, Record, FastForward, Rewind, TrackNext, TrackPrevious, Stop and
    PlayPause.
- **winit 0.30 does not have:**
  - ISO_Level5 (unidentified);
  - MediaReverse;
  - lock state;
  - aggregate hyper or meta.
- egui 0.37 has no Hyper, Meta, AltGraph or the extra media keys. Those arrive as records that
  emitted no egui event.

**The frame-path harness (137.C5, 153.C2).**

- **`update` cannot be driven in a test.**
  - `WindowHandle` holds an `EventLoopProxy`, which needs a live winit event loop and a display.
    `update` uses it eagerly (`notify_wake.retarget`).
  - `drain_retired_gl` uses the `glow::Context` eagerly.
  - The `gl-offscreen` alternative in 137.C5 therefore means changing the `WindowHandle` API as
    well, not only adding a test constructor. It is rejected.
- **`FreminalTerminalWidget::show` runs headless.** Its only GL use is inside the deferred
  `PaintCallback` closure (`widget.rs:4336`). Every input is constructible today (see
  `test_support.rs`), and no test calls it yet.
- **The pass prologue** (`app_impl.rs:1565-1577`) needs only the window's own state, so it
  extracts to a `PerWindowState` method.
- **What stays untested:** that `update` calls the prologue before its two later early returns
  (`:1839` and `:1862`), anything in the `PaintCallback`, and `update`'s damage aggregation.

**Golden-vector harness.** 722 vectors.

| List                   | Entries |
| ---------------------- | ------- |
| `KNOWN_DEVIATIONS`     | 238     |
| `OPEN`                 | 43      |
| `ACCEPTED_DIVERGENCES` | 8       |
| `UNREPRESENTABLE`      | 20      |

`KNOWN_DEVIATIONS` by tag:

| Tag | Entries | Tag             | Entries |
| --- | ------- | --------------- | ------- |
| B7  | 57      | B12             | 8       |
| B3  | 31      | B5              | 5       |
| B8  | 26      | B16             | 5       |
| B6  | 16      | N3              | 4       |
| B4  | 16      | N1, N2, N4      | 2 each  |
| B11 | 13      | MOK-ALT         | 2       |
| B9  | 12      | LOCK-STATE      | 2       |
| B2  | 12      | TEXT-MULTICHAR  | 1       |
| B1  | 12      | KEYPAD-MODIFIER | 1       |
| N5  | 9       |                 |         |

`OPEN` by question:

| Question                      | Entries |
| ----------------------------- | ------- |
| Q14                           | 18      |
| Q6                            | 6       |
| Q2                            | 5       |
| Q15                           | 3       |
| Q3, Q16                       | 2 each  |
| Q1, Q4, Q7, Q9, Q10, Q12, Q17 | 1 each  |

`lower_today` (`tests/kitty_keyboard_vectors/lowering.rs`) is a hand-written model of the GUI,
because the emulator crate cannot depend on the GUI. A GUI fix therefore does not move the
ratchet, which is why 137.8 moves the GUI half of the ratchet onto the real GUI code.

**Benchmarks.** `bench_to_payload` (`legacy_mix`, `kkp_mix`; flags 0 and 1 only) does not
cover flags 2, 4, 8 or 16, text with modifiers, the keypad, or event types. 137.7 adds coverage
before any encoder change. The GUI's per-event loop has no benchmark. This follows the ruling
at the 137.4 merge: its cost grows only with the pass's events, so it gets no capture.

#### Corrections to the plan found by Phase 2 recon

1. **The goal line contradicts the source rule.** "The bytes … match kitty's
   `key_encoding.c` for every flag combination" contradicts `freminal-kitty-protocol-work`
   (spec first, kitty only as tie-breaker). The 137.1 vectors already follow the spec.
   Proposed wording: "match the kitty keyboard spec, with kitty's behaviour as the tie-breaker
   where the spec is silent."
2. **Q1's "0x1F per X" is likely wrong.** xterm has no special case for Ctrl+`-` and passes
   Xlib's bytes, which leave `-` unchanged. Only Ctrl+Shift+`-` (`_`) gives 0x1F. Confidence is
   medium, because the Xlib rule is not in `input.c`. The test `ctrl_minus_ascii_is_0x1f` pins
   freminal's own behaviour, not xterm's.
3. **O03 and O06 are suspect.** These are Alt+Tab and Alt+a at `modifyOtherKeys` 1, expecting
   `CSI 27;3;…~`. That follows ctlseqs, but xterm's code (`filterAltMeta`) drops a bare Alt
   when Alt and Meta share Mod1, which is the common keymap, so it sends the ESC prefix. The
   documentation and the code disagree; see P2-D9.
4. **The keypad note is half the story.** "The application keypad sends SS3 with no modifier;
   xterm adds one" (A12/B5) holds only with NumLock off. With NumLock on and xterm's default
   `numLock` resource, the keypad sends the plain character in DECKPAM (Q4).
5. **K2–K11 were never enumerated.** The scope sketch named them only as a range. They are
   defined by the subtasks below; see the mapping table.
6. **K13 has no production trigger** (see IME above). The `U11`–`U15` vectors exercise the
   encoder's pure-text path only.
7. **The 137.C5 alternative is not small.** The offscreen-GL option is far larger than the
   cleanup entry states, so the narrowed seam in 137.5 replaces it.
8. **P18 needs a snapshot field.** VT52 mode is not in `TerminalSnapshot`. Adding the field is
   in scope, and it is not a transport change.

#### Answers to Q1–Q17

These come from the spec text, from kitty as tie-breaker where the spec is silent, and from
xterm for flag-0 keypad and `modifyOtherKeys` behaviour that the kitty spec does not cover.

| Q   | Answer                                                                                          | Basis                                                                                                                                                                                           |
| --- | ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Q1  | Legacy Ctrl+`-` sends `-`                                                                       | Spec, "Legacy ctrl mapping of ASCII keys": "Any ASCII keys not in the table must be left untouched by ctrl." kitty agrees, and so does xterm (correction 2).                                    |
| Q6  | Flag 2 alone is non-legacy: `\e[P`, and `\e[A` under DECCKM                                     | The spec is silent on the press form under flag 2. kitty as tie-breaker (`encode_function_key`; keys.py).                                                                                       |
| Q8  | The base-layout key is omitted when it equals the key                                           | The spec allows both fields as optional. kitty as tie-breaker (it sets the alternate key only when it differs).                                                                                 |
| Q9  | With DECBKM set, Ctrl+Backspace sends `0x7f`; reset, `0x08`                                     | This is flag-0 legacy. Spec: "Backspace and ctrl+Backspace are swapped in some terminals." xterm: `IsBackarrowToggle`, `Input()`.                                                               |
| Q10 | Modified F3 sends `CSI 13;m~` in legacy mode as well                                            | Spec, "Legacy functional keys": the modified form's letter set `{ABCDEFHPQS}` has no `R`, and the note says "CSI R conflicts with the Cursor Position Report, so it was removed". kitty agrees. |
| Q12 | A lock key's own event carries its bit, including the effect of the event                       | Spec, "Modifiers": "the corresponding modifier's bit must be set to the modifier state including the effect for the current event." Blocked by the missing lock state (P2-D6).                  |
| Q16 | DECKPAM with NumLock off sends `SS3 <1+mods> <final>` (`\eO2j`); NumLock on sends the character | xterm `Input()` (the `IsKeypadKey` branch, `MODIFIER_PARM`). The kitty spec does not cover DECKPAM.                                                                                             |
| Q16 | VT52 keypad sends `ESC ? <final>` with no modifier                                              | xterm (`allowModifierParm` skips at VT52).                                                                                                                                                      |
| Q17 | `modifyOtherKeys` 2, Ctrl+Shift+a sends `CSI 27;6;65~`                                          | xterm `ModifyOtherKeys`, case 2 (`input_char` is the shifted keysym).                                                                                                                           |

The Q16 and Q17 rows apply only once P2-D4 and P2-D9 are settled.

Questions that are maintainer decisions:

- Q2, Q3, Q4, Q7, Q11/Q14, Q13 and Q15, plus Q17's Alt case.
- Q11 and Q14 are listed because the spec sentence can be read either way.

They are P2-D1 to P2-D12 below.

#### Maintainer decisions needed (P2-D1 to P2-D12)

| #      | Question                                                                               | Options                                                                                                                                                                                                                                                                                                                                                                 | Recommendation                                                                                                                                                                                                                                            |
| ------ | -------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| P2-D1  | Q2: legacy Ctrl+Shift+digit or punctuation                                             | (a) `CSI <unshifted>;6u`, per the spec's example table (Ctrl+Shift+3 is `CSI 51; 6 u`) and its rule "Any other combination of modifiers … CSI u". (b) kitty: substitute the shifted key, then the Ctrl table (Ctrl+Shift+2 is `0x00`, Ctrl+Shift+3 is `#`).                                                                                                             | (a). It follows the spec text, which is explicit, and (b) loses Ctrl on Ctrl+Shift+3. Differs from kitty.                                                                                                                                                 |
| P2-D2  | Q3: a text key's release under flag 2 without flag 8                                   | (a) kitty: `\e[97;1:3u`. (b) Nothing, per the spec note "Key events that result in text are reported as plain UTF-8 text, so events are not supported for them".                                                                                                                                                                                                        | (a). A release produces no text, and "Report event types" says releases are reported. kitty agrees. This keeps `A16` (a repeat sends `a`).                                                                                                                |
| P2-D3  | Q11/Q14: modified Enter, Tab and Backspace under flag 1                                | (a) kitty: `CSI 9;2u`, `CSI 13;5u`, `CSI 127;3u`. (b) The legacy bytes, reading "The only exceptions are the Enter, Tab and Backspace keys which still generate the same bytes as in legacy mode" as covering modified keys too.                                                                                                                                        | (a). The exception exists so that "reset" can be typed, which needs only the unmodified keys. This resolves 18 OPEN vectors.                                                                                                                              |
| P2-D4  | Q4: DECKPAM with NumLock on                                                            | (a) xterm's default: NumLock on sends the character. NumLock is inferred per key from the keypad key's logical key, and DECRQM `?1035` answers 3 (permanently set). (b) Keep SS3 (today).                                                                                                                                                                               | (a). `smkx` (`\E[?1h\E=`) turns DECKPAM on for every curses application, and (b) then breaks numpad digit entry. This changes the 147.5 behaviour and the escape-sequence documents.                                                                      |
| P2-D5  | Q7: a pure-text event under flag 8, and under flags 8 and 16                           | (a) Spec for 8\|16, `CSI 0;;<cps>u`; raw UTF-8 for 8 alone. (b) kitty: always raw UTF-8 (its IME commit bypasses the encoder). (c) The spec form for both.                                                                                                                                                                                                              | (a). The spec names key 0 for this case under flag 16. The spec is silent for 8 alone, so the tie-breaker gives raw. The 8\|16 form differs from kitty. Moot until IME exists (P2-D11).                                                                   |
| P2-D6  | K14: lock-key events under flag 8 without lock state                                   | (a) Ship CapsLock, NumLock and ScrollLock press and release under flag 8 without the lock bits, as the documented `LOCK-STATE` deviation. (b) Emit none until winit exposes lock state.                                                                                                                                                                                 | (a). The spec requires the events. The missing bit is the same deviation every flag-8 key already carries.                                                                                                                                                |
| P2-D7  | Q13: legacy F13–F35, media, print and pause                                            | (a) `CSI u` at flag 0 (kitty, and the spec's "Any key events not described in this section are sent using the standard CSI u encoding"). (b) Ignore (today; the spec allows it). (c) A config option.                                                                                                                                                                   | (a). It follows the task goal and the spec's default sentence, and it resolves 8 `ACCEPTED_DIVERGENCES`.                                                                                                                                                  |
| P2-D8  | Q15: a lone Ctrl+V on Linux and Windows                                                | (a) It keeps pasting, recorded as an accepted divergence. (b) It reaches the application (`0x16`, or `CSI 118;5u`), and paste happens only through `BindingMap` (Ctrl+Shift+V), the Paste key, and Cmd+V on macOS. That needs egui-winit's clipboard shortcuts turned off for terminal windows, and the windowing intercept narrowed to the Paste key plus macOS Cmd+V. | (b). Today's intercept is a hard-coded shortcut outside `BindingMap` (an architecture-skill violation), and it breaks vim's visual-block mode. A short audit (137.20) runs first. It is a user-visible change: Ctrl+V stops pasting on Linux and Windows. |
| P2-D9  | Q17: Alt+a and Alt+Tab at `modifyOtherKeys` 1 (O03, O06)                               | (a) The ESC prefix, matching xterm's code with the common keymap, and `CSI 27;3;<c>~` only at `modifyOtherKeys` 2. (b) `CSI 27;3;<c>~` at level 1, matching ctlseqs.                                                                                                                                                                                                    | (a). It matches what xterm actually sends. O03 and O06 are corrected, and level-2 vectors are added.                                                                                                                                                      |
| P2-D10 | Composed text (macOS Option not used as Alt, AltGr) under flags 8 and 16: the key code | (a) The physical key's unshifted code, with the composing modifiers removed (`CSI 97;;229u`). (b) Key 0, as in the spec's example `CSI 0;;229u`.                                                                                                                                                                                                                        | (a). The spec uses 0 only "if the terminal emulator receives no key information", and freminal has it. It also keeps press and release codes equal.                                                                                                       |
| P2-D11 | K13 (IME)                                                                              | (a) Defer to Task 88 (v0.16.0); Phase 2 ships only the encoder's pure-text path. (b) Enable IME on the terminal widget now.                                                                                                                                                                                                                                             | (a). Enabling IME is Task 88's scope (candidate window, preedit rendering).                                                                                                                                                                               |
| P2-D12 | Structure: the encoder API and the harness split                                       | (a) As decomposed below: a new mode-free `KeyEvent` plus `EncodeModes` in the emulator crate; the shared vector table behind a `test-utils` feature; a GUI-level vector driver on the real GUI path. (b) Extend `TerminalInput` variants in place.                                                                                                                      | (a). (b) cannot carry key identity without becoming (a) with worse names. Per-destination broadcast (R33) needs a mode-free event.                                                                                                                        |

#### Maintainer rulings (2026-12-06)

Every decision is ruled as recommended. Details the rulings add:

- **P2-D1.** Legacy Ctrl+Shift+digit or punctuation sends `CSI <unshifted>;6u`. Differs from
  kitty.
- **P2-D2.** A text key's release under flag 2 without flag 8 is reported (`\e[97;1:3u`).
- **P2-D3.** Modified Enter, Tab and Backspace under flag 1 use `CSI u`; unmodified keys keep
  their legacy bytes. Recorded interpretation: the spec sentence "The only exceptions are the
  Enter, Tab and Backspace keys which still generate the same bytes as in legacy mode" exists so
  that `reset` can be typed after a crashed program, which needs only the unmodified keys.
- **P2-D4.** xterm's default: with NumLock on the keypad sends its character even under
  DECKPAM; NumLock is inferred per key from the keypad key's logical key; DECRQM `?1035` answers
  3 (permanently set). **This changes Task 147.5's behaviour** (DECKPAM sent SS3 for every
  keypad key). The 147.5 tests and the coverage documents are updated with it (137.18 and
  137.25).
- **P2-D5.** Pure text: `CSI 0;;<cps>u` under flags 8 and 16, raw UTF-8 under flag 8 alone.
- **P2-D6.** Lock-key events ship under flag 8 without lock bits, as the documented
  `LOCK-STATE` deviation.
- **P2-D7.** Legacy F13–F35, media, print and pause send `CSI u`.
- **P2-D8.** A lone Ctrl+V reaches the application. The hard-coded windowing paste on
  `command` + `v` is removed; paste stays on the `BindingMap`'s Ctrl+Shift+V (and the Paste
  key, and Cmd+V on macOS). The user-visible change is documented in `config_example.toml` and
  in "v0.13.1 release notes material" below (137.21).
- **P2-D9.** ESC prefix at `modifyOtherKeys` 1, `CSI 27;3;<c>~` at 2.
- **P2-D10.** Composed text uses the physical key's unshifted code.
- **P2-D11.** IME is deferred to Task 88; the absorption line is in `PLAN_VERSION_160.md`.
- **P2-D12.** The new `KeyEvent` encoder and the two-level ratchet, as decomposed.

The corrections listed above are applied: the goal line is reworded to spec-first; Q1 is
answered `-`; O03 and O06 are corrected in 137.14; the 137.C5 alternative is replaced by
137.5's seam; P18's snapshot field is in 137.13.

#### Maintainer ruling at 137.14 (2026-12-06): legacy Ctrl/Alt on non-ASCII keys

The spec is silent on legacy Ctrl or Alt with a non-ASCII key, so kitty is the tie-breaker
(user ruling). kitty's behaviour, read clean-room from `encode_key()` in `key_encoding.c`
(no code copied; `keys.py` has no test of this path, so it is from the code alone): in legacy
mode, when the modifiers are exactly Ctrl, Alt or Ctrl+Alt, the key is not a legacy ASCII key
and its base-layout key (the key at the same position on the US layout) is one, the base-layout
key is encoded instead; every other case is `CSI <code point>;<m>u`. freminal follows it fully:

| Key (Russian layout, physical `c`) | Bytes         |
| ---------------------------------- | ------------- |
| Ctrl+с                             | `0x03`        |
| Ctrl+Alt+с                         | `ESC 0x03`    |
| Alt+с                              | `ESC c`       |
| Ctrl+Shift+с                       | `CSI 1089;6u` |
| Super+с                            | `CSI 1089;9u` |
| Ctrl+ä, no ASCII base-layout key   | `CSI 228;5u`  |
| Alt+ä, no ASCII base-layout key    | `CSI 228;3u`  |
| Alt+Shift+non-ASCII                | `CSI <cp>;4u` |

This partly reverses Task 147.24's legacy Alt + non-ASCII rule (`ESC` + the typed text). With
`?1036` reset, Alt is still ignored (freminal's own; kitty has no `?1036`). macOS Option used
as a composer is unaffected: the GUI drops the composing modifier first (P2-D10).

#### Maintainer rulings at 137.20 (2026-12-07): the paste path

All as recommended:

- **P2-D13.** egui-winit's clipboard shortcuts are disabled for the one lone-Ctrl+V event only
  (off macOS); they stay on otherwise, so egui text fields keep Ctrl+C/X/V.
- **P2-D14.** The windowing layer reads the clipboard for a lone Ctrl+V on the first press
  only, not on auto-repeat.
- **P2-D15.** Ctrl+Shift+V does not paste inside an egui text field (bindings are suppressed
  while an overlay is open); Ctrl+V still does.
- **P2-D16.** The bound paste is one frame asynchronous; two requests in a frame keep the last
  guard mode.
- **P2-D17.** macOS Cmd+V chords paste as today; the Cmd intercept carries the guard bypass
  (Cmd+Alt+V) as `PasteGuardMode`.
- **P2-D18.** On a layout whose V-position key has a non-Latin logical key, the physical V key
  counts as Ctrl+V (the 137.14 base-layout rule).
- Accepted: `App::on_key_record`'s documentation is extended (a Ctrl+V record claims a
  windowing-injected paste event); an image-only clipboard no longer yields `PasteImage` on
  Ctrl+V (the terminal never handled it).
- Architecture: the windowing layer gains mechanism only (`WindowHandle::request_paste`, the
  one-event shortcut toggle, the cross-window read); the guard policy stays in the GUI.

#### v0.13.1 release notes material (Task 137)

User-visible keyboard changes, collected for the v0.13.1 release notes as each lands:

- (137.21) On Linux and Windows, Ctrl+V no longer pastes; it reaches the application (vim's
  visual-block mode, readline's quoted-insert). Paste with Ctrl+Shift+V (configurable as
  `paste` under `[keybindings]`).
- (137.21) Ctrl+Shift+V no longer pastes into freminal's own text fields (settings, rename,
  search); Ctrl+V does there. In the terminal, Ctrl+Shift+V pastes as before.
- (137.21) Alt with the keyboard's Paste key, off macOS, now goes through the paste guard; it
  previously bypassed it. The unguarded paste is `paste_unsafe` (Ctrl+Shift+Alt+V), and Cmd+Alt+V
  on macOS.
- (137.18) With NumLock on, the numeric keypad types digits even when an application enables
  the application keypad (`smkx`), matching xterm's default. The keypad `.` (NumLock on) types
  `.` there too, instead of `ESC O n`.
- (137.18) Under kitty keyboard flag 1 (disambiguate) without flag 8, the keypad operators
  (`+ - * / = ,` and `.`) type their character, as the spec requires for text-producing keypad
  keys, instead of `CSI 57413u` and similar. With Ctrl or Alt held they are still `CSI u`, and
  flag 8 is unchanged.

- (137.13, sent from 137.17) In VT52 mode the cursor keys send `ESC A`–`ESC D`, F1–F4 send
  `ESC P`–`ESC S`, and the application keypad sends `ESC ? <final>`, per xterm's VT52-style
  function-key table; freminal sent ANSI sequences there before.

- (137.14, sent from 137.17) Legacy Alt with a non-ASCII key whose physical position is an
  ASCII key sends `ESC` and the Latin base letter (Alt+с on a Russian layout is `ESC c`, which
  readline and emacs bind as Alt+c), instead of `ESC` and the typed character.
- (137.14, sent from 137.17) Legacy Alt or Alt+Shift with a non-ASCII key that has no ASCII
  base-layout key sends `CSI <code point>;3u` / `;4u` instead of `ESC` and the typed character.
- (137.14, sent from 137.17) Legacy Ctrl+Shift with a non-ASCII key sends
  `CSI <code point>;6u`.

- (137.22) With broadcast input on, each pane receives a typed key encoded for its own modes
  (cursor-key mode, kitty flags, 8-bit controls, auto-repeat), instead of the active pane's
  bytes.
- (137.22b) With broadcast input on, mouse clicks and wheel reports in an application that
  tracks the mouse no longer reach the other panes.
- (137.22b) With broadcast input on, a paste now reaches every pane in the tab, bracketed for
  each pane's own mode; the paste guard asks once.

#### Phase 2 subtasks

**Common contract.** These apply to every subtask unless it says otherwise.

- **Verification:** `cargo xtask test` and
  `cargo clippy --all-targets --all-features -- -D warnings`. Run `cargo xtask check-windows`
  for any change under `freminal-windowing/` or any `cfg(windows)` or `cfg(target_os)` code.
- **Ratchet:** each encoder or GUI subtask names the vectors it must flip. Their
  `KNOWN_DEVIATIONS` or `OPEN` entries are deleted, and the rows become `Expect::Bytes` where
  an OPEN question is answered. Every other entry must keep its pinned bytes, and a change to
  pinned bytes is a stop.
- **Prohibitions:**
  - no file outside the stated scope;
  - no change to a decision recorded here;
  - no copied kitty code (behaviour only);
  - no `as` casts (`conv2`);
  - no new bool fields or parameters (`freminal-state-representation`);
  - no plan or task numbers in source (`freminal-source-comments`);
  - no change to a test's asserted bytes except those the subtask names;
  - do not proceed to the next subtask.
- **Stop:** report the files changed, the vectors flipped and the verification results, then
  await review. Also stop and report if a pinned vector's bytes change unexpectedly, if the spec
  and the recorded answer disagree, or if a function would grow past its allow for lack of a home
  (`freminal-extend-or-extract`).

**Order and K mapping.**

| Subtask | K item                                 | Tags and questions closed                                |
| ------- | -------------------------------------- | -------------------------------------------------------- |
| 137.5   | (137.C5, 153.C2)                       | none                                                     |
| 137.6   | B14 (windowing half)                   | 152.C1, 137.C4                                           |
| 137.7   | K1/K2: the encoder model               | none (no behaviour change)                               |
| 137.8   | K2: the GUI-level ratchet              | none (moves the GUI half of the ratchet)                 |
| 137.9   | Baseline capture                       | none                                                     |
| 137.10  | K3: navigation, F-keys and system keys | B8, B10/Q6, B13/Q10, N2, N4, Q13                         |
| 137.11  | K4: Enter, Tab, Backspace and Escape   | B3 and B9 (encoder halves), Q9, Q11/Q14; `kcbt`          |
| 137.12  | K5: modifier, lock and keypad keys     | N3, B11 (encoder), Q4, Q16, KEYPAD-MODIFIER, K14 encoder |
| 137.13  | K5b: VT52 keypad                       | P18                                                      |
| 137.14  | K6: text keys and Ctrl mapping         | B1, B6, B7, N1 (encoder halves), Q1, Q2, Q17, MOK-ALT    |
| 137.15  | K7: alternate keys and associated text | B5, Q8, N6, Q7, TEXT-MULTICHAR                           |
| 137.16  | K8: the GUI `KeyEvent` builder         | B14 (GUI half); P2-D10                                   |
| 137.17  | K9: the GUI switches to `KeyEvent`     | B2, B3, B4, B7/N5, B12, B16 (GUI); 137.C2, 137.C3        |
| 137.18  | K10: raw-key identity                  | B11 (GUI)                                                |
| 137.19  | K11: missing keys and lock-key events  | MISSING-KEYS, K14 (GUI)                                  |
| 137.20  | Q15 audit (READ-ONLY)                  | none                                                     |
| 137.21  | Q15: Ctrl+V                            | Q15 (if P2-D8 is (b))                                    |
| 137.22  | R33: per-destination broadcast         | R33                                                      |
| 137.23  | Delete the old key encoding            | none                                                     |
| 137.24  | After-capture and gate                 | none                                                     |
| 137.25  | K12: documentation                     | none                                                     |
| K13     | IME                                    | deferred to Task 88 (P2-D11)                             |

Sequencing:

- The subtasks run strictly in order on one branch: no two implementers at once, and no
  parallel lanes.
- 137.5 is first because 137.16 is the first consumer of `KeyIdentity` beyond the 137.4 Super
  and Option reads.
- 137.10–137.15 change only the encoder. Each is checked at both ratchet levels.
  - The encoder lists are checked against `KeyEvent` vectors.
  - The GUI lists cannot move until 137.17, because the GUI still sends `TerminalInput`.
- 137.17 flips the GUI-level entries whose encoder halves are already fixed.

##### 137.5 — Frame-path harness: the pass prologue and `show()` (137.C5, 153.C2)

- **Scope.**
  - `freminal/src/gui/window.rs`;
  - `freminal/src/gui/app_impl.rs`, the prologue call site only;
  - `freminal/src/gui/terminal/widget.rs`, its test module and one `#[cfg(test)]` accessor for
    `key_identities`;
  - `freminal/src/gui/terminal/test_support.rs`.
- **What.**
  - Move the block at `app_impl.rs:1565-1577` into
    `PerWindowState::resolve_key_pass(&mut self, ctx: &egui::Context)`. It reads `raw.events`,
    runs `KeyIdentityTable::resolve_pass` and installs the table. `update` calls it as the first
    statement after `windows.remove(&window_id)`, with a comment stating why it is first. There
    is no behaviour change.
  - Add `ShowHarness` to `test_support.rs`. It holds:
    - a headless `egui::Context`, used for the widget and every pass;
    - a `FreminalTerminalWidget::new(&ctx, &Config::default())`;
    - a `new_render_state(...)`, a `PaneRenderCache::new()` and a `ViewState::new()`;
    - the channels, a `PresentRegion` and a `BindingMap`.

    It runs `show()` in `ctx.run_ui` with an explicit `screen_rect`, calls
    `drop_without_applying_deltas()`, and never executes the paint callback. Snapshots come from
    `TerminalEmulator::new_headless` with a steady cursor (`\x1b[2 q`) and the trail off.
- **Tests.**
  - 137.C5: queue records through `on_key_record`, then run `resolve_key_pass`. Assert that the
    queue is empty, `key_side_modifiers` advanced, and the widget's table is populated. A second
    pass with no events yields an empty table.
  - 153.C2: through `show()` itself, over two frames, one test per arm.
    - The reuse arm keeps `previous_cursor_quad`, and the damage is `Unchanged`.
    - The cursor-only arm (`CUP` only) records `CursorQuadRect::drawn` of the new position. The
      test confirms first that `row_epochs` are unchanged; if they are not, stop and report.
    - The full-rebuild arm records the fresh quad.
    - The `cursor_state_changed`-gated `BoundedDamageSpans` fields: content plus cursor versus
      content only.

    Each test must fail if its arm records the wrong quad. Check this by temporarily breaking
    the arm, and say so in the report.
  - One key test through `show()`: an `Event::Key` with a record reaches `input_rx`. This
    proves `show` passes the table to the input path.
- **Untested, recorded in the done note:**
  - that `update` calls the prologue before the `:1839` and `:1862` early returns;
  - the `PaintCallback`;
  - `update`'s damage aggregation.
- **Prohibitions.**
  - No change to `show`'s parameters.
  - No helper extracted only for a test, apart from the prologue, which 137.C5 names and which
    is one cohesive unit: the window's key state, resolved once per pass.

**Done** (2026-12-06). `PerWindowState::resolve_key_pass` is called first after
`windows.remove`. `ShowHarness` lives in `freminal/src/gui/test_support.rs` (the contract's
`terminal/test_support.rs` path does not exist). Seven tests: one prologue test (`window.rs`)
and six `show_frame_tests` (`widget.rs`), each shown to fail when its arm, the gate, or the
table hand-off is broken. The cursor-only premise holds once the first frame touches the
bottom row: a buffer grows rows only down to the cursor, so a `CUP` to a new lower row
changes `row_epochs` by itself. Untested, as listed: the prologue's position before the two
later early returns, the `PaintCallback`, and `update`'s damage aggregation. Closes 137.C5
and 153.C2.

##### 137.6 — Side tracker: macOS no-side, AltGr focus-in (152.C1, 137.C4)

- **Scope:** `freminal-windowing/src/modifier_tracker.rs` and `freminal-windowing/src/key_record.rs`
  (the adapter call), with their tests.
- **What.**
  - Replace `ModifiersChanged.platform: SideModifiers` with
    `platform: PlatformSides { NotReported, Reported(SideModifiers) }`.
    `side_event_from_window_event` builds `Reported` on macOS and `NotReported` elsewhere.
  - Under `Reported`, a held modifier whose reported side is `None` becomes `Unknown`. It does
    not keep the side it carried.
  - Under `NotReported`, the current rules are unchanged.
  - Update `platform_reported_sides_overwrite_the_tracked_state_where_pressed` for the new type.
- **Tests.**
  - 152.C1: a macOS `ModifiersChanged` with Alt held and no side yields `Unknown` after a
    tracked `Left`.
  - 137.C4: a synthetic `ControlLeft` press (origin `FocusSynthesized`, no aggregate Control),
    then `ModifiersChanged(empty)`, gives Control `None`.
- **Verification** includes `cargo xtask check-windows`.

**Done** (2026-12-06). `PlatformSides` replaces the bare `SideModifiers`; under `Reported` a
held modifier with no named side is `Unknown`. `key_record.rs` needed no edit (it never builds
the event). Four new tracker tests (the two contract cases, a reporting platform still
clearing, and the `NotReported` carried-side rule pinned) plus three updated. Closes 152.C1
and 137.C4.

##### 137.7 — K1/K2: the mode-free `KeyEvent` and `EncodeModes` (no behaviour change)

- **Scope.**
  - new `freminal-terminal-emulator/src/input/key_event.rs`, declared from `input.rs`;
  - `freminal-terminal-emulator/src/input.rs`, exports only;
  - `freminal-terminal-emulator/tests/kitty_keyboard_vectors.rs` and a new
    `tests/kitty_keyboard_vectors/encoder.rs` beside its siblings;
  - `freminal-terminal-emulator/benches/buffer_benches.rs`.
- **Types.** All are plain data, `Clone`, `Debug` and `PartialEq`.
  - `KeyEvent { key: KeyId, mods: KeyModifiers, event: KeyEventType, text: Option<Box<str>> }`.
  - `KeyId { Text(TextKey), Functional(FunctionalKey), PureText }`.
  - `TextKey { unshifted: char, shifted: Option<char>, base_layout: Option<char> }`.
  - `FunctionalKey`. Its variants are:
    - `Escape`, `Enter`, `Tab`, `Backspace`, `Insert`, `Delete`;
    - `Left`, `Right`, `Up`, `Down`, `PageUp`, `PageDown`, `Home`, `End`;
    - `CapsLock`, `ScrollLock`, `NumLock`, `PrintScreen`, `Pause`, `Menu`;
    - `F(FunctionKeyNumber)`, where `FunctionKeyNumber` is a newtype that accepts 1–35 only;
    - `Keypad(KeypadKey)`, `Media(MediaKey)` and `Modifier(ModifierKey)`.
  - `KeypadKey`. Its variants are:
    - `Digit0` to `Digit9`;
    - `Decimal`, `Divide`, `Multiply`, `Subtract`, `Add`, `Enter`, `Equal`, `Separator`;
    - `Left`, `Right`, `Up`, `Down`, `PageUp`, `PageDown`, `Home`, `End`, `Insert`, `Delete`,
      `Begin`.
  - `MediaKey`. Its variants are `Play`, `Pause`, `PlayPause`, `Reverse`, `Stop`,
    `FastForward`, `Rewind`, `TrackNext`, `TrackPrevious`, `Record`, `LowerVolume`,
    `RaiseVolume` and `MuteVolume`.
  - `ModifierKey`. Its variants are `Shift`, `Control`, `Alt`, `Super`, `Hyper` and `Meta`, each
    with a `KeySide { Left, Right }`, plus `IsoLevel3Shift` and `IsoLevel5Shift`.
  - `EncodeModes`. It holds today's eight `InputModes` fields with their existing types, plus
    `meta_sends_escape: MetaSendsEscape` and `vt52: Decanm`.
    - The VT52 mode type already exists: `Decanm` (`buffer_states/modes/decanm.rs`, held by the
      parser and the handler). No new enum is added (task-lead correction at 137.7 launch).
    - `EncodeModes::from_snapshot` is not in this subtask. The emulator constructs it and the
      GUI keeps `InputModes` until 137.17.
  - Each functional key's spec code point is a `const fn` on its type. The existing `KKP_*`
    constants are reused, not duplicated.
- **Behaviour.** `KeyEvent::encode(&self, &EncodeModes) -> TerminalInputPayload` is in this
  subtask an adapter. It lowers to today's `TerminalInput` plus `KeyEventMeta` and calls
  `to_payload`, choosing the closest variant, so output is byte-identical to today wherever
  today can express the event. Later subtasks replace the adapter arm by arm with native
  encoding.
- **Harness.**
  - `encoder.rs` maps every key `Vector` to a `KeyEvent` directly, which is pure data mapping
    from the model.
  - It runs `encode` with a second set of lists, `ENCODER_DEVIATIONS`, `ENCODER_OPEN` and
    `ENCODER_UNREPRESENTABLE`, populated with today's adapter bytes and governed by the same
    ratchet rules.
  - The existing `lower_today` lists are untouched.
- **Benchmark.** Add the group `bench_encode_key` with the IDs:
  - `legacy_mix`: flags 0;
  - `kkp_mix`: flags 1;
  - `kkp_full_mix`: flags 31, with text keys with modifiers, events of every type, keypad keys,
    and associated text.

  The IDs are fixed here and must not change later. Each feeds a fixed event list through
  `KeyEvent::encode`.
- **Tests.**
  - `FunctionKeyNumber` accepts 1 and 35, and rejects 0 and 36.
  - Code-point tables against the spec's functional key table, as literal rows.
  - The adapter is byte-identical to `to_payload` on `bench_to_payload`'s mix.

**Done** (2026-12-06). `input/key_event.rs` with the types and the adapter; the encoder-level
ratchet (`tests/kitty_keyboard_vectors/encoder.rs`) runs every key vector through
`KeyEvent::encode`: 231 `ENCODER_DEVIATIONS`, 43 `ENCODER_OPEN`, 0 unrepresentable, and the
shipped `ACCEPTED_DIVERGENCES` reused unchanged. `bench_encode_key` (`legacy_mix`, `kkp_mix`,
`kkp_full_mix`) is added. Review deviations accepted:

- `FunctionKeyNumber::codepoint` and `FunctionalKey::codepoint` are plain `fn`, not `const fn`:
  `u32::from` is not usable in `const` and a raw `as` is forbidden.
- The Ctrl lowering falls back to `base_layout` when the typed key has no control code, as the
  GUI does today through the physical key (Ctrl+Cyrillic с).
- 32 encoder deviations whose GUI call-site guard hid them carry the nearest existing tag
  (B4, N2, B1, B9, B11, N3, B16). They are transient: each is resolved by the encoder
  subtasks 137.10–137.15.

##### 137.8 — K2: the GUI-level ratchet on the real GUI path

- **Scope.**
  - `freminal-terminal-emulator/Cargo.toml`: a `test-utils` feature;
  - new `freminal-terminal-emulator/src/test_support/kitty_key_vectors/` (`mod.rs`, `model.rs`,
    `vectors.rs`), behind `test-utils`;
  - `freminal-terminal-emulator/tests/kitty_keyboard_vectors*`;
  - `freminal/Cargo.toml`: the dev-dependency feature;
  - new `freminal/src/gui/terminal/key_vector_tests.rs`, a `#[cfg(test)]` module declared from
    `terminal/mod.rs`.
- **What.**
  - Move `model.rs` and `vectors.rs` (the table and its types) under `test-utils`. Both harnesses
    import from there.
  - The GUI driver, per vector:
    - builds the `KeyRecord` that winit would deliver: physical code, location, logical key,
      key without modifiers, text, text with all modifiers, transition, repeat and sides;
    - builds the egui events egui-winit 0.37 would emit for it, by porting the emission model
      from `lowering.rs` (137.1 item 2);
    - resolves a `KeyIdentityTable`;
    - runs the real `write_input_to_terminal`, the raw-key drain for Task 114 keys, through the
      `super_hold_state_tests` helpers (`run_pane`, `record`);
    - reads the bytes from `input_rx`.
  - Move the `KNOWN_DEVIATIONS`, `OPEN`, `ACCEPTED_DIVERGENCES` and `UNREPRESENTABLE` lists to
    the GUI module unchanged. They must pass as-is against the real GUI.
    - A vector whose real-GUI bytes differ from `lower_today` is a finding. Stop and report it,
      with the list of differences.
  - Delete `lowering.rs`. The emulator harness keeps the encoder-direct vectors (N2, N3) and the
    137.7 encoder lists.
- **Rule from here on.** A GUI behaviour change flips GUI-level entries, and an encoder change
  flips encoder-level entries. A subtask flips both where both apply.
- **Prohibitions.**
  - No change to `write_input_to_terminal` or the encoder.
  - The emission model stays test-only.
  - `test-utils` adds no production dependency, which `cargo machete` checks.

**Done** (2026-12-06).

- `freminal_terminal_emulator::test_support::kitty_key_vectors` (`model`, `vectors`, `ratchet`)
  behind `test-utils`; the emulator's integration tests reach it through a self
  dev-dependency with the feature. `lowering.rs` is deleted.
- The GUI driver (`freminal/src/gui/terminal/key_vector_tests/`: `driver.rs`, `emission.rs`,
  `deviations.rs`) builds each vector's `KeyRecord` and egui-winit 0.37 events, sets the modes
  by feeding a headless emulator the real escape sequences, and runs the real
  `write_input_to_terminal` or `drain_pending_raw_keys`. `run_pane` is re-implemented there
  (the `input.rs` helpers are private and out of scope).
- **Comparison with `lower_today`:** 685 of 702 key vectors identical; 17 differed, all in
  `UNREPRESENTABLE`. Each was classified (report to the orchestrator, 2026-12-06): the real
  path's bytes are wrong per the spec and the expected bytes are unchanged; they move to
  GUI-level `KNOWN_DEVIATIONS` (tag `MISSING-KEYS`, today's real bytes pinned) and are fixed
  by 137.19 (137.C6). No user-visible byte changed and no P2-D ruling was touched.
  `UNREPRESENTABLE` keeps M10.Level5 and Y03.Reverse ×2.
- **Lists.** GUI level: 243 known (incl. the 17), 43 open, 8 accepted, 3 unrepresentable.
  Encoder level: 231 known, 43 open, 8 accepted (`ENCODER_ACCEPTED`, a copy so each level moves
  its own entries), 0 unrepresentable, and 12 `DIRECT_DEVIATIONS` for the encoder-direct
  vectors (B9 ×6, N2 ×2, N3 ×4).
- Modelling assumptions documented in the driver: AltGr on physical `AltRight`, extra media
  keys with an unidentified physical code, pure text as a record-less `Event::Text`
  (137.C7).
- **Accepted by the orchestrator (2026-12-06):** the emulator crate's self dev-dependency with
  `test-utils` (so its integration tests see `test_support`), and the per-level copy of the 8
  accepted divergences (`ENCODER_ACCEPTED` beside the GUI-level `ACCEPTED_DIVERGENCES`), so a
  change at one level moves only that level's entries.

##### 137.9 — Baseline capture

- **Scope:** no code.
- **What.** On a quiet machine, with the orchestrator pausing other lanes, capture
  `bench_encode_key` and `bench_to_payload` as `before_137_phase2`. Record the numbers in the
  "137 benchmark record" below, using the `performance-benchmarks` format.
- **The gate:** 5%, confirmed on a re-run (maintainer correction, 2026-12-06: the hot-path gate
  is 5%, not the 15% default; key encoding is on the input hot path).

**Done** (2026-12-06). Recorded in "137 benchmark record" below.

##### 137.10 — K3: navigation, function and system keys

- **Scope:** `key_event.rs` and the emulator tests (the encoder-level harness lists).
- **Sequencing correction (task lead, at 137.10 launch).** `to_payload` stays as it is until
  137.23, because the GUI sends through it until 137.17. Therefore:
  - the terminfo changes (`kf15` … `kf63` here, `kcbt` in 137.11) move to 137.17, where the GUI
    starts sending those bytes; declaring them earlier would make the entry claim bytes the
    shipped GUI does not send (`freminal-terminfo`: implement first, declare second);
  - the 137.1-named `to_payload` pin tests are not edited; they are deleted with `to_payload`'s
    key arms in 137.23, and the spec bytes are pinned now by new `key_event.rs` tests.
- **What.** Native `encode` for the arrows, Home, End, Insert, Delete, PageUp, PageDown, F1–F35,
  PrintScreen, Pause, Menu and the media keys.
  - **Legacy (flags 0).** Use the spec's "Legacy functional encoding" table.
    - SS3 for DECCKM only when unmodified.
    - Modified F3 is `CSI 13;m~` (Q10).
    - Menu is `CSI 29~` (N4).
    - F13–F35 and media are `CSI u` per P2-D7. If P2-D7 is (b) or (c), the contract changes
      before work starts.
    - Lock bits are never encoded.
  - **Flag 1, 2 or 8.** Non-legacy forms: `CSI [ABCDEFHPQS]` or `CSI n ~`, no SS3 (B8, Q6).
    Event types under flag 2.
  - **Release or repeat without flag 2.** A release sends nothing; a repeat is encoded as a
    press (N2, spec "Report event types").
- **Ratchet.** At encoder level: B8 ×26, N4 ×2, and the N2 functional rows. Resolve OPEN Q6 ×6
  and Q10 ×1. Resolve ACCEPTED F19 and Y02 if P2-D7 is (a).
- **Tests.** New `key_event.rs` tests pin the spec bytes for every case above (legacy and
  each flag, DECCKM, S8C1T introducers, modified F3, Menu, F13–F35, media, release and repeat
  with and without flag 2). The 137.1 B8 and B13 pins on `to_payload` stay until 137.23.
- **Benchmark:** no measurement here; benchmarks run only in orchestrator-granted quiet slots
  (137.24 captures). `cargo bench --no-run` must build.

**Done** (2026-12-06). Native encoder in `input/key_event/functional.rs`; unmodified 7-bit
fixed-form presses return a static slice and every other sequence is one allocation (review
fix: the first version built 3–4 `String`s per key on the benchmarked path).

- Encoder level: B8 ×26 and N4 ×2 flipped; Q10 (`F07`) and Q6 ×6 (`F13/P`, `F13/L`, `N05` ×4)
  resolved to `Expect::Bytes`; `F19.F13` and `Y02` ×7 (P2-D7) now expect `CSI u`, so
  `ENCODER_ACCEPTED` is empty. The table has no functional N2 rows; release and repeat are
  pinned by the new `functional.rs` tests.
- GUI level (the GUI still sends through `to_payload`): those resolved vectors move to
  `KNOWN_DEVIATIONS` with today's bytes: `F07` → B13, the Q6 ones → B10, and `F19.F13` plus
  `Y02` ×7 → the new tag `LEGACY-CSI-U`. GUI-level `ACCEPTED_DIVERGENCES` is empty.

##### 137.11 — K4: Enter, Tab, Backspace and Escape

- **Scope:** `key_event.rs`, the emulator tests, `terminfo_truth_tests.rs`, and
  `freminal-terminal-emulator/tests/terminal_input_payload.rs` (pinned tests only).
- **What.** Native `encode`.
  - **Legacy.** Use the spec's C0 controls table: Alt gives the ESC prefix, Shift+Tab gives
    `CSI Z`, Ctrl+Backspace gives `0x08`. DECBKM swaps Backspace and Ctrl+Backspace (Q9). LNM
    and `?7727` keep today's behaviour.
  - **Flag 1.** Unmodified keys use legacy bytes, and modified keys and Escape use `CSI u`
    (Q11/Q14 per P2-D3; if P2-D3 is (b), the contract changes first).
  - **Release and repeat.** Under flags 1|2 without 8, a release sends nothing and a repeat
    sends the legacy bytes (B9).
  - **Flag 8.** Always `CSI u`, with event types under flag 2.
  - **modifyOtherKeys 2.** Modified Tab, Enter and Backspace become `CSI 27;m;<code>~` (O04).
- **Ratchet.** At encoder level: B3, B9, and O04. Resolve OPEN Q14 ×18 and Q9 ×1.

**Done** (2026-12-06). Native encoder in `input/key_event/functional/control.rs` (a child of
`functional.rs`, so it shares that module's private helpers without widening visibility).
Scope correction at launch: `kcbt` and the `to_payload` pins are not touched here (137.17 and
137.23). Legacy rows follow the C0 controls table, other combinations are `CSI <code>;<m>u`,
DECBKM swaps the plain/Ctrl columns, `modifyOtherKeys` ≥ 2 gives `CSI 27;m;code~` and level 1
keeps the table; the kitty family keeps legacy bytes only for unmodified Enter, Tab and
Backspace (P2-D3).

- Encoder level: 60 entries flipped (every `E00`, `E02`/`E03`, the GUI-guard `E04`/`E07`
  rows, `E09`, `O04`); Q14 ×18 and Q9 (`E13` expects `0x7f`) resolved.
- O03 (Alt+Tab at `modifyOtherKeys` 1) corrected to the ESC prefix per P2-D9 (`\x1b\t`,
  source xterm) and flipped here rather than in 137.14, because Tab is this subtask's key.
- GUI level: the 19 resolved rows and O03 are `KNOWN_DEVIATIONS` with today's bytes, tag B3.
- `?7727` applies only in the legacy family: with flag 2 alone an unmodified Escape is now
  `CSI 27u` (Q6), pinned by a test.
- `OPEN_QUESTIONS` drops the questions no list uses any more (Q6, Q8–Q11, Q13, Q14).

##### 137.12 — K5: modifier, lock and keypad keys

- **Scope:** `key_event.rs` and the emulator tests.
- **What.** Native `encode`.
  - **Modifier and lock keys** report only under flag 8 (N3). Lock keys report without lock
    bits, per P2-D6.
  - **Keypad, legacy (flags 0):**
    - Text-producing keys (NumLock on) send their text.
    - NumLock-off navigation keys send their non-keypad equivalents: KP Up gives `CSI A` or SS3
      under DECCKM, and KP Delete gives `CSI 3~`.
    - KP Begin is `CSI E`.
    - DECKPAM: with NumLock on, the character (P2-D4 (a)); with NumLock off,
      `SS3 [1+mods] <final>` (Q16). The NumLock state is carried by which `KeypadKey` variant
      the event is (a `Digit` or `Decimal` versus a navigation key), so `EncodeModes` needs no
      lock field.
    - **Correction from xterm source (task lead, at 137.12 launch; `input.c` `Input()`, the
      `KP_Home..KP_Begin` keysym translation and the `IsCursorKey` / edit-key branches).**
      NumLock-off navigation keys are never keypad forms: xterm folds them into the cursor and
      editing keys before the keypad branch, so DECKPAM does not affect them. Unmodified:
      KP Up/Down/Right/Left/Home/End/Begin are `CSI A B C D H F E` (`SS3` under DECCKM);
      KP PageUp/PageDown/Insert/Delete are `CSI 5~ 6~ 2~ 3~`. Modified: `CSI 1;m <final>`
      (even under DECCKM) and `CSI <code>;m~`. The `SS3 [1+mods] <final>` form (Q16) applies in
      DECKPAM to the keypad keys whose NumLock state the key itself does not reveal: the
      operators (`+ - * / = ,`) and KP Enter, which are encoded as NumLock off (today's
      behaviour, `SS3 k`, `SS3 M`; terminfo `kent=\EOM`). The digits and Decimal are the
      NumLock-on keys and send their character even under DECKPAM (P2-D4).
  - **Flag 1.** Text-producing keypad keys send their text (P03), and non-text keypad keys send
    `CSI <57399+>u` (P11, P12).
  - **Maintainer rulings at 137.12 review (2026-12-06).**
    - Text presence decides: a keypad event that carries text, with no non-lock modifier, is a
      text keypad key and sends its text under flags 1/2 without 8; an event with no text is a
      non-text keypad key and sends `CSI u` (spec, "Disambiguate escape codes": "all non text
      keypad keys will be reported as separate keys with CSI u encoding"; consistent with
      P03). The P16 vectors (no text) keep `CSI u`; seven with-text vectors expect the
      character. User-visible at 137.18: real operators carry text, so KP `+` under flag 1
      becomes `+`.
    - P15.Decimal (DECKPAM) expects `.`: keypad Decimal is a NumLock-on key (NumLock off reports
      KP_Delete), and xterm's `Input()` forces `keypad_mode` to 0 for a one-byte keypad string
      with NumLock set, so the character is sent (P2-D4 applied to Decimal). User-visible at
      137.18: `ESC O n` becomes `.`.
  - **Flag 8.** Always the keypad code point.
- **Ratchet.** At encoder level: N3 ×4, KEYPAD-MODIFIER ×1, and the encoder half of B11. Resolve
  OPEN Q4 ×1 and Q16 ×2.

**Done** (2026-12-06). `functional/modifier.rs` and `functional/keypad.rs`. Modifier and lock
keys report only under flag 8. Keypad text keys are decided by text presence (ruling above);
digits follow the same rule, and the P01/P03 vectors gained the text `5` that the 137.1 audit
rows specify (the table had built them without it). The legacy keypad delegates to the main-row
text, Enter and navigation encoders; DECKPAM gives `SS3 [1+mods] <final>` for the operators and
KP Enter only.

- Encoder level: 21 B11 entries and 3 N3 entries flipped (the fourth N3, `L02/enc.LeftShift`,
  is a direct `to_payload` call, deleted with it in 137.23); Q4 (`P02` → `5`) and Q16
  (`P17.C+KP5` → `\x1d`, `P17.S+KPEnter` → `\x1bO2M`) resolved; `P15.Decimal` corrected to
  `.`; seven with-text P16 vectors added. KEYPAD-MODIFIER (`P18`, VT52) moves to 137.13.
- GUI level: the resolved and new rows are `KNOWN_DEVIATIONS` with today's bytes (B11 and
  KEYPAD-MODIFIER); they flip at 137.18.
- `OPEN_QUESTIONS` drops Q4 and Q16.

##### 137.13 — K5b: VT52 keypad (P18)

- **Scope:**
  - `freminal-terminal-emulator/src/snapshot.rs` and the `build_snapshot` field copy;
  - `key_event.rs` and the emulator tests.
- **What.** `TerminalSnapshot::vt52_mode: Decanm`, copied from the handler's existing VT52
  state. With VT52 set, the keypad in DECKPAM sends `ESC ? <final>` without modifiers, and the
  arrows send `ESC A`–`ESC D` as today.
- **Correction (task lead, at 137.13 launch).** "As today" is wrong: no encoder path reads the
  VT52 mode, so in VT52 mode freminal sends ANSI cursor keys (`CSI A`) today. 137.C8 records
  it; this subtask fixes it. The VT52 key table is xterm ctlseqs, "VT52-Style Function Keys":
  - cursor keys `ESC A` `ESC B` `ESC C` `ESC D` in both cursor-key modes;
  - PF1–PF4 (F1–F4) `ESC P` `ESC Q` `ESC R` `ESC S`;
  - keypad numeric: the character (Enter `CR`); keypad application: `ESC ? <final>` (`p`–`y`
    for 0–9, `j k l m n o X` for `* + , - . / =`, `M` for Enter). The NumLock-on digits and
    Decimal still send their character (P2-D4), as in ANSI mode;
  - no modifier parameter anywhere in VT52 mode (xterm `allowModifierParm` returns false at
    the VT52 level); the kitty flags do not apply (CSI is not parsed in VT52 mode, so an
    application cannot set them there);
  - every other key keeps its ANSI encoding (the table has no entry for it).
- **Ratchet:** the P18 vectors.
- **P18 correction (task lead, at review).** P18 is a NumLock-on digit in the VT52 application
  keypad, and expected `ESC ? u`. xterm's `Input()` drops to the numeric keypad for a one-byte
  keypad string with NumLock set before any VT52 branch, so the digit types `5` (P2-D4, as for
  P15.Decimal); `ESC ? p`–`y` and `ESC ? n` are unreachable from the NumLock-on keys. P18 now
  expects `5`, and `P18.Multiply` (`ESC ? j`) covers the `ESC ? <final>` path. GUI level: both
  are `KNOWN_DEVIATIONS` (`\x1bOu` B11, `\x1bOj` KEYPAD-MODIFIER) until 137.17.
- **Benchmark:** `bench_build_snapshot`, before and after. One `Copy` field is expected to be
  noise. The gate is 5% (hot path), confirmed on two clean runs; see the gate procedure in
  "137 benchmark record".

**Done** (2026-12-06). Gate passed after 137.C9 and the bench methodology change (see
"137 benchmark record"). `functional/vt52.rs`
encodes the VT52 key table (137.C8); `TerminalSnapshot::vt52_mode` is copied from a new
`TerminalHandler::vt52_mode()` accessor (the handler's field is private) in
`collect_mode_fields`; `TerminalSnapshot::empty()` is `Decanm::Ansi`. No keypad key falls
through to the adapter in VT52 mode any more. P18 corrected as above.

##### 137.14 — K6: text keys and the Ctrl mapping

- **Scope:** `key_event.rs` and the emulator tests (encoder-level lists and the vector table
  edit below).
- **What.** Native `encode` for `KeyId::Text`.
  - **Legacy.** Apply the spec's "Legacy text keys" algorithm to the listed ASCII keys with
    Shift, Alt, Ctrl, Shift+Alt and Ctrl+Alt.
    - Alt gives ESC.
    - Ctrl uses the spec's Ctrl table literally, so `-` is unchanged (Q1).
    - Otherwise the shifted text, otherwise the key.
    - Ctrl+Space is `0x00`.
    - Every other combination, including Ctrl+Shift (P2-D1) and Super, gives `CSI u` with the
      unshifted code.
    - Non-listed keys and non-ASCII keys send their text, with Alt giving ESC per
      `meta_sends_escape`, which keeps the 147.24 rules.
  - **Flag 1.** Alt, Ctrl, Ctrl+Alt and Shift+Alt give `CSI u` with the full modifiers (B1, B6).
    Ctrl+J is `CSI 106;5u` (N1). Text keys with no modifier, or with Shift only, send text.
  - **Flag 8.** Always `CSI u`.
  - **modifyOtherKeys.** Ctrl+Shift+a is `CSI 27;6;65~` (Q17). Alt at level 1 is the ESC prefix
    and at level 2 is `CSI 27;3;<c>~` (P2-D9). Correct O06 (O03 was corrected in 137.11) and add
    the level-2 vectors.
    This is a vector-table change, and it is the only table edit allowed in this subtask.
- **Ratchet.** At encoder level: B1, B6, B7 and N1, plus MOK-ALT. Resolve OPEN Q1 ×1, Q2 ×5 and
  Q17 ×1.
- **Tests.** New `key_event.rs` tests pin `-` for legacy Ctrl+`-` and the rest of the legacy
  table; `ctrl_minus_ascii_is_0x1f` (a `to_payload` pin) goes in 137.23 (see the 137.10
  sequencing correction).

**Done** (2026-12-06). `input/key_event/text.rs` encodes text keys natively; the shared
sequence helpers moved from `functional.rs` to `input/key_event/sequence.rs` (private to
`key_event`). Events that would carry a flag-4 or flag-16 field still use the adapter, marked
`TODO(137.15)`.

- **Rules added at review:** the kitty rule for legacy Ctrl/Alt on non-ASCII keys (the
  maintainer ruling above); `?1036` reset strips Alt before every legacy rule (Alt+ä gives
  `ä`, Ctrl+Alt+с gives `0x03`); `modifyOtherKeys` level 2 reports the typed key's own code
  (Ctrl+с gives `CSI 27;5;1089~`, xterm reports the typed key at level 2; today's GUI sends
  `27;5;99`).
- **Vectors:** Q1 (`C19.-` → `-`), Q2 ×5 (`C21` → `CSI <key>;6u`), Q17 (`O05` →
  `CSI 27;6;65~`) resolved; O06 corrected to `ESC a`; O07 (`CSI 27;3;97~`) and O08
  (`CSI 27;3;9~`) added. A21 split: flag 2 alone is the non-legacy family (the Q6 ruling,
  kitty tie-breaker), so `A21/f2` expects `CSI 97;5u`. A17 (Q3, P2-D2) expects
  `CSI 97;1:3u`. `OPEN_QUESTIONS` drops Q1, Q2, Q3 and Q17.
- **Encoder level:** 96 entries flipped (B1 ×12, B6 ×14, B7 ×54, MOK-ALT `O06`, B4 ×6, B16 ×5,
  N2 ×2, LOCK-STATE `A49`). Six stay for 137.15 (`A28` ×2, `A36`, `A56`, `A57`, `X08`: they
  carry a flag-4/16 field).
- **GUI level:** the resolved and new rows are `KNOWN_DEVIATIONS` with today's bytes (B7, B6,
  MOK-ALT, B3 for `O08`, B10 for `A21/f2` and `A17/f2`); `O06` and `A17/f1|2` already match.
- **Existing tests whose asserted bytes changed here** (encoder only):
  `key_event.rs::alt_text_gets_the_escape_prefix_only_without_a_kitty_flag` (flag 1: `a` →
  `CSI 97;3u`) and `a_ctrl_key_with_no_control_code_encodes_to_nothing`, renamed
  `a_ctrl_key_the_spec_table_does_not_list_is_sent_unchanged` (Ctrl+`;`: nothing → `;`). The GUI
  tests that change at the switch are listed in 137.17.

##### 137.15 — K7: alternate keys, associated text and pure text

- **Scope:** `key_event.rs` and the emulator tests.
- **What.**
  - **Flag 4** uses `TextKey`. The shifted key is present only when Shift is held and it
    differs from the key. The base layout is present only when it differs, with `::` when there
    is no shifted key (B5, Q8).
  - **Flag 16** text drops code points below U+0020 and in the C0 and C1 blocks. Multiple code
    points are colon-joined in a single event (N6).
  - **`KeyId::PureText`** follows P2-D5.
  - **Composed text** follows P2-D10. The GUI drops the composing modifiers, and the encoder
    needs nothing special.
- **Ratchet.** At encoder level: B5 ×5 and TEXT-MULTICHAR ×1. Resolve OPEN Q7 ×1.
- **Tests.** New `key_event.rs` tests pin the spec bytes for flag 4 (shifted, base layout,
  `::`), flag 16 (filtering, multi-code-point) and pure text. The four B5 pins on `to_payload`
  (`kkp_flag_4_uppercase_a`, `kkp_flags_8_4_16_uppercase_a_with_text`,
  `build_csi_u_reports_the_shifted_key_only_when_shift_is_held`,
  `alt_text_with_all_kitty_flags_reports_alternates_for_ascii_only`) go in 137.23.
  `us_qwerty_shifted` stays until then too (still used by `to_payload`).

**Done** (2026-12-06). `text.rs` carries the flag-4 alternate keys (kitty-family `CSI u` only;
the legacy fallback carries none) and the flags-8+16 associated text (filtered, colon-joined,
`;;` when it stands alone, omitted for a release and for a Ctrl, Alt, Super, Hyper or Meta
chord, the kitty tie-breaker that X08 already expected); pure text follows P2-D5; the adapter
is gone except for the VT52 path in 137.C10. Maintainer rulings confirmed at review: flag 4
alone sends no alternates (spec over kitty; `A28/f4` expects `CSI 97;6u`, recorded in
`KITTY_PROTOCOL_REFERENCE.md`'s keyboard differences); associated text is omitted for chords.

- Vectors corrected to the spec's "Key codes" rule (the base-layout key is present when it
  differs; the 137.1 rows had omitted it): `A57` (Ctrl+`+` on QWERTZ, at the US `]`
  position) expects `CSI 43::93;5u`; `U05` (Shift+É at the US `e` position) expects
  `CSI 233:201:101;2u`. Q7 resolved (`U13/f8` sends the raw text).
- Encoder level: 20 entries flipped (B5 ×5, TEXT-MULTICHAR, A28 ×2, B4 and others ×10, A57,
  U05). GUI level: `U13/f8` is `KNOWN_DEVIATIONS` (B4) with today's bytes; A57 and U05 keep
  their GUI entries (the GUI still sends the old bytes).
- Removed adapter-only tests (rewritten against the native encoder):
  `a_csi_u_that_would_carry_the_shifted_key_is_the_adapters`,
  `a_csi_u_that_would_carry_the_base_layout_key_is_the_adapters`,
  `a_csi_u_that_would_carry_associated_text_is_the_adapters`,
  `flags_four_and_sixteen_leave_forms_with_no_extra_field_native`.

##### 137.16 — K8: the GUI `KeyEvent` builder

- **Scope:** new `freminal/src/gui/terminal/key_event_builder.rs`, `terminal/mod.rs`, and
  `alt_text.rs` (its API, only if the builder needs the decision returned rather than
  `TerminalInput`).
- **What.** Two pure functions, with no egui context and no channel.
  - `build_key_event(record: &KeyRecord, sides: SideModifiers, platform: HostPlatform, option_policy: MacosOptionAsAlt) -> Option<KeyEvent>`:
    - **`key`.** `KeyId::Text` from `key_without_modifiers`, if it is a single character.
      `shifted` is the logical key's character when Shift is held and it differs.
      `base_layout` comes from the physical `KeyCode` through a literal PC-101 US table in the
      module, when it differs. Otherwise `KeyId::Functional` from the logical key, with the
      physical code and location for the keypad and for sides.
    - **`mods`.** From `sides`, with `Unknown` counting as held. That fixes B14 for modifier-key
      events and B4's Caps-Lock-as-Shift. Hyper, Meta and the lock bits stay false until
      137.19.
    - **`event`.** From `transition` and `repeat`.
    - **`text`.** The record's `text`.
    - **The `alt_text` decision.** When the modifiers composed the text (AltGr, or macOS Option
      not used as Alt), the composing modifiers are removed (P2-D10).
  - `build_key_event_from_egui(event: &egui::Event, sides: SideModifiers) -> Option<KeyEvent>`:
    the lossy fallback for record-less events. In production, only tests and fixtures produce
    them.
- **Tests.** Literal rows, synthetic `KeyRecord` to the expected `KeyEvent`, covering:
  - US, AZERTY and Cyrillic;
  - Shift, Caps Lock and AltGr on Windows (Ctrl+Alt aggregate);
  - macOS Option per policy;
  - the keypad with NumLock on and off;
  - F13, the modifier keys with stale egui modifiers (B14), and repeat versus release.
- **Prohibitions.** No consumer yet; `write_input_to_terminal` is unchanged.

**Done** (2026-12-06). `gui/terminal/key_event_builder.rs`: `build_key_event` and
`build_key_event_from_egui`, with a literal PC-101 US base-layout table and one function-key
table shared by the winit and egui paths; 52 row tests. `alt_text.rs`'s `TextModifier` and
`text_modifier` are `pub(super)` (unchanged behaviour). The module carries one temporary
`expect(dead_code)` with `TODO(137.17)`. Composition is recognised only when the record's text
is printable, so a real Ctrl+Alt chord (control text) and macOS Option+Arrow keep their
modifiers.

##### 137.17 — K9: the GUI sends `KeyEvent` (the switch)

- **Scope:**
  - `freminal/src/gui/terminal/input.rs`;
  - `key_identity.rs`;
  - `widget.rs` (the table's plumbing only);
  - `app_impl.rs` (`resolve_key_pass` and the table's lifetime only);
  - `alt_text.rs` (call-site changes only);
  - `key_vector_tests.rs`, and the existing GUI tests whose asserted bytes are named below.
- **What.**
  - **The keyboard arms** of `write_input_to_terminal` are replaced: `Event::Key`, `Event::Text`,
    `Event::Copy`, `Event::Cut` and the release path.
    - The binding check runs first, as today, and it also suppresses the record's other events,
      including its `Text` for any modifier, not only Alt.
    - Otherwise the event's record yields one `KeyEvent`, built at the record's first matched
      event. Its other matched events are consumed.
    - The event is encoded with `EncodeModes`. `InputModes` is renamed into the emulator's
      `EncodeModes` and gains `from_snapshot`.
    - A record-less event uses `build_key_event_from_egui`.
    - `control_key`, `egui_key_to_terminal_input` and the Enter, Backspace, Tab and Escape arms
      are deleted.
    - DECARM repeat suppression is kept: a repeat is dropped when DECARM is off.
    - Releases come from the release record. A release whose press was bound is not forwarded
      (B16).
  - **The keyboard arms are moved** into a new `freminal/src/gui/terminal/key_input.rs`, called
    from the loop, so that `write_input_to_terminal` shrinks instead of growing.
  - **137.C2.** `KeyIdentityTable` is cleared at the end of `show`'s input pass (`take()` into a
    local) so no later pass reads it. A test proves that a second `show` without
    `resolve_key_pass` sees an empty table.
  - **137.C3.** `key_identity` becomes `pub(crate)`. The table stores record indices, not cloned
    records (`Vec<KeyRecord>` owned once per pass, `identities: Vec<Option<usize>>`). Clippy must
    be clean.
- **Terminfo (moved here from 137.10 and 137.11).** `kf15`, `kf27`, `kf39`, `kf51` and `kf63`
  become `\E[13;2~`, `\E[13;5~`, `\E[13;6~`, `\E[13;3~` and `\E[13;4~`; `kcbt` moves from
  `DECLARED_NOT_SENT` to the checked set. The table-of-truth test checks the entry against
  `KeyEvent::encode` (scope adds `res/freminal.ti`, `res/terminfo/`, `res/terminfo.tar`,
  `terminal_handler/dcs/terminfo_truth_tests.rs` and any matching `lookup_termcap` arm in
  `terminal_handler/dcs.rs`). Run `cargo xtask terminfo` (`freminal-terminfo`).
- **Ratchet.** At GUI level: flip B2, B3, B4, B7, N5, B12, B16, and every entry whose encoder
  half was fixed in 137.10–137.15. Report the list.
- **GUI tests whose asserted bytes change at the switch (listed at 137.14 review; each is
  updated to the new rule in this subtask and named in its commit message, no silent
  re-baselining):**
  - `key_vector_tests.rs`: `ctrl_j_is_a_line_feed_under_every_flag` (flags 1 and 8 become
    `CSI 106;5u`), `super_does_not_suppress_text_on_the_host` (Super+a becomes `CSI 97;9u`),
    `alt_text_gets_the_escape_prefix_only_without_a_kitty_flag` (flag 1 becomes `CSI 97;3u`).
  - `input.rs` `alt_text_tests::kitty_flags_leave_alt_text_as_it_was` (Alt+b under flags 1,
    2, 8, 11 becomes `CSI 98;3u`).
  - `alt_text.rs::any_kitty_flag_leaves_alt_text_unchanged` (Alt+b under flags with 1, 2 or 8
    becomes `CSI 98;3u`; Alt+é becomes `CSI 233;3u`).
  - The `é` tests (`alt_text.rs::multi_byte_alt_text_gets_one_prefix`,
    `input.rs::multi_byte_alt_text_gets_a_single_prefix`): `ESC é` becomes `CSI 233;3u` when
    `é` has no ASCII base-layout key, or `ESC` + the base letter when it has one (the 137.14
    ruling).
  - Event-model dependent, checked in this subtask: the AltGr tests
    (`altgr_text_is_never_prefixed`, `altgr_as_ctrl_alt_is_never_prefixed`) and the macOS
    composed-text tests (`option_text_on_macos_is_plain_*`,
    `right_option_under_left_policy_sends_the_composed_text`,
    `left_option_under_right_policy_sends_the_composed_text`) keep their bytes because the
    builder drops the composing modifiers (P2-D10); if one does not, stop and report.
- **Benchmarks.** None are mandated (the 137.4 ruling). The encoder is unchanged by this
  subtask.
- **Stop:** if the builder's identity disagrees with a vector in a way the spec does not settle.

**Stage A done** (2026-12-06). `gui/terminal/key_input.rs` (`KeyInput`, `KeyOutcome`) handles
every keyboard event: one `KeyEvent` per record, read at the record's first matched event and
its other events consumed; the binding check runs first over all the record's events, and a
bound press is remembered (`InputCarryState::bound_keys`, cleared on focus loss) so its release
is not forwarded; a record with no protocol key but printable text is sent as pure text;
record-less events use the egui fallback. `EncodeModes::from_snapshot` replaces `InputModes`.
`control_key`, `egui_key_to_terminal_input`, `alt_text::text_inputs` and the carried-modifier
fields are deleted. DECARM reset now drops every repeat (DEC semantics), not only text; key
events are recorded to FREC as before, empty encodings included, releases excluded.

- 137.C2: only the active pane takes the key-identity table at the end of its input pass;
  inactive panes read an empty one (tested through `ShowHarness::show_frame_as`). 137.C3:
  `key_identity` is `pub(crate)` and the table stores record indices, not clones.
- GUI ratchet: 244 entries flipped (B1 12, B2 12, B3 52, B4 14, B5 5, B6 17, B7 63, B8 26, B9 6,
  B10 8, B12 8, B13 1, B16 5, N1 2, N5 9, LEGACY-CSI-U 1, MISSING-KEYS 1, MOK-ALT 1,
  TEXT-MULTICHAR 1). `A46`, `A47` and `A48` are re-pinned as `LOCK-STATE` (the Caps-as-Shift
  bug is fixed; the caps-lock bit is the documented deviation).
- Tests whose asserted bytes changed: `ctrl_j_is_a_line_feed_under_every_flag` (renamed
  `…_only_in_the_legacy_encoding`; flags 1 and 8 → `CSI 106;5u`),
  `super_does_not_suppress_text_on_the_host` (renamed
  `super_with_a_text_key_is_reported_as_a_modified_key`; → `CSI 97;9u`),
  `alt_text_gets_the_escape_prefix_only_without_a_kitty_flag` (flag 1 → `CSI 97;3u`),
  `kitty_flags_leave_alt_text_as_it_was` (renamed `kitty_flags_report_alt_text_as_a_modified_key`;
  → `CSI 98;3u`), `multi_byte_alt_text_gets_a_single_prefix` (replaced: `CSI 233;3u` with no
  ASCII base key, `ESC 2` with a Digit2 base), `macos_command_or_control_in_the_record_blocks_the_prefix`
  (renamed `…keeps_that_modifier_and_drops_the_option`; Command → `CSI 98;9u`, Control →
  `0x02`), and the macOS half of `altgr_text_is_never_prefixed` (now
  `macos_control_and_option_with_printable_text_is_the_control_encoding_of_the_key`, `0x11`).
  Unchanged: `altgr_as_ctrl_alt_is_never_prefixed` and the macOS composed-text tests. Deleted
  with the functions they tested: the `text_inputs` tests in `alt_text.rs`,
  `modifier_keys_as_keys_tests`, `key_encoding_characterisation_tests`, four
  `key_modifiers_tests` cases, and five carried-modifier tests.
- Recorded as cleanup entries: 137.C11 (bound keys per pane) and 137.C12 (unused helpers).

**Stage B done** (2026-12-06). `res/freminal.ti`: `kf15`, `kf27`, `kf39`, `kf51` and `kf63` are
`\E[13;2~`, `\E[13;5~`, `\E[13;6~`, `\E[13;3~` and `\E[13;4~`; `res/terminfo/` and
`res/terminfo.tar` regenerated with `cargo xtask terminfo` (a second run is a no-op). The table
of truth now encodes every key capability with `KeyEvent::encode`; `kcbt` (Shift+Tab, `CSI Z`)
and `kent` (keypad Enter under `smkx`, `SS3 M`) are checked there, so `DECLARED_NOT_SENT` holds
only `kmous` and `CHECKED_IN_GUI` is gone; `kxIN` / `kxOUT` (focus reports) still use
`to_payload`. `lookup_termcap` has no arm for these names, so it is unchanged. The GUI test
`keypad_enter_matches_terminfo_kent` stays (it covers the raw keypad path until 137.18); its
doc comment no longer names `CHECKED_IN_GUI`.

##### 137.18 — K10: raw-key identity for the Task 114 keys

- **Scope:** `freminal-windowing/src/event_loop.rs`, `freminal-windowing/src/key_record.rs`,
  `freminal-windowing/src/lib.rs`, and the raw-key functions in `freminal/src/gui/app_impl.rs`
  and `input.rs`.
- **What.**
  - The blocked-key intercept builds a `KeyRecord` for the event with the same recorder, with
    `emitted` empty, and the tracker is applied. It is delivered as
    `RawKeyEvent { record: KeyRecord }`, which replaces `key_code`, `pressed`, `repeat` and
    `RawKeyMods`.
  - `drain_pending_raw_keys` builds a `KeyEvent` with `build_key_event` and encodes it with
    `EncodeModes`.
  - `kitty_keycode_to_codepoint`, `legacy_keypad_byte(s)` and `raw_mods_to_key_modifiers` are
    deleted.
  - Ordering stays as today (drained after the pane's other input), and the done note records
    it.
- **P2-D4 goes live here.** The GUI infers NumLock per keypad key from the record's logical key.
  DECRQM `?1035` answers 3 (permanently set): scope adds the `?1035` arm in
  `freminal-terminal-emulator/src/terminal_handler/mod.rs` and its DECRQM test. The 147.5 GUI
  tests that pinned SS3 for a NumLock-on keypad digit in DECKPAM change to the digit; NumLock-off
  keys keep SS3. Add the release-notes line above.
- **Ratchet.** At GUI level: B11 ×13 and P03.
- Includes 137.C11 (window-level bound-key list).
- **Verification** includes `cargo xtask check-windows`.

**Done** (2026-12-06). The blocked-key intercept delivers `RawKeyEvent { record }` built by the
window's own recorder (`EguiState::record_intercepted_key`, emitted empty); `RawKeyMods` and
the `mods` argument of `App::on_raw_key_event` are gone. `drain_pending_raw_keys` builds a
`KeyEvent` and sends it through `KeySender`, shared with the egui path (encoding, DECARM,
broadcast); raw keys are still not recorded to FREC, still skip the binding map, and are still
drained after the active pane's other input. A press synthesized at focus-in is skipped (as
egui-winit does); a synthetic release is forwarded. `kitty_keycode_to_codepoint`,
`legacy_keypad_byte(s)`, `application_keypad_final` and `raw_mods_to_key_modifiers` are
deleted. P2-D4 is live: DECRQM `?1035` answers `CSI ? 1035 ; 3 $ y` (7- and 8-bit tested;
`freminal-terminal-emulator/tests/decrpm_integration.rs`), DECSET/DECRST `?1035` change nothing.
137.C11: the bound-key list is a window-level field on `FreminalTerminalWidget`, tested with a
pane-switching binding. Out-of-scope edits accepted: `egui_integration.rs` (the accessor) and
`decrpm_integration.rs`.

- GUI ratchet: 35 entries flipped (B11 ×29, KEYPAD-MODIFIER ×3, LEGACY-CSI-U ×7, N4 ×2).
- Tests whose asserted bytes changed (`gui/terminal/input.rs`):
  `application_mode_sends_ss3_for_every_keypad_key` (split into
  `numlock_on_keys_send_their_character_in_application_mode` and
  `operators_and_enter_send_ss3_in_application_mode`; digits and Decimal → their character),
  `application_mode_uses_the_eight_bit_ss3_after_s8c1t` (digits and Decimal → their character),
  `deckpam_then_deckpnm_switches_the_encoding` (renamed `…_of_the_operators`, uses `+`),
  `kitty_mode_is_unchanged_in_application_mode` (now flag 8; flag 1 KP1 is `1`),
  `unmapped_key_sends_nothing_in_application_mode` (replaced: Menu is `CSI 29~`),
  `drain_produces_no_bytes_when_kkp_is_off` (replaced: a media key at flag 0 is `CSI 57430u`),
  `drain_reports_a_distinguishable_release_when_event_types_are_on` (flags 3 → 10),
  `drain_ignores_unmapped_key` (replaced by `a_keypad_key_with_no_identity_is_skipped`),
  `kitty_csi_u_follows_s8c1t_through_the_raw_key_path` (flag 1 → 8). Deleted with the removed
  helpers: the four `kitty_keycode_to_codepoint` table tests and
  `legacy_keypad_byte_maps_operators_and_enter`.
- Behaviour change: raw-key repeats are dropped while DECARM is reset, as every other key's.

##### 137.19 — K11: missing keys and lock-key events

- **Scope:** `freminal-windowing/src/modifier_tracker.rs` (Hyper and Meta),
  `key_event_builder.rs`, `key_input.rs`, and their tests.
- **What.**
  - **`SideModifiers` gains `hyper` and `meta`.** They are tracked from `Named::Hyper` and
    `Named::Meta` key events only, because the aggregate never reports them. They clear on
    release and on focus loss; `ModifiersChanged` never clears them. The builder sets the hyper
    and meta bits from them.
  - **Records with no emission are encoded from the record:**
    - Hyper and Meta keys;
    - AltGraph as `IsoLevel3Shift`;
    - Play, Pause, Record, FastForward and Rewind;
    - CapsLock, NumLock and ScrollLock (P2-D6).
  - **Remaining gaps,** each moving from `UNREPRESENTABLE` to an `ACCEPTED_DIVERGENCES` entry
    with its reason: `IsoLevel5Shift` (no winit key) and `MediaReverse` (no winit key).
- **Ratchet.** At GUI level: the 17 `MISSING-KEYS` entries moved from `UNREPRESENTABLE` to
  `KNOWN_DEVIATIONS` by 137.8 (A42/H, A42/M, M09 ×4, M10.Level3, Y03 Play, Pause, FastForward,
  Rewind and Record ×2), and the event half of K14. Closes 137.C6.
- **Verification** includes `cargo xtask check-windows`.

**Done** (2026-12-06). `SideModifiers` gains `hyper` and `meta`, tracked from their key events
only (`ModifiersChanged` never touches them; focus loss clears them); the builder sets the two
bits. `KeyIdentityTable` keeps the records that produced no egui event at their position, and
`write_input_to_terminal` hands them to `KeyInput::handle_unemitted` before the event at that
position (or after the last event): builder, DECARM, recording, send, broadcast, no binding
lookup; a press synthesized at focus-in is skipped. Correction applied: `M10.Level5` and
`Y03.Reverse` stay `UNREPRESENTABLE` (`MISSING-KEYS`, winit 0.30 names neither key), because
`ACCEPTED_DIVERGENCES` holds only vectors with no expected bytes.

- GUI ratchet: 16 `MISSING-KEYS` entries flipped (A42/H, A42/M, M09 ×4, Y03 Play, Pause,
  FastForward, Rewind, Record ×2); `M10.Level3` already matched (AltGraph sits on physical
  AltRight, so egui emits a key event). Closes 137.C6.
- L01 (CapsLock press, flag 8) expects the spec bytes `CSI 57358;65u` (Q12 answered by the
  spec's "Modifiers" section); GUI level pins it as `LOCK-STATE` (`CSI 57358u`, no lock state
  from winit, P2-D6). `OPEN_QUESTIONS` now holds only Q15. The lock keys always had an egui
  event (egui names them), so their behaviour is unchanged.
- Behaviour change noted for 137.20/137.21: a Ctrl+V with an empty clipboard falls through the
  windowing paste intercept and egui-winit emits nothing, so its record now reaches the
  application as Ctrl+V; before, it was dropped.
- No existing test's asserted bytes changed; two ratchet self-tests swapped the label `Q12`
  for `Q15` (accepted out-of-scope edits, with the `encoder.rs` L01 entry removal).

##### 137.20 — Q15 audit: the paste shortcut path (READ-ONLY)

- **Scope:** read-only.
  - `freminal-windowing/src/event_loop.rs` (the paste intercept);
  - egui-winit 0.37 `clipboard_shortcuts`;
  - `KeyAction::Paste` dispatch (`dispatch_deferred_action`) and its clipboard read on Wayland
    child windows.
- **Deliverable.** The exact change that makes P2-D8 (b) work without regressing the Wayland
  child-window paste fix, as a file list and a step list for 137.21.

**Done** (2026-12-06; READ-ONLY, findings below; decisions P2-D13 to P2-D18 ruled 2026-12-07,
see "Maintainer rulings at 137.20").

- **egui-winit's own paste shortcut is narrow.** `is_paste_command` matches only a lone
  `command` + V (no Shift, no Alt) or the Paste key (and Shift+Insert on Windows), and swallows
  the key. Ctrl+Shift+V already arrives as `Event::Key`.
- **freminal's windowing intercept is wider.** It matches `command` + V with any extra
  modifiers, so today it also takes Ctrl+Shift+V and Ctrl+Shift+Alt+V before the binding map,
  and the GUI guesses `PasteUnsafe` from Alt.
- **The bound Paste action does not read the clipboard reliably.** `guarded_paste` and
  `unguarded_paste` (`gui/actions.rs`) use `arboard`, which the code itself calls unreliable on
  Wayland; only the intercept's cross-window read protects Wayland child windows today. Narrowing
  the intercept without replacing that read would regress Ctrl+Shift+V there (and the Edit-menu
  Paste already has the weakness).
- **`set_clipboard_shortcuts(false)`** exists in egui-winit 0.37 but is global: it also removes
  Ctrl+C/X/V from egui text fields (settings, rename, save-layout, search).
- **Copy and Cut need no change**; macOS Cmd+V cannot be a binding (`BindingModifiers` has no
  Command), so it must stay an intercept; a record can already claim both a `Key` and a `Paste`
  event.

Recommended mechanism (for 137.21): keep clipboard shortcuts on; for a lone Ctrl+V off macOS,
forward the event to egui-winit with the shortcuts off for that one call (it emits
`Event::Key` and a record), then append `Event::Paste` read through the cross-window clipboard,
claimed by the same record. The terminal treats a `Paste` whose record also has a key as a
by-product and sends Ctrl+V; text fields still paste. The Paste key and macOS Cmd+V stay
record-less `Event::Paste`. The bound `Paste` / `PasteUnsafe` actions request the paste from the
windowing layer (`WindowHandle::request_paste`, the same cross-window read) with a typed
`PasteGuardMode { Enforced, Bypassed }` intent; `arboard` paste helpers are deleted. Q15 is
then resolved (`C01.v` expects `0x16` / `CSI 118;5u`).

##### 137.21 — Q15: a lone Ctrl+V reaches the application

- **Scope:** fixed by 137.20, plus `config_example.toml` (the `[keybindings]` paste comment
  states that Ctrl+V is sent to the application) and this plan's release-notes material.
- **What:** per 137.20. The windowing `command` + `v` intercept is removed; paste stays on the
  `BindingMap`.
- **Ratchet:** resolve OPEN Q15 ×3.
- **Tests.**
  - Ctrl+Shift+V pastes through `BindingMap`.
  - Ctrl+V sends `0x16` (legacy) and `CSI 118;5u` (flag 1).
  - macOS Cmd+V still pastes.

**Done** (2026-12-07). Windowing (mechanism only): `paste_shortcut` classifies a press as
`PasteOnly` (the Paste key, macOS Cmd+V chords), `CtrlV` (a lone Ctrl+V; physical V when the
logical key is not ASCII) or `None`; one shared cross-window clipboard read
(`read_shared_clipboard`, `\r\n` normalised); `EguiState::forward_paste_shortcut` forwards the
Ctrl+V with egui-winit's clipboard shortcuts off for that event only and appends the
`Event::Paste` the same record claims (the clipboard is read on the first press only);
`WindowOp::RequestPaste` / `WindowHandle::request_paste` always inject one paste. GUI: a paste
whose record has a key is part of the keystroke, so the terminal sends Ctrl+V; bound
`Paste` / `PasteUnsafe` request the paste with `PerWindowState::paste_request:
Option<PasteGuardMode>`; `PendingPaste.bypass_guard` became `origin_guard_mode`
(`PasteGuardMode::for_unrecorded_paste`: only macOS Cmd+Alt+V bypasses); `guarded_paste` /
`unguarded_paste` (`arboard`) are deleted. Q15 resolved (`C01.v` expects `0x16` /
`CSI 118;5u`); `OPEN_QUESTIONS` is empty and the ratchet's `Lists` names its question table.
`config_example.toml` documents the change.

- Accepted deviations: `layout_ops.rs` gained the `paste_request: None` initialiser;
  `PasteGuardMode` lives in `view_state.rs`; a focus-synthesized Ctrl+V press is not treated as
  the shortcut; Alt with the Paste key off macOS is now guarded (the old Alt heuristic is gone).
- Untested by unit test (need a live event loop or window): `WindowHandle::request_paste`'s
  window id and `forward_paste_shortcut`; both are exercised by the model and vector tests.
- Changed tests: `a_lone_ctrl_v_is_consumed_as_paste` → `a_lone_ctrl_v_reaches_the_application_as_ctrl_v`
  (`Dropped` → `0x16` / `CSI 118;5u`);
  `ctrl_v_is_a_paste_the_windowing_layer_injects_with_no_record` →
  `a_lone_ctrl_v_is_a_key_with_the_clipboard_text_appended_and_one_record`.

##### 137.22 — R33: broadcast encodes per destination

- **Scope:** `freminal/src/gui/app_impl.rs` (the broadcast target list), `input.rs` and
  `key_input.rs` (`broadcast_key_bytes`), and `widget.rs` (the target list's type only).
- **What.**
  - Broadcast targets become `BroadcastTarget { input_tx, snapshot: Arc<ArcSwap<TerminalSnapshot>> }`.
    `show`'s parameter type changes and its count does not.
  - Each key is encoded once per target, with that target's `EncodeModes::from_snapshot`. This
    covers the main path, the release path and the raw-key drain.
  - The wrong doc comments at `:1245` and `:2926` are corrected.
- **Tests.**
  - Two panes, one with DECCKM set and one in kitty flags 1. Up sends `\eOA` to one and `\e[A`
    to the other.
  - S8C1T on one target.

**Done** (2026-12-07). `BroadcastTarget { input_tx, snapshot }` (`key_input.rs`, re-exported
from `input.rs`); `KeySender` encodes each key once per target with
`EncodeModes::from_snapshot` of that target's snapshot (loaded once per key) and the target's
own DECARM, on the main path, releases and the raw-key drain; only non-empty payloads are sent.
`broadcast_key_bytes` is gone; mouse reports use `broadcast_mouse_report` (unchanged
behaviour, see 137.C15). Tests: DECCKM vs flag-1 targets, the active pane's modes not deciding,
S8C1T targets, releases only to flag-2 targets, per-target DECARM, snapshot re-read per key, a
closed target, and the raw drain.

##### 137.23 — Delete the old key encoding

- **Scope:**
  - `freminal-terminal-emulator/src/input.rs`;
  - `freminal-terminal-emulator/src/state/internal.rs`;
  - `terminfo_truth_tests.rs`;
  - `buffer_benches.rs`;
  - the emulator tests and their encoder-direct vectors;
  - `freminal/src/gui/terminal/alt_text.rs`, which loses its `TerminalInput` output.
- **What.**
  - Remove the `TerminalInput` key variants and their `to_payload` arms once no production
    caller remains. Focus reporting keeps its variants, or moves to a `FocusReport` input, and
    the done note records which.
  - The terminfo table of truth encodes through `KeyEvent`.
  - The encoder-direct vectors (N2, N3) become `KeyEvent` vectors.
  - The `bench_to_payload` IDs that measured removed variants are retired, and the
    `bench_encode_key` IDs stay. The benchmark record notes the retirement.
  - The `too_many_arguments` allow on `to_payload` goes.
  - The 137.1 pin tests on `to_payload` key arms (B5, B8, B13, Q1) go with those arms; their
    spec-correct replacements already exist in `key_event.rs`.
- **Stop:** if a production caller of a removed variant remains outside scope.
- Includes 137.C10 (native VT52 rule for `CSI`-only text-key rows) before the deletion, and
  137.C12.

**Done** (2026-12-07). `TerminalInput`, `to_payload`, `KeyEventMeta`, `collect_text`,
`collect_alt_text` and `us_qwerty_shifted` are deleted; focus reports use
`FocusReport { Gained, Lost }::encode` (`CSI I` / `CSI O`, S8C1T-aware), sent by a private
`TerminalState::write_focus_report`; the generic `write` and `TerminalEmulator::write` are gone.
The GUI's alternate-screen wheel arrows are `KeyEvent`s. 137.C10: in VT52 mode text keys drop the
modifiers only a `CSI` form can carry (Super, Hyper, Meta; Shift under Ctrl; Ctrl on a key with no
listed base-layout key) and ignore `modifyOtherKeys`, so no path to the old encoder remains.
137.C12: the helpers are deleted, `alt_text::text_modifier` holds only the macOS rule, and a
record-less Copy/Cut is pinned to send nothing. The harness `Vector` holds its `KeyEvent`
directly (the encoder-direct vectors were each covered by a key-event vector of the same event,
except `L02/LeftShift/f1`, added). `bench_to_payload` is retired (see the benchmark record);
`bench_encode_key` is unchanged. `tests/terminal_input_payload.rs` and the other `to_payload`
pin tests are deleted; each category maps to a `KeyEvent`-level test (functional, control and
text suites), and the tests with no equivalent were ported (focus reports, the S8C1T and
Alt-bracket key tests, DECCKM and LNM through the stream, the vttest LNM test). The suite goes
from 11,976 to 11,620 tests.

##### 137.24 — After-capture and gate

- **Scope:** no code.
- **What.** On a quiet machine, re-run the `before_137_phase2` groups. `bench_encode_key`'s three
  IDs are gated at 5% (hot path, maintainer correction 2026-12-06), confirmed on a re-run. Any ID
  past the gate is a stop: profile, and record a cleanup entry or
  a fix subtask.

**Done** (2026-12-07). Gate passed; see "137 benchmark record".

##### 137.25 — K12: documentation

- **Scope:**
  - `Documents/KITTY_PROTOCOL_REFERENCE.md`, the keyboard section and its differences: P2-D1,
    P2-D5, Q3 if it differs, `LOCK-STATE`, `IsoLevel5Shift`, `MediaReverse`, and K13 deferred;
  - `Documents/ESCAPE_SEQUENCE_COVERAGE.md` and `ESCAPE_SEQUENCE_GAPS.md`: `?1035` per P2-D4, the
    keypad and VT52 keypad rows, and the `modifyOtherKeys` rows;
  - `config_example.toml`, only if P2-D8 changes the documented paste behaviour.
- **What.** Each document matches the shipped behaviour (`freminal-escape-sequence-docs`,
  `freminal-kitty-protocol-work`), with "Last updated" set.
- **Manual checklist for the maintainer.** `kitten show-key -m kitty` inside freminal, compared
  with kitty, on X11, Wayland, macOS and Windows. Cover:
  - text keys with Shift, Alt, Ctrl and Super;
  - Shift+Tab and Ctrl+Enter;
  - the keypad with NumLock on and off;
  - modifier-key press and release;
  - AltGr.

  The results are recorded here when they are run.

  Status: not yet run (maintainer).

**Done** (2026-12-07; written by the task lead after the documentation implementer was blocked
twice by a provider filter). `KITTY_PROTOCOL_REFERENCE.md`: the keyboard section's opening,
the modifier and functional-key notes, the Ctrl table (`ctrl+9` is 57), a "Where the spec is
silent and freminal follows kitty" list, and a current-state subsection replacing the 101.1
audit deltas; the differences list (137.15) stands. `ESCAPE_SEQUENCE_COVERAGE.md`: header,
DECPAM, `?1035` (done, permanently set), XTMODKEYS, the four kitty keyboard rows (done),
DECANM's VT52 key table, the remaining-gaps list. `ESCAPE_SEQUENCE_GAPS.md`: header, summary,
"Keyboard Gaps" (closed rows removed; ISO_Level5, MEDIA_REVERSE and IME rows), `?1035` removed
from the DEC private mode gaps and the not-planned lists. `DESIGN_DECISIONS.md`: the Broadcast
paragraph (keys per destination, pastes to every target, guard once, mouse pane-local).

##### 137.26 — Direct tests for the windowing paste paths (137.C14)

- **Scope:** `freminal-windowing/src/event_loop.rs`, `freminal-windowing/src/egui_integration.rs`,
  `freminal-windowing/src/lib.rs` (extraction and tests only; no behaviour change), and the
  `gl-pixel` harness files if the offscreen route is taken.
- **What:** per 137.C14.
- **Verification:** `cargo xtask test`, clippy, `cargo xtask check-windows`; each new test shown to
  fail when its path is broken.

**Done** (2026-12-07). `event_loop.rs`: `trait PasteWindow` and `serve_paste_request` (the
`WindowOp::RequestPaste` arm calls it; `read_shared_clipboard` is generic over it), six tests.
`egui_integration.rs`: `trait ClipboardShortcutSwitch` with `with_clipboard_shortcuts_off`, and
`append_paste_and_record_key` (both called by the forward), six tests. Each test was shown to
fail when its path was broken (wrong window, no repaint, empty text skipped, setting not
restored, paste inserted instead of appended, paste outside the claimed tail). Untested, as
documented at the call sites: `egui_winit::State::on_window_event`, the `EventLoopProxy`
wake-up, and the `egui_winit::State` impl of the switch (building one needs a display handle).
Closes 137.C14.

**Estimated size.** The work is XL: 21 implementation subtasks, a READ-ONLY audit and two
captures.

- Six of the subtasks are large: 137.5, 137.8, 137.14, 137.16, 137.17 and 137.18.
- The work is about the size of Task 134's main line.
- It is strictly sequential on one branch, because nearly every subtask touches `key_event.rs`
  or the GUI key path.

### 137 final review (2026-12-07)

An adversarial reviewer read the whole branch diff (`2eb2e1da..0a75fe85`) against this section.
Every finding and its disposition:

| #   | Severity | Finding                                                                     | Disposition                                                                                                |
| --- | -------- | --------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| R1  | blocking | Linux Ctrl+Alt+key dropped both modifiers (winit's Linux text is Ctrl-free) | Fixed: Ctrl+Alt is the AltGr aggregate only on Windows, and only when the text is not the key; model fixed |
| R2  | should   | Modified Enter/Tab/Backspace reported a release under flag 2 without 8      | Fixed per the spec's "Report event types" note; one test flipped (below)                                   |
| R3  | should   | A stale bypass paste request could apply to a later paste                   | Fixed: `PasteRequest` lives for the one frame that carries the injected paste                              |
| R4  | should   | Kitty flags left over from ANSI mode changed functional keys in VT52 mode   | Fixed: VT52 encodes every key in the legacy family, 7-bit, ignoring flags, `modifyOtherKeys` and `?7727`   |
| R5  | should   | Two stale `ESCAPE_SEQUENCE_COVERAGE.md` rows (kitty summary, `?1036`)       | Fixed                                                                                                      |
| R6  | should   | Docs and skills still named the deleted encoder (B.16, three skills)        | Fixed: B.16 removed as resolved; terminfo, bench-table, architecture skills and DESIGN_DECISIONS updated   |
| R7  | should   | `write_input_to_terminal` doc said pastes are not mirrored                  | Fixed                                                                                                      |
| R8  | should   | No test that `modifyOtherKeys` leaves cursor and function keys alone        | Fixed: test at levels 1 and 2                                                                              |
| R9  | nit      | Plan question numbers in a ratchet assertion string                         | Fixed                                                                                                      |
| R10 | nit      | Duplicate private `nothing()` in `control.rs`                               | Fixed                                                                                                      |
| R11 | nit      | Misleading "unreachable" comment on the functional fallback                 | Fixed                                                                                                      |
| R12 | nit      | Copy/Cut recorded to FREC as Ctrl regardless of held modifiers              | Fixed: the recorded bits come from the built key event                                                     |
| R13 | nit      | `vt52.rs` "S8C1T does not apply" was true only for its own table            | Fixed with R4: true for every key                                                                          |
| R14 | nit      | The VT52 summary row did not mention the key table                          | Fixed                                                                                                      |

Found while fixing: the Windows Ctrl+Alt+Shift+symbol case (137.C16, scheduled to Task 88).

A second pass by the same reviewer over the fix commit (`58fd1887`) found nothing blocking, and
confirmed that a lost paste request fails safe (it resolves to the paste's own origin). Its
findings:

| #   | Severity | Finding                                                                       | Disposition                                                                                          |
| --- | -------- | ----------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| F1  | should   | VT52 still sent modifier parameters and `CSI u` for keys with no VT52 entry   | Fixed: such keys are encoded unmodified; `CSI u`-only keys send nothing; control keys keep the table |
| N1  | nit      | macOS Ctrl/Cmd+Option drops Alt under the kitty flags too                     | Documented as a difference; 137.C17, decided with the 152.C2 macOS run (accepted by the maintainer)  |
| N2  | nit      | Builder doc implied control-character text comes from real input              | Fixed: described as a defensive guard                                                                |
| N3  | nit      | The test model's Ctrl transform was narrower than xkbcommon's                 | Fixed: the full transform, with a test                                                               |
| N4  | nit      | A Ctrl+Shift+C copy was recorded to FREC as "Ctrl+C"                          | Fixed: the name comes from the held modifiers                                                        |
| N5  | nit      | The coverage header did not list the rewritten `?1036` row                    | Fixed                                                                                                |

Changed asserted bytes (F1, VT52 mode only): F13 `CSI 57376u` → nothing; Shift+Home `CSI 1;2H`
→ `CSI H` (`ESC O H` under application cursor keys); Ctrl+Delete `CSI 3;5~` → `CSI 3~`; Shift+F5
`CSI 15;2~` → `CSI 15~`; Shift+Menu `CSI 29;2~` → `CSI 29~`. ANSI mode is unchanged.

Changed asserted bytes (R2, `flag_two_without_flag_eight_reports_a_modified_repeat_but_no_release`,
formerly `flag_two_reports_the_event_of_a_modified_enter_tab_backspace`): at flags 2 and 1|2,
Shift+Enter release `CSI 13;2:3u` → nothing, Alt+Backspace release `CSI 127;3:3u` → nothing. R4:
the VT52 control-key test now expects flags-0 bytes under any flags and level, and the VT52
modifier-key test expects nothing (was `CSI 57441;2u` under flag 8).

### 137 benchmark record

Filled by 137.9 and 137.24.

**137.9 baseline `before_137_phase2`** (2026-12-06, at `f6ac8199`, quiet slot granted by the
orchestrator: Tasks 136 and 155 idle). Prebuilt `bench` binary
(`cargo bench -p freminal-terminal-emulator --bench buffer_benches`, criterion's 10-sample
config). Before each group: `uptime` load 2.0 and falling (1-minute), CPU PSI `some avg10=0.00`,
`vmstat` 94–96% idle; heavy unrelated disk writes (about 0.7 GB/s `bo`) throughout, no CPU
contention. A confirmation run against the baseline straight after stayed within ±3% on every
ID.

| Group              | ID             | Baseline (mean) | Confirmation run |
| ------------------ | -------------- | --------------- | ---------------- |
| `bench_encode_key` | `legacy_mix`   | 228.68 ns       | +2.6%            |
| `bench_encode_key` | `kkp_mix`      | 276.75 ns       | +2.3%            |
| `bench_encode_key` | `kkp_full_mix` | 1.2411 µs       | −1.8%            |
| `bench_to_payload` | `legacy_mix`   | 121.07 ns       | −1.2%            |
| `bench_to_payload` | `kkp_mix`      | 173.89 ns       | −0.2% (n.s.)     |

`bench_to_payload` was retired at 137.23 with `TerminalInput::to_payload`; its baseline above
stays as a record only. `bench_encode_key` measures the 137.7 adapter (lowering to `TerminalInput` plus `to_payload`,
with the event text cloned into the meta), so its `legacy_mix` and `kkp_mix` sit above
`bench_to_payload`'s over the same keys. 137.24 gates `bench_encode_key` at 5%.

**Gate procedure (maintainer correction, 2026-12-06).** The hot-path gate is **5%, confirmed on
a re-run**, not the 15% default: it applies to `bench_build_snapshot` (137.13) and
`bench_encode_key` (137.24). An ID passes when it is within 5% on two clean runs. For the
10-sample `dirty` IDs, whose confidence intervals are about ±15% wide, one pair does not
decide: take two interleaved clean pairs (base binary, after binary, base, after). A `dirty` ID
over 5% in both pairs is reported to the orchestrator with its intervals, not called either
way.

**137.13 baseline `before_137_13`** (2026-12-06, the prebuilt `fd237d8c` bench binary, saved
before any 137.13 edit; quiet slot granted by the orchestrator with Task 136 paused). A first
run began under residual load (1-minute load 16.6, CPU PSI `avg60` 6.85) and was discarded;
the recorded run started at load 4.5 and falling, PSI `avg10` 0.00, `vmstat` 96% idle. Its
means agree with the discarded run within ±3% on every ID except the 10-sample `dirty`
variants, whose own confidence intervals are about ±15% wide.

| ID                                                      | Baseline (mean) |
| ------------------------------------------------------- | --------------- |
| `build_snapshot_80x24_dirty`                            | 22.630 µs       |
| `build_snapshot_80x24_clean`                            | 127.77 ns       |
| `build_snapshot_80x24_partial_dirty`                    | 20.410 µs       |
| `build_snapshot_80x24_dirty_cjk`                        | 24.100 µs       |
| `build_snapshot_80x24_dirty_combining`                  | 20.818 µs       |
| `build_snapshot_80x24_dirty_emoji_zwj_flags`            | 20.451 µs       |
| `build_snapshot_80x24_dirty_mixed`                      | 29.089 µs       |
| `snapshot_10k_scrollback_dirty`                         | 3.2996 ms       |
| `snapshot_10k_scrollback_clean`                         | 127.77 ns       |
| `bench_build_snapshot_command_blocks/clean/0`           | 130.21 ns       |
| `bench_build_snapshot_command_blocks/text_change/0`     | 650.29 ns       |
| `bench_build_snapshot_command_blocks/clean/500`         | 174.49 ns       |
| `bench_build_snapshot_command_blocks/text_change/500`   | 2.3526 µs       |
| `bench_build_snapshot_command_blocks/clean/10000`       | 800.31 ns       |
| `bench_build_snapshot_command_blocks/text_change/10000` | 3.0439 µs       |

**137.13 gate run** (2026-12-06, quiet slot granted by the orchestrator: Task 136 paused, Task
154 writing contracts only). Two interleaved pairs from the worktree root: base binary
`fd237d8c` saved `gate13_1`, after binary `98684fbc` compared against it, then the same with
`gate13_2`. Before each run: 1-minute load 8.5 → 4.9 → 7.0 and falling from earlier work,
CPU PSI `some avg10` 0.00–0.29, `vmstat` 95–96% idle (heavy unrelated disk writes as before).
Change of the after binary against the base, criterion's interval `[low mean high]`:

| ID                                 | Pair 1                        | Pair 2                         |
| ---------------------------------- | ----------------------------- | ------------------------------ |
| `80x24_dirty`                      | [−13.3% −4.7% +3.2%] n.s.     | [−11.9% −4.0% +3.6%] n.s.      |
| `80x24_clean`                      | [+0.2% +0.8% +1.3%]           | [+0.6% +0.8% +1.0%]            |
| `80x24_partial_dirty`              | [−9.5% +5.2% +21.9%] n.s.     | [−12.2% +2.2% +19.9%] n.s.     |
| `80x24_dirty_cjk`                  | [−15.7% −1.2% +17.0%] n.s.    | [−16.7% −1.8% +15.9%] n.s.     |
| `80x24_dirty_combining`            | [−8.8% +7.7% +29.4%] n.s.     | [−23.9% −6.3% +10.0%] n.s.     |
| `80x24_dirty_emoji_zwj_flags`      | [−12.3% +4.6% +24.1%] n.s.    | [−14.3% +2.5% +23.0%] n.s.     |
| `80x24_dirty_mixed`                | [−11.6% +3.3% +20.3%] n.s.    | [−9.2% +3.5% +17.9%] n.s.      |
| `snapshot_10k_scrollback_dirty`    | **[+7.5% +10.1% +13.5%]**     | **[+3.9% +8.0% +12.0%]**       |
| `snapshot_10k_scrollback_clean`    | [−0.2% +0.2% +0.6%] n.s.      | [−1.2% −0.8% −0.4%]            |
| `command_blocks/clean/0`           | [−3.1% −2.8% −2.5%]           | [−0.7% −0.2% +0.2%] n.s.       |
| `command_blocks/text_change/0`     | **[+14.8% +15.1% +15.4%]**    | **[+14.0% +14.3% +14.5%]**     |
| `command_blocks/clean/500`         | [−4.3% −3.7% −3.0%]           | [−0.9% −0.1% +0.8%] n.s.       |
| `command_blocks/text_change/500`   | **[+4.9% +5.6% +6.2%]**       | **[+6.4% +8.2% +11.2%]**       |
| `command_blocks/clean/10000`       | [−1.4% −0.9% −0.2%]           | [+1.3% +1.7% +2.2%]            |
| `command_blocks/text_change/10000` | [+1.1% +2.3% +3.2%]           | [+4.4% +4.9% +5.2%]            |

**Result: the 5% gate fails.** Three IDs are over 5% in both pairs with tight intervals:
`command_blocks/text_change/0` (+15.1%, +14.3%; 650 → 750 ns), `snapshot_10k_scrollback_dirty`
(+10.1%, +8.0%) and `command_blocks/text_change/500` (+5.6%, +8.2%). No 10-sample `dirty`
80x24 ID is over 5% in both pairs. Stopped and reported to the orchestrator; 137.14 has not
started. The cause is not yet profiled: the only snapshot change is one `Copy` field read
through a `const fn` accessor in `collect_mode_fields`, so struct layout or code placement is
the first suspect.

**137.13 gate re-run after 137.C9** (2026-12-06, quiet slot granted: Tasks 136 and 154 paused).
Two interleaved pairs, base binary `fd237d8c` (`regate13_1`, `regate13_2`) against `417ebd95`.
Before each run: 1-minute load 13.2 → 8.2 → 5.6 → 5.6, falling; CPU PSI `some avg10`
0.04–0.63; `vmstat` 94–96% idle, except one sample of 79% idle (18% user) at the start of
pair 2's base run, so pair 2's base may be slowed and its "after" deltas biased faster.

| ID                                 | Pair 1                      | Pair 2                       |
| ---------------------------------- | --------------------------- | ---------------------------- |
| `80x24_dirty`                      | [−5.9% +2.3% +12.3%] n.s.   | [−13.1% −3.5% +6.4%] n.s.    |
| `80x24_clean`                      | [−2.2% −1.5% −0.7%]         | [−0.5% +0.3% +0.9%] n.s.     |
| `80x24_partial_dirty`              | [−16.0% −1.5% +16.0%] n.s.  | [−9.3% +5.3% +22.5%] n.s.    |
| `80x24_dirty_cjk`                  | [−16.1% −0.9% +18.7%] n.s.  | [−7.3% +8.4% +26.7%] n.s.    |
| `80x24_dirty_combining`            | [−14.2% +6.7% +31.3%] n.s.  | [−3.8% +16.5% +41.0%] n.s.   |
| `80x24_dirty_emoji_zwj_flags`      | [−19.0% −2.7% +15.7%] n.s.  | [−4.5% +13.3% +35.6%] n.s.   |
| `80x24_dirty_mixed`                | [−15.2% −3.0% +11.8%] n.s.  | [−21.2% −8.3% +5.7%] n.s.    |
| `snapshot_10k_scrollback_dirty`    | [−0.4% +0.8% +2.1%] n.s.    | [−27.7% −17.1% −6.0%]        |
| `snapshot_10k_scrollback_clean`    | [−0.1% +0.4% +0.8%] n.s.    | [−3.6% −2.9% −2.3%]          |
| `command_blocks/clean/0`           | [−1.5% −1.1% −0.8%]         | [−0.6% −0.3% −0.0%] n.s.     |
| `command_blocks/text_change/0`     | [−5.0% −4.6% −4.1%]         | [−2.9% −2.2% −1.5%]          |
| `command_blocks/clean/500`         | [−7.9% −7.5% −7.1%]         | [−3.4% −2.8% −2.1%]          |
| `command_blocks/text_change/500`   | [−0.5% +0.0% +0.4%] n.s.    | [−4.2% −3.3% −2.2%]          |
| `command_blocks/clean/10000`       | [−4.2% −3.9% −3.5%]         | [−2.1% −1.8% −1.5%]          |
| `command_blocks/text_change/10000` | [−3.8% −3.4% −3.0%]         | [−0.3% −0.1% +0.2%] n.s.     |

**Result.** The three IDs that failed are fixed: `command_blocks/text_change/0` −4.6% / −2.2%,
`snapshot_10k_scrollback_dirty` +0.8% (n.s.) / −17.1% (disturbed pair), and
`command_blocks/text_change/500` +0.0% / −3.3%. Every tight-interval ID is within 5% in both
pairs. One 10-sample `dirty` ID has its mean over 5% in both pairs and is reported to the
orchestrator with its intervals, not called (gate procedure): `80x24_dirty_combining`, +6.7%
[−14.2%, +31.3%] and +16.5% [−3.8%, +41.0%], neither significant. `dirty_emoji_zwj_flags`
(+13.3%) and `dirty_cjk` (+8.4%) are over 5% in pair 2 only.

**Methodology change for `bench_build_snapshot` (maintainer ruling, 2026-12-06).** The
`dirty` intervals of about ±15–20% in every 10-sample figure above were not random noise.
criterion's saved samples show the per-iteration time climbing with the iterations per
sample, because `iter_batched(…, BatchSize::SmallInput)` holds a batch of freshly set-up
emulators alive together and the batch grows with the iteration count (colder caches and TLB
in later samples). Per-iteration µs by sample, `regate13_1`:

| ID                      | 1    | 2    | 3    | 4    | 5    | 6    | 7    | 8    | 9    | 10   |
| ----------------------- | ---- | ---- | ---- | ---- | ---- | ---- | ---- | ---- | ---- | ---- |
| `80x24_dirty`           | 16.5 | 15.7 | 19.9 | 21.5 | 23.1 | 22.5 | 22.5 | 21.9 | 22.3 | 22.2 |
| `80x24_dirty_combining` | 11.8 | 11.1 | 13.7 | 16.2 | 16.7 | 18.3 | 19.2 | 19.9 | 20.1 | 20.3 |
| `80x24_partial_dirty`   | 10.4 | 16.0 | 18.5 | 20.0 | 21.2 | 22.6 | 20.1 | 20.5 | 20.6 | 20.8 |

The per-sample coefficient of variation was 12–24% for these IDs and about 1% for
`80x24_clean` (`iter`, no batch) and `snapshot_10k_scrollback_dirty` (`LargeInput`).
Change, applied identically to HEAD and to a `/tmp` `git archive` export of `fd237d8c`:

- the seven `iter_batched` IDs of `bench_build_snapshot` (`dirty`, `partial_dirty` and the
  five `dirty_*`) use `BatchSize::PerIteration`, so each timed call runs right after its own
  setup with one emulator alive (timer overhead is tens of ns against about 20 µs);
- the group uses `sample_size(100)` and `measurement_time(5 s)`; the rest of the file keeps
  its 10-sample, 2-second configuration.

Figures for these IDs recorded before this change (the 137.13 baseline and both gate runs)
do not carry across: the IDs now measure one warm emulator rather than one among many. The
edit also serves 137.24 and Task 136's 136.20.

**137.13 gate under the new method** (2026-12-06; quiet slot granted, Tasks 136 and 154 paused).
Base: the `fd237d8c` export with the bench edit; after: `039efb19` (HEAD, with 137.C9). Two
interleaved pairs of the `bench_build_snapshot` group (`pi13_1`, `pi13_2`), about 43 s per run.
`uptime`, CPU PSI and `vmstat` were logged before and after every run: 1-minute load 7.1 → 3.5
and falling, PSI `some avg10` 0.00–0.54, 94–96% idle in every before- and after-state except a
single 83%-idle sample just before pair 2's base run started; no after-state showed contention,
so no run was marked contaminated. Per-sample spread is now 0.7–4.0% (it was 12–24%).

| ID                            | After, pair 1 | Change, pair 1         | Change, pair 2         |
| ----------------------------- | ------------- | ---------------------- | ---------------------- |
| `80x24_dirty`                 | 12.302 µs     | [−13.2% −12.4% −11.8%] | [−12.1% −11.8% −11.5%] |
| `80x24_clean`                 | 126.86 ns     | [−2.8% −2.6% −2.3%]    | [−1.3% −1.0% −0.7%]    |
| `80x24_partial_dirty`         | 5.8154 µs     | [−10.9% −10.1% −9.4%]  | [−6.3% −5.6% −4.8%]    |
| `80x24_dirty_cjk`             | 11.715 µs     | [−1.8% −1.4% −1.0%]    | [−4.1% −3.7% −3.2%]    |
| `80x24_dirty_combining`       | 9.0857 µs     | [−5.2% −4.6% −4.0%]    | [−7.2% −6.7% −6.3%]    |
| `80x24_dirty_emoji_zwj_flags` | 9.6942 µs     | [−2.2% −1.9% −1.5%]    | [−6.1% −5.7% −5.3%]    |
| `80x24_dirty_mixed`           | 13.456 µs     | [−4.2% −4.0% −3.8%]    | [−4.0% −3.4% −2.6%]    |

**Result: the 137.13 gate passes.** Every ID is faster than the base in both pairs, with
intervals under ±1%. The size of the speed-up (−12% on `80x24_dirty`, where 137.13 and 137.C9
change nothing that is timed) says code placement still moves these IDs by several percent
in either direction; it is recorded, not claimed as an improvement.

**137.24 gate** (2026-12-07; quiet slot granted, Task 136 idle and Task 158 paused). Base: a
`/tmp` export of `f6ac8199` (the `before_137_phase2` commit, the 137.7 adapter); after: HEAD
`84ef1a6b` (the native encoder); the `bench_encode_key` event lists are identical in both. Two
interleaved pairs (`g24_1`, `g24_2`), `uptime`, CPU PSI and `vmstat` logged before and after
each run: 1-minute load 3.5 → 2.8 and falling, PSI `some avg10` 0.00–0.12, 96–97% idle in every
after-state (one 85%-idle sample just before pair 2's HEAD run; its after-state was clean). The
base runs reproduce the 137.9 baseline (228.8 / 283.7 / 1210 ns against 228.7 / 276.8 /
1241 ns).

| ID             | After, pair 1 | Change, pair 1         | Change, pair 2         |
| -------------- | ------------- | ---------------------- | ---------------------- |
| `legacy_mix`   | 175.31 ns     | [−24.6% −23.9% −23.4%] | [−23.3% −22.9% −22.5%] |
| `kkp_mix`      | 196.72 ns     | [−31.1% −30.4% −29.8%] | [−30.1% −29.9% −29.7%] |
| `kkp_full_mix` | 643.81 ns     | [−47.2% −46.9% −46.7%] | [−46.0% −45.8% −45.6%] |

**Result: the 137.24 gate passes.** Every ID is faster than the adapter baseline in both pairs,
with intervals under ±0.6%.

## Task 152 — macOS Option as Alt & Per-Side Alt (stub, v0.13.1)

**Goal.** On macOS, Option can act as Alt for terminal input, so Option+b sends `ESC b`
under `?1036` instead of composing `∫`, with a per-side choice: a new
`[keyboard] macos_option_as_alt = "none" | "left" | "right" | "both"` (default `none`), as kitty
(`macos_option_as_alt`) and Ghostty (`macos-option-as-alt`) offer. Created 2026-11-19 by
maintainer decision, when 147.24 shipped `?1036` without the macOS half.

**Findings (147.24).**

- On macOS, egui-winit fills `Event::Text` from winit's `text`, which is the character Option
  has already composed. Sending the base key needs winit's macOS-only
  `KeyEventExtModifierSupplement::text_with_all_modifiers` / `key_without_modifiers`, which
  freminal does not read today; it would have to be carried from `freminal-windowing` to the
  input encoder.
- Per-side Option: `freminal-windowing`'s `RawKeyMods` carries one `alt` flag and the
  raw-key path only covers egui-blocked keys, so it carries no text. egui delivers
  `Event::Key { AltLeft / AltRight }`, so per-side state is available, but it needs a
  cross-frame `AltKeyState` (like `SuperKeyState`) through `InputCarryState`,
  `PaneRenderCache` and `widget.rs`.
- 147.24 left the decision as a pure function (`gui/terminal/alt_text.rs`, parameterised over
  `HostPlatform`), with macOS Option always composing, so this task extends that function
  rather than adding a second path.

**Approach (maintainer decision, 2026-11-19: carry the base key through the windowing
layer).** A windowing-side channel delivers, for each text-producing key event on macOS, the
key without modifiers and which Option key (left/right) is held; the GUI uses it in place of
`Event::Text` when the configured side is held, so the base character gets the Alt prefix.
Full `freminal-config-options` checklist for the new option. AltGr rules from 147.24 stay
(Ctrl+Alt is never a prefix). Kitty keyboard encodings stay Task 137's.

**Coordination with Task 137.** Task 137 needs key identity at the GUI boundary and is gated
on an architecture choice between widening the Task 114 raw-winit intercept and an egui
`physical_key` plus a windowing side channel. This task's channel is the same seam, so it is
designed against that choice: either Task 137's decision is made first and this task uses it,
or this task lands the side channel in a form Task 137 can extend. Decided at activation with
the maintainer; `freminal-architecture` applies (windowing must not grow GUI policy).

**Open questions.**

- Whether `left`/`right` need the base key from the physical key (layout-independent) or the
  logical key without modifiers (layout-aware); kitty and Ghostty both use the latter.
- Dead keys and IME composition on macOS while Option is Alt (they must not be broken for the
  side that is not Alt).
- Whether other platforms get a per-side Alt choice too (today Alt is always the prefix there).

All three were decided at activation:

- The base key is the **logical key without modifiers** (layout-aware), as kitty and Ghostty
  do. It comes from 137.3's `KeyRecord`.
- Dead keys and IME are untouched on the side that is not Alt, by construction: the record's
  base key replaces `Event::Text` only when the configured side is held.
- Per-side Alt is **macOS only** in this task. Other platforms keep Alt as the prefix.

### Subtasks (Task 152)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Starts after
137.3–137.4 merge into `v0.13.1-conformance`.

#### 152.1 — `[keyboard] macos_option_as_alt` config option

Scope: the files the `freminal-config-options` checklist names
(`freminal-common/src/config.rs` and its partial/apply path, `config_example.toml`, the
settings modal and the Nix module if the checklist requires them), and tests.

What: a new `[keyboard]` section with `macos_option_as_alt`, typed
`MacosOptionAsAlt { None, Left, Right, Both }`, default `None`, wired through every step of
the checklist. No input behaviour yet.

**Done** (2026-12-06, `1bf67c1c`). `MacosOptionAsAlt` and `KeyboardConfig` in `config.rs`,
wired through `ConfigPartial`, `apply_partial` and the guard test; `[keyboard]` in
`config_example.toml`; a combo box at the top of the Settings Keybindings tab; the Nix
module option. Eight config tests and two settings tests.

**Stop raised before 152.2 (2026-12-06): the plan's base-key source loses Shift.** Read from
winit 0.30.13 (`platform_impl/macos/event.rs`, `view.rs`, `platform/macos.rs`):

- On macOS, `key_without_modifiers` comes from `UCKeyTranslate` with modifiers 0, so it
  ignores Shift as well as Option. Option+Shift+b would send `ESC b`. kitty and Ghostty send
  `ESC B`, and so does the 147.24 rule off macOS (`shifted_alt_text_keeps_its_case_after_the_prefix`).
  The record carries no "Shift but not Option" text: `logical_key` and `text` hold the
  composed character, and winit's Shift-only helper (`get_logical_key_char`) is private.
- winit 0.30 has native support: `WindowExtMacOS::set_option_as_alt(OptionAsAlt { None,
  OnlyLeft, OnlyRight, Both })` (also `WindowAttributesExtMacOS::with_option_as_alt`). For a
  matching side with neither Control nor Command held, it rebuilds the `NSEvent` with
  `characters = charactersIgnoringModifiers` (Shift kept, Option dropped) before
  `interpretKeyEvents` and before building the `KeyEvent`. The modifier flags are kept, so
  egui still reports `alt` and the record's sides are unchanged.
- That route needs a windowing mechanism (a `WindowConfig` field and a `WindowHandle` op,
  like `set_title`), with the policy staying in the GUI. 152.2's decision would then read
  the held Alt side from `SideModifiers` against the policy, as now planned, but take the
  text from `Event::Text` (already the base character), not from `KeyIdentity`. It is
  outside 152.2/152.3's file scope and reverses the 2026-11-19 approach, so it is the
  orchestrator's decision.

**Maintainer ruling (2026-12-06): winit's native Option-as-Alt.** This replaces the
2026-11-19 "carry the base key through the windowing layer" approach and the activation
decision that the base key comes from `KeyRecord::key_without_modifiers`.

- **Reason.** On macOS `key_without_modifiers` drops Shift, and Option+Shift+b must send
  `ESC B`. winit's `set_option_as_alt` keeps Shift and drops only Option, before dead-key
  handling.
- **Windowing (mechanism only).** `WindowConfig` gains the initial value and `WindowHandle`
  gains a setter, plumbed like `set_title`. The type is windowing-owned (no config types in
  windowing). The setter acts on macOS and is a no-op elsewhere.
- **GUI (policy).** The configured value is passed to windowing at window creation and on
  every config apply. `alt_text`'s ESC-prefix rule matches winit's (configured side held, no
  Ctrl, no Cmd), so the two cannot disagree. The text is `Event::Text`, which winit has
  already made the base character.
- **137.C5 is unaffected.** 152.3 consumes only `KeyIdentityTable::sides_at`, which the Super
  path already uses, and no `KeyIdentity`. 137.C5 stays scheduled before the first Phase 2
  K-item that consumes `KeyIdentity`.
- **Scope widened** to `freminal-windowing/src/lib.rs` and `event_loop.rs`, the
  window-creation call sites in `freminal`, and the config-apply path that calls the setter
  on every window.

The subtasks below are the revised contracts.

#### 152.2 — The per-side decision in `alt_text`

Scope: `freminal/src/gui/terminal/alt_text.rs` and its tests, plus the one `text_inputs`
call in `freminal/src/gui/terminal/input.rs`, which passes `MacosOptionAsAlt::None` and the
event's Alt side from `key_identities.sides_at(event_index)` so the commit compiles with
unchanged behaviour (152.3 passes the configured value).

What: `text_modifier` (and `text_inputs`) take the `MacosOptionAsAlt` policy and the held
Alt `ModifierSide`. Off macOS the policy is ignored and 147.24's rule stands. On macOS the
decision is `AltPrefix` exactly when winit's `replace_event` rewrites the key:

- `Left`: the Alt side is `Left` or `Both`. `Right`: `Right` or `Both`. `Both`: Alt is held
  (any side, `Unknown` included). `None`: never.
- `Unknown` does not match `Left` or `Right`: the side cannot be compared, and the composed
  text is sent as typed. On macOS the tracker takes sides from the Option key's own event
  and from winit's `lalt_state`/`ralt_state`, so `Unknown` is not expected there.
- Ctrl held, or Cmd (`mac_cmd`) held: never a prefix. winit does not rewrite then, so the
  text is composed.

The text sent after the prefix is `Event::Text` unchanged. Every policy × side × modifiers
(Shift, Ctrl, Cmd) × platform combination is unit-tested.

**Done** (2026-12-06, `ed8af9d7`). `option_modifier` in `alt_text.rs`; the call site passes
`None` and `sides_at(event_index).alt`. Two matrix tests (macOS and other platforms, against
a literal truth table) and eleven named tests. `Both` matches on the egui `alt` flag alone,
like winit's `alt_key()` check. The encoder is unchanged, so no benchmark capture.

#### 152.3 — Windowing setter and wiring

Scope: `freminal-windowing/src/lib.rs`, `freminal-windowing/src/event_loop.rs`, the
`WindowConfig` literals (`freminal/src/gui/{run.rs,app_impl.rs,tab_spawning.rs,layout_ops.rs}`
and the two examples), `freminal/src/gui/settings_dispatch.rs` (config apply),
`freminal/src/gui/terminal/input.rs` (text arm and `WriteInputParams`),
`freminal/src/gui/terminal/widget.rs` (where `WriteInputParams` is built, and the field that
holds the policy), and tests.

What:

- Windowing: `OptionAsAlt { None, OnlyLeft, OnlyRight, Both }`, a `WindowConfig` field
  applied at creation, and `WindowHandle::set_option_as_alt(id, value)` queuing a
  `WindowOp`. On macOS both map onto winit's `OptionAsAlt`; elsewhere they do nothing.
- GUI: terminal windows are created with the configured value; the settings window gets
  `None` (its text fields compose). Applying a config (settings Apply and reload from disk)
  updates the widget's policy and calls the setter on every terminal window.
- `write_input_to_terminal` passes the configured policy and `sides_at(event_index).alt` to
  `text_inputs`. Kitty-flag encodings are unchanged (Task 137).

**Done** (2026-12-06, `e9f8450e`).

- **Windowing.** `OptionAsAlt`, `WindowConfig::option_as_alt` and
  `WindowHandle::set_option_as_alt` / `WindowOp::SetOptionAsAlt`. On macOS these call
  `with_option_as_alt` and `set_option_as_alt`; elsewhere a no-op `const fn`.
  `window_attributes` was extracted from `create_window_from_config` to keep it under
  `too_many_lines`.
- **GUI.** `option_as_alt_for` in `settings_dispatch.rs` maps the policy onto the windowing
  setting. Every terminal `WindowConfig` passes it, and the Settings window passes `None`.
  The widget caches the policy at construction and in both `apply_config_changes*`.
- **Config apply.** `apply_new_config` sets it on every window in the map
  (`option_as_alt_updates`, which excludes the Settings window). Scope widened by the
  task lead to the `KeyAction::ReloadConfig` arm in `actions.rs`, which sets it for the
  window that is out of the map, beside its existing repaint request, because
  `PerWindowState` has no `WindowId`.
- **Tests.** The policy mapping; the update list (every window, never the Settings
  window); the widget cache; and policy × side through `write_input_to_terminal`. That last
  test asserts the macOS bytes only on a macOS host; elsewhere it asserts that the policy
  never changes bytes.
- **Untested.** That the `WindowOp` is queued, and the `ReloadConfig` call: both need a live
  `WindowHandle`. The `cfg(target_os = "macos")` code was not compiled locally (no macOS
  target installed); macOS CI is its first compile. It was checked by hand against winit
  0.30.13's `OptionAsAlt`, `WindowAttributesExtMacOS` and `WindowExtMacOS`.
- **Verification.** `check-windows`, `check-docs` and `machete` are clean. The encoder is
  unchanged, so no benchmark capture.

#### 152.4 — Documentation and macOS manual test

Scope: `config_example.toml` comment text if 152.1 left it minimal, and the user-facing
config documentation.

What: document the option. The maintainer runs the manual macOS checklist before the branch
merges, because CI cannot exercise macOS key composition:

- `none`, `left`, `right` and `both`, each with left and right Option + a letter;
- Option+Shift+letter (`ESC B`) and Option+Shift+symbol on the Alt side;
- a dead key (Option+e, then e) on the non-Alt side, and Option+e on the Alt side
  (`ESC e`);
- AltGr-style Ctrl+Option, and Cmd+Option;
- a Settings change applied without restarting.

**Done** (2026-12-06, documentation). `config_example.toml` covers Shift, `?1036`, Ctrl and
Cmd, in-window text fields and Apply / Reload Config. Updated the `?1036` rows and the
headers in `ESCAPE_SEQUENCE_COVERAGE.md`, `ESCAPE_SEQUENCE_GAPS.md` (the gap rows are
removed) and `SUPPORTED_CONTROL_CODES.md`, plus the legacy Alt+text note in
`KITTY_PROTOCOL_REFERENCE.md`. The Nix option description stays short; it is accurate,
and `config_example.toml` is the full reference. **The manual macOS checklist is not yet
run; the maintainer runs it before merge.**

### Cleanup entries (Task 152)

#### 152.C1 — Option side carried when macOS reports none

- **Surface:** final branch review (R1), at `032d7f56`.
- **What:** winit decides `OnlyLeft` / `OnlyRight` from the key event's own device-side
  flags. freminal's side tracker (`next_sides` in `modifier_tracker.rs`) keeps the side it
  last saw when a `ModifiersChanged` reports Option held but names no side. An event that
  carries the Option flag without the device-side flags makes the two disagree. Under
  `left`, winit does not rewrite, but the GUI still prefixes: `ESC ∫` is sent instead of
  `∫`. Examples are a keyCode-0 `flagsChanged`, or events injected by remote-desktop or
  input-sharing tools.
- **Impact:** rare; a wrong prefix on composed text from such sources only.
- **Fix:** on macOS, when the aggregate holds a modifier and winit reports neither side,
  the tracker reports `Unknown`, not the carried side. `alt_text` already treats `Unknown`
  as no match for `Left` and `Right`.
- **Verification:** a tracker test with that `ModifiersChanged` input on macOS.
- **Scheduling:** Task 137 Phase 2 (`task-137/keyboard-encoder`), with 137.C4 and B14, the
  other side-tracker rules. It is outside 152's file scope. Placed in 137.6.
- **Done** in 137.6.

#### 152.C2 — Docs describe the macOS behaviour before it is verified

- **Surface:** final branch review (R9), at `032d7f56`.
- **What:** the gap rows are removed, and the coverage documents describe Option as Alt as
  shipped. The `cfg(target_os = "macos")` code has not been compiled locally, and the
  manual checklist has not been run.
- **Fix and scheduling (maintainer ruling, 2026-12-06):** the branch merges into
  `v0.13.1-conformance` without waiting for the macOS run. The maintainer runs the 152.4
  checklist later; any behaviour fix it finds ships in a follow-up PR after v0.13.1, not in
  this release. One exception: the macOS CI job on the v0.13.1 PR to `main` is the first
  compile of the `cfg(target_os = "macos")` code, so a compile failure there is fixed on
  the integration branch before that PR merges.
- **Verification:** the macOS CI job on the v0.13.1 PR (compile), and the maintainer's
  checklist result (behaviour), recorded here when run.

#### Final review dispositions (2026-12-06)

The adversarial review of the branch at `032d7f56` found nothing blocking. Fixed in
`93a7c9f1`:

- **R2.** On macOS, Alt, Control and Command come from the event's own recorded
  `SideModifiers` (`sides_at(event_index)`), not from egui modifiers carried over from the
  last `Event::Key`. Off macOS, the egui rule is unchanged.
- **R3.** `WriteInputParams::host_platform` (production: `HostPlatform::CURRENT`), so the
  wiring tests run the macOS table on every host.
- **R1 (doc half).** The `alt_text` module doc says when winit and the GUI agree.
- **R4–R8, R10, R11.** The tautological settings test is replaced by an Apply-and-reload
  test; a duplicate windowing test is removed; the test tables are literal rows with an
  `Expect` enum; tests whose names held only under the default policy are renamed; and two
  doc wordings are corrected.

Scheduled: R1 (tracker half) is 152.C1, and R9 is 152.C2.

---

## Tasks 153–156 — slotted into v0.13.1 (maintainer decision, 2026-12-06)

Four items the maintainer added to v0.13.1 on 2026-12-06. They are not kitty-protocol work,
but they ship in this release. Issue #528, also raised then, was already fixed by Task 147
(`e282f466`, merged to `main` in PR #589) and was closed after its tests were re-run.

**Placement.**

- 154 and 155 are small and touch files no Phase 1 or Phase 2 track edits behaviourally, so
  they run as a third lane alongside the others (an amendment to the two-lane limit above,
  maintainer decision 2026-12-06). The orchestrator still pauses every lane for a quiet
  benchmark slot.
- 153 runs in Lane A after Task 134 merges and before Task 136 is decomposed: both edit the
  damage paths in `freminal/src/gui/terminal/widget.rs`, and 136 should be decomposed against
  the code 153 leaves.
- 156 Phase 1 is measurement and runs whenever a quiet slot is free; it edits only profiling
  fixtures, scripts and benches. Its Phase 2 fixes are decomposed from the Phase 1 findings,
  against the code as it then exists, and scheduled around 136 and 137 K2–K14 by file overlap.
- `main` carries #594 (`-e`), #595 (`--working-directory`) and #601 (one Rust toolchain from
  `rust-toolchain.toml`) that `v0.13.1-conformance` does not. The orchestrator merges `main`
  into the integration branch after Task 134 merges and before Task 154 starts. If #601
  changes the dev shell, the maintainer re-enters it before work continues
  (`flake-dev-shell-discipline`).

## Task 153 — Cursor-trail damage tracks the drawn cursor (issue #592)

**Goal.** With `[cursor] trail = true`, every pixel a drawn cursor quad covered is repainted
when the quad moves. Today both bounded damage paths use the **real** cursor position from the
snapshot, while the quad is drawn at the **animated** position (`cursor_visual_row` /
`cursor_visual_col`), so a fast glide leaves stale cursor blocks. Issue #592 has the full
analysis and reproduction (`freminal-1795287905.frec`).

**Requirements (from #592, binding).**

- The cursor's damage contribution is cell-sized: the outward-rounded pixel extent of the
  quad, which at a fractional position overlaps up to 2x2 cells. It is never a full-width row.
- Both extents are damaged: the quad drawn last frame and the quad drawn this frame
  (`freminal-damage-model` section 6).
- The rect comes from `PaneDamageRect::from_cursor_cells`; no second coordinate transform.
- No previous rect when nothing was drawn (first frame, cursor hidden, pane never built).

### Subtasks (Task 153)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Branch
`task-153/cursor-trail-damage`, cut from `v0.13.1-conformance` after Task 134 merges.
`freminal-damage-model` and `freminal-row-addressing` apply throughout.

#### 153.1 — Record the drawn quad, not only the real row

Scope: `freminal/src/gui/terminal/frame_dirty.rs` (`DrawnCursor`, `record_cursor_frame`),
the code that records it in `widget.rs`, and tests.

What: `DrawnCursor` records the pixel rect of the quad actually drawn (from
`CursorDrawParams::pixel_origin`, the formula the quad builders use, plus its x-scale and
appearance), or "none drawn". Draw and damage then read one source of truth. No damage
behaviour changes yet.

Done: `CursorQuadRect` (from `pixel_origin`, width x `x_scale`), recorded as
`DrawnCursor::quad` / `PaneRenderCache::previous_cursor_quad`; "drawn" is the builder's
`CursorVertRange::len > 0`, and the no-op reuse branch keeps the previous quad.

#### 153.2 — Bounded full-rebuild path: cursor rects beside the row runs

Scope: `widget.rs` (`build_bounded_damage`, `BoundedDamageSpans`, the
`FullRebuildDamage::Bounded` arm) and tests.

What: remove `current_cursor_row` / `previous_cursor_row` from `BoundedDamageSpans`; add the
previous and current drawn-quad rects as separate entries in `PaneFrameDamage::Region`,
still only when `cursor_state_changed`, so search-only empty damage stays `Unchanged`.
Tests: a mid-glide bounded frame carries both fractional quad rects and **no** full-width rect
for rows only the cursor touched.

Done: the quads are separate `from_cursor_cells` rects after the row runs; an unresolvable
drawn quad escalates to `Full`. The dead real-row plumbing (`cursor_screen_row`,
`DrawnCursor::screen_row`, `previous_cursor_screen_row`) is removed from `frame_dirty.rs`.

#### 153.3 — Cursor-only path: the previous drawn quad, every frame

Scope: `widget.rs` (the `VertexRebuild::CursorOnly` arm) and tests.

What: replace the `prev != snap.cursor_pos` check and the real-position cell with the previous
drawn-quad rect from 153.1, unconditionally. That removes the reliance on buffer age to erase
the last glide step, and the untranslated `prev.y` row (no `window_extra_rows` / fold
translation) #592 flags. Tests: a steady-glide frame (real position unchanged, animated
position moving) includes the previous quad's rect; a fold or extra-rows case damages the
right row.

Done: `cursor_only_damage` unions the current quad with `previous_cursor_quad` every frame;
the real-position `prev` cell and its untranslated `prev.y` are gone.

#### 153.4 — Pixel test and documentation

Scope: the `gl-pixel` harness tests, `DESIGN_DECISIONS.md` if the damage model section needs
a line, and the damage-model skill only if a rule changed (stop and report instead of editing
the skill).

What: a `gl-pixel` test glides the cursor across rows whose content does not change while
other rows do, and asserts no stale cursor pixels remain. Benchmarks per
`freminal-bench-table` for the damage decision, under the 5% gate.

Done: `cursor_trail_pixel_harness_tests` (a child of `widget.rs`, so it calls the real damage
functions; the name matches the CI `pixel_harness` filter). It presents each step through
`capture_damage_scissored_sequence`, one scissored clear and draw per rect. There are two
negative controls: the previous quad withheld, and (review R6) the old behaviour of damaging
the real cursor rows. Deviation, accepted by the orchestrator: the R6 control models the real
cursor as jumping to the glide's target cell while the drawn quad glides toward it, which is
how the bug behaves. Modelling it as the integer part of the animated position left no stale
pixels in this glide, because the full-width row runs happened to cover every quad. The
benchmark half became 153.5. Pixel tests run under `xvfb-run -a` in `.#gl-pixel`, as CI does;
headless EGL with `DISPLAY` unset fails here for every pixel test.

#### 153.5 — Damage-decision benchmark group

Added 2026-12-06 at the orchestrator's direction: no benchmark covered the damage decision,
and `performance-benchmarks` requires one before the 5% gate can be applied. Task 155 changes
the same decision and reuses the group, so it is general rather than cursor-trail-only.

Scope: a `#[doc(hidden)]` benchmark seam (a child module of `widget.rs` re-exported from
`gui::terminal`) that wraps `build_bounded_damage`, `cursor_only_damage` and
`decide_frame_damage` behind plain inputs, a `damage_decision` group in
`freminal/benches/render_loop_bench.rs`, its row in the `freminal-bench-table` catalog, and
tests for the seam.

What: representative frames with stable ids (cursor-only steady glide, bounded content change
with a cursor move, many scattered dirty rows, unchanged frame, mixed multi-pane aggregation),
no GL. The gate baseline runs the same group in a detached worktree at the fork point
`5c8c491b`, with the seam mirrored uncommitted onto the old code.

Done: seam `freminal::gui::terminal::damage_bench` (`bounded_frame`, `cursor_only_frame`,
`aggregate`); group `damage_decision`, ids `cursor_only_steady_glide`,
`bounded_row_and_cursor_move`, `bounded_scattered_rows`, `unchanged_frame`,
`aggregate_mixed_panes`.

**Captures 1 and 2 are superseded by capture 3; the gate is judged on capture 3.** The final
review found (R1) that the base mirror they ran against added the previous cell on every
cursor-only frame. `5c8c491b`'s real arm added it only when the real cell changed, and in the
bench input both quads sit in the same real cell. So the base side did more work than the old
code, which could flatter the branch, `cursor_only_steady_glide` most of all. Their
`aggregate_mixed_panes` inputs also differed per side (R2): they were each side's own
pane-level results. They are kept below for the record.

**Capture 1 (2026-12-06, superseded), base `5c8c491b` vs branch `a6659dea`.** Interleaved base, branch,
base, branch. The quiet test passed before every side (CPU PSI some avg10 0.00, vmstat idle
96%). Log: `/home/fred/GitHub/freminal-153/target/153-bench.log` (uptime, PSI and vmstat
before and after each side). Criterion means, ns per frame:

| Id                            | base r1 | branch r1 | base r2 | branch r2 | Change r1 / r2  |
| ----------------------------- | ------- | --------- | ------- | --------- | --------------- |
| `cursor_only_steady_glide`    | 39.10   | 35.30     | 39.51   | 36.55     | -9.7% / -7.5%   |
| `bounded_row_and_cursor_move` | 41.38   | 56.47     | 42.02   | 56.09     | +36.5% / +33.5% |
| `bounded_scattered_rows`      | 255.82  | 265.89    | 274.62  | 263.29    | +3.9% / -4.1%   |
| `unchanged_frame`             | 15.97   | 15.40     | 16.04   | 15.45     | -3.6% / -3.7%   |
| `aggregate_mixed_panes`       | 61.71   | 65.53     | 64.59   | 65.18     | +6.2% / +0.9%   |

- Gate: `bounded_row_and_cursor_move` is over 5% on both runs (about +15 ns per frame), a
  confirmed regression; work stopped for a ruling. `aggregate_mixed_panes` crossed 5% in one
  run only.
- Likely cause (from the code, not profiled): the old code merged the real cursor rows into
  the row set, giving two rects; the new code gives the row run plus one rect per quad, so
  three `from_cursor_cells` calls and a second `Vec`. The extra rect is inherent to the fix,
  since a cursor rect may not be widened to a full-width row.
- Base seam: the baseline tree's `damage_bench.rs` is a mirrored wrapper, not the shipped code
  path. It mirrors what `5c8c491b`'s `show()` computed: the real cursor rows
  (`floor(quad.y / cell_h)`) as `BoundedDamageSpans::{current,previous}_cursor_row`, and the
  inline cursor-only arm (current cell plus the previous real cell scaled by its row's line
  width). It lives uncommitted in `/home/fred/GitHub/freminal-153-base`. Correction (review
  R1): for captures 1 and 2 the mirror added the previous cell unconditionally. The old arm
  added it only when the real cell changed, and the mirror was fixed to match before
  capture 3. The mirror's bounded path also computes `floor(quad.y / cell_h)` inside the timed
  call, where the old `show()` received the row precomputed, which charges the base a few
  extra ns.
- Ruling (user, 2026-12-06): option A only. Write the cursor rects straight into the result
  `Vec` with capacity reserved and no intermediate `Vec`; no behaviour change; re-capture.
  Whether to accept what remains is the user's decision.

**Capture 2 (2026-12-06, superseded), base `5c8c491b` mirror vs branch `af2aaf92`** (the
option A trim).
Same procedure. The quiet test waited once (PSI 2.76) before base r3, then passed before every
side (PSI some avg10 at most 0.83, idle 95-97%). Log:
`/home/fred/GitHub/freminal-153/target/153-bench-2.log`. Criterion means, ns per frame:

| Id                            | base r3 | branch r3 | base r4 | branch r4 | Change r3 / r4  |
| ----------------------------- | ------- | --------- | ------- | --------- | --------------- |
| `cursor_only_steady_glide`    | 39.67   | 36.42     | 39.38   | 36.02     | -8.2% / -8.5%   |
| `bounded_row_and_cursor_move` | 43.26   | 42.48     | 41.52   | 42.01     | -1.8% / +1.2%   |
| `bounded_scattered_rows`      | 256.52  | 183.50    | 257.33  | 197.33    | -28.5% / -23.3% |
| `unchanged_frame`             | 16.06   | 15.67     | 16.40   | 15.42     | -2.4% / -6.0%   |
| `aggregate_mixed_panes`       | 58.63   | 56.30     | 61.35   | 64.44     | -4.0% / +5.0%   |

- No id was over 5% on both runs. `bounded_row_and_cursor_move` was back within noise of the
  base. `aggregate_mixed_panes` reached +5.0% in r4 only, against -4.0% in r3, on inputs that
  differed per side (R2).
- The `bounded_scattered_rows` speed-up comes from the trim's up-front capacity
  (`screen_rows.len()` plus the cursor rects), not from the cursor change (review R12).
- This capture was read as a gate pass, and the user's provisional "accept what remains" was
  not needed. Superseded by capture 3 (R1), with the corrected mirror and literal aggregation
  inputs.

**Capture 3 (2026-12-06), the gate capture: base `5c8c491b` with the corrected mirror vs
branch `9a5b9ed0`** (code as of `8ac1bc2e`). Same procedure. The quiet test waited twice (PSI
9.70, then 2.92) before base r5, then passed before every side (PSI some avg10 at most 0.88,
idle 96%). Log: `/home/fred/GitHub/freminal-153/target/153-bench-3.log`. Criterion means, ns
per frame:

| Id                            | base r5 | branch r5 | base r6 | branch r6 | Change r5 / r6  |
| ----------------------------- | ------- | --------- | ------- | --------- | --------------- |
| `cursor_only_steady_glide`    | 18.47   | 35.81     | 18.47   | 36.20     | +93.9% / +96.0% |
| `bounded_row_and_cursor_move` | 42.52   | 42.63     | 42.32   | 42.20     | +0.3% / -0.3%   |
| `bounded_scattered_rows`      | 285.41  | 199.35    | 247.23  | 211.62    | -30.2% / -14.4% |
| `unchanged_frame`             | 15.78   | 15.51     | 15.82   | 16.00     | -1.7% / +1.2%   |
| `aggregate_mixed_panes`       | 60.44   | 56.89     | 65.03   | 63.64     | -5.9% / -2.1%   |

- Gate: `cursor_only_steady_glide` is a confirmed regression, about +17.5 ns per cursor-only
  frame (+94% / +96%). Work stopped for a ruling.
- Cause (from the code): on a steady glide the real cell does not change, so `5c8c491b`
  damaged one cell, a one-element `Vec` with no growth. The branch always unions the previous
  drawn quad: `vec![current]` then `extend`, which reallocates, and two cells in
  `from_cursor_cells`. The second cell is the fix itself (#592: the previous drawn quad must
  be erased every glide frame). The reallocation is not: the review R1 stack-array idea
  (`[current, previous]` with a slice of the present cells) would remove it.
- Captures 1 and 2 under-measured this, because their mirror added the previous cell on every
  frame.
- Ruling: apply the stack-array trim (`7e62b3d8`, no behaviour change), then re-capture. The
  user decides on any remainder.

**Capture 4 (2026-12-06): base `5c8c491b` with the corrected mirror vs branch `7e62b3d8`.**
Same procedure. The quiet test passed before every side (PSI some avg10 0.00, idle 96%). Log:
`/home/fred/GitHub/freminal-153/target/153-bench-4.log`. Criterion means, ns per frame:

| Id                            | base r7 | branch r7 | base r8 | branch r8 | Change r7 / r8  |
| ----------------------------- | ------- | --------- | ------- | --------- | --------------- |
| `cursor_only_steady_glide`    | 18.71   | 13.80     | 18.20   | 13.85     | -26.3% / -23.9% |
| `bounded_row_and_cursor_move` | 43.47   | 42.29     | 41.50   | 42.47     | -2.7% / +2.3%   |
| `bounded_scattered_rows`      | 254.06  | 195.85    | 257.95  | 199.58    | -22.9% / -22.6% |
| `unchanged_frame`             | 16.00   | 15.55     | 15.77   | 15.37     | -2.8% / -2.5%   |
| `aggregate_mixed_panes`       | 58.01   | 60.41     | 65.30   | 57.79     | +4.1% / -11.5%  |

- Gate passed: no id is over 5% on either run. `cursor_only_steady_glide` is now faster than
  the base, even though it unions two cells against the base's one, because the old arm also
  allocated a `Vec`. `aggregate_mixed_panes` has identical literal inputs and unchanged code on
  both sides, so its spread is noise.

#### 153.C1 — The trail's final snap step is never drawn

- Surface point: task-lead review of 153.1 (`e6b92f61`), reading
  `ViewState::update_cursor_animation` against `evaluate_frame_dirty_state`.
- Impact: when the glide converges (`dx`, `dy` < 0.01 cell) the visual position snaps to the
  target and the call returns `false`. The real position did not change that frame, so
  `cursor_state_changed` is false, no arm redraws the cursor, and the quad stays up to 0.01
  cell (about 0.2 px at a 20 px cell) short of its target until the next cursor change. Edge
  coverage can be one pixel off. Damage stays correct, since the recorded quad is the one
  actually drawn.
- Scope of fix: `freminal/src/gui/terminal/frame_dirty.rs` (`evaluate_frame_dirty_state`) and
  its tests.
- Approach: read the visual position before the animation update and treat any change of
  it as a cursor-state change, so the snap frame takes the cursor-only path and draws the
  final quad.
- Verification: a unit test where the converging frame (real position unchanged, residual
  below the threshold) reports `cursor_state_changed`, and fails without the fix; the usual
  suite.
- Scheduling: this task, after 153.4 and before the final review.
- Done: a change of the visual position across the animation update counts as a cursor-state
  change, so the converging frame takes the cursor-only path.

#### 153.C2 — No test drives `show()`'s per-arm choice of the drawn quad

- Surface point: final review of the Task 153 branch (finding R3).
- Impact: the fix depends on `show()` choosing the quad each arm records:
  - `drawn_quad = cache.previous_cursor_quad` in the reuse branch;
  - `CursorQuadRect::drawn(..)` in the cursor-only arm and in the full-rebuild arm;
  - the `cursor_state_changed`-gated `BoundedDamageSpans` quad fields.

  Each piece called from there is unit-tested, and so is the pixel behaviour of the decision
  functions. But if an arm stopped setting `drawn_quad`, or the reuse branch reset it, no test
  would fail. The gap is inherited: no test can run `show()` without a live egui `Ui`.
- Scope of fix: a `show()`-level test harness (headless egui `Context`, built pane state, the
  GL paint callback not executed) able to run two frames and inspect
  `PaneRenderCache::previous_cursor_quad` and `last_frame_cursor_damage`. Do not extract a
  helper only to make a test possible (`freminal-extend-or-extract`).
- Verification: tests that fail if any arm records the wrong quad, through `show()` itself.
- Scheduled: Task 137 Phase 2, with 137.C5 (one GUI frame-path harness). Placed in 137.5.
- Done in 137.5 (`show_frame_tests` in `widget.rs`).

**Out of scope.** Presenting several rects instead of one bounding box
(`PresentRegion::Region` is a single `DamageRect`). That is measured in Task 156.

## Task 154 — Complete xdg-terminal-exec support: `--app-id` and `--hold` (issue #593)

**Goal.** freminal handles all four `X-TerminalArg*` desktop keys of
[xdg-terminal-exec](https://github.com/Vladimir-csp/xdg-terminal-exec). `X-TerminalArgExec`
(`-e`, #594) and `X-TerminalArgDir` (`--working-directory`, #595) are on `main`. This task adds
`X-TerminalArgAppId` and `X-TerminalArgHold` (maintainer decision 2026-12-06: include `--hold`).

**Binding constraint.** Launchers pass a key's flag whenever the key is present, so each key
lands in the **same commit** as its flag. A key without its flag makes every launch fail with
"unexpected argument".

**Recon (2026-12-06).** The app ID is hard-coded (`freminal/src/gui/run.rs`,
`WindowConfig::app_id: Some("freminal")`) and applied through winit `with_name` in
`freminal-windowing/src/event_loop.rs`. When a pane's child exits, the PTY thread drains for
200 ms, then signals `pty_dead_tx` and the pane closes (`freminal/src/gui/pty.rs`).

**Decisions (maintainer, 2026-12-06: both recommendations taken).**

- What `--hold` shows after the child exits. Decided: keep the pane and its final output,
  write a dim `[process exited with status N]` line, accept no input except a key that closes
  it (as foot and Alacritty hold), and never start a shell (kitty's `--hold` drops to a shell
  prompt instead).
- Whether `--app-id` applies to every window the process opens, or only the first.
  Decided: every window of that process, since a launcher-opened app is one window group.

**Rulings at task start (2026-12-06; A and scope by the orchestrator, B–D by the maintainer).**

- A. The Settings window keeps the app ID `freminal-settings` whatever `--app-id` says; it is
  not a terminal window, and compositor rules written for it keep working.
- B. A held pane closes on any key or paste that would be sent to the program. freminal's own
  bindings (copy, scroll, search, new tab, ...) keep working on a held pane.
- C. `--hold` applies only to the pane(s) running the command given on the command line; with
  no command, the first shell pane is held. Later tabs and panes behave normally.
- D. The line reads `[process exited with status N]`; a signal death reads
  `[process exited with signal SIGTERM]` (the signal's name); Windows shows the exit code;
  `[process exited]` when the status is unknown. It is dimmed with ordinary SGR written into
  the emulator's input stream on the PTY thread. It is local output: nothing is sent to the
  PTY.
- Desktop keys: `X-TerminalArgAppId=--app-id` and `X-TerminalArgHold=--hold`. A key value not
  ending in `=` takes its value as a separate argument (xdg-terminal-exec spec), and launchers
  place options before `-e`; parse tests cover `--app-id <id>`, `--app-id=<id>` and that order.
- Scope additions. 154.1 also covers every terminal-window creation site
  (`freminal/src/gui/tab_spawning.rs`, `layout_ops.rs`, `app_impl.rs`), with one function
  supplying the app ID (fallback `freminal`) and no config field. 154.2 also covers
  `freminal-terminal-emulator/src/io/pty.rs` (carrying the exit status), the pane-death signal
  (a named enum, not a bool) and the GUI key and paste dispatch files named in its contract.
  `freminal-architecture` holds: the PTY thread owns the emulator, the GUI decides closing.

### Subtasks (Task 154)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Branch
`task-154/xdg-terminal-exec`, cut after `main` is merged into the integration branch.

#### 154.1 — `--app-id` with `X-TerminalArgAppId`

Scope: `freminal-common/src/args.rs`, `freminal/src/gui/run.rs`, `assets/freminal.desktop`,
the `makeDesktopItem` in `flake.nix`, the README "Command line" table, and tests.

What: the flag sets the Wayland `app_id` / X11 `WM_CLASS` (no-op on other platforms) through
`WindowConfig::app_id`; the desktop key lands in the same commit. Parse tests, including the
xdg-terminal-exec argument order.

Done (2026-12-06): `Args::app_id` / `window_app_id()` (fallback `DEFAULT_APP_ID`, also for an
empty value) feeds every terminal-window `WindowConfig`; Settings keeps `freminal-settings`.
`desktop-file-validate` is not in the dev shell, so the entry was not machine-validated.

#### 154.1b — Only the startup pane runs the command-line command

Added 2026-12-06 (maintainer, option 2), before 154.2. Recon for 154.2 found that
`TerminalEmulator::new` (`freminal-terminal-emulator/src/interface.rs`) reads `args.command`
on **every** spawn, and every spawn site passes `&self.args`: after `freminal btop`, a new tab,
a split, New Window and every layout leaf run `btop` again, ignoring `--shell`, the config
shell and a layout leaf's `shell`. kitty and Alacritty open the normal shell there. Ruling C
(`--hold` holds only the command's pane) is not well-defined until this is fixed.

Scope:

- `freminal-terminal-emulator/src/io/pane_spawn_env.rs` (the new type lives beside
  `PaneSpawnEnv`, whose doc it changes) and `freminal-terminal-emulator/src/interface.rs`
  (`TerminalEmulator::new` and its tests).
- `freminal/src/gui/pty.rs` (`PtyTabConfig`, `spawn_pty_tab`), `freminal/src/gui/tab_spawning.rs`
  (`spawn_new_tab`, `spawn_split_pane`, `spawn_pane_from_leaf`), `freminal/src/gui/layout_ops.rs`,
  `freminal/src/gui/app_impl.rs` (the subsequent-window spawn and
  `create_first_window_with_default_pty`, `resolve_startup_layout_or_session`),
  `freminal/src/gui/session.rs` (`will_layout_or_restore_apply`).
- Every other caller of `TerminalEmulator::new` / `spawn_pty_tab` that must compile (tests,
  benches, fuzz targets), changed mechanically.
- `README.md` ("Command line"), and tests.

What:

- A named enum `PaneProgram<'a>` (`Shell` / `Command(&'a [String])`) is a field of
  `PaneSpawnEnv`. `TerminalEmulator::new` runs the command only for `Command`; for `Shell` it
  uses the pane's shell override, then `--shell`, then the default, exactly as a no-command
  launch does today. `args.command` is no longer read by `TerminalEmulator::new`.
- `PtyTabConfig` carries the `PaneProgram`. `create_first_window_with_default_pty` passes
  `Command(&args.command)` when the command line gave one; every other spawn site passes
  `Shell`: new tab, split, New Window (the subsequent-window spawn), a layout loaded from the
  menu, and session restore.
- Startup `--layout` leaves follow rule (a) below (ruled). If the startup layout fails to
  resolve and the default first pane is spawned instead, that pane is `Shell` when `--layout`
  was given (its trailing arguments are layout positionals, not a command).
- README: one sentence under "Command line" that a command runs only in the first pane; new
  tabs, splits and windows open your shell; and the `--layout` positionals. The user-visible
  changes go in "Release-notes material (Task 154)" below.

Tests: `TerminalEmulator::new` (or the helper that derives the program) picks the command for
`Command` and the shell chain for `Shell`, including a shell override and `--shell` with a
command line present; each GUI spawn path passes the expected `PaneProgram` (asserted on the
value handed to `spawn_pty_tab`, through a pure helper per path if the spawn itself needs a
real PTY: the helpers must be the code the spawn path calls, not a test-only copy).

Done (2026-12-06): `PaneProgram` in `PaneSpawnEnv`; `Args::startup_command` /
`layout_positionals` are the one answer to "is there a command" (startup pane program,
`startup_source`, auto-save, initial cwd, the `--shell` warning in `main.rs`, added to scope at
review); `StartupSource` decides layout / restore / default pane; 154.C1 fixed.

**Layout positionals (154.1b; ruled (a) by the maintainer, 2026-12-06).** The positional arguments after
`--layout` are documented as layout positionals `$1`, `$2` (`Documents/LAYOUT_FORMAT.md`,
"Substitution Forms", and the `--layout` doc in `freminal-common/src/args.rs`). The code does
not do that: clap puts them in `args.command`, so `freminal --layout dev ~/proj` runs
`~/proj` as the program in every leaf, and `$1` is built only from `--var` values without `=`
(`resolve_startup_layout_or_session`, `freminal/src/gui/app_impl.rs`). That is 154.C1.

- Rule (a), ruled: with `--layout`, the startup leaves never get the command-line command.
  Each leaf runs its own `shell` (or the shell chain) and its `command` is typed into it, as
  `LAYOUT_FORMAT.md` defines; the trailing positionals become `$1`, `$2` (fixing 154.C1 in
  this subtask, `app_impl.rs`, with the `args.rs` doc kept accurate). This aligns the code with
  `LAYOUT_FORMAT.md` and the `--layout` help text. `--layout` with `-e` is a parse error with a
  clear message (a parse test), since a layout has no single command pane.
- Rule (b), not taken: keep today's code semantics for startup leaves.

Under (a), 154.2's "first shell pane" with `--layout` is the first pane of the first tab of
the first window.

**A command with only `[startup] layout` configured (ruled by the maintainer, 2026-12-06).**
Today `will_layout_or_restore_apply` (`freminal/src/gui/session.rs`) applies a configured
`startup.layout` even when a command is given, and every leaf runs the command. Ruled: a
command-line command skips the configured `startup.layout`, exactly as it already skips session
restore, so `freminal -e btop` opens btop alone in the default first pane; an explicit
`--layout` keeps rule (a). `session.rs` (`will_layout_or_restore_apply`) and
`resolve_startup_layout_or_session` (`app_impl.rs`) implement it, with tests for: command plus
config layout (layout skipped, command pane), `--layout` plus positionals (layout applied,
positionals as `$1`), and no command (config layout applied). The fallback addition above (a
failed startup `--layout` opens the default pane with the shell) was accepted the same day.

**Release-notes material (Task 154).** Collected for the final PR description (there is no
release-notes file; GitHub generates release notes from pull-request titles).

- `--app-id <ID>` sets the Wayland `app_id` / X11 `WM_CLASS` of every terminal window (the
  Settings window keeps `freminal-settings`); the desktop entry declares
  `X-TerminalArgAppId=--app-id` for xdg-terminal-exec launchers.
- A command given on the command line (`freminal btop`, `freminal -e btop`) now runs only in
  the first pane. New tabs, splits and windows open your shell (honouring `--shell` and the
  config) instead of running the command again.
- `--layout <name> a b` now passes `a`, `b` to the layout as `$1`, `$2`, as documented, instead
  of running `a` as the program in every pane. `--layout` together with `-e` is an error.
- A command on the command line skips a configured `[startup] layout`, as it already skipped
  session restore: `freminal -e btop` opens btop alone instead of running btop in every pane of
  the configured layout.
- `--hold` keeps the first pane open after its program exits (the command, or the shell or
  the first layout pane when there is no command), with its output and a dim
  `[process exited with status N]` line; any key or paste that would go to the program closes
  it, while freminal's shortcuts, selection and scrollback keep working. The desktop entry
  declares `X-TerminalArgHold=--hold`.
- `--layout <name> a b` now auto-saves the session like `--layout <name>` (the trailing
  arguments used to be mistaken for a command, which skipped auto-save).
- A `--var` value without `=` is ignored; it no longer becomes the layout's `$1` (that path was
  undocumented; use trailing arguments after `--layout`).

#### 154.2 — `--hold` with `X-TerminalArgHold`

Scope (widened by the rulings above):

- `freminal-common/src/args.rs` and `freminal-common/tests/arg_tests.rs` (`--hold`).
- `portable-pty/src/lib.rs` (`ExitStatus::signal_number`, with tests) and
  `freminal-terminal-emulator/Cargo.toml` (nix `signal` feature, `cfg(unix)` table).
- `freminal-terminal-emulator/src/io/pty.rs`: the child watcher sends portable-pty's
  `ExitStatus` instead of `()`; `RunTerminalResult`, `FreminalPtyInputOutput` and
  `TerminalEmulator::child_exit_rx` (`interface.rs`) carry it; their tests (`SpawnedChild`,
  `kill_and_reap`, the headless test) follow.
- `freminal/src/gui/pty.rs`: `PtyTabConfig` gains the hold choice; `spawn_pty_consumer_thread`
  child-exit and read-closed arms; the `pty_dead` channel carries a named enum.
- `freminal/src/gui/panes/mod.rs` (`Pane`, `from_channels`) and every `Pane { .. }` fixture
  (`panes/mod.rs` tests, `tabs.rs`, `test_support.rs`, `app_impl/window_bench.rs`,
  `frame_drain.rs`, `actions.rs`, `freminal/benches/pane_resolution_bench.rs`).
- `freminal/src/gui/frame_drain.rs` (`process_dead_panes`).
- Send paths that close a held pane instead of sending: `freminal/src/gui/input.rs` (typed key
  sends, the raw-key drain, the kitty key-release send, `send_mouse_report`),
  `freminal/src/gui/actions.rs` (`send_paste_to_pane_ref`), `freminal/src/gui/terminal/widget.rs`
  (`handle_file_drop`), `freminal/src/gui/command_history.rs`, and the dispatch in
  `freminal/src/gui/app_impl.rs` that applies the close.
- `freminal/src/gui/app_impl.rs` / `tab_spawning.rs` only to pass the hold choice to the startup
  pane (the same sites 154.1b changes).
- `assets/freminal.desktop`, `flake.nix` (`X-TerminalArgHold=--hold`, same commit), `README.md`.

What:

- `--hold` (bool flag in `Args`; clap bool is the TOML/CLI-toggle exception) maps to a named
  enum `PaneExitPolicy` (`Close` / `Hold`) passed to the startup pane(s) only (ruling C): the
  pane running the command-line command, or with no command the first shell pane. Every other
  spawn passes `Close`.
- Child exit on a `Hold` pane: the PTY thread drains output as today (200 ms), then feeds the
  emulator, locally (never the PTY), `\r\n` + SGR 2 + the line from ruling D + SGR 0. The
  status comes from the watcher's `ExitStatus`: `[process exited with status N]` for an exit
  code; `[process exited with signal NAME]` for a signal; `[process exited]` when unknown.
  The vendored portable-pty keeps only the `strsignal` description ("Terminated"), not the
  number, and its Unix child hides the raw `std::process::ExitStatus`. The contract therefore
  adds (approved 2026-12-06; minimal and tested) `ExitStatus::signal_number() -> Option<i32>`
  to `portable-pty/src/lib.rs` (set in the Unix `From` impl, `None` elsewhere) and resolves
  the name with `nix::sys::signal::Signal::try_from(n).as_str()` ("SIGTERM"), adding nix's
  `signal` feature to the `cfg(unix)` target dependency table of
  `freminal-terminal-emulator/Cargo.toml` (Windows must not pull nix; `cargo machete` and
  `cargo xtask check-windows` verify). A number nix does not name prints as `signal N`.
  When the read
  channel closes before the child-exit message, the thread waits a bounded time for the status
  (falling back to "unknown"). It posts a snapshot, signals the GUI `PaneDeath::Held`, replaces
  the two exhausted receivers with `crossbeam_channel::never()` and keeps serving `input_rx`
  (resize, scroll, theme, search, selection) until the input channel closes. `Close` panes
  behave exactly as today (`PaneDeath::Closed`).
- GUI: `process_dead_panes` closes on `Closed`; on `Held` it marks the pane held (a named enum
  on `Pane`) and leaves it open. On a held pane, any key, text or paste that would be sent to
  the program closes the pane instead of being sent; freminal's bindings (copy, scroll, search,
  new tab, ...) are matched first and keep working. Mouse reports and focus events for a held
  pane are dropped without closing it. Closing reuses the existing pane-close path (last pane
  closes the tab, last tab closes the window).
- Desktop key and README row land in the same commit.

Tests: the status-line formatter (code, signal, unknown); a consumer-thread test with a
`Hold` policy and a fake child-exit status shows the line in the snapshot, the thread still
answers a resize afterwards, and `PaneDeath::Held` is signalled; with `Close` the old sequence
is unchanged; the GUI gate closes a held pane on a typed key and a paste, keeps a bound action
working, and drops a mouse report without closing; `--hold` parse tests including the
xdg-terminal-exec order; without `--hold` behaviour is unchanged.

Done (2026-12-06): `ChildExitStatus` (watcher -> consumer thread, `signal_number` in
portable-pty, nix `signal` unix-only), `PaneExitPolicy` / `PaneDeath` / `PaneLife` with one
gate (`PaneLife::gate_input`); the held pane is the first pane of the first tab of the startup
window whatever the startup source. Review fixes: close requests a follow-up frame; the status
line resets SGR and charset (CAN, SGR 0, `ESC ( B`, SI) before SGR 2; a held pane's mouse
tracking is treated as off (local selection works); alternate-screen wheel arrows are dropped
on a held pane without closing it. A program that exits on the alternate screen leaves it
shown: that is the final output the maintainer decision keeps.
Benchmarks (orchestrator ruling, 2026-12-06): no capture. The changed code runs per user
input event (keys and pastes on the GUI side, one match guard per input event on the PTY
thread) and once per child exit, not per byte or per frame, and no `freminal-bench-table` id
exercises it; neighbouring ids would only measure unchanged code.

#### 154.3 — Final-review fixes

The branch review (2026-12-06) found no blocking defects and 14 should-fix items and nits,
all fixed here:

- R1/R2: a held pane's keyboard protocol is treated as legacy (kitty flags 0), as its mouse
  tracking is treated as off, so key releases and modifier-only presses produce no bytes and
  cannot close it before a shortcut completes.
- R3: a held pane's reaped `child_pid` is cleared, so new tabs, splits and session saves never
  read `/proc/<pid>/cwd` of a reused PID.
- R4: each spawn path takes its program and exit policy from one pure function keyed by a
  spawn-site enum, tested per site.
- R5: a write to a PTY whose child has ended (in-band resize, theme reports) does not log at
  error level on every write.
- R6–R8: comments and tests: recording logs the gesture; broadcast into a held pane is dropped
  without closing it; file drop, history submit and the immediate motion report are tested.
- R9, R13, R14: documented limits (the read-closed-first test's timing; a failed first layout
  tab holds nothing; a child that closes its PTY but keeps running shows `[process exited]`).
- R10, R11: `[COMMAND]` help mentions `--hold`; release-notes material corrected.
- R12: the exit types and helpers move from `gui/pty.rs` to `gui/pane_exit.rs`.

Re-review of 154.3 (2026-12-06): no blocking or should-fix findings; nits N1 (spawn-site items
`pub(crate)`), N2 (spawn-site half split into `gui/pane_spawn_site.rs`), N4 (`process_pty_write`
tested with a failing writer; the held pane's single error line documented) and N5 (no bare
`bool` test-helper parameters) fixed in a follow-up commit; N3 is 154.C2.

#### 154.C2 — No test that each spawn site passes the right site

Surface: 154.3 re-review (N3). Impact: `pane_spawn_choice` is tested per `PaneSpawnSite`, but a
call site passing the wrong constant (for example `Startup` where `NewTab` belongs) would make a
new tab run the command-line command or be held, and no test would catch it. Every site was
checked by hand at review (`NewWindow` app_impl, `Startup` app_impl, `NewTab` / `Split` / leaf
tab_spawning, `LayoutPane` layout_ops, `StartupLayoutFirstPane` via `layout_first_pane_site`).
Scope of fix: the GUI spawn entry points. Approach: per-site tests that each entry point hands
`spawn_pty_tab` the right site and program. Verification: each test fails when its site's
constant is changed. Scheduled: Task 158, which reworks these same spawn paths (startup sizing
of every tab's panes): add the per-site tests while those paths are being reworked; use the
137.5 `ShowHarness` or a spawn seam if a real PTY spawn is not viable.

#### 154.C1 — `--layout` positionals become the command (pre-existing)

Surface: 154.2 recon (2026-12-06). Impact: `freminal --layout dev ~/proj` runs `~/proj` as the
program in every layout leaf and leaves `$1` empty, contrary to `LAYOUT_FORMAT.md` and the
`--layout` help text. Scope of fix: `freminal/src/gui/app_impl.rs`
(`resolve_startup_layout_or_session` positionals), `freminal-common/src/args.rs`. Approach:
with `--layout`, trailing positionals feed `apply_variables` and are not a command.
Verification: a test that `--layout x a b` yields positionals `[a, b]` and no command, and that
the layout's `$1` resolves to `a`. Scheduling: fixed in 154.1b (rule (a) ruled).

## Task 155 — Every display change repaints promptly (issue #570 and audit)

**Goal.** Ctrl `+` / `-` / `0` changes the font size on the frame after the key press, not
after up to half a second or whenever the next unrelated repaint happens. Widened on
2026-12-06 (maintainer): zoom is one case the maintainer happened to notice, so the task first
audits every code path that changes what is displayed, and fixes every one that does not
request a repaint.

**Recon (2026-12-06).** `KeyAction::ZoomIn` and its siblings call
`PerWindowState::apply_zoom` (`freminal/src/gui/actions.rs`), which updates the view state,
calls `apply_font_zoom` and invalidates the atlases, but requests no repaint. The likely cause
is that the change waits for the next frame something else schedules (the cursor blink is
500 ms). Unverified until 155.1.

### Subtasks (Task 155)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Branch
`task-155/repaint-audit`.

#### 155.1 — Audit: display changes that request no repaint (READ-ONLY)

Scope: read-only, the whole `freminal` GUI crate and `freminal-windowing`'s repaint plumbing.

What: enumerate every path that changes what a frame would draw, and how each one gets a
frame scheduled (`ctx.request_repaint*`, the windowing proxy, a PTY-thread `post_event`, an
existing animation or timer, or nothing). At least:

- key actions and menu actions (zoom, tab and pane operations, broadcast, search, layouts);
- settings Apply, visual preview and revert, and config hot-reload (theme, opacity, font,
  cursor, background image, shader, gutters, tab bar);
- modals, popups, toasts and overlays opening, closing and expiring;
- window events (focus, resize, scale factor, occlusion) and GUI-side state the PTY thread
  does not publish (hover, URL highlight, selection, scroll position, folds);
- PTY-thread changes that reach the GUI without a snapshot change (title, bell, progress,
  notifications, pointer shape, clipboard results);
- timer-driven state (cursor blink, text blink, bell flash, trail, toast and progress expiry),
  including whether a timer's next deadline is scheduled when its state starts.

Deliverable: a table in this plan (path, what changes on screen, how a frame is scheduled
today, gap yes/no, worst-case delay) and, if the gaps share a cause, a proposed structural fix
(for example one place every state-changing GUI action goes through that schedules the
frame) in place of per-call-site patches. `freminal-extend-or-extract` applies to that choice.
Stop: report the table and the proposal to the orchestrator before any fix.

**Findings (2026-12-06, five read-only audits; the lead re-checked the rows marked †).**
File references are to `46a0c1b7`. `EL` = `freminal-windowing/src/event_loop.rs`,
`AI` = `freminal/src/gui/app_impl.rs`, `SD` = `freminal/src/gui/settings_dispatch.rs`,
`W` = `freminal/src/gui/terminal/widget.rs`.

How frames get scheduled today:

- Each window has one deadline slot, `repaint_at` (EL). `RedrawRequested` clears it, then
  sets egui's delay (floored to 16 ms), then runs the queued `WindowHandle` ops: a
  `request_repaint_after` is min-merged into that slot. A later deadline is lost whenever
  an earlier frame runs first.
- A frame that consumed egui input gets two follow-up frames from egui: the input frame
  reports zero delay and so does the next one. †Confirmed against egui 0.37.0 with a
  standalone probe (key frame `0`, next `0`, then `MAX`). Every key and menu action is
  dispatched after the terminal and chrome are drawn and damage is staged (deferred
  actions at AI:3793), so these actions are shown only by that implicit follow-up. No
  freminal code requests it.
- `effective_repaint_delay` (EL:149) replaces egui's zero with the app's own delay (the
  500 ms cursor blink), or a 500 ms fallback, when `suppressed_pointer_since_last_frame`
  is set. †EL:853 _assigns_ that flag (`= !schedule_repaint`) on every pointer event, so a
  suppressed `CursorMoved` arriving after a key press and before its frame re-sets it,
  and the key's follow-up frame becomes 500 ms. This is the only code path found that
  gives the "up to half a second" of #570.
- The cursor-blink wake exists only for a visible blinking cursor in the active pane of a
  focused window (AI:3153-3210). Every "until the next unrelated frame" below is
  therefore unbounded for an unfocused window, a hidden cursor or blink off.

| ID  | Path                                                                                                                                                                       | What changes on screen                  | How a frame is scheduled today                                                                                                                                          | Gap               | Worst-case delay                                       |
| --- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------- | ------------------------------------------------------ |
| R1  | Zoom keys (Ctrl `+` / `-` / `0`): `apply_zoom` (`actions.rs:145`) †                                                                                                        | Font size; then PTY resize              | Applied post-draw at AI:3793; no request. Relies on egui's follow-up, which R2 can turn into 500 ms. The follow-up frame does present it (`ChangedRows::All`)           | yes               | 16 ms normally; 500 ms under R2                        |
| R2  | Suppression-flag overwrite (EL:853) †                                                                                                                                      | Anything shown by an input follow-up    | Any key/click follow-up is replaced by the app delay or 500 ms fallback                                                                                                 | yes               | 500 ms                                                 |
| R3  | Every other deferred key action (tabs, panes, broadcast, search open, palette, settings)                                                                                   | Tab bar, layout, overlays               | Same as R1: post-draw at AI:3793, implicit follow-up only                                                                                                               | yes (via R2)      | 16 ms; 500 ms under R2                                 |
| R4  | Post-draw drains: paste dialog (AI:3801), close pane (3817), focus move (3823), click-to-focus (3090-3114), layout load (4285)                                             | Dialog, pane set, active border         | Implicit follow-up only                                                                                                                                                 | yes (via R2)      | 16 ms; 500 ms under R2                                 |
| R5  | Debounced font / background-image / shader preview (SD:879, 1044, 1140) †                                                                                                  | Font, image, shader in terminal windows | `request_repaint_after(settings window, 200 ms)` is min-merged away by the 16 ms follow-up, then lost (one slot). `tick_visual_preview_debounces` only polls            | yes               | Until another event reaches the Settings window        |
| R6  | Toast pushed outside the window that shows it (Settings "Test Notification", "Test Paste" info/error toasts at SD:1267/1287/1308; a toast pushed in window A for window B) | Toast                                   | Shared `ToastStack`; `push_*` wakes no window                                                                                                                           | yes               | Unbounded                                              |
| R7  | OSC 0/2 title on the tab label; bell dot on a background tab †                                                                                                             | Tab bar                                 | Window-command drain (AI:2101) runs after the tab bar is drawn (AI:1956). `tab_title_changed` makes that frame Full but stale; the next frame has no chrome signal      | yes + damage      | Unbounded (even a later frame may not present the bar) |
| R8  | DEC ?2026 sync-update 200 ms timeout †                                                                                                                                     | Frozen display resumes                  | Checked only inside `build_snapshot` (`interface.rs:896`, `1162`); the PTY loop has no timer for it                                                                     | yes               | Unbounded while idle                                   |
| R9  | `build_snapshot` time effects on a `NoRepaint` input (`pty.rs:1491-1507`)                                                                                                  | Sync resume (R8), progress expiry       | The snapshot is published with `request_repaint = false`                                                                                                                | yes               | Next unrelated frame                                   |
| R10 | Shader hot-reload (AI:1759-1792); compile error from the paint callback (AI:1604)                                                                                          | Shader, error toast                     | mtime polled only on frames; other windows get `pending_shader` with no wake; the error is drained next frame with no wake                                              | yes               | Unbounded                                              |
| R11 | Fold-placeholder hover †, gutter strip with no blocks, OSC 22 shape across panes                                                                                           | Hand cursor / pointer icon              | `pointer_motion_needs_repaint` (AI:1216, `pointer_motion.rs`) has no term for these, so the motion is suppressed                                                        | yes               | Unbounded (500 ms with blink)                          |
| R12 | Search corpus refresh throttle (`view_state.rs:832-845`)                                                                                                                   | Matches for the last output             | A throttled request (< 250 ms) has no trailing wake                                                                                                                     | yes               | Unbounded while idle                                   |
| R13 | Command-history seed loader thread (`shell_history.rs:486-520`)                                                                                                            | Palette entries                         | Publishes into an `ArcSwap` with no wake                                                                                                                                | yes (minor)       | Next keystroke                                         |
| R14 | ReloadConfig while Settings is open (SD:462)                                                                                                                               | Settings draft                          | No request for the Settings window                                                                                                                                      | yes (minor)       | Next event on Settings                                 |
| R15 | `ctx.request_repaint()` at AI:4026, AI:2505, W:3273, `osc99/glue.rs:743`                                                                                                   | GL retirement, OSC 99 work, scroll      | Zero delay, so substituted by 500 ms under R2's flag                                                                                                                    | yes (minor)       | 500 ms                                                 |
| D1  | Background image opacity / fit mode (preview, Apply, Reload) †                                                                                                             | Image opacity, fit                      | Repaint requested, but `RenderState` copies them only inside a full rebuild (W:4035); not in `content_changed`; the pending path is consumed only in the paint callback | damage            | Until the pane's next full rebuild                     |
| D2  | Layout-only config: tab bar Top/Bottom, `hide_menu_bar`, gutter on/off, `show_single_tab`, duration labels                                                                 | Chrome and terminal origin              | Repaint requested; no chrome signal for moved chrome rects; `dims_changed` needs a row/column change                                                                    | damage            | Until the next Full frame                              |
| D3  | Closing the context menu, history palette, menu-bar dropdowns, tab rename editor                                                                                           | Popup disappears                        | Scheduled by the click; "overlay open" is a level, not a transition, and these are not in `DismissiblePresence`                                                         | damage (inferred) | Until the next Full frame                              |
| D4  | REC indicator with the recording toast disabled; keyboard pane resize border; bell clear frame                                                                             | Menu bar dot, divider, last flash tint  | No chrome signal                                                                                                                                                        | damage (inferred) | Until the next Full frame                              |

No gap (sample; all traced to code): focus in/out, resize, scale factor, occlusion and OS
theme events (egui-winit reports `repaint: true`, EL:982; focus read live at AI:1801 †);
scroll keys, clear scrollback, search next/prev, prev/next command (PTY `Repaint` events
wake the GUI); folds, copy, Select All from the menu (applied before the draw); menu-bar
zoom-pane, split and recording toggles (inside the menu closure); New Window / Quit All
(drained at the end of the same frame); settings Apply / Cancel / Reload and every
non-debounced preview (explicit `request_repaint_all_windows`); toasts pushed in the
window's own frame (†`stack.show` returns 16 / 250 ms, AI:3975); OSC 99 expiry; progress
expiry on an idle pane (†`pty.rs:1393-1465` re-arms for the exact deadline); PTY output,
pointer shape, OSC 52, kitty images and animation, PTY death; cursor blink, text blink,
bell flash, cursor trail, resize overlay, renderer retirement.

**Plan premises the code contradicts.** There is no Ctrl + wheel zoom (the wheel handler
ignores Ctrl, `terminal/input.rs:2754-2833`; the comment at W:5215 is stale) and no menu
entry for font zoom (`menu.rs:539-560` is pane zoom). 155.2's "zoom from every entry point"
test list names both.

**Shared causes and proposed structural fix (`freminal-extend-or-extract`).** The gaps
come from four causes, not from scattered call sites:

1. _A change lands after the frame has drawn, and nothing requests the next frame_ (R1,
   R3, R4, R10's error, R7). Proposal: give the post-draw stage of `update()` one owner of
   "this frame changed displayable state after drawing". A small per-window
   `FollowUpFrame` request (a named type, not a bool) set by the deferred-action dispatch
   and the post-draw drains, turned into one explicit `WindowHandle::request_repaint` at
   the end of `update()`. For R7, move the window-command drain ahead of the menu and tab
   bar draw, so the frame that sees a new title draws it and signals it.
2. _The windowing scheduler loses requests_ (R2, R5, R15). Proposal, in `freminal-windowing`:
   replace the assigned flag with a per-window input classification that only moves toward
   "real input" until the frame consumes it, and keep requested future deadlines across
   earlier frames (a small schedule type that drops only deadlines at or before the frame
   that ran) instead of one min-merged slot.
3. _A producer writes shared state outside the frame that displays it_ (R6, R10's other
   windows, R13, R14). Proposal: the shared toast stack and the other shared producers
   record "changed since last drained", and the end of every `update()` (terminal or
   Settings window) wakes the windows that display it; worker threads use the existing
   `RepaintProxy`.
4. _Hand-maintained lists drift from what is drawn_ (R11, D2, D3, D4). Proposal for R11:
   derive the pointer-motion gate from the same hover resolution the cursor icon uses.
   The D rows are damage-signal omissions, not scheduling. They are listed for the
   orchestrator's ruling on whether 155.2 takes them (D1 and D2 are confirmed in code; D3
   and D4 need a pixel-harness check).

R8 and R9 need a deadline the PTY loop can arm (time until the sync-update timeout), which
needs an accessor in `freminal-terminal-emulator`, outside 155.2's scope as written.

#### 155.2 — Fix the gaps, pin them

Scope: the GUI files the audit names, and tests. A gap whose fix lies outside the GUI crate
or the windowing repaint plumbing becomes a numbered cleanup entry with a schedule.

What: fix every gap the audit found, structurally where 155.1's proposal is accepted. Tests:
for each fixed path, the action requests a repaint (or schedules the right deadline) and the
next frame shows the change; zoom from every entry point (keys, Ctrl + wheel, the menu, the
settings font size), with the PTY resize that follows still going through the normal resize
path. A repaint that is not needed must not be added: idle frame count stays unchanged
(`freminal-bench-table` / the frame-count measurements from Task 156.1 where available).

**Rulings on 155.1 (orchestrator and maintainer, 2026-12-06).**

- Proposals 1–4 accepted. The windowing scheduler change carries windowing-level unit tests
  for both halves and an idle frame-count measurement before and after (idle and with a
  blinking cursor; counts, not a benchmark slot).
- D1–D4 are in 155.2: a display change that never reaches the screen is the same bug.
  `freminal-damage-model` applies (each trigger classified; no `Full` without it). D3 and D4
  are confirmed with the pixel harness first; unconfirmed ones become cleanup entries saying
  so.
- R8/R9: 155.2 is widened to a read-only "time until the sync-update timeout" accessor in
  `freminal-terminal-emulator` and the PTY-thread wake that uses it. The PTY thread still owns
  the emulator; the GUI still only reads snapshots.
- Zoom entry points (maintainer rulings): menu entries Zoom In, Zoom Out and Reset Zoom are
  added, dispatching the same `KeyAction`s as the keys, showing the `BindingMap` shortcut,
  applying to the active pane exactly as the keys do. Ctrl + wheel zoom is added: wheel up
  zooms in, down zooms out, one step per notch (smooth and pixel deltas accumulate into
  notches, so a trackpad does not zoom per pixel); the event is consumed, never sent to the
  application (even with mouse reporting on) and never scrolls; it dispatches the same zoom
  `KeyAction`s. Ctrl+Shift and Ctrl+Alt + wheel keep their current behaviour. The stale
  comment at W:5215 is fixed.

155.2 runs as the subtasks below, in order, one implementer at a time.

#### 155.2a — Windowing scheduler keeps every request (R2, R5, R15)

Scope: `freminal-windowing/src/event_loop.rs` (and a new module there if the schedule type
needs a home), tests. What: (1) replace the assigned `suppressed_pointer_since_last_frame`
with a per-window classification of input since the last frame that only moves toward "real
input" until the frame consumes it; (2) keep requested future deadlines across an earlier
frame (drop only those at or before the frame that ran) instead of one min-merged slot; this
also makes the dead write at EL:1171 and the 50 ms follow-ups at SD:146-149 / SD:575-580
real. Unit tests for both. Idle and blinking-cursor frame counts before and after.

Done: `InputSinceFrame` and `RepaintSchedule` (next-frame requests vs at-or-after deadlines,
collapsed within 16 ms, capped at 8). Accepted trade-off (orchestrator): each keystroke in
a debounced Settings field (font, background image path, shader path) sets its own deadline,
so typing can cost up to one extra Settings-window frame per keystroke, bounded by the cap;
idle frames are unaffected. Frame counts, release build, Xvfb, focused window,
120 s after warm-up: blinking cursor 239 before / 240 after (2.0 fps); steady cursor 2 / 2.

#### 155.2b — One owner for post-draw follow-up frames (R1, R3, R4, R7, R10 error, R15)

Scope: `freminal/src/gui/app_impl.rs`, `actions.rs`, `window.rs`, a new GUI module for the
request type if needed, tests. What: a named per-window follow-up request set by deferred-
action dispatch and every post-draw step, turned into one `WindowHandle::request_repaint` at
the end of `update()`; the bare `ctx.request_repaint()` sites route through it; the
window-command drain moves ahead of the menu and tab bar draw (R7); the stale W:5215 comment.
Amended (orchestrator ruling): the drain stays where it is, because the window-size reports it
answers read the central panel's geometry, which does not exist before the menu and tab bar are
laid out. Instead the chrome-damage tab snapshot records the tab bar as drawn, and a drain that
changes tab-visible state requests a follow-up frame. The W:5215 comment moves to 155.2c, which
makes Ctrl + wheel zoom real.

Done: `FollowUpFrame` (`gui/follow_up_frame.rs`) on `PerWindowState`, raised by deferred-action
dispatch (only when an action changed something), tab-bar/menu actions, paste, close pane,
pane focus switches (one `focus_pane_in_active_tab`), forced close, GL retirement, the OSC 99
wake, the shader hand-off and layout application; flushed once at the end of `update()`.
`TabBarSample` records the tab bar as drawn. Covered only indirectly: the flush itself (no
`WindowHandle` outside an event loop) and the inline `update()` call sites.
Tests: zoom keys and the settings font size request a frame and the next frame presents it;
each post-draw path requests a frame.

#### 155.2c — Zoom menu entries and Ctrl + wheel zoom

Scope: `freminal/src/gui/menu.rs`, the wheel handling in `terminal/input.rs`,
`config_example.toml` and the user docs that describe the zoom keys, tests. What: Zoom In,
Zoom Out, Reset Zoom in the existing menu that fits (a View menu if one exists), each
dispatching its `KeyAction` through the same path as the keys, with the shortcut label from
the `BindingMap`; Ctrl + wheel zoom as ruled above. Tests: each menu entry dispatches its
action and requests a frame; Ctrl + wheel up/down zooms the active pane and requests a frame;
with mouse reporting on, no wheel report reaches the PTY; plain wheel is unchanged.

Done: Window menu gets Zoom In / Zoom Out / Reset Zoom via `menu_button_for` and
`pending_menu_actions`. Ctrl alone + wheel defers `ZoomIn`/`ZoomOut` through
`dispatch_binding_action` (one per notch, `ZoomWheelAccumulator` on `ViewState`, points
converted by egui's `line_scroll_speed`), consumed, also while the search box is open
(maintainer ruling). Wheel input is still not read while a modal, context menu, history palette
or scrollbar drag holds it, so Ctrl + wheel does nothing there, as plain wheel.

#### 155.2d — Shared producers wake their displays (R5 check, R6, R10, R12, R13, R14)

Scope: `freminal/src/gui/toast/**`, `mod.rs`, `app_impl.rs`, `settings_dispatch.rs`,
`shell_history.rs`, `view_state.rs`, tests. What: the shared toast stack records "changed
since drained" and the end of every `update()` (terminal or Settings window) wakes the
windows that display it; shader hot-reload wakes the windows it hands a shader to; the
history loader wakes through `RepaintProxy`; Reload Config wakes the Settings window; the
search corpus throttle schedules its trailing request; confirm the debounce wake fires after
155.2a.

Done: `ToastChange` on the stack (set by pushes, keyed replaces that change content, fades
started by `close_keyed`; never by sweep or show) and `wake_toast_displays` at every `update()`
return, waking every terminal window once per change; shader hot-reload wakes the windows it
hands a shader to and, while a hot-reload shader is configured but not running, re-arms a 1 s
frame-derived poll (one frame per second in that error state only); both history loaders take a
`repaint_wake`; Reload Config wakes the Settings window; `CorpusRequest::RetryAfter` schedules
the throttled request. The debounce wake needed no change (at-or-after deadlines). Covered only
indirectly: the `WindowHandle` / `RepaintProxy` calls themselves.

#### 155.2e — Pointer-motion gate follows the hover resolver (R11)

Scope: `freminal/src/gui/pointer_motion.rs`, `app_impl.rs` (`pointer_motion_needs_repaint`),
the hover/cursor-icon resolution in `terminal/widget.rs`, tests. What: the gate answers from
the same hover sources that set the cursor icon, so fold placeholders, the gutter strip
without blocks and per-pane OSC 22 shapes are covered by construction.

Done: the widget publishes `PaneHoverTargets` (gutter strip, fold placeholder rects, OSC 22
shape) next to its pointer-report inputs; the gate samples it with the widget's own
`PointerHover::resolve` / `cursor_icon_for` at both endpoints and forces on a difference
(`hover_target_forced`, its own frame-profiling counter). Per-motion cost: one map lookup and a
few rect tests per endpoint, no allocation. No benchmark covers the gate (the
`pane_resolution` benches measure pane-tree functions this does not change), so no capture.

#### 155.2f — Sync-update timeout wake (R8, R9)

Scope: a read-only accessor in `freminal-terminal-emulator/src/interface.rs`,
`freminal/src/gui/pty.rs`, tests. What: the PTY loop arms its idle deadline for the time
until the ?2026 timeout as it does for progress, and a snapshot published for a `NoRepaint`
input whose build changed time-based state (sync resume, progress expiry) wakes the GUI.

Done: read-only `TerminalEmulator::time_until_sync_updates_timeout`; the PTY loop arms its
deadline for the earliest of the compaction cadence (only with a backlog), the progress
deadline and the sync deadline (`idle_wake_delay`), re-armed after each snapshot so the ?2026
clock is armed as it starts; `publish_snapshot` upgrades a `NoRepaint` publish to a wake when
the sync mode or progress report changed in the build. No integration test of the real
resume-on-`NoRepaint` path (the emulator's clock is private and the accessor is read-only);
the decision is covered by pure-helper tests. `build_snapshot` and the per-read path are
unchanged; the PTY thread adds two small reads per publish, so no capture.

#### 155.2g — Damage gaps (D1–D4)

Scope: `freminal/src/gui/terminal/{widget.rs,frame_dirty.rs}`, `chrome_damage.rs`,
`app_impl.rs`, the `gl-pixel` harness, tests. What: classify and fix D1 (background image
opacity/fit) and D2 (moved chrome); confirm D3 (popup close) and D4 (REC dot, pane-resize
border, bell clear frame) with the pixel harness, then fix or record them.

Done: D1 (`BackgroundImageStyle` and a queued `pending_bg_image` in `content_changed`,
BOUNDABLE-NOW: the pane rect) and D2 (`ChromeLayoutSample` of the drawn menu/tab bar and
central rects folded into `pane_layout_changed`, GLOBAL; gutter on/off and duration labels via
`CommandBlockOverlayStyle`, BOUNDABLE-NOW: the pane rect). D3/D4 could not be reached by either
pixel harness (neither drives `FreminalTerminalWidget::show`, the menu bar or `update()`);
decision-level characterisation tests (`popup_and_geometry_damage_tests`) confirm five of them
decide `FrameDamage::None` on the frame that should erase them: 155.C10–155.C13. No benchmark
covers the damage decision; the per-frame additions are a few comparisons, so no capture.

#### 155.2h — GUI cleanup entries 155.C1–155.C4

Scope: the files each entry names, tests.

Done: C1 (`resolve_frame_action`: an edit in the same frame as a Delete Layout / Test click is
previewed first and the click delivered next frame), C2 (`os_prefers_dark` reads egui's
system theme via `ctx.theme()`, never `Visuals::dark_mode`), C3 for `SelectAll` (one
`select_all_in_active_pane` shared with the menu) and `ToggleMenuBar` (live toggle of
`ui.hide_menu_bar` plus the preview baseline; session-only, not written to `config.toml`:
maintainer decision 2026-12-06),
C4 (`settled_repaint_delay`: the next hover-hold or fade boundary, capped at 250 ms). C3's
`LoadLayout` is 155.C14.

#### 155.2i — Size 155.C5–155.C7 (READ-ONLY), then fix or schedule

Done: sizing recorded in the entries below.

#### 155.2j — Asynchronous copy (155.C7)

Scope and fix as in 155.C7. Tests: a slow reply completes on a later frame without blocking;
a late reply is not applied to the next copy; the selection is cleared only if unchanged; a
timeout shows a toast; `ExtractSelection` wakes the GUI.

Deviation (orchestrator ruling): instead of draining stale replies before a request with a
bounded channel that replaces or drops, the GUI counts outstanding `ExtractSelection` requests
and a reply completes the in-flight copy only when it is the last one outstanding. Replies
carry no request id, so draining cannot tell an older reply from a newer one and breaks when
two requests go out before a receive; an id would change `InputEvent` in
`freminal-terminal-emulator`. Keeping the count right means a reply is never dropped, so the
reply channel is unbounded and the PTY-side send never blocks; it is bounded in practice by
user-initiated copies.

Done: `CopyTracker` (`panes/copy_request.rs`) on `ViewState`; `show()` polls with `try_recv`
and wakes for the 2 s deadline; `CopyNotice` drives the "Copied" toast or a "Copy failed"
warning in the clipboard category; a new selection made while a copy is in flight is kept;
`ExtractSelection` wakes the GUI. Not unit-tested: `show()` and the toast routing in
`app_impl` (no harness calls `show()`); the tracker covers the decisions.

#### 155.2k — `echo_off` stored before the read is announced (155.C5a)

Scope: `freminal-terminal-emulator/src/io/pty.rs`, tests. What: the reader reads termios and
stores `echo_off` before `send_tx.send`, so the consumer (and the GUI frame it wakes) never
sees new bytes with the old echo state. Test: the flag is already updated when the `PtyRead`
arrives.

Done: termios read and `swap` moved ahead of the send (the channel gives the happens-before
edge, `Relaxed` kept); `echo_off_is_stored_before_the_read_is_announced` repeats a real-PTY
burst 30 times and failed 5/5 against the old order.

#### 155.2l — Test seam for the sync-update clock (155.C9)

Scope and fix as in 155.C9.

Done: `test-utils` feature on `freminal-terminal-emulator` exposing
`TerminalEmulator::backdate_time_driven_clocks` (cfg `test` or the feature; enabled only from
`freminal`'s dev-dependencies). Four `pty.rs` tests drive the real paths: a `NoRepaint` publish
after the sync timeout and after progress staleness each wake the GUI; the idle deadline equals
the remaining sync time and fires at once when expired. Release clippy without the feature and
`cargo machete` are clean.

#### 155.2m — Popup close, divider, bell clear and REC dot damage (155.C10–155.C13)

Scope: the GUI files those entries name, tests. What: the fixes they describe; the
`popup_and_geometry_damage_tests` characterisation tests are inverted to "the frame
presents", not deleted.

Done: `ChromeSignals` gains `popup_presence_changed` (C10, GLOBAL: the open-popup set as drawn,
diffed frame to frame), `bell_flash_cleared` (C12, BOUNDABLE-WITH-WORK presenting in full: the
in-flash frames are already full and the pane geometry lives only in `show()`) and
`recording_dot_changed` (C13, sampled as the menu bar drew it via the one `recording_dot()`);
`ChromeLayoutSample` records pane rects (C11, BOUNDABLE-WITH-WORK presenting in full: chrome
damage has no bounded form). The characterisation tests are inverted (the frame presents; the
next idle frame is `None`). Frame-profiling counters widened to eighteen.

**Benchmark gate (orchestrator ruling).** No bench covers the damage decision; Task 153 adds
one shared damage-decision group to `freminal/benches/render_loop_bench.rs` (no second bench
here). Before this branch merges, report "ready for capture" with that group (and any bench
that applies to the pointer-motion gate), with a base worktree mirroring the bench uncommitted
at fork point `46a0c1b7`; the 5% gate applies to 155's damage-decision changes.

**Why Task 153's `damage_decision` ids do not gate 155 (2026-12-06).** The group's seam
(`terminal/widget/damage_bench.rs`) times `build_bounded_damage`, `cursor_only_damage` and
`decide_frame_damage`. Task 155 changed none of them (`frame_damage.rs` is untouched; no 155
hunk falls inside `build_bounded_damage`; `cursor_only_damage` arrived with Task 153), so a
`46a0c1b7`-vs-head capture of those ids would measure Task 153's change, not 155's. 155's
per-frame decision work is elsewhere: `evaluate_frame_dirty_state` (background-image style,
D1), chrome staging (tab-bar / layout / popup / bell / REC samples, the snapshot diff and buffer
recycling: D2, C10–C13, R10) and the pointer-motion gate's hover term (155.2e). Orchestrator
ruling: add ids for those paths to the same `damage_decision` group through a hidden seam, and
mirror them in the base worktree against `46a0c1b7`'s real functions. The base has no layout,
popup, bell or REC samples, no buffer recycling and no hover term, so its mirror runs only what
it ran; that asymmetry is inherent, since those samples are the fixes.

**Capture (2026-12-06, 22:04:55Z–22:06:51Z).** Base mirror (`46a0c1b7` + uncommitted seam in
`freminal-155-base`) vs head `16b0287b`, same toolchain (head dev shell, Rust 1.100.1),
prebuilt binaries, interleaved base/head/base/head, `damage_decision` filter. Every side was
preceded by a quiet check (PSI `some avg10` 0.00, vmstat idle 93.8–97.0%); uptime, PSI and
vmstat logged before and after each side. Criterion mean, run 1 / run 2:

| ID                                        | Base (ns)     | Head (ns)       | Delta run 1 | Delta run 2 |
| ----------------------------------------- | ------------- | --------------- | ----------- | ----------- |
| `evaluate_dirty_steady_frame`             | 62.87 / 63.05 | 66.48 / 67.58   | +5.7%       | +7.2%       |
| `evaluate_dirty_image_style_change`       | 62.84 / 63.34 | 65.47 / 65.86   | +4.2%       | +4.0%       |
| `stage_chrome_steady_frame`               | 59.57 / 59.90 | 68.02 / 66.58   | +14.2%      | +11.1%      |
| `pointer_gate_move_within_content`        | 87.74 / 87.85 | 101.13 / 101.26 | +15.3%      | +15.3%      |
| `pointer_gate_move_into_fold_placeholder` | 88.77 / 87.87 | 100.61 / 100.80 | +13.3%      | +14.7%      |

Four of five gated ids exceed the 5% gate on both clean runs: a confirmed regression, so the
task stopped for the orchestrator's ruling. The head side of `evaluate_dirty_*` also contains
Task 153's `frame_dirty.rs` changes (merged at `dd0974ac`); the chrome and pointer ids are 155's
own (the fix samples and the hover term).

**Gate ruling and remediation (maintainer, 2026-12-06): options 2 and 3.** Option 2, three
shortcuts with no visible behaviour change:

- (a) `PaneHoverTargets` carries a `HoverSampling` flag set by `refresh`; a pane with no gutter
  strip, no fold placeholders and the default OSC 22 shape returns the plain-content sample
  without resolving (proved equal to the resolver).
- (b) Deviation (accepted): exact in-place comparison instead of change counters. The sampled
  fields are written from a dozen places, so counters could not be proven complete and a missed
  writer would under-report damage. `TabBarSample::still_shows` and `chrome_snapshot_unchanged`
  compare every live value against the previous snapshot without sampling or copying; a
  mismatch takes the old full path; the comparison destructures the snapshot without `..`, so a
  new field fails to compile until compared.
- (c) The background-image style is compared only when `BackgroundImagePresence::Configured`
  (set by `set_pending_bg_image`, its only writer). Deviation (accepted): a no-image pane whose
  configured style differs from the recorded one now reports unchanged; nothing on screen
  depends on it, and a test pins it.

The dirty seam's `DirtyFrameScenario` gained an explicit `image` input: the steady id measures
a pane without an image (the common case, and the only kind either base has), the style-change
id a configured image. Option 3: a second base mirror at `2b39f783` (the integration tip with
Task 153, in `freminal-155-base153`) carries the two `evaluate_dirty_*` ids, so the dirty
decision is also compared against a base that already has Task 153.

**Re-capture after the shortcuts (2026-12-06, 22:46:18Z–22:49:13Z).** Same method (head dev
shell, prebuilt binaries, interleaved base / base153 / head twice; quiet check before every side:
PSI `some avg10` 0.00–0.70, vmstat idle 96.0–96.4%; logs before and after each side). Head
`33962c17`. Criterion mean, run 1 / run 2:

| ID                                        | Base 46a0 (ns) | Base153 (ns)  | Head (ns)     | vs 46a0         | vs base153    |
| ----------------------------------------- | -------------- | ------------- | ------------- | --------------- | ------------- |
| `evaluate_dirty_steady_frame`             | 62.46 / 62.32  | 63.20 / 62.57 | 66.40 / 66.21 | +6.3% / +6.2%   | +5.1% / +5.8% |
| `evaluate_dirty_image_style_change`       | 62.62 / 63.13  | 62.93 / 62.91 | 64.97 / 64.48 | +3.8% / +2.1%   | +3.2% / +2.5% |
| `stage_chrome_steady_frame`               | 61.46 / 59.68  | —             | 32.90 / 33.58 | −46.5% / −43.7% | —             |
| `pointer_gate_move_within_content`        | 87.13 / 90.12  | —             | 99.01 / 99.19 | +13.6% / +10.1% | —             |
| `pointer_gate_move_into_fold_placeholder` | 88.14 / 90.41  | —             | 99.94 / 98.98 | +13.4% / +9.5%  | —             |

Chrome staging is now 44–47% faster than the base. Still over the gate on both runs for 155's
own reasons: `evaluate_dirty_steady_frame` against base153 (+5.1% / +5.8%; Task 153's own share is
the base153-vs-46a0 difference, about +1%) and both pointer-gate ids (+10–14%). The
within-content move runs before any placeholder is published, so the hover-sampling shortcut
applies there; the remaining cost is outside the sampling (the per-endpoint hover-target lookup
and the larger observation). The task stopped again for the orchestrator's ruling.

**Second trim (maintainer ruling: option 2, then re-measure).** Pointer check: one published
`pane_pointer` map holds each pane's report inputs and hover targets, so each endpoint does one
lookup instead of two (`PointerObservation` stays 64 bytes; its hover field was already a
2-byte `HoverSample`). Dirty decision: `BackgroundImagePresence` gains `Clearing` (a queued
clear is never `Absent`; `take_pending_bg_image` settles it after the paint callback consumes
it), so an `Absent` pane reads no pending flag and compares no style; a cache-based "presence
changed" rule was rejected because a skipped-draw frame can apply a load unobserved and leave a
later clear undetected. One existing test (`configuring_and_clearing_an_image_are_each_detected_
through_the_real_writer`) changed to follow the new `Clearing` state and consumption path; on
screen nothing changes.
Both accepted by the orchestrator (the three-state presence as more correct than a cache rule,
and that test's update as following the new state).

**Third capture, after the second trim (2026-12-06, 23:04:10Z–23:07:05Z).** Same method (quiet
check before every side: PSI `some avg10` 0.00, vmstat idle 94.2–96.2%). Head `107a92ac`.
Criterion mean, run 1 / run 2:

| ID                                        | Base 46a0 (ns) | Base153 (ns)  | Head (ns)     | vs 46a0         | vs base153      |
| ----------------------------------------- | -------------- | ------------- | ------------- | --------------- | --------------- |
| `evaluate_dirty_steady_frame`             | 62.79 / 62.25  | 62.54 / 62.58 | 71.43 / 71.73 | +13.8% / +15.2% | +14.2% / +14.6% |
| `evaluate_dirty_image_style_change`       | 62.68 / 62.17  | 62.19 / 62.15 | 70.30 / 70.79 | +12.2% / +13.9% | +13.0% / +13.9% |
| `stage_chrome_steady_frame`               | 58.94 / 59.48  | —             | 32.92 / 32.68 | −44.1% / −45.1% | —               |
| `pointer_gate_move_within_content`        | 90.52 / 91.91  | —             | 93.53 / 95.59 | +3.3% / +4.0%   | —               |
| `pointer_gate_move_into_fold_placeholder` | 90.77 / 91.61  | —             | 94.38 / 95.82 | +4.0% / +4.6%   | —               |

The pointer check is now inside the gate and chrome staging stays 44–45% faster. The dirty
decision got worse with the second trim (steady +5–6% before it, +14–15% now, both against
base153, whose numbers did not move), so the three-state presence change costs about 5 ns more
on every frame than the version it replaced. The task stopped again for the orchestrator's
ruling.

**Profile and hot-path restore (orchestrator ruling: option 1).** `perf stat` / `perf record`
of `evaluate_dirty_steady_frame` at `33962c17` vs `107a92ac` (same toolchain): about 12% more
retired instructions per iteration at similar IPC, with 25% of cycles in an out-of-line
`HashMap<u64, usize>::from_iter` called from `build_image_pixel_ptrs` via `image_pixels_changed`.
At `33962c17` that construction was inlined; the slightly larger function after the three-state
match lost the inlining, and the per-frame map build (a `HashMap` and `RandomState` even for an
empty image store, pre-existing code) became a real call. The tri-state logic itself is a few
instructions. Fix: `image_pixels_changed` compares the live images against the recorded map in
place (equal length, then every pointer equal), sharing one `selected_pixel_ptr` helper with
`build_image_pixel_ptrs`; the three-state presence and the skipped-draw clear fix stay. Note for
reading the next capture: this also removes a pre-existing per-frame allocation the bases still
pay.

**Fourth capture, dirty ids only (2026-12-06, 23:16:30Z–23:18:03Z).** Same method (quiet check
before every side: PSI `some avg10` 0.00–0.88, vmstat idle 95.8–96.6%; the one-minute load
average was 23.6 at the start and fell to 7.2). Head `f3da7eb1`. Criterion mean, run 1 / run 2:

| ID                                  | Base 46a0 (ns) | Base153 (ns)  | Head (ns)     | vs 46a0       | vs base153    |
| ----------------------------------- | -------------- | ------------- | ------------- | ------------- | ------------- |
| `evaluate_dirty_steady_frame`       | 61.50 / 62.22  | 62.96 / 61.76 | 64.35 / 63.73 | +4.6% / +2.4% | +2.2% / +3.2% |
| `evaluate_dirty_image_style_change` | 62.41 / 62.45  | 62.82 / 62.04 | 63.12 / 62.93 | +1.1% / +0.8% | +0.5% / +1.4% |

With the third capture's pointer-check (+3–5%) and chrome-staging (−44–45%) results, every
gated id is now inside the 5% gate. The benchmark gate is closed.

**Cleanup entries (Task 155).**

- **155.C1** — Settings preview diff dropped. Surface: 155.1 audit. When a Delete Layout,
  Test Notification or Test Paste click returns early from `show_standalone`
  (`settings.rs:625-635`), that frame's draft change is never previewed (`preview_before` is
  recomputed next frame). Fix: compute and return the preview diff on every path. Verify: a
  test where an edit and one of those clicks land in the same frame previews the edit.
  Scheduled: 155.2h. Fixed in 155.2h (`7079dfdb`).
- **155.C2** — OS theme detection reads `visuals.dark_mode` (AI:1704), which freminal itself
  overwrites from the palette (`chrome_style.rs:276`). Fix: read the OS theme from egui's
  system-theme input, not from visuals freminal wrote. Verify: a unit test that a palette-set
  `dark_mode` does not register as an OS change. Scheduled: 155.2h. Fixed in 155.2h (`7079dfdb`).
- **155.C3** — User-bound `SelectAll`, `ToggleMenuBar` and `LoadLayout` keys fall into the
  "unexpected deferred" no-op arm (`actions.rs:714-727`). Fix: dispatch them as their menu
  entries do. Verify: each bound key changes state. Scheduled: 155.2h. Fixed in 155.2h (`7079dfdb`) for `SelectAll` and `ToggleMenuBar`; `LoadLayout` is 155.C14.
- **155.C4** — Toast settled poll (250 ms, `toast/mod.rs:1237`) is slower than the 400 ms exit
  fade and 200 ms hover hold, so a fade can start in a step. Fix: wake at the next fade or
  hold boundary instead of a fixed poll. Verify: a test of the returned delay at a fade
  boundary; idle frame count unchanged. Scheduled: 155.2h. Fixed in 155.2h (`7079dfdb`).
- **155.C5** — `echo_off` atomic stored by the PTY reader after `send_tx.send`
  (`freminal-terminal-emulator/src/io/pty.rs:1064`, `1103`). Sized in 155.2i: (a) the store
  comes after the send, so a frame can see new bytes with the old echo state; fix by reading
  termios and storing before the send (S, `io/pty.rs` only, emulator crate); (b) a
  `tcsetattr` with no following output (sudo/ssh restoring echo before a silent command) is
  not seen until the next read, leaving the lock icon and hidden cursor; detecting it needs a
  timed poll in the reader while echo is off (M, `io/pty.rs`, vendored `portable-pty`,
  `gui/pty.rs`, Unix only). Scheduled (orchestrator ruling): (a) 155.2k; (b)
  `FUTURE_PLANS.md` B.18, triggered by a user report of a wrong echo state that persists
  until the next output. (a) fixed in 155.2k (`15e41cea`).
- **155.C6** — GUI-frame-only drains stall when the platform withholds `RedrawRequested`.
  Sized in 155.2i: confirmed on Wayland only (winit 0.30 withholds `RedrawRequested` while a
  frame callback is outstanding, and compositors send none to hidden surfaces; X11 and macOS
  do not withhold; Windows unverified). Casualties: XTWINOPS/title/OSC 52/OSC 99 replies,
  command-finished notifications and dead-pane closing in a minimized window. Fix: a
  windowing watchdog calling a new `App` hook that runs the frame-independent part of the
  drain outside a frame (L: `freminal-windowing` `event_loop.rs` and `App` trait,
  `frame_drain.rs`, `rendering.rs`, `app_impl.rs`). Scheduled: Task 157 (v0.13.1).
  Fixed in Task 157 (`71c2fa8d`, `c00e9dc1`).
- **155.C7** — The GUI blocks up to 100 ms on `clipboard_rx.recv_timeout` (W:1176, 1222,
  3349). Sized in 155.2i: on timeout the copy fails silently and the late reply stays in the
  channel, so the next copy pastes the previous selection's text; two requests without a
  receive also block the PTY thread in `clipboard_tx.send`. Fix: asynchronous copy (one in
  flight, completed on a later frame by `try_recv`, stale replies drained before a request,
  timeout toast, `ExtractSelection` waking the GUI, non-blocking PTY-side send). Contained in
  the GUI crate (W, `panes/mod.rs`, `actions.rs`, `terminal/input.rs`, `gui/pty.rs`).
  Scheduled: 155.2j. Fixed in 155.2j (`aad920a2`).
- **155.C8** — PTY output in a background tab wakes the GUI and runs a frame that presents
  nothing (`FrameDamage::None`). Scheduled: Task 156 (input to 156.3 / 156.4).
- **155.C9** — No test drives the real sync-resume wake path. Surface: 155.2f (`0a460a2c`).
  The ?2026 clock (`dont_draw_entered_at`) is private to `TerminalEmulator`, so the `pty.rs`
  tests cover the wake decision only through pure helpers (`effective_repaint_request`,
  `idle_wake_delay`). Impact: a regression in how `publish_snapshot` / the idle arm call those
  helpers would go unnoticed. Fix: a `test-utils` feature on `freminal-terminal-emulator`
  exposing a test-only method that backdates the sync-update clock (and the progress clock),
  enabled only from `freminal`'s dev-dependencies; production builds and the GUI keep their
  read-only access. Then `pty.rs` tests: a `NoRepaint` publish after the backdated timeout
  returns `Requested` and stores a snapshot with drawing resumed; the idle deadline chosen for
  a running ?2026 equals the remaining time. Files: `freminal-terminal-emulator/Cargo.toml`,
  `interface.rs`, `freminal/Cargo.toml` (dev-dependency feature), `freminal/src/gui/pty.rs`
  tests. Scheduled (orchestrator ruling): 155.2l, after 155.2g, following the `test-utils`
  precedent in `freminal-common` / `freminal-notify`. Fixed in 155.2l.
- **155.C10** — Closing a popup is not damaged. Surface: 155.2g (`popup_and_geometry_damage_tests`).
  Closing the terminal context menu, the command-history palette, a menu-bar dropdown or the
  tab rename editor leaves the next frame at `FrameDamage::None`, because "overlay open" is
  read as a level after the close and these are not in `DismissiblePresence`. Confirmed at the
  decision level, not by pixels (the pixel harnesses cannot drive egui chrome from `update()`).
  Fix: a closed-popup transition (the overlays' presence sampled before and after, like
  `DismissiblePresence`), GLOBAL as chrome overlays are today. Verify: invert the
  characterisation tests to "the closing frame presents". Scheduled (orchestrator ruling): 155.2m. Fixed in 155.2m.
- **155.C11** — A pane divider moved by keyboard resize is not damaged when the PTY grid does
  not change (same pane ids, zoom and bars). Decision-level confirmed. Fix: pane rects in
  `ChromeLayoutSample`. Verify: inverted characterisation test. Scheduled (orchestrator ruling): 155.2m. Fixed in 155.2m.
- **155.C12** — The bell flash's clear frame is not forced to present: `bell_since` is cleared
  before `stage_frame_damage` reads it, so a tint of at most about 6/255 can remain.
  Decision-level confirmed. Fix: a "bell cleared this frame" damage edge. Verify: inverted
  characterisation test. Scheduled (orchestrator ruling): 155.2m. Fixed in 155.2m.
- **155.C13** — The menu-bar REC dot has no chrome signal, so a keyboard toggle with the
  recording toast disabled can leave it stale. Code-read only (no test: recording state is not
  a chrome-signal input and a recording handle cannot be built in a unit test). Fix: recording
  state as a chrome-signal input. Verify: a chrome-signal test with the new input. Scheduled
  (orchestrator ruling): 155.2m. Fixed in 155.2m.
- **155.C14** — A user-bound `load_layout` key does nothing. Surface: 155.2h. `KeyAction::LoadLayout`
  is documented as opening a Load Layout dialog that does not exist; the Layouts menu loads a
  named layout from `discovered_layouts`, so a bare key has no defined meaning. Scheduled
  (orchestrator ruling): the layout picker, Task 83 (Command Palette, v0.14.0; recorded in
  `PLAN_VERSION_140.md`). In this task `config_example.toml` and the action's doc comment say
  the key currently has no effect. `ToggleMenuBar` is session-only (not written to
  `config.toml`; maintainer decision 2026-12-06), as its doc comment and `config_example.toml`
  say; the final review (R2) found Settings Apply could still save it, fixed with a session
  override outside `Config` (`menu_bar_visibility.rs`).
- **155.C15** — Settings Apply lost when a Delete Layout / Test Notification / Test Paste click
  lands in the same frame. Pre-existing at `46a0c1b7` (`show` / `show_standalone` drained the
  clicks before the Apply handling, so the frame returned the click and the running app never
  adopted the saved config). Surface: final review, run 3. Fixed in the review fixes:
  `Applied` wins; the click is delivered next frame when the session stays open and dropped
  explicitly when OK closes it.

**Final review (adversarial, whole branch `5c8c491b..4427ed40`) and dispositions.**

| ID  | Severity   | Finding                                                                                   | Disposition                                                                                                                                   |
| --- | ---------- | ----------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| R1  | blocking   | `cargo xtask check-docs` failed: private intra-doc links on `show`                        | Fixed (`9655bb01`)                                                                                                                            |
| R2  | should-fix | Settings Apply saved the session-only `ToggleMenuBar` value to `config.toml`              | Fixed: session override outside `Config` (run 3)                                                                                              |
| R3  | should-fix | `RepaintSchedule` merged chains of close deadlines, delaying the first without bound      | Fixed: groups anchored on their first member (`bd774f1c`)                                                                                     |
| R4  | should-fix | Shader hot-reload hand-off made every other window compile twice                          | Fixed: the receiving window's mtime is recorded (`bd774f1c`)                                                                                  |
| R5  | should-fix | Repaint delivery (`flush_follow_up_frame`, `wake_toast_displays`) untested                | Fixed: `RepaintSink` with a recorder; the `update()` call sites themselves need a frame harness (not built)                                   |
| R6  | nit        | Two copy outcomes in one frame raised only "Copy failed"                                  | Fixed: per-pane outcomes, one toast each (`9655bb01`)                                                                                         |
| R7  | nit        | Edit-menu Copy compared against the selection read when the pane was next shown           | Fixed: selection recorded at send time (`9655bb01`)                                                                                           |
| R8  | nit        | Copies polled only when their pane was drawn                                              | Fixed: every pane polled each frame; a fully hidden window is Task 157's boundary (`9655bb01`)                                                |
| R9  | nit        | Every toast change wakes every window                                                     | Not a defect: every window draws every toast (a pane-anchored one falls back to window-centred); documented and pinned by a test (`bd774f1c`) |
| R10 | nit        | New per-frame `String`/`Vec` allocations in the chrome samples                            | Fixed: in-place comparison and recycled snapshot buffers (`bd774f1c`, `24109279`)                                                             |
| R11 | nit        | No cap on Ctrl + wheel zoom steps                                                         | Fixed: 10 steps per event (`9655bb01`)                                                                                                        |
| R12 | nit        | A held-back Settings click could be lost silently on close                                | Fixed: dropped explicitly on close (run 3)                                                                                                    |
| R13 | nit        | `request_at_or_after` allocated per call; `InputSinceFrame` extra-frame case undocumented | Fixed: in-place merge; doc sentence (`bd774f1c`)                                                                                              |
| R14 | nit        | Plan bookkeeping (Fixed-in notes, C13 schedule text, benchmark gate)                      | Fixed here; benchmark gate open until the capture                                                                                             |
| R15 | nit        | `config_example.toml` omitted where Ctrl + wheel does nothing                             | Fixed (`9655bb01`)                                                                                                                            |
| R16 | nit        | `echo_off` tests left `sleep` children running                                            | Fixed: every child-spawning test kills, reaps and checks the pid is gone (`bd774f1c`, `24109279`)                                             |

## Task 156 — Steady-load CPU: diagnose, then fix

**Goal.** Find and remove the CPU freminal spends, compared with Ghostty and WezTerm, on
steady workloads such as a full-screen app refreshing itself (btop). On the maintainer's
laptop, btop's eyeball CPU use in freminal is about 0.3% where Ghostty and WezTerm read 0.0%;
on this machine (a Ryzen 9950X) all three read 0.0%. Task 125's matched comparison found
freminal at or below both peers on its workloads, so this task looks for what those workloads
did not show.

**Hypotheses (maintainer, 2026-12-06), all CPU work before the GPU.**

- (a) The ANSI parser is slow on some workloads.
- (b) Buffer operations (inserting and moving data) are slow.
- (c) Deciding damage is slow, or too much of the frame is rebuilt on the CPU.

Two more to measure: (d) egui's per-frame cost (chrome layout runs every frame, even when
only cells changed); (e) frame and wakeup count (how many frames freminal draws and how
often its threads wake per application update, compared with the peers). The GPU side is not
presumed innocent, but it is not the first suspect.

**Damage rects (maintainer question, 2026-12-06).** A pane's damage is a list of rects
(`PaneFrameDamage::Region(Vec<PaneDamageRect>)`), but `freminal-windowing` collapses a frame's
rects into one bounding box (`PresentRegion::Region(DamageRect)`) before the scissored clear,
draw and present. Two damaged cells far apart therefore repaint everything between them on
the GPU. Whether CPU-side vertex rebuild follows the rows or the box is unverified. Presenting
several rects (one scissored pass per rect, or drawing only damaged instances, plus
`swap_buffers_with_damage` with a rect list) is measured here, not assumed.

**Committed fix candidate (maintainer ruling, 2026-12-06, from 134.C36).** On a shaping-cache
hit, `ShapingCache::shape_visible` still hashes every character of every visible line to find
the cached run, so a hit costs per character. Skip re-hashing a line whose content cannot have
changed (its row content epoch, or pointer identity of the shared row data, is unchanged), so a
hit costs per line. Profiled at an estimated 80–90% of `shape_visible_cache_hit`. It adds an
input to `shape_visible`, so it is designed in Phase 2, but it is on the Phase 2 list whatever
Phase 1 finds; 156.3 measures its share on the steady workloads.

### Phase 1 subtasks (Task 156)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Branch
`task-156/steady-load-cpu`. Phase 1 changes no production behaviour.

#### 156.1 — Steady-workload fixtures

Scope: `assets/profiling/parity/` (workloads, driver, summariser and its tests) and
`Documents/PROFILING.md`.

What: add steady full-screen workloads (btop at its default refresh, `htop`, `watch -n 0.5`
over a changing command, a spinner, a status line redrawing one cell) to the matched runner,
recording for each terminal CPU per second (user and system), frames drawn per second, and
wakeups per second.

#### 156.2 — The laptop capture command

Scope: a script under `assets/profiling/parity/` and its documentation.

What: one command the maintainer runs on the laptop that runs 156.1's workloads in freminal,
Ghostty and WezTerm and writes one result file to send back, including the CPU model,
frequency governor and kernel. It must run without the development worktree's build cache
(it builds or fetches pinned binaries itself).

#### 156.3 — Where freminal's CPU goes

Scope: profiling only (`perf`, the `frame-profiling` feature, the counter shim), plus new
benches where a hot path has none (`freminal-bench-table`).

What: for each steady workload, per-thread and per-phase CPU: parser, buffer, snapshot build,
damage decision, vertex rebuild, egui, GL submission and idle wakeups; frames and wakeups per
application update; the same at a pinned low CPU frequency, to bring laptop-scale costs within
reach on this machine. Compare against the peers' frame and wakeup counts.

#### 156.4 — Damage extent and present cost

Scope: profiling and the `gl-pixel` / call-recording harnesses.

What: for the steady workloads, how much of each frame is rebuilt on the CPU and how much is
cleared and drawn on the GPU, against the cells that actually changed; the cost of the
bounding-box collapse; an estimate (prototype on a throwaway branch only) of multi-rect
present.

Input from Task 155 (155.C8): PTY output in a background tab wakes the GUI at 16 ms and runs
a whole frame whose damage is `FrameDamage::None`. Count these wakes and their cost in 156.3
and include them in 156.4's frames-versus-changed-cells account.

#### 156.5 — Findings and fix proposal

Scope: this plan document.

What: a ranked list of causes with measured shares, laptop results included, and a proposed
Phase 2 fix list with estimated gains and risks. Stop: the maintainer rules on the fix list,
then Phase 2 is decomposed.

Carried into Phase 2 from Task 158 (include when Phase 2 is decomposed): 158.C3 (hidden tabs with
their own font zoom are not pre-sized) and 158.C8 (hidden-tab sizing allocates per frame).

## Task 157 — Replies are sent while a window is hidden (155.C6)

**Goal.** A program waiting for a reply from freminal (a terminal query answer, or anything
else the GUI side writes back to the PTY) gets it while freminal's window is hidden, minimised
or on another workspace. Added to v0.13.1 on 2026-12-06 (maintainer decision), from the Task
155 audit, entry 155.C6.

**Finding (155.C6, see that entry for the sizing).** Part of the per-window drain that sends
replies runs only inside a frame. On Wayland a hidden (occluded) window receives no redraws,
so a program waiting on such a reply hangs until the window is shown again. X11 and macOS keep
delivering redraws; Windows is unverified.

**Approach (from the 155.C6 sizing; decided at decomposition).** A windowing-side watchdog
that keeps an occluded window's non-frame work running, and a new `App` hook so the part of the
drain that needs no frame runs without one. `freminal-architecture` applies (windowing must not
grow GUI policy), and so do `freminal-reply-path` (reply ordering, the bounded queue) and
`freminal-windows-crosscheck`.

**Placement.** After Task 155 merges, because 155.2a reworks the windowing scheduler this task
builds on. Lane C, after 154. Decomposed when it starts, against the code 155 leaves. Needs a
Wayland reproduction first (this machine runs Hyprland); the first subtask writes it as a test
where the windowing layer allows, and as a recorded manual procedure otherwise.

### Decomposition (2026-12-07, against `117cd0df`)

Branch `task-157/hidden-window-replies`, cut from `v0.13.1-conformance` at `117cd0df`.

**Recon.** References are to `117cd0df`.

- Every GUI wake from a PTY thread (`gui/pty.rs` `post_event`) goes `RepaintProxy` ->
  `UserEvent::RequestRepaint[After]` -> `RepaintSchedule::request_next_frame` ->
  `about_to_wait` `take_due` -> `window.request_redraw()` (`event_loop.rs` 1452-1511). On
  Wayland winit 0.30 then withholds `RedrawRequested` until the compositor's frame callback,
  which a hidden surface never gets (155.C6). User events and `about_to_wait` keep running:
  only the frame is withheld. Nothing in the windowing layer notices.
- The frame-only work that answers or affects the child (all inside `App::update`,
  `app_impl.rs`):
  - `drain_command_finished_events` (2038): already egui-free except window focus, read from
    `ctx.input(|i| i.focused)`.
  - `process_dead_panes` (2059): egui-free; its `CloseWindow` outcome closes through
    `ctx.send_viewport_cmd(ViewportCommand::Close)`, which the event loop routes through
    `on_close_requested` (1426-1439).
  - `drain_window_manipulation_commands` (2363, `frame_drain.rs` 447) ->
    `rendering::handle_window_manipulation` (`rendering.rs` 513), taking `&egui::Ui`. It
    reads viewport facts (minimized, outer and inner rect, content rect, available size,
    pixels per point, native pixels per point, monitor size, viewport title, fullscreen) and
    produces egui side effects (`send_viewport_cmd` for move/resize/minimize/maximize/
    fullscreen/title/user attention, `ctx.copy_text` for OSC 52). The replies themselves
    (`send_gui_reply`) and the GUI-state writes (tab title, title stack, bell flag,
    notification/OSC 99/OSC 52 collections) need no frame. `QueryClipboard` reads `arboard`
    directly.
  - `route_window_manipulation_events` (4858) and `wake_for_osc99_pending_work` take `&self` /
    the follow-up request only: frame-free.
- `WindowHandle` already has `set_title`, `set_minimized`, `close_window`, `request_repaint`,
  `window_geometry` (size and position from winit events). `close_window` skips
  `on_close_requested`. The windowing layer does not track focus (only `Focused(false)` for
  the drag latch) or minimized state.
- X11 and macOS deliver redraws to hidden windows (155.2i), so a frame-withheld detector that
  only fires when a requested redraw does not arrive costs them nothing. Windows is unverified;
  the same detector covers it if it withholds.
- No benchmark covers the window-command drain or the event-loop wake path.

**Design (subject to the decisions below).**

1. Windowing: a per-window `FrameWatchdog` (new module `freminal-windowing/src/frame_watchdog.rs`,
   pure, unit-tested). Armed with a deadline `now + W` whenever the loop asks winit for a
   redraw and no deadline is armed; cleared by every `RedrawRequested`. When the deadline
   passes with no frame (checked in `about_to_wait`, folded into `earliest_deadline` so
   `WaitUntil` wakes for it), the loop calls a new `App::on_frame_withheld(window_id, &handle)`
   (default: nothing), disarms, and processes the queued `WindowOp`s. It re-arms only on the
   next redraw request, so it fires at most once per W per window and only while wakes keep
   arriving without frames. It knows nothing about replies: it reports a windowing fact.
2. GUI: `handle_window_manipulation` takes a `ViewportFacts` value and a `ViewportEffects` sink
   instead of `&egui::Ui`. In a frame the facts are read from the `Ui` (as now), cached on
   `PerWindowState`, and the effects applied to `ctx` right after the drain (same order, same
   frame as now: no behaviour change). Outside a frame the facts come from that cache (with
   live focus and minimized, decision D4), the replies and GUI-state writes happen at once, and
   the effects queue on `PerWindowState` and are applied at the start of the next frame, before
   that frame's own drain, in arrival order.
3. GUI: `on_frame_withheld` runs the command-finished drain, the dead-pane poll, the
   window-command drain and the routing, with the window's last-frame facts.

**Rulings (maintainer, 2026-12-07): all as recommended.** D1 (a) W = 50 ms. D2 (a) replies
and GUI state at once, egui side effects queued in arrival order for the next frame. D3 (a)
new `WindowHandle::request_close`, routed through `on_close_requested`. D4 (a) the windowing
layer tracks focus and minimized state where the platform can tell. D5 accepted: Windows is
compile-checked only, its runtime behaviour unverified.

**Hidden-pane sizing (Task 158) outside a frame (orchestrator ruling).** `HiddenSizing::frame`
needs the frame's layout (central rect, cell metrics, font size) to compute targets, and a
window that gets no frames shows nothing whose size could be stale, so retargeting and new
dispatches wait for the next frame: that is fine. One part is not: the resize batch is shared
by every window (`other_windows_in_flight`, `app_impl.rs` 3462), and an in-flight resize is
released only by its own window's frame (`complete_in_flight`, including the timeout). A
window hidden with resizes in flight therefore holds batch slots until it is shown, stalling
hidden-pane sizing in the visible windows. The frameless pass releases finished and timed-out
in-flight resizes (a `HiddenSizing` method wrapping `complete_in_flight`; no retarget, no
dispatch). Added to 157.4.

**Decisions (as presented, ruled above).**

- **D1 — watchdog interval W.** (a) 50 ms; (b) 100 ms; (c) 250 ms. Latency of a reply from a
  hidden window is W plus the PTY round trip; cost is one hook call per W per hidden window
  while it receives wakes (a `try_recv` per pane when idle). Recommendation: (a) 50 ms, three
  frame periods: comfortably above a normal redraw delay on X11/macOS (so it does not fire
  for a frame that is merely slow, and firing early is harmless anyway), and well below the
  100 ms+ timeouts applications give terminal queries.
- **D2 — effects that need egui, outside a frame.** (a) Answer replies and apply GUI state at
  once, queue egui effects (viewport commands, OSC 52 write, title, user attention) for the
  next frame, in order. A query after a side effect sees the pre-effect state, exactly as it
  does inside a frame today (egui applies viewport commands after the frame). (b) Stop a
  pane's drain at its first command that needs egui and hold it until a frame. Strict order,
  but shells set the title on every prompt, so most replies would stay stuck behind a title
  and (b) fixes little. (c) Call `ctx.send_viewport_cmd` / `copy_text` on the egui context
  outside a pass; relies on undocumented egui behaviour (`freminal-egui-upgrade`). Rejected.
  Recommendation: (a).
- **D3 — last dead pane outside a frame.** (a) A new `WindowHandle::request_close(id)` routed
  through `App::on_close_requested` (as `ViewportCommand::Close` is), so auto-save and the
  close guards run; (b) defer the close to the next frame (the window stays open, hidden, with
  an exited shell until shown; one of the 155.C6 casualties stays). Recommendation: (a), a
  generic windowing operation.
- **D4 — window focus and minimized outside a frame.** The last frame's values are stale
  exactly when it matters: a window moved to another workspace lost focus with no frame to see
  it, so a command-finished notification routed `system_when_unfocused`, and the OSC 99 `o=`
  check, would treat it as focused and show an in-window toast nobody sees. (a) The windowing
  layer tracks `Focused(bool)` and samples `window.is_minimized()` (None where the platform
  cannot tell, Wayland included) and exposes both through `WindowGeometry` as named enums;
  the frameless pass uses them, falling back to the cached values. (b) Use the last frame's
  values. Recommendation: (a): facts, not policy, and it makes the routing right.
- **D5 — platforms.** No per-platform code: the watchdog fires only when a requested frame
  does not come, wherever that happens. `cargo xtask check-windows` covers the compile.
  Recommendation: accept; no Windows runtime verification in this task (none available).

**Subtasks.** One implementer at a time, one commit each.

#### 157.1 — Reproduction (manual procedure, recorded here)

Scope: this plan document. What: the manual Wayland procedure below, run by the maintainer
on the "before" build (expected: hangs) and the "after" build (expected: replies within about
50 ms). The withheld `RedrawRequested` is winit behaviour on a real compositor and cannot be
driven headless; the automated tests are the watchdog type (157.2) and the frameless hook
driven without any egui frame (157.4). Done when the procedure is recorded.

Procedure (Hyprland; any Wayland compositor that withholds frame callbacks from hidden
surfaces). Builds:

- **before**: integration branch `v0.13.1-conformance` at `117cd0df` (the commit this task's
  branch was cut from);
- **after**: `task-157/hidden-window-replies` at its head once the final-review fixes are
  committed (157.4 is `c00e9dc1`; the review fixes refine the pre-first-frame and title
  behaviour that checks A and B exercise, so use the head, not `c00e9dc1`).

Steps, once per build:

1. Check out the build in its own worktree and build it:
   `nix develop --command cargo build --release`. Run `target/release/freminal` from a Hyprland
   session, natively on Wayland (`WAYLAND_DISPLAY` set; confirm with
   `hyprctl clients | grep -A3 freminal` that `xwayland: 0`).
2. In `config.toml` set `[security] allow_clipboard_read = true` (for check C only), and copy
   some text to the clipboard first.
3. **A — window reports.** In freminal's shell paste and run (bash, so it also works from zsh):

   ```bash
   bash -c 'sleep 5; : > /tmp/157-a.txt; for q in "\e[21t" "\e[11t" "\e[14t"; do
     printf "$q" > /dev/tty
     if IFS= read -rs -t 3 -N 1 c < /dev/tty; then IFS= read -rs -t 0.3 -d "" r < /dev/tty
       echo "ok $q" >> /tmp/157-a.txt
     else echo "TIMEOUT $q" >> /tmp/157-a.txt; fi
   done'
   ```

   Within the 5 s run, from another terminal, `hyprctl dispatch movetoworkspacesilent 9`
   (an empty workspace) with freminal focused, or minimise it to the special workspace. Wait
   15 s, bring the window back, `cat /tmp/157-a.txt`. Only the arrival of the first reply
   byte within 3 s is judged; the rest is swallowed.
4. **B — the same with a title change first** (shells set one at every prompt): prefix the
   loop body with `printf '\e]2;hidden-%s\a' "$q";`. After the window is shown again its
   title is the last one set.
5. **C — clipboard read:** as A with the single query `'\e]52;c;?\a'`.
6. **D — exit while hidden:** open a second tab, run `sleep 5; exit` in it, switch back to the
   first tab, hide the window as in A, wait 15 s, show it: the second tab is gone. Then with a
   single tab, `sleep 5; exit` and hide: the window is gone while hidden (check with
   `hyprctl clients`), and session auto-save ran (if enabled).
7. **E — command-finished notification** (shell integration on; `[notifications]`
   `enabled = true`, `command_finished_threshold_secs = 1.0`,
   `routing_command_finished = "system_when_unfocused"`): run `sleep 8`, then hide the window
   as in A: a desktop notification appears while it is hidden.

Expected: on **before**, A, B and C print `TIMEOUT` (and the late replies appear as typed
input when the window is shown), D closes only when shown, E shows nothing until shown. On
**after**, A, B and C print `ok` for every query, D closes while hidden, E notifies while
hidden. Control: on X11 (`WAYLAND_DISPLAY= target/release/freminal`, running under
Xwayland) both builds pass every check.

#### 157.2 — Windowing: frame watchdog, `on_frame_withheld`, live focus and minimized, `request_close`

Scope: `freminal-windowing/src/{frame_watchdog.rs (new), event_loop.rs, lib.rs}`, tests.
What: design 1 with W from D1; every `window.request_redraw()` call site arms the watchdog
through one helper; `WindowGeometry` gains focus and minimized state (D4) as named enums;
`WindowHandle::request_close` (D3) routed through `on_close_requested`. Tests: the watchdog
arms on request, ignores a second request while armed, clears on a frame, fires once at the
deadline and not again until re-armed, and contributes its deadline; focus tracking and
`request_close` routing where the loop allows (pure helpers otherwise). Prohibitions: no GUI
types or reply knowledge in the windowing crate. Verification: workspace test, clippy,
`check-windows`. Hot path: the wake path gains one `Option` check per redraw request and one
per `earliest_deadline` window; no benchmark can drive the winit loop, so the watchdog type's
operations are the measured unit only if the reviewer asks (recorded, not gated).

#### 157.3 — Benchmark: window-command drain (before the refactor)

Scope: `freminal/benches/render_loop_bench.rs`, the `window_bench` seam in `app_impl.rs`
(if it needs a fixture), `.opencode/skills/freminal-bench-table/SKILL.md`. What: a
`damage_decision` ID `drain_window_commands_steady` (one frame's drain over a 4x4 tab/pane
window with empty channels) and `drain_window_commands_reports` (16 queued reports). Baseline
captured at the orchestrator's GO only.

Done: `DrainFixture` (`window_bench.rs`; `drain_frame(window_id, queued_per_pane)` times only
the drain call inside an egui pass; the id is passed in because `WindowId::for_test` exists
only with `test-utils`), IDs `drain_window_commands_steady` / `drain_window_commands_reports`
in `damage_decision`, catalog row. Found: 157.C1.

Baseline (2026-12-07, at `9b1b8042`, release bench profile, quiet machine: CPU PSI some
avg10 0.00 and vmstat idle 96-97% before and after each run; criterion 10 samples, 2 s):

| ID                              | Run 1 (`before_157_drain`) | Run 2 (`before_157_drain_r2`) |
| ------------------------------- | -------------------------- | ----------------------------- |
| `drain_window_commands_steady`  | 282.41 ns                  | 283.84 ns                     |
| `drain_window_commands_reports` | 1.4777 µs                  | 1.4825 µs                     |

#### 157.4 — GUI: `ViewportFacts` / `ViewportEffects` and the frameless pass

Scope: `freminal/src/gui/{rendering.rs, frame_drain.rs, app_impl.rs, window.rs,
hidden_sizing.rs}` (and a new `gui/viewport_effects.rs` if the types need a home), tests. What:
design 2 and 3, D2(a), the dead-pane close via `request_close`, the hidden-sizing in-flight
release (ruling above; test: a hidden window's finished in-flight resize frees its batch slot
without a frame); `App::on_frame_withheld` implemented; the frame path
unchanged in behaviour (existing tests unchanged). Tests, all without an egui frame: a queued
`ReportTitle`, `ReportWindowSizeInPixels`, `ReportWindowState` and `QueryClipboard` are
answered by the hook; a `SetTitleBarText` updates the tab title at once and its viewport
effect is applied by the next frame, ahead of that frame's own drain; effects keep arrival
order; a dead last pane requests a close; a command-finished event routes as unfocused when
the windowing layer says unfocused; the reply bound is unchanged (replies still go through
`send_gui_reply`). After-capture of 157.3 at GO; 5% gate.

Done (`c00e9dc1`, the "after" build for 157.1; the final-review fixes refine it):
`viewport_effects.rs` (`ViewportFacts`, read once per frame under one egui lock by
`refresh_from_ui` into the window's remembered facts; `ViewportEffect`; `PendingViewportEffects`,
capped at 256, a full queue drops the oldest effect the new one overrides, else the oldest);
`handle_window_manipulation` and `drain_window_manipulation_commands` take facts and an effects
sink; one frame-path function `drain_frame_window_commands` used by `update()` and the bench;
`FreminalGui::on_frame_withheld` over the testable `run_frameless_pass` (command-finished drain
with the windowing layer's focus, dead-pane poll closing through `request_close`, the
window-command drain from the last frame's facts, routing, `HiddenSizing::release_finished`);
the pass never requests a repaint of its own window (owed frames wait in `FollowUpFrame`).
`layout_ops.rs` builds its window through the new `new_per_window_state_with_tabs` (pure dedup;
the added fields pushed it over clippy's line limit). Out-of-frame logging of missing facts is
debug, not error.

Benchmark gate (2026-12-07, quiet: CPU PSI some avg10 ≤ 0.03, vmstat idle 93-96%, before and
after each run; against `before_157_drain`):

| ID                              | Baseline  | First after (failed) | Final run 1 | Final run 2 |
| ------------------------------- | --------- | -------------------- | ----------- | ----------- |
| `drain_window_commands_steady`  | 282.41 ns | 533.51 ns (+88.8%)   | 209.50 ns   | 207.77 ns   |
| `drain_window_commands_reports` | 1.4777 µs | 1.0940 µs (−25.8%)   | 1.0804 µs   | 1.0782 µs   |

Final: steady −25.4% / −26.2%, reports −26.9% / −26.9%. Attribution of the first after-run's
+230 ns (perf, base exported from `9b1b8042`, separate target dirs, frame-pointer and plain
builds, instruction/cycle/L1d/branch sampling normalised to `try_recv`, which does identical
work on both sides): the facts read was already cheaper than the two egui reads it replaced, and
applying queued effects was negligible. The cost was in `handle_window_manipulation`'s empty
path (17x the instructions per pane): with `facts` a plain immutable reference, LLVM hoisted the
reply arithmetic that depends only on it (window-size conversions, two rounding calls, a SIMD
clamp) ahead of the drain loop, so it ran for every pane on every pass with an empty channel;
in the old code those values came from opaque egui calls inside the arms. Fix: return before
the loop when `window_cmd_rx.is_empty()` (also cheaper than an empty `try_recv`); a command
arriving after the check is drained by the next pass (test
`a_command_arriving_after_an_empty_pass_is_drained_by_the_next_pass`). The earlier
single-lock, in-place facts refresh is kept (slightly cheaper, not the cause).

#### 157.5 — Docs and the manual check

Scope: `Documents/DESIGN_DECISIONS.md` (a short "frames withheld from hidden windows" entry),
`freminal-windowing` crate docs for the hook, this plan. Then the maintainer runs 157.1 after.

Done: `DESIGN_DECISIONS.md` "Frames withheld from hidden windows (Task 157)" (under the
`freminal-windowing` crate section), the windowing crate doc names the hook, 155.C6 marked
fixed. The maintainer's run of the 157.1 procedure on the after build is outstanding (157.C2).

#### Cleanup entries

- **157.C1** (nit) — `window_bench.rs`'s new `tab_manager_of` repeats the tab-and-split loop
  in `HiddenSizingFixture::new`. Surface: 157.3. Impact: two copies of fixture construction
  that can drift. Fix: `HiddenSizingFixture::new` builds its `TabManager` through
  `tab_manager_of` (S, `window_bench.rs` only). Verification: the `window_bench` tests and
  `cargo bench --no-run`; the `hidden_sizing` bench IDs are unchanged. Scheduled: after 157.4,
  before the final review (it touches the seam 157.4's after-capture uses, so not between the
  two captures). Fixed: `HiddenSizingFixture::new` builds through `tab_manager_of` (same pane
  order and split pattern); `window_bench` and `hidden_sizing` tests pass, both benches build.
- **157.C2** — The fix has no automated end-to-end test on a real compositor: winit's withheld
  `RedrawRequested` cannot be driven headless, so the automated tests stop at the watchdog type
  and the frameless pass. Surface: 157.1. Impact: a regression in how winit/Hyprland withhold
  frames, or in the hook wiring, would pass CI. Fix: the maintainer runs the 157.1 procedure
  (checks A-E plus the X11 control) on the "before" and "after" builds and records the result
  here. Verification: every check as "Expected" in 157.1. Scheduled: the maintainer, before
  `task-157/hidden-window-replies` merges into `v0.13.1-conformance`. **Done 2026-12-07:** the
  maintainer ran checks A-E on Hyprland (native Wayland). Before build: `CSI 21 t`, `CSI 11 t`
  and the OSC 52 read timed out and their replies arrived as typed input once the window was
  shown; `CSI 14 t` answered (the PTY thread answers it without the GUI). After build: every
  check passed. The procedure's loop as first written redirected the queries into the output
  file with the results, so they never reached the terminal; the corrected loop below writes
  queries to `/dev/tty` and only the results to the file.
- **157.C3** — OS window title and bell user-attention produced while a window is hidden were
  applied only when it was next shown (useless for attention; a stale taskbar title). Surface:
  final review (R6). Fix: a generic `WindowHandle::request_user_attention`; the frameless pass
  applies a title at once through `WindowHandle::set_title` (and still queues it for egui's
  state) and user attention at once instead of queueing it. Verification: tests for both.
  Scheduled: this task, with the final-review fixes. Fixed with them: `UserAttention`,
  `WindowHandle::request_user_attention`, `settle_frameless_effects` over a `FramelessHost`.

#### Final review (adversarial, whole branch) — findings and dispositions

| #   | Severity   | Finding                                                        | Disposition                                     |
| --- | ---------- | -------------------------------------------------------------- | ----------------------------------------------- |
| R1  | should-fix | Frameless-pass tests could reach the real notification service | Fixed: injectable sink, recording sink in tests |
| R2  | should-fix | Before the first frame, size queries answered `0;0`            | Fixed (a): no window-command drain before facts |
| R3  | should-fix | Title queries stale while hidden after a title change          | Fixed: the pass's last title folded into facts  |
| R4  | should-fix | Windowing wiring (`RequestClose`, hook selection) untested     | Fixed: pure helpers with tests                  |
| R5  | nit        | OSC 99 activation raise can repaint the window itself          | Fixed: documented as the one-shot exception     |
| R6  | nit        | Title / user attention from a hidden window wait for a frame   | 157.C3, fixed in this task                      |
| R7  | nit        | Stale function names in `window_bench.rs` docs                 | Fixed                                           |
| R8  | nit        | Early-return comment describes one build's codegen             | Fixed: durable reason only                      |
| R9  | nit        | `is_minimized` sampled on every `Resized` (X11 round trip)     | Fixed: sampled where it is consumed             |
| R10 | nit        | Trait doc hard-codes 50 ms twice                               | Fixed                                           |
| R11 | nit        | `on_frame_withheld` shim untested                              | Fixed: `withheld_frame_pass` over the host seam |
| R12 | nit        | Docs imply `FollowUpFrame` delivers owed frames                | Fixed: wording (behaviour kept)                 |
| R13 | nit        | 157.1 "after" build names no commit                            | Fixed: `c00e9dc1` named; 157.1 uses the head    |
| R14 | nit        | `MASTER_PLAN.md` still `Planned` for Task 157                  | Orchestrator's (status at merge, by rule)       |
| R15 | nit        | Uneven doc-comment line breaks                                 | Fixed                                           |

## Task 158 — Hidden tabs are kept at their real size (first tab-switch flash)

**Goal.** With several tabs open at startup, switching to a tab for the first time no longer
flashes, and no tab is ever at a stale size when it is shown. Added to v0.13.1 on 2026-12-06
(maintainer report and decision).

**Diagnosis (2026-12-06, read-only, against `9a39cc4c`).**

- Startup (`create_first_window_from_layout_or_restore` → `build_tabs_for_window` →
  `spawn_pane_from_leaf`) spawns every pane of every tab at once, at one window-derived grid
  (`compute_initial_size`, `layout_ops.rs`): the whole inner window, chrome and split halves
  ignored.
- The emulator model starts at 100×100 (`TerminalState::new`, `DEFAULT_WIDTH`/`DEFAULT_HEIGHT`);
  the spawn size reaches only the OS PTY, so the shell lays out for one width and the buffer
  records another.
- Only the active tab is laid out and sent `InputEvent::Resize` (`app_impl.rs`, the multi-pane
  loop over `active_tab()`); hidden tabs get no size until first shown, after a window resize
  too.
- First switch: frame N draws the stale 100-column snapshot in the real pane rect while sending
  the resize; frame N+1 shows the reflow and the shell's SIGWINCH redraw. That jump is the flash.
- Secondary: each pane's GL programs and glyph atlas are built lazily on first show (slow frame,
  not blank).
- The root cause predates v0.13.1 (Task 67 sized the PTY at spawn but never the model), but the
  maintainer has not seen the flash in a year of daily use, so something on this branch made it
  visible. Finding that is the first subtask.

**Design (maintainer decisions, 2026-12-06).**

- Every tab's panes are sized at startup, before first show.
- Each pane's emulator model is created at the size its PTY is spawned with (no 100×100 reflow).
- On a window resize (and any cell-size change: font size, zoom applied to all panes), the active
  tab follows live as today; hidden tabs are resized once the resize settles (about 100–200 ms
  with no further change), so a hidden pane reflows once per resize, however long a drag lasts.
- Hidden-pane resizes are batched: at most K panes reflow at once, K = half the available cores,
  at least 1, capped at 8. A pane is done when its published snapshot reports the new grid; the
  next queued pane is then sent its resize. The GUI is woken by the snapshot, so no polling.
- Queue order: most recently used tabs first. Switching to a tab whose panes are still queued moves
  them to the front and resizes them immediately. A further size change retargets the queue;
  waiting panes are never resized twice.
- GUI-side scheduling only; PTY threads and the emulator are unchanged apart from the starting
  model size (`freminal-architecture`: PTY thread owns the emulator, GUI reads snapshots).

### Subtasks (Task 158)

Decomposed 2026-12-06 on `task-158/hidden-tab-sizing` (cut from `v0.13.1-conformance` at
`3ae7bca8`), against the code then. The original planned shape (items 1–6) maps onto 158.1–158.8
below: item 1 is 158.1 (plus 158.1b if a regression is found), item 2 is 158.2, items 3 and 4 are
158.3–158.5, item 5 is 158.6, item 6's tests live with the subtask whose behaviour they pin, and
its measurement is 158.7. Strictly sequential, one implementer at a time, one commit per subtask.

Seams found (all `freminal/src/gui/` unless stated):

- Pane grid maths lives inline in the active-tab pane loop of `app_impl.rs` (`central_body`,
  "Multi-pane rendering loop"): `pane_rect` → border-shrunk `content_rect` → gutter inset →
  `floor(width / logical_char_w)` × `max(1, floor(height / logical_char_h))`, then
  `InputEvent::Resize` when it differs from `view_state.last_sent_size`. Hidden tabs have no
  equivalent. The central rect is published each frame (`published.cached_central_rect()`).
- Startup: `layout_ops.rs` `build_window_from_pending_layout` → `build_tabs_for_window` →
  `build_tab_from_resolved` → `tab_spawning.rs` `spawn_pane_from_leaf` → `pty::spawn_pty_tab` →
  `TerminalEmulator::new` (`freminal-terminal-emulator/src/interface.rs`), which spawns the PTY at
  `initial_size` but builds `TerminalState::new` at `DEFAULT_WIDTH`×`DEFAULT_HEIGHT`.
- Tab switches go through `TabManager` (`tabs.rs`), but `frame_drain.rs` also switches tabs
  temporarily and restores; recency is therefore recorded where a tab is actually _shown_ (the
  `active_pane_key` change in `central_body`), not in `TabManager`.
- Font zoom is per tab (`view_state.zoom_delta`); the font manager holds one size at a time.
- The 137.5 `ShowHarness` is not on this branch (Task 137 Phase 2), so 158.6 uses a spawn seam.
- `app_impl/window_bench.rs` builds a real `PerWindowState` without a PTY or GL; 158.5's tests
  and 158.7's benchmark reuse it.

#### 158.1 — READ-ONLY: what made the flash visible on this branch

Scope: read-only; `git diff main...HEAD` over the startup, first-show, presentation and damage
paths (`app_impl.rs`, `layout_ops.rs`, `tab_spawning.rs`, `gui/pty.rs`, `window.rs`,
`terminal/widget.rs`, `terminal/frame_dirty.rs`, `frame_damage.rs`, `chrome_damage.rs`,
`follow_up_frame.rs`, `published_frame_state.rs`, `freminal-windowing/src/*`,
`freminal-terminal-emulator/src/{interface.rs,io/pty.rs,state/internal.rs}`). What: identify the
change(s) that made the latent first-switch flash visible, with commits and mechanism; classify as
regression or intended change. Deliverable: findings recorded here. Prohibitions: no edits, no
fix. Stop: report to the orchestrator before any subtask that depends on it. If it is a
regression, the fix is 158.1b, decomposed from the finding.

**Done (2026-12-06, static read, no build).** No change between `main` (`9d6a2c18`) and
`3ae7bca8` makes the flash visible: the 100×100 starting model, the whole-window spawn grid
(`compute_initial_size`; only its pixel fields changed, now grid × cell size), the active-tab-only
`Resize` loop (byte-identical), tab switching (no `Resize` on either side), first-show damage (a
newly shown pane is `NeverBuilt` and the frame is `Full` on both sides via `tab_set_changed`),
the grid-change rebuild on frame N+1, the PTY thread's 16 ms publish wake, and lazy GL pass
creation are all the same. 155.2a's `RepaintSchedule` and 155.2b's `FollowUpFrame` neither add
nor remove the stale frame. Conclusion: the flash is the Task 67-era latent bug, present on both
sides; no 158.1b. Remaining unverified explanations: the maintainer's daily `main` build or start
source differs (154.1b changed which start source a session or `--layout` start uses), or a
dynamic effect the diff cannot show (a `--recording-path` comparison with `sequence_decoder.py`
would settle it). Side findings: 158.C1 and 158.C2.

**Session-restore re-check (2026-12-07, static read).** The maintainer starts by session restore,
and the report predates Task 154, so the comparison was `main` (`9d6a2c18`, equal to `main`'s tip)
against the integration branch before 154 (`534ce8af`). The restore path is the same on both:
the session format, `resolve_startup_layout_or_session`, `build_window_from_pending_layout` →
`build_tabs_for_window` → `build_tab_from_resolved` → `spawn_pane_from_leaf` (every tab spawned
eagerly, in saved order, at the pre-geometry `compute_initial_size` grid; the active index from the
saved flag), the frame-1 `pending_geometry` resize (only the active tab follows it), the single
`Resize` send site (active tab only) and the hidden-tab drain. No commit of Tasks 134, 135, 152,
153 or 155 touches the session, layout, args, shell-integration or `res/` files. The only
spawn-visible difference is the PTY's pixel fields (window pixels on `main`, grid × cell on the
branch), which matters only to a shell that reads pixel size. **The trigger remains unexplained
by code reading**; the candidates left are the maintainer's binary or saved geometry, or a dynamic
effect, which a `--recording-path` capture on both builds would settle.

#### 158.2 — The emulator model starts at the spawn size

Scope: `freminal-terminal-emulator/src/state/internal.rs`, `freminal-terminal-emulator/src/interface.rs`,
`freminal-terminal-emulator/src/terminal_handler/mod.rs` (only if a cell-pixel setter is needed).
What: add `TerminalState::with_size(write_tx, scrollback_limit, initial_size: &FreminalTerminalSize)`
that builds the handler at `initial_size.width`×`initial_size.height` (an axis of `0` falls back to
`DEFAULT_WIDTH`/`DEFAULT_HEIGHT`) and records the cell pixel size `pixel_width / width`,
`pixel_height / height` as `Reported` cell-size knowledge (158.C1; left `Unknown` at the handler
default when the pixel size is `0`); `TerminalState::new`
delegates to it with the defaults (no behaviour change for headless/test callers).
`TerminalEmulator::new` builds its state with `with_size(&initial_size)`. No other caller changes.
Deliverable: the constructor plus tests: `with_size` yields `win_size() == (w, h)` and the cell pixel
size; zero axes fall back; `TerminalEmulator::new`'s state matches `initial_size` (a test through
the real constructor if a PTY spawn is viable in tests, otherwise through `with_size` plus a test
pinning that `new` uses it); the first snapshot after spawn reports the spawn grid, not 100×100.
Verification: `cargo xtask test`, `cargo clippy --all-targets --all-features -- -D warnings`.
Prohibitions: no change to resize semantics, `handle_resize`, `new_headless`, or the GUI.

**Done (2026-12-07).** `TerminalState::with_size` plus `TerminalHandler::with_reported_cell_size`;
`TerminalEmulator::new` builds its model at the spawn size (real-PTY test at 132×43); 158.C1 folded
in (spawn cell size answers `CSI 14/16/18 t` before any resize).

#### 158.3 — One pane-grid function for active and hidden panes (no behaviour change)

Scope: new `freminal/src/gui/pane_grid.rs`, `freminal/src/gui/mod.rs` (module declaration),
`freminal/src/gui/app_impl.rs` (the active pane layout and pane loop only). What: move the layout
and grid maths out of `central_body` into pure, egui-free functions over
`freminal_common::geometry::Rect`:

- `PANE_BORDER_WIDTH: f32 = 1.0`; `PaneMultiplicity::{Single, Multiple}` (from the tree's pane
  count, no bool).
- `TabPaneLayout { panes: Vec<(PaneId, Rect)>, border_width: f32, multiplicity: PaneMultiplicity }`
  and `fn tab_pane_layout(tab: &Tab, central_rect: Rect) -> TabPaneLayout`: the zoomed pane alone
  at `central_rect` with border width 0, otherwise `pane_tree.layout(central_rect)` with
  `PANE_BORDER_WIDTH` when multiple (0 when single), exactly as `central_body` does today.
- `fn pane_content_rect(pane_rect, central_rect, multiplicity, border_width) -> Rect`: the
  interior-edge half-border shrink.
- `PaneGridMetrics { logical_char_w, logical_char_h, gutter_inset_logical }`, `PaneGrid { cols,
  rows }` (named struct, not a tuple), `fn pane_grid(content_rect, &PaneGridMetrics) -> PaneGrid`
  with today's exact arithmetic and error fallbacks (gutter removed from width and clamped at 0;
  `floor`; a failed conversion logs and uses 10; `rows >= 1`).
- `fn tab_pane_grids(tab, central_rect, &PaneGridMetrics) -> Vec<(PaneId, PaneGrid)>` composing
  the three.

`central_body` builds its `pane_layout` from `tab_pane_layout` (converted once through
`geometry_interop`) and computes each pane's grid with `pane_content_rect` + `pane_grid`;
`last_sent_size`, `has_multiple_panes`' other uses and every other line stay as they are.
Deliverable: the module, `central_body` rewired, unit tests for each function (single pane,
splits, interior-edge shrink, zoomed pane, gutter inset, zero/negative/degenerate widths and zero
cell size fallbacks, `rows >= 1`) and a test that `tab_pane_grids` agrees with the per-pane
`pane_content_rect` + `pane_grid` path for a split tab. Verification: as 158.2. Prohibitions: no
behaviour change; do not touch hidden tabs, startup, the toast-stack layout copy or the resize
overlay.

**Done (2026-12-07).** `gui/pane_grid.rs` (23 tests); `central_body` uses `tab_pane_layout`,
`pane_content_rect` and `pane_grid` with the arithmetic and fallbacks unchanged. `tab_pane_grids`
carries a `TODO(158.5)` dead-code expectation until 158.5 calls it. Review: test pane helper
triplicated, 158.C4.

#### 158.4 — The hidden-pane resize scheduler (pure type, not wired)

Scope: new `freminal/src/gui/hidden_resize.rs`, `freminal/src/gui/mod.rs` (module declaration).
What: a GUI-side, egui-free, clock-injected scheduler (every time-dependent method takes
`now: Instant`; no `Instant::now()` inside), using `pane_grid::PaneGrid`:

- `TabRecency` — most-recently-shown order of `TabId`s: `shown(tab)` moves it to the front,
  `retain(|TabId| -> bool)`, `rank(tab) -> Option<usize>` (0 = most recent).
- `HiddenPaneTarget { tab: TabId, pane: PaneId, target: PaneGrid, last_sent: Option<PaneGrid> }`
  (`last_sent` is the pane's `view_state.last_sent_size`, `None` when never sent).
- `batch_limit_for(cores: usize) -> usize` = `(cores / 2).clamp(1, 8)`; `batch_limit()` applies it
  to `std::thread::available_parallelism()` (1 on error).
- `HiddenResizeScheduler::new(k: usize)` (`k` clamped to at least 1).
- `retarget(now, targets: Vec<HiddenPaneTarget>, urgency: RetargetUrgency)` with
  `RetargetUrgency::{Settle, Immediate}`. The waiting set is replaced by the new targets (a pane
  absent from `targets` stops waiting; a waiting pane is resized once, to its latest target).
  A target equal to `last_sent` is not queued. A pane already in flight keeps its slot; if its new
  target differs from the grid in flight it is re-queued with the new target once it completes,
  otherwise nothing more is queued for it. `Settle` sets the eligibility deadline to
  `now + SETTLE_DELAY` (150 ms) and restarts it on every call; `Immediate` makes the queue
  eligible at once. Once eligible the queue stays eligible until the next `Settle` retarget.
- `promote(tab)` — removes that tab's panes from the waiting set and from flight (the active
  pane loop resizes them live on the same frame), freeing their slots.
- `forget(pane)` — drops the pane wherever it is.
- `poll(now, observed: impl Fn(PaneId) -> Option<PaneGrid>, recency: &TabRecency) -> SchedulerStep`:
  first completes in-flight panes whose observed grid equals the grid sent, or whose dispatch is
  at least `IN_FLIGHT_TIMEOUT` (1 s) old (a program in DECCOLM or a dead PTY never reports the
  target); `None` from `observed` means the pane is gone and it is forgotten. Then, if the queue
  is eligible, dispatches waiting panes until `k` are in flight: tabs by `recency.rank` (shown tabs
  first, most recent first), never-shown tabs after them in the order their targets were given,
  and panes within a tab in the order given. `SchedulerStep { dispatch: Vec<(PaneId, PaneGrid)>,
  next_wake: Option<Instant> }`: `next_wake` is the settle deadline while panes wait on it, and the
  earliest in-flight timeout otherwise (snapshot publishes already wake the window for normal
  completion); `None` when idle.
- Read-only accessors for tests and wiring: `in_flight_len()`, `waiting_len()`,
  `is_pending(pane)` (waiting or in flight).

Deliverable: the module with unit tests: one dispatch per pane across a simulated drag (many
`Settle` retargets inside `SETTLE_DELAY`, then the deadline passes); nothing dispatched before the
deadline; `Immediate` dispatches on the first poll; never more than `k` in flight; the next pane is
dispatched only after an observed completion; dispatch follows recency then given order; a
promoted tab leaves the queue and frees its slots; retarget while in flight re-queues once with the
latest target and not when unchanged; a target equal to `last_sent` is skipped; timeout completes a
stuck pane; `observed` returning `None` forgets a pane; `next_wake` values; `batch_limit_for`
clamping (0, 1, 2, 3, 16, 64 cores); `TabRecency` ordering and `retain`. Verification: as 158.2.
Prohibitions: no wiring into `PerWindowState`/`app_impl`; no egui types; no `bool` parameters or
fields (`freminal-state-representation`); no threads or timers.

**Done (2026-12-07).** `gui/hidden_resize.rs` (24 tests). Review: `next_wake` returned only the
settle deadline while panes waited on it, so a stuck in-flight pane could be noticed late during a
drag; now the earlier of the deadline and the earliest in-flight timeout.

#### 158.5a — A pane's last-sent size starts at its spawn grid

Scope: `freminal/src/gui/pty.rs` (`TabChannels`, `spawn_pty_tab`), `freminal/src/gui/panes/mod.rs`
(`Pane::from_channels`), and the `TabChannels` literals in `panes/mod.rs` and `panes/pane_life.rs`
tests and `freminal/benches/pane_resolution_bench.rs`. What: since 158.2 the PTY and the model both
start at the spawn grid, so that grid has in effect been sent. `TabChannels` (public API) gains
`pub spawn_grid: (usize, usize)` (columns, rows from `initial_size.width`/`height`; the same shape
as `last_sent_size`, because `PaneGrid` is crate-private), and `Pane::from_channels` sets
`view_state.last_sent_size` to it. Effect: the first frame of a pane already at its real size sends
no `Resize` (no redundant `SIGWINCH`), and a hidden pane spawned at its real size is neither queued
by the scheduler nor resized on first show. Paths that reset `last_sent_size` to `(0, 0)` to force
a resend are unchanged. Deliverable: the field, the initialisation, and tests: a pane built by
`from_channels` starts with `last_sent_size` equal to the spawn grid; the existing spawn and resize
tests still pass. Verification: as 158.2. Prohibitions: no change to the active pane loop, the
scheduler, or any `(0, 0)` reset site.

**Done (2026-12-07).** `TabChannels::spawn_grid` seeds `last_sent_size` in `from_channels`. Review
note: the first attempt stopped because `PaneGrid` is crate-private and `TabChannels` is public API
(and the bench builds one); ruled to a `(usize, usize)` field with the bench literal in scope. An
audit of every `last_sent_size` reader found none relying on a fresh pane starting at `(0, 0)`; new
tab and split sizing (`tab_spawning.rs`) now start from the real spawn grid instead of the default.

#### 158.5b — Wire the scheduler: settle-then-batch, switch priority, startup sizing

Scope: new `freminal/src/gui/hidden_sizing.rs`, `freminal/src/gui/mod.rs` (module declaration),
`freminal/src/gui/window.rs` (`PerWindowState` field), `freminal/src/gui/app_impl.rs`
(`central_body`: one call, plus folding its wake into the frame's repaint delay),
`freminal/src/gui/layout_ops.rs` and `freminal/src/gui/app_impl/window_bench.rs` (field
initialisers), `freminal/src/gui/hidden_resize.rs` and `freminal/src/gui/pane_grid.rs` (removing
their `TODO(158.5)` dead-code expectations only). What: a GUI-side glue type, egui-free, that
`PerWindowState` owns:

- `HiddenSizing { scheduler: HiddenResizeScheduler, recency: TabRecency, laid_out:
  HiddenLayoutState }`, `HiddenLayoutState::{NeverLaidOut, Targeted(Vec<(TabId, PaneId, PaneGrid)>)}`;
  `HiddenSizing::new()` uses `batch_limit()`.
- `fn frame(&mut self, tabs: &mut TabManager, now: Instant, central_rect: Rect, metrics:
  &PaneGridMetrics, cell_px: (usize, usize), fonts: FontSizes) -> Option<Instant>` with
  `FontSizes { base: f32, active: f32 }`, called once per frame from `central_body` after the
  active pane loop (when `win.tabs` is no longer borrowed), with the frame's central rect, the
  `grid_metrics`, `(font_width, font_height)` and `(config.font.size, effective)`. Each call:
  1. `recency.shown(active tab id)` and `scheduler.promote(active tab id)`.
  2. Targets: for every non-active tab, `tab_pane_grids(tab, central_rect, metrics)`, skipping a
     pane whose `view_state.effective_font_size(base)` differs from `active` (decision D2,
     158.C3); `last_sent` is `last_sent_size`, `None` when `(0, 0)`.
  3. Key = the `(tab, pane, target)` list. `NeverLaidOut` → `retarget(Immediate)` (startup sizing,
     D1); key differs from the stored one → `retarget(Settle)`; equal → no retarget. Store the
     key; on each retarget also `recency.retain` the live tabs.
  4. `poll(now, observed, &recency)` where `observed(pane)` is the pane's published snapshot
     `(term_width, term_height)` as a `PaneGrid`, `None` when the pane no longer exists in `tabs`.
  5. For each dispatch: send `InputEvent::Resize(cols, rows, cell_px.0, cell_px.1)` on the pane's
     `input_tx` and set its `last_sent_size` (only when the send succeeds; log otherwise).
  6. Return `next_wake`; `central_body` folds `next_wake - now` into the frame's shortest repaint
     delay.
- Closed panes and tabs need no extra calls: a changed tab set changes the key (the waiting set is
  replaced), and an in-flight pane that disappears is forgotten by `observed`.

Deliverable: the module and wiring, with tests on `HiddenSizing::frame` over a `TabManager` of
PTY-less panes with input receivers (the `test_support` pattern): the first frame sizes every
hidden pane (`Immediate`, K-batched; completions simulated by storing a snapshot with the new
grid), so hidden tabs have their real grid before first show; after a resize settles every hidden
pane matches; during a simulated drag (many frames with changing `central_rect` inside the settle
window) each hidden pane receives at most one `Resize`; at most `k` are in flight; switching to a
queued tab removes it from the queue on that frame (the active loop then sends its resize);
switching to an already-sized tab: the active loop's grid equals `last_sent_size`, so no `Resize`;
a zoomed-font hidden pane is not targeted; a closed tab's panes leave the scheduler; `next_wake`
is returned. Verification: as 158.2. Prohibitions: PTY thread and emulator unchanged; no new
damage triggers (a hidden pane's snapshot publish already wakes the window; nothing hidden is
drawn); no change to the active-tab live path; no egui types in `hidden_sizing.rs`; no `bool`
fields or parameters.

**Done (2026-12-07).** `gui/hidden_sizing.rs` (18 tests), called once per frame after the active
pane loop; its wake is folded into the frame's repaint delay. Accepted deviations: a failed send
also `forget`s the pane (frees its slot rather than waiting for the timeout); `is_pending` is
`cfg(test)`. Review: a tab switch changed the key and restarted the settle wait for still-queued
panes (including startup sizing); fixed with `RetargetUrgency::KeepEligibility`, used when the
geometry (central rect, cell metrics, font sizes) is unchanged and only the set of hidden panes
changed. Flaky test seen during the run: 158.C6.

#### 158.6 — Absorbs 154.C2: each spawn site passes the right site (and 158.C5)

Scope: `freminal/src/gui/pty.rs` (a `cfg(test)` spawn recorder in `spawn_pty_tab`, and the
158.C5 test), `freminal/src/gui/pane_spawn_site.rs`, `freminal/src/gui/tab_spawning.rs`,
`freminal/src/gui/layout_ops.rs`, `freminal/src/gui/app_impl.rs` (spawn call sites only),
`freminal/src/gui/test_support.rs` (a test-only `FreminalGui` / window builder if needed). What:

- Seam: under `cfg(test)`, `spawn_pty_tab` records each call's spawn choice (program as an owned
  test enum: shell or the command's argv; the exit policy) in a thread-local recorder that tests
  drain. Production code is unchanged.
- One test per entry point, driving the real entry point and asserting the recorded choice:
  `NewWindow` and `Startup` (`app_impl.rs`), `NewTab` (`spawn_new_tab`), `Split`, the layout leaf
  (`spawn_pane_from_leaf` through `build_tab_from_resolved`: first pane of a startup layout →
  `StartupLayoutFirstPane`, every other leaf and a layout loaded at runtime → `LayoutPane`), with
  `Args` that make the sites distinguishable (`freminal --hold btop`: only `Startup` runs `btop`
  and is held; only `StartupLayoutFirstPane` is held with a shell; every other site is a shell and
  closes). Real PTY children are allowed (as in 158.2's emulator test). Where an entry point cannot
  be driven without a GL context or event loop, the site choice is extracted into a named function
  in that file that the call site uses, and the test pins that function instead; each such case is
  listed in the commit message.
- 158.C5: a test calls `spawn_pty_tab` with a known `initial_size` (e.g. 132×43) and a trivial
  child, and asserts `TabChannels::spawn_grid == (132, 43)`.

Deliverable: the seam, the tests, and a one-off hand check (recorded in the commit message) that
each site test fails when its call site's constant is changed. Verification: as 158.2.
Prohibitions: no change to which site any entry point passes; no production behaviour change.

**Done (2026-12-07).** A `cfg(test)` per-thread recorder in `spawn_pty_tab`; tests drive the real
`NewTab`, `Split`, layout-leaf, `build_tab_from_resolved`, `build_tabs_for_window` and runtime
layout paths (the runtime path through `apply_layout_to_window`, the first-window half of
`apply_layout` moved out unchanged). `NewWindow` and `Startup` spawn inside the window-creation
callback (needs a live event loop), so they use the fallback: `new_window_spawn_choice` /
`startup_spawn_choice`, pinned by tests. All 11 constants hand-mutated once; every test failed.
158.C5's test is `spawn_pty_tab_reports_the_spawn_grid_as_columns_then_rows`. Gap: 158.C7.

#### 158.7 — Measure a simulated drag with many hidden panes

Scope: `freminal/src/gui/app_impl/window_bench.rs` (a `#[doc(hidden)]` seam for `HiddenSizing`,
in the existing seam's style), new `freminal/benches/hidden_sizing_bench.rs`, `freminal/Cargo.toml`
(`[[bench]]`), `.opencode/skills/freminal-bench-table/SKILL.md` (catalog rows). What: a seam
(`HiddenSizingFixture`) that builds a `TabManager` of `T` tabs × `P` PTY-less panes (split
trees) plus a `HiddenSizing`, and exposes three timed operations that call the real
`HiddenSizing::frame` with an injected clock: one steady frame (nothing changed: the every-frame
cost), a whole simulated drag (120 frames, each with a different central rect, then the settle,
then every dispatched pane's completion simulated by publishing a snapshot at its target, frame by
frame, until the queue is empty), and the active-loop grid computation for one tab
(`tab_pane_layout` + `pane_content_rect` + `pane_grid` per pane). Bench group `hidden_sizing`
with IDs `steady/1x1`, `steady/16x4`, `drag/16x4`, `active_grid/4`. Capture (quiet slot, after
the orchestrator's GO): the new group on the branch (two clean runs), and the existing per-frame
window groups `chrome_frame_record` and `chrome` before (branch base `3ae7bca8`) and after, 5%
gate, two clean runs; record all numbers here and state the steady-frame cost as a share of a
16.7 ms frame. Deliverable: the seam, the bench, the catalog rows, then the recorded numbers.
Prohibitions: no tolerance loosening; a confirmed regression is a stop; no production change.

**Bench code done (2026-12-07).** `HiddenSizingFixture` in `window_bench.rs` (with tests that the
drag resizes every hidden pane exactly once to the final grid), `benches/hidden_sizing_bench.rs`,
catalog rows. K on the capture machine is 8 (32 cores).

**Captured (2026-12-07 07:52–07:55, quiet slot, two interleaved rounds; load 5–9 on 32 cores, no
other cargo or rustc running before or after any run).** Base is `3ae7bca8` (exported with
`git archive`, own target dir); branch is `a63ceb1f`. Criterion mean, round 1 / round 2:

| Group / ID                                  | Base               | Branch             | Delta         |
| ------------------------------------------- | ------------------ | ------------------ | ------------- |
| `chrome_frame_record/run_ui_and_tessellate` | 17.354 / 17.585 µs | 17.303 / 17.103 µs | −0.3% / −2.7% |
| `chrome/construct_4tabs_3borders`           | 11.255 / 11.057 µs | 11.233 / 11.085 µs | −0.2% / +0.3% |
| `chrome/tessellate`                         | 4.207 / 4.255 µs   | 4.221 / 4.207 µs   | +0.3% / −1.1% |

No regression past the 5% gate on either run. New group, branch only (no base counterpart):

| ID                            | Round 1  | Round 2  |
| ----------------------------- | -------- | -------- |
| `hidden_sizing/steady/1x1`    | 10.86 ns | 10.93 ns |
| `hidden_sizing/steady/16x4`   | 1.346 µs | 1.349 µs |
| `hidden_sizing/drag/16x4`     | 296.9 µs | 298.8 µs |
| `hidden_sizing/active_grid/4` | 57.42 ns | 57.53 ns |

The every-frame cost with 16 tabs × 4 panes open is about 1.35 µs, 0.008% of a 16.7 ms frame; a
whole 120-frame drag plus the settle and all 60 hidden resizes costs about 0.3 ms of GUI time in
total (the reflows themselves run on the panes' PTY threads, K at a time).

#### 158.8 — Cleanup entries assigned to this task

Every `158.CN` scheduled to Task 158 is executed here before the final review.

**Done (2026-12-07).** 158.C2 (`34f2625c`) and 158.C4 (`d34927ae`); C1, C5 and C6 were fixed in
158.2, 158.6 and right after 158.5b. C3 and C8 go to Task 156 Phase 2, C7 and C9 to Task 159.

#### 158.9 — Final-review fixes

The final adversarial review of `3ae7bca8..b0192435` (2026-12-07) reported R1–R18; dispositions:

| Finding                                        | Disposition                               |
| ---------------------------------------------- | ----------------------------------------- |
| R1 hidden panes checked against their own zoom | fixed in 158.9a                           |
| R2 K is per window, not app-wide               | fixed in 158.9a                           |
| R3 first frame's central rect may not be final | fixed in 158.9a                           |
| R4 rescheduled entries missing in target tasks | Task 156 pointer added; Task 159 at merge |
| R5 branch `MASTER_PLAN.md` stale               | orchestrator's merge step                 |
| R6 158.6 commit message lacks the hand check   | accepted deviation, details in 158.6 note |
| R7 key ignores a reset `last_sent`             | fixed in 158.9a                           |
| R8 `spawn_grid` disagrees on a zero axis       | fixed in 158.9b                           |
| R9 three comments on `(0, 0)` resets are stale | fixed in 158.9a                           |
| R10 runtime layout keeps old sizing state      | fixed in 158.9a                           |
| R11 per-frame allocation                       | 158.C8, Task 156 Phase 2                  |
| R12 fallback error log repeats per hidden pane | fixed in 158.9a                           |
| R13 no test of the `central_body` call site    | 158.C9, Task 159                          |
| R14 `Args` built field by field in a test      | fixed in 158.9b                           |
| R15 plan layout                                | fixed (entries reordered, 158.8 note)     |
| R16 a non-answering pane holds a slot for 1 s  | contract behaviour; documented in 158.9a  |
| R17 dead channel logs an error per resize      | fixed in 158.9a                           |
| R18 font and ppp changes wait out the settle   | maintainer-specified; no change           |

##### 158.9a — Hidden sizing review fixes (R1, R2, R3, R7, R9, R10, R12, R16, R17)

Scope: `freminal/src/gui/hidden_sizing.rs`, `freminal/src/gui/hidden_resize.rs`,
`freminal/src/gui/app_impl.rs` (the `frame` call and the R9 comment), `freminal/src/gui/window.rs`
(R9 comments), `freminal/src/gui/layout_ops.rs` (R10), `freminal/src/gui/app_impl/window_bench.rs`
(seam updates for the new signature). What:

- R1: a hidden tab is measured at its active pane's effective font size (as `central_body` measures
  a shown tab); the whole tab is skipped when that differs from `fonts.active` (158.C3 still
  applies to such tabs). Tests: a two-pane hidden tab whose active pane is zoomed is not targeted
  at all; one whose active pane is unzoomed and sibling zoomed is fully targeted.
- R2: the batch is app-wide. `HiddenResizeScheduler::poll` takes the number of free slots from
  the caller (`free_slots: usize`, replacing the internal `k - in_flight` computation) and
  exposes `in_flight_len`; `HiddenSizing::frame` takes `other_windows_in_flight: usize` and passes
  `batch_limit - (own in flight + other windows')`, saturating. `central_body` sums
  `hidden_sizing.in_flight_len()` over `self.windows` (the current window is removed from the map
  while it draws). Tests: two `HiddenSizing`s sharing a budget of K never exceed K together.
- R3: startup sizing waits for a stable layout: `HiddenLayoutState::NeverLaidOut` →
  `FirstSeen { geometry, since: Instant }` on the first frame (no retarget); a later frame
  retargets `Immediate` when its geometry equals the stored one, and otherwise stores the new
  geometry (keeping `since`). Bound (orchestrator ruling 2026-12-07): once `SETTLE_DELAY` has
  passed since `since` without two equal frames, the frame retargets `Settle` instead, so a window
  whose layout never stabilises is still sized by the ordinary settle path. Tests: a frame-1
  geometry that changes on frame 2 (pending window geometry) dispatches only at the frame-2 grid,
  once; a geometry that changes every frame still gets every hidden pane sized once, after the
  settle, at the final grid.
- R7: the key includes each target's `last_sent`, so a reset to `(0, 0)` re-queues the pane.
  Test: resetting a hidden pane's `last_sent_size` with an unchanged target re-sends it once.
- R9: correct the comments at `window.rs` (the `resize_is_genuine` doc and the overlay comment)
  and `app_impl.rs` (resize overlay) that say new tabs and splits reset `last_sent_size`.
- R10: `apply_layout_to_window` resets `win.hidden_sizing` to `HiddenSizing::new()` when it
  replaces the tabs.
- R12: `frame` returns early (no targets, no retarget, still polls) when `logical_char_w` or
  `logical_char_h` is not finite and positive.
- R16: document in `hidden_resize.rs` that a pane that never reports its grid (DECCOLM, a held
  synchronized update) holds its slot for `IN_FLIGHT_TIMEOUT`, per the design.
- R17: a send that fails because the channel is disconnected logs at `debug` (the pane is dead and
  is reaped by the dead-pane drain); other failures stay at `error`.

Verification: as 158.2, plus `cargo bench --no-run -p freminal`. Prohibitions: no change outside
scope; no damage triggers; no `bool` fields or parameters.

**Done (2026-12-07).** All bullets with their tests (16 new). Accepted implementer choices:
`frame` takes the existing `HiddenGeometry` (central rect, metrics, fonts) to stay within seven
arguments; while startup sizing waits for its confirming frame with hidden panes to size, `frame`
asks for an immediate wake, so a window that goes idle after frame 1 still sizes its hidden tabs
(bounded by the `SETTLE_DELAY` fallback); the batch limit moved from the scheduler to
`HiddenSizing` (`with_batch_limit` for tests); `frame` completes finished resizes before counting
free slots. Tests that assumed sizing on frame 1 now take one leading frame. The `hidden_sizing`
group's code changed after the 158.7 capture (a completion pass before counting slots, a wider
key); its recorded numbers predate this commit.

**Re-capture on the final tip (2026-12-07 09:08–09:09, `c2d2594c`, quiet slot granted by the
orchestrator: no other cargo, rustc or perf; 1-minute load 7–9 on 32 cores).** Change is the
mean of the two final rounds against the 158.7 numbers:

| ID                            | 158.7 (`a63ceb1f`) | Final round 1 | Final round 2 | Change |
| ----------------------------- | ------------------ | ------------- | ------------- | ------ |
| `hidden_sizing/steady/1x1`    | 10.86 ns           | 12.87 ns      | 12.76 ns      | +17.5% |
| `hidden_sizing/steady/16x4`   | 1.346 µs           | 1.381 µs      | 1.397 µs      | +3.2%  |
| `hidden_sizing/drag/16x4`     | 296.9 µs           | 311.2 µs      | 310.4 µs      | +4.7%  |
| `hidden_sizing/active_grid/4` | 57.42 ns           | 57.58 ns      | 56.85 ns      | −0.4%  |

`steady/1x1` is confirmed above 5% on both runs (+2 ns per frame, 0.00001% of a 16.7 ms frame):
the single-tab frame now also runs the cell-metrics check, the in-flight completion pass and the
free-slot count that the R2 and R12 fixes added. `steady/16x4` and `drag/16x4` are under 5%.
Both comparisons are within the branch; the code did not exist on the base, and the gated
existing groups (`chrome_frame_record`, `chrome`) do not run it. Raised to the orchestrator for a
ruling.

##### 158.9b — Spawn-grid fallback and `Args::default` (R8, R14)

Scope: `freminal/src/gui/pty.rs`, `freminal-common/src/args.rs`,
`freminal-terminal-emulator/src/interface.rs` (test helper). What: R8: `spawn_grid` is `(0, 0)`
when either axis of `initial_size` is 0 (the model then starts at the default grid, so nothing
matching has been sent); test. R14: `Args` derives (or implements) `Default` with every field at
its no-flag value, with a test that `Args::default()` equals parsing `["freminal"]` (in
`freminal-common`, where clap is available); `interface.rs`'s `empty_args()` becomes
`Args::default()`. Verification: as 158.2. Prohibitions: no CLI behaviour change.

**Done (2026-12-07).** `reported_spawn_grid` (extracted to keep `spawn_pty_tab` under the line
limit) returns `(0, 0)` on a zero axis, with a real-PTY test; `Args` derives `Default`, `PartialEq`
and `Eq`, pinned equal to parsing a bare `freminal`; the emulator test uses `Args::default()`.

#### 158.C1 — A pane reports no cell size until it is first shown

Surface: 158.1 audit. Impact: `cell_size_knowledge` starts `Unknown`
(`terminal_handler/mod.rs`) and becomes `Reported` only on the first GUI resize, so a hidden
pane answers `CSI 14 t` / `CSI 16 t` with 0, fails the `XTSMGRAPHICS` read and reports 0 pixels
in an in-band resize, while the kernel's window size already holds real pixels; `CSI 18 t`
reports 100×100 against the PTY's grid. Scope of fix: the starting-model constructor. Approach:
158.2's `with_size` records the spawn cell size as `Reported` when the pixel size is non-zero.
Verification: a pane built at a known size answers `CSI 14 t`, `CSI 16 t` and `CSI 18 t` with
the spawn values before any resize. Scheduled: folded into 158.2. **Fixed in 158.2.**

#### 158.C2 — Loading a layout at runtime spawns every pane at 100×100

Surface: 158.1 audit. Impact: `apply_layout` (`layout_ops.rs`) spawns at the default grid
regardless of the window, so even the visible tab reflows and the shell gets a `SIGWINCH` on
first show (both `main` and this branch). Scope of fix: `layout_ops.rs` `apply_layout`. Approach:
size the spawn from the window's published central rect (or the window inner size when none is
published yet) with the 158.3 grid function, as the startup sites do; hidden tabs it creates then
go through the 158.5 scheduler like any other. Verification: a test that a runtime layout load
spawns at the window grid, not 100×100. Scheduled: 158.8, after 158.5.

**Fixed (2026-12-07, 158.8).** `runtime_layout_spawn_size`: the published central rect's grid
(cell size over the scale factor the frame published for the active pane, gutter as the frame
computes it), else `compute_initial_size` over the last known inner size, else the default; five
tests.

#### 158.C3 — Hidden panes with their own font zoom are not pre-sized

Surface: decision D2 (2026-12-07). Impact: a hidden pane whose effective font size
(`view_state.effective_font_size`) differs from the active tab's keeps today's behaviour: its
first show draws the stale grid for one frame and then reflows (the flash, for zoomed tabs only).
Scope of fix: the 158.5 scheduler's target computation, `FontManager` (cell metrics for a size
other than the current one, without rebuilding the atlas). Approach: measure the cell size for
each distinct effective font size among hidden panes and compute their grids with it. Verification:
a hidden tab zoomed to a different size has its real grid before first show. Scheduled: Task 156
Phase 2 (maintainer ruling 2026-12-07).

#### 158.C4 — Copies of the detached test pane constructor

Surface: 158.3 review; re-counted at 158.8. Impact: PTY-less `Pane`s are built field by field in
`pane_grid.rs` tests, `panes/mod.rs` tests (`dummy_pane`), `test_support.rs` (`tab_with_input_rx`),
`actions.rs` tests (`tab_with_input_rx`), `frame_drain.rs` tests, `app_impl/window_bench.rs`
(`make_pane_with_input`) and `benches/pane_resolution_bench.rs` (`make_bench_pane`), so a new
`Pane` field must be added in every one. Scope of fix: those files only. Approach: one constructor,
`window_bench::detached_pane(id) -> (Pane, Receiver<InputEvent>)` (the seam is compiled without
`cfg(test)` and is reachable from the bench crate), used by every site; a site that needs a
non-default field (title, snapshot, life, channel ends) calls it and then sets that field, or keeps
its own construction only where it must own a channel end the shared constructor drops (listed in
the commit). Verification: a grep for `Pane {` struct literals outside `panes/mod.rs` production
code and the shared constructor finds none (or only the listed exceptions); `cargo xtask test`,
clippy, bench compile. Scheduled: 158.8 (after 158.5b's tests, which use `test_support`).

**Fixed (2026-12-07, 158.8).** `window_bench::detached_pane` is the one PTY-less constructor;
`test_support`, the `pane_grid`, `panes`, `actions` (duplicate `tab_with_input_rx` deleted),
`frame_drain` and `tabs` tests and the bench use it. Kept on purpose: `pane_from_channels_with_spawn_grid`
(it tests `Pane::from_channels`).

#### 158.C5 — `spawn_pty_tab`'s `spawn_grid` capture is untested

Surface: 158.5a review. Impact: `spawn_pty_tab` copies `initial_size.width`/`height` into
`TabChannels::spawn_grid`; the tests cover only `Pane::from_channels`, so a capture of the wrong
fields (or a swapped pair) would go unnoticed and every pane would get a redundant or missing first
resize. Scope of fix: the 158.6 spawn seam. Approach: 158.6's seam observes what each spawn entry
point hands to the PTY spawn; extend it (or a `spawn_pty_tab` test with a real PTY child, as
158.2's emulator test does) to assert `spawn_grid == (initial_size.width, initial_size.height)`.
Verification: the test fails when the two fields are swapped. Scheduled: folded into 158.6.
**Fixed in 158.6.**

#### 158.C6 — Flaky toast expiry test (pre-existing)

Surface: 158.5b full-suite run (2026-12-07): `gui::toast::tests::kind_default_keyed_toast_expires_like_an_unkeyed_one`
failed once under load and passed on rerun. Cause: the test pushes two toasts, each stamped with
its own `Instant::now()`, then checks both against the first entry's `created` with a 1 ms margin;
when more than 1 ms passes between the two pushes, the other toast's expiry falls outside the
margin. Impact: a red suite at random (`flaky-tests-are-bugs`). Scope of fix:
`freminal/src/gui/toast/mod.rs` (that test only). Approach: check each toast against its own
`created`, and sweep at the latest `created` plus the lifetime plus the margin. Verification: the
test holds with an artificial delay between the two pushes (checked once by hand), and passes in a
loop of full-suite runs. Scheduled: next, right after 158.5b commits (before 158.6).

**Fixed (2026-12-07).** Each toast is checked against its own `created`; the sweep runs at the
latest `created`. Passes with a forced 5 ms gap between the pushes and 200 consecutive runs. The
one look-alike, `keyed_fixed_toast_expiry_records_closed_on_sweep`, was checked: whichever entry
is first, the keyed toast is at least 2001 ms old at the sweep and the unkeyed one has a 6 s life,
so it cannot flake.

#### 158.C7 — The startup-layout window passes its first-pane site untested

Surface: 158.6. Impact: `build_window_from_pending_layout` computes `layout_first_pane_site` and
passes it to `build_tabs_for_window`; both halves are tested, but the hand-off itself is not,
because the function needs a `WindowHandle` (a live event loop). A call site passing a constant
instead would make a restored session's first pane miss `--hold` (or hold every first pane of
later layout windows) with no failing test. Scope of fix: a test that drives
`build_window_from_pending_layout` (or `on_window_created`) for the first and a later window and
reads the 158.6 spawn recorder. Approach: a harness that builds windows without a real event loop
(137.5's `ShowHarness`, or a window-creation seam). Verification: the test fails when the hand-off is replaced by
either constant. Scheduled: Task 159 — use 137.5's ShowHarness if Task 137 has merged by then,
otherwise a window-creation seam.

#### 158.C8 — Hidden-tab sizing allocates every frame

Surface: final review R11. Impact: with more than one tab open each frame allocates the target
list, a layout and grid vector per hidden tab, and the key; measured at 1.35 µs per frame for 16
tabs × 4 panes (0.008% of a frame), so no user-visible cost. Scope of fix: `hidden_sizing.rs`.
Approach: a zero-allocation fast path (compare geometry and a walk of `(tab, pane)` ids against
the stored key before building targets). Verification: `hidden_sizing/steady/16x4` drops and
behaviour tests still pass. Scheduled: Task 156 Phase 2 (steady-load CPU), as an input to its fix
list; dropping it needs that task's measured reason.

#### 158.C9 — No test of the `central_body` call site of hidden sizing

Surface: final review R13. Impact: the hidden-sizing tests drive a copy of the active pane loop;
nothing tests that `central_body` calls `HiddenSizing::frame` after that loop with the same
central rect, metrics and font sizes. Scope of fix: a frame-level test. Approach: the same
window harness as 158.C7 (137.5's `ShowHarness` if Task 137 has merged, otherwise a
window-creation seam), running two frames with a hidden tab and asserting its resize. Verification:
the test fails if the call moves before the loop or is given another rect. Scheduled: Task 159,
with 158.C7.

Decisions (raised at decomposition 2026-12-06, ruled by the maintainer 2026-12-07):

- **D1 (startup sizing), ruled.** The chrome heights (menu bar, tab bar) are known only after the
  first frame, so a pre-frame spawn cannot use the real central rect. Hidden tabs are sized on the
  first laid-out frame (`Immediate` retarget, no settle delay, K-batched, before any switch is
  possible); the PTY keeps spawning at the whole-window grid (the shell sees one early `SIGWINCH`,
  as the active tab already does). The spawn-time split-rect alternative was not taken.
  Refined in 158.9a (final review R3, orchestrator ruling 2026-12-07): sizing runs on the first
  frame whose layout equals the previous frame's (normally frame 2), because frame 1 can lay out
  before a restored window geometry or a tiling window manager's resize applies; a layout that
  never stabilises falls back to the settle path after `SETTLE_DELAY`.
- **D2 (per-tab zoom), ruled.** A hidden pane with its own font zoom has a different cell size,
  and the font manager measures one size at a time. Such panes are not pre-sized and keep
  resizing on first show; recorded as 158.C3, scheduled to Task 156 Phase 2. (158.9a, R1: a tab is drawn at its
  active pane's zoom, so the test is per tab: a hidden tab whose active pane's effective size
  differs from the shown tab's is skipped whole.)

## Task 159 — GUI anchors follow a reflow (from 136.C16)

**Goal.** When a width change reflows the buffer, the GUI's row anchors move with the text: the
selection, the last click and the context-menu target. Added to v0.13.1 on 2026-12-07
(maintainer decision), from the Task 136 audit entry 136.C16.

**Finding (136.C16, see that entry for file:line evidence).** The buffer translates its own anchors
through `ReflowRemap` at reflow time (prompt marks, command blocks, placements, the saved cursor).
The GUI's selection, last click and context-menu cell hold row numbers but never receive a remap:
after a width change their numbers fall below the new `row_base`, `SelectionState::reconcile`
clears or clamps the selection, and the other two have no reconcile step. This predates v0.13.1 and
contradicts `freminal-row-addressing` and `DESIGN_DECISIONS.md`.

**Approach (decided at decomposition).** Carry the remap from the buffer to the GUI with the
snapshot (the handler's take/pending path stays for this, per the 136.C11 withdrawal), and apply it
to every GUI-side logical anchor before use. `freminal-row-addressing` and `freminal-architecture`
apply (the GUI reads snapshots; nothing new is shared).

**Placement.** Lane C, after Task 158 (same resize area). Decomposed when it starts. Tests:
a selection, a last click and a context-menu target each survive a width change at the right
cells, in both directions, including anchors held in a hidden tab's pane (Task 158 reflows hidden
panes in the background, so they hit this more often than before).

**Carried in from Task 158.** 158.C7: `build_window_from_pending_layout` hands its first-pane spawn
site to `build_tabs_for_window` untested (needs a live event loop); use 137.5's `ShowHarness` if
Task 137 has merged by then, otherwise a window-creation seam. 158.C9: no test pins where
`central_body` calls hidden-pane sizing (after the active pane loop). Task 137 merged first, so 158.C7 uses
137.5's `ShowHarness`. 137.C18: broadcast input skips a `--hold` pane whose program has ended
(maintainer ruling, option 2; see that entry).

### Activation recon (2026-12-08, at `529b14cd`)

Two READ-ONLY passes. Facts the breakdown rests on:

- `ReflowRemap` (`freminal-buffer/src/buffer/reflow_remap.rs`) is a list of stages, O(rows) each
  (about 330–400 KB per stage at a full 10,000-row scrollback). `map_cell` is
  `pub(in crate::buffer)`; the GUI crate reaches buffer types only through the emulator's
  re-exports, and `ReflowRemap` is not one. The handler takes and drops the pending remap after
  every resize, DECCOLM and RIS (`discard_reflow_remap`); nothing reaches a snapshot.
- The PTY thread publishes any number of snapshots between two GUI frames. A hidden tab's panes
  reflow in the background (Task 158) but their snapshots are loaded only for their grid, and
  their selection is reconciled only when drawn, so a hidden pane can miss many reflows. Only the
  latest remap is therefore not enough: every stage since the GUI's last application is needed.
- GUI-held logical anchors: `SelectionState` anchor and end, `last_click_pos`,
  `context_menu_cell`, and the held selection copy in `SelectionAfterCopy::ClearIfUnchanged`.
  `InputEvent::ExtractSelection` carries row numbers in flight. Not needing the remap: search
  matches (re-run when the extent changes, which every reflow does), `previous_selection` in the
  render cache (a remapped selection reads as changed and rebuilds, and a reflow repaints fully
  anyway), the hover and gutter caches (screen space), `folded_blocks` (keyed by block id; the
  buffer remaps the blocks), `CopyCommandOutput` (within one frame).
- `ShowHarness` drives one widget's `show`; it cannot reach `central_body` (a closure in
  `App::update`, which needs a GL context and a `WindowHandle`) or
  `build_window_from_pending_layout` (needs a `WindowHandle` only for its event-loop proxy).

### Decisions (proposed 2026-12-08; ruled by the maintainer 2026-12-08)

**Ruling:** D1 option (c) (log plus acknowledgement, cap 8 as a backstop, so the log stays
bounded on the PTY side even if the GUI never acknowledges); D2, D3 and D4 as recommended; the
158.C7 seam (an optional event-loop proxy argument) accepted. The acknowledgement is a GUI→PTY
`InputEvent` on the same channel as resizes, so it stays ordered with them.

- **D1 — remaps across skipped snapshots.** Options: (a) the snapshot carries only the latest
  remap (loses stages; rejected); (b) the emulator keeps a bounded log of generation-stamped
  remaps, the snapshot carries an `Arc` of it, the GUI applies every stage newer than what it
  last applied; capped by count, so each pane keeps up to K O(rows) stages for good;
  (c) as (b), plus an acknowledgement: the GUI sends `InputEvent::ReflowApplied(generation)`
  after applying and the PTY thread drops the stages up to it, with a cap of 8 as a backstop; a
  gap (the GUI is behind the oldest kept stage) drops the anchors, which is today's behaviour;
  (d) compose stages into one cumulative stage (new O(rows) composition code, still needs to know
  where the consumer is). **Recommended: (c).** Memory returns to nothing once applied, and the
  same generation lets the PTY thread translate an in-flight `ExtractSelection`.
- **D2 — anchors in scope.** Selection (with its `SelectionAfterCopy` copy), last click,
  context-menu cell, and in-flight `ExtractSelection` (tagged with the generation the GUI had
  applied). The others listed in the recon need no remap; search gets a test that proves it.
- **D3 — when the GUI applies it.** Every frame, for every pane of every tab of the window (one
  generation compare per pane when nothing reflowed), right after the snapshot load and before
  input handling; again at the active-pane load site (idempotent by generation).
- **D4 — 158.C9 seam.** Extract the sizing phase of `central_body` (each laid-out active pane's
  `send_size_if_changed`, then `HiddenSizing::frame`, from one `HiddenGeometry`) into one
  method called once before the drawing loop; tests pin the order and the shared geometry.
  The resizes are then sent before any pane is drawn instead of interleaved with drawing, still
  before each pane's snapshot load, so nothing observable changes. Alternative: a headless
  `update` (much larger, out of scope).
- **158.C7 seam (decided).** `build_window_from_pending_layout` takes the event-loop proxy as an
  input instead of the `WindowHandle`; tests pass none.

### Subtasks

Strictly sequential, one implementer at a time, one commit each. 159.0 runs first and needs a
quiet machine.

#### 159.0 — Baseline bench capture

Scope: no source change. What: capture `bench_build_snapshot`,
`bench_build_snapshot_with_scrollback`, `render_terminal_text_snapshot`,
`render_terminal_text_arcswap`, `damage_decision`, `hidden_sizing` and `buffer_resize` /
`reflow_full_depth` at `529b14cd` (baseline name `before_159`). Gate: 5% on the affected IDs.
Stop: numbers recorded here.

**Done (2026-12-08).** Criterion baseline `before_159` saved in the worktree's `target/` (each
group behind a PSI/vmstat quiet check; idle 96–97%). Headline means: `bench_build_snapshot`
clean 105 ns, 80x24 dirty 12.4 µs, with scrollback 3.78 ms; `render_terminal_text_snapshot`
24–39 µs (the noisiest group); `render_terminal_text_arcswap` 38 ns / 8.8 ns;
`hidden_sizing` steady/16x4 1.43 µs, drag/16x4 313 µs; `reflow_full_depth` 11.8–27.3 ms. The
per-ID comparison is reported in 159.4.

#### 159.1 — Reflow log in the emulator, carried by the snapshot

Scope: `freminal-buffer/src/buffer/reflow_remap.rs` (`map_cell` public), the emulator's
`lib.rs` re-exports, the handler (`terminal_handler/mod.rs`, `scroll_ops.rs`), a new
`freminal-terminal-emulator/src/reflow_log.rs`, `snapshot.rs`, `interface.rs`, tests.
What: `ReflowGeneration(u64)`; `ReflowLog` (generation-stamped `Arc<ReflowRemap>` entries, cap
8, `prune_through(gen)`, `stages_after(gen) -> ReflowSince` that is `Stages(..)` or `Gap`); the
handler pushes each taken remap instead of discarding it (RIS clears the entries and keeps the
generation counter); `TerminalSnapshot.reflow: Arc<ReflowLog>` cloned per build (no copy).
Deliverable: tests for push, prune, cap, gap, RIS, narrowing and widening via the emulator.
Prohibitions: no GUI change.

**Done (2026-12-08).** `reflow_log.rs` (`ReflowGeneration`, `ReflowEntry`, `ReflowLog`,
`ReflowSince`, cap 8); the handler records each taken remap (resize, DECCOLM), RIS invalidates,
`acknowledge_reflow` prunes without unsharing when there is nothing to drop;
`TerminalSnapshot.reflow_log` shares the handler's `Arc`. 23 tests. `reset.rs` gained the field
in its exhaustive destructure (compile-forced).

#### 159.2 — Acknowledgement and in-flight copy requests

Scope: `freminal-terminal-emulator/src/io/mod.rs`, `interface.rs`, `freminal/src/gui/pty.rs`,
tests. What: `InputEvent::ReflowApplied(ReflowGeneration)` prunes the log (no repaint);
`ExtractSelection` gains `reflow: ReflowGeneration` and the PTY thread maps its cells through
the stages after it before extracting (a gap extracts nothing: the request no longer names
known text).
Deliverable: tests for pruning and for a copy request formed before a reflow. Until 159.3 the
GUI senders tag a request with the generation of the snapshot they hold; 159.3 switches them to
the pane's applied generation.

**Done (2026-12-08).** `InputEvent::ReflowApplied` (NoRepaint, handled after the child ends),
`ExtractSelection.reflow`, `TerminalEmulator::extract_selection_text_since`; emulator and
PTY-loop tests. The 159.1 narrowing test was found to check a column shared by neighbouring
lines and now locates line 42 by its text. Surfaced 159.C1 and 159.C2.

#### 159.3 — GUI anchors follow the log

Scope: a new `freminal/src/gui/panes/reflow_anchors.rs`, `view_state.rs`, `copy_request.rs`,
the load sites in `app_impl.rs` / `hidden_sizing.rs`, the `ExtractSelection` senders, tests.
What: per pane `applied_reflow: ReflowGeneration`; `follow_reflow(pane, &snapshot)` maps the
selection ends, the held copy, last click and context-menu cell through `map_cell` (a gap or a
lost cell clears that anchor), records the generation and sends the acknowledgement. Called per
D3. Deliverable: tests that each anchor lands on the same text after a narrowing and a
widening, with scrollback present, for a block selection, for a pane in a hidden tab across
several background reflows, and after a gap; a search test that matches still land right.

#### 159.4 — After capture and docs

Same benches as 159.0 on the branch; the `freminal-row-addressing` skill text and
`DESIGN_DECISIONS.md` (the RowStore section) say the GUI follows the log.

#### 159.5 — 158.C7: first-pane hand-off test

Scope: `freminal/src/gui/layout_ops.rs`, its two callers in `app_impl.rs`. What: the proxy seam
above; a test in `spawn_site_tests` drives the first and a later layout window and reads the
spawn recorder. Verification: the test fails with either constant at the call site.

#### 159.6 — 158.C9: sizing-phase order test

Scope: `app_impl.rs` (`central_body`), `hidden_sizing.rs` or a new `gui/window_sizing.rs`,
tests. What: per D4. Verification: the test fails if hidden sizing runs before the active
resizes or with another rect.

#### 159.7 — 137.C18: broadcast skips held destinations

Scope: `app_impl.rs` (broadcast target list, extracted into a tested function),
`actions.rs` (`paste_destinations`), `panes/pane_life.rs` and `key_input.rs` comments, tests.
What: destinations other than the source are kept only when `life == PaneLife::Running`.
Deliverable: tests that a held destination receives no key and no paste, running ones are
unaffected, a held source still closes and sends nothing; the existing
`a_held_broadcast_destination_is_not_gated_by_a_paste_into_another_pane` is rewritten.

#### 159.C1 — Block selection is a bare `bool` across the input channel

Surface: 159.2 recon. `SelectionState::is_block` (`freminal/src/gui/view_state.rs`) and
`InputEvent::ExtractSelection { is_block: bool }` carry the selection shape across the GUI→PTY
channel as a bare `bool`, against `freminal-state-representation`. Impact: readability and
bool-parameter call sites (`extract_selection_text(.., is_block)`); no behaviour bug. Scope of
fix: a `SelectionShape { Linear, Block }` enum (in `freminal-common` if the emulator needs it,
else the emulator's `io` module), used by `SelectionState`, `ExtractSelection` and the
extraction methods; about 125 mechanical sites. Verification: the suite and clippy; no `bool`
left for the shape. Scheduled: this task, after 159.7 and before 159.8.

#### 159.C2 — Copying a soft-wrapped line inserts a newline at each wrap

Surface: 159.2 implementer report. `Buffer::extract_text` (`freminal-buffer/src/buffer/flatten.rs`)
joins every pair of rows with `'\n'`, including a row that continues its predecessor
(`RowOrigin::SoftWrap`), so a copied long line comes back broken at the terminal width. xterm,
kitty and WezTerm join wrapped rows without a newline. Impact: user-visible copy output; the
reflow translation of 159.2/159.3 is unaffected (it maps cells, not text). Scope of fix:
`extract_text` (and `extract_block_text` keeps its per-row newlines: a block is rectangular);
tests in the buffer crate. Approach: emit `'\n'` between rows only when the next row is not a
soft-wrap continuation of the current one; trailing-space trimming applies only at a hard line
end. Verification: buffer tests for a wrapped line, a hard break, and a wrapped line ending in
spaces; the existing copy tests. Scheduled: this task, after 159.C1 (it changes copy output,
so the orchestrator may re-schedule it).

#### 159.8 — Final review and branch checks

Adversarial reviewer over the branch; every finding fixed or a numbered 159.CN; machete,
check-windows, check-docs, check-gl-pixel, lint-markdown, fmt, fuzz-replay.

## Release sequence (maintainer decision, 2026-12-07)

After every v0.13.1 task has merged into `v0.13.1-conformance` and that branch has merged into
`main`, two items run last, before the v0.13.1 release is tagged:

1. **Orchestration lessons into skills.** Codify what this version's lanes learned that no skill
   carries yet: the profiling method (user-space `perf` on frame-pointer builds, instruction
   counts normalised against identical work, disassembly for hoisting and inlining, benchmarks
   that measure what they are named for); benchmark hygiene (PSI and vmstat quiet test,
   interleaved prebuilt base and head, separate target directories per tree, identical
   bench-only edits on both sides, evidence before calling a row noise, the trim / re-measure /
   report / maintainer-decides escalation, and the gate threshold that `performance-benchmarks`
   states as 15% where this version ran 5%); break-checked tests and test models that match the
   real library; "unread is not unneeded" checked against the invariant skills; merge-in-the-task
   worktree with semantics carried into rewritten code; the lane mechanics (absolute hooks path,
   cargo through `nix develop <worktree>`, pause and resume, resuming after a cut-off). Also the
   cost measures: fewer relayed status updates, smaller per-task plan documents, a mechanical
   quiet-slot lock, verification run once per layer, shorter default reports, model choice per
   subtask kind. The shared skills live in the nixos repository; freminal's in `.opencode/`.
2. **Dependency bump.** Every dependency to its latest version, with the full verification suite,
   `cargo deny`, and the benchmark and egui-upgrade rules where they apply.
