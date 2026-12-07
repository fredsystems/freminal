// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: Unicode placeholders resolved from cell text into runs, the runs'
//! share of the per-row render basis, and virtual-parent origins taken from
//! them.
//!
//! The cells here hold U+10EEEE text written through the buffer's ordinary
//! insert path, with the image id in the foreground colour and the placement id
//! in the underline colour, exactly as a program writes them.

use std::sync::Arc;

use freminal_common::{
    buffer_states::{
        cell_width::CellWidth, format_tag::FormatTag, row_number::RowNumber, tchar::TChar,
        unicode_cells::Cluster,
    },
    colors::TerminalColor,
};

use crate::{
    buffer::Buffer,
    image_store::{ImageProtocol, ImageSizeMode},
    placement_store::{
        PlaceholderRun, Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, RowClip, VirtualPlacement,
    },
};

/// The row marks U+0305, U+030D, U+030E: table indices 0, 1 and 2.
const ROW_MARKS: [char; 3] = ['\u{0305}', '\u{030D}', '\u{030E}'];
/// The mark for table index 5.
const MARK_5: char = '\u{033D}';
/// The foreground colour naming image 42.
const IMG: TerminalColor = TerminalColor::PaletteIndex(42);
/// The foreground colour naming image 43.
const OTHER_IMG: TerminalColor = TerminalColor::PaletteIndex(43);
/// No placement id.
const NO_PID: TerminalColor = TerminalColor::DefaultUnderlineColor;

/// A primary screen whose `height` rows all exist.
fn screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.set_cursor_pos(Some(0), Some(height - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
    buf
}

/// Write one placeholder cell with `marks` at `(row, col)`.
fn put(
    buf: &mut Buffer,
    (row, col): (usize, usize),
    marks: &[char],
    fg: TerminalColor,
    underline: TerminalColor,
) {
    buf.set_cursor_pos(Some(col), Some(row));
    let mut tag = FormatTag::default();
    tag.colors.color = fg;
    tag.colors.underline_color = underline;
    buf.set_format(tag);
    let text: String = std::iter::once('\u{10EEEE}')
        .chain(marks.iter().copied())
        .collect();
    let text = TChar::from_cluster(&text, buf.clusters_mut());
    buf.insert_clusters(&[Cluster {
        text,
        width: CellWidth::Single,
    }]);
}

/// Write the ordinary character `ch` at `(row, col)` in the default format.
fn put_plain(buf: &mut Buffer, (row, col): (usize, usize), ch: u8) {
    buf.set_cursor_pos(Some(col), Some(row));
    buf.set_format(FormatTag::default());
    buf.insert_text(&[TChar::Ascii(ch)]);
}

/// Write a `rows x cols` placeholder block, its top-left cell at `(row, col)`,
/// the way the spec's example does: only the first cell of each line carries a
/// (row) mark, and the rest inherit.
fn put_block(
    buf: &mut Buffer,
    (row, col): (usize, usize),
    (rows, cols): (usize, usize),
    fg: TerminalColor,
    underline: TerminalColor,
) {
    for r in 0..rows {
        for c in 0..cols {
            let marks: &[char] = if c == 0 { &ROW_MARKS[r..=r] } else { &[] };
            put(buf, (row + r, col + c), marks, fg, underline);
        }
    }
}

/// Register the virtual placement `(image_id, placement_id)`, `cols x rows`
/// cells, and return its instance.
fn register(
    buf: &mut Buffer,
    (image_id, placement_id): (u64, u32),
    (cols, rows): (u32, u32),
) -> PlacementInstance {
    buf.register_virtual_placement(
        PlacementKey {
            image_id,
            placement_id,
        },
        PlacementSize {
            cols,
            rows,
            mode: ImageSizeMode::ExplicitCells,
        },
        0,
    )
    .instance
}

fn runs(buf: &Buffer) -> Vec<PlaceholderRun> {
    buf.placeholder_runs_in_window(0, 0).to_vec()
}

/// `(origin row, origin col, len, tile row, tile col)` of each run.
fn shapes(runs: &[PlaceholderRun]) -> Vec<(u64, u32, u32, u32, u32)> {
    runs.iter()
        .map(|r| {
            (
                r.origin_row.get(),
                r.origin_col,
                r.len,
                r.tile_row,
                r.tile_col,
            )
        })
        .collect()
}

/// Merge the window and read its row epochs, as a snapshot does.
fn epochs(buf: &mut Buffer) -> Arc<[u64]> {
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    buf.visible_row_epochs(0, 0)
}

/// The rows whose epoch differs between two reads of the same window.
fn bumped(before: &[u64], after: &[u64]) -> Vec<usize> {
    assert_eq!(before.len(), after.len());
    (0..before.len())
        .filter(|&row| before[row] != after[row])
        .collect()
}

// ----- runs from text --------------------------------------------------------------

#[test]
fn a_text_block_resolves_to_one_run_per_line() {
    let mut buf = screen(12, 6);
    let instance = register(&mut buf, (42, 0), (3, 2));
    put_block(&mut buf, (1, 2), (2, 3), IMG, NO_PID);

    let found = runs(&buf);

    assert_eq!(shapes(&found), vec![(1, 2, 3, 0, 0), (2, 2, 3, 1, 0)]);
    for run in &found {
        assert_eq!(run.image_id, 42);
        assert_eq!(run.virtual_instance, instance);
        assert_eq!(run.virtual_size, (3, 2));
    }
}

#[test]
fn a_gap_splits_a_run() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 0), (4, 1));
    put(&mut buf, (0, 0), &[ROW_MARKS[0]], IMG, NO_PID);
    put(&mut buf, (0, 1), &[], IMG, NO_PID);
    put_plain(&mut buf, (0, 2), b'x');
    put(&mut buf, (0, 3), &[], IMG, NO_PID);

    // The cell after the gap has no left placeholder, so it starts at tile 0.
    assert_eq!(
        shapes(&runs(&buf)),
        vec![(0, 0, 2, 0, 0), (0, 3, 1, 0, 0)],
        "the plain cell ends the run and the inheritance"
    );
}

#[test]
fn an_image_change_splits_a_run() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 0), (2, 1));
    register(&mut buf, (43, 0), (2, 1));
    put(&mut buf, (0, 0), &[ROW_MARKS[0]], IMG, NO_PID);
    put(&mut buf, (0, 1), &[], OTHER_IMG, NO_PID);

    let found = runs(&buf);

    assert_eq!(found.len(), 2);
    assert_eq!(found[0].image_id, 42);
    assert_eq!(found[1].image_id, 43);
    assert_ne!(found[0].virtual_instance, found[1].virtual_instance);
}

#[test]
fn a_tile_column_jump_splits_a_run() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 0), (8, 1));
    put(&mut buf, (0, 0), &[ROW_MARKS[0], ROW_MARKS[0]], IMG, NO_PID);
    // Adjacent cell, same colours, but it says tile column 5, not 1.
    put(&mut buf, (0, 1), &[ROW_MARKS[0], MARK_5], IMG, NO_PID);
    put(&mut buf, (0, 2), &[], IMG, NO_PID);

    assert_eq!(
        shapes(&runs(&buf)),
        vec![(0, 0, 1, 0, 0), (0, 1, 2, 0, 5)],
        "tile column 5 starts a run that the inheriting cell then extends"
    );
}

#[test]
fn a_row_change_splits_runs_even_when_adjacent_lines_continue() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 0), (2, 2));
    put_block(&mut buf, (0, 0), (2, 2), IMG, NO_PID);

    assert_eq!(
        shapes(&runs(&buf)),
        vec![(0, 0, 2, 0, 0), (1, 0, 2, 1, 0)],
        "runs never span rows"
    );
}

#[test]
fn without_a_virtual_placement_nothing_is_drawn_until_one_is_registered() {
    let mut buf = screen(12, 6);
    put_block(&mut buf, (1, 0), (1, 2), IMG, NO_PID);
    put_block(&mut buf, (4, 0), (1, 2), IMG, NO_PID);
    let before = epochs(&mut buf);
    assert!(runs(&buf).is_empty(), "no virtual placement, no run");

    register(&mut buf, (42, 0), (2, 1));
    let after = epochs(&mut buf);

    assert_eq!(runs(&buf).len(), 2);
    assert_eq!(
        bumped(&before, &after),
        vec![1, 4],
        "exactly the rows holding the placeholders redraw"
    );
}

#[test]
fn re_registering_with_another_size_bumps_only_the_rows_of_its_runs() {
    let mut buf = screen(12, 6);
    register(&mut buf, (42, 7), (2, 1));
    register(&mut buf, (43, 0), (2, 1));
    let named = TerminalColor::PaletteIndex(7);
    put_block(&mut buf, (1, 0), (1, 2), IMG, named);
    put_block(&mut buf, (3, 0), (1, 2), OTHER_IMG, NO_PID);
    put_plain(&mut buf, (5, 0), b'z');
    let before = epochs(&mut buf);

    // Same key, so the instance is kept; only the size differs.
    register(&mut buf, (42, 7), (4, 2));
    let after = epochs(&mut buf);

    assert_eq!(
        bumped(&before, &after),
        vec![1],
        "the run naming the re-registered placement redraws, nothing else"
    );
    assert_eq!(runs(&buf)[0].virtual_size, (4, 2));
}

#[test]
fn re_registering_with_the_same_size_bumps_nothing() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 7), (2, 1));
    put_block(
        &mut buf,
        (1, 0),
        (1, 2),
        IMG,
        TerminalColor::PaletteIndex(7),
    );
    let before = epochs(&mut buf);

    register(&mut buf, (42, 7), (2, 1));
    let after = epochs(&mut buf);

    assert_eq!(bumped(&before, &after), Vec::<usize>::new());
}

#[test]
fn removing_the_virtual_placement_bumps_the_rows_of_its_runs() {
    let mut buf = screen(12, 6);
    register(&mut buf, (42, 0), (2, 1));
    put_block(&mut buf, (2, 0), (1, 2), IMG, NO_PID);
    put_plain(&mut buf, (4, 0), b'z');
    let before = epochs(&mut buf);

    let removed = buf
        .placements
        .remove_virtual_where(|v| v.key.image_id == 42);
    assert_eq!(removed.virtuals.len(), 1);
    let after = epochs(&mut buf);

    assert_eq!(runs(&buf), Vec::new());
    assert_eq!(bumped(&before, &after), vec![2]);
}

#[test]
fn a_text_change_bumps_its_row_through_the_text() {
    let mut buf = screen(12, 6);
    register(&mut buf, (42, 0), (2, 1));
    put_block(&mut buf, (2, 0), (1, 2), IMG, NO_PID);
    let before = epochs(&mut buf);

    put_plain(&mut buf, (2, 1), b'x');
    let after = epochs(&mut buf);

    assert_eq!(bumped(&before, &after), vec![2]);
    assert_eq!(shapes(&runs(&buf)), vec![(2, 0, 1, 0, 0)]);
}

#[test]
fn a_placement_id_of_zero_resolves_to_a_named_virtual_placement() {
    let mut buf = screen(12, 4);
    let instance = register(&mut buf, (42, 5), (2, 1));
    put_block(&mut buf, (1, 0), (1, 2), IMG, NO_PID);

    let found = runs(&buf);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].virtual_instance, instance);
}

#[test]
fn a_placement_id_names_exactly_its_virtual_placement() {
    let mut buf = screen(12, 4);
    register(&mut buf, (42, 0), (2, 1));
    put_block(
        &mut buf,
        (1, 0),
        (1, 2),
        IMG,
        TerminalColor::PaletteIndex(9),
    );
    assert!(
        runs(&buf).is_empty(),
        "placement id 9 has no virtual placement, and there is no fallback"
    );

    let nine = register(&mut buf, (42, 9), (2, 1));
    assert_eq!(runs(&buf)[0].virtual_instance, nine);
}

#[test]
fn the_underline_colour_selects_among_several_virtual_placements() {
    let mut buf = screen(12, 4);
    let a = register(&mut buf, (42, 1), (2, 1));
    let b = register(&mut buf, (42, 2), (2, 1));
    put_block(
        &mut buf,
        (0, 0),
        (1, 2),
        IMG,
        TerminalColor::PaletteIndex(1),
    );
    put_block(
        &mut buf,
        (1, 0),
        (1, 2),
        IMG,
        TerminalColor::PaletteIndex(2),
    );
    put_block(&mut buf, (2, 0), (1, 2), IMG, NO_PID);

    let instances: Vec<PlacementInstance> = runs(&buf).iter().map(|r| r.virtual_instance).collect();

    assert_eq!(
        instances,
        vec![a, b, b],
        "id 0 names the most recently created virtual placement"
    );
}

// ----- virtual parents -------------------------------------------------------------

/// Register `(50, 2)` and store a one-column, `rows`-row placement of image
/// `9` positioned `(h, v)` from its placeholders.
fn store_child(buf: &mut Buffer, (h, v): (i32, i32), rows: u32) -> PlacementInstance {
    let parent = PlacementKey {
        image_id: 50,
        placement_id: 2,
    };
    let size = PlacementSize {
        cols: 1,
        rows,
        mode: ImageSizeMode::ExplicitCells,
    };
    let parent = buf.register_virtual_placement(parent, size, 0).instance;
    buf.place_relative_image(Placement {
        key: PlacementKey {
            image_id: 9,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToVirtual { parent, h, v },
        size,
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    })
    .expect("a relative-to-virtual anchor is always accepted")
    .instance
}

const PARENT_FG: TerminalColor = TerminalColor::PaletteIndex(50);
const PARENT_PID: TerminalColor = TerminalColor::PaletteIndex(2);

fn origin_of(buf: &Buffer, child: PlacementInstance) -> Option<(RowNumber, i64)> {
    buf.placements_in_window(0, 0)
        .iter()
        .find(|p| p.instance == child)
        .map(|p| (p.origin_row, p.origin_col))
}

#[test]
fn a_child_of_a_virtual_placement_is_positioned_from_its_runs() {
    let mut buf = screen(12, 8);
    put_block(&mut buf, (2, 4), (2, 3), PARENT_FG, PARENT_PID);
    let child = store_child(&mut buf, (1, 3), 1);

    assert_eq!(
        origin_of(&buf, child),
        Some((RowNumber::new(5), 5)),
        "minimum run row 2 + V=3, minimum run column 4 + H=1"
    );
    assert_eq!(
        buf.resolved_placements()
            .iter()
            .find(|p| p.instance == child)
            .map(|p| (p.origin_row, p.origin_col)),
        Some((RowNumber::new(5), 5)),
        "the whole-buffer list agrees"
    );
}

#[test]
fn overwriting_a_parents_placeholders_moves_the_child_and_bumps_its_rows() {
    let mut buf = screen(12, 8);
    put_block(&mut buf, (2, 4), (2, 3), PARENT_FG, PARENT_PID);
    let child = store_child(&mut buf, (1, 3), 1);
    let before = epochs(&mut buf);
    assert_eq!(origin_of(&buf, child), Some((RowNumber::new(5), 5)));

    // Text over the whole first line of placeholders: the minimum run row is
    // now 3, so the child (V=3) moves from row 5 to row 6.
    for col in 4..7 {
        put_plain(&mut buf, (2, col), b'x');
    }
    let after = epochs(&mut buf);

    assert_eq!(origin_of(&buf, child), Some((RowNumber::new(6), 5)));
    assert_eq!(
        bumped(&before, &after),
        vec![2, 5, 6],
        "the edited row, and the child's old and new rows"
    );
}

#[test]
fn a_child_above_its_parent_is_bumped_though_its_rows_precede_the_edit() {
    let mut buf = screen(12, 8);
    put_block(&mut buf, (3, 4), (2, 3), PARENT_FG, PARENT_PID);
    // V=-2: the child sits two rows above the parent's first placeholder row.
    let child = store_child(&mut buf, (0, -2), 1);
    let before = epochs(&mut buf);
    assert_eq!(origin_of(&buf, child), Some((RowNumber::new(1), 4)));

    for col in 4..7 {
        put_plain(&mut buf, (3, col), b'x');
    }
    let after = epochs(&mut buf);

    assert_eq!(origin_of(&buf, child), Some((RowNumber::new(2), 4)));
    assert_eq!(
        bumped(&before, &after),
        vec![1, 2, 3],
        "rows 1 and 2 precede the edited row 3, yet their marks changed"
    );
}

#[test]
fn a_parent_with_no_run_is_not_positioned() {
    let mut buf = screen(12, 8);
    // The parent is registered but no placeholder text names it: only text
    // positions a virtual parent.
    let child = store_child(&mut buf, (0, 1), 1);

    assert_eq!(origin_of(&buf, child), None);
}

#[test]
fn resolution_at_the_caps_takes_the_minimum_run_origin_of_each_parent() {
    use crate::placement_store::{MAX_PLACEMENTS_PER_SCREEN, MAX_VIRTUAL_PLACEMENTS_PER_SCREEN};

    let count = MAX_VIRTUAL_PLACEMENTS_PER_SCREEN;
    assert_eq!(count, MAX_PLACEMENTS_PER_SCREEN, "the caps are equal");
    let size = PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    };
    let mut buf = screen(12, 8);
    let mut children = Vec::new();
    let mut runs = Vec::new();
    for n in 0..count {
        let tag = u64::try_from(n).unwrap();
        // Every virtual placement is the parent of exactly one child.
        // Straight into the store: the buffer's own entry points re-check the
        // store's invariants on every call, which is quadratic at the caps.
        let parent = PlacementInstance::new();
        buf.placements.insert_virtual(VirtualPlacement {
            key: PlacementKey {
                image_id: 1000 + tag,
                placement_id: 1,
            },
            instance: parent,
            size,
            z_index: 0,
        });
        let h = i32::try_from(n % 5).unwrap();
        let v = i32::try_from(n % 7).unwrap();
        let child = PlacementInstance::new();
        buf.placements
            .insert(Placement {
                key: PlacementKey {
                    image_id: 9,
                    placement_id: u32::try_from(n).unwrap() + 1,
                },
                instance: child,
                protocol: ImageProtocol::Kitty,
                image_number: None,
                anchor: PlacementAnchor::RelativeToVirtual { parent, h, v },
                size,
                z_index: 0,
                source_crop: None,
                subcell_offset: None,
                clip: RowClip::default(),
                revision: PlacementsGeneration::default(),
            })
            .expect("a relative-to-virtual anchor is always accepted");
        children.push((child, h, v));
        // Only every third parent is shown by any run. Its three runs are not
        // in row order, and the minimum row and column are in different runs.
        if n % 3 == 0 {
            for (row, col) in [(10 + tag, 7), (5 + tag, 9), (8 + tag, 2)] {
                runs.push(PlaceholderRun {
                    image_id: 1000 + tag,
                    virtual_instance: parent,
                    origin_row: RowNumber::new(row),
                    origin_col: col,
                    len: 1,
                    tile_row: 0,
                    tile_col: 0,
                    virtual_size: (1, 1),
                });
            }
        }
    }
    // A run that names a virtual placement nobody is relative to is ignored.
    runs.push(PlaceholderRun {
        image_id: 1,
        virtual_instance: PlacementInstance::new(),
        origin_row: RowNumber::new(0),
        origin_col: 0,
        len: 1,
        tile_row: 0,
        tile_col: 0,
        virtual_size: (1, 1),
    });

    let resolved = buf.resolve_placements(&runs);

    assert_eq!(resolved.len(), count.div_ceil(3), "only the shown parents");
    let mut seen = 0;
    for (n, (child, h, v)) in children.iter().enumerate() {
        let found = resolved.iter().find(|p| p.instance == *child);
        if n % 3 == 0 {
            // Minimum row 5 + n, minimum column 2, then the child's offset.
            let expected_row = RowNumber::new(u64::try_from(n).unwrap() + 5)
                .checked_offset(i64::from(*v))
                .unwrap();
            let found = found.expect("a child of a shown parent resolves");
            assert_eq!(
                (found.origin_row, found.origin_col),
                (expected_row, 2 + i64::from(*h)),
                "child {n}"
            );
            seen += 1;
        } else {
            assert!(found.is_none(), "child {n} of an unshown parent");
        }
    }
    assert_eq!(seen, resolved.len());
}
