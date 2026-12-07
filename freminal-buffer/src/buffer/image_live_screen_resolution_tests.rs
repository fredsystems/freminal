// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the geometric deletes and ED 2 judge a placement relative to a
//! virtual placement by the placeholders on the live screen, and a relative
//! placement of any kind by its resolved position.
//!
//! A delete's cell coordinates name rows of the visible window at no scroll
//! offset, so the placeholders that position a virtual parent's child are read
//! from those rows only: one screenful, never the scrollback (and never a
//! compacted row's cells).

use freminal_common::{
    buffer_states::{
        cell_width::CellWidth, format_tag::FormatTag, row_number::RowNumber, tchar::TChar,
        unicode_cells::Cluster,
    },
    colors::TerminalColor,
};

use crate::{
    buffer::{Buffer, flatten::row_placeholders},
    image_store::{ImageProtocol, ImageSizeMode},
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSelector,
        PlacementSize, PlacementsGeneration, RowClip, VirtualPolicy,
    },
};

/// The foreground colour naming the parent's image, 50.
const PARENT_FG: TerminalColor = TerminalColor::PaletteIndex(50);
/// The underline colour naming the parent's placement id, 2.
const PARENT_PID: TerminalColor = TerminalColor::PaletteIndex(2);
/// The mark for table index 0 (the first row of the virtual placement).
const ROW_MARK: char = '\u{0305}';

const SCREEN_WIDTH: usize = 12;
const SCREEN_HEIGHT: usize = 4;

/// A primary screen with every row present.
fn screen() -> Buffer {
    let mut buf = Buffer::new(SCREEN_WIDTH, SCREEN_HEIGHT);
    buf.set_cursor_pos(Some(0), Some(SCREEN_HEIGHT - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

/// Feed `lines` line feeds at the bottom row, pushing that many rows into the
/// scrollback.
fn scroll(buf: &mut Buffer, lines: usize) {
    buf.set_cursor_pos(Some(0), Some(SCREEN_HEIGHT - 1));
    for _ in 0..lines {
        buf.handle_lf();
    }
}

/// Write the placeholder of the parent virtual placement `(50, 2)` at screen
/// `(row, col)`.
fn put_placeholder(buf: &mut Buffer, (row, col): (usize, usize)) {
    buf.set_cursor_pos(Some(col), Some(row));
    let mut tag = FormatTag::default();
    tag.colors.color = PARENT_FG;
    tag.colors.underline_color = PARENT_PID;
    buf.set_format(tag);
    let text = TChar::from_cluster(&format!("\u{10EEEE}{ROW_MARK}"), buf.clusters_mut());
    buf.insert_clusters(&[Cluster {
        text,
        width: CellWidth::Single,
    }]);
    buf.set_format(FormatTag::default());
}

/// The first row of the live screen.
fn first_row(buf: &Buffer) -> RowNumber {
    buf.rows.number_of(buf.visible_window_start(0))
}

/// The signed distance from `from` down to `to`.
fn rows_between(from: RowNumber, to: RowNumber) -> i32 {
    i32::try_from(i64::try_from(to.get()).unwrap() - i64::try_from(from.get()).unwrap()).unwrap()
}

const fn one_cell() -> PlacementSize {
    PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    }
}

/// Register the virtual placement `(50, 2)` and store a one-cell child of
/// image `9` `(h, v)` from its placeholders.
fn child_of_virtual(buf: &mut Buffer, (h, v): (i32, i32)) -> PlacementInstance {
    let parent = buf.register_virtual_placement(
        PlacementKey {
            image_id: 50,
            placement_id: 2,
        },
        one_cell(),
        0,
    );
    let parent = parent.instance;
    buf.place_relative_image(Placement {
        key: PlacementKey {
            image_id: 9,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToVirtual { parent, h, v },
        size: one_cell(),
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    })
    .expect("a relative-to-virtual anchor is always accepted")
    .instance
}

/// Store a real, absolutely anchored one-cell placement of image `image_id`
/// at `row`, column 0.
fn absolute_at(buf: &mut Buffer, image_id: u64, row: RowNumber) -> PlacementInstance {
    buf.placements
        .insert(Placement {
            key: PlacementKey {
                image_id,
                placement_id: 0,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::Absolute {
                origin_row: row,
                origin_col: 0,
            },
            size: one_cell(),
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .expect("an absolute anchor is always accepted")
        .instance
}

/// Store a real one-cell placement of image `image_id` `(h, v)` from `parent`.
fn child_of_real(
    buf: &mut Buffer,
    image_id: u64,
    parent: PlacementInstance,
    (h, v): (i32, i32),
) -> PlacementInstance {
    buf.place_relative_image(Placement {
        key: PlacementKey {
            image_id,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToPlacement { parent, h, v },
        size: one_cell(),
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    })
    .expect("a relative anchor to a stored parent is accepted")
    .instance
}

fn delete(buf: &mut Buffer, selector: PlacementSelector) -> Vec<PlacementInstance> {
    buf.remove_placements_matching(selector, VirtualPolicy::Keep)
        .real
        .into_iter()
        .map(|removed| removed.placement.instance)
        .collect()
}

fn is_stored(buf: &Buffer, instance: PlacementInstance) -> bool {
    buf.placements().get(instance).is_some()
}

/// The origin row the whole-buffer resolution gives `instance`.
fn resolved_row(buf: &Buffer, instance: PlacementInstance) -> Option<RowNumber> {
    buf.resolved_placements()
        .iter()
        .find(|p| p.instance == instance)
        .map(|p| p.origin_row)
}

// ----- deletes -------------------------------------------------------------

#[test]
fn a_delete_at_a_virtual_parents_childs_drawn_cell_removes_it() {
    let mut buf = screen();
    put_placeholder(&mut buf, (1, 3));
    let child = child_of_virtual(&mut buf, (2, 1));

    // Parent at screen (row 1, col 3); the child is drawn one row down, two
    // columns right.
    let removed = delete(&mut buf, PlacementSelector::AtCell { col: 5, row: 2 });

    assert_eq!(removed, vec![child]);
}

#[test]
fn a_delete_uses_the_live_screens_placeholders_not_an_older_scrollback_one() {
    let mut buf = screen();
    // A placeholder that has scrolled into the scrollback, then one on the
    // live screen: drawing at no scroll offset positions the child from the
    // live one, so a delete must too.
    put_placeholder(&mut buf, (0, 3));
    scroll(&mut buf, 6);
    put_placeholder(&mut buf, (1, 3));
    let child = child_of_virtual(&mut buf, (0, 1));

    let removed = delete(&mut buf, PlacementSelector::AtCell { col: 3, row: 2 });

    assert_eq!(removed, vec![child]);
}

#[test]
fn a_delete_misses_a_child_whose_parents_placeholders_are_only_in_the_scrollback() {
    let mut buf = screen();
    put_placeholder(&mut buf, (0, 3));
    let placeholder_row = buf.rows.number_of(0);
    scroll(&mut buf, 6);
    // A vertical offset that would put the child on screen row 1 if the
    // scrollback placeholder positioned it.
    let v = rows_between(placeholder_row, first_row(&buf)) + 1;
    let child = child_of_virtual(&mut buf, (0, v));

    for selector in [
        PlacementSelector::AtCell { col: 3, row: 1 },
        PlacementSelector::InColumn(3),
        PlacementSelector::InRow(1),
        PlacementSelector::VisibleOrBelow,
        PlacementSelector::WithZ(0),
    ] {
        assert!(delete(&mut buf, selector).is_empty(), "{selector:?}");
    }
    assert!(is_stored(&buf, child), "the child is still stored");
}

// ----- ED 2 ----------------------------------------------------------------

/// A scrolled screen and its first row.
fn scrolled() -> (Buffer, RowNumber) {
    let mut buf = screen();
    scroll(&mut buf, 8);
    let first = first_row(&buf);
    (buf, first)
}

#[test]
fn ed2_removes_an_on_screen_child_of_a_parent_in_the_scrollback() {
    let (mut buf, first) = scrolled();
    let parent = absolute_at(&mut buf, 1, first.checked_offset(-3).unwrap());
    // Four rows below the parent: the window's second row.
    let child = child_of_real(&mut buf, 2, parent, (0, 4));

    buf.erase_display();

    assert!(!is_stored(&buf, child), "the child is on screen");
    assert!(
        is_stored(&buf, parent),
        "the parent is wholly in the scrollback"
    );
}

#[test]
fn ed2_keeps_a_child_wholly_in_the_scrollback() {
    let (mut buf, first) = scrolled();
    let parent = absolute_at(&mut buf, 1, first.checked_offset(-6).unwrap());
    // Two rows below the parent: still above the window.
    let child = child_of_real(&mut buf, 2, parent, (0, 2));

    buf.erase_display();

    assert!(is_stored(&buf, parent));
    assert!(is_stored(&buf, child));
}

#[test]
fn ed2_removes_a_child_of_a_chain_rooted_in_the_scrollback() {
    let (mut buf, first) = scrolled();
    let root = absolute_at(&mut buf, 1, first.checked_offset(-4).unwrap());
    let middle = child_of_real(&mut buf, 2, root, (0, 1));
    // Three more rows down is the window's first row.
    let leaf = child_of_real(&mut buf, 3, middle, (0, 3));
    assert_eq!(resolved_row(&buf, leaf), Some(first));

    buf.erase_display();

    assert!(is_stored(&buf, root));
    assert!(is_stored(&buf, middle), "the middle link is still above");
    assert!(!is_stored(&buf, leaf));
}

#[test]
fn ed2_removes_an_on_screen_child_of_a_virtual_parent() {
    let mut buf = screen();
    put_placeholder(&mut buf, (1, 3));
    let child = child_of_virtual(&mut buf, (0, 1));

    buf.erase_display();

    assert!(!is_stored(&buf, child));
}

#[test]
fn ed2_keeps_a_virtual_parents_child_that_resolves_wholly_into_the_scrollback() {
    let (mut buf, first) = scrolled();
    put_placeholder(&mut buf, (0, 3));
    // Three rows above the placeholder: above the window. ED 2 erases the
    // placeholder itself, so the child has to be judged before that.
    let child = child_of_virtual(&mut buf, (0, -3));
    assert_eq!(resolved_row(&buf, child), first.checked_offset(-3));

    buf.erase_display();

    assert!(is_stored(&buf, child));
}

#[test]
fn ed2_removes_a_virtual_parents_child_with_no_placeholder_on_the_live_screen() {
    let mut buf = screen();
    // The parent's only placeholder is in the scrollback.
    put_placeholder(&mut buf, (0, 3));
    scroll(&mut buf, 6);
    let child = child_of_virtual(&mut buf, (0, 0));

    buf.erase_display();

    assert!(
        !is_stored(&buf, child),
        "no position, so not wholly in the scrollback"
    );
}

// ----- compacted scrollback ------------------------------------------------

/// A buffer whose parent placeholder row has been compacted into the
/// scrollback, with a child of that virtual parent stored, and the retained
/// indexes of the compact rows.
fn compacted_scrollback() -> (Buffer, Vec<usize>) {
    let mut buf = screen();
    put_placeholder(&mut buf, (0, 3));
    scroll(&mut buf, 8);
    let _ = child_of_virtual(&mut buf, (0, 1));
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let compact: Vec<usize> = (0..buf.visible_window_start(0))
        .filter(|&index| buf.rows[index].is_compact())
        .collect();
    assert!(
        compact.contains(&0),
        "setup: the placeholder row is compact"
    );
    assert!(compact.len() > 1, "setup: scrollback rows are compact");
    (buf, compact)
}

/// The bytes the rows `indexes` hold, which grow when a compact row is read
/// into cells.
fn bytes_of(buf: &Buffer, indexes: &[usize]) -> usize {
    indexes
        .iter()
        .map(|&index| buf.rows[index].storage_heap_bytes())
        .sum()
}

#[test]
fn a_delete_leaves_compacted_scrollback_rows_compact() {
    let (mut buf, compact) = compacted_scrollback();
    let before = bytes_of(&buf, &compact);

    let _ = delete(&mut buf, PlacementSelector::AtCell { col: 3, row: 1 });

    assert_eq!(
        bytes_of(&buf, &compact),
        before,
        "no row was read into cells"
    );
    assert!(compact.iter().all(|&index| buf.rows[index].is_compact()));
}

#[test]
fn ed2_leaves_compacted_scrollback_rows_compact() {
    let (mut buf, compact) = compacted_scrollback();
    let before = bytes_of(&buf, &compact);

    buf.erase_display();

    assert_eq!(
        bytes_of(&buf, &compact),
        before,
        "no row was read into cells"
    );
    assert!(compact.iter().all(|&index| buf.rows[index].is_compact()));
}

#[test]
fn resolving_every_placement_leaves_compacted_scrollback_rows_compact() {
    let (buf, compact) = compacted_scrollback();
    let before = bytes_of(&buf, &compact);

    // The whole-buffer resolution reads every row's placeholders to position
    // a child of a virtual placement.
    let resolved = buf.resolved_placements();

    assert_eq!(
        resolved.iter().map(|p| p.origin_row).collect::<Vec<_>>(),
        vec![buf.rows.number_of(0).saturating_add(1)],
        "the child is positioned from the compact row's placeholder"
    );
    assert_eq!(
        bytes_of(&buf, &compact),
        before,
        "no row was read into cells"
    );
    assert!(compact.iter().all(|&index| buf.rows[index].is_compact()));
}

// ----- a compact row on the live screen --------------------------------------

/// A buffer whose parent placeholder row is compact and on the live screen:
/// the placeholder is written, scrolled into the scrollback, compacted, and
/// brought back into view by growing the window. Returns the buffer, the
/// child, and the retained index of the compact placeholder row (the live
/// screen's first row).
fn compact_row_on_the_live_screen() -> (Buffer, PlacementInstance, usize) {
    let mut buf = screen();
    put_placeholder(&mut buf, (0, 3));
    scroll(&mut buf, 8);
    let child = child_of_virtual(&mut buf, (0, 1));
    let _ = buf.compact_idle_scrollback(usize::MAX);

    let _ = buf.set_size(SCREEN_WIDTH, 40, 0);

    assert_eq!(
        buf.visible_window_start(0),
        0,
        "setup: all rows are on screen"
    );
    assert!(
        buf.rows[0].is_compact(),
        "setup: the placeholder row is compact"
    );
    assert!(
        buf.rows.cache().first().is_none_or(Option::is_none),
        "setup: the row has no flatten cache entry"
    );
    (buf, child, 0)
}

#[test]
fn a_delete_finds_a_child_placed_from_a_compact_live_row_and_leaves_it_compact() {
    let (mut buf, child, index) = compact_row_on_the_live_screen();
    let before = buf.rows[index].storage_heap_bytes();

    // The placeholder is on window row 0 and the child one row below it.
    let removed = delete(&mut buf, PlacementSelector::AtCell { col: 3, row: 1 });

    assert_eq!(removed, vec![child]);
    assert!(buf.rows[index].is_compact(), "the row is still compact");
    assert_eq!(
        buf.rows[index].storage_heap_bytes(),
        before,
        "reading it built no decompaction"
    );
}

// ----- the in-place reader agrees with the cell path -------------------------

/// A deterministic generator for the row layouts.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % below
    }
}

/// Write `text` as one cell at screen `(0, col)` in the colours `fg` and
/// `underline`.
fn put_cell(buf: &mut Buffer, col: usize, text: &str, fg: TerminalColor, underline: TerminalColor) {
    buf.set_cursor_pos(Some(col), Some(0));
    let mut tag = FormatTag::default();
    tag.colors.color = fg;
    tag.colors.underline_color = underline;
    buf.set_format(tag);
    let width = if text.starts_with('中') {
        CellWidth::Double
    } else {
        CellWidth::Single
    };
    let text = TChar::from_cluster(text, buf.clusters_mut());
    buf.insert_clusters(&[Cluster { text, width }]);
}

#[test]
fn placeholders_read_from_a_compact_row_equal_those_of_its_decompaction() {
    let colours = [
        (PARENT_FG, PARENT_PID),
        (TerminalColor::PaletteIndex(43), PARENT_PID),
        (PARENT_FG, TerminalColor::DefaultUnderlineColor),
        (
            TerminalColor::Custom(1, 2, 3),
            TerminalColor::Custom(4, 5, 6),
        ),
    ];
    // Placeholders with and without marks (the latter inherit from the left),
    // a mark outside the table, a third mark, a wide glyph and plain text.
    let cells = [
        "\u{10EEEE}\u{0305}",
        "\u{10EEEE}\u{030D}\u{030E}",
        "\u{10EEEE}\u{0305}\u{0305}\u{030E}",
        "\u{10EEEE}",
        "\u{10EEEE}\u{0001}",
        "中",
        "x",
    ];

    let mut rng = Lcg(0x00C0_FFEE);
    let mut found = 0usize;
    for _ in 0..200 {
        let mut buf = screen();
        let mut col = 0;
        while col < SCREEN_WIDTH - 2 {
            // Sometimes leave a gap, which breaks inheritance.
            if rng.next(5) == 0 {
                col += 1;
                continue;
            }
            let (fg, underline) = colours[rng.next(colours.len())];
            let text = cells[rng.next(cells.len())];
            put_cell(&mut buf, col, text, fg, underline);
            col += if text.starts_with('中') { 2 } else { 1 };
        }

        let live = buf.rows[0].clone();
        let mut compact_row = live.clone();
        assert!(compact_row.compact());
        let before = compact_row.storage_heap_bytes();

        // The compact row is read in place; the live row, from its cells.
        let from_compact = row_placeholders(&compact_row, &buf.clusters).into_vec();
        let from_cells = row_placeholders(&live, &buf.clusters).into_vec();

        assert_eq!(from_compact, from_cells);
        assert!(compact_row.is_compact());
        assert_eq!(compact_row.storage_heap_bytes(), before, "no decompaction");
        found += from_cells.len();
    }
    assert!(found > 100, "the layouts did produce placeholders: {found}");
}
