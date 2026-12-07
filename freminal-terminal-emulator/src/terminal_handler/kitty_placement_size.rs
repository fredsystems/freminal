// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The size, in cells, of a kitty graphics placement.
//!
//! The size belongs to the placement, not to the stored image: it follows from
//! which of `c`/`r` the command gave, the source crop, the `X=`/`Y=` offset
//! and the cell size at the time of the put. Everything here is pure
//! arithmetic over those inputs; the handler gathers them
//! (`TerminalHandler::kitty_display_size`).

use conv2::ValueFrom;
use freminal_buffer::image_store::ImageSizeMode;
use freminal_buffer::placement_store::PlacementSize;

/// What the size of one kitty placement is computed from.
///
/// The size belongs to the placement: the same stored image can be put again
/// with other `c`/`r`, a crop or an offset, and each put gets its own size.
#[derive(Debug, Clone, Copy)]
pub(super) struct KittyPlacementBasis {
    /// `c=`: the columns asked for, if given.
    pub(super) cols: Option<u32>,
    /// `r=`: the rows asked for, if given.
    pub(super) rows: Option<u32>,
    /// The pixel size of the source rectangle: the crop, or the whole image
    /// when there is none.
    pub(super) source_px: (u32, u32),
    /// The `X=`/`Y=` offset into the top-left cell, in pixels.
    pub(super) offset_px: (u32, u32),
    /// The pixel size of one cell.
    pub(super) cell_px: (u32, u32),
    /// The terminal's columns and rows: no placement is larger.
    pub(super) terminal: (usize, usize),
}

/// `numerator / denominator` rounded up; a zero denominator gives `u128::MAX`
/// (which every caller then clamps to the terminal).
const fn ceil_div(numerator: u128, denominator: u128) -> u128 {
    if denominator == 0 {
        u128::MAX
    } else {
        numerator.div_ceil(denominator)
    }
}

/// A `c=`/`r=` value as the sender gave it: 0 is the protocol's default and
/// means "not specified", the same as an absent key.
const fn given(value: Option<u32>) -> Option<u32> {
    match value {
        Some(0) | None => None,
        some => some,
    }
}

/// A count of cells held to `1..=limit` (the terminal's extent on that axis).
fn clamp_cells(cells: u128, limit: usize) -> u32 {
    // conv2 has no `u128` conversions, so the narrowing from `u128` is the one
    // step left to std; every other step is a `conv2` conversion.
    let cells = u64::try_from(cells).unwrap_or(u64::MAX);
    let limit = u64::value_from(limit).unwrap_or(u64::MAX);
    u32::value_from(cells.min(limit).max(1)).unwrap_or(u32::MAX)
}

/// The size of a displayed (non-virtual) kitty placement, from which of
/// `c`/`r` were given (kitty graphics protocol, "Controlling displayed image
/// layout").
///
/// - Both given: each is the size on its axis, and the source is stretched
///   over them (`ExplicitCells`).
/// - Only `r`: `rows` is `r` and the source is drawn `rows` cells tall at its
///   own aspect ratio (`ExplicitRows`), so `cols` is the width that is, in
///   cells, rounded up.
/// - Only `c`: the mirror (`ExplicitColumns`).
/// - Neither: the source's own pixel size, in cells rounded up
///   (`NativePixels`).
///
/// The `X=`/`Y=` offset is part of the footprint of an axis that was derived
/// or is natural, and never of an axis the sender gave ("it is not added to
/// the number of rows/columns"). A `c` or `r` of 0 is "not specified" (the
/// protocol's default for both), so it counts as absent. Every count is held to `1..=terminal`. A
/// derived axis uses the clamped count of the given one, so the footprint
/// matches what is drawn. All arithmetic saturates, as the counts come from
/// the stream.
pub(super) fn kitty_placement_size(basis: KittyPlacementBasis) -> PlacementSize {
    let (term_cols, term_rows) = basis.terminal;
    let cell_w = u128::from(basis.cell_px.0.max(1));
    let cell_h = u128::from(basis.cell_px.1.max(1));
    let source_w = u128::from(basis.source_px.0);
    let source_h = u128::from(basis.source_px.1);
    let offset_x = u128::from(basis.offset_px.0);
    let offset_y = u128::from(basis.offset_px.1);

    let natural_cols = || ceil_div(source_w.saturating_add(offset_x), cell_w);
    let natural_rows = || ceil_div(source_h.saturating_add(offset_y), cell_h);

    match (given(basis.cols), given(basis.rows)) {
        (Some(cols), Some(rows)) => PlacementSize {
            cols: clamp_cells(u128::from(cols), term_cols),
            rows: clamp_cells(u128::from(rows), term_rows),
            mode: ImageSizeMode::ExplicitCells,
        },
        (None, Some(rows)) => {
            let rows = clamp_cells(u128::from(rows), term_rows);
            // cols = ceil((rows * cell_h * source_w / source_h + offset_x) / cell_w)
            let cols = if source_h == 0 {
                natural_cols()
            } else {
                let width_px_times_source_h = u128::from(rows)
                    .saturating_mul(cell_h)
                    .saturating_mul(source_w)
                    .saturating_add(offset_x.saturating_mul(source_h));
                ceil_div(width_px_times_source_h, source_h.saturating_mul(cell_w))
            };
            PlacementSize {
                cols: clamp_cells(cols, term_cols),
                rows,
                mode: ImageSizeMode::ExplicitRows,
            }
        }
        (Some(cols), None) => {
            let cols = clamp_cells(u128::from(cols), term_cols);
            // rows = ceil((cols * cell_w * source_h / source_w + offset_y) / cell_h)
            let rows = if source_w == 0 {
                natural_rows()
            } else {
                let height_px_times_source_w = u128::from(cols)
                    .saturating_mul(cell_w)
                    .saturating_mul(source_h)
                    .saturating_add(offset_y.saturating_mul(source_w));
                ceil_div(height_px_times_source_w, source_w.saturating_mul(cell_h))
            };
            PlacementSize {
                cols,
                rows: clamp_cells(rows, term_rows),
                mode: ImageSizeMode::ExplicitColumns,
            }
        }
        (None, None) => PlacementSize {
            cols: clamp_cells(natural_cols(), term_cols),
            rows: clamp_cells(natural_rows(), term_rows),
            mode: ImageSizeMode::NativePixels,
        },
    }
}

/// The size of a virtual (Unicode placeholder) kitty placement.
///
/// Each axis the sender gave (a `c` or `r` of 0 is not given) is that size; each it did not is the whole
/// image's pixel size in cells rounded up, independently of the other axis:
/// no aspect ratio is derived, and the crop and the `X=`/`Y=` offset play no
/// part (`basis.source_px` is the whole image and `basis.offset_px` is
/// ignored). Every count is held to `1..=terminal`. Placeholders fit the image
/// into the rectangle themselves, so the mode only records whether the sender
/// gave a size.
pub(super) fn kitty_virtual_placement_size(basis: KittyPlacementBasis) -> PlacementSize {
    let (term_cols, term_rows) = basis.terminal;
    let cell_w = u128::from(basis.cell_px.0.max(1));
    let cell_h = u128::from(basis.cell_px.1.max(1));
    let (given_cols, given_rows) = (given(basis.cols), given(basis.rows));
    let cols = given_cols.map_or_else(
        || clamp_cells(ceil_div(u128::from(basis.source_px.0), cell_w), term_cols),
        |cols| clamp_cells(u128::from(cols), term_cols),
    );
    let rows = given_rows.map_or_else(
        || clamp_cells(ceil_div(u128::from(basis.source_px.1), cell_h), term_rows),
        |rows| clamp_cells(u128::from(rows), term_rows),
    );
    let mode = if given_cols.is_some() || given_rows.is_some() {
        ImageSizeMode::ExplicitCells
    } else {
        ImageSizeMode::NativePixels
    };
    PlacementSize { cols, rows, mode }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8x16-pixel cells in an 80x24 terminal, as `TerminalHandler::new(80, 24)`
    /// starts with.
    const CELL: (u32, u32) = (8, 16);
    const TERMINAL: (usize, usize) = (80, 24);

    /// A 40x20 pixel image (2:1), placed in 8x16 cells: 5x2 cells natively.
    const IMAGE: (u32, u32) = (40, 20);

    fn basis(cols: Option<u32>, rows: Option<u32>) -> KittyPlacementBasis {
        KittyPlacementBasis {
            cols,
            rows,
            source_px: IMAGE,
            offset_px: (0, 0),
            cell_px: CELL,
            terminal: TERMINAL,
        }
    }

    fn shape(size: PlacementSize) -> (u32, u32, ImageSizeMode) {
        (size.cols, size.rows, size.mode)
    }

    // ── displayed placements ───────────────────────────────────────────────

    #[test]
    fn both_axes_given_stretch_over_exactly_those_cells() {
        let size = kitty_placement_size(KittyPlacementBasis {
            offset_px: (3, 5),
            ..basis(Some(5), Some(7))
        });
        // Neither the aspect ratio nor the offset changes either axis.
        assert_eq!(shape(size), (5, 7, ImageSizeMode::ExplicitCells));
    }

    #[test]
    fn only_rows_given_derives_the_columns_from_the_aspect_ratio() {
        // 2 rows = 32 px tall; the 2:1 image is 64 px wide = 8 cells.
        let size = kitty_placement_size(basis(None, Some(2)));
        assert_eq!(shape(size), (8, 2, ImageSizeMode::ExplicitRows));
    }

    #[test]
    fn only_columns_given_derives_the_rows_from_the_aspect_ratio() {
        // 10 columns = 80 px wide; the 2:1 image is 40 px tall = 2.5 rows, so 3.
        let size = kitty_placement_size(basis(Some(10), None));
        assert_eq!(shape(size), (10, 3, ImageSizeMode::ExplicitColumns));
    }

    #[test]
    fn a_derived_axis_rounds_up() {
        // 1 row = 16 px tall; the 2:1 image is 32 px wide, exactly 4 cells.
        assert_eq!(
            shape(kitty_placement_size(basis(None, Some(1)))),
            (4, 1, ImageSizeMode::ExplicitRows)
        );
        // 3 columns = 24 px wide, 12 px tall: one row, with room to spare.
        assert_eq!(
            shape(kitty_placement_size(basis(Some(3), None))),
            (3, 1, ImageSizeMode::ExplicitColumns)
        );
        // 5 columns = 40 px wide, 20 px tall: two rows (1.25 rounds up).
        assert_eq!(
            shape(kitty_placement_size(basis(Some(5), None))),
            (5, 2, ImageSizeMode::ExplicitColumns)
        );
    }

    #[test]
    fn the_offset_is_added_to_a_derived_axis_and_never_to_a_given_one() {
        // Only r: 64 px wide + X 3 = 67 px = 9 cells; the given rows stay 2
        // whatever Y is.
        let rows = kitty_placement_size(KittyPlacementBasis {
            offset_px: (3, 5),
            ..basis(None, Some(2))
        });
        assert_eq!(shape(rows), (9, 2, ImageSizeMode::ExplicitRows));

        // Only c: 40 px tall + Y 9 = 49 px = 4 rows; the given columns stay 10
        // whatever X is.
        let columns = kitty_placement_size(KittyPlacementBasis {
            offset_px: (7, 9),
            ..basis(Some(10), None)
        });
        assert_eq!(shape(columns), (10, 4, ImageSizeMode::ExplicitColumns));
    }

    #[test]
    fn the_crop_sets_the_aspect_ratio_of_a_derived_axis() {
        // A 10x20 crop is 1:2 (portrait): 2 rows = 32 px tall, 16 px wide.
        let rows = kitty_placement_size(KittyPlacementBasis {
            source_px: (10, 20),
            ..basis(None, Some(2))
        });
        assert_eq!(shape(rows), (2, 2, ImageSizeMode::ExplicitRows));

        // 4 columns = 32 px wide, 64 px tall = 4 rows.
        let columns = kitty_placement_size(KittyPlacementBasis {
            source_px: (10, 20),
            ..basis(Some(4), None)
        });
        assert_eq!(shape(columns), (4, 4, ImageSizeMode::ExplicitColumns));
    }

    #[test]
    fn neither_axis_given_is_the_native_footprint_with_the_offset() {
        assert_eq!(
            shape(kitty_placement_size(basis(None, None))),
            (5, 2, ImageSizeMode::NativePixels)
        );
        // 40 + 7 = 47 px = 6 columns; 20 + 13 = 33 px = 3 rows.
        let offset = kitty_placement_size(KittyPlacementBasis {
            offset_px: (7, 13),
            ..basis(None, None)
        });
        assert_eq!(shape(offset), (6, 3, ImageSizeMode::NativePixels));
        // A 10x20 crop: 2 columns, 2 rows.
        let crop = kitty_placement_size(KittyPlacementBasis {
            source_px: (10, 20),
            ..basis(None, None)
        });
        assert_eq!(shape(crop), (2, 2, ImageSizeMode::NativePixels));
    }

    #[test]
    fn counts_are_held_to_the_terminal() {
        // Rows past the terminal: the width follows the clamped 24 rows
        // (768 px, 96 cells), which the 80 columns then hold.
        let rows = kitty_placement_size(basis(None, Some(1000)));
        assert_eq!(shape(rows), (80, 24, ImageSizeMode::ExplicitRows));

        // 1000 columns clamp to 80 (640 px wide, 320 px tall = 20 rows).
        let columns = kitty_placement_size(basis(Some(1000), None));
        assert_eq!(shape(columns), (80, 20, ImageSizeMode::ExplicitColumns));

        let both = kitty_placement_size(basis(Some(1000), Some(1000)));
        assert_eq!(shape(both), (80, 24, ImageSizeMode::ExplicitCells));
    }

    #[test]
    fn a_zero_count_is_not_specified() {
        // `c=0,r=5` derives the columns from the aspect ratio, as `r=5` alone
        // does (5 rows = 80 px tall, 160 px wide = 20 cells).
        assert_eq!(
            kitty_placement_size(basis(Some(0), Some(5))),
            kitty_placement_size(basis(None, Some(5)))
        );
        assert_eq!(
            shape(kitty_placement_size(basis(Some(0), Some(5)))),
            (20, 5, ImageSizeMode::ExplicitRows)
        );
        // The mirror: `c=10,r=0` is `c=10`.
        assert_eq!(
            shape(kitty_placement_size(basis(Some(10), Some(0)))),
            (10, 3, ImageSizeMode::ExplicitColumns)
        );
        // Both zero is native.
        assert_eq!(
            shape(kitty_placement_size(basis(Some(0), Some(0)))),
            (5, 2, ImageSizeMode::NativePixels)
        );
    }

    #[test]
    fn a_source_with_no_size_falls_back_to_the_native_footprint() {
        // No aspect ratio to derive from: the derived axis is the (empty)
        // source's own footprint, held to one cell.
        let size = kitty_placement_size(KittyPlacementBasis {
            source_px: (0, 0),
            ..basis(None, Some(2))
        });
        assert_eq!(shape(size), (1, 2, ImageSizeMode::ExplicitRows));
    }

    #[test]
    fn a_cell_of_no_size_does_not_divide_by_zero() {
        let size = kitty_placement_size(KittyPlacementBasis {
            cell_px: (0, 0),
            ..basis(None, Some(2))
        });
        // Counted as 1x1-pixel cells, then held to the terminal.
        assert_eq!(size.rows, 2);
        assert!((1..=80).contains(&size.cols));
    }

    #[test]
    fn extreme_stream_values_saturate_instead_of_overflowing() {
        let size = kitty_placement_size(KittyPlacementBasis {
            cols: None,
            rows: Some(u32::MAX),
            source_px: (u32::MAX, 1),
            offset_px: (u32::MAX, u32::MAX),
            cell_px: (1, u32::MAX),
            terminal: (usize::MAX, usize::MAX),
        });
        assert_eq!(size.mode, ImageSizeMode::ExplicitRows);
        assert!(size.cols >= 1);
        assert!(size.rows >= 1);
    }

    // ── virtual placements ─────────────────────────────────────────────────

    #[test]
    fn a_virtual_placement_takes_each_missing_axis_from_the_image_independently() {
        // Only c: the rows are the image height in cells (20 px = 2 rows), not
        // derived from the aspect ratio (which would be 3).
        let columns = kitty_virtual_placement_size(basis(Some(10), None));
        assert_eq!(shape(columns), (10, 2, ImageSizeMode::ExplicitCells));

        // Only r: the columns are the image width in cells (40 px = 5).
        let rows = kitty_virtual_placement_size(basis(None, Some(5)));
        assert_eq!(shape(rows), (5, 5, ImageSizeMode::ExplicitCells));

        let neither = kitty_virtual_placement_size(basis(None, None));
        assert_eq!(shape(neither), (5, 2, ImageSizeMode::NativePixels));
    }

    #[test]
    fn a_virtual_placement_ignores_the_offset() {
        let size = kitty_virtual_placement_size(KittyPlacementBasis {
            offset_px: (7, 15),
            ..basis(None, None)
        });
        assert_eq!(shape(size), (5, 2, ImageSizeMode::NativePixels));
    }

    #[test]
    fn a_virtual_placement_is_held_to_the_terminal() {
        let size = kitty_virtual_placement_size(KittyPlacementBasis {
            source_px: (100_000, 100_000),
            ..basis(None, None)
        });
        assert_eq!(shape(size), (80, 24, ImageSizeMode::NativePixels));
        let size = kitty_virtual_placement_size(KittyPlacementBasis {
            source_px: (100_000, 100_000),
            ..basis(Some(1000), None)
        });
        assert_eq!(shape(size), (80, 24, ImageSizeMode::ExplicitCells));
    }

    #[test]
    fn a_virtual_placement_treats_a_zero_count_as_not_specified() {
        // `c=0` takes the columns from the image like an absent key, and with
        // `r=0` as well the placement is native.
        let size = kitty_virtual_placement_size(basis(Some(0), Some(3)));
        assert_eq!(shape(size), (5, 3, ImageSizeMode::ExplicitCells));
        let size = kitty_virtual_placement_size(basis(Some(0), Some(0)));
        assert_eq!(shape(size), (5, 2, ImageSizeMode::NativePixels));
    }
}
