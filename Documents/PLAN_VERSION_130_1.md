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

| #   | Task                                     | Milestone | Scope | Status      | Depends on                     |
| --- | ---------------------------------------- | --------- | ----- | ----------- | ------------------------------ |
| 134 | Unicode Width & Segmentation Conformance | v0.13.1   | XL    | In progress | None                           |
| 135 | Graphics Protocol Conformance            | v0.13.1   | L     | In progress | 126.2, 129, 130, 131           |
| 136 | Graphics Placement Model & Z-Layers      | v0.13.1   | XL    | Planned     | 134, 135 part A                |
| 137 | Keyboard Protocol Conformance            | v0.13.1   | XL    | In progress | 128, 131; option (b) (decided) |
| 152 | macOS Option as Alt & Per-Side Alt       | v0.13.1   | M     | Planned     | 147; 137.3–137.4 (the seam)    |
| 153 | Cursor-Trail Damage (#592)               | v0.13.1   | M     | Planned     | 134 (merge order only)         |
| 154 | xdg-terminal-exec: --app-id, --hold      | v0.13.1   | S     | Planned     | `main` merged (#594, #595)     |
| 155 | Missing-Repaint Audit & Fixes (#570)     | v0.13.1   | M     | Planned     | None                           |
| 156 | Steady-Load CPU Diagnosis & Fixes        | v0.13.1   | L     | Planned     | None (Phase 2: its Phase 1)    |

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

| Branch                          | Holds                        |
| ------------------------------- | ---------------------------- |
| `v0.13.1-conformance`           | Integration; version bump    |
| `task-134/unicode-width`        | 134.1–134.15                 |
| `task-135/graphics-conformance` | 135.1–135.12 (part A)        |
| `task-137/keyboard-seam`        | 137.1–137.4                  |
| `task-152/macos-option-as-alt`  | 152.1–152.4                  |
| `task-136/placement-model`      | 136 and 135 part B (Phase 2) |
| `task-137/keyboard-encoder`     | 137 K2–K14 (Phase 2)         |
| `task-153/cursor-trail-damage`  | 153 (after 134 merges)       |
| `task-154/xdg-terminal-exec`    | 154 (after `main` merge)     |
| `task-155/repaint-audit`        | 155                          |
| `task-156/steady-load-cpu`      | 156                          |

---

## Task 134 — Unicode Width & Segmentation Conformance (stub, v0.13.1)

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
- **One replaceable module**, `freminal-common/src/buffer_states/unicode_cells.rs`, owns every
  Unicode decision: code point width, invalid and discarded code points, UAX29 boundary
  between a cell and a code point, the VS15 / VS16 / SpacingMark width effects, the 256-byte
  cell cap, and a pure `Segmenter`. Nothing else in the workspace calls `unicode-width` or
  `unicode-segmentation`.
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

#### 134.3 — `TChar::Cluster(Arc<str>)`; remove `Copy` (no behaviour change; benchmark gate)

Scope: `freminal-common/src/buffer_states/tchar.rs` and every file that fails to compile
once `Copy` is removed (mechanical `.clone()` / borrow changes only), plus
`freminal-buffer/src/compact_row.rs` and `fuzz/fuzz_targets/compact_row.rs`.

What: add `TChar::Cluster(Arc<str>)`; implement `as_bytes`, `Display`, `PartialEq`, `Hash`,
`display_width` and every existing method for it; remove `Copy`. Add the constructor
`TChar::from_cluster(&str) -> TChar` that picks `Ascii` / `Space` / `Utf8` / `Cluster` by
length. Nothing in production constructs `Cluster` yet. `CompactRow` serialisation encodes
the variant with an explicit tag and length and rejects malformed input in `from_bytes`.
Prefer borrowing over cloning where a clone is not needed; do not restructure any code beyond
what removing `Copy` forces.

Deliverable: the variant, round-trip tests (`TChar`, `CompactRow`, `CompressedBlock`) for
clusters of 17, 64 and 256 bytes, and a size assertion that `TChar` stays 18 bytes and `Cell` 72.

Verification: the standard suite, `cargo bench --no-run --all`, then re-run the 134.2
benchmarks and record them. **Gate:** if any benchmark regresses by more than 15% against
134.2, stop and report to the maintainer before 134.4 starts.

#### 134.4 — The `unicode_cells` module and width types

Scope: new `freminal-common/src/buffer_states/unicode_cells.rs`, new
`freminal-common/src/buffer_states/cell_width.rs`, `freminal-common/src/buffer_states/mod.rs`,
`freminal-common/Cargo.toml` (only for a dependency 134.1 recommends), vendored data under
`freminal-common/tests/data/unicode-17/`, new `freminal-common/tests/unicode_cells_conformance.rs`,
`ATTRIBUTIONS.md`, `Cargo.lock`.

What: the types and pure functions from "Design": `CellWidth`, `WidthSource`,
`codepoint_width(char) -> CodepointWidth { Zero, One, Two }`, `is_discarded(char) -> bool`
(rule 2 plus NUL), `continues_cluster(cell_text: &str, c: char) -> bool` (UAX29 C1-1 via
`unicode-segmentation`), the VS15 / VS16 / SpacingMark effects, `MAX_CELL_BYTES = 256`, and
`Segmenter::segment` with `PrevCell`, `Attach`, `Cluster`, `Segmented`. The width override set
and data sources are exactly those 134.1 found. Nothing outside `freminal-common` uses the
module yet; it is exercised by tests only.

Deliverable: unit tests for every rule class and every D4–D9 case; a conformance test that
feeds every line of the vendored `GraphemeBreakTest.txt` through `Segmenter` (with rule 8's
zero-width attach disabled by a test-only entry point) and compares boundaries; tests for the
VS15/VS16/SARA AM rules with `WidthSource::Natural` and `Explicit`; the 256-byte cap.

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

#### 134.7 — `TerminalSnapshot::visible_widths`

Scope: `freminal-buffer/src/buffer/flatten.rs`, `freminal-terminal-emulator/src/snapshot.rs`,
`freminal-terminal-emulator/src/interface.rs` (snapshot assembly only), and tests.

What: add `widths: Vec<u8>` to the row cache entry built by `flatten_row` alongside `chars`,
merged and cached exactly like `chars`; add `visible_widths: Arc<Vec<u8>>` to
`TerminalSnapshot`, shared on the clean path like `visible_chars`. Tests prove
`visible_widths.len() == visible_chars.len()` for mixed-width content, scrollback views and
the clean path.

#### 134.8 — The GUI uses `visible_widths`

Scope: `freminal/src/gui/terminal/coords.rs`, `freminal/src/gui/view_state.rs`,
`freminal/src/gui/search.rs`, `freminal/src/gui/shaping.rs`, their callers' signatures, their
tests, `freminal/Cargo.toml`.

What: every width computation in the GUI crate reads `visible_widths` (`flat_index_for_cell`,
`collect_row_cells`, `extract_row_string`, `byte_range_to_display_cols`, the shaping run
builder). `shape_placeholder_line` (chrome text, not terminal cells) calls
`unicode_cells::codepoint_width`. `unicode-width` is removed from `freminal/Cargo.toml`.

Verification adds: `cargo machete`.

#### 134.9 — Lossy decode and code point filtering (D3, D11)

Scope: `freminal-terminal-emulator/src/terminal_handler/mod.rs` (`handle_data`),
`freminal-terminal-emulator/src/ansi.rs` (only the C0 routing 134.1 names),
`freminal-common/src/buffer_states/unicode_cells.rs` (decode helper), and tests.

What: invalid UTF-8 is replaced per maximal subpart with U+FFFD instead of dropping the chunk;
a grapheme over 16 bytes no longer drops the chunk (it becomes `Cluster`, bounded by the
256-byte cap); NUL, invalid code points and the C0 controls 134.1 lists are discarded rather
than becoming cells. The held-back partial UTF-8 sequence at a chunk boundary
(`state/internal.rs`) keeps working. Each fixed input gets a regression test and a reproducer
under `fuzz/regressions/` per `freminal-trust-boundary`.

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
never takes a column (D2). Edge semantics are 134.1 item 3's.

Deliverable: integration tests that split each of these across two `Data` chunks and across
an SGR: combining mark, VS16, VS15, ZWJ emoji, RI pair, SARA AM, Prepend + letter; plus a
soft-wrap previous-cell case, a CUP-then-combining-mark case and a DECAWM case.

#### 134.11 — DECAWM off overwrites the last column (D12)

Scope: `freminal-buffer/src/buffer/mod.rs` (`insert_text` / `insert_clusters` pre-wrap and
leftover paths) and tests.

What: with DECAWM off, each cluster that does not fit overwrites the last column(s) per
134.1 item 4, instead of the remaining text being discarded. Rewrite
`insert_text_no_auto_wrap_discards_excess` to pin the new behaviour under a new name.

#### 134.12 — Delete the remaining width recomputes

Scope: `freminal-common/src/buffer_states/tchar.rs` and any remaining caller found by
`grep -rn "display_width\|unicode_width\|unicode_segmentation"` outside `unicode_cells.rs`.

What: `TChar::display_width` and `TChar::from_vec` / `from_vec_of_graphemes` are removed or
reduced to calls into `unicode_cells`; no crate other than `freminal-common` depends on
`unicode-width` or `unicode-segmentation`.

Verification adds: `cargo machete`; the grep above returns only `unicode_cells.rs`.

#### 134.13 — After-capture and comparison

Scope: none edited except this plan's benchmark record (by the orchestrator).

What: re-run every benchmark captured in 134.2 and compare. Any regression over 15% is a
stop and is reported with the numbers before the task merges.

#### 134.14 — Fuzz targets and corpus

Scope: `fuzz/fuzz_targets/terminal_state.rs`, `fuzz/fuzz_targets/compact_row.rs`,
`fuzz/regressions/`, `fuzz/seeds/` (if present).

What: seeds for split clusters, invalid UTF-8, long clusters at the 256-byte cap and
`Cluster` round trips; a short fuzz run of both targets.

Verification adds: `nix develop .#fuzz --command cargo xtask fuzz-replay`, and
`nix develop .#fuzz --command cargo xtask fuzz <target> --time 300` for both targets.

#### 134.15 — Documentation

Scope: `Documents/KITTY_PROTOCOL_REFERENCE.md`, `Documents/ESCAPE_SEQUENCE_COVERAGE.md`,
`Documents/ESCAPE_SEQUENCE_GAPS.md` (only rows for C0 handling and DECAWM that 134 changes).

What: the width algorithm's status (Unicode 17, kitty-conformant, the cap), and the changed
C0 / DECAWM rows per `freminal-escape-sequence-docs`.

Verification: `cargo xtask lint-markdown`.

### 134 benchmark record

Filled in by 134.2, 134.3 and 134.13.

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
always draw over text). The `d=` docstring in `GK` that calls some targets unsupported is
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

### Final review (2026-11-23)

A reviewer over `6e02968a..HEAD` against this section found no blocking defects. Dispositions:
R1 (chunked `a=q` failure reply ids), R2 (chunked re-transmit frees the old image at the first
chunk), R3 (`t=s` raw reads capped at the pixel size), R4 (`t=s,S=0` reads the whole object, per
the spec's single `S` definition; Windows still requires `S`), R6, R7, R11 and R12 fixed in the
final-review commit; R5 (closing notes for C7, C8, C14, C21, C26) and R8 (heading) fixed in this
section; R9 linked in Task 136's activation note (orchestrator-authorised); R10 is 135.C34
(Task 136).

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
  `KeyIdentity`.

#### 137.C3 — `key_identity` is `pub mod` only for unused accessors

- **Surface:** final review (R8), at `94511d6f`.
- **What:** `identity_at`, `KeyIdentity::record`, `len` and `is_empty` have no production
  consumer, so the module is `pub` to avoid `dead_code`. Every matched event's record is
  cloned into the table each frame.
- **Fix:** restore `pub(crate)` visibility once Phase 2 consumes the accessors. Reconsider the
  clone (an index into the record list instead).
- **Verification:** clippy is clean at `pub(crate)`.
- **Scheduling:** Phase 2, with 137.C2.

#### 137.C4 — Windows AltGr's fake LCtrl in the side tracker

- **Surface:** final review (R10), at `94511d6f`.
- **What:** on Windows, AltGr arrives as a fake LCtrl press plus RAlt. If winit 0.30 forwards
  the LCtrl as `Named::Control`, `next_sides` marks Control Left until the next
  `ModifiersChanged`.
- **Impact:** none yet; nothing consumes Control sides.
- **Fix:** check winit 0.30's behaviour on Windows, and add a tracker test and any rule it
  needs.
- **Verification:** the tracker test.
- **Scheduling:** Phase 2, with B14.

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
  consumes `KeyIdentity`.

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

#### 153.2 — Bounded full-rebuild path: cursor rects beside the row runs

Scope: `widget.rs` (`build_bounded_damage`, `BoundedDamageSpans`, the
`FullRebuildDamage::Bounded` arm) and tests.

What: remove `current_cursor_row` / `previous_cursor_row` from `BoundedDamageSpans`; add the
previous and current drawn-quad rects as separate entries in `PaneFrameDamage::Region`,
still only when `cursor_state_changed`, so search-only empty damage stays `Unchanged`.
Tests: a mid-glide bounded frame carries both fractional quad rects and **no** full-width rect
for rows only the cursor touched.

#### 153.3 — Cursor-only path: the previous drawn quad, every frame

Scope: `widget.rs` (the `VertexRebuild::CursorOnly` arm) and tests.

What: replace the `prev != snap.cursor_pos` check and the real-position cell with the previous
drawn-quad rect from 153.1, unconditionally. That removes the reliance on buffer age to erase
the last glide step, and the untranslated `prev.y` row (no `window_extra_rows` / fold
translation) #592 flags. Tests: a steady-glide frame (real position unchanged, animated
position moving) includes the previous quad's rect; a fold or extra-rows case damages the
right row.

#### 153.4 — Pixel test and documentation

Scope: the `gl-pixel` harness tests, `DESIGN_DECISIONS.md` if the damage model section needs
a line, and the damage-model skill only if a rule changed (stop and report instead of editing
the skill).

What: a `gl-pixel` test glides the cursor across rows whose content does not change while
other rows do, and asserts no stale cursor pixels remain. Benchmarks per
`freminal-bench-table` for the damage decision, under the 5% gate.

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

### Subtasks (Task 154)

Verification, prohibitions and stop condition are as for Task 134's subtasks. Branch
`task-154/xdg-terminal-exec`, cut after `main` is merged into the integration branch.

#### 154.1 — `--app-id` with `X-TerminalArgAppId`

Scope: `freminal-common/src/args.rs`, `freminal/src/gui/run.rs`, `assets/freminal.desktop`,
the `makeDesktopItem` in `flake.nix`, the README "Command line" table, and tests.

What: the flag sets the Wayland `app_id` / X11 `WM_CLASS` (no-op on other platforms) through
`WindowConfig::app_id`; the desktop key lands in the same commit. Parse tests, including the
xdg-terminal-exec argument order.

#### 154.2 — `--hold` with `X-TerminalArgHold`

Scope: `args.rs`, the pane-death path (`freminal/src/gui/pty.rs` and the GUI code that closes
a dead pane), the desktop file and flake, the README, and tests.

What: with `--hold`, a pane whose child exits stays open with its output, as decided above;
the desktop key lands in the same commit. Tests: a held pane survives child exit and closes on
the decided key; without `--hold`, behaviour is unchanged.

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

#### 155.2f — Sync-update timeout wake (R8, R9)

Scope: a read-only accessor in `freminal-terminal-emulator/src/interface.rs`,
`freminal/src/gui/pty.rs`, tests. What: the PTY loop arms its idle deadline for the time
until the ?2026 timeout as it does for progress, and a snapshot published for a `NoRepaint`
input whose build changed time-based state (sync resume, progress expiry) wakes the GUI.

#### 155.2g — Damage gaps (D1–D4)

Scope: `freminal/src/gui/terminal/{widget.rs,frame_dirty.rs}`, `chrome_damage.rs`,
`app_impl.rs`, the `gl-pixel` harness, tests. What: classify and fix D1 (background image
opacity/fit) and D2 (moved chrome); confirm D3 (popup close) and D4 (REC dot, pane-resize
border, bell clear frame) with the pixel harness, then fix or record them.

#### 155.2h — GUI cleanup entries 155.C1–155.C4

Scope: the files each entry names, tests.

#### 155.2i — Size 155.C5–155.C7 (READ-ONLY), then fix or schedule

Done: sizing recorded in the entries below.

#### 155.2j — Asynchronous copy (155.C7)

Scope and fix as in 155.C7. Tests: a slow reply completes on a later frame without blocking;
a late reply is not applied to the next copy; the selection is cleared only if unchanged; a
timeout shows a toast; `ExtractSelection` wakes the GUI.

#### 155.2k — `echo_off` stored before the read is announced (155.C5a)

Scope: `freminal-terminal-emulator/src/io/pty.rs`, tests. What: the reader reads termios and
stores `echo_off` before `send_tx.send`, so the consumer (and the GUI frame it wakes) never
sees new bytes with the old echo state. Test: the flag is already updated when the `PtyRead`
arrives.

**Cleanup entries (Task 155).**

- **155.C1** — Settings preview diff dropped. Surface: 155.1 audit. When a Delete Layout,
  Test Notification or Test Paste click returns early from `show_standalone`
  (`settings.rs:625-635`), that frame's draft change is never previewed (`preview_before` is
  recomputed next frame). Fix: compute and return the preview diff on every path. Verify: a
  test where an edit and one of those clicks land in the same frame previews the edit.
  Scheduled: 155.2h.
- **155.C2** — OS theme detection reads `visuals.dark_mode` (AI:1704), which freminal itself
  overwrites from the palette (`chrome_style.rs:276`). Fix: read the OS theme from egui's
  system-theme input, not from visuals freminal wrote. Verify: a unit test that a palette-set
  `dark_mode` does not register as an OS change. Scheduled: 155.2h.
- **155.C3** — User-bound `SelectAll`, `ToggleMenuBar` and `LoadLayout` keys fall into the
  "unexpected deferred" no-op arm (`actions.rs:714-727`). Fix: dispatch them as their menu
  entries do. Verify: each bound key changes state. Scheduled: 155.2h.
- **155.C4** — Toast settled poll (250 ms, `toast/mod.rs:1237`) is slower than the 400 ms exit
  fade and 200 ms hover hold, so a fade can start in a step. Fix: wake at the next fade or
  hold boundary instead of a fixed poll. Verify: a test of the returned delay at a fade
  boundary; idle frame count unchanged. Scheduled: 155.2h.
- **155.C5** — `echo_off` atomic stored by the PTY reader after `send_tx.send`
  (`freminal-terminal-emulator/src/io/pty.rs:1064`, `1103`). Sized in 155.2i: (a) the store
  comes after the send, so a frame can see new bytes with the old echo state; fix by reading
  termios and storing before the send (S, `io/pty.rs` only, emulator crate); (b) a
  `tcsetattr` with no following output (sudo/ssh restoring echo before a silent command) is
  not seen until the next read, leaving the lock icon and hidden cursor; detecting it needs a
  timed poll in the reader while echo is off (M, `io/pty.rs`, vendored `portable-pty`,
  `gui/pty.rs`, Unix only). Scheduled (orchestrator ruling): (a) 155.2k; (b)
  `FUTURE_PLANS.md` B.18, triggered by a user report of a wrong echo state that persists
  until the next output.
- **155.C6** — GUI-frame-only drains stall when the platform withholds `RedrawRequested`.
  Sized in 155.2i: confirmed on Wayland only (winit 0.30 withholds `RedrawRequested` while a
  frame callback is outstanding, and compositors send none to hidden surfaces; X11 and macOS
  do not withhold; Windows unverified). Casualties: XTWINOPS/title/OSC 52/OSC 99 replies,
  command-finished notifications and dead-pane closing in a minimized window. Fix: a
  windowing watchdog calling a new `App` hook that runs the frame-independent part of the
  drain outside a frame (L: `freminal-windowing` `event_loop.rs` and `App` trait,
  `frame_drain.rs`, `rendering.rs`, `app_impl.rs`). Scheduled: Task 157 (v0.13.1).
- **155.C7** — The GUI blocks up to 100 ms on `clipboard_rx.recv_timeout` (W:1176, 1222,
  3349). Sized in 155.2i: on timeout the copy fails silently and the late reply stays in the
  channel, so the next copy pastes the previous selection's text; two requests without a
  receive also block the PTY thread in `clipboard_tx.send`. Fix: asynchronous copy (one in
  flight, completed on a later frame by `try_recv`, stale replies drained before a request,
  timeout toast, `ExtractSelection` waking the GUI, non-blocking PTY-side send). Contained in
  the GUI crate (W, `panes/mod.rs`, `actions.rs`, `terminal/input.rs`, `gui/pty.rs`).
  Scheduled: 155.2j.
- **155.C8** — PTY output in a background tab wakes the GUI and runs a frame that presents
  nothing (`FrameDamage::None`). Scheduled: Task 156 (input to 156.3 / 156.4).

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
