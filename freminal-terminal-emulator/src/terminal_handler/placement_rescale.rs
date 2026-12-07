// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Re-deriving a placement's extent when the cell pixel size changes.
//!
//! A placement shown at its image's own pixel size (no `c`/`r`), or with one
//! of `c`/`r` and the other axis following the image's aspect ratio, covers a
//! number of cells that depends on the size of a cell. When a font size or a
//! display scale change gives the cells a new size, those counts have to follow,
//! or the draw, the clip, the damage and the delete-by-geometry would each
//! work from a different rectangle. A placement the sender sized on both axes
//! stretches over its cells and keeps them.
//!
//! The rule is the put-time rule ([`kitty_placement_size`]) run again over what
//! the placement stores, so a placement whose cell size did not change comes
//! out as it went in. Which placements follow the cell size is decided by the
//! stored [`ImageSizeMode`] alone, not by the protocol:
//!
//! - `NativePixels` follows it (kitty without `c`/`r`, every sixel image, an
//!   iTerm2 image sized `auto`);
//! - `ExplicitRows` and `ExplicitColumns` follow it on the axis the sender did
//!   not give (kitty only);
//! - `ExplicitCells` is left alone. That includes every iTerm2 image given a
//!   width or height in any unit: the unit it was given in (cells, pixels,
//!   percent) is not kept, only the cells it came to, so they cannot be
//!   re-derived.

use conv2::ValueFrom;
use freminal_buffer::image_store::{ImageSizeMode, SubCellOffset};
use freminal_buffer::placement_store::{Placement, RowClip};

use super::TerminalHandler;
use super::kitty_placement_size::{KittyPlacementBasis, kitty_placement_size};

/// The pixel size of one cell: `(width, height)`.
type CellPx = (u32, u32);

impl TerminalHandler {
    /// Re-derive the extent of every placement, on both screens, for the cell
    /// pixel size the handler holds now, after it was `old_cell`.
    ///
    /// Does nothing when the cell size did not change, so a resize that only
    /// changes the grid costs nothing. Called by `handle_resize` once the
    /// buffer has been resized and its anchors remapped, so the terminal
    /// extent the sizes are held to is the new one.
    pub(super) fn rescale_placements_to_cell(&mut self, old_cell: CellPx) {
        let new_cell = (self.cell_pixel_width, self.cell_pixel_height);
        if old_cell == new_cell {
            return;
        }
        self.buffer.rescale_placements(|placement, image_px| {
            rescale_placement(placement, image_px, old_cell, new_cell);
        });
    }
}

/// Re-derive `placement`'s size, sub-cell offset and row clip for cells of
/// `new_cell` pixels, which were `old_cell` pixels when it was last sized.
///
/// `image_px` is the pixel size of the image it shows. The new extent is held
/// to `MAX_PLACEMENT_EXTENT`, as a put holds it, and not to the terminal: an
/// image taller than the screen keeps its rows.
fn rescale_placement(
    placement: &mut Placement,
    image_px: CellPx,
    old_cell: CellPx,
    new_cell: CellPx,
) {
    let mode = placement.size.mode;
    if mode == ImageSizeMode::ExplicitCells {
        return;
    }

    // The offset stays inside the (possibly smaller) cell. A placement with no
    // offset has none; one with an offset keeps a `Some`, even when the clamp
    // takes it to 0, as the put does.
    let offset = placement.subcell_offset.map(|offset| SubCellOffset {
        x: offset.x.min(new_cell.0.saturating_sub(1)),
        y: offset.y.min(new_cell.1.saturating_sub(1)),
    });

    // The axis the sender gave is the stored one; the other is derived. A
    // stored count of 0 cannot be a given axis, so it is held to 1 rather than
    // read as "absent".
    let given_cols = matches!(mode, ImageSizeMode::ExplicitColumns).then(|| placement.size.cols);
    let given_rows = matches!(mode, ImageSizeMode::ExplicitRows).then(|| placement.size.rows);
    let size = kitty_placement_size(KittyPlacementBasis {
        cols: given_cols.map(|cols| cols.max(1)),
        rows: given_rows.map(|rows| rows.max(1)),
        source_px: placement
            .source_crop
            .map_or(image_px, |crop| (crop.width, crop.height)),
        offset_px: offset.map_or((0, 0), |offset| (offset.x, offset.y)),
        cell_px: new_cell,
    });

    placement.clip = rescale_clip(placement.clip, size.rows, old_cell.1, new_cell.1);
    placement.subcell_offset = offset;
    placement.size = size;
}

/// `clip` for a rectangle of `rows` rows of `new_height` pixels, which was cut
/// when its rows were `old_height` pixels tall.
///
/// A cut is a number of rows, so it is converted through pixels: the pixels
/// that were cut, rounded up to whole new rows, so a pixel that was cut never
/// comes back. The two cuts together are held to the rectangle, so a clip that
/// covered everything still does.
fn rescale_clip(clip: RowClip, rows: u32, old_height: u32, new_height: u32) -> RowClip {
    let convert = |cut: u32| -> u32 {
        let pixels = u64::from(cut).saturating_mul(u64::from(old_height));
        u32::value_from(pixels.div_ceil(u64::from(new_height.max(1)))).unwrap_or(u32::MAX)
    };
    let top = convert(clip.top).min(rows);
    let bottom = convert(clip.bottom).min(rows - top);
    RowClip { top, bottom }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_buffer::buffer::{ImagePlacementMode, PlaceImageRequest};
    use freminal_buffer::image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage, SourceCrop,
        SubCellOffset, next_image_id,
    };
    use freminal_buffer::placement_store::{
        MAX_PLACEMENT_EXTENT, Placement, PlacementAnchor, PlacementInstance, PlacementKey,
        PlacementSize, PlacementsGeneration, RowClip,
    };
    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
    use freminal_common::buffer_states::row_number::RowNumber;

    use super::{CellPx, rescale_clip, rescale_placement};
    use crate::terminal_handler::TerminalHandler;
    use crate::terminal_handler::kitty_placement_size::{
        KittyPlacementBasis, kitty_placement_size,
    };

    /// A 40x20 pixel image: 2:1.
    const IMAGE: CellPx = (40, 20);
    const CELL: CellPx = (8, 16);

    fn placement(size: PlacementSize) -> Placement {
        Placement {
            key: PlacementKey {
                image_id: 1,
                placement_id: 0,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::Absolute {
                origin_row: RowNumber::new(0),
                origin_col: 0,
            },
            size,
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        }
    }

    /// The size a put of `image` with `cols`/`rows` given gets on `cell`.
    fn put_size(
        cols: Option<u32>,
        rows: Option<u32>,
        crop: Option<SourceCrop>,
        offset: Option<SubCellOffset>,
        cell: CellPx,
    ) -> PlacementSize {
        kitty_placement_size(KittyPlacementBasis {
            cols,
            rows,
            source_px: crop.map_or(IMAGE, |crop| (crop.width, crop.height)),
            offset_px: offset.map_or((0, 0), |offset| (offset.x, offset.y)),
            cell_px: cell,
        })
    }

    /// A placement as a put on `CELL` made it.
    fn put(
        cols: Option<u32>,
        rows: Option<u32>,
        crop: Option<SourceCrop>,
        offset: Option<SubCellOffset>,
    ) -> Placement {
        let mut p = placement(put_size(cols, rows, crop, offset, CELL));
        p.source_crop = crop;
        p.subcell_offset = offset;
        p
    }

    fn rescaled(mut p: Placement, new_cell: CellPx) -> Placement {
        rescale_placement(&mut p, IMAGE, CELL, new_cell);
        p
    }

    fn shape(p: &Placement) -> (u32, u32, ImageSizeMode) {
        (p.size.cols, p.size.rows, p.size.mode)
    }

    const CROP: SourceCrop = SourceCrop {
        x: 4,
        y: 2,
        width: 24,
        height: 12,
    };
    const OFFSET: SubCellOffset = SubCellOffset { x: 3, y: 5 };

    /// Every combination of mode, crop and offset a put can produce.
    fn every_put() -> Vec<Placement> {
        let mut all = Vec::new();
        for (cols, rows) in [
            (None, None),
            (Some(3), None),
            (None, Some(2)),
            (Some(4), Some(3)),
        ] {
            for crop in [None, Some(CROP)] {
                for offset in [None, Some(OFFSET)] {
                    all.push(put(cols, rows, crop, offset));
                }
            }
        }
        all
    }

    #[test]
    fn an_unchanged_cell_size_gives_back_the_same_placement_for_every_mode() {
        for original in every_put() {
            assert_eq!(rescaled(original, CELL), original, "{original:?}");
        }
    }

    #[test]
    fn a_rescale_agrees_with_a_put_made_at_the_new_cell_size() {
        for new_cell in [(4, 8), (16, 32), (9, 17), (8, 32), (20, 10)] {
            for original in every_put() {
                let new = rescaled(original, new_cell);
                let fresh = put_size(
                    match original.size.mode {
                        ImageSizeMode::ExplicitColumns | ImageSizeMode::ExplicitCells => {
                            Some(original.size.cols)
                        }
                        _ => None,
                    },
                    match original.size.mode {
                        ImageSizeMode::ExplicitRows | ImageSizeMode::ExplicitCells => {
                            Some(original.size.rows)
                        }
                        _ => None,
                    },
                    original.source_crop,
                    new.subcell_offset,
                    new_cell,
                );
                if original.size.mode == ImageSizeMode::ExplicitCells {
                    assert_eq!(new.size, original.size);
                } else {
                    assert_eq!(new.size, fresh, "{original:?} at {new_cell:?}");
                }
            }
        }
    }

    #[test]
    fn a_native_placement_covers_more_cells_when_the_cells_shrink() {
        // 40x20 px on 8x16 cells is 5x2; on 4x8 cells it is 10x3.
        let p = put(None, None, None, None);
        assert_eq!(shape(&p), (5, 2, ImageSizeMode::NativePixels));

        let shrunk = rescaled(p, (4, 8));

        assert_eq!(shape(&shrunk), (10, 3, ImageSizeMode::NativePixels));
    }

    #[test]
    fn a_native_placement_covers_fewer_cells_when_the_cells_grow() {
        let p = put(None, None, None, None);

        let grown = rescaled(p, (20, 40));

        assert_eq!(shape(&grown), (2, 1, ImageSizeMode::NativePixels));
    }

    #[test]
    fn the_native_footprint_includes_the_offset() {
        // 40 + 3 px over 8 px cells is 6 columns, 20 + 5 over 16 is 2 rows.
        let p = put(None, None, None, Some(OFFSET));
        assert_eq!(shape(&p), (6, 2, ImageSizeMode::NativePixels));

        // On 10x10 cells: (40 + 3) / 10 -> 5 columns, (20 + 5) / 10 -> 3 rows.
        let rescaled = rescaled(p, (10, 10));

        assert_eq!(shape(&rescaled), (5, 3, ImageSizeMode::NativePixels));
    }

    #[test]
    fn a_native_placement_with_a_crop_follows_the_crop_not_the_image() {
        let p = put(None, None, Some(CROP), None);
        // 24x12 px on 8x16 cells.
        assert_eq!(shape(&p), (3, 1, ImageSizeMode::NativePixels));

        let shrunk = rescaled(p, (4, 4));

        assert_eq!(shape(&shrunk), (6, 3, ImageSizeMode::NativePixels));
    }

    #[test]
    fn with_only_rows_given_the_columns_follow_the_cell_aspect() {
        // r=2 on 8x16 cells: 32 px tall, 64 px wide: 8 columns.
        let p = put(None, Some(2), None, None);
        assert_eq!(shape(&p), (8, 2, ImageSizeMode::ExplicitRows));

        // On 16x16 cells the width is the same 64 px: 4 columns.
        let wide_cells = rescaled(p, (16, 16));
        assert_eq!(shape(&wide_cells), (4, 2, ImageSizeMode::ExplicitRows));

        // On 8x8 cells the image is 16 px tall: still 2 rows, 32 px, 4 columns.
        let short_cells = rescaled(p, (8, 8));
        assert_eq!(shape(&short_cells), (4, 2, ImageSizeMode::ExplicitRows));
    }

    #[test]
    fn with_only_columns_given_the_rows_follow_the_cell_aspect() {
        // c=4 on 8x16 cells: 32 px wide, 16 px tall: 1 row.
        let p = put(Some(4), None, None, None);
        assert_eq!(shape(&p), (4, 1, ImageSizeMode::ExplicitColumns));

        // On 8x4 cells the same 16 px is 4 rows.
        let short_cells = rescaled(p, (8, 4));
        assert_eq!(shape(&short_cells), (4, 4, ImageSizeMode::ExplicitColumns));
    }

    #[test]
    fn a_placement_with_both_axes_given_keeps_its_cells() {
        let p = put(Some(4), Some(3), None, Some(OFFSET));

        let rescaled = rescaled(p, (3, 5));

        assert_eq!(rescaled.size, p.size);
        assert_eq!(rescaled.clip, p.clip);
    }

    #[test]
    fn a_placement_with_both_axes_given_is_not_even_held_to_a_smaller_terminal() {
        // Nothing about such a placement changes with the cell size.
        let mut p = put(Some(4), Some(3), None, None);
        p.size.cols = 100;
        p.size.rows = 50;

        let rescaled = rescaled(p, (3, 5));

        assert_eq!((rescaled.size.cols, rescaled.size.rows), (100, 50));
    }

    #[test]
    fn the_offset_is_clamped_to_the_new_cell_size_minus_one() {
        let p = put(None, None, None, Some(SubCellOffset { x: 7, y: 15 }));

        let shrunk = rescaled(p, (4, 8));

        assert_eq!(shrunk.subcell_offset, Some(SubCellOffset { x: 3, y: 7 }));
    }

    #[test]
    fn an_offset_clamped_to_zero_stays_some_as_a_put_leaves_it() {
        let p = put(None, None, None, Some(SubCellOffset { x: 3, y: 5 }));

        let tiny = rescaled(p, (1, 1));

        assert_eq!(tiny.subcell_offset, Some(SubCellOffset { x: 0, y: 0 }));
    }

    #[test]
    fn a_placement_with_no_offset_gets_none() {
        let p = put(None, None, None, None);

        assert_eq!(rescaled(p, (4, 4)).subcell_offset, None);
    }

    #[test]
    fn the_new_extent_is_not_held_to_the_terminal_but_to_the_cap() {
        let p = put(None, None, None, None);

        // A 2000 x 1000 px image on 1 px cells is taller than any terminal.
        let tall = {
            let mut q = p;
            rescale_placement(&mut q, (2000, 1000), CELL, (1, 1));
            q
        };
        assert_eq!((tall.size.cols, tall.size.rows), (2000, 1000));

        // Beyond the cap (an image the protocols would refuse) it is cut.
        let huge = {
            let mut q = p;
            rescale_placement(&mut q, (100_000, 100_000), CELL, (1, 1));
            q
        };
        assert_eq!(
            (huge.size.cols, huge.size.rows),
            (MAX_PLACEMENT_EXTENT, MAX_PLACEMENT_EXTENT)
        );
    }

    #[test]
    fn a_tall_native_image_grows_and_shrinks_its_rows_with_the_cell_height() {
        // 40 x 1000 px: 63 rows of 16 px, 125 rows of 8 px, 32 rows of 32 px.
        let mut p = put(None, None, None, None);
        rescale_placement(&mut p, (40, 1000), CELL, CELL);
        assert_eq!(p.size.rows, 63);

        let mut shrunk = p;
        rescale_placement(&mut shrunk, (40, 1000), CELL, (8, 8));
        assert_eq!(shrunk.size.rows, 125);

        let mut grown = shrunk;
        rescale_placement(&mut grown, (40, 1000), (8, 8), (8, 32));
        assert_eq!(grown.size.rows, 32);
    }

    #[test]
    fn a_stored_zero_count_is_not_read_as_absent() {
        let mut p = put(Some(4), None, None, None);
        p.size.cols = 0;

        let rescaled = rescaled(p, CELL);

        assert_eq!(rescaled.size.mode, ImageSizeMode::ExplicitColumns);
        assert_eq!(rescaled.size.cols, 1);
    }

    #[test]
    fn a_clip_converts_through_pixels_and_rounds_up() {
        // Two rows of 16 px cut from the top are 32 px: 4 rows of 8 px; three
        // rows of 16 px cut from the bottom are 48 px: 6 rows of 8 px.
        let clip = RowClip { top: 2, bottom: 3 };
        assert_eq!(rescale_clip(clip, 20, 16, 8), RowClip { top: 4, bottom: 6 });
        // 32 px over 24 px rows is 1.33: rounded up to 2.
        assert_eq!(
            rescale_clip(RowClip { top: 2, bottom: 0 }, 20, 16, 24),
            RowClip { top: 2, bottom: 0 }
        );
        // An unchanged height is the same clip.
        assert_eq!(rescale_clip(clip, 20, 16, 16), clip);
    }

    #[test]
    fn a_clip_is_held_to_the_rectangle() {
        let clip = RowClip { top: 4, bottom: 4 };
        // 8 rows of 16 px become 16 rows of 8 px, in a rectangle of 10 rows.
        let held = rescale_clip(clip, 10, 16, 8);
        assert_eq!(held, RowClip { top: 8, bottom: 2 });
        assert_eq!(held.top + held.bottom, 10);
        assert!(held.covers_all_of(10));
    }

    // ---- Through the handler: the trigger and the protocols -----------------

    /// A handler on an 80x24 grid whose cells the GUI has reported as 8x16.
    fn handler() -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_resize(80, 24, 8, 16);
        handler
    }

    /// Place a 40x20 pixel image the way `protocol` records it, with `size`.
    fn place(handler: &mut TerminalHandler, protocol: ImageProtocol, size: PlacementSize) {
        let image = InlineImage {
            id: next_image_id(),
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: IMAGE.0,
            height_px: IMAGE.1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        let _ = handler.buffer_mut().place_image(
            image,
            0,
            PlaceImageRequest {
                protocol,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: PlacementInstance::new().get(),
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size,
            },
        );
    }

    fn native(cols: u32, rows: u32) -> PlacementSize {
        PlacementSize {
            cols,
            rows,
            mode: ImageSizeMode::NativePixels,
        }
    }

    fn sizes(handler: &TerminalHandler) -> Vec<PlacementSize> {
        handler
            .buffer()
            .placements()
            .iter()
            .map(|p| p.size)
            .collect()
    }

    #[test]
    fn a_resize_with_a_new_cell_size_rescales_native_placements() {
        let mut handler = handler();
        place(&mut handler, ImageProtocol::Kitty, native(5, 2));

        handler.handle_resize(80, 24, 4, 8);

        assert_eq!(sizes(&handler), vec![native(10, 3)]);
    }

    #[test]
    fn a_resize_that_changes_only_the_grid_does_not_walk_the_placements() {
        let mut handler = handler();
        place(&mut handler, ImageProtocol::Kitty, native(5, 2));
        // Make the stored size stale: only a walk can put it right again.
        handler.buffer_mut().rescale_placements(|placement, _| {
            placement.size.rows = 9;
        });

        handler.handle_resize(60, 20, 8, 16);
        assert_eq!(
            sizes(&handler),
            vec![native(5, 9)],
            "the cell size is the same"
        );

        handler.handle_resize(60, 20, 4, 8);
        assert_eq!(
            sizes(&handler),
            vec![native(10, 3)],
            "the cell size changed"
        );
    }

    #[test]
    fn a_resize_that_reports_no_cell_size_does_not_rescale() {
        let mut handler = handler();
        place(&mut handler, ImageProtocol::Kitty, native(5, 2));

        handler.handle_resize(60, 20, 0, 0);

        assert_eq!(sizes(&handler), vec![native(5, 2)]);
    }

    #[test]
    fn the_first_reported_cell_size_rescales_what_was_placed_on_the_default() {
        // The handler starts on 8x16 cells it has not been told about.
        let mut handler = TerminalHandler::new(80, 24);
        place(&mut handler, ImageProtocol::Kitty, native(5, 2));

        handler.handle_resize(80, 24, 10, 10);

        assert_eq!(sizes(&handler), vec![native(4, 2)]);
    }

    #[test]
    fn a_sixel_placement_follows_the_cell_size() {
        let mut handler = handler();
        place(&mut handler, ImageProtocol::Sixel, native(5, 2));

        handler.handle_resize(80, 24, 4, 8);

        assert_eq!(sizes(&handler), vec![native(10, 3)]);
    }

    #[test]
    fn an_iterm2_image_sized_auto_follows_the_cell_size() {
        let mut handler = handler();
        place(&mut handler, ImageProtocol::ITerm2, native(5, 2));

        handler.handle_resize(80, 24, 4, 8);

        assert_eq!(sizes(&handler), vec![native(10, 3)]);
    }

    #[test]
    fn an_iterm2_image_sized_in_any_unit_keeps_its_cells() {
        let mut handler = handler();
        let explicit = PlacementSize {
            cols: 7,
            rows: 3,
            mode: ImageSizeMode::ExplicitCells,
        };
        place(&mut handler, ImageProtocol::ITerm2, explicit);

        handler.handle_resize(80, 24, 4, 8);

        assert_eq!(sizes(&handler), vec![explicit]);
    }

    #[test]
    fn a_kitty_image_given_c_and_r_keeps_its_cells() {
        let mut handler = handler();
        let explicit = PlacementSize {
            cols: 7,
            rows: 3,
            mode: ImageSizeMode::ExplicitCells,
        };
        place(&mut handler, ImageProtocol::Kitty, explicit);

        handler.handle_resize(80, 24, 3, 5);

        assert_eq!(sizes(&handler), vec![explicit]);
    }

    #[test]
    fn a_parked_alternate_screens_placements_follow_the_cell_size() {
        let mut handler = handler();
        handler.buffer_mut().switch_to_alternate();
        place(&mut handler, ImageProtocol::Kitty, native(5, 2));
        handler.buffer_mut().switch_to_primary();

        handler.handle_resize(80, 24, 4, 8);

        handler.buffer_mut().switch_to_alternate();
        assert_eq!(sizes(&handler), vec![native(10, 3)]);
    }

    #[test]
    fn a_virtual_placement_keeps_its_size() {
        let mut handler = handler();
        let _ = handler.buffer_mut().register_virtual_placement(
            PlacementKey {
                image_id: 5,
                placement_id: 1,
            },
            native(4, 4),
            0,
        );

        handler.handle_resize(80, 24, 4, 8);

        let virtual_size = handler
            .buffer()
            .placements()
            .virtuals()
            .map(|v| v.size)
            .next();
        assert_eq!(virtual_size, Some(native(4, 4)));
    }

    #[test]
    fn a_native_placements_clip_follows_its_new_rows() {
        let mut p = put(None, None, None, None);
        p.clip = RowClip { top: 1, bottom: 0 };

        let shrunk = rescaled(p, (8, 8));

        // 16 px cut is two 8 px rows; the image is now 3 rows tall.
        assert_eq!(shrunk.size.rows, 3);
        assert_eq!(shrunk.clip, RowClip { top: 2, bottom: 0 });
    }
}
