// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reporting the placements a full placement store pushed out.
//!
//! The buffer evicts the oldest placements once a screen holds its cap and
//! hands back how many it evicted; the handlers that place images report it
//! here, so a program that floods the store leaves a trace in the log.

use freminal_buffer::placement_store::PlacementEvictions;

/// Log one `debug!` line for `evictions`, or nothing when it is empty.
///
/// The line carries the counts only: what was evicted is client-chosen (image
/// ids, placement ids), and the log does not repeat it.
pub(super) fn log_placement_evictions(evictions: PlacementEvictions) {
    if evictions.is_empty() {
        return;
    }
    tracing::debug!(
        "placement store at its cap: evicted {} placement(s), {} virtual placement(s), \
         {} cascaded child placement(s)",
        evictions.evicted,
        evictions.evicted_virtual,
        evictions.cascaded,
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_buffer::{
        image_store::{
            AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage,
        },
        placement_store::{
            MAX_PLACEMENTS_PER_SCREEN, MAX_VIRTUAL_PLACEMENTS_PER_SCREEN, PlacementInstance,
            PlacementKey, PlacementSize,
        },
    };
    use freminal_common::buffer_states::kitty_graphics::{
        ImageUsageHint, KittyAction, KittyControlData, KittyGraphicsCommand,
    };

    use super::*;
    use crate::{log_capture::capture, terminal_handler::TerminalHandler};

    /// An image id no other number in these tests resembles, so the log can be
    /// searched for it.
    const IMAGE_ID: u32 = 987_654;

    /// A handler whose buffer stores a 1x1 image under [`IMAGE_ID`] and holds
    /// `placements` real placements of it, one short of an eviction when that
    /// is the cap.
    fn handler_with_placements(placements: usize) -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        let buffer = handler.buffer_mut();
        buffer.image_store_mut().insert(InlineImage {
            id: u64::from(IMAGE_ID),
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
        for _ in 0..placements {
            let _ = buffer.place_image_at(
                u64::from(IMAGE_ID),
                0,
                0,
                PlacementSize {
                    cols: 1,
                    rows: 1,
                    mode: ImageSizeMode::ExplicitCells,
                },
                ImageProtocol::Kitty,
                None,
                None,
                0,
                None,
                PlacementInstance::new().get(),
                None,
            );
        }
        handler
    }

    /// The captured events this module's log line produced.
    fn eviction_events(events: &[crate::log_capture::Captured]) -> Vec<&String> {
        events
            .iter()
            .map(|(_, text)| text)
            .filter(|text| text.contains("placement store at its cap"))
            .collect()
    }

    fn put_command(unicode_placeholder: bool) -> KittyGraphicsCommand {
        KittyGraphicsCommand {
            control: KittyControlData {
                action: Some(KittyAction::Put),
                image_id: Some(IMAGE_ID),
                no_cursor_movement: true,
                unicode_placeholder,
                ..KittyControlData::default()
            },
            payload: Vec::new(),
        }
    }

    /// The text names neither the image nor any instance.
    fn assert_payload_free(text: &str) {
        assert!(!text.contains(&IMAGE_ID.to_string()), "{text}");
        assert!(!text.contains("instance"), "{text}");
        assert!(!text.contains("image_id"), "{text}");
    }

    #[test]
    fn a_kitty_put_that_evicts_logs_the_counts_once_and_names_nothing() {
        let mut handler = handler_with_placements(MAX_PLACEMENTS_PER_SCREEN);

        let events = capture(|| handler.handle_kitty_graphics(put_command(false)));

        let lines = eviction_events(&events);
        assert_eq!(lines.len(), 1, "{events:?}");
        assert!(
            lines[0].contains("evicted 1 placement(s), 0 virtual"),
            "{}",
            lines[0]
        );
        assert_payload_free(lines[0]);
    }

    #[test]
    fn a_kitty_put_below_the_cap_logs_no_eviction() {
        let mut handler = handler_with_placements(MAX_PLACEMENTS_PER_SCREEN - 1);

        let events = capture(|| handler.handle_kitty_graphics(put_command(false)));

        assert!(eviction_events(&events).is_empty(), "{events:?}");
    }

    #[test]
    fn a_virtual_kitty_put_that_evicts_logs_the_counts_once_and_names_nothing() {
        let mut handler = handler_with_placements(0);
        for _ in 0..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            let _ = handler.buffer_mut().register_virtual_placement(
                PlacementKey {
                    image_id: u64::from(IMAGE_ID),
                    placement_id: 0,
                },
                PlacementSize {
                    cols: 1,
                    rows: 1,
                    mode: ImageSizeMode::ExplicitCells,
                },
                0,
            );
        }

        let events = capture(|| handler.handle_kitty_graphics(put_command(true)));

        let lines = eviction_events(&events);
        assert_eq!(lines.len(), 1, "{events:?}");
        assert!(
            lines[0].contains("0 placement(s), 1 virtual"),
            "{}",
            lines[0]
        );
        assert_payload_free(lines[0]);
    }

    #[test]
    fn a_sixel_image_that_evicts_logs_the_counts_once() {
        let mut handler = handler_with_placements(MAX_PLACEMENTS_PER_SCREEN);

        let events =
            capture(|| handler.handle_device_control_string(b"P0;0;0q#1;2;100;0;0#1~\x1b\\"));

        let lines = eviction_events(&events);
        assert_eq!(lines.len(), 1, "{events:?}");
        assert!(
            lines[0].contains("evicted 1 placement(s), 0 virtual"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn a_non_empty_summary_is_logged_once_with_counts_only() {
        let events = capture(|| {
            log_placement_evictions(PlacementEvictions {
                evicted: 3,
                evicted_virtual: 2,
                cascaded: 1,
            });
        });

        assert_eq!(events.len(), 1, "{events:?}");
        let (level, text) = &events[0];
        assert_eq!(*level, tracing::Level::DEBUG);
        assert!(text.contains("evicted 3 placement(s)"), "{text}");
        assert!(text.contains("2 virtual placement(s)"), "{text}");
        assert!(text.contains("1 cascaded child placement(s)"), "{text}");
    }

    #[test]
    fn an_empty_summary_logs_nothing() {
        let events = capture(|| log_placement_evictions(PlacementEvictions::default()));
        assert!(events.is_empty(), "{events:?}");
    }
}
