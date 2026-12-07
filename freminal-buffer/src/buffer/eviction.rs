// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Front eviction of rows from a [`Buffer`].
//!
//! Every path that removes rows from the front of the row store --
//! `enforce_scrollback_limit`, `scroll_up`, `erase_scrollback`, the
//! alternate-screen height shrink -- goes through [`Buffer::evict_front_rows`],
//! which owns the bookkeeping that must follow:
//!
//! - the image-cell counter,
//! - the compressed blocks' live-row counts (a block is freed the moment its
//!   last row is evicted),
//! - the image placements whose every covered row is now gone, and the images
//!   they were the last placement of (when the client cannot name them),
//! - the prompt marks and command blocks that point at evicted rows.
//!
//! Each of those is proportional to the rows (or images, or marks) evicted,
//! never to the rows retained: eviction cost is independent of how much
//! scrollback is kept.

use crate::row::Row;

use super::Buffer;
use super::compression::release_block_rows;

impl Buffer {
    /// Evict the first `n` rows (clamped to the number stored) and settle all
    /// bookkeeping keyed on them. Returns the number of rows actually evicted.
    ///
    /// Callers still own the adjustments that depend on *why* rows were
    /// evicted: the cursor row, the scroll offset, and the merge cache.
    pub(in crate::buffer) fn evict_front_rows(&mut self, n: usize) -> usize {
        let n = n.min(self.rows.len());
        if n == 0 {
            return 0;
        }

        // Image cells in the rows about to go. `Row::count_image_cells`
        // short-circuits for compact and evicted (compressed) rows without
        // decompacting or decompressing them, since neither can hold an image
        // cell; the scan is skipped outright when no image cell exists.
        if self.image_cell_count > 0 {
            let drained_images: usize = self.rows[..n].iter().map(Row::count_image_cells).sum();
            self.image_cell_count -= drained_images;
        }

        // `BlockRowRef::offset_in_block` is block-relative, so surviving rows
        // need no remapping; each evicted compressed row only decrements its
        // block's live-row count, freeing the block at zero.
        let blocks = &mut self.blocks;
        let evicted = self
            .rows
            .evict_front(n, |id, count| release_block_rows(blocks, id, count))
            .rows;

        // A placement whose every covered row is gone has nothing to show,
        // and takes an image nobody can name with it.
        self.drop_placements_below(self.rows.base());
        self.prune_evicted_marks();
        evicted
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::buffer_states::{
        modes::declrmm::Declrmm, row_number::RowNumber, tchar::TChar,
    };

    use crate::{
        buffer::{ImagePlacementMode, PlaceImageRequest, images::native_size},
        image_store::{AnimationControl, ImageProtocol, InlineImage, next_image_id},
        placement_store::PlacementAnchor,
        row::Row,
    };
    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

    use super::*;

    fn make_image(cols: usize, rows: usize) -> InlineImage {
        InlineImage {
            id: next_image_id(),
            pixels: Arc::new(vec![0u8; cols * rows * 4]),
            pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
            width_px: u32::try_from(cols * 8).unwrap(),
            height_px: u32::try_from(rows * 16).unwrap(),
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Place an image of `cols` x `rows` at the cursor, returning its id.
    fn place(buf: &mut Buffer, protocol: ImageProtocol, cols: usize, rows: usize) -> u64 {
        place_instance(buf, protocol, (cols, rows), 1)
    }

    /// [`place`] under the placement instance `instance`, for tests that keep
    /// several placements in the store at once.
    fn place_instance(
        buf: &mut Buffer,
        protocol: ImageProtocol,
        (cols, rows): (usize, usize),
        instance: u64,
    ) -> u64 {
        let image = make_image(cols, rows);
        let id = image.id;
        let _ = buf.place_image(
            image,
            0,
            PlaceImageRequest {
                protocol,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: instance,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(cols, rows),
            },
        );
        id
    }

    /// Place a kitty image of `cols` x `rows` at the cursor under the client
    /// id `id` (below the terminal's own id range), returning the id.
    fn place_kitty_with_client_id(buf: &mut Buffer, id: u64, (cols, rows): (usize, usize)) -> u64 {
        let mut image = make_image(cols, rows);
        image.id = id;
        let _ = buf.place_image(
            image,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(cols, rows),
            },
        );
        id
    }

    /// Evict `n` rows from the front and keep the cursor on its row, as every
    /// production caller does for itself.
    fn evict(buf: &mut Buffer, n: usize) -> usize {
        let evicted = buf.evict_front_rows(n);
        buf.cursor.pos.y = buf.cursor.pos.y.saturating_sub(evicted);
        evicted
    }

    fn ensure_rows(buf: &mut Buffer, n: usize) {
        while buf.rows.len() < n {
            buf.rows.push(Row::new(buf.width));
        }
    }

    /// The last row the placement of image `id` covers.
    fn last_row_of(buf: &Buffer, id: u64) -> RowNumber {
        let placement = buf
            .placements()
            .iter()
            .find(|p| p.key.image_id == id)
            .expect("the image has a placement");
        let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
            panic!("an absolute placement");
        };
        origin_row.saturating_add(usize::try_from(placement.size.rows - 1).unwrap())
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    fn push_lines(buf: &mut Buffer, n: usize) {
        for i in 0..n {
            buf.insert_text(&text(&format!("line{i:04}")));
            buf.handle_lf();
            buf.handle_cr();
        }
    }

    // ── Eviction bookkeeping ────────────────────────────────────────────

    #[test]
    fn evict_front_rows_clamps_and_reports_the_actual_count() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        push_lines(&mut buf, 8);
        let len = buf.rows.len();
        assert_eq!(evict(&mut buf, 1_000), len);
        assert_eq!(evict(&mut buf, 5), 0);
    }

    // ── A placement lives while any of its rows is retained ─────────────

    #[test]
    fn a_sixel_survives_while_any_of_its_rows_is_retained() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 4);
        assert_eq!(buf.rows.base(), RowNumber::ZERO);

        // Rows 0..3 evicted; the image's last row (3) is the oldest retained.
        assert_eq!(evict(&mut buf, 3), 3);
        assert!(buf.image_store().contains(id), "row 3 still shows it");
        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();

        // Now its last row goes too.
        assert_eq!(evict(&mut buf, 1), 1);
        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id), "no placement left: freed");
        buf.debug_assert_invariants();
    }

    #[test]
    fn an_iterm2_image_is_freed_with_its_last_row_too() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::ITerm2, 2, 2);
        let len = buf.rows.len();

        assert_eq!(evict(&mut buf, len), len);

        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id));
    }

    #[test]
    fn a_sixel_is_freed_through_the_scrollback_limit_path() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(20);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 2);
        assert!(buf.image_store().contains(id));

        push_lines(&mut buf, 60);

        assert!(
            !buf.image_store().contains(id),
            "scrolled out of the retained scrollback"
        );
        assert!(buf.placements().is_empty());
        assert!(buf.image_store().is_empty());
    }

    #[test]
    fn a_younger_sixel_outlives_an_older_one() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let old = place_instance(&mut buf, ImageProtocol::Sixel, (1, 2), 1);
        push_lines(&mut buf, 3);
        let young = place_instance(&mut buf, ImageProtocol::Sixel, (1, 2), 2);

        // Evict through the old image's rows and a little beyond.
        let old_last = last_row_of(&buf, old);
        let to_evict = old_last.rows_after(buf.rows.base()).unwrap() + 1;
        assert_eq!(evict(&mut buf, to_evict), to_evict);

        assert!(!buf.image_store().contains(old));
        assert!(buf.image_store().contains(young));
        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();
    }

    #[test]
    fn a_kitty_image_the_client_cannot_name_is_freed_when_its_last_placement_is_evicted() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Kitty, 2, 2);
        assert_eq!(buf.placements().len(), 1);
        let len = buf.rows.len();

        assert_eq!(evict(&mut buf, len), len);

        assert!(buf.placements().is_empty());
        assert!(
            !buf.image_store().contains(id),
            "no placement and no name: nothing could ever show it again"
        );
        assert_eq!(buf.image_cell_count, 0);
    }

    #[test]
    fn a_kitty_image_with_a_client_id_keeps_its_data_when_every_row_is_evicted() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place_kitty_with_client_id(&mut buf, 7, (2, 2));
        let len = buf.rows.len();

        assert_eq!(evict(&mut buf, len), len);

        assert!(buf.placements().is_empty());
        assert!(
            buf.image_store().contains(id),
            "the client can still place it by id"
        );
        assert_eq!(buf.image_cell_count, 0);
    }

    #[test]
    fn evicting_one_of_two_placements_keeps_an_unnameable_image() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let image = make_image(1, 1);
        let id = image.id;
        buf.image_store_mut().insert_protocol_retained(image);
        ensure_rows(&mut buf, 3);
        for (row, instance) in [(0, 1), (2, 2)] {
            buf.place_image_at(
                id,
                row,
                0,
                native_size(1, 1),
                ImageProtocol::Kitty,
                None,
                None,
                0,
                None,
                instance,
                None,
            );
        }
        assert_eq!(buf.placements().len(), 2);

        let _ = evict(&mut buf, 1);

        assert_eq!(buf.placements().len(), 1, "the one on row 0 went");
        assert!(buf.image_store().contains(id), "the other still shows it");
    }

    #[test]
    fn a_kitty_image_can_be_placed_again_after_its_rows_were_evicted() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place_kitty_with_client_id(&mut buf, 7, (2, 1));
        let len = buf.rows.len();
        let _ = evict(&mut buf, len);
        ensure_rows(&mut buf, 3);
        buf.cursor.pos.y = 1;

        buf.place_image_at(
            id,
            1,
            0,
            native_size(2, 1),
            ImageProtocol::Kitty,
            None,
            None,
            0,
            None,
            2,
            None,
        );

        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();
    }

    // ── Reflow, screens and other row renumbering ───────────────────────

    #[test]
    fn reflow_keeps_a_sixel_alive_until_its_last_renumbered_row_is_evicted() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        push_lines(&mut buf, 3);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 2);

        buf.reflow_to_width(6);

        let last = last_row_of(&buf, id);
        let last_index = buf.rows.index_of(last).expect("names a retained row");
        buf.debug_assert_invariants();

        // The image survives eviction up to (not including) its last row.
        let _ = evict(&mut buf, last_index);
        assert!(buf.image_store().contains(id));
        let _ = evict(&mut buf, 1);
        assert!(!buf.image_store().contains(id));
    }

    #[test]
    fn reflow_frees_the_sixel_whose_origin_row_was_already_evicted() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 3);
        // Row 0, the origin, goes; rows 1 and 2 still show the placement.
        let _ = evict(&mut buf, 1);
        assert_eq!(buf.placements().len(), 1);

        buf.reflow_to_width(7);

        assert!(buf.placements().is_empty(), "its origin cell cannot map");
        assert!(!buf.image_store().contains(id), "and nothing names it");
        buf.debug_assert_invariants();
    }

    #[test]
    fn reflow_keeps_kitty_data_without_placements() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        push_lines(&mut buf, 2);
        let kitty = make_image(1, 1);
        let kitty_id = kitty.id;
        buf.image_store_mut().insert_protocol_retained(kitty);

        buf.reflow_to_width(7);

        assert!(buf.image_store().contains(kitty_id));
    }

    #[test]
    fn erase_scrollback_removes_every_placement_and_frees_their_images() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let old = place_instance(&mut buf, ImageProtocol::Sixel, (1, 1), 1);
        push_lines(&mut buf, 8);
        let visible = place_instance(&mut buf, ImageProtocol::Sixel, (1, 1), 2);
        assert_eq!(buf.placements().len(), 2);

        buf.erase_scrollback();

        assert!(buf.placements().is_empty(), "ED 3 clears every placement");
        assert!(!buf.image_store().contains(old));
        assert!(!buf.image_store().contains(visible));
        buf.debug_assert_invariants();
    }

    #[test]
    fn scroll_up_on_the_alternate_screen_frees_an_image_whose_row_left() {
        let mut buf = Buffer::new(10, 3);
        buf.enter_fresh_alternate();
        buf.cursor.pos.y = 0;
        let id = place(&mut buf, ImageProtocol::Sixel, 1, 1);
        assert!(buf.image_store().contains(id));
        buf.cursor.pos.y = 0;

        buf.scroll_up();

        assert!(!buf.image_store().contains(id));
        assert!(buf.placements().is_empty());
        buf.debug_assert_invariants();
    }

    #[test]
    fn alternate_screen_height_shrink_evicts_images_through_the_same_path() {
        let mut buf = Buffer::new(10, 4);
        buf.enter_fresh_alternate();
        buf.cursor.pos.y = 0;
        let id = place(&mut buf, ImageProtocol::Sixel, 1, 1);
        assert!(buf.image_store().contains(id));

        let _ = buf.set_size(10, 2, 0);

        assert!(!buf.image_store().contains(id), "row 0 was drained");
        buf.debug_assert_invariants();
    }

    #[test]
    fn leaving_the_alternate_screen_restores_the_primary_placements() {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Sixel, 1, 2);
        assert_eq!(buf.placements().len(), 1);

        buf.enter_fresh_alternate();
        assert!(buf.image_store().is_empty(), "alt screen has its own store");
        assert!(buf.placements().is_empty());
        buf.switch_to_primary();

        assert!(buf.image_store().contains(id));
        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();
    }

    #[test]
    fn a_placement_with_no_room_does_not_leak_a_sixel() {
        let mut buf = Buffer::new(10, 3);
        buf.cursor.pos.x = 10; // past the last column: nothing fits
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 1);
        assert!(buf.placements().is_empty());
        assert!(
            !buf.image_store().contains(id),
            "nothing could ever free it"
        );
    }

    #[test]
    fn a_placement_with_no_room_keeps_kitty_data() {
        let mut buf = Buffer::new(10, 3);
        buf.cursor.pos.x = 10;
        let id = place(&mut buf, ImageProtocol::Kitty, 2, 1);
        assert!(buf.image_store().contains(id));
    }

    #[test]
    fn place_image_at_records_a_sixel_placement_at_the_origin_row() {
        let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
        ensure_rows(&mut buf, 6);
        let image = make_image(2, 3);
        let id = image.id;
        buf.image_store_mut().insert(image);

        buf.place_image_at(
            id,
            1,
            0,
            native_size(2, 3),
            ImageProtocol::Sixel,
            None,
            None,
            0,
            None,
            1,
            None,
        );

        assert_eq!(last_row_of(&buf, id), RowNumber::new(3));
        assert_eq!(buf.image_cell_count, 0, "no cell carries an image");
        buf.debug_assert_invariants();
    }

    // ── A sixel is freed with its last placement ────────────────────────

    #[test]
    fn clearing_an_image_by_id_removes_its_placements() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 2);

        buf.clear_image_placements_by_id(id);

        assert!(buf.placements().is_empty());
        assert_eq!(buf.image_cell_count, 0);
        buf.debug_assert_invariants();
    }

    #[test]
    fn overwriting_a_sixel_with_text_frees_its_image() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 1);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 0;

        buf.insert_text(&text("hi"));

        assert!(!buf.image_store().contains(id));
        assert!(buf.placements().is_empty());
        buf.debug_assert_invariants();
    }

    /// In-place animation: every frame is a new image placed over the last at
    /// the same spot, and nothing scrolls, so no row is ever evicted. The
    /// store must not accumulate the dead frames.
    #[test]
    fn in_place_sixel_replacement_keeps_the_store_bounded() {
        let mut buf = Buffer::new(10, 5).with_scrollback_limit(50);
        for frame in 0..60 {
            buf.cursor.pos.x = 0;
            buf.cursor.pos.y = 0;
            let _ = place_instance(&mut buf, ImageProtocol::Sixel, (2, 2), 100 + frame);
            assert_eq!(buf.image_store().len(), 1, "frame {frame}");
            assert_eq!(buf.placements().len(), 1, "frame {frame}");
        }
        buf.debug_assert_invariants();
    }

    /// The same animation next to a static image: the static one is untouched.
    #[test]
    fn in_place_replacement_beside_a_static_image_keeps_the_store_bounded() {
        let mut buf = Buffer::new(10, 8).with_scrollback_limit(50);
        buf.cursor.pos.x = 6;
        buf.cursor.pos.y = 5;
        let kitty = place_instance(&mut buf, ImageProtocol::Kitty, (2, 1), 1);
        buf.cursor.pos.x = 6;
        buf.cursor.pos.y = 2;
        let static_sixel = place_instance(&mut buf, ImageProtocol::Sixel, (2, 1), 2);

        for frame in 0..60 {
            buf.cursor.pos.x = 0;
            buf.cursor.pos.y = 0;
            let _ = place_instance(&mut buf, ImageProtocol::Sixel, (2, 2), 100 + frame);
            assert_eq!(buf.image_store().len(), 3, "frame {frame}");
        }
        assert!(buf.image_store().contains(kitty));
        assert!(buf.image_store().contains(static_sixel), "untouched");
        assert_eq!(buf.placements().len(), 3);
        buf.debug_assert_invariants();
    }

    /// A sixel or iTerm2 image is one unit: overwriting part of it deletes all
    /// of it, placement and data.
    #[test]
    fn a_partly_overwritten_sixel_is_deleted_whole() {
        let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
        let big = place_instance(&mut buf, ImageProtocol::Sixel, (4, 2), 1);
        assert_eq!(buf.placements().len(), 1);
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;

        let small = place_instance(&mut buf, ImageProtocol::Sixel, (2, 1), 2);

        assert!(buf.image_store().contains(small));
        assert!(
            !buf.image_store().contains(big),
            "overwritten in part: gone whole"
        );
        assert_eq!(buf.placements().len(), 1, "only the new placement is left");
        buf.debug_assert_invariants();
    }

    /// A kitty image removes nothing it lands on: the sixel placement it
    /// overlaps stays.
    #[test]
    fn a_kitty_image_over_part_of_a_sixel_leaves_the_sixel_placement() {
        let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
        let sixel = place_instance(&mut buf, ImageProtocol::Sixel, (4, 2), 10);
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 0;

        let kitty = place_instance(&mut buf, ImageProtocol::Kitty, (2, 1), 11);

        assert!(buf.image_store().contains(kitty));
        assert!(buf.image_store().contains(sixel), "not deleted");
        assert_eq!(buf.placements().len(), 2);
        buf.debug_assert_invariants();
    }

    // ── Sweeps, compression and resize interplay ────────────────────────

    #[test]
    fn a_sixel_swept_by_a_column_confined_scroll_is_freed_cleanly() {
        let mut buf = Buffer::new(10, 5).with_scrollback_limit(50);
        ensure_rows(&mut buf, 5);
        buf.cursor.pos.y = 1;
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 1);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 5);

        // The sweep deletes the whole image before the shift.
        buf.scroll_slice_down_confined(1, 4);

        assert!(buf.placements().is_empty());
        assert!(!buf.image_store().contains(id), "nothing left to keep it");
        buf.debug_assert_invariants();
    }

    #[test]
    fn a_sixel_placement_survives_compression_of_the_rows_around_it() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
        push_lines(&mut buf, 6);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 1);
        push_lines(&mut buf, 10);
        let last = last_row_of(&buf, id);

        let _ = buf.compact_idle_scrollback(usize::MAX);
        let compressed = buf.compress_idle_scrollback(usize::MAX);
        assert!(compressed > 0 && !buf.blocks.is_empty(), "rows compressed");
        assert_eq!(buf.placements().len(), 1);
        buf.debug_assert_invariants();

        // Reading the scrollback decompresses every block.
        let _ = buf.scrollback_as_tchars_and_tags(0);
        assert!(buf.blocks.is_empty());
        assert_eq!(last_row_of(&buf, id), last);
        buf.debug_assert_invariants();

        // Eviction still releases the image exactly when its row goes.
        let image_index = buf.rows.index_of(last).unwrap();
        let _ = evict(&mut buf, image_index);
        assert!(buf.image_store().contains(id));
        let _ = evict(&mut buf, 1);
        assert!(!buf.image_store().contains(id));
        buf.debug_assert_invariants();
    }

    #[test]
    fn resizing_the_saved_primary_screen_carries_the_placements() {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
        push_lines(&mut buf, 3);
        let id = place(&mut buf, ImageProtocol::Sixel, 2, 2);
        buf.enter_fresh_alternate();

        // Reflows the parked primary screen, renumbering its rows.
        let _ = buf.set_size(6, 4, 0);
        buf.switch_to_primary();

        let last = last_row_of(&buf, id);
        let index = buf.rows.index_of(last).expect("names a retained row");
        buf.debug_assert_invariants();

        // The image is released when, and only when, its last row is evicted.
        let _ = evict(&mut buf, index);
        assert!(buf.image_store().contains(id));
        let _ = evict(&mut buf, 1);
        assert!(!buf.image_store().contains(id));
    }
}
