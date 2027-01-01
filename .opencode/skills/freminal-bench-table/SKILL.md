---
name: freminal-bench-table
description: Use ONLY when working in the freminal repository AND touching the rendering pipeline, PTY I/O, buffer operations, ANSI parser, or `build_snapshot()`. Names exactly which benchmark file and benchmark IDs cover each performance-sensitive area of freminal. The generic before/after procedure, regression threshold, and recording format live in the shared `performance-benchmarks` skill — this skill is the freminal-specific catalog that skill points back to.
---

# Freminal: benchmark catalog

This skill is the **freminal-specific lookup table** for the generic
`performance-benchmarks` policy. When a change touches the
**rendering pipeline**, **PTY I/O**, **buffer operations**, the
**ANSI parser**, **vertex-instance building**, **image handling**, or
**scrollback compaction/compression**, find the relevant benchmark in
the tables below and follow the procedure in `performance-benchmarks`.

If no appropriate benchmark exists for the code being changed, the
agent MUST create a new benchmark as part of the task **before**
proceeding with the change (see "When no benchmark exists" in the
shared skill).

Each row below lists the **group ID** — the string passed to
`cargo bench <group-id>` (a criterion `benchmark_group` id, or a bare
`bench_function` id when a benchmark has no explicit group) — and the
**defining function** in the bench source file, since the two often
differ. Always run benchmarks by group ID, not by function name.

## #405 Part C measurement surface: partial-dirty benchmarks

Issue #405 Part C is about quantifying the cost of a single-row edit
(the common "1 of N visible rows changed" case) versus a full-screen
rebuild, across every stage of the pipeline that is NOT yet
per-row-incremental. These are the load-bearing benchmarks for that
work:

| Stage                          | Group ID                           | Defining function                  | What it isolates                                                                                                            |
| ------------------------------ | ---------------------------------- | ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| Snapshot build (flatten/merge) | `bench_build_snapshot`             | `bench_build_snapshot`             | `build_snapshot_80x24_partial_dirty` sub-bench: 1-of-24-rows dirty vs. clean/full-dirty                                     |
| Glyph shaping                  | `shaping_ligatures`                | `bench_shaping_ligatures`          | `shape_visible_partial_dirty_200x50` sub-bench: `ShapingCache` IS per-row content-hashed, so only the changed row re-shapes |
| Background vertex instances    | `instanced_bg_partial_dirty`       | `bench_bg_instances_partial_dirty` | All-default, 10%-sparse, and dense corpora; all 50 rows vs. one middle row with preallocated outputs                        |
| Foreground vertex instances    | `instanced_fg_partial_dirty`       | `bench_fg_instances_partial_dirty` | Warm-atlas steady-state construction for all 50 rows vs. one middle row; NOT itself incremental                             |
| Foreground atlas rasterization | `instanced_fg_atlas_rasterization` | `bench_fg_atlas_rasterization`     | Cold-atlas full-screen foreground build, separate from steady-state vertex construction                                     |

Every fixture in that group acknowledges its setup reflow, as the GUI does on
its next frame, so it measures the steady state (no reflow log on the
snapshot). See the `buffer_benches.rs` section below.

The plain (non-`_partial_dirty`) `instanced_bg` / `instanced_fg`
groups (functions `bench_bg_instances` / `bench_fg_instances`, below)
quantify the raw vertex-instance-build cost at 80x24 and 200x50 — the
baseline the partial-dirty headroom benches are measured against.
Both `build_background_instances` and `build_foreground_instances`
`clear()` their output buffers and walk every visible row
unconditionally: there is no per-row incremental vertex path today.
`instanced_bg` and the decorated-text groups `instanced_bg_decorated` /
`instanced_bg_decorated_dhl` warm their instance buffers in one untimed
build, so a one-iteration `--test` callgrind pass measures the steady state.

## freminal-buffer/benches/buffer_row_bench.rs

| Change area                                                                                                                                                  | Group ID                                          | Defining function                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------- | ------------------------------------- |
| Buffer insert (bulk / chunked)                                                                                                                               | `buffer_insert_large_line`                        | `bench_insert_large_line`             |
| Buffer insert (bulk / chunked)                                                                                                                               | `buffer_insert_chunks`                            | `bench_insert_chunks`                 |
| Buffer insert with format-tag churn                                                                                                                          | `bench_insert_with_color_changes`                 | `bench_insert_with_color_changes`     |
| Cursor ops (CUP + data, TUI redraw)                                                                                                                          | `bench_cursor_ops`                                | `bench_cursor_ops`                    |
| Relative cursor motion (CUU/CUD/CUF/CUB)                                                                                                                     | `bench_move_cursor_relative`                      | `bench_move_cursor_relative`          |
| LF-heavy scroll / scrollback limit                                                                                                                           | `bench_lf_heavy`                                  | `bench_lf_heavy`                      |
| LF-heavy scroll with BCE background                                                                                                                          | `bench_lf_heavy_bce`                              | `bench_lf_heavy_bce`                  |
| Scrolls inside a partial DECSTBM region (LF/IND, autowrap, SU, SD, IL, DL; primary and alternate)                                                            | `bench_region_scroll`                             | `bench_region_scroll`                 |
| Scrolls with DECLRMM margins set on a 300x120 screen (SU and SD by 1, 10 and 120 lines)                                                                      | `bench_region_scroll_declrmm`                     | `bench_region_scroll_declrmm`         |
| Line feeds at a DECLRMM region bottom, wide and half margins, primary and alternate                                                                          | `bench_region_scroll_declrmm/lf_*`, `/alt_lf_*`   | `bench_region_scroll_declrmm`         |
| Line edits over wide glyphs (ICH, DCH, ECH, EL 0/1, text one column off, DECLRMM SU/SD with straddling glyphs) on a 120x40 CJK screen                        | `bench_wide_line_edits`                           | `bench_wide_line_edits`               |
| Buffer resize / reflow                                                                                                                                       | `buffer_resize`                                   | `bench_resize`                        |
| Extreme softwrap                                                                                                                                             | `softwrap_heavy`                                  | `bench_softwrap_heavy`                |
| Visible-window flatten                                                                                                                                       | `bench_visible_flatten`                           | `bench_visible_flatten`               |
| Scrollback flatten                                                                                                                                           | `bench_scrollback_flatten`                        | `bench_scrollback_flatten`            |
| Scrollback render at various offsets                                                                                                                         | `bench_scrollback_render`                         | `bench_scrollback_render`             |
| URL auto-detection flatten (one URL/row)                                                                                                                     | `bench_flatten_url_heavy`                         | `bench_flatten_url_heavy`             |
| URL auto-detection flatten (soft-wrapped)                                                                                                                    | `bench_flatten_wrapped_url_heavy`                 | `bench_flatten_wrapped_url_heavy`     |
| Alternate screen switch (buffer-level only, no parser/snapshot — see `bench_alt_screen_transition_e2e` below for the end-to-end cost)                        | `bench_alternate_screen_switch`                   | `bench_alternate_screen_switch`       |
| Erase display (ED, to end)                                                                                                                                   | `bench_erase_display`                             | `bench_erase_display`                 |
| Erase display (ED, full — Ps=2)                                                                                                                              | `bench_erase_display_full`                        | `bench_erase_display_full`            |
| Erase display with BCE background                                                                                                                            | `bench_erase_display_bce`                         | `bench_erase_display_bce`             |
| Erase display, push screen to scrollback (ED, Ps=22; at the cap and with room)                                                                               | `bench_erase_display_to_scrollback`               | `bench_erase_display_to_scrollback`   |
| Erase line (EL 0) past column 0 (`el0_unwrapped_80x24`; the two `el0_wide_gap*` IDs are soft-wrapped, each row a column short)                               | `bench_erase_line`                                | `bench_erase_line`                    |
| Command block record/finish cycle                                                                                                                            | `command_block_record_10k` (bare id, no group)    | `bench_command_block_record`          |
| Kitty image store insert + quota scan (store drop untimed)                                                                                                   | `image_store_insert_at_quota` (bare id, no group) | `bench_image_store_insert_at_quota`   |
| Kitty image store whole-store drop (257 images)                                                                                                              | `image_store_teardown_full` (bare id, no group)   | `bench_image_store_teardown`          |
| Compressed scrollback block round trip                                                                                                                       | `bench_compressed_block_round_trip`               | `bench_compressed_block_round_trip`   |
| Scroll into a compressed scrollback region                                                                                                                   | `bench_scroll_into_compressed_region`             | `bench_scroll_into_compressed_region` |
| Idle-tick scrollback compaction (Task 118)                                                                                                                   | `bench_idle_compaction_tick`                      | `bench_idle_compaction_tick`          |
| Idle-tick scrollback compression (Task 119)                                                                                                                  | `bench_idle_compression_tick`                     | `bench_idle_compression_tick`         |
| LF eviction at default 10,000-row capacity: `plain` / `compressed` / `prompts` / `image` IDs (Task 125.12)                                                   | `bench_lf_eviction_at_capacity`                   | `bench_lf_eviction_at_capacity`       |
| LF eviction retained-row sweep, limits 1,000 / 10,000 / 50,000 (Task 125.12)                                                                                 | `bench_lf_eviction_scaling`                       | `bench_lf_eviction_scaling`           |
| Full-depth width-change reflow, 10k scrollback: `{live,compacted,compressed}/{widen,narrow,one_col}` IDs (Task 120.1)                                        | `reflow_full_depth`                               | `bench_reflow_full_depth`             |
| Full-depth reflow, 100k scrollback, `{live,compacted,compressed}/one_col` (opt-in: runs only when the filter names `100k`)                                   | `reflow_full_depth_100k`                          | `bench_reflow_full_depth_100k`        |
| Cluster-table sweep (`freminal-buffer/src/buffer/cluster_reclaim.rs`, `ClusterTable::reclaim`): IDs `sweep_plain/10000`, `sweep_clusters/10000`, `due_check` | `bench_cluster_reclaim`                           | `bench_cluster_reclaim`               |

**Two benchmarks in this file give unusable Criterion times.**
`bench_erase_display/erase_to_end_of_display_80x24` and
`…_from_home_80x24` ranged from -33% to +61% between rounds on a machine at
least 97% idle; the cursor-at-end case is roughly 93% buffer teardown, and the
from-home case was changed to return its buffer and is steadier but still not
fit to judge a small change. The cause is not known (`FUTURE_PLANS.md` B.93).
**No Criterion time from either is evidence** -- judge a change to ED 0 by the
Callgrind instruction counts, which repeat exactly.

Both `el0_wide_gap*` IDs time a plain EL 0 past column 0 over a wide-glyph
screen. They once timed EL 0's wide-character exception, which no longer
exists, so counts recorded before commit `50688efd` are not comparable with
counts taken after it.

## freminal-terminal-emulator/benches/buffer_benches.rs

Group IDs in this file match their defining function names 1:1, except
`bench_flood_pipeline` (group `flood_pipeline`) and
`bench_scrolled_back_output` (group `scrolled_back_output`).

| Change area                                                                                                                                                                          | Group ID / function                                                                                                                                             |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ANSI parser — plain text                                                                                                                                                             | `bench_parse_plain_text`                                                                                                                                        |
| ANSI parser — SGR-heavy                                                                                                                                                              | `bench_parse_sgr_heavy`                                                                                                                                         |
| ANSI parser + handler — SGR decorations (51–55, 60–65, 73–75 set and cleared across a screen)                                                                                        | `bench_parse_sgr_decorations`                                                                                                                                   |
| ANSI parser — kitty graphics APC (chunked transmission)                                                                                                                              | `bench_parse_kitty_apc_chunks`                                                                                                                                  |
| ANSI parser — OSC-heavy output (OSC 8 hyperlinks; prompts with OSC 133/2/7; OSC 21 `transparent_background_colorN` keys, parser only)                                                | `bench_parse_osc_heavy` (IDs `hyperlinks`, `prompts`, `transparent_colours`)                                                                                    |
| ANSI parser — long OSC bodies: 1 MiB OSC 52 (`osc52_1mib`, `osc52_1mib_reads_4096` in 4 KiB reads), 64 OSC 5113 packets, UTF-8 titles, S8C1T, 4 MiB over cap                         | `bench_parse_osc_bulk` (also `osc5113_packets`, `osc2_utf8_titles`, `osc2_utf8_titles_s8c1t`, `osc52_s8c1t`, `osc_oversize_4mib`)                               |
| ANSI parser — Sixel decode (`parse_sixel`, 400x300)                                                                                                                                  | `bench_parse_sixel`                                                                                                                                             |
| ANSI parser + handler — CUP writes (TUI redraw)                                                                                                                                      | `bench_parse_cup_writes`                                                                                                                                        |
| ANSI parser + handler — insert mode (IRM), mid-row and wrapping, ASCII and wide (IDs `mid_row_{ascii,wide}`, `wrapping_{ascii,wide}`, `replace_mid_row_ascii`, `keystrokes_ascii`)   | `bench_parse_insert_mode`                                                                                                                                       |
| ANSI parser + handler — bursty PTY chunking                                                                                                                                          | `bench_parse_bursty`                                                                                                                                            |
| ANSI parser + handler — CUB (default modes; `?45` on a soft-wrapped screen)                                                                                                          | `bench_parse_cursor_back` (IDs `default_modes_80x24`, `reverse_wrap_45_soft_wrapped_80x24`)                                                                     |
| `handle_incoming_data` (UTF-8 reassembly + parse)                                                                                                                                    | `bench_handle_incoming_data`                                                                                                                                    |
| Key input encoding (`KeyEvent::encode`, legacy and kitty keyboard)                                                                                                                   | `bench_encode_key` (IDs `legacy_mix`, `kkp_mix`, `kkp_full_mix`)                                                                                                |
| Data flatten for GUI (`data_and_format_data_for_gui`)                                                                                                                                | `bench_data_and_format_for_gui`                                                                                                                                 |
| `build_snapshot()` — dirty/clean/partial-dirty paths                                                                                                                                 | `bench_build_snapshot` (see #405 Part C table above for `build_snapshot_80x24_partial_dirty`)                                                                   |
| `build_snapshot()` with 10k-row scrollback                                                                                                                                           | `bench_build_snapshot_with_scrollback`                                                                                                                          |
| `build_snapshot()` partial-dirty after EL 2 on row 11, over one soft-wrapped logical line vs. 24 separate ones (`build_snapshot_80x24_after_el2_{wrapped,unwrapped}`)                | `bench_snapshot_after_el2` (group `bench_build_snapshot`)                                                                                                       |
| `build_snapshot()` with 0 / 500 / 10,000 command blocks (clean and text-change paths; the `Arc<[CommandBlock]>` generation cache)                                                    | `bench_build_snapshot_command_blocks`                                                                                                                           |
| `build_snapshot()` with 0 / 8 / 64 visible kitty image placements and a 10x5 Unicode-placeholder block (clean and text-change paths; sparse placement list, run and image-map build) | `bench_build_snapshot_images` (IDs `clean/{0,8,64}`, `text_change/{0,8,64}`, `placeholder/1x10x5`)                                                              |
| Kitty graphics placement burst (64 `a=p` puts, coexisting vs distinct `p=` ids, through `handle_incoming_data`)                                                                      | `bench_kitty_place` (IDs `p0`, `pN`)                                                                                                                            |
| Kitty chunked retransmission of a placed image (4-chunk `a=T`, snapshot built after every chunk, through `handle_incoming_data`)                                                     | `bench_kitty_chunked_retransmit` (ID `four_chunks_snapshot_each`)                                                                                               |
| Paced reply stream (per-pass cost of the pump with no source; 64 chunks of ~5.5 KiB drained to an unbounded channel)                                                                 | `bench_paced_replies` (IDs `pump_idle`, `drain_64_chunks`)                                                                                                      |
| PTY reply path (queries answered through the bounded reply queue and byte budget, via `handle_incoming_data`)                                                                        | `bench_reply_path` (IDs `queries_mixed_4096`, `text_only_4096` control)                                                                                         |
| Text insertion over image cells (full 24x80 screen of text written over 8 placements, through `handle_incoming_data`)                                                                | `bench_insert_text_over_images` (ID `full_screen_8_placements`)                                                                                                 |
| Alternate-screen transition, end-to-end (parser -> handler -> `build_snapshot`, cache-invalidation tax on `previous_visible_snap`)                                                   | `bench_alt_screen_transition_e2e`                                                                                                                               |
| Real-world scrollback memory (bytes/line, colored corpora)                                                                                                                           | `scrollback_memory_realworld_build_output` / `scrollback_memory_realworld_ls_color` (bare ids, no group; defining function `bench_scrollback_memory_realworld`) |
| Sustained output at default 10,000-row capacity (`seq 1 200` burst through `handle_incoming_data`, Task 125.12)                                                                      | `bench_sustained_output_at_capacity` (ID `seq_200_burst`)                                                                                                       |
| Flood pipeline: parse + buffer work + one `build_snapshot()` per drain, 124x31, full scrollback (gate on both IDs; see below)                                                        | `bench_flood_pipeline` (IDs `flood_pipeline/seq_batch64`, `flood_pipeline/seq_batch1`)                                                                          |
| The same flood drain while the view is scrolled back 200 rows into history (the offset is requested before every drain)                                                              | `scrolled_back_output` (IDs `seq_batch64`, `seq_batch1`; defining function `bench_scrolled_back_output`)                                                        |
| Cutting the search corpus on the PTY thread (`TerminalHandler::search_corpus`, `SearchCorpus`, the full flatten under it), 124x50, full scrollback, by storage state                 | `bench_search_corpus` (IDs `live/10000`, `compacted/10000`, `compressed/10000`)                                                                                 |
| The same at the 100,000-row maximum (opt-in: runs only when the filter names `100k`)                                                                                                 | `bench_search_corpus_100k` (IDs `live/100000`, `compacted/100000`, `compressed/100000`)                                                                         |
| Cluster-table interning and the post-call backstop (`cluster_table.rs`, `TerminalState::handle_incoming_data`), plus the write-path benches above                                    | `bench_cluster_text` (IDs `distinct_clusters_4096`, `repeated_cluster_4096`, `text_sizing_clock_1000`)                                                          |
| Cluster-table memory under a 20,000-redraw text-sizing clock: prints entries, bytes and RSS (a probe, not a timing; runs when the filter is empty or names it)                       | `cluster_clock_probe` (bare function, no group)                                                                                                                 |
| Hints: targets of one window (`hints::find_hints`), and `hints::presences`, at 200x50 and 400x100                                                                                    | `bench_hint_targets` (IDs `{prose,dense_targets,dense_links,one_link_resent,one_link_resent_within_limit,over_limit,presence_676,presence_resent}/<size>`)      |

`bench_flood_pipeline` measures the whole per-drain work of the PTY consumer
at a 124x31 grid whose scrollback is already at capacity: the parse and buffer
work for the chunks of one drain plus one `build_snapshot()` and its drop.
`flood_pipeline/seq_batch64` is a full drain (64 chunks per snapshot);
`flood_pipeline/seq_batch1` is one chunk per snapshot, which approximates the
snapshot frequency of a real window. A change on the PTY / parser / buffer /
snapshot path should run both IDs, because the snapshot build is amortised over
64x fewer bytes in `seq_batch1`.

`bench_parse_insert_mode`'s `wrapping_ascii` and `wrapping_wide` IDs did
different work before insert mode learned to wrap, so read them as absolute
costs and never as a change measured across that fix. `replace_mid_row_ascii`
is the non-insert control, and `keystrokes_ascii` feeds one byte per
`handle_incoming_data` call; the fixtures settle through `parser.push` and
`process_outputs` so Callgrind counts only the measured call.

Every `build_snapshot` fixture in `buffer_benches.rs` acknowledges its setup
reflow (the file's `settle_setup_reflow` helper, which calls
`TerminalEmulator::acknowledge_reflow`), because the GUI acknowledges every
reflow on its next frame: each measures the steady state, with no reflow log on
the snapshot. `build_snapshot_80x24_clean_pending_reflow` is the one exception
and isolates the unacknowledged cost:

| Group ID               | ID                                          | What it isolates                                                                                                                               |
| ---------------------- | ------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `bench_build_snapshot` | `build_snapshot_80x24_clean_pending_reflow` | `build_snapshot_80x24_clean` without the acknowledgement: the per-snapshot cost of a pending reflow, between a resize and the GUI's next frame |

## freminal/benches/render_loop_bench.rs

Group IDs in this file frequently do NOT match the defining function
name (the historical `feed_data_*` / `build_snapshot_*` naming in the
old catalog referred to `BenchmarkId` labels or stale names, not the
actual group IDs — corrected below).

| Change area                                                                                                                                                                                                                     | Group ID                                                                                                                                                           | Defining function                  |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------- |
| Data-feed, plain-text incremental (scrolling shell)                                                                                                                                                                             | `render_terminal_text`                                                                                                                                             | `bench_feed_data_incremental`      |
| Data-feed, ANSI/SGR-heavy (dense TUI)                                                                                                                                                                                           | `render_terminal_text_ansi_heavy`                                                                                                                                  | `bench_feed_data_ansi_heavy`       |
| Data-feed, bursty chunking pattern                                                                                                                                                                                              | `render_terminal_text_bursty`                                                                                                                                      | `bench_feed_data_bursty`           |
| `build_snapshot()` after an ANSI-heavy feed                                                                                                                                                                                     | `render_terminal_text_snapshot`                                                                                                                                    | `bench_build_snapshot_after_feed`  |
| ArcSwap store/load (snapshot transport)                                                                                                                                                                                         | `render_terminal_text_arcswap`                                                                                                                                     | `bench_arcswap_roundtrip`          |
| Glyph shaping, ligatures on/off, cache hit, partial-dirty                                                                                                                                                                       | `shaping_ligatures`                                                                                                                                                | `bench_shaping_ligatures`          |
| Fold-placeholder line shaping (Task 72.10)                                                                                                                                                                                      | `shape_placeholder_line`                                                                                                                                           | `bench_shape_placeholder_line`     |
| Background vertex-instance build (80x24, 200x50)                                                                                                                                                                                | `instanced_bg`                                                                                                                                                     | `bench_bg_instances`               |
| Foreground vertex-instance build (80x24, 200x50)                                                                                                                                                                                | `instanced_fg`                                                                                                                                                     | `bench_fg_instances`               |
| Background vertex instances, all-rows-vs-one-row headroom (#405 Part C)                                                                                                                                                         | `instanced_bg_partial_dirty`                                                                                                                                       | `bench_bg_instances_partial_dirty` |
| Foreground vertex instances, all-rows-vs-one-row headroom (#405 Part C)                                                                                                                                                         | `instanced_fg_partial_dirty`                                                                                                                                       | `bench_fg_instances_partial_dirty` |
| Foreground cold-atlas rasterization                                                                                                                                                                                             | `instanced_fg_atlas_rasterization`                                                                                                                                 | `bench_fg_atlas_rasterization`     |
| Background instances for indexed-colour output; `build_bg_instances_transparent_colours/{80x24,200x50}` is the listed transparent-background-colour path (OSC 21, `[ui] transparent_background_colors`) in a translucent window | `instanced_bg_indexed` (IDs `build_bg_instances/*`, `build_bg_instances_transparent_colours/*`)                                                                    | `bench_bg_instances_indexed`       |
| Snapshot to render instances for decorated text (underline styles, frame, encircle, overline, ideogram lines) and superscript/subscript text, 80x24                                                                             | `render_sgr_decorations` (IDs `decorated_80x24`, `super_subscript_80x24`)                                                                                          | `bench_render_sgr_decorations`     |
| Chrome style build (`build_visuals`, theme/profile switch cost)                                                                                                                                                                 | `build_visuals`                                                                                                                                                    | `bench_build_visuals`              |
| Kitty image animation frame-tick selection                                                                                                                                                                                      | `image_animation_tick`                                                                                                                                             | `bench_image_animation_tick`       |
| Kitty image-quad vertex generation                                                                                                                                                                                              | `build_image_verts`                                                                                                                                                | `bench_build_image_verts`          |
| Shaping across frames with a persistent cache: identical redraw, one-line scroll, half-screen rewrite (Task 124 run cache)                                                                                                      | `shaping_crossframe` (IDs `shape_visible_identical_redraw`, `shape_visible_scroll_by_one_line`, `shape_visible_persistent_fm_cache`)                               | `bench_shaping_crossframe`         |
| Damage decision, pane level, no GL: `build_bounded_damage` / `cursor_only_damage` via the hidden `damage_bench` seam                                                                                                            | `damage_decision` (IDs `cursor_only_steady_glide`, `bounded_row_and_cursor_move`, `bounded_scattered_rows`)                                                        | `bench_damage_decision`            |
| Damage decision, terminal-wide aggregation over four panes, no GL: `decide_frame_damage` via the same seam                                                                                                                      | `damage_decision` (IDs `unchanged_frame`, `aggregate_mixed_panes`)                                                                                                 | `bench_damage_decision`            |
| Dirty decision for one pane, no GL: `evaluate_frame_dirty_state` via the hidden `dirty_bench` seam                                                                                                                              | `damage_decision` (IDs `evaluate_dirty_steady_frame`, `evaluate_dirty_image_style_change`)                                                                         | `bench_damage_decision`            |
| Chrome-damage staging for a steady frame (samples, snapshot diff, buffer recycling) via the hidden `window_bench` seam                                                                                                          | `damage_decision` (ID `stage_chrome_steady_frame`)                                                                                                                 | `bench_damage_decision`            |
| Pointer-motion repaint gate for one `CursorMoved` (incl. the hover-target term) via the same `window_bench` seam                                                                                                                | `damage_decision` (IDs `pointer_gate_move_within_content`, `pointer_gate_move_into_fold_placeholder`)                                                              | `bench_damage_decision`            |
| Window-command drain for one frame over 4x4 panes (empty channels / one size report each) via the `window_bench` seam's `DrainFixture`                                                                                          | `damage_decision` (IDs `drain_window_commands_steady`, `drain_window_commands_reports`)                                                                            | `bench_damage_decision`            |
| Program-status attention drain over 4x4 panes (steady, one change) and one pane of 256 records (one state change, shifted by an eviction) via the `window_bench` seam                                                           | `damage_decision` (IDs `program_status_watch_steady`, `program_status_watch_one_change`, `program_status_watch_flood_256`, `program_status_watch_flood_evict_256`) | `bench_damage_decision`            |
| End-of-frame recording pass, one window of 4 tabs (off / recording, unchanged / a layout written each pass) via `RecordingPassFixture`                                                                                          | `damage_decision` (IDs `recording_pass_off`, `recording_pass_unchanged`, `recording_pass_changed`)                                                                 | `bench_damage_decision`            |

## freminal/benches/chrome_cost_bench.rs and pane_resolution_bench.rs

| Change area                                                                | Group ID / IDs                                                                             |
| -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| Chrome widget construction and tessellation cost (menu, 4 tabs, 3 borders) | `chrome` (`construct_4tabs_3borders`, `tessellate`)                                        |
| Pointer-motion pane resolution (pane tree layout, hit tests, highlight)    | `layout`, `iter_panes`, `split_borders`, `find`, `pane_at_pos`, `active_highlight_segment` |

The `pane_resolution_bench` IDs are nanosecond-scale and noisier than the 15% gate on a laptop;
use them for algorithmic shape within one run, not per-ID percentage deltas (see
`Documents/DESIGN_DECISIONS.md`, "Orchestration Extraction (Task 122)").

## Scrollback eviction at capacity (Task 125 `RowStore` remediation)

Once scrollback is full, every line feed runs
`Buffer::enforce_scrollback_limit`, which front-drains the row storage and
scans for unreferenced blocks and images. Task 125.10 found this is the whole
`sustained-output` CPU gap, and Tasks 125.13-125.16 (`RowStore`, logical row
numbers, O(evicted) eviction) must be measured against it. The groups below run
at the real default 10,000-row limit on a 124x31 grid. The timed unit is one
burst of 200 lines (a short text insert + CR + LF each); every LF evicts one
row. Each iteration builds a fresh at-capacity buffer in untimed setup, so the
scenario state (compressed blocks, prompt marks, image) cannot scroll off over
repeated bursts. They use only public `Buffer` / emulator API and never touch
`rows` / `row_cache` / `row_block_map`, so they compile across the refactor.
Baseline name: `before_125_rowstore`.

| Group ID                              | ID(s)                                              | What it isolates                                                                                                                                                                    |
| ------------------------------------- | -------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `bench_lf_eviction_at_capacity`       | `plain`                                            | Baseline eviction: front-drain of `rows` / `row_cache` / `row_block_map` and the `merge_cache` reset                                                                                |
| `bench_lf_eviction_at_capacity`       | `compressed`                                       | Whole scrollback compacted + LZ4-compressed first (the idle-tick entry points), so eviction hits compressed blocks (`gc_unreferenced_blocks`)                                       |
| `bench_lf_eviction_at_capacity`       | `prompts`                                          | OSC 133-style prompt mark + command block every 20 lines (`prune_evicted_marks` over ~500 marks)                                                                                    |
| `bench_lf_eviction_at_capacity`       | `image`                                            | One inline image mid-scrollback (`image_store.retain_referenced` rescans every live cell per eviction)                                                                              |
| `bench_lf_eviction_scaling`           | `plain/1000`, `plain/10000`, `plain/50000`         | Scrollback-limit sweep: O(retained rows) vs O(evicted rows). Flat across limits is the 125.15 acceptance criterion                                                                  |
| `bench_sustained_output_at_capacity`  | `seq_200_burst`                                    | End to end: `seq 1 200` bytes (`\r\n`) through `handle_incoming_data` on an at-capacity emulator; the Task 125.10 `sustained-output` path                                           |
| `bench_lf_eviction_long_run`          | `plain/10000`                                      | One buffer across 2x the live row count of line feeds, so `RowStore` compaction (every ~5,000 evictions) is inside the measurement                                                  |
| `bench_build_snapshot_command_blocks` | `clean/{0,500,10000}`, `text_change/{0,500,10000}` | `build_snapshot` with N OSC 133 command blocks (one per row). The `Arc<[CommandBlock]>` is cached behind a buffer generation counter: `clean` and `text_change` must stay flat in N |

The at-capacity bursts never run long enough to reach `RowStore` compaction
(`max(live / 2, 64)` dead slots, about 5,000 evictions at the default limit),
so `bench_lf_eviction_long_run` exists to put it inside a measurement. Its
Criterion mean is the amortised cost per line feed; compaction is a stall inside
a single line feed, which a mean hides. Running the group therefore also prints
one `[burst-latency limit=N]` line per limit (10,000 and 50,000) with the mean,
median, p99 and worst 200-line burst, measured by the bench itself (a probe, not
a test: it asserts nothing). The probe only runs when the filter is empty or
names `long_run`. Read the worst-burst figure, not the mean, when judging a
change to compaction or to the `RowStore` layout.

Note: `bench_lf_heavy` / `bench_lf_heavy_bce` (4,100 LFs) no longer reach
capacity since the default scrollback rose to 10,000 (Task 118); they measure
buffer growth, not eviction. Use the groups above for eviction.

## freminal/benches/font_fallback_bench.rs

System font fallback, which finds a face for a codepoint that the primary, bundled and emoji
faces do not cover. The fixture is built once, outside timed code: a tempdir of 200 font files
made from the bundled fonts, loaded into a `fontdb::Database`. Run this bench for any change to
`gui/font_fallback_index.rs` or to the system-fallback part of `gui/font_manager.rs`
(`try_system_fallback`, `find_system_face_for_char`).

- **`fallback_index/build/200_faces`:** `FallbackIndex::build` over the fixture. This is the
  one-time cost paid by the background `freminal-font-index` thread.
- **`fallback_index/lookup/hit`:** a lookup the first face covers (`A`), the best case.
- **`fallback_index/lookup/miss`:** a lookup no face covers, which binary-searches every face
  and is the worst case.
- **`fallback_lookup/uncovered/walk`:** `FontManager::resolve_glyph` for a new uncovered
  codepoint with an empty index handle, so it takes the per-file walk.
- **`fallback_lookup/uncovered/index`:** the same with a ready handle. The gate is that
  `index` is at least 100× faster than `walk`.

The walk row scales with the bytes in the fixture, so compare it only with itself. The
`fallback_lookup` rows reach the fixture through the hidden
`FontManager::replace_font_database_for_bench` hook.

## freminal/benches/hidden_sizing_bench.rs

Hidden-tab sizing keeps every hidden pane at the grid it would have if its tab
were shown, so each frame computes and compares those grids and a window
resize reflows each hidden pane once after the size settles. The group drives
the real `HiddenSizing::frame` through the hidden `window_bench` seam
(`HiddenSizingFixture`): a `TabManager` of PTY-less panes with an injected
clock, and a stored snapshot standing in for each PTY thread's answer to a
resize. Group and IDs:

| Group ID        | ID                           | What it isolates                                                                                                                                                                                                                                                                                                                                                                                 |
| --------------- | ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `hidden_sizing` | `steady/1x1`                 | One `HiddenSizing::frame` in which nothing changed, with no hidden pane: the fixed cost of the per-frame call (recency, an empty target scan, a scheduler poll)                                                                                                                                                                                                                                  |
| `hidden_sizing` | `steady/16x4`                | The same unchanged frame over 16 tabs of 4 panes (60 hidden): target computation for every hidden pane and the comparison with the last set. The cost every frame pays whenever more than one tab is open                                                                                                                                                                                        |
| `hidden_sizing` | `follow_reflows/steady/16x4` | `follow_reflows_in_tabs` for one frame with nothing reflowed over 16 tabs of 4 panes (64 panes, hidden ones included): one snapshot load and one `ReflowLog::since` generation comparison per pane, nothing translated or sent. The cost every frame pays for keeping GUI row anchors on their text                                                                                              |
| `hidden_sizing` | `drag/16x4`                  | A whole simulated drag over 60 hidden panes: 120 frames at changing widths, the settle wait, then every dispatched resize answered by a stored snapshot until the queue is empty. Each iteration goes the other way from the last, so every one reflows every hidden pane exactly once. The batch size is the machine's (half the cores, 1 to 8), so the settle frame count is machine-dependent |
| `hidden_sizing` | `active_grid/4`              | The active pane loop's grid computation for one four-pane tab (`tab_pane_layout`, then `pane_content_rect` and `pane_grid` per pane)                                                                                                                                                                                                                                                             |

Read `steady/16x4` as a share of a 16.7 ms frame, and `drag/16x4` as the total
work of one drag (spread over the drag and the following settle, not a
per-frame cost). Neither is comparable across machines with a different core
count without noting the batch size.

The same file holds a second group, `pane_frame`, on the seam's `WindowFixture`
(one tab of four panes, 1200x800). Run it for any change to what a frame decides
per pane:

| Group ID     | ID                               | What it isolates                                                                                                                                                                                                                                                        |
| ------------ | -------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `pane_frame` | `steady/4`                       | One frame's pane geometry and damage decisions for one four-pane tab with nothing changed: `tab_pane_layout`, `pane_rects` and `pane_grid` per pane, the title bars' `refresh`, `decide_frame_damage`, the chrome staging, `decide_chrome_damage` and their composition |
| `pane_frame` | `inactive_title_change/4`        | The same after an inactive pane's title changed: its title bar cleans the new title, and `add_logical_damage` presents that bar's rectangle alone                                                                                                                       |
| `pane_frame` | `long_titles_change/4`           | The same after all four titles changed, each 4,096 bytes of printable ASCII: cleaning what each title bar can show of its title                                                                                                                                         |
| `pane_frame` | `long_invisible_titles_change/4` | The same with titles made only of characters removed before display, so each bar looks at as much of its title as it ever does                                                                                                                                          |
| `pane_frame` | `steady_blank_titles/4`          | A frame with nothing changed where all four titles are 4,096 bytes of invisible characters, so every bar shows its pane's folder: a snapshot load and a comparison of the title and path per pane                                                                       |
| `pane_frame` | `steady_folders/4`               | A frame with nothing changed where every title is `Terminal` and every bar shows its pane's folder, `/srv/projects`: a snapshot load and a comparison of the path per pane                                                                                              |
| `pane_frame` | `steady_long_folders/4`          | The same with a folder name of 4,095 characters: the most of a path that is compared                                                                                                                                                                                    |
| `pane_frame` | `long_folder_change/4`           | A frame after all four such folder names changed: the search, the copies and the cleaning of the name, and four bars' damage                                                                                                                                            |
| `pane_frame` | `long_folder_change_dearest/4`   | The same with a drive path that is mostly separators after a name of format characters, the dearest found                                                                                                                                                               |

## freminal/benches/tab_bar_bench.rs

Run this for any change to the tab bar: `show_tab_bar`, `tab_strip_layout`, `tab_drag`, the
overflow menu, or a tab's frame, label or close button. The chrome benches above draw a
synthetic row of buttons and cannot see any of it. This bench drives the real `show_tab_bar`
through the hidden `gui::tab_bar_bench` seam (`TabBarFixture`): a `PerWindowState` of PTY-less
tabs, with the bar in a top panel as `App::update` builds it and its action dropped. Pointer
presses and moves are synthetic egui events, so a drag is driven the same way on any version of
the bar.

One iteration is one frame: `ctx.run_ui` with the bar in it, then `ctx.tessellate` of the
shapes (the construct and tessellate rows of `chrome_cost_bench` taken together). The context
is warmed outside the timed region, the screen is 1280 pt wide at 1.0 pixels per point, and the
configuration is the default. Group and IDs:

| Group ID  | ID                   | What it isolates                                                                                                                                                                                  |
| --------- | -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tab_bar` | `few_tabs/4`         | Four tabs with short titles, no input: the usual bar                                                                                                                                              |
| `tab_bar` | `overflow/40`        | Forty tabs on 1280 pt, so the strip shows a window of them and the overflow button, no input                                                                                                      |
| `tab_bar` | `long_titles/8`      | Eight tabs with 200-character titles, each truncated to fit, no input                                                                                                                             |
| `tab_bar` | `mid_drag/8`         | Eight tabs and a live drag (set up outside the timing by a press and a move past the threshold); each iteration moves the pointer a few points, alternating, so the floating tab and the gap move |
| `tab_bar` | `groups/12`          | Twelve tabs in three groups (tabs 1-3, 5-7 collapsed, and 9-10), no input                                                                                                                         |
| `tab_bar` | `overflow_groups/40` | Forty tabs in three groups (tabs 1-9, 12-24, and 30-37 collapsed) on 1280 pt, with the overflow menu closed as in `overflow/40`, no input                                                         |

A base that predates a feature needs only the seam applied to compile this bench: the seam
documents exactly what it calls (`show_tab_bar`'s signature, `dragging_tab`, and the window
construction calls), and drops the bar's return value.

## freminal/benches/size_readout_bench.rs

Run this for any change to the size readout drawn while the window is resized
(`gui/chrome_paint/size_readout.rs`) or to what it is drawn with. It draws the real
`size_readout` through the hidden `gui::size_readout_bench` seam, alone on a 1280x800 pt screen in
the Modern style. One iteration is one frame: `ctx.run_ui`, then `ctx.tessellate`. Run it with
`cargo bench -p freminal --bench size_readout_bench`.

| Group ID       | ID         | What it isolates                                                                     |
| -------------- | ---------- | ------------------------------------------------------------------------------------ |
| `size_readout` | `empty`    | The same frame without the readout: subtract it to get what the readout itself costs |
| `size_readout` | `dragging` | A size that changes on every frame, so its text is laid out anew each time           |
| `size_readout` | `steady`   | One size, opaque: the frames drawn while the readout lingers                         |
| `size_readout` | `fading`   | One size at an opacity that changes on every frame                                   |

## freminal/benches/search_bench.rs

Extracting the text of a whole search corpus and matching a query against it. Run this for any change
to `gui/search_engine.rs` (`SearchText`, `CompiledQuery`), to `matches_to_highlights` in
`gui/search.rs`, or to how `SearchState` stores its matches. Run `search_frame` for a change to
`SearchState::step_corpus` / `advance_search`, `gui/search_worker.rs` or `gui/panes/reflow_anchors.rs`. The query IDs compile and scan text that is
already extracted, so a first search costs `extract` plus the query. The corpus comes from a real emulator with a full scrollback of colored log text at 124
columns, and is built outside the timed code: a change to how the corpus is **cut** is measured by
`bench_search_corpus` in `buffer_benches.rs`, and a change to the `SearchCorpus` layout needs both.
Run it with `cargo bench -p freminal --bench search_bench`.

| Group ID      | ID                       | What it isolates                                                                                   |
| ------------- | ------------------------ | -------------------------------------------------------------------------------------------------- |
| `search`      | `extract/10000`          | Turning the corpus into the text that searches scan, once per corpus                               |
| `search`      | `literal_hit/10000`      | A word on every row: the usual search                                                              |
| `search`      | `literal_miss/10000`     | A word on no row: the floor every search pays, since nothing is collected                          |
| `search`      | `regex_every_char/10000` | The pattern `.`: collecting matches up to the cap, where the scan stops                            |
| `search`      | `regex_heavy/10000`      | A counted repetition that matches nothing: the regex engine itself, which no match cap can shorten |
| `search`      | `highlights/10000`       | `matches_to_highlights` for the last screen over the matches of `.` (100,000, the cap)             |
| `search_100k` | the same six, `/100000`  | The 100,000-row maximum (opt-in: runs only when the filter names `100k`)                           |

`search_frame` times what search leaves on the GUI thread, one frame at a time. Its numbers count
**matches**, except `refresh`, which counts rows. Each ID asserts, outside the timing, that it reaches the
path it names.

| ID                                             | What it isolates                                                                       |
| ---------------------------------------------- | -------------------------------------------------------------------------------------- |
| `idle`                                         | A frame with search open and nothing new: the common case                              |
| `splice_closed`                                | Following a scroll with search closed: a control                                       |
| `splice/{1000,100000}`                         | A scroll below every match, the usual case: nothing is carried                         |
| `splice_all/{1000,100000}`                     | A scroll above every match, so all are carried. 100,000 needs a window 1,002 rows tall |
| `splice_unmerged/{1000,100000}`                | Three steps that do not merge                                                          |
| `accept/{1000,100000}`                         | Taking in an answer, with both walks of the match list run in full                     |
| `splice_and_accept/{1000,100000}`              | Both in one frame                                                                      |
| `refresh/{literal_hit,regex_heavy}/{10k,100k}` | Handing a new corpus to the search thread; 100k only when the filter names it          |

## freminal-windowing/benches/clipboard_routing_bench.rs

Every drawn frame passes egui's platform output through
`route_clipboard_commands`, which takes the commands the clipboard owns
(`CopyText`, `TextSelectionSettled`) out before egui-winit sees them. The group
drives the real function through the hidden `clipboard_bench` seam, with the
command list built in setup so only the routing is timed.
`ClipboardHost::dispatch` is not benched: the arboard backend opens the real OS
clipboard when constructed and the Wayland guest needs a live display. Group
and IDs:

| Group ID            | ID        | What it isolates                                                                                                |
| ------------------- | --------- | --------------------------------------------------------------------------------------------------------------- |
| `clipboard_routing` | `empty`   | Routing an empty command list: the steady-frame cost every drawn frame pays                                     |
| `clipboard_routing` | `typical` | One `CopyText` among three `OpenUrl` commands: the split into a selection write and the commands left for winit |

## freminal-terminal-emulator/benches/file_transfer_benches.rs

The kitty file-transfer protocol (OSC 5113), driven through
`TerminalState::handle_incoming_data` with a temporary home, the paced reply
pump and a drained reply channel. Session creation, consent and file setup are
untimed. Every file is 4 MiB (half compressible, half noise) in 4096-byte data
packets, and each ID asserts once, before measuring, that the transfer produced
the right bytes. Run it with
`cargo bench -p freminal-terminal-emulator --bench file_transfer_benches`.
Group `bench_file_transfer`; `receive_serve` and the rsync IDs are Unix-only (a
data request names the absolute path as the listing reported it, and there is
no wire form for a Windows path):

| ID                          | What it isolates                                                                                |
| --------------------------- | ----------------------------------------------------------------------------------------------- |
| `send_plain/4MiB`           | A send session writing the file through to the committed file at `finish`                       |
| `send_zlib/4MiB`            | The same with `zip=zlib`: inflate plus write                                                    |
| `receive_serve/4MiB`        | A receive session serving the file as data replies, drained                                     |
| `rsync_signature/4MiB`      | A send session offering an existing file as a delta: the signature of the old file              |
| `rsync_delta_apply/4MiB`    | Streaming a delta (a few blocks differ) in and committing the new file                          |
| `rsync_delta_generate/4MiB` | A receive session fed the client's signature producing the delta of the local file              |
| `chunk_parse/4096`          | One 4096-byte data packet parsed and written to a live session (per-iteration setup is untimed) |

## filedescriptor/benches/pipe_io.rs

The PTY thread's reads and writes go through the vendored `filedescriptor`
crate's `Read` / `Write` implementations (`portable-pty` hands the master side
out as a `FileDescriptor`). The group times that layer alone over an anonymous
pipe, so a change to the crate's I/O path (the length conversions, the error
handling, a `libc` or `windows-sys` upgrade) is measured without a PTY or a
child process. One chunk is written and drained at a time so the loop fits
every platform's default pipe buffer (about 4 KiB on Windows). No other
benchmark reaches this crate. Run it with
`cargo bench -p filedescriptor pipe_io`.

| Group ID  | ID                | What it isolates                                                                                                                                                                                                                                                                   |
| --------- | ----------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `pipe_io` | `write_read_4x4k` | One 4 KiB `write_all` then the `read_exact` that drains it, four times per run                                                                                                                                                                                                     |
| `pipe_io` | `poll_read_4x4k`  | A 4 KiB write, then a two-descriptor `poll` with no timeout (data pipe plus an idle pipe, as the PTY reader waits on the master and its wake pipe), then the read; four times per run. Unix only. The difference from `write_read_4x4k` is four waits (divide by 4 per read).      |

## freminal-terminal-emulator/benches/pty_read_channel_benches.rs

The channel that carries a pane's PTY reads from its reader thread to its
consumer thread, built by the constructor production uses
(`pty_read_channel`). Group `bench_pty_read_channel`, ID `drain_batch64_4k`:
2048 reads of 4096 bytes sent by a producer thread and drained as the consumer
does (one blocking receive, then up to 64 more), with no parsing. Run it with
`cargo bench -p freminal-terminal-emulator --bench pty_read_channel_benches`.

It measures the channel handoff alone and is **not** a regression gate. A base
that predates the bounded channel builds it after replacing the call with
`crossbeam_channel::unbounded()` and dropping `pty_read_channel` from the `use`
line. The gate for the channel is the end-to-end flood: the `#[ignore]`d
`flood_seq` and `flood_zeros` tests in `freminal/src/gui/pty.rs` (Unix only),
run with `cargo test --release -p freminal -- --ignored --nocapture --exact
gui::pty::tests::flood_seq` (and `flood_zeros`) against a base built the same
way, five interleaved passes each on a quiet machine, medians within 5%.

## freminal-terminal-emulator/benches/recording_benches.rs

The session recorder. The bench uses only the public recording API, so it
compiles against older commits. Run it with
`cargo bench -p freminal-terminal-emulator --bench recording_benches`, group
`bench_recording`:

| ID                      | What it isolates                                                                                                                                                                                  |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `write_pty_output/4MiB` | 1024 PTY-output events of 4096 bytes of colour text. One iteration starts a recording, emits every event, drops the handle and waits for the file to be finalised                                 |
| `write_tui_redraw/4MiB` | The same with full-screen redraw data                                                                                                                                                             |
| `write_mixed_small/10k` | 10,000 small keyboard, PTY input, mouse and resize events                                                                                                                                         |
| `emit_accepted/4KiB`    | Batches of 512 `emit` calls into a fresh recording, below the channel capacity, so every send is accepted: the PTY thread's per-event cost. Time is per batch of 512; throughput is events/second |
| `emit_under_load/4KiB`  | One `emit` while the writer drains concurrently. The writer is slower than the emitter, so most emits take the full-channel (drop) path; read it as the concurrent-load cost                      |

The `write_*` rows are the writer thread's drain time, where compression runs.
A deterministic drop-path bench would need the writer stalled, which the public
API cannot do. Gate a writer change with alternated before/after runs.

## Gate rules in this repo

The generic regression threshold lives in `performance-benchmarks`; the gate actually run in
this repo is tighter, and the v0.13.1 conformance work (Tasks 134-137, 152-159) learned the
following the hard way:

- **The gate is 5%, not the shared skill's 15%** (maintainer rule, confirmed on two interleaved
  passes). A row over 5%, confirmed on a re-run, is a stop for the maintainer — report it rather
  than optimising around it or widening the tolerance yourself.
- **`render_terminal_text_bursty` is read from alternated direct runs of the bench binary (with
  `CRITERION_HOME` set), never from `cargo bench`'s baseline comparison.** Comparison mode
  reports a double-digit regression (15-21% across the gate history) that direct runs of the
  same commit do not; the cause is Criterion's baseline loading interacting with the bench
  binary's own allocation pattern, not production code (Task 156 gate). Run the binary with
  `--bench`, or Criterion runs it in test mode and reports no timings:
  `CRITERION_HOME="$(mktemp -d)" target/release/deps/render_loop_bench-<hash> --bench render_terminal_text_bursty`.
  Use a fresh `CRITERION_HOME` for every run: with an earlier result in the directory, Criterion
  prints a baseline comparison again. Compare the runs' own timings.
- **`bench_idle_compaction_tick` / `bench_idle_compression_tick` are bimodal** on the maintainer's
  desktop — two stable clusters, not one noisy one. A single `cargo bench` comparison can land on
  either cluster on either side and report a swing that is only which cluster it hit. Gate these
  by alternating old and new binaries over several runs and reading the clusters, not a single
  comparison.
- **Some shaping/damage rows move a few percent from code layout alone**, with no change on
  their measured path. `shaping_ligatures/shape_visible_cache_hit` and
  `damage_decision/bounded_scattered_rows` have both done this repeatedly across the v0.13.1
  gate history. Settle these with alternated runs, and instruction counts if still ambiguous,
  before calling a result real or noise.
- **Every subtask that touches a crate on a benchmarked hot path gets its own gate before the
  next subtask starts** — including a new module with no behaviour change, or a dependency
  feature flag. Batching subtasks before gating loses the ability to attribute a regression to
  the one that caused it.
- **Quiet the machine before every capture, not just the first one.** Poll CPU pressure and idle
  time the way `assets/profiling/parity/capture-steady.sh`'s quiet check does: PSI `some avg10`
  below 2.00 and mean `vmstat` idle at least 90% before capturing. A run started on a machine
  that never went quiet is unusable; it is not something to discount after the fact.
- **Cold shaping rows since harfrust 0.15.** Rows that build a fresh `FontManager` on every
  iteration (`shaping_ligatures/shape_visible_clusters`, `shape_placeholder_line/*`, and any
  similar row) include harfrust's per-face lookup-accelerator build. That step made them much
  slower when harfrust moved from 0.12 to 0.15, and the maintainer accepted the cost (see
  `Documents/DESIGN_DECISIONS.md`, the harfrust entry). Compare these rows only against a base
  that already uses harfrust 0.15 or later, and do not flag that step again.

## Where the rest of the policy lives

The before/after capture procedure, the 15% regression threshold,
the recording-format table, the "add a benchmark first if none
exists" rule, and the stop-and-ask cases all live in the shared
`performance-benchmarks` skill. This skill exists only to map
freminal code areas to bench files; the policy on what to do with
that information is generic.
