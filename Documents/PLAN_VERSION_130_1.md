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
when Phase 2 starts, because Phase 1 rewrites the code they touch (`Buffer::insert_text`,
the `Cell` struct, the key-identity path). Their stubs keep every decision made so far.

## Tasks

| #   | Task                                     | Milestone | Scope | Status  | Depends on                     |
| --- | ---------------------------------------- | --------- | ----- | ------- | ------------------------------ |
| 134 | Unicode Width & Segmentation Conformance | v0.13.1   | XL    | Planned | None                           |
| 135 | Graphics Protocol Conformance            | v0.13.1   | L     | Planned | 126.2, 129, 130, 131           |
| 136 | Graphics Placement Model & Z-Layers      | v0.13.1   | XL    | Planned | 134, 135 part A                |
| 137 | Keyboard Protocol Conformance            | v0.13.1   | XL    | Planned | 128, 131; option (b) (decided) |
| 152 | macOS Option as Alt & Per-Side Alt       | v0.13.1   | M     | Planned | 147; 137.3–137.4 (the seam)    |

## Activation record (2026-11-21)

### Maintainer decisions

| Question                                   | Decision                                                                                                                                    |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------- |
| Execution order                            | Three tracks (below). 135 is split into part A (before 136) and part B (deletes, folded into 136).                                          |
| Branch topology                            | Integration branch `v0.13.1-conformance`; task branches cut from it and merged back after orchestrator review; one PR to `main` at the end. |
| 137 architecture                           | Option (b), widened: windowing emits a plain-data per-key record alongside egui; the GUI correlates. The Task 114 decision stands.          |
| 134 width implementation                   | Wrap `unicode-width` / `unicode-segmentation` with overrides, in one replaceable module, verified by vendored Unicode test data.            |
| 134 D12                                    | Fixed in 134: with DECAWM off, text overwrites the last column.                                                                             |
| 134 Unicode version                        | Unicode 17 (the version the kitty algorithm names, and `unicode-segmentation` 1.13.3's version).                                            |
| 134 cluster storage                        | Exact bytes: `TChar::Cluster(Arc<str>)` for clusters over 16 bytes. `Cell` stays 72 bytes. 256-byte per-cell trust-boundary cap.            |
| 134 Copy removal gate                      | Lands alone (134.3) and is benchmarked against 134.2's baseline before any behaviour change. Over 15% regression = stop and report.         |
| 134 snapshot width channel                 | `TerminalSnapshot::visible_widths: Arc<Vec<u8>>`, parallel to `visible_chars`; every GUI-side width recompute is deleted.                   |
| 135 `c` + `r` together                     | Stretch (kitty's code; freminal's current behaviour).                                                                                       |
| 135 `t=t` file whose read fails after open | Deleted on both platforms (matches Windows delete-on-close). 135.1 verifies against kitty; a disagreement is a stop.                        |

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
                                      └──► 136 + 135 part B (after 134 merges)
```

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

| Branch                          | Holds                        |
| ------------------------------- | ---------------------------- |
| `v0.13.1-conformance`           | Integration; version bump    |
| `task-134/unicode-width`        | 134.1–134.15                 |
| `task-135/graphics-conformance` | 135.1–135.12 (part A)        |
| `task-137/keyboard-seam`        | 137.1–137.4                  |
| `task-152/macos-option-as-alt`  | 152.1–152.4                  |
| `task-136/placement-model`      | 136 and 135 part B (Phase 2) |
| `task-137/keyboard-encoder`     | 137 K2–K14 (Phase 2)         |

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

## Task 135 — Graphics Protocol Conformance (stub, v0.13.1)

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

#### 135.2 — `KittyGraphicsError` (refactor, no behaviour change)

Scope: `GK`, `freminal-common/src/buffer_states/kitty_graphics.rs`, and tests.

What: a typed `KittyGraphicsError` enum, one variant per wire code currently sent, with a
`Display` that produces today's exact wire text, and one `send_kitty_reply` path that owns the
`quiet` policy. Every string literal call site moves to it. The host-medium collapse to one
`EBADF` reply is a single variant used by every host-medium failure. Byte-for-byte identical
replies; existing tests pass unchanged.

#### 135.3 — Response policy conformance

Scope: `GK`, `freminal-terminal-emulator/src/ansi_components/` (the kitty APC parse-error
path only), `kitty_graphics.rs`, and tests.

What: the matrix from 135.1 item 1: silence for commands with neither `i` nor `I`, `EINVAL`
for `i`+`I`, `r=` echoed on `a=f` / `a=a`, the final chunk's `q` governs, parse errors
replied where the matrix says so, and the code set corrected (invented codes removed, missing
ones added as variants). Tests that pinned the old replies are rewritten to the matrix.

#### 135.4 — Image id model

Scope: `IS`, `GK`, `freminal-terminal-emulator/src/terminal_handler/graphics_sixel.rs`,
`freminal-terminal-emulator/src/terminal_handler/graphics_iterm2.rs`, the GUI texture cache
file(s) 135.1 names (only if the allocator design requires a key change), and tests.

What: the allocator 135.1 recommends replaces `NEXT_IMAGE_ID`, so auto-assigned ids never
collide with client-chosen ids; re-transmitting an existing id deletes that id's placements
(through the current cell-level clear, which Task 136 later replaces).

#### 135.5 — `a=q` full load path; `a=f` continuation

Scope: `GK` and tests (including `kitty_query_*` and
`kitty_animation_frame_chunked_transfer_reassembles`).

What: `a=q` runs the medium, decode and limits of 135.1 item 3 without storing. A chunked
`a=f` continuation chunk that carries `a=f` continues the transfer instead of restarting it
(the dispatch at `GK` ~1036–1060). The two enshrining tests are rewritten to the spec shape.

#### 135.6 — Transmission limits

Scope: `GK`, `kitty_graphics.rs`, and tests; `fuzz/regressions/` for each new limit.

What: `S` / `O` honoured for `t=f` / `t=t`; a shm name without a leading `/` rejected; the
10000-pixel dimension limit for raw and PNG data (PNG through `image` `Limits`); `o=z`
inflation capped at the size implied by `s`, `v` and `f`. Each with a regression test and a
fuzz reproducer.

Verification adds: `nix develop .#fuzz --command cargo xtask fuzz-replay`.

#### 135.7 — Animation parity

Scope: `GK`, `IS` (animation state only), `freminal/src/gui/view_state.rs` (animation tick
only), and tests.

What: the five animation behaviours exactly as 135.1 item 5 fixes them: `a=f,r=N` edits use
the existing frame as canvas; `a=a` / `a=c` honour `I=`; a forced current frame does not
re-snap each tick; gapless frames are skipped rather than shown for 40 ms; `s=1` resets
loops.

Verification adds: the `bench_image_animation_tick` benchmark before and after (15% rule).

#### 135.8 — `d=f` / `d=F` delete frame `r`

Scope: `GK` (the `d=f/F` arm) and tests.

What: delete only frame `r` (and renumber per 135.1), instead of every frame.

#### 135.9 — `CSI 14 t` and TIOCGWINSZ pixel sizes

Scope: `freminal-terminal-emulator/src/terminal_handler/window_manipulation.rs`,
`freminal/src/gui/rendering.rs`, the spawn and DECCOLM resize paths 135.1 names
(`tab_spawning.rs`, `layout_ops.rs`, `scroll_ops.rs`), and tests.

What: `CSI 14 t` reports the pane's text area; `CSI 14;2 t` the window; TIOCGWINSZ carries
real pixel sizes at first spawn and after DECCOLM.

#### 135.10 — `t=t` deletion on read failure; Windows file identity

Scope: `GK` (`load_kitty_file`, `read_kitty_file`, the Windows open), `Cargo.toml` /
`freminal-terminal-emulator/Cargo.toml` only if 135.1 item 8 requires a dependency, and tests.

What: unix deletes a marked `t=t` file when the read fails after the open, matching Windows.
The Windows delete-on-close open verifies the opened file's identity as 135.1 item 8 fixes.

Verification adds: `cargo xtask check-windows`.

#### 135.11 — Conformance suite

Scope: new `freminal-terminal-emulator/tests/kitty_graphics_conformance.rs`.

What: an integration suite written from the spec (clean room: kitty's
`kitty_tests/graphics.py` may be read for expected behaviour, never copied) covering the
response matrix, ids, transmission, limits, animation and `d=f`. Part B adds its delete cases
later.

#### 135.12 — Documentation

Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md`, `Documents/ESCAPE_SEQUENCE_COVERAGE.md`,
`Documents/ESCAPE_SEQUENCE_GAPS.md`.

What: refresh the graphics section to the 135.1 baseline; the `CSI 14 t` rows.

Verification: `cargo xtask lint-markdown`.

## Task 136 — Graphics Placement Model & Z-Layers (stub, v0.13.1)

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

**Activation note (2026-11-21).** Decomposed when Phase 2 starts, after Task 134 merges: both
rewrite `Buffer::insert_text` (the text-over-image sweep at `buffer/mod.rs` ~1039–1052), the
`Cell` struct (`image` field) and the handler's placeholder path. 136 absorbs Task 135 part B
(the delete family). Recon facts to carry into the decomposition:

- A partial handler-side placement store already exists: `RealPlacement` and
  `VirtualPlacement` in `real_placements` / `virtual_placements`
  (`ScreenScoped<HashMap<(u64, u32), …>>`), keyed so that two `p=0` placements of one image
  overwrite each other.
- `RowRenderBasis` already folds per-row image cells into the row epoch (`flatten.rs`); a
  placement store must keep bumping covered rows or feed an equivalent basis.
- Nothing benchmarks `build_image_verts`, `collect_visible_images` with images, or
  `place_image`; 136's first subtask adds those benchmarks.

## Task 137 — Keyboard Protocol Conformance (stub, v0.13.1)

**Goal.** The bytes emitted for every key event match kitty's `key_encoding.c` for every flag
combination, in legacy mode as well.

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
- (b) stay on egui 0.36 (`Event::Key.physical_key`) plus a small windowing side-channel.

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

#### 137.2 — K0: golden-vector harness with a deviation ratchet

Scope: new `freminal-terminal-emulator/tests/kitty_keyboard_vectors.rs` (and a data module
beside it if the table is large).

What: a table-driven test that feeds every 137.1 vector to `TerminalInput::to_payload` with
the stated `InputModes`. Vectors freminal fails today are listed in `KNOWN_DEVIATIONS`, each
tagged with its audit item (B1–B16 or a routed item). The test asserts that every vector not
in the list matches, and that every vector in the list still mismatches, so a fix must remove
its entry. No encoder change.

#### 137.3 — The windowing `KeyRecord` seam

Scope: new `freminal-windowing/src/key_record.rs`, `freminal-windowing/src/lib.rs`,
`freminal-windowing/src/event_loop.rs`, `freminal-windowing/src/modifier_tracker.rs`, and
windowing tests.

What: `KeyRecord` (plain data; `KeyTransition { Press, Release }`,
`KeyRepeat { First, Repeat }`, `SideModifiers` holding a `ModifierSide { None, Left, Right,
Both }` per modifier; no bools), the per-side tracker per 137.1 item 3, and
`App::on_key_record(window_id, KeyRecord)` called for exactly the `KeyboardInput` events
forwarded to egui-winit. No GUI code consumes it yet except a no-op default.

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

#### 152.2 — The per-side decision in `alt_text`

Scope: `freminal/src/gui/terminal/alt_text.rs` and its tests.

What: `text_modifier` takes the `MacosOptionAsAlt` policy and the held Alt side from
`SideModifiers`. On macOS, when the held side matches the policy, the decision is
`AltPrefix` with the base text taken from the key without modifiers. Ctrl+Alt is never a
prefix (147.24's AltGr rule). Every policy × side × platform combination is unit-tested.

#### 152.3 — Wiring into the input path

Scope: `freminal/src/gui/terminal/input.rs` (text arm only),
`freminal/src/gui/terminal/widget.rs` (`WriteInputParams` only), the config hot-reload path,
and tests.

What: `write_input_to_terminal` passes the configured policy, the held side and the
correlated `KeyIdentity` to `alt_text::text_inputs`; config hot-reload updates the policy.
Kitty-flag encodings are unchanged (Task 137).

#### 152.4 — Documentation and macOS manual test

Scope: `config_example.toml` comment text if 152.1 left it minimal, and the user-facing
config documentation.

What: document the option. The maintainer runs the manual macOS checklist (left, right, both,
none; a dead key on the non-Alt side; AltGr-style Ctrl+Option) before the branch merges,
because CI cannot exercise macOS key composition.
