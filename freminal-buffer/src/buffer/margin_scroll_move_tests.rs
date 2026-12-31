// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A scroll confined to left and right margins exchanges cells between rows
//! instead of copying them. It must leave every row exactly as the copying
//! scroll did, which is kept here as the reference and run on a second buffer
//! built the same way.

use std::sync::{Arc, LazyLock};

use freminal_common::{
    buffer_states::{
        cell_width::WidthSource,
        cursor::StateColors,
        format_tag::FormatTag,
        modes::{declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
        url::Url,
    },
    colors::TerminalColor,
};

use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

use crate::{
    buffer::{
        Buffer, MulticellBlock,
        images::{TouchedCells, native_size},
    },
    cell::Cell,
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage},
    placement_store::{Placement, PlacementsGeneration},
    row::{LineWidth, RowBlocks, RowJoin, RowOrigin, WrapRecord},
};

// ---------------------------------------------------------------------------
// The reference: the scroll that copied the margin columns cell by cell
// ---------------------------------------------------------------------------

fn copy_margin_columns(
    buf: &mut Buffer,
    dst: usize,
    src: usize,
    (left_col, right_col): (usize, usize),
) {
    let src_cells: Vec<_> = (left_col..=right_col)
        .map(|col| buf.rows[src].resolve_cell(col))
        .collect();
    let row = &mut buf.rows[dst];
    if row.cells().len() < right_col + 1 {
        let width = row.width();
        while row.cells().len() < (right_col + 1).min(width) {
            row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
        }
    }
    for (offset, cell) in src_cells.into_iter().enumerate() {
        let col = left_col + offset;
        if col <= right_col {
            row.put_cell(col, cell);
        }
    }
    row.mark_dirty();
    buf.rows.cache_mut()[dst] = None;
}

/// The block mark each row ends up with: the highest of its own and of what
/// the margin cells of the `n` rows behind it need.
fn block_marks(
    buf: &Buffer,
    (first, last): (usize, usize),
    (left_col, right_col): (usize, usize),
    n: usize,
    way: Way,
) -> Vec<RowBlocks> {
    let needs: Vec<RowBlocks> = (first..=last)
        .map(|row_idx| {
            let row = &buf.rows[row_idx];
            if row.blocks() == RowBlocks::Absent {
                return RowBlocks::Absent;
            }
            let cells = row.cells();
            let end = (right_col + 1).min(cells.len());
            cells
                .get(left_col..end)
                .map_or(RowBlocks::Absent, RowBlocks::of_cells)
        })
        .collect();
    let count = needs.len();
    (0..count)
        .map(|offset| {
            let row_mark = buf.rows[first + offset].blocks();
            let sources = match way {
                Way::Up => offset + 1..(offset + n + 1).min(count),
                Way::Down => offset.saturating_sub(n)..offset,
            };
            sources.fold(row_mark, |mark, source| mark.max(needs[source]))
        })
        .collect()
}

fn copying_scroll_up(
    buf: &mut Buffer,
    (first, last): (usize, usize),
    (left_col, right_col): (usize, usize),
    n: usize,
) {
    if n == 0 || first > last || last >= buf.rows.len() || left_col > right_col {
        return;
    }
    let n = n.min(last - first + 1);
    buf.blank_margin_straddlers((first, last), (left_col, right_col));
    buf.delete_overwritten_placements(&TouchedCells::band(
        first..last + 1,
        left_col..right_col + 1,
    ));
    let tag = buf.erase_tag();
    let marks = block_marks(buf, (first, last), (left_col, right_col), n, Way::Up);
    for row_idx in first..last.saturating_sub(n - 1).max(first) {
        buf.move_wrap_record(row_idx, Some(row_idx + n), last, (left_col, right_col));
        copy_margin_columns(buf, row_idx, row_idx + n, (left_col, right_col));
    }
    buf.rows[last].erase_cells_at(left_col, right_col - left_col + 1, &tag);
    buf.rows.cache_mut()[last] = None;
    buf.move_wrap_record(last, None, last, (left_col, right_col));
    for row_idx in last.saturating_sub(n - 1).max(first)..last {
        buf.move_wrap_record(row_idx, None, last, (left_col, right_col));
        copy_margin_columns(buf, row_idx, last, (left_col, right_col));
    }
    for (offset, mark) in marks.iter().enumerate() {
        buf.rows[first + offset].raise_blocks(*mark);
    }
}

fn copying_scroll_down(
    buf: &mut Buffer,
    (first, last): (usize, usize),
    (left_col, right_col): (usize, usize),
    n: usize,
) {
    if n == 0 || first > last || last >= buf.rows.len() || left_col > right_col {
        return;
    }
    let n = n.min(last - first + 1);
    buf.blank_margin_straddlers((first, last), (left_col, right_col));
    buf.delete_overwritten_placements(&TouchedCells::band(
        first..last + 1,
        left_col..right_col + 1,
    ));
    let tag = buf.erase_tag();
    let marks = block_marks(buf, (first, last), (left_col, right_col), n, Way::Down);
    for row_idx in ((first + n).min(last + 1)..=last).rev() {
        buf.move_wrap_record(row_idx, Some(row_idx - n), last, (left_col, right_col));
        copy_margin_columns(buf, row_idx, row_idx - n, (left_col, right_col));
    }
    buf.rows[first].erase_cells_at(left_col, right_col - left_col + 1, &tag);
    buf.rows.cache_mut()[first] = None;
    buf.move_wrap_record(first, None, last, (left_col, right_col));
    for row_idx in (first + 1..(first + n).min(last + 1)).rev() {
        buf.move_wrap_record(row_idx, None, last, (left_col, right_col));
        copy_margin_columns(buf, row_idx, first, (left_col, right_col));
    }
    for (offset, mark) in marks.iter().enumerate() {
        buf.rows[first + offset].raise_blocks(*mark);
    }
}

// ---------------------------------------------------------------------------
// Generated cases
// ---------------------------------------------------------------------------

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let value = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16;
        usize::try_from(value % u64::try_from(bound.max(1)).unwrap()).unwrap()
    }

    fn one_in(&mut self, bound: usize) -> bool {
        self.below(bound) == 0
    }
}

#[derive(Clone, Copy, Debug)]
enum Way {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug)]
struct Scroll {
    rows: (usize, usize),
    cols: (usize, usize),
    n: usize,
}

fn random_tag(rng: &mut Rng) -> FormatTag {
    match rng.below(5) {
        0 => FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Blue),
            ..FormatTag::default()
        },
        1 => FormatTag {
            colors: StateColors::default().with_color(TerminalColor::Green),
            ..FormatTag::default()
        },
        2 => FormatTag {
            url: Some(Arc::new(Url::new(None, "https://example.com/".to_owned()))),
            ..FormatTag::default()
        },
        _ => FormatTag::default(),
    }
}

fn random_text(rng: &mut Rng, length: usize) -> Vec<TChar> {
    (0..length)
        .map(|_| match rng.below(8) {
            0 => TChar::from('中'),
            1 => TChar::Space,
            _ => TChar::Ascii(b'a' + u8::try_from(rng.below(26)).unwrap()),
        })
        .collect()
}

fn random_margins(rng: &mut Rng, width: usize) -> (usize, usize) {
    let last = width - 1;
    match rng.below(6) {
        0 => {
            let col = rng.below(width);
            (col, col)
        }
        1 => {
            // All but a column or two of the screen.
            let left = usize::from(rng.one_in(2));
            (left, (last - usize::from(rng.one_in(2))).max(left))
        }
        2 => (0, rng.below(width)),
        3 => (rng.below(width), last),
        4 => (0, last),
        _ => {
            let left = rng.below(width);
            (left, left + rng.below(width - left))
        }
    }
}

/// Put up to three images on the buffer, of every protocol, anywhere across
/// the screen. The ids are fixed, so that two builds of one seed agree.
fn place_images(buf: &mut Buffer, rng: &mut Rng, width: usize, height: usize) {
    if rng.one_in(2) {
        return;
    }
    for id in 1..=1 + u64::try_from(rng.below(3)).unwrap() {
        buf.image_store_mut().insert(InlineImage {
            id,
            pixels: Arc::from(vec![0_u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 8,
            height_px: 16,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
        let protocol = match rng.below(3) {
            0 => ImageProtocol::Sixel,
            1 => ImageProtocol::ITerm2,
            _ => ImageProtocol::Kitty,
        };
        let col = rng.below(width);
        let size = native_size(1 + rng.below((width - col).min(5)), 1 + rng.below(3));
        buf.place_image_at(
            id,
            rng.below(height),
            col,
            size,
            protocol,
            None,
            None,
            0,
            None,
            id,
            None,
        );
    }
}

/// The placements in image order. Their revisions are blanked: they come from
/// one counter for the whole process, so two buffers never agree on them.
fn placements(buf: &Buffer) -> Vec<Placement> {
    // Every call of `default` mints a new revision, so one is shared.
    static BLANK: LazyLock<PlacementsGeneration> = LazyLock::new(PlacementsGeneration::default);
    let mut all: Vec<Placement> = buf
        .placements()
        .iter()
        .map(|placement| Placement {
            revision: *BLANK,
            ..*placement
        })
        .collect();
    all.sort_by_key(|placement| placement.key.image_id);
    all
}

/// Give every linked cell an address of its own, naming where it starts out.
/// Cells that shared one would hide a link that ends up on another's cell.
fn tell_links_apart(buf: &mut Buffer) {
    for row in 0..buf.rows.len() {
        for col in 0..buf.rows[row].stored_cell_count() {
            let mut cell = buf.rows[row].resolve_cell(col);
            if cell.tag().url.is_some() {
                let address = format!("https://example.com/{row}/{col}");
                cell.tag_mut().url = Some(Arc::new(Url::new(None, address)));
                assert!(buf.rows[row].put_cell(col, cell));
            }
        }
    }
}

/// Build the buffer and the scroll of `seed`. The same seed always builds
/// the same thing.
fn build(seed: u64) -> (Buffer, Scroll) {
    let mut rng = Rng::new(seed);
    let width = 2 + rng.below(20);
    let height = 2 + rng.below(8);
    let mut buf = Buffer::new(width, height);
    buf.set_cursor_pos(Some(0), Some(height - 1));
    // Before the text: placing blanks the cells a sixel or iTerm2 image
    // covers, and writing through the rows leaves the placement in place.
    place_images(&mut buf, &mut rng, width, height);

    for row in 0..height {
        for _ in 0..rng.below(4) {
            let col = rng.below(width);
            let length = rng.below(width - col + 1);
            let text = random_text(&mut rng, length);
            let tag = random_tag(&mut rng);
            buf.rows[row].insert_text(col, &text, &tag);
        }
    }

    for _ in 0..rng.below(8).saturating_sub(4) {
        let scale = u8::try_from(1 + rng.below(3)).unwrap();
        let sizing = TextSizing {
            scale: TextScale::new(scale).unwrap(),
            ..TextSizing::default()
        };
        let block = MulticellBlock {
            text: TChar::Ascii(b'm'),
            width: 1,
            source: WidthSource::Natural,
        };
        buf.cursor.pos.y = rng.below(height);
        buf.cursor.pos.x = rng.below(width);
        buf.settle_wrap();
        buf.insert_multicells(sizing, &[block], Irm::Replace);
    }
    tell_links_apart(&mut buf);

    let (left, right) = random_margins(&mut rng, width);
    for row in 0..buf.rows.len() {
        if row > 0 && rng.one_in(2) {
            buf.rows[row].set_join(RowJoin::ContinueLogicalLine);
        }
        if rng.one_in(8) {
            buf.rows[row].line_width = LineWidth::DoubleWidth;
        }
        // A mark higher than the cells need is allowed and must be carried.
        if rng.one_in(24) {
            buf.rows[row].raise_blocks(RowBlocks::SingleRow);
        }
        // Columns between the margins are the ones a scroll moves.
        let col = if rng.one_in(3) {
            rng.below(width)
        } else {
            left + rng.below(right - left + 1)
        };
        let record = match rng.below(4) {
            0 => WrapRecord::Unrecorded,
            1 => WrapRecord::Column(col),
            2 => WrapRecord::Unused(col),
            _ => WrapRecord::NoCell,
        };
        buf.rows[row].set_wrap_record(record);
    }

    if !rng.one_in(8) {
        buf.declrmm_enabled = Declrmm::Enabled;
    }
    buf.scroll_region_left = left;
    buf.scroll_region_right = right;
    buf.current_tag = random_tag(&mut rng);

    let count = buf.rows.len();
    // Fill every row's cache and leave it clean, so that both show a change.
    let _ = buf.visible_as_tchars_and_tags_extended(0, count);
    for row in 0..count {
        if rng.one_in(4) {
            buf.rows[row].compact();
        }
    }

    let first = rng.below(count);
    let last = if rng.one_in(8) {
        first
    } else {
        first + rng.below(count - first)
    };
    let height_of_region = last - first + 1;
    let n = match rng.below(16) {
        0 => usize::MAX,
        1 => height_of_region,
        2 => height_of_region + 1,
        3..=8 => 1,
        _ => rng.below(height_of_region + 1),
    };
    let scroll = Scroll {
        rows: (first, last),
        cols: (left, right),
        n,
    };
    (buf, scroll)
}

// ---------------------------------------------------------------------------
// Comparison
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct RowState {
    cells: Vec<Cell>,
    width: usize,
    stored: usize,
    compact: bool,
    blocks: RowBlocks,
    wrap: WrapRecord,
    join: RowJoin,
    origin: RowOrigin,
    line_width: LineWidth,
    dirty: bool,
    cached: bool,
}

fn state(buf: &Buffer) -> Vec<RowState> {
    buf.rows
        .iter()
        .zip(buf.rows.cache())
        .map(|(row, cache)| RowState {
            compact: row.is_compact(),
            width: row.width(),
            stored: row.stored_cell_count(),
            cells: row.cells().to_vec(),
            blocks: row.blocks(),
            wrap: row.wrap_record(),
            join: row.join,
            origin: row.origin,
            line_width: row.line_width,
            dirty: row.dirty,
            cached: cache.is_some(),
        })
        .collect()
}

/// How often the generated cases reached each thing worth reaching.
#[derive(Debug, Default)]
struct Reach {
    /// This and `vectors_swapped` show which cases were generated, worked out
    /// here from the row lengths, not which path the code took.
    cells_swapped: usize,
    vectors_swapped: usize,
    placement_present: usize,
    placement_deleted: usize,
    /// Columns between the margins that hold a link both on a row and on the
    /// row it exchanges cells with.
    links_exchanged: usize,
    upper_tail_longer: usize,
    lower_tail_longer: usize,
    straddler: usize,
    single_row_block: usize,
    tall_block: usize,
    compact_row: usize,
    clean_cached_row: usize,
    unrecorded: usize,
    column: usize,
    unused: usize,
    no_cell: usize,
    column_record_moved: usize,
    unused_record_moved: usize,
    one_row_region: usize,
    past_the_region: usize,
}

impl Reach {
    /// Note what the scroll of `seed` starts from.
    fn note(&mut self, seed: u64, after: &[RowState], placements_left: usize) {
        let (mut probe, scroll) = build(seed);
        let ((first, last), (left, right)) = (scroll.rows, scroll.cols);
        if scroll.n == 0 {
            return;
        }
        let height = last - first + 1;
        self.one_row_region += usize::from(height == 1);
        self.past_the_region += usize::from(scroll.n > height);
        let placed = placements(&probe).len();
        self.placement_present += usize::from(placed > 0);
        self.placement_deleted += usize::from(placements_left < placed);
        let before = state(&probe);
        for (row, after) in before[first..=last].iter().zip(&after[first..=last]) {
            self.straddler += usize::from(
                (left > 0 && row.cells.get(left).is_some_and(Cell::is_continuation))
                    || row.cells.get(right + 1).is_some_and(Cell::is_continuation),
            );
            self.single_row_block += usize::from(row.blocks == RowBlocks::SingleRow);
            self.tall_block += usize::from(row.blocks == RowBlocks::Tall);
            self.compact_row += usize::from(row.compact);
            self.clean_cached_row += usize::from(!row.dirty && row.cached);
            match row.wrap {
                WrapRecord::Unrecorded => self.unrecorded += 1,
                WrapRecord::Column(_) => self.column += 1,
                WrapRecord::Unused(_) => self.unused += 1,
                WrapRecord::NoCell => self.no_cell += 1,
            }
            if after.wrap != row.wrap {
                match after.wrap {
                    WrapRecord::Column(_) => self.column_record_moved += 1,
                    WrapRecord::Unused(_) => self.unused_record_moved += 1,
                    WrapRecord::Unrecorded | WrapRecord::NoCell => {}
                }
            }
        }

        // The straddlers are blanked before any exchange, which can change
        // how many cells a row stores.
        probe.blank_margin_straddlers(scroll.rows, scroll.cols);
        let n = scroll.n.min(height);
        for upper in first..last + 1 - n {
            let end = right + 1;
            self.links_exchanged += (left..end)
                .filter(|&col| {
                    [upper, upper + n]
                        .iter()
                        .all(|&row| probe.rows[row].resolve_cell(col).tag().url.is_some())
                })
                .count();
            let above = probe.rows[upper].stored_cell_count().max(end);
            let below = probe.rows[upper + n].stored_cell_count().max(end);
            let (inside, outside) = (end - left, left + above.max(below) - end);
            if inside <= outside {
                self.cells_swapped += 1;
                continue;
            }
            self.vectors_swapped += 1;
            self.upper_tail_longer += usize::from(above > below);
            self.lower_tail_longer += usize::from(below > above);
        }
    }
}

fn check(seed: u64, way: Way, reach: &mut Reach) {
    let (mut moved, scroll) = build(seed);
    let (mut copied, _) = build(seed);
    assert_eq!(state(&moved), state(&copied), "seed {seed} builds two ways");
    assert_eq!(
        placements(&moved),
        placements(&copied),
        "seed {seed} places two ways"
    );
    match way {
        Way::Up => {
            moved.scroll_slice_up_columns(scroll.rows, scroll.cols, scroll.n);
            copying_scroll_up(&mut copied, scroll.rows, scroll.cols, scroll.n);
        }
        Way::Down => {
            moved.scroll_slice_down_columns(scroll.rows, scroll.cols, scroll.n);
            copying_scroll_down(&mut copied, scroll.rows, scroll.cols, scroll.n);
        }
    }
    let (got, want) = (state(&moved), state(&copied));
    assert_eq!(got.len(), want.len(), "seed {seed} {way:?} {scroll:?}");
    for (row, (got, want)) in got.iter().zip(&want).enumerate() {
        assert_eq!(got, want, "seed {seed} {way:?} row {row} {scroll:?}");
    }
    let left = placements(&moved);
    assert_eq!(left, placements(&copied), "seed {seed} {way:?} {scroll:?}");
    reach.note(seed, &got, left.len());
}

fn run(way: Way) {
    let mut reach = Reach::default();
    for seed in 0..6000 {
        check(seed, way, &mut reach);
    }
    let counts = [
        reach.cells_swapped,
        reach.vectors_swapped,
        reach.placement_present,
        reach.placement_deleted,
        reach.links_exchanged,
        reach.upper_tail_longer,
        reach.lower_tail_longer,
        reach.straddler,
        reach.single_row_block,
        reach.tall_block,
        reach.compact_row,
        reach.clean_cached_row,
        reach.unrecorded,
        reach.column,
        reach.unused,
        reach.no_cell,
        reach.column_record_moved,
        reach.unused_record_moved,
        reach.one_row_region,
        reach.past_the_region,
    ];
    assert!(counts.iter().all(|&count| count >= 20), "{reach:?}");
}

#[test]
fn moving_the_margin_cells_up_leaves_every_row_as_copying_them_did() {
    run(Way::Up);
}

#[test]
fn moving_the_margin_cells_down_leaves_every_row_as_copying_them_did() {
    run(Way::Down);
}
