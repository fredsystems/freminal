// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Buffer construction, reset, prompt-row tracking, and internal invariant
//! checking for [`Buffer`].

use super::command_block_log::BlockRemap;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::SystemTime;

use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cluster_table::ClusterTable,
    command_block::{CommandBlock, CommandBlockId},
    cursor::CursorState,
    format_tag::FormatTag,
    ftcs::{FinishStatus, MarkerKey, MarkerOrigin},
    modes::{decawm::Decawm, declrmm::Declrmm, decom::Decom, lnm::Lnm},
    row_number::RowNumber,
    word_characters::WordCharacters,
};

use crate::{
    image_store::ImageStore,
    placement_store::PlacementStore,
    row::{Row, RowJoin, RowOrigin},
};

use super::command_block_log::CommandBlockLog;
#[cfg(debug_assertions)]
use crate::buffer::ParkedScreen;
use crate::buffer::{
    Buffer, CommandBlocksGeneration, HistoryEpoch, HistoryWidth, RowStore, WrapState,
};
#[cfg(debug_assertions)]
use conv2::ValueFrom;

impl Buffer {
    /// Generate default tab stops at every 8 columns for the given width.
    pub(in crate::buffer) fn default_tab_stops(width: usize) -> Vec<bool> {
        let mut stops = vec![false; width];
        for i in (8..width).step_by(8) {
            stops[i] = true;
        }
        stops
    }

    /// Creates a new Buffer with the specified width and height.
    #[must_use]
    pub fn new(width: usize, height: usize) -> Self {
        // Start with a single blank row.  The buffer grows dynamically as
        // content is written.  Pre-allocating `height` empty rows caused the
        // visible area to always contain `height` rows, most of which were
        // blank — the GUI's stick_to_bottom would then display those trailing
        // blank rows instead of the actual content at the top.
        let rows = std::iter::once(Row::new(width)).collect();

        Self {
            rows,
            merge_cache: None,
            row_epoch_counter: 0,
            width,
            height,
            cursor: CursorState::default(),
            wrap_state: WrapState::Settled,
            current_tag: FormatTag::default(),
            // Compiled-in fallback used when no config value is supplied; kept
            // in sync with `ScrollbackConfig::default` (both were raised
            // from 4000 to 10000 — see that impl for the data-backed rationale).
            scrollback_limit: 10_000,
            url_detection: UrlDetection::Enabled,
            word_characters: Arc::new(WordCharacters::default()),
            kind: BufferType::Primary,
            parked_primary: None,
            parked_alternate: None,
            next_alt_base: RowNumber::ALTERNATE_BASE,
            history_epoch: HistoryEpoch::default(),
            history_width: HistoryWidth::Current,
            pending_reflow_remap: None,
            saved_cursor: None,
            lnm_enabled: Lnm::LineFeed,
            wrap_enabled: Decawm::AutoWrap,
            preserve_scrollback_anchor: false,
            scroll_region_top: 0,
            scroll_region_bottom: height.saturating_sub(1),
            scroll_region_left: 0,
            scroll_region_right: width.saturating_sub(1),
            declrmm_enabled: Declrmm::Disabled,
            tab_stops: Self::default_tab_stops(width),
            decom_enabled: Decom::NormalCursor,
            image_store: ImageStore::new(),
            placements: PlacementStore::new(),
            prompt_rows: Vec::new(),
            command_blocks: CommandBlockLog::new(),
            blocks: HashMap::new(),
            next_block_id: 0,
            decompress_scratch: Vec::new(),
            clusters: ClusterTable::new(),
            cluster_marks: None,
        }
    }

    /// Full terminal reset (RIS — Reset to Initial State).
    ///
    /// Restores the buffer to its initial startup state:
    /// - Clears all screen content and scrollback
    /// - Resets cursor to home position (0,0)
    /// - Resets all character attributes
    /// - Resets scroll region to full screen
    /// - Resets tab stops to default 8-column positions
    /// - Exits alternate buffer if active
    ///
    /// Preserves `width`, `height`, and `scrollback_limit` (terminal geometry
    /// and user configuration).
    ///
    /// Also preserves the cluster table ([`Buffer::clusters`]). RIS discards
    /// every row of both screens, but a `TChar::Cluster` id can still be held
    /// outside the rows (the snapshot-level flatten caches, published
    /// snapshots), which a reset cannot reach; a fresh table would issue those
    /// raw ids again and let a stale id resolve to the wrong text. The kept
    /// table never reissues a raw id, and the next
    /// [`Buffer::reclaim_clusters`] sweep frees what the discarded rows held.
    ///
    /// Row numbers are never reset: the fresh screen is numbered from past the
    /// last row number issued on the screen being discarded, so a stale
    /// [`RowNumber`] can never alias a post-reset row.
    pub fn full_reset(&mut self) {
        // The primary namespace continues past the primary content being
        // discarded (which, on the alternate screen, is parked in
        // `parked_primary`); the alternate namespace continues past whichever
        // alternate store is being discarded, the live one or the parked one,
        // so alternate numbering stays monotonic across the reset.
        //
        // The alternate screen is only ever entered through
        // `switch_to_alternate`, which parks the primary store, so on the
        // alternate screen it is always present. If that invariant were ever
        // broken the primary numbering is unrecoverable; the fallback
        // restarts it at zero, which can alias only numbers held outside the
        // buffer, and RIS clears every such holder (the marks below, the
        // handler's kitty placements).
        self.debug_assert_screen_parking();
        let primary_next = match self.kind {
            BufferType::Alternate => self
                .parked_primary
                .as_ref()
                .map_or(RowNumber::ZERO, |parked| parked.rows.next_number()),
            BufferType::Primary => self.rows.next_number(),
        };
        let discarded_alternate_next = match self.kind {
            BufferType::Alternate => Some(self.rows.next_number()),
            BufferType::Primary => self
                .parked_alternate
                .as_ref()
                .map(|parked| parked.rows.next_number()),
        };
        if let Some(next) = discarded_alternate_next {
            self.next_alt_base = self.next_alt_base.max(next);
        }
        self.rows = RowStore::from_rows_at(primary_next, [Row::new(self.width)]);
        // Every row of the old history is gone, not evicted.
        self.history_epoch.advance();
        self.history_width = HistoryWidth::Current;
        // The row cache above was just replaced wholesale
        // with fresh, unrelated content — a stale `merge_cache` (even one
        // whose `fp` coincidentally still matches, e.g. an unchanged
        // width/height reset) must not be reused against it.
        self.merge_cache = None;
        // Discard every compressed block and reset the per-row
        // id counter alongside the row reset above (which already reset the
        // per-row block map) — a full
        // reset wipes all scrollback, so no compressed content survives it.
        self.blocks.clear();
        self.next_block_id = 0;
        self.cursor = CursorState::default();
        self.settle_wrap();
        self.current_tag = FormatTag::default();
        self.kind = BufferType::Primary;
        self.parked_primary = None;
        self.parked_alternate = None;
        self.saved_cursor = None;
        self.lnm_enabled = Lnm::LineFeed;
        self.wrap_enabled = Decawm::AutoWrap;
        self.preserve_scrollback_anchor = false;
        self.scroll_region_top = 0;
        self.scroll_region_bottom = self.height.saturating_sub(1);
        self.scroll_region_left = 0;
        self.scroll_region_right = self.width.saturating_sub(1);
        self.declrmm_enabled = Declrmm::Disabled;
        self.tab_stops = Self::default_tab_stops(self.width);
        self.decom_enabled = Decom::NormalCursor;
        self.image_store.clear();
        // Both screens' placements go with their image stores: the active
        // store is cleared here and the parked one was dropped above.
        self.placements.clear();
        self.prompt_rows.clear();
        self.command_blocks.clear();
        self.pending_reflow_remap = None;

        #[cfg(debug_assertions)]
        self.debug_assert_full_scan();
    }

    /// Record the current cursor row as a prompt-start marker.
    ///
    /// Called by `TerminalHandler` when an OSC 133 `PromptStart` fires.
    ///
    /// The marks are kept in ascending row order, so a mark for a row above
    /// an older one (the cursor moved up before the prompt was drawn) goes in
    /// front of it. The order is what lets a row remap that starts at some
    /// row find the marks it can reach by binary search.
    pub fn mark_prompt_row(&mut self) {
        let row = self.cursor_row_number();
        let at = self.prompt_rows.partition_point(|&mark| mark <= row);
        self.prompt_rows.insert(at, row);
    }

    /// Logical row numbers of all recorded prompt-start markers.
    ///
    /// Stable across scrollback eviction: a number is never rewritten, it
    /// simply falls below [`Buffer::row_base`] once its row is evicted
    /// (convert with [`Buffer::row_index_of`], which yields `None` for such a
    /// number). Ascending, with the primary screen's marks before the
    /// alternate screen's.
    #[must_use]
    pub fn prompt_rows(&self) -> &[RowNumber] {
        &self.prompt_rows
    }

    /// Drop the prompt marks and command blocks whose rows have been evicted.
    ///
    /// Called after every front eviction. Row numbers are stable, so nothing
    /// is rewritten: this only trims the leading run of marks that now lie
    /// below [`Buffer::row_base`] (O(1) when there is nothing to trim). A
    /// block is dropped when its *prompt* row is evicted, as before.
    ///
    /// Prompt marks are ascending, so the evicted ones are a leading run.
    /// Command blocks are in the order they fired, which is not always
    /// ascending, so a stale block behind a retained one stays until the
    /// retained one is itself evicted; consumers must filter with
    /// [`Buffer::row_index_of`] / `RowNumber::rows_after`.
    ///
    /// Only marks in the same namespace as the active store are considered:
    /// primary marks held while the alternate screen is up are not "below"
    /// the alternate base, they are simply another screen's.
    pub(in crate::buffer) fn prune_evicted_marks(&mut self) {
        self.prune_marks_below(self.rows.base());
    }

    /// [`Self::prune_evicted_marks`] against an explicit `base`, for the one
    /// case where rows are evicted from a store other than the active one: a
    /// resize on the alternate screen shrinks the parked primary store.
    pub(in crate::buffer) fn prune_marks_below(&mut self, base: RowNumber) {
        let evicted = |row: RowNumber| row.is_alternate() == base.is_alternate() && row < base;

        let stale = self
            .prompt_rows
            .iter()
            .take_while(|&&row| evicted(row))
            .count();
        if stale > 0 {
            self.prompt_rows.drain(..stale);
        }

        while self
            .command_blocks
            .front()
            .is_some_and(|block| evicted(block.prompt_start_row))
        {
            self.command_blocks.pop_front();
        }
    }

    /// Forget every mark at or past `next` in the active screen's namespace:
    /// rows that no longer exist and whose numbers are about to be issued
    /// again.
    ///
    /// Called after trailing blank padding rows are popped
    /// ([`RowStore::pop`] re-issues a popped row's number). A prompt mark on a
    /// popped row is dropped, as is a command block that started there; a
    /// later boundary of a surviving block that fell on a popped row is
    /// clamped to the last row that still exists, the way an erased range is
    /// (`drop_command_blocks_in_visible_window`).
    pub(in crate::buffer) fn prune_marks_from(&mut self, next: RowNumber) {
        let gone = |row: RowNumber| row.is_alternate() == next.is_alternate() && row >= next;

        // Marks are ascending and only the ones that can name a popped row are
        // visited: a screen returning from being parked pops padding, whose
        // cost must not grow with the history.
        let first = self.prompt_rows.partition_point(|&row| row < next);
        let past = first
            + self.prompt_rows[first..]
                .iter()
                .take_while(|&&row| gone(row))
                .count();
        self.prompt_rows.drain(first..past);

        // There is always a row below `next` (padding is only popped down to
        // the cursor row), but `base` is a safe floor regardless.
        let last_surviving = next.offset(-1).max(self.rows.base());
        self.command_blocks.remap_rows_from(next, |block| {
            if gone(block.prompt_start_row) {
                return BlockRemap::Drop;
            }
            let clamp = |row: RowNumber| if gone(row) { last_surviving } else { row };
            block.command_start_row = block.command_start_row.map(clamp);
            block.output_start_row = block.output_start_row.map(clamp);
            block.end_row = block.end_row.map(clamp);
            BlockRemap::Keep
        });
    }

    /// Forget every mark that belongs to the alternate screen: the alternate
    /// screen's rows are discarded when it is left, so a mark in that
    /// namespace has nothing left to point at.
    ///
    /// A block that started on the primary screen but recorded a later
    /// boundary on the alternate screen keeps its primary fields and loses the
    /// alternate ones.
    ///
    /// Note the interplay for a block finished while on the alternate screen:
    /// [`Buffer::finish_command_block`] stamps `finished_at` and `exit_code`
    /// and sets `end_row` to an alternate number, so clearing `end_row` here
    /// leaves a block that is finished (`finished_at.is_some()`, so its status
    /// is not `Running`) but has `end_row == None`. Consumers keyed on
    /// `end_row` therefore see it as having no row extent (not foldable,
    /// gutter extends to the running extent), and the close guard, which
    /// reads `status()` plus `output_start_row.is_some()`, does not treat it
    /// as running because `status()` comes from `finished_at`. A cleared
    /// `output_start_row` likewise means "no recorded output". Openness is
    /// decided by `finished_at` ([`CommandBlock::is_open`]), so such a block
    /// stays finished: a later `A`, `N` or `D` carrying its key does not
    /// match it, and it is not counted as open.
    pub(in crate::buffer) fn drop_alternate_marks(&mut self) {
        // Alternate marks are only ever recorded while the alternate screen
        // is active (a mark takes the active store's row number), and they
        // are dropped when it is left, so they are never followed by a
        // primary mark: in `prompt_rows` they form a suffix, and the last
        // element tells whether there are any.
        if self
            .prompt_rows
            .last()
            .is_some_and(|row| row.is_alternate())
        {
            self.prompt_rows.retain(|row| !row.is_alternate());
        }
        debug_assert!(
            !self.prompt_rows.iter().any(|row| row.is_alternate()),
            "alternate prompt marks must form a suffix of prompt_rows"
        );

        // A block's later boundaries can land on the alternate screen while
        // the block itself is older (a block opened on the primary and
        // continued under it), so the blocks have no such order. What they do
        // have is the log's generation: it was checkpointed free of alternate
        // marks when the alternate screen was entered, and any change since
        // advances it. Only then is a scan needed -- and the log is only
        // rewritten if the scan finds something, because rewriting
        // invalidates the snapshot's cached copy of the blocks.
        if self.command_blocks.changed_since_checkpoint() {
            if self.command_blocks_have_alternate_marks() {
                self.command_blocks.retain_mut(|block| {
                    if block.prompt_start_row.is_alternate() {
                        return false;
                    }
                    for field in [
                        &mut block.command_start_row,
                        &mut block.output_start_row,
                        &mut block.end_row,
                    ] {
                        if field.is_some_and(RowNumber::is_alternate) {
                            *field = None;
                        }
                    }
                    true
                });
            }
            self.command_blocks.checkpoint();
        }
    }

    /// Whether any command block names a row in the alternate namespace.
    /// O(blocks); see [`Self::drop_alternate_marks`] for when it is needed.
    fn command_blocks_have_alternate_marks(&self) -> bool {
        self.command_blocks.iter().any(|block| {
            block.prompt_start_row.is_alternate()
                || [
                    block.command_start_row,
                    block.output_start_row,
                    block.end_row,
                ]
                .into_iter()
                .any(|field| field.is_some_and(RowNumber::is_alternate))
        })
    }

    /// The mark bookkeeping around the alternate screen: while the primary
    /// screen is active no mark names an alternate row, and while the
    /// alternate is active a log that is unchanged since its checkpoint holds
    /// none either (the guard [`Self::drop_alternate_marks`] relies on).
    /// O(marks), debug-only.
    #[cfg(debug_assertions)]
    fn debug_assert_alternate_marks(&self) {
        let alt_prompts = self.prompt_rows.iter().any(|row| row.is_alternate());
        let alt_blocks = self.command_blocks_have_alternate_marks();
        match self.kind {
            BufferType::Primary => debug_assert!(
                !alt_prompts && !alt_blocks,
                "the primary screen is active but an alternate-namespace mark survives"
            ),
            BufferType::Alternate => debug_assert!(
                !alt_blocks || self.command_blocks.changed_since_checkpoint(),
                "the command-block log is unchanged since its checkpoint but holds alternate marks"
            ),
        }
        // Prompt marks are kept in row order, which the lookups rely on.
        debug_assert!(
            self.prompt_rows.is_sorted(),
            "the prompt marks are out of row order"
        );
        // Alternate prompt marks form a suffix: none is followed by a
        // primary one.
        let first_alt = self.prompt_rows.iter().position(|row| row.is_alternate());
        if let Some(first_alt) = first_alt {
            debug_assert!(
                self.prompt_rows[first_alt..]
                    .iter()
                    .all(|row| row.is_alternate()),
                "a primary prompt mark follows an alternate one"
            );
        }
    }

    /// Drop prompt-row markers and command blocks whose `prompt_start_row`
    /// falls within the retained-index range `[visible_start, visible_end)`
    /// of the active screen, and clamp surviving blocks whose later row
    /// fields fell inside the erased range.
    ///
    /// The range is converted to logical row numbers first, so only marks on
    /// the active screen can match: erasing the alternate screen (ED 2) never
    /// touches a primary-screen block.
    ///
    /// Called from [`Buffer::erase_display`] (CSI 2J) so that the duration
    /// overlay and command-block gutters do not continue to point at rows
    /// that the user just blanked with `clear`.
    ///
    /// Blocks anchored entirely in scrollback (`prompt_start_row <
    /// visible_start`) survive untouched.  Blocks anchored on screen are
    /// dropped wholesale; partial-scrollback / partial-visible blocks have
    /// their `command_start_row`, `output_start_row`, and `end_row` clamped
    /// back to the last surviving row when those fields land inside the
    /// erased range.
    pub(in crate::buffer) fn drop_command_blocks_in_visible_window(
        &mut self,
        visible_start: usize,
        visible_end: usize,
    ) {
        let start = self.rows.number_of(visible_start);
        let end = self.rows.number_of(visible_end);
        let in_erased = |row: RowNumber| row >= start && row < end;

        // The marks are sorted, so only those in the erased range are visited.
        let first = self.prompt_rows.partition_point(|&row| row < start);
        let past = self.prompt_rows.partition_point(|&row| row < end);
        self.prompt_rows.drain(first..past);

        // The last row above the erased range; the oldest row itself when the
        // range starts there (there is nothing above it to clamp to).
        let last_surviving = if start > self.rows.base() {
            start.offset(-1)
        } else {
            start
        };
        // Blocks naming no row from `start` on are not visited: this runs for
        // every erase of the screen.
        self.command_blocks.remap_rows_from(start, |b| {
            if in_erased(b.prompt_start_row) {
                // Block was started on a row that just got blanked.
                return BlockRemap::Drop;
            }
            // Block survives (prompt is in scrollback).  Clamp later fields
            // that pointed into the erased range so the block's row span
            // does not include now-blank rows.
            let clamp =
                |r: RowNumber| -> RowNumber { if in_erased(r) { last_surviving } else { r } };
            b.command_start_row = b.command_start_row.map(clamp);
            b.output_start_row = b.output_start_row.map(clamp);
            b.end_row = b.end_row.map(clamp);
            BlockRemap::Keep
        });
    }

    // ── OSC 133 command-block API ────────────────────────────────────────────

    /// Append a fresh [`CommandBlock`] to the end of `command_blocks`, with
    /// `prompt_start_row` set to the cursor's row number, the given `cwd`, and
    /// the marker `key` of the `A` that opened it.  Allocates a new
    /// [`CommandBlockId`] via [`CommandBlockId::next`].
    ///
    /// When the deque has already reached the scrollback cap, the oldest
    /// block is evicted (`pop_front`) before the new one is pushed.
    ///
    /// Returns the id of the new block so callers can correlate events (e.g.
    /// for emitting `WindowCommand::CommandFinished`).
    pub fn start_command_block(&mut self, cwd: Option<String>, key: MarkerKey) -> CommandBlockId {
        // Cap command_blocks at the scrollback limit to bound memory.  We use
        // scrollback_limit as the cap because it already governs how many rows
        // (and therefore how many past prompts) the user can scroll back to see.
        // One block per prompt is a natural pairing: evicting blocks at the same
        // rate as rows prevents unbounded growth without a separate constant.
        let cap = self.scrollback_limit;
        if self.command_blocks.len() >= cap {
            self.command_blocks.pop_front();
        }
        let block = CommandBlock::new_running(self.cursor_row_number(), cwd, key);
        let id = block.id;
        self.command_blocks.push_back(block);
        id
    }

    /// Index of the innermost open block whose key satisfies `matches`.
    /// Blocks are stored oldest first, so the innermost is the newest.
    /// Read-only: does not advance the generation.
    ///
    /// Returns at once when no block is open, which is the usual state when a
    /// new prompt starts. When some block is open the scan still walks
    /// backwards, because an older outer block can stay open behind closed
    /// newer ones; it is bounded by the scrollback limit and normally ends at
    /// the newest block.
    fn innermost_open_index(&self, matches: impl Fn(&MarkerKey) -> bool) -> Option<usize> {
        if self.command_blocks.open_count() == 0 {
            return None;
        }
        self.command_blocks
            .iter()
            .rposition(|block| block.is_open() && matches(&block.key))
    }

    /// The innermost open block whose key equals `key`: the newest block with
    /// that key that has not been finished.  Read-only; does not advance the
    /// generation.
    #[must_use]
    pub fn open_command_block(&self, key: &MarkerKey) -> Option<&CommandBlock> {
        let index = self.innermost_open_index(|candidate| candidate == key)?;
        self.command_blocks.get(index)
    }

    /// Index of the open block a `B`, `I` or `C` marker with `key` acts on.
    ///
    /// The innermost open block whose key equals `key`; except that a
    /// [`MarkerOrigin::Foreign`] marker with no `aid` acts on the innermost
    /// open foreign block, whatever its `aid` (the rule a foreign `D` with no
    /// `aid` already follows).  Read-only: does not advance the generation.
    fn marker_target_index(&self, key: &MarkerKey) -> Option<usize> {
        if key.origin == MarkerOrigin::Foreign && key.aid.is_none() {
            self.innermost_open_index(|candidate| candidate.origin == MarkerOrigin::Foreign)
        } else {
            self.innermost_open_index(|candidate| candidate == key)
        }
    }

    /// The open block a `B`, `I` or `C` marker with `key` acts on: the
    /// innermost open block whose key equals `key`; except that a
    /// [`MarkerOrigin::Foreign`] marker with no `aid` acts on the innermost
    /// open foreign block, whatever its `aid`.  Read-only; does not advance the
    /// generation.
    #[must_use]
    pub fn open_block_for_marker(&self, key: &MarkerKey) -> Option<&CommandBlock> {
        let index = self.marker_target_index(key)?;
        self.command_blocks.get(index)
    }

    /// Set `command_start_row` to the current cursor row on the open block a
    /// marker with `key` acts on (see [`Self::open_block_for_marker`]), if its `command_start_row` is `None`.
    /// No-op if no open block matches (e.g. `B` arrived before `A`, or the
    /// block was already finished); the generation does not move then.
    pub fn mark_command_start_row(&mut self, key: &MarkerKey) {
        let Some(index) = self.marker_target_index(key) else {
            return;
        };
        let row = self.cursor_row_number();
        self.command_blocks.update(index, |block| {
            if block.command_start_row.is_none() {
                block.command_start_row = Some(row);
            }
        });
    }

    /// Set `output_start_row` to the current cursor row on the open block a
    /// marker with `key` acts on (see [`Self::open_block_for_marker`]), if its `output_start_row` is `None`.
    /// No-op if no open block matches; the generation does not move then.
    ///
    /// Also stamps `executed_at = SystemTime::now()` — this is the moment the
    /// command begins executing (`OSC 133 C`), which anchors the command's
    /// duration (see [`CommandBlock::duration`]).  The user's typing time at
    /// the prompt (`started_at` -> `executed_at`) is thereby excluded.
    pub fn mark_output_start_row(&mut self, key: &MarkerKey) {
        let Some(index) = self.marker_target_index(key) else {
            return;
        };
        let row = self.cursor_row_number();
        self.command_blocks.update(index, |block| {
            if block.output_start_row.is_none() {
                block.output_start_row = Some(row);
                block.executed_at = Some(SystemTime::now());
            }
        });
    }

    /// Finish the open block at `index` and every open block opened after it
    /// (nested inside it).  The block at `index` takes `status`; the nested
    /// ones finish with no exit code and no reported failure.  All get
    /// `end_row` at the cursor's row number and `finished_at = now`.  Returns
    /// clones of the blocks finished, oldest first.
    fn finish_open_blocks_from(&mut self, index: usize, status: FinishStatus) -> Vec<CommandBlock> {
        let row = self.cursor_row_number();
        let now = SystemTime::now();
        let mut finished = Vec::new();
        self.command_blocks.update_from(index, |position, block| {
            if !block.is_open() {
                return;
            }
            block.end_row = Some(row);
            block.record_finish(if position == index {
                status
            } else {
                FinishStatus::NoCode
            });
            block.finished_at = Some(now);
            finished.push(block.clone());
        });
        finished
    }

    /// Finish the innermost open block whose key equals `key`, and every open
    /// block opened after it (nested inside it).
    ///
    /// The matched block takes `status` (a plain `Option<i32>` exit code
    /// converts); the nested ones finish with no exit code.  Each gets
    /// `end_row` at the cursor's row number and
    /// `finished_at = Some(SystemTime::now())`.
    ///
    /// Returns clones of every block finished, oldest first (so the handler
    /// can forward each via `WindowCommand::CommandFinished`).  Returns an
    /// empty `Vec`, without advancing the generation, if no open block
    /// matches.
    #[must_use]
    pub fn finish_command_block(
        &mut self,
        status: impl Into<FinishStatus>,
        key: &MarkerKey,
    ) -> Vec<CommandBlock> {
        let status = status.into();
        self.innermost_open_index(|candidate| candidate == key)
            .map_or_else(Vec::new, |index| {
                self.finish_open_blocks_from(index, status)
            })
    }

    /// Like [`Self::finish_command_block`], but for a `D` that names no
    /// identifier: targets the innermost open block of
    /// [`MarkerOrigin::Foreign`] origin, whatever its `aid`, and finishes
    /// every open block opened after it.
    #[must_use]
    pub fn finish_innermost_foreign_open_block(
        &mut self,
        status: impl Into<FinishStatus>,
    ) -> Vec<CommandBlock> {
        let status = status.into();
        self.innermost_open_index(|key| key.origin == MarkerOrigin::Foreign)
            .map_or_else(Vec::new, |index| {
                self.finish_open_blocks_from(index, status)
            })
    }

    /// Remove every open block opened by `origin`.  Finished blocks and prompt
    /// rows are left alone.  The generation does not move when there is
    /// nothing to remove.
    pub fn remove_open_blocks(&mut self, origin: MarkerOrigin) {
        let is_target = |block: &CommandBlock| block.is_open() && block.key.origin == origin;
        if !self.command_blocks.iter().any(is_target) {
            return;
        }
        self.command_blocks.retain_mut(|block| !is_target(block));
    }

    /// Read-only view of all stored command blocks, oldest first.
    #[must_use]
    pub fn command_blocks(&self) -> &VecDeque<CommandBlock> {
        &self.command_blocks
    }

    /// Identifies the current contents of [`Self::command_blocks`]: it changes
    /// whenever a block is added, removed or edited, and only then. A caller
    /// that derives something expensive from the blocks (the snapshot's
    /// `Arc<[CommandBlock]>`) can keep it until this value moves.
    #[must_use]
    pub const fn command_blocks_generation(&self) -> CommandBlocksGeneration {
        self.command_blocks.generation()
    }

    /// Internal consistency checks for debug builds.
    ///
    /// This is called from most mutating entry points, including every line
    /// feed, so outside the unit tests it costs O(1): nothing here walks the
    /// rows. The O(rows) walks ([`Self::debug_assert_full_scan`]) run in the
    /// unit tests after every call to this, and in other debug builds at the
    /// operations that can change what they check; see
    /// [`Self::debug_assert_block_tally`] for which those are. In release
    /// builds this compiles down to a no-op.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) fn debug_assert_invariants(&self) {
        // If there are no rows at all, we expect a fully reset buffer state.
        if self.rows.is_empty() {
            debug_assert_eq!(self.cursor.pos.y, 0, "empty buffer must keep cursor.y at 0");
            debug_assert_eq!(self.cursor.pos.x, 0, "empty buffer must keep cursor.x at 0");
            return;
        }

        // Cursor Y must always point at an existing row.
        debug_assert!(
            self.cursor.pos.y < self.rows.len(),
            "cursor.pos.y {} out of bounds for rows.len() {}",
            self.cursor.pos.y,
            self.rows.len()
        );

        // Cursor X must be within [0, width) if width > 0.
        if self.width == 0 {
            debug_assert_eq!(
                self.cursor.pos.x, 0,
                "width=0 buffer must keep cursor.x at 0"
            );
        } else {
            debug_assert!(
                self.cursor.pos.x < self.width,
                "cursor.pos.x {} out of bounds for width {}",
                self.cursor.pos.x,
                self.width
            );
        }

        self.debug_assert_parked_screens();
        self.debug_assert_alternate_marks();

        // Scrollback invariants by buffer kind.
        match self.kind {
            BufferType::Primary => {
                // Primary buffer: rows must never exceed height + scrollback_limit.
                let max_rows = self.height + self.scrollback_limit;
                debug_assert!(
                    self.rows.len() <= max_rows,
                    "primary buffer has {} rows but max_rows is {} (height={} + scrollback_limit={})",
                    self.rows.len(),
                    max_rows,
                    self.height,
                    self.scrollback_limit
                );
            }
            BufferType::Alternate => {
                // Alternate buffer: fixed-size, no scrollback.
                debug_assert_eq!(
                    self.rows.len(),
                    self.height,
                    "alternate buffer must have exactly `height` rows (got rows.len()={}, height={})",
                    self.rows.len(),
                    self.height
                );
            }
        }

        // Scroll region (DECSTBM) invariants: screen-relative.
        if self.height > 0 {
            debug_assert!(
                self.scroll_region_top <= self.scroll_region_bottom,
                "scroll_region_top {} must be <= scroll_region_bottom {}",
                self.scroll_region_top,
                self.scroll_region_bottom
            );
            debug_assert!(
                self.scroll_region_bottom < self.height,
                "scroll_region_bottom {} must be < height {}",
                self.scroll_region_bottom,
                self.height
            );
        }

        // The flatten cache and the compressed-block map are index-parallel
        // to `rows`. `RowStore` keeps them so by construction (every
        // structural edit moves all three together), so this is a
        // belt-and-braces check on that guarantee.
        debug_assert_eq!(
            self.rows.cache().len(),
            self.rows.len(),
            "row cache length {} != rows length {}",
            self.rows.cache().len(),
            self.rows.len()
        );
        debug_assert_eq!(
            self.rows.block_map().len(),
            self.rows.len(),
            "row block map length {} != rows length {}",
            self.rows.block_map().len(),
            self.rows.len()
        );

        Self::debug_assert_block_tally("active", &self.rows, &self.blocks);

        // The unit tests walk every row after every call, so a buffer that
        // reaches an assertion there is checked as thoroughly as ever.
        #[cfg(test)]
        self.debug_assert_full_scan();
    }

    /// The active screen is never also parked, and each parked store is
    /// internally consistent and the size of the screen it will become.
    ///
    /// O(1). Checked per parked screen: the flatten cache and block map are
    /// index-parallel to the rows, the first and last row have the buffer's
    /// width and the screen's own row-number namespace, the `reflow_anchor`
    /// names an existing row and a column within the width, the block
    /// bookkeeping totals agree, and the alternate store holds exactly
    /// `height` rows. [`Self::debug_assert_parked_rows_walk`] checks every row
    /// instead of the two ends, and the blocks' `live_rows` against the block
    /// map.
    /// (That a parked primary is *present* while the alternate is active is
    /// checked by [`Self::debug_assert_screen_parking`] at the switch points;
    /// the throwaway buffers `set_size` builds to resize a parked screen are
    /// alternate-kind with nothing parked, so it cannot live here.)
    #[cfg(debug_assertions)]
    fn debug_assert_parked_screens(&self) {
        match self.kind {
            BufferType::Primary => debug_assert!(
                self.parked_primary.is_none(),
                "primary screen is active but also parked"
            ),
            BufferType::Alternate => debug_assert!(
                self.parked_alternate.is_none(),
                "alternate screen is active but also parked"
            ),
        }

        for (name, screen, parked) in self.parked_screens() {
            let Some(parked) = parked else { continue };
            debug_assert_eq!(
                parked.rows.cache().len(),
                parked.rows.len(),
                "parked {name} row cache length != rows length"
            );
            debug_assert_eq!(
                parked.rows.block_map().len(),
                parked.rows.len(),
                "parked {name} row block map length != rows length"
            );

            // A parked screen is resized with the active one, so its rows are
            // the active width (a parked primary's need not be after a column
            // switch), and each screen numbers its rows in
            // its own namespace (a parked row in the other one could alias a
            // row of the active screen). Row numbers saturate inside the
            // namespace of the store's base, so the two ends stand for all.
            for index in [0, parked.rows.len().saturating_sub(1)] {
                if let Some(row) = parked.rows.get(index)
                    && (screen == BufferType::Alternate
                        || self.history_width == HistoryWidth::Current)
                {
                    debug_assert_eq!(
                        row.max_width(),
                        self.width,
                        "parked {name} row {index} width != buffer width"
                    );
                }
                debug_assert_eq!(
                    parked.rows.number_of(index).is_alternate(),
                    screen == BufferType::Alternate,
                    "parked {name} row {index} is numbered in the wrong namespace"
                );
            }

            // The anchor feeds reflow and height-shrink trimming when the
            // parked screen is resized, so it must name a row that exists.
            if !parked.rows.is_empty() {
                debug_assert!(
                    parked.reflow_anchor.pos.y < parked.rows.len(),
                    "parked {name} reflow_anchor.y {} >= rows.len() {}",
                    parked.reflow_anchor.pos.y,
                    parked.rows.len()
                );
            }
            // As for the active cursor: inside the width, or on column 0 of a
            // zero-width buffer. A parked primary screen whose rows a column
            // switch left at their widths keeps the column it had, which the
            // wrap of its screen needs.
            if screen == BufferType::Alternate || self.history_width == HistoryWidth::Current {
                debug_assert!(
                    parked.reflow_anchor.pos.x < self.width.max(1),
                    "parked {name} reflow_anchor.x {} >= width {}",
                    parked.reflow_anchor.pos.x,
                    self.width
                );
            }

            Self::debug_assert_block_tally(&format!("parked {name}"), &parked.rows, &parked.blocks);
        }
        if let Some(parked) = &self.parked_alternate {
            debug_assert_eq!(
                parked.rows.len(),
                self.height,
                "parked alternate store must have exactly `height` rows"
            );
        }
    }

    /// The two parked screens, labelled, with the screen each one holds.
    #[cfg(debug_assertions)]
    const fn parked_screens(&self) -> [(&'static str, BufferType, Option<&ParkedScreen>); 2] {
        [
            ("primary", BufferType::Primary, self.parked_primary.as_ref()),
            (
                "alternate",
                BufferType::Alternate,
                self.parked_alternate.as_ref(),
            ),
        ]
    }

    /// The alternate screen is active exactly when the primary screen is
    /// parked. Called where a screen is switched or discarded.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) fn debug_assert_screen_parking(&self) {
        debug_assert_eq!(
            self.kind == BufferType::Alternate,
            self.parked_primary.is_some(),
            "the primary screen must be parked exactly while the alternate is active"
        );
    }

    /// The O(1) form of the compressed-block consistency check, run from
    /// [`Self::debug_assert_invariants`] for the active screen and each parked
    /// one: the block-map entries that name a block (`BlockTally::refs`)
    /// and the stored blocks' `live_rows` (`BlockTally::live`) are equal,
    /// no block is stored while nothing references one, and no more blocks
    /// are stored than there are live rows (a block with no live row is freed
    /// at once).
    ///
    /// ## When the invariant can change
    ///
    /// Every block-map entry names a stored block, and every stored block's
    /// `live_rows` equals the number of entries naming it. Entries are only
    /// created by `compress_scrollback_block`, and only
    /// destroyed by:
    ///
    /// - `ensure_decompressed`, which removes a block and clears every entry
    ///   naming it;
    /// - front eviction (`evict_front_rows`, which `scroll_up`, the
    ///   scrollback-limit enforcement, ED 3 and the alternate-screen height
    ///   shrink all use), which drops the evicted rows' entries and calls
    ///   `release_block_rows` for each run, which decrements the block and
    ///   frees it at zero;
    /// - the bulk replacements, which drop every entry together with the
    ///   store (`RowStore::replace_all` and `take_rows` after
    ///   `ensure_decompressed` has emptied the block table, and `full_reset`,
    ///   which clears the block table with it);
    /// - `RowStore::pop`, which only ever discards an entry-less row (it
    ///   asserts so).
    ///
    /// Everything else leaves the entries and the block table alone:
    /// compaction of dead slots, the cache and row-content edits through
    /// `split_mut` and `DerefMut` (the `split_mut` callers all ignore the
    /// block map), parking and unparking a screen (`swap_active_screen` moves
    /// a store and its block table together, as does the throwaway buffer
    /// `set_size` builds for a parked screen), and every cursor, erase, tab
    /// and scroll-region operation. A parked screen's rows and blocks are not
    /// touched at all until it is resized or made active.
    ///
    /// ## What each check covers
    ///
    /// - Line feeds at full scrollback evict one row each, so
    ///   `release_block_rows` verifies the release on the one block it touches
    ///   (the block is stored, holds at least that many live rows, and falls
    ///   by exactly that many): O(evicted), and it is the check that sees a
    ///   `live_rows` update gone wrong where it is made most often.
    /// - This function compares the totals in O(1) on every call. It sees a
    ///   count that drifted in total (an entry created or cleared without the
    ///   block table following, or the reverse), and a block table left
    ///   non-empty after its last reference went. It cannot see errors that
    ///   cancel out (one block's count too high and another's too low), a
    ///   reference naming the wrong block or offset, or a reference to a block
    ///   that is not stored while some other block holds a surplus.
    /// - [`Self::debug_assert_block_walk`] recounts the block map block by
    ///   block, compares each count with the block's `live_rows`, and
    ///   verifies the totals against the recount. It runs after
    ///   `compress_scrollback_block` and after any `ensure_decompressed` that
    ///   restored a block, after ED 3, and, as part of
    ///   [`Self::debug_assert_full_scan`], after a resize, a screen switch and
    ///   a full reset, so every operation in the list above is followed by
    ///   the exact check. In the unit tests it runs after every call to
    ///   `debug_assert_invariants` as well.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) fn debug_assert_block_tally(
        name: &str,
        rows: &RowStore,
        blocks: &HashMap<crate::buffer::BlockId, super::compression::BlockSlot>,
    ) {
        let tally = rows.block_tally();
        debug_assert_eq!(
            tally.refs, tally.live,
            "{name}: {} rows reference blocks but the stored blocks hold {} live rows",
            tally.refs, tally.live
        );
        debug_assert_eq!(
            blocks.is_empty(),
            tally.live == 0,
            "{name}: {} blocks are stored but {} rows reference blocks",
            blocks.len(),
            tally.live
        );
        debug_assert!(
            blocks.len() <= tally.live,
            "{name}: {} blocks are stored but only {} rows reference blocks",
            blocks.len(),
            tally.live
        );
    }

    /// The O(rows) walks, for the operations that can change what they check
    /// and for the unit tests: [`Self::debug_assert_block_walk`] and
    /// [`Self::debug_assert_parked_rows_walk`].
    ///
    /// Run after a resize, a screen switch, ED 3 and a full reset, which can
    /// change a parked screen's rows or the block bookkeeping, and from
    /// `debug_assert_invariants` in the unit tests. It is not run per line
    /// feed: a line feed edits neither a parked screen nor the block map
    /// except by front eviction, which checks itself.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) fn debug_assert_full_scan(&self) {
        self.debug_assert_block_walk();
        self.debug_assert_parked_rows_walk();
        // Whatever the history holds, the screen has the buffer's width.
        for (index, row) in self
            .rows
            .iter()
            .enumerate()
            .skip(self.visible_window_start(0))
        {
            debug_assert_eq!(
                row.max_width(),
                self.width,
                "screen row {index} width != buffer width"
            );
        }
    }

    /// Every compressed block's `live_rows` equals the number of block-map
    /// entries naming it, and every block-map entry names a stored block, for
    /// the active screen and each parked one. O(rows).
    #[cfg(debug_assertions)]
    pub(in crate::buffer) fn debug_assert_block_walk(&self) {
        Self::debug_assert_live_rows_consistent("active", &self.rows, &self.blocks);
        for (name, _, parked) in self.parked_screens() {
            if let Some(parked) = parked {
                Self::debug_assert_live_rows_consistent(
                    &format!("parked {name}"),
                    &parked.rows,
                    &parked.blocks,
                );
            }
        }
    }

    /// Every row of each parked screen has the buffer's width and the
    /// screen's own row-number namespace. O(rows).
    #[cfg(debug_assertions)]
    fn debug_assert_parked_rows_walk(&self) {
        for (name, screen, parked) in self.parked_screens() {
            let Some(parked) = parked else { continue };
            for (index, row) in parked.rows.iter().enumerate() {
                if screen == BufferType::Primary && self.history_width == HistoryWidth::Mixed {
                    break;
                }
                debug_assert_eq!(
                    row.max_width(),
                    self.width,
                    "parked {name} row {index} width != buffer width"
                );
            }
            for index in 0..parked.rows.len() {
                debug_assert_eq!(
                    parked.rows.number_of(index).is_alternate(),
                    screen == BufferType::Alternate,
                    "parked {name} row {index} is numbered in the wrong namespace"
                );
            }
        }
    }

    /// The recount behind [`Self::debug_assert_block_walk`] for one screen's
    /// pieces, so the parked primary (the only parked screen that can hold
    /// compressed blocks) is checked by the same code as the active one.
    /// `name` labels the failure.
    #[cfg(debug_assertions)]
    fn debug_assert_live_rows_consistent(
        name: &str,
        rows: &RowStore,
        blocks: &HashMap<crate::buffer::BlockId, super::compression::BlockSlot>,
    ) {
        let mut referenced: HashMap<crate::buffer::BlockId, u32> = HashMap::new();
        let mut total_refs = 0usize;
        for block_ref in rows.block_map().iter().flatten() {
            *referenced.entry(block_ref.block_id()).or_insert(0) += 1;
            total_refs += 1;
        }
        debug_assert_eq!(
            referenced.len(),
            blocks.len(),
            "{name}: {} blocks are referenced by rows but {} are stored",
            referenced.len(),
            blocks.len()
        );
        let mut total_live = 0usize;
        for (id, slot) in blocks {
            debug_assert_eq!(
                referenced.get(id).copied(),
                Some(slot.live_rows),
                "{name}: block {id:?} live_rows {} != rows referencing it {:?}",
                slot.live_rows,
                referenced.get(id)
            );
            total_live =
                total_live.saturating_add(usize::value_from(slot.live_rows).unwrap_or(usize::MAX));
        }
        // The running totals the O(1) check compares are only as good as
        // their upkeep, so they are held to the recount too.
        let tally = rows.block_tally();
        debug_assert_eq!(
            tally.refs, total_refs,
            "{name}: tallied {} block references but the block map holds {total_refs}",
            tally.refs
        );
        debug_assert_eq!(
            tally.live, total_live,
            "{name}: tallied {} live rows but the stored blocks hold {total_live}",
            tally.live
        );
    }

    // In release builds this is a no-op, so we can call it freely.
    #[cfg(not(debug_assertions))]
    #[inline]
    pub(in crate::buffer) const fn debug_assert_invariants(&self) {
        let _ = self;
    }

    #[cfg(not(debug_assertions))]
    #[inline]
    pub(in crate::buffer) const fn debug_assert_screen_parking(&self) {
        let _ = self;
    }

    pub(in crate::buffer) fn push_row(&mut self, origin: RowOrigin, join: RowJoin) {
        let row = Row::new_with_origin(self.width, origin, join);
        // New rows created by scrolling (LF at bottom, auto-wrap at bottom-right)
        // use default background — NOT the current SGR background.  BCE
        // (back_color_erase) only applies to explicit erase operations (ED, EL).
        // Filling with current_tag here causes visible artifacts when programs
        // output long lines with colored backgrounds that wrap at the right margin:
        // the trailing blank cells on the wrapped continuation row retain the
        // non-default background instead of being transparent.
        self.rows.push(row);
    }
}

// ============================================================================
// Unit tests for command-block lifecycle methods
// ============================================================================

#[cfg(test)]
mod command_block_tests {
    use super::*;
    use freminal_common::buffer_states::command_block::CommandStatus;

    /// Create a fresh buffer with a known scrollback limit.
    fn make_buf() -> Buffer {
        Buffer::new(80, 24)
    }

    // ── 1: start_command_block initializes correctly ─────────────────────

    #[test]
    fn start_command_block_initializes_correctly() {
        let mut buf = make_buf();
        // Place cursor at row 5.
        buf.cursor.pos.y = 5;

        let _id = buf.start_command_block(Some("/x".to_string()), MarkerKey::freminal("aid1"));

        assert_eq!(buf.command_blocks.len(), 1);
        let block = buf.command_blocks.front().unwrap();
        assert_eq!(block.status(), CommandStatus::Running);
        assert_eq!(block.prompt_start_row, RowNumber::new(5));
        assert_eq!(block.cwd.as_deref(), Some("/x"));
        assert_eq!(block.key, MarkerKey::freminal("aid1"));
        assert!(block.command_start_row.is_none());
        assert!(block.output_start_row.is_none());
        assert!(block.end_row.is_none());
    }

    // ── 2: start_command_block returns a monotonically increasing id ─────

    #[test]
    fn start_command_block_returns_increasing_ids() {
        let mut buf = make_buf();
        let id1 = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        let id2 = buf.start_command_block(None, MarkerKey::freminal("aid2"));
        let id3 = buf.start_command_block(None, MarkerKey::freminal("aid3"));
        assert!(id1 < id2, "ids must be strictly increasing");
        assert!(id2 < id3, "ids must be strictly increasing");
    }

    // ── 3: mark_command_start_row sets field on matching block ───────────

    #[test]
    fn mark_command_start_row_sets_field() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 2;
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));

        buf.cursor.pos.y = 3;
        buf.mark_command_start_row(&MarkerKey::freminal("aid1"));

        let block = buf.command_blocks.front().unwrap();
        assert_eq!(block.command_start_row, Some(RowNumber::new(3)));
    }

    // ── 4: mark_command_start_row no-op when no matching block ───────────

    #[test]
    fn mark_command_start_row_noop_when_empty() {
        let mut buf = make_buf();
        // No blocks at all — must not panic.
        buf.mark_command_start_row(&MarkerKey::freminal("any-aid"));
        assert!(buf.command_blocks.is_empty());
    }

    // ── 5: mark_output_start_row analogous to test 3 ─────────────────────

    #[test]
    fn mark_output_start_row_sets_field() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 4;
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));

        buf.cursor.pos.y = 6;
        buf.mark_output_start_row(&MarkerKey::freminal("aid1"));

        let block = buf.command_blocks.front().unwrap();
        assert_eq!(block.output_start_row, Some(RowNumber::new(6)));
    }

    // ── OSC 133 C stamps executed_at so duration excludes prompt-wait
    #[test]
    fn mark_output_start_row_stamps_executed_at() {
        let mut buf = make_buf();
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        let block = buf.command_blocks.front().unwrap();
        let started_at = block.started_at;
        assert!(
            block.executed_at.is_none(),
            "executed_at must be None before OSC 133 C"
        );

        buf.mark_output_start_row(&MarkerKey::freminal("aid1"));

        let block = buf.command_blocks.front().unwrap();
        let executed_at = block
            .executed_at
            .expect("executed_at must be stamped at OSC 133 C");
        assert!(
            executed_at >= started_at,
            "executed_at must be at or after started_at"
        );
    }

    // ── 6: finish_command_block full A→B→C→D cycle ───────────────────────

    #[test]
    fn finish_command_block_full_lifecycle() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1")); // A

        buf.cursor.pos.y = 1;
        buf.mark_command_start_row(&MarkerKey::freminal("aid1")); // B

        buf.cursor.pos.y = 2;
        buf.mark_output_start_row(&MarkerKey::freminal("aid1")); // C

        buf.cursor.pos.y = 5;
        let finished = buf
            .finish_command_block(Some(0), &MarkerKey::freminal("aid1"))
            .remove(0); // D

        assert_eq!(finished.end_row, Some(RowNumber::new(5)));
        assert_eq!(finished.exit_code, Some(0));
        assert!(finished.finished_at.is_some());
        assert_eq!(finished.status(), CommandStatus::Success);

        // The block in the deque must also be updated.
        let stored = buf.command_blocks.front().unwrap();
        assert_eq!(stored.end_row, Some(RowNumber::new(5)));
        assert_eq!(stored.exit_code, Some(0));
        assert_eq!(stored.status(), CommandStatus::Success);
    }

    // ── 7: finish_command_block no-op when no open block ─────────────────

    #[test]
    fn finish_command_block_noop_when_empty() {
        let mut buf = make_buf();
        let result = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid1"));
        assert!(result.is_empty());
        assert!(buf.command_blocks.is_empty());
    }

    // ── 8: finish_command_block matches by aid, not most-recent ──────────

    #[test]
    fn finish_command_block_matches_by_aid() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        let _id1 = buf.start_command_block(None, MarkerKey::freminal("aid-a")); // first A

        buf.cursor.pos.y = 2;
        let _id2 = buf.start_command_block(None, MarkerKey::freminal("aid-b")); // second A

        buf.cursor.pos.y = 4;
        // Finish by aid "aid-b" — the second block, not the first.
        let finished = buf
            .finish_command_block(Some(0), &MarkerKey::freminal("aid-b"))
            .remove(0);

        // The returned block must be the second one (aid-b).
        assert_eq!(finished.key, MarkerKey::freminal("aid-b"));
        assert_eq!(finished.prompt_start_row, RowNumber::new(2));
        assert_eq!(finished.end_row, Some(RowNumber::new(4)));

        // The first block must still be Running.
        let first = buf.command_blocks.front().unwrap();
        assert_eq!(first.key, MarkerKey::freminal("aid-a"));
        assert_eq!(first.status(), CommandStatus::Running);
    }

    // ── 9: command_blocks() returns deque in insertion order ─────────────

    #[test]
    fn command_blocks_returns_insertion_order() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        let id1 = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.cursor.pos.y = 5;
        let id2 = buf.start_command_block(None, MarkerKey::freminal("aid2"));
        buf.cursor.pos.y = 10;
        let id3 = buf.start_command_block(None, MarkerKey::freminal("aid3"));

        let blocks: Vec<_> = buf.command_blocks().iter().map(|b| b.id).collect();
        assert_eq!(blocks, vec![id1, id2, id3]);
    }

    // ── 10: eviction pruning removes fully-scrolled-out blocks ───────────

    #[test]
    fn prune_evicted_marks_removes_scrolled_out_blocks() {
        let mut buf = make_buf();
        while buf.rows.len() < 25 {
            buf.rows.push(crate::row::Row::new(buf.width));
        }
        buf.cursor.pos.y = 5;
        buf.mark_prompt_row();
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.cursor.pos.y = 10;
        let _finished = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid1"));

        // Evict 20 rows from the front — block at rows 5..10 is gone.
        let _ = buf.evict_front_rows(20);
        buf.prune_evicted_marks();

        assert!(
            buf.command_blocks.is_empty(),
            "block should be evicted when its prompt row scrolls out"
        );
        assert!(
            buf.prompt_rows.is_empty(),
            "prompt mark should be dropped when its row scrolls out"
        );
    }

    // ── 11: eviction never rewrites surviving blocks ──────────────────────

    #[test]
    fn prune_evicted_marks_leaves_surviving_blocks_untouched() {
        let mut buf = make_buf();
        while buf.rows.len() < 45 {
            buf.rows.push(crate::row::Row::new(buf.width));
        }
        buf.cursor.pos.y = 30;
        buf.mark_prompt_row();
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.cursor.pos.y = 35;
        buf.mark_command_start_row(&MarkerKey::freminal("aid1"));
        buf.cursor.pos.y = 40;
        let _finished = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid1"));

        // Evict 10 rows — the block survives and its numbers do NOT change:
        // only the row *index* of each number moves.
        let _ = buf.evict_front_rows(10);
        buf.prune_evicted_marks();

        assert_eq!(buf.command_blocks.len(), 1);
        let block = buf.command_blocks.front().unwrap();
        assert_eq!(block.prompt_start_row, RowNumber::new(30));
        assert_eq!(block.command_start_row, Some(RowNumber::new(35)));
        assert_eq!(block.end_row, Some(RowNumber::new(40)));
        assert_eq!(buf.prompt_rows(), &[RowNumber::new(30)]);
        // The retained indices moved down by the 10 evicted rows.
        assert_eq!(buf.row_index_of(block.prompt_start_row), Some(20));
        assert_eq!(buf.row_index_of(RowNumber::new(35)), Some(25));
        assert_eq!(buf.row_index_of(RowNumber::new(40)), Some(30));
        // An evicted number resolves to nothing.
        assert_eq!(buf.row_index_of(RowNumber::new(9)), None);
    }

    // ── 12: clear() empties command_blocks ───────────────────────────────

    #[test]
    fn full_reset_clears_command_blocks() {
        let mut buf = make_buf();
        buf.start_command_block(None, MarkerKey::freminal("aid1"));
        buf.start_command_block(None, MarkerKey::freminal("aid2"));
        assert!(!buf.command_blocks.is_empty());

        buf.full_reset();

        assert!(
            buf.command_blocks.is_empty(),
            "full_reset must clear command_blocks"
        );
    }

    // ── 13: scrollback cap enforced ───────────────────────────────────────

    #[test]
    fn scrollback_cap_enforced() {
        let mut buf = make_buf();
        let cap = buf.scrollback_limit;

        // Insert cap + 5 blocks without finishing them.
        for i in 0..cap + 5 {
            buf.start_command_block(None, MarkerKey::freminal(format!("aid-{i}")));
        }

        assert_eq!(
            buf.command_blocks.len(),
            cap,
            "deque length must not exceed scrollback_limit"
        );
    }

    // ── 14: finish_by_aid_matches_correct_block ───────────────────────────

    #[test]
    fn finish_by_aid_matches_correct_block() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        let _id_a = buf.start_command_block(None, MarkerKey::freminal("block-a"));
        buf.cursor.pos.y = 5;
        let _id_b = buf.start_command_block(None, MarkerKey::freminal("block-b"));

        buf.cursor.pos.y = 8;
        // Finish "block-b" explicitly — "block-a" must remain Running.
        let finished = buf
            .finish_command_block(Some(0), &MarkerKey::freminal("block-b"))
            .remove(0);
        assert_eq!(finished.key, MarkerKey::freminal("block-b"));
        assert_eq!(
            buf.command_blocks[0].status(),
            CommandStatus::Running,
            "block-a must still be Running"
        );
        assert_eq!(
            buf.command_blocks[1].status(),
            CommandStatus::Success,
            "block-b must be Success"
        );
    }

    // ── 15: finish_with_unknown_aid_is_noop ──────────────────────────────

    #[test]
    fn finish_with_unknown_aid_is_noop() {
        let mut buf = make_buf();
        buf.start_command_block(None, MarkerKey::freminal("aid-a"));

        let result = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid-z"));
        assert!(
            result.is_empty(),
            "finishing with an unknown key must finish nothing"
        );
        assert_eq!(
            buf.command_blocks[0].status(),
            CommandStatus::Running,
            "block must remain Running"
        );
    }

    // ── 16: mark_command_start_row_with_unknown_aid_is_noop ───────────────

    #[test]
    fn mark_command_start_row_with_unknown_aid_is_noop() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 2;
        buf.start_command_block(None, MarkerKey::freminal("aid-a"));

        buf.cursor.pos.y = 5;
        buf.mark_command_start_row(&MarkerKey::freminal("aid-z"));

        // command_start_row must remain None — the call was a no-op.
        assert!(
            buf.command_blocks[0].command_start_row.is_none(),
            "command_start_row must remain None for an unmatched aid"
        );
    }

    // ── 17: mark_output_start_row_with_unknown_aid_is_noop ────────────────

    #[test]
    fn mark_output_start_row_with_unknown_aid_is_noop() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 2;
        buf.start_command_block(None, MarkerKey::freminal("aid-a"));

        buf.cursor.pos.y = 5;
        buf.mark_output_start_row(&MarkerKey::freminal("aid-z"));

        assert!(
            buf.command_blocks[0].output_start_row.is_none(),
            "output_start_row must remain None for an unmatched aid"
        );
    }

    // ── 14: erase_display drops command_blocks on visible rows ───────────

    #[test]
    fn erase_display_drops_command_blocks_anchored_on_screen() {
        // Simulate a finished command block whose prompt was on the visible
        // screen.  After `clear` (ED 2), the block should be evicted so the
        // duration overlay does not paint on the now-blank rows.
        let mut buf = make_buf();
        // Pre-grow rows so cursor positions are addressable.
        while buf.rows.len() < buf.height {
            buf.rows.push(crate::row::Row::new(buf.width));
        }
        buf.cursor.pos.y = 3;
        let _id = buf.start_command_block(None, MarkerKey::freminal("aid-clear"));
        buf.cursor.pos.y = 3;
        buf.mark_command_start_row(&MarkerKey::freminal("aid-clear"));
        buf.cursor.pos.y = 4;
        buf.mark_output_start_row(&MarkerKey::freminal("aid-clear"));
        buf.cursor.pos.y = 6;
        let _finished = buf.finish_command_block(Some(0), &MarkerKey::freminal("aid-clear"));
        assert_eq!(buf.command_blocks.len(), 1);

        buf.erase_display();

        assert!(
            buf.command_blocks.is_empty(),
            "erase_display must drop blocks anchored on the visible window"
        );
        assert!(
            buf.prompt_rows.is_empty(),
            "erase_display must drop prompt_rows on the visible window"
        );
    }

    #[test]
    fn erase_display_preserves_blocks_anchored_in_scrollback() {
        // A block whose prompt_start_row sits in scrollback (below
        // visible_start) must survive ED 2.  Its end_row, if it lands
        // inside the now-erased visible window, must be clamped to the
        // last surviving row.
        let mut buf = make_buf();
        // Grow the buffer so there is at least one row of scrollback above
        // the visible window.  `visible_window_start = total - height`, so
        // we need total > height to produce a non-zero scrollback.
        let target_rows = buf.height + 3;
        while buf.rows.len() < target_rows {
            buf.rows.push(crate::row::Row::new(buf.width));
        }
        let visible_start = buf.visible_window_start(0);
        assert!(
            visible_start > 0,
            "test prerequisite: need a non-empty scrollback"
        );

        // Manually construct a block straddling scrollback and visible.
        let block = CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("straddle"),
            prompt_start_row: buf.row_number_at(visible_start - 1),
            command_start_row: Some(buf.row_number_at(visible_start)),
            output_start_row: Some(buf.row_number_at(visible_start + 1)),
            end_row: Some(buf.row_number_at(visible_start + 3)),
            started_at: SystemTime::now(),
            executed_at: Some(SystemTime::now()),
            finished_at: Some(SystemTime::now()),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
            cwd: None,
            exit_code: Some(0),
        };
        buf.command_blocks.push_back(block);

        buf.erase_display();

        assert_eq!(buf.command_blocks.len(), 1, "scrollback block must survive");
        let b = &buf.command_blocks[0];
        assert_eq!(b.prompt_start_row, buf.row_number_at(visible_start - 1));
        assert_eq!(
            b.end_row,
            Some(buf.row_number_at(visible_start - 1)),
            "end_row inside erased range must clamp to last surviving row"
        );
    }

    // ── Keyed nesting, open-only matching and origin removal ──────────────

    fn fk(aid: &str) -> MarkerKey {
        MarkerKey::freminal(aid)
    }

    fn foreign(aid: Option<&str>) -> MarkerKey {
        MarkerKey::foreign(aid.map(str::to_owned))
    }

    #[test]
    fn finishing_the_inner_block_leaves_the_outer_open() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k1"));
        buf.start_command_block(None, fk("k2"));

        let finished = buf.finish_command_block(Some(3), &fk("k2"));

        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].key, fk("k2"));
        assert_eq!(finished[0].exit_code, Some(3));
        assert_eq!(buf.command_blocks[0].status(), CommandStatus::Running);
        assert_eq!(buf.command_blocks[1].status(), CommandStatus::Failure(3));
    }

    #[test]
    fn finishing_the_outer_block_closes_the_nested_ones_without_a_code() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k1"));
        buf.cursor.pos.y = 2;
        buf.start_command_block(None, fk("k2"));
        buf.cursor.pos.y = 4;

        let finished = buf.finish_command_block(Some(7), &fk("k1"));

        let keys: Vec<_> = finished.iter().map(|b| b.key.clone()).collect();
        assert_eq!(keys, vec![fk("k1"), fk("k2")], "oldest first");
        assert_eq!(finished[0].exit_code, Some(7));
        assert_eq!(finished[1].exit_code, None);
        assert_eq!(finished[1].status(), CommandStatus::Unknown);
        for block in &finished {
            assert_eq!(block.end_row, Some(RowNumber::new(4)));
            assert!(block.finished_at.is_some());
        }
        assert!(buf.command_blocks.iter().all(|b| b.end_row.is_some()));
    }

    #[test]
    fn finishing_skips_blocks_that_are_already_closed() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k1"));
        buf.start_command_block(None, fk("k2"));
        buf.start_command_block(None, fk("k3"));
        let _ = buf.finish_command_block(Some(1), &fk("k2"));
        // k2 closed k3 too; reopen a fresh k3 inside k1 only.
        buf.start_command_block(None, fk("k3"));

        let finished = buf.finish_command_block(Some(0), &fk("k1"));

        assert_eq!(
            finished.len(),
            2,
            "k1 and the fresh k3, not the closed ones"
        );
        assert_eq!(finished[0].key, fk("k1"));
        assert_eq!(finished[1].key, fk("k3"));
        assert_eq!(
            buf.command_blocks[1].exit_code,
            Some(1),
            "closed k2 keeps its code"
        );
    }

    #[test]
    fn a_reused_key_opens_a_fresh_block_that_b_c_and_d_act_on() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        let first = buf.start_command_block(None, fk("k"));
        let _ = buf.finish_command_block(Some(0), &fk("k"));

        buf.cursor.pos.y = 5;
        let second = buf.start_command_block(None, fk("k"));
        buf.cursor.pos.y = 6;
        buf.mark_command_start_row(&fk("k"));
        buf.cursor.pos.y = 7;
        buf.mark_output_start_row(&fk("k"));
        buf.cursor.pos.y = 9;
        let finished = buf.finish_command_block(Some(2), &fk("k"));

        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].id, second);
        let old = &buf.command_blocks[0];
        assert_eq!(old.id, first);
        assert!(
            old.command_start_row.is_none(),
            "B must not reach the closed block"
        );
        assert!(
            old.output_start_row.is_none(),
            "C must not reach the closed block"
        );
        assert_eq!(old.exit_code, Some(0));
        let new = &buf.command_blocks[1];
        assert_eq!(new.command_start_row, Some(RowNumber::new(6)));
        assert_eq!(new.output_start_row, Some(RowNumber::new(7)));
        assert_eq!(new.exit_code, Some(2));
    }

    #[test]
    fn b_and_c_skip_a_closed_inner_block_and_reach_the_open_outer_one() {
        let mut buf = make_buf();
        buf.cursor.pos.y = 0;
        buf.start_command_block(None, fk("k"));
        buf.cursor.pos.y = 1;
        buf.start_command_block(None, fk("k"));
        buf.cursor.pos.y = 2;
        let _ = buf.finish_command_block(Some(0), &fk("k"));

        buf.cursor.pos.y = 3;
        buf.mark_command_start_row(&fk("k"));
        buf.cursor.pos.y = 4;
        buf.mark_output_start_row(&fk("k"));

        let outer = &buf.command_blocks[0];
        assert_eq!(outer.command_start_row, Some(RowNumber::new(3)));
        assert_eq!(outer.output_start_row, Some(RowNumber::new(4)));
        let inner = &buf.command_blocks[1];
        assert!(inner.command_start_row.is_none());
        assert!(inner.output_start_row.is_none());
    }

    #[test]
    fn open_command_block_returns_the_innermost_open_match() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k"));
        let inner = buf.start_command_block(None, fk("k"));

        assert_eq!(buf.open_command_block(&fk("k")).map(|b| b.id), Some(inner));
        assert!(buf.open_command_block(&fk("other")).is_none());
        assert!(buf.open_command_block(&foreign(Some("k"))).is_none());

        let _ = buf.finish_command_block(None, &fk("k"));
        assert_ne!(
            buf.open_command_block(&fk("k")).map(|b| b.id),
            Some(inner),
            "the closed inner block is no longer the match"
        );
        assert!(
            buf.open_command_block(&fk("k")).is_some(),
            "the outer is open"
        );

        let _ = buf.finish_command_block(None, &fk("k"));
        assert!(
            buf.open_command_block(&fk("k")).is_none(),
            "every block with the key is closed"
        );
    }

    #[test]
    fn open_command_block_finds_an_open_outer_block_behind_closed_newer_ones() {
        let mut buf = make_buf();
        let outer = buf.start_command_block(None, fk("outer"));
        for aid in ["a", "b", "c"] {
            buf.start_command_block(None, fk(aid));
            let _ = buf.finish_command_block(Some(0), &fk(aid));
        }

        assert_eq!(buf.command_blocks.open_count(), 1);
        assert_eq!(
            buf.open_command_block(&fk("outer")).map(|b| b.id),
            Some(outer)
        );
        assert!(buf.open_command_block(&fk("a")).is_none());
    }

    #[test]
    fn open_count_tracks_start_and_finish_and_ends_at_zero() {
        let mut buf = make_buf();
        assert_eq!(buf.command_blocks.open_count(), 0);
        buf.start_command_block(None, fk("k"));
        buf.start_command_block(None, fk("k"));
        buf.start_command_block(None, fk("other"));
        assert_eq!(buf.command_blocks.open_count(), 3);

        // Finishing the outer "k" also finishes everything nested after it.
        let _ = buf.finish_command_block(Some(0), &fk("k"));
        assert_eq!(buf.command_blocks.open_count(), 1);
        let _ = buf.finish_command_block(Some(0), &fk("k"));
        assert_eq!(buf.command_blocks.open_count(), 0);
        assert!(buf.open_command_block(&fk("other")).is_none());
    }

    #[test]
    fn foreign_d_without_an_aid_closes_the_innermost_foreign_block() {
        let mut buf = make_buf();
        buf.start_command_block(None, foreign(None));
        buf.start_command_block(None, foreign(Some("a")));

        let finished = buf.finish_innermost_foreign_open_block(Some(0));

        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].key, foreign(Some("a")));
        assert_eq!(buf.command_blocks[0].status(), CommandStatus::Running);
    }

    #[test]
    fn foreign_d_without_an_aid_also_closes_blocks_nested_after_it() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("freminal-1"));
        buf.start_command_block(None, foreign(Some("a")));
        buf.start_command_block(None, fk("freminal-2"));

        let finished = buf.finish_innermost_foreign_open_block(Some(4));

        let keys: Vec<_> = finished.iter().map(|b| b.key.clone()).collect();
        assert_eq!(keys, vec![foreign(Some("a")), fk("freminal-2")]);
        assert_eq!(finished[0].exit_code, Some(4));
        assert_eq!(finished[1].exit_code, None);
        assert_eq!(buf.command_blocks[0].status(), CommandStatus::Running);
    }

    #[test]
    fn foreign_d_without_an_aid_finds_nothing_when_only_freminal_blocks_are_open() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("freminal-1"));
        let before = buf.command_blocks_generation();

        assert!(buf.finish_innermost_foreign_open_block(Some(0)).is_empty());
        assert_eq!(buf.command_blocks_generation(), before);
    }

    #[test]
    fn remove_open_blocks_drops_only_open_blocks_of_that_origin() {
        let mut buf = make_buf();
        buf.start_command_block(None, foreign(Some("closed")));
        let _ = buf.finish_command_block(Some(0), &foreign(Some("closed")));
        buf.start_command_block(None, fk("freminal-1"));
        buf.start_command_block(None, foreign(Some("open")));
        buf.start_command_block(None, foreign(None));
        buf.mark_prompt_row();

        buf.remove_open_blocks(MarkerOrigin::Foreign);

        let keys: Vec<_> = buf.command_blocks.iter().map(|b| b.key.clone()).collect();
        assert_eq!(keys, vec![foreign(Some("closed")), fk("freminal-1")]);
        assert_eq!(buf.prompt_rows().len(), 1, "prompt rows are untouched");
    }

    #[test]
    fn an_aidless_foreign_marker_targets_the_innermost_open_foreign_block() {
        let mut buf = make_buf();
        buf.start_command_block(None, foreign(Some("sh")));
        buf.start_command_block(None, fk("freminal-1"));
        buf.start_command_block(None, foreign(Some("py")));

        let target = buf
            .open_block_for_marker(&foreign(None))
            .map(|b| b.key.clone());
        assert_eq!(target, Some(foreign(Some("py"))));

        buf.mark_output_start_row(&foreign(None));
        assert!(buf.command_blocks[0].output_start_row.is_none());
        assert!(buf.command_blocks[1].output_start_row.is_none());
        assert!(buf.command_blocks[2].output_start_row.is_some());
        buf.mark_command_start_row(&foreign(None));
        assert!(buf.command_blocks[2].command_start_row.is_some());
    }

    #[test]
    fn a_marker_with_an_aid_or_a_freminal_key_still_matches_exactly() {
        let mut buf = make_buf();
        buf.start_command_block(None, foreign(Some("sh")));
        buf.start_command_block(None, foreign(Some("py")));
        buf.start_command_block(None, fk("freminal-1"));

        assert_eq!(
            buf.open_block_for_marker(&foreign(Some("sh")))
                .map(|b| b.id),
            Some(buf.command_blocks[0].id)
        );
        assert!(buf.open_block_for_marker(&foreign(Some("nope"))).is_none());
        assert_eq!(
            buf.open_block_for_marker(&fk("freminal-1")).map(|b| b.id),
            Some(buf.command_blocks[2].id)
        );
    }

    #[test]
    fn an_aidless_foreign_marker_with_no_open_foreign_block_is_a_no_op() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("freminal-1"));
        let before = buf.command_blocks_generation();

        assert!(buf.open_block_for_marker(&foreign(None)).is_none());
        buf.mark_command_start_row(&foreign(None));
        buf.mark_output_start_row(&foreign(None));

        assert_eq!(buf.command_blocks_generation(), before);
    }

    #[test]
    fn a_block_finished_on_the_alternate_screen_stays_finished_after_leaving_it() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k"));
        buf.switch_to_alternate();
        let finished = buf.finish_command_block(Some(7), &fk("k"));
        assert_eq!(finished.len(), 1);
        buf.switch_to_primary();

        // Leaving the alternate screen cleared the alternate end_row.
        assert!(buf.command_blocks[0].end_row.is_none());
        assert_eq!(buf.command_blocks[0].exit_code, Some(7));
        assert_eq!(buf.command_blocks.open_count(), 0, "not counted as open");
        assert!(buf.open_command_block(&fk("k")).is_none());

        // Neither a second D nor a block-finishing implicit close touches it.
        let before = buf.command_blocks_generation();
        assert!(buf.finish_command_block(Some(1), &fk("k")).is_empty());
        assert!(buf.finish_innermost_foreign_open_block(Some(1)).is_empty());
        assert_eq!(buf.command_blocks_generation(), before);
        assert_eq!(buf.command_blocks[0].exit_code, Some(7), "code kept");
        assert_eq!(buf.command_blocks[0].status(), CommandStatus::Failure(7));
    }

    #[test]
    fn remove_open_blocks_keeps_a_block_finished_on_the_alternate_screen() {
        let mut buf = make_buf();
        buf.start_command_block(None, foreign(Some("x")));
        buf.switch_to_alternate();
        let _ = buf.finish_command_block(Some(0), &foreign(Some("x")));
        buf.switch_to_primary();
        assert!(buf.command_blocks[0].end_row.is_none());

        buf.remove_open_blocks(MarkerOrigin::Foreign);

        assert_eq!(buf.command_blocks.len(), 1, "the finished block stays");
    }

    #[test]
    fn no_op_operations_do_not_advance_the_generation() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k"));
        let _ = buf.finish_command_block(Some(0), &fk("k"));
        let before = buf.command_blocks_generation();

        // Nothing is open: none of these has anything to act on.
        assert!(buf.finish_command_block(Some(0), &fk("k")).is_empty());
        assert!(buf.finish_command_block(Some(0), &fk("unknown")).is_empty());
        buf.mark_command_start_row(&fk("k"));
        buf.mark_output_start_row(&fk("k"));
        buf.remove_open_blocks(MarkerOrigin::Foreign);
        buf.remove_open_blocks(MarkerOrigin::Freminal);
        let _ = buf.open_command_block(&fk("k"));

        assert_eq!(buf.command_blocks_generation(), before);
    }

    #[test]
    fn real_changes_advance_the_generation() {
        let mut buf = make_buf();
        buf.start_command_block(None, fk("k"));

        let before = buf.command_blocks_generation();
        buf.mark_command_start_row(&fk("k"));
        assert_ne!(buf.command_blocks_generation(), before, "B");

        let before = buf.command_blocks_generation();
        buf.mark_output_start_row(&fk("k"));
        assert_ne!(buf.command_blocks_generation(), before, "C");

        let before = buf.command_blocks_generation();
        let _ = buf.finish_command_block(Some(0), &fk("k"));
        assert_ne!(buf.command_blocks_generation(), before, "D");

        buf.start_command_block(None, foreign(None));
        let before = buf.command_blocks_generation();
        buf.remove_open_blocks(MarkerOrigin::Foreign);
        assert_ne!(buf.command_blocks_generation(), before, "removal");
    }

    #[test]
    fn scrollback_cap_evicts_the_oldest_keyed_block() {
        let mut buf = make_buf();
        let cap = buf.scrollback_limit;
        for i in 0..=cap {
            buf.start_command_block(None, fk(&format!("k-{i}")));
        }
        assert_eq!(buf.command_blocks.len(), cap);
        assert_eq!(buf.command_blocks[0].key, fk("k-1"), "k-0 was evicted");
    }
}
