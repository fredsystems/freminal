// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Sixel graphics protocol handler for [`TerminalHandler`].
//!
//! This module implements DCS Sixel sequence detection and decoding:
//!
//! - [`TerminalHandler::is_sixel_sequence`] — detect whether a DCS payload is a
//!   Sixel stream (format: `<digits;semicolons>q<data>`)
//! - [`TerminalHandler::handle_sixel`] — decode and place a Sixel image in the
//!   terminal buffer, respecting DECSDM display vs. scrolling mode

use conv2::ValueFrom;
use freminal_common::buffer_states::{
    modes::decsdm::Decsdm, modes::private_color_registers::PrivateColorRegisters,
};

use freminal_buffer::buffer::{ImagePlacementMode, PlaceImageRequest, PlacementCursor};
use freminal_buffer::image_store::{
    ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage, next_image_id,
    next_placement_instance_id,
};
use freminal_buffer::placement_store::{MAX_PLACEMENT_EXTENT, PlacementSize};
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

use super::TerminalHandler;
use super::placement_evictions::log_placement_evictions;

impl TerminalHandler {
    /// Check whether a DCS inner payload is a Sixel sequence.
    ///
    /// The format is `<optional digits and semicolons>q<sixel data>`.
    /// This returns `true` when the data up to the first `q` consists only
    /// of digits and semicolons (the P1;P2;P3 parameters).
    pub(super) fn is_sixel_sequence(inner: &[u8]) -> bool {
        let Some(q_pos) = inner.iter().position(|&b| b == b'q') else {
            return false;
        };
        // Everything before `q` must be digits or semicolons (DCS params).
        inner[..q_pos]
            .iter()
            .all(|&b| b.is_ascii_digit() || b == b';')
    }

    /// Handle a Sixel graphics DCS sequence.
    ///
    /// `inner` is the stripped DCS payload: `<P1;P2;P3>q<sixel-data>`.
    pub(super) fn handle_sixel(&mut self, inner: &[u8]) {
        use freminal_common::buffer_states::sixel::{
            default_sixel_palette, parse_sixel, parse_sixel_with_shared_palette,
        };

        let sixel_image = if self.private_color_registers == PrivateColorRegisters::Private {
            // Private mode (default): each image gets the default palette.
            let Some(img) = parse_sixel(inner) else {
                tracing::warn!("Sixel: failed to decode image from DCS payload");
                return;
            };
            img
        } else {
            // Shared mode: use and update the persistent palette.
            let palette = self
                .sixel_shared_palette
                .as_deref()
                .copied()
                .unwrap_or(default_sixel_palette());
            let (maybe_img, updated_palette) = parse_sixel_with_shared_palette(inner, palette);
            self.sixel_shared_palette = Some(Box::new(updated_palette));
            let Some(img) = maybe_img else {
                tracing::warn!("Sixel (shared palette): failed to decode image from DCS payload");
                return;
            };
            img
        };

        if sixel_image.width == 0 || sixel_image.height == 0 {
            tracing::warn!("Sixel: decoded image has zero dimensions");
            return;
        }

        // The display size in cells, from the image's own pixel size and the
        // actual cell pixel dimensions. It is not held to the terminal: the
        // image is drawn at its pixel size, so an image taller or wider than
        // the screen keeps its whole extent and is clipped when drawn. The
        // sixel pixel limit keeps it within `MAX_PLACEMENT_EXTENT`; the cap is
        // applied all the same.
        let extent = |pixels: u32, cell_pixels: u32| {
            usize::value_from(pixels.div_ceil(cell_pixels.max(1)))
                .unwrap_or(0)
                .min(usize::value_from(MAX_PLACEMENT_EXTENT).unwrap_or(usize::MAX))
                .max(1)
        };
        let display_cols = extent(sixel_image.width, self.cell_pixel_width);
        let display_rows = extent(sixel_image.height, self.cell_pixel_height);

        let image_id = next_image_id();

        let inline_image = InlineImage {
            id: image_id,
            pixels: std::sync::Arc::from(sixel_image.pixels),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: sixel_image.width,
            height_px: sixel_image.height,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: freminal_buffer::image_store::AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };

        // Sixel has no placement-id concept and no `X=`/`Y=` sub-cell
        // control key — mint a fresh placement-instance id
        // so this placement never merges with an unrelated one, and pass
        // `None` sub-cell offset (kitty-only).
        let placement_instance = next_placement_instance_id();

        // With sixel scrolling off (DECSDM, ?80 h) the image is drawn at the
        // top-left of the screen, clipped, with no scroll and no cursor move,
        // as xterm does (`graphics_sixel.c:395-405`).
        let mode = if self.sixel_display_mode == Decsdm::DisplayMode {
            ImagePlacementMode::FixedOrigin
        } else {
            ImagePlacementMode::Inline
        };
        let placed = self.buffer.place_image_with_cursor(
            inline_image,
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance,
                subcell_offset: None,
                mode,
                // Sixel has no display-size argument (unlike kitty `c=`/`r=`
                // or iTerm2 explicit width/height): the display grid is
                // always derived from the decoded image's native pixel size,
                // so the mode is unconditionally `NativePixels`.
                size: PlacementSize {
                    cols: u32::value_from(display_cols).unwrap_or(u32::MAX),
                    rows: u32::value_from(display_rows).unwrap_or(u32::MAX),
                    mode: ImageSizeMode::NativePixels,
                },
            },
            // Column 0 of the row below the image, as sixel defines it; the
            // fixed-origin mode never moves the cursor.
            PlacementCursor::BelowImage,
        );
        log_placement_evictions(placed.evictions);
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::pty_write::PtyWrite;

    use super::TerminalHandler;

    // -----------------------------------------------------------------------
    // Sixel integration tests
    // -----------------------------------------------------------------------

    /// The retained row index and column the only placement is anchored at,
    /// or `None` for the index when its row is not retained.
    fn anchor_of_only_placement(handler: &TerminalHandler) -> (Option<usize>, u32) {
        use freminal_buffer::placement_store::PlacementAnchor;

        let placement = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the sixel image is placed");
        let PlacementAnchor::Absolute {
            origin_row,
            origin_col,
        } = placement.anchor
        else {
            panic!("a sixel placement is absolutely anchored");
        };
        (handler.buffer().row_index_of(origin_row), origin_col)
    }

    /// Build a DCS Sixel payload with `P` prefix and `ESC \` suffix.
    /// `params` is the "P1;P2;P3" part (may be empty), `sixel_body` is
    /// everything after the `q` introducer.
    fn build_sixel_dcs(params: &[u8], sixel_body: &[u8]) -> Vec<u8> {
        // Format: P <params> q <sixel_body> ESC '\'
        let mut v = vec![b'P'];
        v.extend_from_slice(params);
        v.push(b'q');
        v.extend_from_slice(sixel_body);
        v.extend_from_slice(b"\x1b\\");
        v
    }

    #[test]
    fn sixel_image_always_uses_native_pixels_size_mode() {
        use freminal_buffer::image_store::ImageSizeMode;

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        let sixel_body = b"#1;2;100;0;0#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        let placement = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the sixel image is placed");
        assert_eq!(
            placement.size.mode,
            ImageSizeMode::NativePixels,
            "Sixel has no display-size argument, so it must always be NativePixels"
        );
    }

    #[test]
    fn sixel_image_pixels_are_rgba() {
        use freminal_buffer::image_store::ImagePixelFormat;

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        let dcs = build_sixel_dcs(b"0;0;0", b"#1;2;100;0;0#1~");
        handler.handle_device_control_string(&dcs);

        let (_, img) = handler
            .buffer()
            .image_store()
            .iter()
            .next()
            .expect("image store should contain an image");
        assert_eq!(img.pixel_format, ImagePixelFormat::Rgba8);
        assert_eq!(img.pixels.len(), img.frame_byte_len());
    }

    #[test]
    fn sixel_simple_red_pixel_places_image() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Define color 1 as red (RGB 100,0,0) and paint one sixel column.
        // '#1;2;100;0;0' defines color 1, '#1' selects it, '~' = 0x7E = 0b111111
        // encodes 6 pixels all set (1 column x 6 rows of red).
        let sixel_body = b"#1;2;100;0;0#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        assert_eq!(
            handler.buffer().placements().len(),
            1,
            "Sixel DCS should place the image in the buffer"
        );
    }

    #[test]
    fn sixel_image_id_lies_above_the_kitty_client_id_range() {
        use freminal_buffer::image_store::FIRST_AUTO_IMAGE_ID;

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        let dcs = build_sixel_dcs(b"0;0;0", b"#1;2;100;0;0#1~");
        handler.handle_device_control_string(&dcs);

        let (&id, _) = handler
            .buffer()
            .image_store()
            .iter()
            .next()
            .expect("image store should contain an image");
        assert!(id >= FIRST_AUTO_IMAGE_ID, "sixel image id {id} is too low");
    }

    #[test]
    fn kitty_transmit_of_id_one_leaves_a_sixel_image_intact() {
        use freminal_common::buffer_states::kitty_graphics::{
            KittyAction, KittyControlData, KittyFormat, KittyGraphicsCommand,
        };

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        let dcs = build_sixel_dcs(b"0;0;0", b"#1;2;100;0;0#1~");
        handler.handle_device_control_string(&dcs);
        let (&sixel_id, _) = handler
            .buffer()
            .image_store()
            .iter()
            .next()
            .expect("image store should contain an image");

        handler.handle_kitty_graphics(KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Transmit),
                format: Some(KittyFormat::Rgba),
                src_width: Some(1),
                src_height: Some(1),
                image_id: Some(1),
                ..KittyControlData::default()
            },
            payload: vec![1, 2, 3, 255],
        });

        let store = handler.buffer().image_store();
        assert!(store.contains(sixel_id), "the sixel image must survive");
        assert!(store.contains(1), "the kitty image is a separate entry");
        assert_eq!(store.len(), 2);
        assert_eq!(
            handler.buffer().placements().len(),
            1,
            "the sixel placement is untouched"
        );
    }

    #[test]
    fn sixel_image_stored_in_image_store() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        let initial_len = handler.buffer().image_store().len();

        let sixel_body = b"#1;2;100;0;0#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        assert_eq!(
            handler.buffer().image_store().len(),
            initial_len + 1,
            "Image store should contain one more image after Sixel"
        );
    }

    #[test]
    fn sixel_empty_body_no_image() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Just the `q` introducer with no sixel data at all → zero-dimension image.
        let dcs = build_sixel_dcs(b"", b"");
        handler.handle_device_control_string(&dcs);

        assert!(
            handler.buffer().placements().is_empty(),
            "Empty Sixel body should not produce a placement"
        );
    }

    #[test]
    fn sixel_with_repeat_expands_width() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Color 0 = red, then repeat '~' 16 times → 16 columns, 6 rows.
        // At 8 px/col that is 2 cells wide; at 16 px/row that is 1 cell tall.
        let sixel_body = b"#0;2;100;0;0#0!16~";
        let dcs = build_sixel_dcs(b"", sixel_body);
        handler.handle_device_control_string(&dcs);

        assert_eq!(
            handler.buffer().placements().len(),
            1,
            "Sixel with repeat operator should place the image"
        );

        // The image should be 16 px wide, 6 px tall.
        // Find it via the image store iterator (there should be exactly one).
        let store = handler.buffer().image_store();
        let (_, img) = store
            .iter()
            .next()
            .expect("image store should contain an image");
        assert_eq!(img.width_px, 16, "Image width should be 16 pixels");
        assert_eq!(img.height_px, 6, "Image height should be 6 pixels");
    }

    #[test]
    fn sixel_multicolor_two_bands() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Define red and blue. Paint one column of red, newline, one column of blue.
        // Total: 1 px wide, 12 px tall (2 bands of 6).
        let sixel_body = b"#1;2;100;0;0#2;2;0;0;100#1~-#2~";
        let dcs = build_sixel_dcs(b"", sixel_body);
        handler.handle_device_control_string(&dcs);

        let store = handler.buffer().image_store();
        let (_, img) = store
            .iter()
            .next()
            .expect("image store should contain an image");
        assert_eq!(img.width_px, 1, "Image width should be 1 pixel");
        assert_eq!(
            img.height_px, 12,
            "Image height should be 12 pixels (2 bands)"
        );
    }

    #[test]
    fn sixel_with_raster_attributes() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Raster attributes: "1;1;8;12" = aspect 1:1, declared 8 wide x 12 tall.
        // Then paint 2 bands of 8 columns each.
        let sixel_body = b"\"1;1;8;12#1;2;0;100;0#1!8~-#1!8~";
        let dcs = build_sixel_dcs(b"", sixel_body);
        handler.handle_device_control_string(&dcs);

        let store = handler.buffer().image_store();
        let (_, img) = store
            .iter()
            .next()
            .expect("image store should contain an image");
        assert_eq!(img.width_px, 8, "Raster-declared width should be 8 pixels");
        assert_eq!(
            img.height_px, 12,
            "Raster-declared height should be 12 pixels"
        );
    }

    #[test]
    fn sixel_transparent_background() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // P2=1 means transparent background.
        // Paint only the top pixel of a single column (bit 0 set = '?' + 1 = '@').
        // The remaining 5 pixels in the column should be transparent (alpha=0).
        let sixel_body = b"#1;2;100;0;0#1@";
        let dcs = build_sixel_dcs(b"0;1;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        let store = handler.buffer().image_store();
        let (_, img) = store
            .iter()
            .next()
            .expect("image store should contain an image");

        // 1 pixel wide, 6 pixels tall → 6 * 4 = 24 bytes RGBA.
        assert_eq!(img.pixels.len(), 24);

        // First pixel (row 0): red, fully opaque — '@' = 0x40 - 0x3F = 1 = bit 0 set.
        assert_eq!(img.pixels[0], 255, "R channel of top pixel");
        assert_eq!(img.pixels[1], 0, "G channel of top pixel");
        assert_eq!(img.pixels[2], 0, "B channel of top pixel");
        assert_eq!(img.pixels[3], 255, "A channel of top pixel (opaque)");

        // Second pixel (row 1): transparent — bit 1 not set.
        assert_eq!(img.pixels[7], 0, "A channel of second pixel (transparent)");
    }

    #[test]
    fn sixel_carriage_return_overlays_same_band() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Paint red in column 0, then CR ('$'), then paint blue in column 0.
        // Blue should overwrite red in the overlapping pixels.
        // '~' = all 6 bits set.
        let sixel_body = b"#1;2;100;0;0#1~$#2;2;0;0;100#2~";
        let dcs = build_sixel_dcs(b"0;1;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        let store = handler.buffer().image_store();
        let (_, img) = store
            .iter()
            .next()
            .expect("image store should contain an image");

        // Column 0, all 6 pixels should be blue (last writer wins).
        // First pixel: RGBA at offset 0..4.
        assert_eq!(img.pixels[0], 0, "R of overwritten pixel");
        assert_eq!(img.pixels[1], 0, "G of overwritten pixel");
        assert_eq!(img.pixels[2], 255, "B of overwritten pixel");
        assert_eq!(
            img.pixels[3], 255,
            "A of overwritten pixel (opaque, set by blue)"
        );
    }

    #[test]
    fn is_sixel_sequence_detection() {
        // Valid sixel sequences.
        assert!(
            TerminalHandler::is_sixel_sequence(b"q~"),
            "bare 'q' + data is sixel"
        );
        assert!(
            TerminalHandler::is_sixel_sequence(b"0;0;0q~"),
            "params before q is sixel"
        );
        assert!(
            TerminalHandler::is_sixel_sequence(b"0q"),
            "single param before q is sixel"
        );

        // Not sixel.
        assert!(
            !TerminalHandler::is_sixel_sequence(b"$qm"),
            "DECRQSS ($q) is not sixel"
        );
        assert!(
            !TerminalHandler::is_sixel_sequence(b"+qHEX"),
            "XTGETTCAP (+q) is not sixel"
        );
        assert!(
            !TerminalHandler::is_sixel_sequence(b"no_q_here"),
            "no q at all is not sixel"
        );
        assert!(
            !TerminalHandler::is_sixel_sequence(b"abcq~"),
            "letters before q is not sixel"
        );
    }

    // -----------------------------------------------------------------------
    // DECSDM (?80) — Sixel Display Mode behavior tests
    // -----------------------------------------------------------------------

    /// The placement's `(cols, rows)` after `body` is drawn on an 80x24
    /// terminal of 8x16 px cells.
    fn sixel_extent(body: &[u8]) -> (u32, u32) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_device_control_string(&build_sixel_dcs(b"0;0;0", body));
        let size = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the sixel image is placed")
            .size;
        (size.cols, size.rows)
    }

    #[test]
    fn a_sixel_image_taller_than_the_terminal_keeps_its_rows() {
        // 70 bands of 6 px are 420 px: 27 rows of 16 px on a 24-row terminal.
        let mut body = b"#1;2;100;0;0".to_vec();
        for _ in 0..70 {
            body.extend_from_slice(b"#1~-");
        }
        assert_eq!(sixel_extent(&body), (1, 27));
    }

    #[test]
    fn a_sixel_image_wider_than_the_terminal_keeps_its_columns() {
        // 700 px wide: 88 columns of 8 px on an 80-column terminal.
        assert_eq!(sixel_extent(b"#1;2;100;0;0#1!700~"), (88, 1));
    }

    #[test]
    fn sixel_scrolling_mode_cursor_advances() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Move cursor to a non-zero column so we can detect the x→0 reset.
        handler.handle_data(b"Hello");
        let cursor_before = handler.buffer.cursor().pos;
        assert_eq!(
            cursor_before.x, 5,
            "cursor should be at col 5 after 'Hello'"
        );

        // Build a multi-band sixel (3 bands = 18px > 16px cell height = 2 cell rows).
        // Each `-` advances to the next sixel band (6 pixels down).
        // Default cell_pixel_height=16, so 18px → display_rows=2.
        let sixel_body = b"#1;2;100;0;0#1~-#1~-#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        // The placement covers the image's native footprint: 1 column (8 px
        // wide at most) and 2 rows (18 px tall).
        let size = handler
            .buffer()
            .placements()
            .iter()
            .next()
            .expect("the sixel image is placed")
            .size;
        assert_eq!((size.cols, size.rows), (1, 2));

        let cursor_after = handler.buffer.cursor().pos;
        // In scrolling mode, cursor moves below the image and x resets to 0.
        assert!(
            cursor_after.y > cursor_before.y,
            "Scrolling mode: cursor row should advance past sixel image, \
             before=({},{}) after=({},{})",
            cursor_before.x,
            cursor_before.y,
            cursor_after.x,
            cursor_after.y
        );
        assert_eq!(
            cursor_after.x, 0,
            "Scrolling mode: cursor column should reset to 0 after sixel"
        );
    }

    #[test]
    fn sixel_display_mode_cursor_does_not_advance() {
        use freminal_common::buffer_states::{
            mode::{Mode, SetMode},
            modes::decsdm::Decsdm,
            terminal_output::TerminalOutput,
        };

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Enable DECSDM display mode.
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decsdm(Decsdm::new(
            &SetMode::DecSet,
        )))]);

        // Move cursor to a non-zero position.
        handler.handle_data(b"Hello");
        let cursor_before = handler.buffer.cursor().pos;
        assert_eq!(
            cursor_before.x, 5,
            "cursor should be at col 5 after 'Hello'"
        );

        // Build a multi-band sixel (3 bands = 18px > 16px cell height = 2 cell rows).
        let sixel_body = b"#1;2;100;0;0#1~-#1~-#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        // xterm (`graphics_sixel.c:395-405`): the text cursor does not move,
        // and the image is anchored at the top-left of the screen rather than
        // at the cursor.
        let cursor_after = handler.buffer.cursor().pos;
        assert_eq!(
            cursor_before, cursor_after,
            "Display mode: cursor should NOT advance past sixel image, \
             before=({},{}) after=({},{})",
            cursor_before.x, cursor_before.y, cursor_after.x, cursor_after.y
        );
        let top = handler.buffer().rows().len().saturating_sub(24);
        assert_eq!(
            anchor_of_only_placement(&handler),
            (Some(top), 0),
            "image anchored at screen row 0, column 0"
        );
    }

    /// At scrollback capacity DECSDM still draws at the screen origin: nothing
    /// scrolls, so no row is evicted and the cursor stays where it was.
    #[test]
    fn sixel_display_mode_at_scrollback_capacity_does_not_scroll() {
        use freminal_common::buffer_states::{
            mode::{Mode, SetMode},
            modes::decsdm::Decsdm,
            terminal_output::TerminalOutput,
        };

        let mut handler = TerminalHandler::new(80, 4).with_scrollback_limit(4);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.process_outputs(&[TerminalOutput::Mode(Mode::Decsdm(Decsdm::new(
            &SetMode::DecSet,
        )))]);

        for _ in 0..20 {
            handler.handle_data(b"pad");
            handler.handle_newline();
            handler.handle_carriage_return();
        }
        handler.handle_data(b"ab");
        let base_before = handler.buffer().row_base();
        let rows_before = handler.buffer().rows().len();
        let cursor_before = handler.buffer().cursor().pos;

        // 3 bands = 18px = 2 cell rows.
        let sixel_body = b"#1;2;100;0;0#1~-#1~-#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        assert_eq!(handler.buffer().row_base(), base_before, "nothing evicted");
        assert_eq!(handler.buffer().rows().len(), rows_before, "nothing pushed");
        assert_eq!(handler.buffer().cursor().pos, cursor_before);
        let top = handler.buffer().rows().len() - 4;
        assert_eq!(
            anchor_of_only_placement(&handler),
            (Some(top), 0),
            "image anchored at the top-left of the screen"
        );
    }

    // -----------------------------------------------------------------------
    // Shared palette mode (?1070 reset) — exercises the shared-palette code path
    // -----------------------------------------------------------------------

    #[test]
    fn sixel_shared_palette_mode_places_image() {
        use freminal_common::buffer_states::{
            mode::{Mode, SetMode},
            modes::private_color_registers::PrivateColorRegisters,
            terminal_output::TerminalOutput,
        };

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Switch to shared color register mode (CSI ? 1070 l → DecRst)
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::new(&SetMode::DecRst),
        ))]);

        let initial_len = handler.buffer().image_store().len();

        // Paint a simple red image in shared palette mode
        let sixel_body = b"#1;2;100;0;0#1~";
        let dcs = build_sixel_dcs(b"0;0;0", sixel_body);
        handler.handle_device_control_string(&dcs);

        assert_eq!(
            handler.buffer().image_store().len(),
            initial_len + 1,
            "Sixel (shared palette) should place an image in the image store"
        );
        assert_eq!(
            handler.buffer().placements().len(),
            1,
            "Sixel (shared palette) should place the image"
        );
    }

    #[test]
    fn sixel_shared_palette_persists_across_images() {
        use freminal_common::buffer_states::{
            mode::{Mode, SetMode},
            modes::private_color_registers::PrivateColorRegisters,
            terminal_output::TerminalOutput,
        };

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Enable shared palette mode
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::new(&SetMode::DecRst),
        ))]);

        let initial_len = handler.buffer().image_store().len();

        // First image: defines color 5 as green and paints it
        let sixel_body1 = b"#5;2;0;100;0#5~";
        let dcs1 = build_sixel_dcs(b"", sixel_body1);
        handler.handle_device_control_string(&dcs1);

        // Second image: uses color 5 without redefining it (relies on shared palette)
        let sixel_body2 = b"#5~";
        let dcs2 = build_sixel_dcs(b"", sixel_body2);
        handler.handle_device_control_string(&dcs2);

        // Both images should have been stored
        assert_eq!(
            handler.buffer().image_store().len(),
            initial_len + 2,
            "Two images should be stored in shared palette mode"
        );
    }

    #[test]
    fn sixel_shared_palette_empty_body_no_image() {
        use freminal_common::buffer_states::{
            mode::{Mode, SetMode},
            modes::private_color_registers::PrivateColorRegisters,
            terminal_output::TerminalOutput,
        };

        let mut handler = TerminalHandler::new(80, 24);
        let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        // Enable shared palette mode
        handler.process_outputs(&[TerminalOutput::Mode(Mode::PrivateColorRegisters(
            PrivateColorRegisters::new(&SetMode::DecRst),
        ))]);

        // Empty sixel body → zero-dimension image → no cells placed
        let dcs = build_sixel_dcs(b"", b"");
        handler.handle_device_control_string(&dcs);

        assert!(
            handler.buffer().placements().is_empty(),
            "Empty Sixel body (shared palette) should not produce a placement"
        );
    }
}
