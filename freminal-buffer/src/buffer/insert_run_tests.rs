// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Insert mode opens the columns of a whole run of clusters with one shift.
//! Every test here holds that to the same clusters written one at a time,
//! which is what a slice of one does.

use std::fmt::Write as _;

use freminal_common::{
    buffer_states::{
        cell_width::{CellWidth, WidthSource},
        format_tag::FormatTag,
        modes::{decawm::Decawm, declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
        unicode_cells::Cluster,
    },
    colors::TerminalColor,
};

use super::*;
use crate::{
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage},
    placement_store::PlacementSize,
};

/// How many random screens the differential test runs.
const CASES: u64 = 4_000;

/// A small seeded generator (`SplitMix64`), so a failure names its case.
struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `limit`.
    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(limit).unwrap()).unwrap()
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

fn cluster(c: char, width: CellWidth) -> Cluster {
    Cluster {
        text: TChar::from(c),
        width,
    }
}

fn narrow(c: char) -> Cluster {
    cluster(c, CellWidth::Single)
}

fn wide(c: char) -> Cluster {
    cluster(c, CellWidth::Double)
}

/// A run of `1..=max` clusters: narrow, wide and combining.
fn random_run(rng: &mut Rng, buf: &mut Buffer, max: usize) -> Vec<Cluster> {
    let length = 1 + rng.below(max);
    let wide_in = 1 + rng.below(6);
    (0..length)
        .map(|i| {
            let letter = char::from(b'a' + u8::try_from(i % 26).unwrap());
            if rng.one_in(wide_in) {
                wide('中')
            } else if rng.one_in(10) {
                Cluster {
                    text: TChar::from_cluster("e\u{301}\u{302}\u{303}", buf.clusters_mut()),
                    width: CellWidth::Single,
                }
            } else {
                narrow(letter)
            }
        })
        .collect()
}

fn random_tag(rng: &mut Rng) -> FormatTag {
    let mut tag = FormatTag::default();
    if rng.one_in(3) {
        tag.colors.background_color = TerminalColor::Red;
    }
    if rng.one_in(4) {
        tag.colors.color = TerminalColor::Green;
    }
    tag
}

fn place_block(rng: &mut Rng, buf: &mut Buffer) {
    let sizing = TextSizing {
        scale: TextScale::clamped(u32::try_from(1 + rng.below(3)).unwrap()),
        ..TextSizing::default()
    };
    let block = MulticellBlock {
        text: TChar::from('B'),
        width: u8::try_from(1 + rng.below(3)).unwrap(),
        source: WidthSource::Explicit,
    };
    let mode = if rng.one_in(3) {
        Irm::Insert
    } else {
        Irm::Replace
    };
    buf.insert_multicells(sizing, &[block], mode);
}

fn place_image(rng: &mut Rng, buf: &mut Buffer, id: u64) {
    let row = buf
        .row_index_of(buf.cursor_row_number())
        .unwrap_or_default();
    let col = buf.cursor_screen_pos().x.min(buf.terminal_width() - 1);
    buf.insert_image(InlineImage {
        id,
        pixels: std::sync::Arc::from(vec![0_u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: freminal_common::buffer_states::kitty_graphics::ImageUsageHint::Persistent,
    });
    let size = PlacementSize {
        cols: u32::try_from(1 + rng.below(3)).unwrap(),
        rows: u32::try_from(1 + rng.below(2)).unwrap(),
        mode: ImageSizeMode::NativePixels,
    };
    let protocol = match rng.below(3) {
        0 => ImageProtocol::Kitty,
        1 => ImageProtocol::Sixel,
        _ => ImageProtocol::ITerm2,
    };
    let _ = buf.place_image_at(id, row, col, size, protocol, None, None, 0, None, id, None);
}

fn random_position(rng: &mut Rng, buf: &mut Buffer) {
    let x = rng.below(buf.width);
    let y = rng.below(buf.height);
    buf.set_cursor_pos(Some(x), Some(y));
}

/// A screen with whatever the seed puts on it, and the cursor somewhere.
fn random_screen(seed: u64) -> (Buffer, Rng) {
    let mut rng = Rng(seed);
    let width = 2 + rng.below(11);
    let height = 1 + rng.below(6);
    let mut buf = Buffer::new(width, height).with_scrollback_limit(rng.below(6));
    if rng.one_in(8) {
        buf.switch_to_alternate();
        buf.clear_alternate_screen();
    }

    let margins = rng.one_in(3);
    let margins_first = margins && rng.one_in(2);
    let set_margins = |rng: &mut Rng, buf: &mut Buffer| {
        buf.set_declrmm(Declrmm::Enabled);
        let left = rng.below(width - 1);
        let right = left + 1 + rng.below(width - 1 - left);
        buf.set_left_right_margins(left + 1, right + 1);
    };
    if margins_first {
        set_margins(&mut rng, &mut buf);
    }

    for step in 0..rng.below(14) {
        buf.set_format(random_tag(&mut rng));
        match rng.below(10) {
            0..=2 => {
                random_position(&mut rng, &mut buf);
                let run = random_run(&mut rng, &mut buf, 2 * width);
                buf.insert_clusters(&run);
            }
            3 | 4 => {
                random_position(&mut rng, &mut buf);
                place_block(&mut rng, &mut buf);
            }
            5 => {
                random_position(&mut rng, &mut buf);
                place_image(&mut rng, &mut buf, u64::try_from(step).unwrap() + 1);
            }
            6 => buf.handle_lf(),
            7 => {
                random_position(&mut rng, &mut buf);
                let line_width = match rng.below(3) {
                    0 => LineWidth::Normal,
                    1 => LineWidth::DoubleWidth,
                    _ => LineWidth::DoubleHeightTop,
                };
                buf.set_cursor_line_width(line_width);
            }
            8 => {
                random_position(&mut rng, &mut buf);
                buf.erase_line_to_end();
            }
            _ => {
                let run = random_run(&mut rng, &mut buf, width);
                buf.insert_clusters(&run);
            }
        }
    }

    if margins && !margins_first {
        set_margins(&mut rng, &mut buf);
    }
    if rng.one_in(4) {
        let top = rng.below(height);
        let bottom = top + rng.below(height - top);
        buf.set_scroll_region(top + 1, bottom + 1);
    }
    buf.set_format(random_tag(&mut rng));
    buf.set_wrap(if rng.one_in(3) {
        Decawm::NoAutoWrap
    } else {
        Decawm::AutoWrap
    });
    random_position(&mut rng, &mut buf);
    // A pending wrap, or a cursor on whatever the text before it left.
    if rng.one_in(4) {
        let fill: Vec<Cluster> = (0..width).map(|_| narrow('p')).collect();
        let x = buf.cursor.pos.x;
        buf.insert_clusters(&fill[..width.saturating_sub(x).max(1)]);
    }
    (buf, rng)
}

fn without_stamp(placement: &str) -> String {
    placement
        .split(", revision:")
        .next()
        .unwrap_or(placement)
        .to_owned()
}

/// Everything a program or the screen can tell two buffers apart by. Left out:
/// the flatten caches and their epochs, and the placement store's generation,
/// which is a stamp from a process-wide counter. No command block is made.
fn state(buf: &Buffer) -> Vec<String> {
    let mut state = vec![format!(
        "{:?} {:?} {:?} first {:?} count {}",
        buf.cursor,
        buf.wrap_state,
        buf.kind,
        buf.rows.number_of(0),
        buf.rows.len(),
    )];
    state.extend(buf.rows.iter().map(|row| format!("{row:?}")));
    state.extend(
        buf.placements
            .iter()
            .map(|p| without_stamp(&format!("{p:?}"))),
    );
    state.push(format!(
        "{:?} {:?} {:?}",
        buf.prompt_rows, buf.history_epoch, buf.pending_reflow_remap
    ));
    state
}

/// A row as one line: a wide glyph's filler is `>`, a block cell shows its
/// offset, `*` marks a background colour and `_` a blank.
fn row_picture(row: &Row) -> String {
    let mut out = String::new();
    for cell in row.cells() {
        let text = match cell.tchar() {
            TChar::Ascii(b) => char::from(*b).to_string(),
            TChar::Space => "_".to_owned(),
            TChar::Utf8(b, n) => String::from_utf8_lossy(&b[..usize::from(*n)]).into_owned(),
            other => format!("{other:?}"),
        };
        if cell.is_continuation() {
            out.push('>');
        } else if let Some(block) = cell.multicell() {
            let _ = write!(out, "[{text} {},{}]", block.dx(), block.dy());
        } else {
            out.push_str(&text);
        }
        if cell.tag().colors.background_color != TerminalColor::DefaultBackground {
            out.push('*');
        }
    }
    out
}

/// What differs between the two buffers, the rows that differ only.
fn picture(together: &Buffer, singly: &Buffer) -> String {
    let header = |buf: &Buffer| {
        format!(
            "{}x{} cursor ({},{}) {:?} rows {}",
            buf.width,
            buf.height,
            buf.cursor.pos.x,
            buf.cursor.pos.y,
            buf.wrap_state,
            buf.rows.len()
        )
    };
    let mut out = format!("together {}\nsingly   {}", header(together), header(singly));
    let row = |buf: &Buffer, index: usize| {
        buf.rows.get(index).map_or_else(String::new, |row| {
            format!("{:?} {:?} |{}|", row.line_width, row.join, row_picture(row))
        })
    };
    for index in 0..together.rows.len().max(singly.rows.len()) {
        let differs = together.rows.get(index).map(|r| format!("{r:?}"))
            != singly.rows.get(index).map(|r| format!("{r:?}"));
        if differs {
            let _ = write!(
                out,
                "\nrow {index}\n  together {}\n  singly   {}",
                row(together, index),
                row(singly, index)
            );
        }
    }
    out
}

fn write_singly(buf: &mut Buffer, run: &[Cluster]) {
    for cluster in run {
        buf.insert_clusters_in_mode(std::slice::from_ref(cluster), Irm::Insert);
    }
}

/// `run` as `n` for each narrow cluster and `W` for each wide one.
fn shape(run: &[Cluster]) -> String {
    run.iter()
        .map(|c| {
            if c.width == CellWidth::Double {
                'W'
            } else {
                'n'
            }
        })
        .collect()
}

/// Write `run` both ways on two buffers built by `make`, fail if they differ,
/// and return the buffer the run was written to.
fn assert_same(make: impl Fn() -> Buffer, run: &[Cluster]) -> Buffer {
    let (mut together, mut singly) = (make(), make());
    together.insert_clusters_in_mode(run, Irm::Insert);
    write_singly(&mut singly, run);
    assert!(
        state(&together) == state(&singly),
        "run {}\n{}",
        shape(run),
        picture(&together, &singly)
    );
    together
}

#[test]
fn a_run_equals_its_clusters_written_one_at_a_time_on_random_screens() {
    for seed in 0..CASES {
        let (mut first, mut first_rng) = random_screen(seed);
        let (mut second, mut second_rng) = random_screen(seed);
        for (a, b) in state(&first).iter().zip(&state(&second)) {
            let at = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            assert!(
                a == b,
                "seed {seed}: two builds differ at {at}: {} / {}",
                &a[at.saturating_sub(300)..(at + 100).min(a.len())],
                &b[at.saturating_sub(300)..(at + 100).min(b.len())]
            );
        }
        // Two writes, so the second meets what the first left.
        for round in 0..2 {
            let run = random_run(&mut first_rng, &mut first, 40);
            let again = random_run(&mut second_rng, &mut second, 40);
            assert_eq!(run, again);
            first.insert_clusters_in_mode(&run, Irm::Insert);
            write_singly(&mut second, &run);
            assert!(
                state(&first) == state(&second),
                "seed {seed}, round {round}, run {}\n{}",
                shape(&run),
                picture(&first, &second)
            );
        }
    }
}

fn text(s: &str) -> Vec<Cluster> {
    s.chars()
        .map(|c| if c.is_ascii() { narrow(c) } else { wide(c) })
        .collect()
}

fn row(buf: &Buffer, index: usize) -> String {
    row_picture(&buf.rows[index])
}

/// A buffer holding `rows`, with the cursor at `(x, y)`.
fn screen(width: usize, rows: &[&str], (x, y): (usize, usize)) -> Buffer {
    let mut buf = Buffer::new(width, rows.len().max(1));
    for (index, content) in rows.iter().enumerate() {
        buf.set_cursor_pos(Some(0), Some(index));
        buf.insert_clusters(&text(content));
    }
    buf.set_cursor_pos(Some(x), Some(y));
    buf
}

/// Draw a block `scale` high and `width * scale` wide at `(x, y)`.
fn block_at(buf: &mut Buffer, (x, y): (usize, usize), scale: u32, width: u8) {
    buf.set_cursor_pos(Some(x), Some(y));
    buf.insert_multicells(
        TextSizing {
            scale: TextScale::clamped(scale),
            ..TextSizing::default()
        },
        &[MulticellBlock {
            text: TChar::from('B'),
            width,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
}

#[test]
fn an_old_wide_glyph_the_shift_leaves_across_the_edge_is_blanked() {
    let buf = assert_same(|| screen(6, &["abc中"], (0, 0)), &text("xy"));
    assert_eq!(row(&buf, 0), "xyabc");
}

#[test]
fn a_wide_cluster_across_the_end_of_the_run_wraps() {
    let buf = assert_same(|| screen(4, &["pqrs", ""], (0, 0)), &text("xyz中"));
    assert_eq!(row(&buf, 0), "xyzp");
    assert_eq!(row(&buf, 1), "中>");
}

#[test]
fn an_old_wide_glyph_right_after_the_run_moves_whole() {
    let buf = assert_same(|| screen(8, &["中bc"], (0, 0)), &text("x中"));
    assert_eq!(row(&buf, 0), "x中>中>bc");
}

#[test]
fn a_run_starting_on_a_wide_glyph_s_continuation_blanks_the_glyph() {
    let buf = assert_same(|| screen(8, &["a中bc"], (2, 0)), &text("xy"));
    assert_eq!(row(&buf, 0), "a_xy_bc");
}

#[test]
fn a_run_onto_a_tall_block_s_lower_row_erases_the_block_whole() {
    let make = || {
        let mut buf = screen(8, &["", ""], (0, 0));
        block_at(&mut buf, (2, 0), 2, 1);
        buf.set_cursor_pos(Some(0), Some(1));
        buf
    };
    let buf = assert_same(make, &text("abcd"));
    assert_eq!(row(&buf, 0).trim_end_matches('_'), "");
    assert_eq!(row(&buf, 1), "abcd");
}

#[test]
fn a_one_row_block_the_run_pushes_partly_off_is_erased() {
    let make = || {
        let mut buf = screen(6, &["abc"], (0, 0));
        block_at(&mut buf, (3, 0), 1, 2);
        buf.set_cursor_pos(Some(0), Some(0));
        buf
    };
    let buf = assert_same(make, &text("xy"));
    assert_eq!(row(&buf, 0), "xyabc");
}

#[test]
fn a_run_from_left_of_the_left_margin_opens_columns_only_inside_it() {
    let make = || {
        let mut buf = screen(8, &["01234567"], (0, 0));
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.set_cursor_pos(Some(0), Some(0));
        buf
    };
    let buf = assert_same(make, &text("abc"));
    assert_eq!(row(&buf, 0), "abc23467");
}

/// A row of `width` columns with autowrap off, `double` wide or not, holding
/// old text across its whole width, with the cursor at `x`.
fn unwrapped(width: usize, line: LineWidth, x: usize) -> Buffer {
    let old: String = "0123456789AB".chars().take(width).collect();
    let mut buf = screen(width, &[&old], (0, 0));
    buf.set_cursor_line_width(line);
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.set_cursor_pos(Some(x), Some(0));
    buf
}

#[test]
fn autowrap_off_overflow_of_narrow_wide_and_mixed_text() {
    for run in [
        "abcdefghij",
        "中中中中中",
        "ab中cd中e",
        "abcdef中g",
        "abcde中",
    ] {
        assert_same(|| unwrapped(6, LineWidth::Normal, 0), &text(run));
        assert_same(|| unwrapped(12, LineWidth::DoubleWidth, 0), &text(run));
    }
}

#[test]
fn overflow_on_a_double_width_row_stays_in_the_hidden_half() {
    let buf = assert_same(|| unwrapped(4, LineWidth::DoubleWidth, 0), &text("abcde"));
    assert_eq!(row(&buf, 0), "aedc");
}

/// Widths that give a double-width row one to six hidden columns.
const WIDTHS: [usize; 5] = [2, 3, 4, 8, 12];

/// The columns from the line's last one to where `ICH` stops shifting.
const fn shifted(width: usize, line: LineWidth) -> usize {
    if line.is_double_width() {
        width - (width - 1) / 2
    } else {
        1
    }
}

/// Run `after_wide(shifted)` narrow clusters behind a wide one, on lines
/// already full, on rows of every width.
fn check_wide_followed_by(after_wide: impl Fn(usize) -> usize) {
    for width in WIDTHS {
        for line in [LineWidth::DoubleWidth, LineWidth::Normal] {
            let fill = "f".repeat(width);
            let tail = "tuvwxyzabcdefg";
            let count = after_wide(shifted(width, line));
            for before in ["", "h", "中", "h中", "中h", "中中", "h中h"] {
                for between in ["", "中"] {
                    let run = format!("{fill}{before}中{between}{}", &tail[..count]);
                    assert_same(|| unwrapped(width, line, 0), &text(&run));
                }
            }
        }
    }
}

#[test]
fn a_wide_cluster_that_is_the_oldest_still_on_the_row() {
    check_wide_followed_by(|shifted| shifted.saturating_sub(2));
    check_wide_followed_by(|shifted| shifted.saturating_sub(1));
}

#[test]
fn a_wide_cluster_that_has_just_been_pushed_off_the_row() {
    check_wide_followed_by(|shifted| shifted);
    check_wide_followed_by(|shifted| shifted + 1);
}

/// Every sequence of narrow and wide clusters up to eight long.
fn every_shape() -> impl Iterator<Item = Vec<Cluster>> {
    (1..=8_u32).flat_map(|length| {
        (0..1_u32 << length).map(move |wides| {
            (0..length)
                .zip("abcdefgh".chars())
                .map(|(i, c)| {
                    if wides & (1 << i) == 0 {
                        narrow(c)
                    } else {
                        wide('中')
                    }
                })
                .collect()
        })
    })
}

#[test]
fn every_short_sequence_with_autowrap_off() {
    for run in every_shape() {
        for width in 2..=6_usize {
            for line in [LineWidth::DoubleWidth, LineWidth::Normal] {
                let end = if line.is_double_width() {
                    (width - 1) / 2 + 1
                } else {
                    width
                };
                for x in [0, end.saturating_sub(2), end - 1] {
                    assert_same(|| unwrapped(width, line, x), &run);
                }
                // With the line's end already pending.
                assert_same(
                    || {
                        let mut buf = unwrapped(width, line, 0);
                        buf.insert_clusters(&text(&"p".repeat(end)));
                        buf
                    },
                    &run,
                );
            }
        }
    }
}

/// Three rows of `width` with autowrap off, and a tall block on rows 0 and 1
/// ending just left of the last column. The cursor is on the last column of row
/// 1, the only place from which opening columns leaves the block alone.
fn beside_a_tall_block(width: usize) -> Buffer {
    let mut buf = screen(width, &["", "", ""], (0, 0));
    block_at(&mut buf, (width - 3, 0), 2, 1);
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.set_cursor_pos(Some(width - 1), Some(1));
    buf
}

#[test]
fn every_short_sequence_beside_a_tall_block() {
    for run in every_shape() {
        for width in 4..=6 {
            assert_same(|| beside_a_tall_block(width), &run);
            // With the pending wrap already there.
            assert_same(
                || {
                    let mut buf = beside_a_tall_block(width);
                    buf.insert_clusters(&text("p"));
                    buf
                },
                &run,
            );
        }
    }
}

#[test]
fn a_wide_cluster_moves_past_a_tall_block_beside_the_last_column() {
    let buf = assert_same(|| beside_a_tall_block(6), &text("abc中k"));
    // The wide cluster opened its columns on this line, taking the narrow one
    // before it, and then moved on.
    assert_eq!(row(&buf, 1), "___[B 0,1][_ 1,1]");
    assert_eq!(row(&buf, 2), "中>k");
}

/// What insert mode did to write `run` into `buf`.
fn work(mut buf: Buffer, run: &[Cluster]) -> InsertWork {
    INSERT_WORK.set(InsertWork::default());
    buf.insert_clusters_in_mode(run, Irm::Insert);
    INSERT_WORK.get()
}

#[test]
fn autowrap_shifts_once_a_line() {
    let done = work(Buffer::new(80, 3), &vec![narrow('a'); 8_000]);
    // Each line's first cluster takes the pending wrap alone, and the rest of
    // the line shares one shift.
    assert!(done.shifts <= 200, "{done:?}");
}

#[test]
fn autowrap_off_overflow_shifts_at_most_about_a_row_width() {
    for line in [LineWidth::Normal, LineWidth::DoubleWidth] {
        for cluster in [narrow('a'), wide('中')] {
            let run = vec![cluster; 10_000];
            let done = work(unwrapped(80, line, 0), &run);
            assert!(done.shifts <= 80, "{line:?}: {done:?}");
            assert!(done.overflowed <= run.len(), "{line:?}: {done:?}");
        }
    }
}

#[test]
fn a_tall_block_beside_the_last_column_keeps_the_work_linear() {
    let mut run = vec![narrow('a'); 10_000];
    run.extend(vec![wide('中'); 10_000]);
    run.extend(vec![narrow('b'); 10_000]);
    let done = work(beside_a_tall_block(80), &run);
    assert!(done.shifts <= 160, "{done:?}");
    assert!(done.overflowed <= run.len(), "{done:?}");
}

#[test]
fn on_an_ordinary_line_overflow_keeps_what_drawing_over_the_last_columns_does() {
    for run in every_shape() {
        for span in 1..=3 {
            let (wide_before, kept) = left_by_overflow(&run, span, 1);
            let mut kept = kept.iter().filter(|c| c.width.columns() <= span).copied();
            let expected = drawn_over_last_columns(&run, span);
            let got = kept
                .next()
                .map(|last| (wide_before, last))
                .or_else(|| wide_before.map(|w| (None, w)));
            assert_eq!(got, expected, "span {span}, run {}", shape(&run));
            assert_eq!(kept.next(), None);
        }
    }
}
