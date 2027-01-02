// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The driver: applies operations to a `Buffer` the way the terminal handler
//! does, and runs the oracles around them.
//!
//! Only the handler's own state is shadowed here: insert mode and the two
//! reverse-wrap modes, which the buffer takes as arguments. Every other mode is
//! read back from the buffer.

use std::{convert::Infallible, sync::Arc};

use freminal_buffer::{
    buffer::{AttachOutcome, Buffer, CapturedRows, MulticellBlock, PrevCellRef, RestoreOutcome},
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage},
    placement_store::PlacementSize,
    row::{LineWidth, Row},
};
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cell_width::WidthSource,
    ftcs::MarkerKey,
    kitty_graphics::ImageUsageHint,
    modes::{
        declrmm::Declrmm, irm::Irm, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
    unicode_cells::{self, Cluster, PrevCell, Segmented, Segmenter},
};

use super::{
    attribute_change::{AttributeSnapshot, apply_choice},
    cluster_identity::ClusterHistory,
    erased_wrap::{WrapCapture, WrapChecks},
    insert_grouping::check_same_writes,
    ops::{AlternateEntry, BlockStep, EraseDisplay, EraseLine, Header, MAX_OPS, Op},
    oracles::{OracleFailure, Oracles},
    reclaim_text::{first_text_difference, read_both_screens, unpack_active},
    refused_block::{BlockAttempt, Examined},
    row_holders::RowHolders,
    search_corpus::check_search_corpus,
    straddling_tear::{StraddlingBlocks, TopRowLoss},
    wrapped_line::{cursor_on_wrapped_line, wrap_to_make},
};

/// How many sweeps of the cluster table per input are compared against
/// replays of the operations before and after them.
///
/// Each comparison replays the operations up to the sweep twice and reads
/// every screen of both replays, so an input of `n` operations with `r`
/// sweeps costs about `2 * r * n / 2` operation applications on top of its
/// own: quadratic in the length at worst, bounded by [`MAX_OPS`] operations.
/// This caps the count so the cost per input stays bounded; the sweeps past
/// it still run, under the identity oracle on the rows the run reads.
pub const TWIN_COMPARISONS_PER_INPUT: usize = MAX_OPS;

/// How many writes in insert mode per input are compared against the same
/// writes made a cluster at a time. Each costs two replays of the operations
/// before it.
pub const INSERT_COMPARISONS_PER_INPUT: usize = 16;

/// How a session hands text to the buffer in insert mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InsertWrites {
    /// Each run of clusters in one call, as the terminal handler does.
    Grouped,
    /// One call a cluster, which the grouped call must match.
    Singly,
}

/// An oracle failure and the operation it followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    /// Index of the operation after which the oracle failed; the number of
    /// operations when it was the final snapshot.
    pub op_index: usize,
    /// What failed.
    pub failure: OracleFailure,
}

/// What [`Session::judge_history`] had to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryJudgement {
    /// The primary screen is showing with no packed rows: every row was
    /// judged as the input ran.
    NothingPacked,
    /// The primary screen was judged again, with any packed history unpacked.
    Judged,
}

/// A buffer, its insert mode and its oracles.
pub struct Session {
    header: Header,
    buffer: Buffer,
    insert_mode: Irm,
    insert_writes: InsertWrites,
    insert_comparisons: usize,
    reverse_wrap: ReverseWrapAround,
    xt_rev_wrap2: XtRevWrap2,
    oracles: Oracles,
    history: ClusterHistory,
    twin_comparisons: usize,
    refused_blocks_examined: usize,
    /// Blocks reaching into the scrollback that the operations able to erase
    /// one were checked against so far.
    straddling_blocks_followed: usize,
    /// What the soft-wrap oracles have had to check so far.
    wrap_checks: WrapChecks,
    /// The screen rows the last [`Op::SaveScreenRows`] copied.
    saved_rows: Option<CapturedRows>,
    /// Blocks seen reaching into the scrollback by the compaction and
    /// compression operations since the last other operation, which hide them
    /// from the capture of the move that follows.
    carried_straddlers: Option<StraddlingBlocks>,
    /// Images placed so far: the next image's id and placement instance.
    /// Counted here rather than taken from the process-wide counters, so a
    /// replay of the same operations places the same ones.
    images_placed: u64,
}

/// Operations that move whole rows without rewriting them, which the
/// differential row oracle follows. Text is left out: it writes into the rows
/// it passes over, so which old rows it edits depends on the text.
const fn moves_rows(op: &Op) -> bool {
    matches!(
        op,
        Op::LineFeed
            | Op::ReverseIndex
            | Op::ScrollUp(_)
            | Op::ScrollDown(_)
            | Op::Unscroll(_)
            | Op::InsertLines(_)
            | Op::DeleteLines(_)
    )
}

/// Operations that can take apart or erase a block more than one row tall, and
/// so are held to the straddling-tear rule: the line moves, the edits of
/// cells (insert, delete and erase of characters, EL, ED 0 to 2), a change of
/// line size, text and blocks (which take apart whatever they land on, and
/// open columns in insert mode), the restore of saved screen rows, and ED 3,
/// which drops the scrollback. ED 22 is left out: it moves whole rows into the
/// scrollback rather than erasing cells.
const fn may_erase_straddlers(op: &Op) -> bool {
    moves_rows(op)
        || matches!(
            op,
            Op::InsertChars(_)
                | Op::DeleteChars(_)
                | Op::EraseChars(_)
                | Op::EraseLine(_)
                | Op::EraseDisplay(
                    EraseDisplay::ToEnd
                        | EraseDisplay::ToStart
                        | EraseDisplay::All
                        | EraseDisplay::Scrollback
                )
                | Op::LineWidth(_)
                | Op::Text(_)
                | Op::LongClusters(_)
                | Op::Block { .. }
                | Op::RestoreScreenRows
        )
}

/// How `op` may take a block's top-left row out of the retained rows.
const fn top_row_loss(op: &Op) -> TopRowLoss {
    if matches!(op, Op::EraseDisplay(EraseDisplay::Scrollback)) {
        TopRowLoss::Erased
    } else {
        TopRowLoss::Evicted
    }
}

impl Session {
    /// A buffer the size the header asks for.
    #[must_use]
    pub fn new(header: Header) -> Self {
        Self {
            header,
            buffer: Buffer::new(header.columns, header.rows)
                .with_scrollback_limit(header.scrollback_limit),
            insert_mode: Irm::Replace,
            insert_writes: InsertWrites::Grouped,
            insert_comparisons: 0,
            reverse_wrap: ReverseWrapAround::DontWrap,
            xt_rev_wrap2: XtRevWrap2::Disabled,
            oracles: Oracles::new(),
            history: ClusterHistory::new(),
            twin_comparisons: 0,
            refused_blocks_examined: 0,
            straddling_blocks_followed: 0,
            wrap_checks: WrapChecks::default(),
            saved_rows: None,
            carried_straddlers: None,
            images_placed: 0,
        }
    }

    /// Take the translation the operations since the last call recorded.
    #[cfg(test)]
    pub const fn take_remap(&mut self) -> Option<freminal_buffer::buffer::ReflowRemap> {
        self.buffer.take_reflow_remap()
    }

    /// The buffer, for tests that look at what the operations made.
    #[must_use]
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// The buffer, for tests that read what the operations made in ways that
    /// change how it stores rows.
    #[cfg(test)]
    pub const fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.buffer
    }

    /// How many tall block operations the refused-block rule has compared so
    /// far: those that drew nothing, on a screen the rule applies to.
    #[must_use]
    pub const fn refused_blocks_examined(&self) -> usize {
        self.refused_blocks_examined
    }

    /// How many blocks reaching into the scrollback operations that can erase
    /// one have been checked against so far, a block counting once for each
    /// operation.
    #[must_use]
    pub const fn straddling_blocks_followed(&self) -> usize {
        self.straddling_blocks_followed
    }

    /// What the soft-wrap oracles have had to check so far.
    #[must_use]
    pub const fn wrap_checks(&self) -> WrapChecks {
        self.wrap_checks
    }

    /// Apply `ops`, running the structure oracles after each and the snapshot
    /// oracles every `snapshot_spacing` operations and once at the end.
    ///
    /// # Errors
    /// Returns the first oracle failure and the operation it followed.
    pub fn run(&mut self, ops: &[Op], snapshot_spacing: usize) -> Result<(), RunFailure> {
        let spacing = snapshot_spacing.max(1);
        // The operations run so far, each a plain one, so that the oracles
        // that replay them replay exactly what ran.
        let mut history = Vec::with_capacity(ops.len());
        for (index, op) in ops.iter().enumerate() {
            let due = (index + 1) % spacing == 0;
            let composite = matches!(op, Op::EraseWrappedLine { .. });
            self.expand(op, |session, plain| {
                // A composite's cursor moves are not snapshotted: they change
                // no row.
                let snapshot = due && !(composite && matches!(plain, Op::CursorPosition { .. }));
                history.push(plain);
                session.step(&history, snapshot)
            })
            .map_err(|failure| RunFailure {
                op_index: index,
                failure,
            })?;
        }
        self.oracles
            .check_snapshot(&mut self.buffer)
            .map_err(|failure| RunFailure {
                op_index: ops.len(),
                failure,
            })
    }

    /// Apply the last operation of `history` and hold the buffer to every
    /// oracle that follows one, the snapshot oracles when `snapshot` says so.
    fn step(&mut self, history: &[Op], snapshot_due: bool) -> Result<(), OracleFailure> {
        let Some((op, earlier)) = history.split_last() else {
            return Ok(());
        };
        let index = earlier.len();
        let attributes = match op {
            Op::ChangeAttributes {
                area,
                extent,
                change,
            } => Some(AttributeSnapshot::capture(
                &self.buffer,
                *area,
                *extent,
                *change,
            )),
            _ => None,
        };
        let compacting = matches!(op, Op::CompactIdle(_));
        let before = compacting.then(|| Oracles::capture_rows(&self.buffer));
        let carried = self.carry_straddlers(op);
        let tracking = may_erase_straddlers(op);
        if tracking {
            // Drop what earlier operations recorded, so the translation
            // read afterwards is this operation's alone.
            let _ = self.buffer.take_reflow_remap();
        }
        let numbered = moves_rows(op).then(|| {
            (
                Oracles::capture_numbered(&self.buffer),
                RowHolders::capture(&self.buffer),
            )
        });
        let straddlers = tracking.then(|| {
            let mut straddlers = StraddlingBlocks::capture(&self.buffer);
            if let Some(carried) = carried {
                straddlers.absorb(carried);
            }
            straddlers
        });
        // Read before the operation, from the state it will act on.
        let rotates_after_restore = match (op, numbered.as_ref()) {
            (Op::Unscroll(n), Some((numbered, _))) => {
                self.unscroll_rotates_after_restore(*n, numbered.scrollback_rows())
            }
            _ => false,
        };
        let attempt = match op {
            Op::Block { sizing, .. } => BlockAttempt::capture(&self.buffer, *sizing),
            _ => None,
        };
        let wraps = WrapCapture::capture(&self.buffer, op);
        self.apply(op);
        self.check_cut_and_wraps(op, earlier, &wraps)?;
        if let Some(attempt) = attempt
            && attempt.check(&self.buffer)? == Examined::NothingDrawn
        {
            self.refused_blocks_examined += 1;
        }
        let remap = tracking.then(|| self.buffer.take_reflow_remap());
        let remap = remap.flatten();
        // Skipped, as for the row oracle: the restore's pending
        // translation plus an in-place scroll-down tail cannot be
        // followed.
        if !rotates_after_restore {
            if let Some((numbered, holders)) = numbered {
                Oracles::check_moved_rows(&numbered, remap.as_ref(), &self.buffer)?;
                holders.check(&numbered, remap.as_ref(), &self.buffer)?;
            }
            if let Some(straddlers) = straddlers {
                straddlers.check(remap.as_ref(), &self.buffer, top_row_loss(op))?;
                self.straddling_blocks_followed += straddlers.followed();
            }
        }
        if let Some(snapshot) = attributes {
            snapshot.check(&self.buffer)?;
        }
        if let Some(before) = before {
            Oracles::check_rows_unchanged(&before, &self.buffer)?;
        }
        self.oracles.check_structure(&self.buffer)?;
        self.history.observe_rows(&self.buffer)?;
        self.check_insert_grouping(history, index)?;
        if matches!(op, Op::ReclaimClusters) {
            self.check_reclaim(history, index)?;
        }
        if snapshot_due {
            self.oracles.check_snapshot(&mut self.buffer)?;
        }
        Ok(())
    }

    /// The checks that come straight after `op`, the operation following
    /// `earlier`: the search cut, before any other oracle reads the rows, and
    /// then the soft wraps captured before it.
    fn check_cut_and_wraps(
        &mut self,
        op: &Op,
        earlier: &[Op],
        wraps: &WrapCapture,
    ) -> Result<(), OracleFailure> {
        if matches!(op, Op::SearchCorpus) {
            self.check_search_cut(earlier)?;
        }
        wraps.check(&self.buffer, &mut self.wrap_checks)
    }

    /// The write at `ops[index]`, if it put more than one character in insert
    /// mode, left what writing its clusters one at a time leaves.
    fn check_insert_grouping(&mut self, ops: &[Op], index: usize) -> Result<(), OracleFailure> {
        let (Op::Text(text) | Op::LongClusters(text) | Op::Block { text, .. }) = &ops[index] else {
            return Ok(());
        };
        if !self.insert_mode.is_insert()
            || text.chars().nth(1).is_none()
            || self.insert_comparisons >= INSERT_COMPARISONS_PER_INPUT
        {
            return Ok(());
        }
        self.insert_comparisons += 1;
        let mut grouped = Self::replay(self.header, &ops[..index]);
        let mut singly = Self::replay(self.header, &ops[..index]);
        singly.insert_writes = InsertWrites::Singly;
        grouped.apply(&ops[index]);
        singly.apply(&ops[index]);
        check_same_writes(&grouped.buffer, &singly.buffer)
    }

    /// Hand `clusters` to the buffer in the current insert mode.
    fn insert_clusters(&mut self, clusters: &[Cluster]) {
        match self.insert_writes {
            InsertWrites::Grouped => self
                .buffer
                .insert_clusters_in_mode(clusters, self.insert_mode),
            InsertWrites::Singly => {
                for cluster in clusters {
                    self.buffer
                        .insert_clusters_in_mode(std::slice::from_ref(cluster), self.insert_mode);
                }
            }
        }
    }

    /// The search corpus of the screen showing, cut here, equals the full
    /// flatten and stores no row differently. The flatten reads a replay of
    /// `ops`, the operations before the cut, so that the run's compressed rows
    /// stay compressed for the operations after it.
    fn check_search_cut(&mut self, ops: &[Op]) -> Result<(), OracleFailure> {
        let mut twin = Self::replay(self.header, ops);
        if !self.matches_run(&twin.buffer) {
            return Err(OracleFailure::ReplayDiverged);
        }
        check_search_corpus(&mut self.buffer, &mut twin.buffer, |buffer| {
            buffer.search_text_corpus()
        })
    }

    /// Judge what no check during the run could: compressed history, and a
    /// primary screen parked behind the alternate one, which a resize may
    /// have changed since it was last looked at. Unpack it and run the
    /// structure oracles once more, with the primary screen's memory. Call it
    /// once, after the last [`Self::run`]: it unpacks rows and may switch
    /// screens, so the session is good for nothing else afterwards.
    ///
    /// # Errors
    /// Returns the first rule the primary screen's rows break.
    pub fn judge_history(&mut self) -> Result<HistoryJudgement, OracleFailure> {
        if self.buffer.is_alternate_screen() {
            self.buffer.switch_to_primary();
        } else if !self.buffer.rows().iter().any(Row::is_evicted) {
            return Ok(HistoryJudgement::NothingPacked);
        }
        unpack_active(&mut self.buffer);
        self.oracles.check_structure(&self.buffer)?;
        Ok(HistoryJudgement::Judged)
    }

    /// What the straddling-tear oracle carries into the operation `op`.
    ///
    /// Compaction and compression change no row's content and move none, but
    /// pack rows the next capture could not read. So a block seen before
    /// them is remembered across them, and handed to the operation after them
    /// (which uses it if it passes `may_erase_straddlers`). Any other
    /// operation drops the memory.
    fn carry_straddlers(&mut self, op: &Op) -> Option<StraddlingBlocks> {
        if matches!(op, Op::CompactIdle(_) | Op::CompressIdle(_)) {
            let mut seen = StraddlingBlocks::capture(&self.buffer);
            if let Some(earlier) = self.carried_straddlers.take() {
                seen.absorb(earlier);
            }
            self.carried_straddlers = Some(seen);
            None
        } else if matches!(op, Op::SearchCorpus) {
            // It changes nothing, so what was carried is still ahead.
            None
        } else {
            self.carried_straddlers.take()
        }
    }

    /// A session that has applied `ops` and nothing else: no oracles, no
    /// snapshots. The operations are deterministic, so it holds the state the
    /// run had at that point, and reading it as freely as a reader wants
    /// leaves the run's own buffer alone.
    fn replay(header: Header, ops: &[Op]) -> Self {
        let mut twin = Self::new(header);
        for op in ops {
            twin.apply(op);
        }
        twin
    }

    /// The sweep at `ops[index]` changed no cell's text, and every id it left
    /// in a cell still names what it did.
    ///
    /// Two replays are built: one of the operations before the sweep, one of
    /// them and the sweep. Each is read in full, both screens, compressed
    /// rows decompressed. The text must be equal, and the ids the second
    /// holds go through the identity oracle, which is how the compressed rows
    /// and the screen not showing are covered. The run's buffer is only
    /// compared (table counters and the visible rows) with the second replay,
    /// to catch a replay that is not the run.
    fn check_reclaim(&mut self, ops: &[Op], index: usize) -> Result<(), OracleFailure> {
        if self.twin_comparisons >= TWIN_COMPARISONS_PER_INPUT {
            return Ok(());
        }
        self.twin_comparisons += 1;
        let mut before = Self::replay(self.header, &ops[..index]);
        let mut after = Self::replay(self.header, &ops[..=index]);
        if !self.matches_run(&after.buffer) {
            return Err(OracleFailure::ReplayDiverged);
        }
        let was = read_both_screens(&mut before.buffer);
        let now = read_both_screens(&mut after.buffer);
        if let Some(failure) = first_text_difference(&was, &now) {
            return Err(failure);
        }
        for read in &now {
            self.history
                .observe(read.chars.iter().copied(), after.buffer.clusters())?;
        }
        Ok(())
    }

    /// Whether `twin` holds what the run's buffer holds, as far as is cheap
    /// to see: the screen, the retained rows, the cluster table's counters and
    /// the cells of the screen's rows.
    fn matches_run(&self, twin: &Buffer) -> bool {
        let run = &self.buffer;
        let (run_table, twin_table) = (run.clusters(), twin.clusters());
        run.kind() == twin.kind()
            && run.rows().len() == twin.rows().len()
            && run_table.len() == twin_table.len()
            && run_table.byte_len() == twin_table.byte_len()
            && run_table.multicell_byte_len() == twin_table.multicell_byte_len()
            && run
                .visible_rows(0)
                .iter()
                .map(|row| (row.cells(), row.line_width))
                .eq(twin
                    .visible_rows(0)
                    .iter()
                    .map(|row| (row.cells(), row.line_width)))
    }

    /// Whether an unscroll of `n` lines rotates the screen after restoring
    /// scrollback, given `scrollback_rows` lines of it.
    ///
    /// The buffer restores `min(n, region height)` lines when the region
    /// adjoins the scrollback (primary screen, top margin on the first row,
    /// no partial left/right margins), at most as many as the scrollback
    /// holds, and scrolls the screen down for what is left, which rewrites
    /// screen rows in place while the restore's translation is pending. Rows
    /// are then not expected to hold their content at the translation's
    /// number. The oracle skip stays because the tail is plain SD: it rotates
    /// rows without recording a remap, so the content under a row number
    /// changes with no translation the oracle could follow.
    /// Any other unscroll is a plain scroll down, which is checked.
    fn unscroll_rotates_after_restore(&self, n: usize, scrollback_rows: usize) -> bool {
        let (top, bottom) = self.buffer.scroll_region();
        let (left, right) = self.buffer.left_right_margins();
        let partial_margins = self.buffer.is_declrmm_enabled() == Declrmm::Enabled
            && !(left == 0 && right + 1 >= self.buffer.terminal_width());
        let adjoins_scrollback = !self.buffer.is_alternate_screen() && top == 0 && !partial_margins;
        let wanted = n.min(bottom.saturating_sub(top) + 1);
        adjoins_scrollback && wanted > wanted.min(scrollback_rows)
    }

    /// Apply one operation.
    pub fn apply(&mut self, op: &Op) {
        match op {
            Op::Block { sizing, text } => self.place_block(*sizing, text),
            Op::Text(text) | Op::LongClusters(text) => self.write_text(text),
            Op::InsertChars(n) => self.buffer.insert_spaces(*n),
            Op::DeleteChars(n) => self.buffer.delete_chars(*n),
            Op::EraseChars(n) => self.buffer.erase_chars(*n),
            Op::EraseLine(EraseLine::ToEnd) => self.buffer.erase_line_to_end(),
            Op::EraseLine(EraseLine::ToStart) => self.buffer.erase_line_to_beginning(),
            Op::EraseLine(EraseLine::All) => self.buffer.erase_line(),
            Op::EraseDisplay(kind) => self.erase_display(*kind),
            Op::InsertLines(n) => self.buffer.insert_lines(*n),
            Op::DeleteLines(n) => self.buffer.delete_lines(*n),
            Op::ScrollUp(n) => self.buffer.scroll_region_up_n(*n),
            Op::ScrollDown(n) => self.buffer.scroll_region_down_n(*n),
            Op::LineFeed => self.buffer.handle_lf(),
            Op::ReverseIndex => self.buffer.handle_ri(),
            Op::CarriageReturn => self.buffer.handle_cr(),
            Op::CursorPosition { x, y } => self.buffer.set_cursor_pos(Some(*x), Some(*y)),
            Op::CursorMove { dx, dy } => self.buffer.move_cursor_relative(*dx, *dy),
            Op::SaveCursor => self.buffer.save_cursor(),
            Op::RestoreCursor => self.buffer.restore_cursor(),
            Op::ScrollRegion { top, bottom } => self.buffer.set_scroll_region(*top, *bottom),
            Op::LeftRightMargins { left, right } => {
                // The margins only take effect while DECLRMM is set, and the
                // handler never sends them otherwise.
                if self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
                    self.buffer.set_left_right_margins(*left, *right);
                }
            }
            Op::LeftRightMarginMode(mode) => {
                self.buffer.set_declrmm(*mode);
                // The handler resets every line size on each set of the mode.
                if *mode == Declrmm::Enabled {
                    self.buffer.reset_line_sizes();
                }
            }
            Op::Autowrap(mode) => self.buffer.set_wrap(*mode),
            Op::InsertMode(mode) => self.insert_mode = *mode,
            Op::LineWidth(width) => self.set_line_width(*width),
            Op::Resize { columns, rows } => {
                let width = self.buffer.terminal_width();
                // The PTY thread always sits at the live bottom (offset 0).
                let _ = self.buffer.set_size(*columns, *rows, 0);
                // The handler hands the remap on to the things that follow
                // rows; nothing here does, so it is dropped.
                let _ = self.buffer.take_reflow_remap();
                // Any width change reflows the primary screen, showing or
                // parked. The alternate screen is only clipped.
                if self.buffer.terminal_width() != width {
                    self.oracles.forget_screen(BufferType::Primary);
                }
            }
            Op::EnterAlternate(entry) => self.enter_alternate(*entry),
            Op::LeaveAlternate => {
                if self.buffer.is_alternate_screen() {
                    self.buffer.switch_to_primary();
                }
            }
            Op::CompactIdle(budget) => {
                let _ = self.buffer.compact_idle_scrollback(*budget);
            }
            Op::CompressIdle(budget) => {
                let _ = self.buffer.compress_idle_scrollback(*budget);
            }
            Op::ReclaimClusters => {
                let _ = self.buffer.reclaim_clusters(&[]);
            }
            Op::FullReset => {
                self.buffer.full_reset();
                self.insert_mode = Irm::Replace;
                self.reverse_wrap = ReverseWrapAround::DontWrap;
                self.xt_rev_wrap2 = XtRevWrap2::Disabled;
                self.oracles.forget_screen(BufferType::Primary);
                self.oracles.forget_screen(BufferType::Alternate);
            }
            Op::TabForwardOne => self.buffer.advance_to_next_tab_stop(),
            Op::TabForward(n) => self.buffer.tab_forward(*n),
            Op::TabBackward(n) => self.buffer.tab_backward(*n),
            Op::TabSet => self.buffer.set_tab_stop(),
            Op::TabClear => self.buffer.clear_tab_stop_at_cursor(),
            Op::TabClearAll => self.buffer.clear_all_tab_stops(),
            Op::CursorBack(n) => {
                self.buffer
                    .cursor_back(*n, self.reverse_wrap, self.xt_rev_wrap2);
            }
            Op::ReverseWrap(mode) => self.reverse_wrap = *mode,
            Op::ExtendedReverseWrap(mode) => self.xt_rev_wrap2 = *mode,
            Op::OriginMode(mode) => self.buffer.set_decom(*mode),
            Op::Unscroll(n) => self.buffer.unscroll_n(*n),
            Op::PromptMark => self.buffer.mark_prompt_row(),
            Op::CommandBlock(step) => self.command_block_step(*step),
            Op::PlaceImage { columns, rows } => self.place_image(*columns, *rows),
            Op::ChangeAttributes {
                area,
                extent,
                change,
            } => {
                let change = *change;
                self.buffer
                    .change_attributes(*area, *extent, &|tag| apply_choice(change, tag));
            }
            Op::SaveScreenRows { first, last } => self.save_screen_rows(*first, *last),
            Op::RestoreScreenRows => self.restore_screen_rows(),
            // Cut by the check in `run`, which has to see the rows before and
            // after it.
            Op::SearchCorpus => {}
            Op::EraseWrappedLine { .. } => self.erase_wrapped_line(op),
        }
    }

    fn erase_wrapped_line(&mut self, op: &Op) {
        let applied: Result<(), Infallible> = self.expand(op, |session, plain| {
            session.apply(&plain);
            Ok(())
        });
        match applied {
            Ok(()) => {}
        }
    }

    /// Hand `each`, in turn, the plain operations `op` stands for, each chosen
    /// from the buffer as the one before it left it. Only
    /// [`Op::EraseWrappedLine`] stands for more than itself: a write that makes
    /// a wrap when none is on screen, the cursor move onto the wrap, and a
    /// plain EL 0.
    fn expand<E>(
        &mut self,
        op: &Op,
        mut each: impl FnMut(&mut Self, Op) -> Result<(), E>,
    ) -> Result<(), E> {
        let Op::EraseWrappedLine {
            pair,
            side,
            column,
            start_row,
            text,
        } = op
        else {
            return each(self, op.clone());
        };
        let make = wrap_to_make(&self.buffer, *start_row, *text);
        for plain in make.into_iter().flatten() {
            each(self, plain)?;
        }
        if let Some((x, y)) = cursor_on_wrapped_line(&self.buffer, *pair, *side, *column) {
            each(self, Op::CursorPosition { x, y })?;
        }
        each(self, Op::EraseLine(EraseLine::ToEnd))
    }

    /// XTSAVE of the screen rows `first..=last`; a range the buffer cannot
    /// copy clears what was kept.
    fn save_screen_rows(&mut self, first: usize, last: usize) {
        self.saved_rows = self.buffer.capture_visible_rows(first, last);
    }

    /// XTRESTORE of the rows kept, if any. A width change since the copy
    /// writes nothing.
    fn restore_screen_rows(&mut self) {
        if let Some(saved) = &self.saved_rows {
            let _outcome: RestoreOutcome = self.buffer.restore_rows_at_top(saved);
        }
    }

    /// One marker of a command block, as the handler sends it: every block
    /// has the same identifier.
    fn command_block_step(&mut self, step: BlockStep) {
        let key = MarkerKey::freminal("fuzz");
        match step {
            BlockStep::Open => {
                let _ = self.buffer.start_command_block(None, key);
            }
            BlockStep::CommandStart => self.buffer.mark_command_start_row(&key),
            BlockStep::OutputStart => self.buffer.mark_output_start_row(&key),
            BlockStep::Close => {
                let _ = self.buffer.finish_command_block(Some(0), &key);
            }
        }
    }

    /// A one-pixel image placed on the cursor's cell, spanning `columns` by
    /// `rows` cells, as a kitty put with `C=1` records it: the cursor stays
    /// and the buffer is not scrolled.
    fn place_image(&mut self, columns: usize, rows: usize) {
        self.images_placed += 1;
        let id = self.images_placed;
        let origin_row = self
            .buffer
            .row_index_of(self.buffer.cursor_row_number())
            .unwrap_or(0);
        let origin_col = self
            .buffer
            .cursor_screen_pos()
            .x
            .min(self.buffer.terminal_width().saturating_sub(1));
        self.buffer.insert_image(InlineImage {
            id,
            pixels: Arc::from(vec![0_u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
        let size = PlacementSize {
            cols: u32::try_from(columns).unwrap_or(1),
            rows: u32::try_from(rows).unwrap_or(1),
            mode: ImageSizeMode::NativePixels,
        };
        let _ = self.buffer.place_image_at(
            id,
            origin_row,
            origin_col,
            size,
            ImageProtocol::Kitty,
            None,
            None,
            0,
            None,
            id,
            None,
        );
    }

    fn set_line_width(&mut self, width: LineWidth) {
        self.buffer.set_cursor_line_width(width);
    }

    fn erase_display(&mut self, kind: EraseDisplay) {
        match kind {
            EraseDisplay::ToEnd => self.buffer.erase_to_end_of_display(),
            EraseDisplay::ToStart => self.buffer.erase_to_beginning_of_display(),
            EraseDisplay::All => self.buffer.erase_display(),
            EraseDisplay::Scrollback => self.buffer.erase_scrollback(),
            EraseDisplay::ScreenToScrollback => {
                // The alternate screen has no scrollback to push into, so the
                // handler makes this a plain ED 2 there.
                if self.buffer.is_alternate_screen() {
                    self.buffer.erase_display();
                } else {
                    self.buffer.erase_display_to_scrollback();
                }
            }
        }
    }

    fn enter_alternate(&mut self, entry: AlternateEntry) {
        if self.buffer.is_alternate_screen() {
            return;
        }
        match entry {
            AlternateEntry::Plain => self.buffer.switch_to_alternate(),
            AlternateEntry::SavingAndCleared => {
                self.buffer.save_cursor();
                self.buffer.switch_to_alternate_cleared();
                self.oracles.forget_screen(BufferType::Alternate);
            }
        }
    }

    /// An OSC 66 sequence, as the handler draws it: no explicit width and no
    /// scale is ordinary text; a scale or fraction makes each cell of the
    /// text a block of its natural width; an explicit width makes all the
    /// text one block.
    fn place_block(&mut self, sizing: TextSizing, text: &str) {
        let decoded = unicode_cells::decode_terminal_text(text.as_bytes());
        if decoded.is_empty() {
            return;
        }
        if !sizing.width.is_natural() {
            let Some(text) = TChar::from_block_text(&decoded, self.buffer.clusters_mut()) else {
                return;
            };
            let block = MulticellBlock {
                text,
                width: sizing.width.get(),
                source: WidthSource::Explicit,
            };
            self.buffer
                .insert_multicells(sizing, &[block], self.insert_mode);
        } else if sizing.fractional.is_some() || sizing.scale != TextScale::default() {
            let segmented =
                Segmenter::segment_scaled(None, sizing.scale, &decoded, self.buffer.clusters_mut());
            let blocks: Vec<MulticellBlock> = segmented
                .clusters
                .iter()
                .filter_map(|cluster| {
                    Some(MulticellBlock {
                        text: cluster.text,
                        width: u8::try_from(cluster.width.columns()).ok()?,
                        source: WidthSource::Natural,
                    })
                })
                .collect();
            self.buffer
                .insert_multicells(sizing, &blocks, self.insert_mode);
        } else {
            let segmented =
                Segmenter::segment_scaled(None, sizing.scale, &decoded, self.buffer.clusters_mut());
            if !segmented.clusters.is_empty() {
                self.insert_clusters(&segmented.clusters);
            }
        }
    }

    /// Ordinary text: segmented against the cell before the cursor, so marks
    /// and selectors attach to it, then inserted.
    fn write_text(&mut self, text: &str) {
        let decoded = unicode_cells::decode_terminal_text(text.as_bytes());
        if decoded.is_empty() {
            return;
        }
        let previous = self.buffer.previous_cell_for_attach();
        let (segmented, previous) = self.segment_against(&decoded, previous);
        if let (Some(previous), Some(attach)) = (previous, segmented.attach) {
            // Whether the attach applied, joined a block or was ignored, the
            // oracles read the rows afterwards.
            let _outcome: AttachOutcome = self.buffer.apply_attach(previous, attach);
        }
        if !segmented.clusters.is_empty() {
            self.insert_clusters(&segmented.clusters);
        }
    }

    /// Segment `decoded` against the cell before the cursor. A block's text
    /// can be far longer than a cell's, so a block is joined through its last
    /// grapheme only.
    fn segment_against(
        &mut self,
        decoded: &str,
        previous: Option<PrevCellRef>,
    ) -> (Segmented, Option<PrevCellRef>) {
        let Some(cell) = previous else {
            let segmented = Segmenter::segment(None, decoded, self.buffer.clusters_mut());
            return (segmented, None);
        };
        let owned = std::str::from_utf8(cell.text.as_bytes_with(self.buffer.clusters()))
            .ok()
            .map(str::to_owned);
        let prev = owned.as_deref().map(|text| PrevCell {
            text: if cell.multicell.is_some() {
                unicode_cells::attach_tail(text)
            } else {
                text
            },
            width: cell.width,
            source: cell.source,
        });
        let segmented = Segmenter::segment(prev, decoded, self.buffer.clusters_mut());
        (segmented, Some(cell))
    }
}

#[cfg(test)]
mod tests {
    use freminal_buffer::{
        cell::Cell,
        row::{Row, RowJoin, RowOrigin},
    };
    use freminal_common::buffer_states::{
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
    };

    use super::*;

    fn header() -> Header {
        Header {
            columns: 10,
            rows: 4,
            scrollback_limit: 10,
            snapshot_spacing: 1,
        }
    }

    fn long_cluster() -> String {
        "a\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}".to_owned()
    }

    /// The raw id of the first cluster cell the retained rows hold.
    fn first_cluster_raw(session: &Session) -> Option<u32> {
        session
            .buffer
            .rows()
            .iter()
            .flat_map(|row| row.cells().iter())
            .find_map(|cell| match cell.tchar() {
                TChar::Cluster(id) => Some(id.raw()),
                _ => None,
            })
    }

    #[test]
    fn a_cell_whose_id_was_seen_naming_other_text_fails_the_run() {
        let mut session = Session::new(header());
        session.apply(&Op::LongClusters(long_cluster()));
        let raw = first_cluster_raw(&session).expect("a cluster cell");
        session.history.pretend_seen(raw, "some other text");
        assert_eq!(
            session.run(&[Op::CarriageReturn], 1),
            Err(RunFailure {
                op_index: 0,
                failure: OracleFailure::ClusterIdReissued { raw }
            })
        );
    }

    #[test]
    fn a_cell_whose_entry_was_freed_while_it_held_the_id_fails_the_run() {
        let mut session = Session::new(header());
        session.apply(&Op::LongClusters(long_cluster()));
        let raw = first_cluster_raw(&session).expect("a cluster cell");
        // A sweep that marks nothing: what a sweep that forgot a holder does.
        let _ = session
            .buffer
            .clusters_mut()
            .reclaim(&freminal_common::buffer_states::cluster_table::ClusterMarks::new());
        assert_eq!(
            session.run(&[Op::CarriageReturn], 1),
            Err(RunFailure {
                op_index: 0,
                failure: OracleFailure::ClusterIdDangling { raw }
            })
        );
    }

    #[test]
    fn a_replay_that_is_not_the_run_is_reported_as_a_harness_fault() {
        let mut session = Session::new(header());
        // Applied behind the run's back, so the replay of the operations the
        // run is given cannot reach the state the buffer is in.
        session.apply(&Op::LongClusters(long_cluster()));
        assert_eq!(
            session.run(&[Op::ReclaimClusters], 1),
            Err(RunFailure {
                op_index: 0,
                failure: OracleFailure::ReplayDiverged
            })
        );
    }

    #[test]
    fn only_a_write_of_several_characters_in_insert_mode_is_compared() {
        let mut session = Session::new(header());
        let ops = [
            Op::Text("abc".to_owned()),
            Op::InsertMode(Irm::Insert),
            Op::Text("x".to_owned()),
            Op::Text("def".to_owned()),
        ];
        assert_eq!(session.run(&ops, 1), Ok(()));
        assert_eq!(session.insert_comparisons, 1);
    }

    #[test]
    fn a_sweep_that_frees_text_no_cell_holds_passes_the_replay_comparison() {
        let mut session = Session::new(header());
        let ops = [
            Op::LongClusters(long_cluster()),
            Op::EraseDisplay(EraseDisplay::All),
            Op::ReclaimClusters,
            Op::LongClusters(long_cluster()),
            Op::ReclaimClusters,
        ];
        assert_eq!(session.run(&ops, 1), Ok(()));
        assert_eq!(session.twin_comparisons, 2);
    }

    /// A session whose block has its top row in the scrollback and its lower
    /// row on the screen, with the cursor on that screen row.
    fn straddling_session() -> Session {
        let mut session = Session::new(header());
        let setup = [
            Op::CursorPosition { x: 0, y: 3 },
            Op::Block {
                sizing: TextSizing {
                    scale: TextScale::clamped(2),
                    ..TextSizing::default()
                },
                text: "a".to_owned(),
            },
            Op::LineFeed,
            Op::LineFeed,
            Op::LineFeed,
            Op::LineFeed,
            Op::CursorPosition { x: 0, y: 0 },
        ];
        assert_eq!(session.run(&setup, 1), Ok(()));
        session
    }

    #[test]
    fn the_straddling_oracle_runs_after_every_operation_that_can_erase_a_block() {
        let tall_block = Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "b".to_owned(),
        };
        let erasing = [
            ("ICH", Op::InsertChars(1)),
            ("DCH", Op::DeleteChars(1)),
            ("ECH", Op::EraseChars(1)),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd)),
            ("EL 1", Op::EraseLine(EraseLine::ToStart)),
            ("EL 2", Op::EraseLine(EraseLine::All)),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd)),
            ("ED 1", Op::EraseDisplay(EraseDisplay::ToStart)),
            ("ED 2", Op::EraseDisplay(EraseDisplay::All)),
            ("ED 3", Op::EraseDisplay(EraseDisplay::Scrollback)),
            ("DECDWL", Op::LineWidth(LineWidth::DoubleWidth)),
            ("text", Op::Text("x".to_owned())),
            ("long clusters", Op::LongClusters(long_cluster())),
            ("block", tall_block),
            ("restore", Op::RestoreScreenRows),
            ("line feed", Op::LineFeed),
        ];
        for (name, op) in erasing {
            let mut session = straddling_session();
            session.apply(&Op::SaveScreenRows { first: 1, last: 1 });
            let before = session.straddling_blocks_followed();
            assert_eq!(session.run(std::slice::from_ref(&op), 1), Ok(()), "{name}");
            assert!(
                session.straddling_blocks_followed() > before,
                "{name}: the oracle followed the straddling block"
            );
        }
    }

    #[test]
    fn the_straddling_oracle_does_not_run_after_an_operation_that_cannot_erase_a_block() {
        for (name, op) in [
            ("CR", Op::CarriageReturn),
            ("cursor move", Op::CursorMove { dx: 1, dy: 0 }),
            ("ED 22", Op::EraseDisplay(EraseDisplay::ScreenToScrollback)),
            ("save rows", Op::SaveScreenRows { first: 1, last: 1 }),
        ] {
            let mut session = straddling_session();
            let before = session.straddling_blocks_followed();
            assert_eq!(session.run(std::slice::from_ref(&op), 1), Ok(()), "{name}");
            assert_eq!(session.straddling_blocks_followed(), before, "{name}");
        }
    }

    #[test]
    fn a_restore_of_saved_rows_over_a_straddling_block_erases_it_whole() {
        let mut session = straddling_session();
        assert_eq!(
            session.run(
                &[
                    Op::SaveScreenRows { first: 1, last: 1 },
                    Op::RestoreScreenRows
                ],
                1
            ),
            Ok(())
        );
        assert!(
            session
                .buffer()
                .rows()
                .iter()
                .all(|row| row.cells().iter().all(|cell| cell.multicell().is_none())),
            "the block is gone on every row"
        );
    }

    #[test]
    fn a_save_that_cannot_copy_clears_what_was_kept() {
        let mut session = straddling_session();
        session.apply(&Op::SaveScreenRows { first: 1, last: 1 });
        assert!(session.saved_rows.is_some());
        session.apply(&Op::SaveScreenRows { first: 2, last: 1 });
        assert!(session.saved_rows.is_none());
    }

    /// The row at `index` of the buffer, and nothing above it but a blank row:
    /// what a torn block leaves.
    ///
    /// The torn block is made by hand, since a correct buffer cannot be made
    /// to tear one on demand: a test using it proves that the oracle fires,
    /// not that the buffer is correct.
    fn torn_from(session: &Session, index: usize) -> Vec<Row> {
        let width = session.buffer().terminal_width();
        let row =
            |cells| Row::from_cells(width, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells);
        vec![
            row(Vec::new()),
            row(session.buffer().rows()[index].cells().to_vec()),
        ]
    }

    /// The index of the newest row holding the second row of a block.
    fn second_block_row(session: &Session) -> usize {
        session
            .buffer()
            .rows()
            .iter()
            .rposition(|row| {
                !row.is_evicted()
                    && row
                        .cells()
                        .first()
                        .and_then(Cell::multicell)
                        .is_some_and(|cell| cell.dy() == 1)
            })
            .expect("a block's second row is retained")
    }

    fn small_block() -> Op {
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        }
    }

    /// Hold the torn rows to the memory `session` has after `ops`.
    fn tear_after(header: Header, ops: &[Op]) -> Result<(), OracleFailure> {
        let mut session = Session::new(header);
        assert_eq!(session.run(ops, header.snapshot_spacing), Ok(()));
        let torn = torn_from(&session, second_block_row(&session));
        session.oracles.check_rows(&torn, session.buffer.clusters())
    }

    #[test]
    fn a_primary_block_torn_after_a_reflow_behind_the_alternate_screen_is_reported() {
        let header = Header {
            columns: 10,
            rows: 4,
            scrollback_limit: 1,
            snapshot_spacing: 1,
        };
        let mut ops = vec![small_block()];
        // The block's top row is evicted, and another block like it is drawn.
        ops.extend([const { Op::LineFeed }; 5]);
        ops.extend([
            Op::CursorPosition { x: 0, y: 1 },
            small_block(),
            Op::EnterAlternate(AlternateEntry::Plain),
            Op::Resize {
                columns: 8,
                rows: 4,
            },
            Op::LeaveAlternate,
        ]);
        assert_eq!(
            tear_after(header, &ops),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    #[test]
    fn a_block_erased_by_an_alternate_height_shrink_excuses_no_other() {
        let header = Header {
            columns: 10,
            rows: 6,
            scrollback_limit: 1,
            snapshot_spacing: 1,
        };
        let ops = [
            Op::EnterAlternate(AlternateEntry::Plain),
            small_block(),
            Op::CursorPosition { x: 0, y: 3 },
            small_block(),
            // Cuts through the first block, which goes whole.
            Op::Resize {
                columns: 10,
                rows: 5,
            },
        ];
        assert_eq!(
            tear_after(header, &ops),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    /// Draw a block and compress the history holding the whole of it.
    fn whole_block_in_packed_history() -> Session {
        let mut session = Session::new(Header {
            columns: 10,
            rows: 3,
            scrollback_limit: 8,
            snapshot_spacing: 1,
        });
        let mut ops = vec![small_block()];
        ops.extend([const { Op::LineFeed }; 4]);
        ops.extend([Op::CompactIdle(300), Op::CompressIdle(300)]);
        assert_eq!(session.run(&ops, 1), Ok(()));
        let rows = session.buffer().rows();
        assert!(rows[0].is_evicted() && rows[1].is_evicted(), "setup");
        session
    }

    /// The second row of a block, below a blank row on the primary screen,
    /// excused because the block's top row was evicted.
    fn remnant_below_a_blank_row() -> Session {
        let mut session = Session::new(Header {
            columns: 10,
            rows: 3,
            scrollback_limit: 2,
            snapshot_spacing: 1,
        });
        let mut ops = vec![small_block()];
        // The block's top row is evicted.
        ops.extend([const { Op::LineFeed }; 5]);
        // The lower row comes back and moves down a row.
        ops.extend([
            Op::Unscroll(2),
            Op::CursorPosition { x: 0, y: 0 },
            Op::InsertLines(1),
        ]);
        assert_eq!(session.run(&ops, 1), Ok(()));
        session
    }

    /// Return the remnant to history, compress it, and forget that the block's
    /// top row was evicted, so what is left is a torn block.
    ///
    /// The torn block is made by hand, since a correct buffer cannot be made
    /// to tear one on demand: a test using it proves that the oracle fires,
    /// not that the buffer is correct.
    fn torn_block_in_packed_history() -> Session {
        let mut session = remnant_below_a_blank_row();
        let ops = [
            Op::CursorPosition { x: 0, y: 2 },
            Op::LineFeed,
            Op::LineFeed,
            Op::CompactIdle(300),
            Op::CompressIdle(300),
        ];
        assert_eq!(session.run(&ops, 1), Ok(()));
        let rows = session.buffer().rows();
        assert!(rows[0].is_evicted() && rows[1].is_evicted(), "setup");
        session.oracles = Oracles::new();
        assert_eq!(session.oracles.check_structure(&session.buffer), Ok(()));
        session
    }

    #[test]
    fn a_whole_block_in_packed_history_is_judged_and_passes() {
        let mut session = whole_block_in_packed_history();
        assert_eq!(session.judge_history(), Ok(HistoryJudgement::Judged));
        assert!(!session.buffer().rows().iter().any(Row::is_evicted));
    }

    #[test]
    fn a_torn_block_in_packed_history_is_reported_only_by_the_final_judge() {
        let mut session = torn_block_in_packed_history();
        assert_eq!(
            session.judge_history(),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    #[test]
    fn a_torn_block_behind_the_alternate_screen_is_reported_by_the_final_judge() {
        let mut session = torn_block_in_packed_history();
        assert_eq!(
            session.run(&[Op::EnterAlternate(AlternateEntry::Plain)], 1),
            Ok(())
        );
        assert_eq!(
            session.judge_history(),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    #[test]
    fn a_torn_block_on_a_parked_primary_with_nothing_packed_is_reported() {
        let mut session = remnant_below_a_blank_row();
        assert!(
            !session.buffer().rows().iter().any(Row::is_evicted),
            "setup"
        );
        // Forgotten only now, and no check of the primary screen follows.
        session.oracles = Oracles::new();
        assert_eq!(
            session.run(&[Op::EnterAlternate(AlternateEntry::Plain)], 1),
            Ok(())
        );
        assert_eq!(
            session.judge_history(),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    #[test]
    fn only_a_showing_primary_with_nothing_packed_is_not_judged_again() {
        for (last, judgement) in [
            (Op::LineFeed, HistoryJudgement::NothingPacked),
            (
                Op::EnterAlternate(AlternateEntry::Plain),
                HistoryJudgement::Judged,
            ),
        ] {
            let mut session = Session::new(header());
            assert_eq!(session.run(&[small_block(), last], 1), Ok(()));
            assert_eq!(session.judge_history(), Ok(judgement));
        }
    }
}
