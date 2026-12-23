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

use freminal_buffer::{
    buffer::{AttachOutcome, Buffer, MulticellBlock, PrevCellRef},
    row::LineWidth,
};
use freminal_common::buffer_states::{
    cell_width::WidthSource,
    fonts::FontWeight,
    format_tag::FormatTag,
    modes::{
        declrmm::Declrmm, irm::Irm, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
    unicode_cells::{self, Cluster, PrevCell, Segmented, Segmenter},
};

use super::{
    attribute_change::AttributeSnapshot,
    ops::{AlternateEntry, AttributeChoice, EraseDisplay, EraseLine, Header, Op},
    oracles::{OracleFailure, Oracles},
};

/// An oracle failure and the operation it followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFailure {
    /// Index of the operation after which the oracle failed; the number of
    /// operations when it was the final snapshot.
    pub op_index: usize,
    /// What failed.
    pub failure: OracleFailure,
}

/// A buffer, its insert mode and its oracles.
pub struct Session {
    buffer: Buffer,
    insert_mode: Irm,
    reverse_wrap: ReverseWrapAround,
    xt_rev_wrap2: XtRevWrap2,
    oracles: Oracles,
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

/// The SGR effect a choice stands for, applied to one tag. A pure function of
/// the tag, as `change_attributes` requires.
fn apply_choice(choice: AttributeChoice, tag: &mut FormatTag) {
    match choice {
        AttributeChoice::Reset => {
            // SGR 0 resets every field but keeps the hyperlink and the span.
            *tag = FormatTag {
                start: tag.start,
                end: tag.end,
                url: tag.url.take(),
                ..FormatTag::default()
            };
        }
        AttributeChoice::Bold => tag.font_weight = FontWeight::Bold,
        AttributeChoice::Background(color) => tag.colors.set_background_color(color),
    }
}

impl Session {
    /// A buffer the size the header asks for.
    #[must_use]
    pub fn new(header: Header) -> Self {
        Self {
            buffer: Buffer::new(header.columns, header.rows)
                .with_scrollback_limit(header.scrollback_limit),
            insert_mode: Irm::Replace,
            reverse_wrap: ReverseWrapAround::DontWrap,
            xt_rev_wrap2: XtRevWrap2::Disabled,
            oracles: Oracles::new(),
        }
    }

    /// The buffer, for tests that look at what the operations made.
    #[must_use]
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Apply `ops`, running the structure oracles after each and the snapshot
    /// oracles every `snapshot_spacing` operations and once at the end.
    ///
    /// # Errors
    /// Returns the first oracle failure and the operation it followed.
    pub fn run(&mut self, ops: &[Op], snapshot_spacing: usize) -> Result<(), RunFailure> {
        let spacing = snapshot_spacing.max(1);
        for (index, op) in ops.iter().enumerate() {
            let fail = |failure| RunFailure {
                op_index: index,
                failure,
            };
            let attributes = match op {
                Op::ChangeAttributes { area, extent, .. } => {
                    Some(AttributeSnapshot::capture(&self.buffer, *area, *extent))
                }
                _ => None,
            };
            let compacting = matches!(op, Op::CompactIdle(_));
            let before = compacting.then(|| Oracles::capture_rows(&self.buffer));
            let numbered = moves_rows(op).then(|| {
                // Drop what earlier operations recorded, so the translation
                // read afterwards is this operation's alone.
                let _ = self.buffer.take_reflow_remap();
                Oracles::capture_numbered(&self.buffer)
            });
            // Read before the operation, from the state it will act on.
            let rotates_after_restore = match (op, numbered.as_ref()) {
                (Op::Unscroll(n), Some(numbered)) => {
                    self.unscroll_rotates_after_restore(*n, numbered.scrollback_rows())
                }
                _ => false,
            };
            self.apply(op);
            if let Some(numbered) = numbered {
                let remap = self.buffer.take_reflow_remap();
                if !rotates_after_restore {
                    Oracles::check_moved_rows(&numbered, remap.as_ref(), &self.buffer)
                        .map_err(fail)?;
                }
            }
            if let Some(snapshot) = attributes {
                snapshot.check(&self.buffer).map_err(fail)?;
            }
            if let Some(before) = before {
                Oracles::check_rows_unchanged(&before, &self.buffer).map_err(fail)?;
            }
            self.oracles.check_structure(&self.buffer).map_err(fail)?;
            if (index + 1) % spacing == 0 {
                self.oracles
                    .check_snapshot(&mut self.buffer)
                    .map_err(fail)?;
            }
        }
        self.oracles
            .check_snapshot(&mut self.buffer)
            .map_err(|failure| RunFailure {
                op_index: ops.len(),
                failure,
            })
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
    /// number. Any other unscroll is a plain scroll down, which is checked.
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
            Op::Text(text) => self.write_text(text),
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
            Op::LeftRightMarginMode(mode) => self.buffer.set_declrmm(*mode),
            Op::Autowrap(mode) => self.buffer.set_wrap(*mode),
            Op::InsertMode(mode) => self.insert_mode = *mode,
            Op::LineWidth(width) => self.set_line_width(*width),
            Op::Resize { columns, rows } => {
                // Only a width change on the primary screen reflows, and the
                // reflow erases every block that is not whole. A resize that
                // keeps the width, or one on the alternate screen, leaves
                // the blocks the history rule tore as torn as they were.
                let reflows =
                    *columns != self.buffer.terminal_width() && !self.buffer.is_alternate_screen();
                // The PTY thread always sits at the live bottom (offset 0).
                let _ = self.buffer.set_size(*columns, *rows, 0);
                // The handler hands the remap on to the things that follow
                // rows; nothing here does, so it is dropped.
                let _ = self.buffer.take_reflow_remap();
                if reflows {
                    self.oracles.forget_rows();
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
            Op::FullReset => {
                self.buffer.full_reset();
                self.insert_mode = Irm::Replace;
                self.reverse_wrap = ReverseWrapAround::DontWrap;
                self.xt_rev_wrap2 = XtRevWrap2::Disabled;
                self.oracles.forget_rows();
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
            Op::ChangeAttributes {
                area,
                extent,
                change,
            } => {
                let change = *change;
                self.buffer
                    .change_attributes(*area, *extent, &|tag| apply_choice(change, tag));
            }
        }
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
            let Some(text) = TChar::from_multicell_text(&decoded, self.buffer.clusters_mut())
            else {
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

    /// Insert cells, honouring insert mode as the handler does: each cell is
    /// preceded by as many blank cells as it is wide.
    fn insert_clusters(&mut self, clusters: &[Cluster]) {
        if self.insert_mode == Irm::Insert {
            for cluster in clusters {
                self.buffer.insert_spaces(cluster.width.columns());
                self.buffer.insert_clusters(std::slice::from_ref(cluster));
            }
        } else {
            self.buffer.insert_clusters(clusters);
        }
    }
}
