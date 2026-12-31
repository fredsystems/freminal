//! The `gui_reply` target's decoder: the [`GuiReply`] an input describes.
//!
//! The input layout is documented in the target.

use std::sync::Arc;

use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_terminal_emulator::io::{
    GuiReply, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
    Osc99CloseTracking, WindowStateReport,
};

/// How many `GuiReply` variants the first input byte chooses between: the
/// number of arms of [`variant_index`].
pub const VARIANT_COUNT: u8 = 13;

/// The index `build_reply` gives each variant. The match has no wildcard, so a
/// new `GuiReply` variant stops the build until it is given an
/// index here and an arm in `build_reply`, and `VARIANT_COUNT` is raised.
#[must_use]
pub const fn variant_index(reply: &GuiReply) -> u8 {
    match reply {
        GuiReply::WindowState(_) => 0,
        GuiReply::WindowPosition { .. } => 1,
        GuiReply::WindowSizePixels { .. } => 2,
        GuiReply::ScreenSizePixels { .. } => 3,
        GuiReply::IconLabel(_) => 4,
        GuiReply::WindowTitle(_) => 5,
        GuiReply::Clipboard { .. } => 6,
        GuiReply::Osc99Activation { .. } => 7,
        GuiReply::Osc99Closed { .. } => 8,
        GuiReply::Osc99Alive { .. } => 9,
        GuiReply::KittyClipboardWrite { .. } => 10,
        GuiReply::KittyClipboardData { .. } => 11,
        GuiReply::KittyPasteEvent { .. } => 12,
    }
}

/// The byte that separates string pieces; never valid in UTF-8.
const PIECE_SEPARATOR: u8 = 0xFF;

/// A little-endian `u32` as a `usize`.
fn number(bytes: [u8; 4]) -> usize {
    usize::try_from(u32::from_le_bytes(bytes)).unwrap_or(usize::MAX)
}

/// Build the reply the input describes.
fn build_reply(variant: u8, x: usize, y: usize, pieces: &[&[u8]]) -> GuiReply {
    let text = |index: usize| -> String {
        String::from_utf8_lossy(pieces.get(index).copied().unwrap_or_default()).into_owned()
    };
    let optional = |index: usize| pieces.get(index).map(|_| text(index));
    match variant % VARIANT_COUNT {
        0 => GuiReply::WindowState(if x % 2 == 0 {
            WindowStateReport::Normal
        } else {
            WindowStateReport::Iconified
        }),
        1 => GuiReply::WindowPosition { x, y },
        2 => GuiReply::WindowSizePixels {
            height: x,
            width: y,
        },
        3 => GuiReply::ScreenSizePixels {
            height: x,
            width: y,
        },
        4 => GuiReply::IconLabel(text(0)),
        5 => GuiReply::WindowTitle(text(0)),
        6 => GuiReply::Clipboard {
            selection: text(0).into(),
            base64_payload: text(1),
            terminator: if x % 2 == 0 {
                OscTerminator::Bel
            } else {
                OscTerminator::St
            },
        },
        7 => GuiReply::Osc99Activation {
            id: optional(0),
            button: optional(1),
        },
        8 => GuiReply::Osc99Closed {
            id: optional(0),
            tracking: if x % 2 == 0 {
                Osc99CloseTracking::Tracked
            } else {
                Osc99CloseTracking::Untracked
            },
        },
        9 => GuiReply::Osc99Alive {
            request_id: optional(0),
            live_ids: (1..pieces.len()).map(text).collect(),
        },
        10 => GuiReply::KittyClipboardWrite {
            tag: pieces.first().and_then(|piece| RequestTag::sanitise(piece)),
            status: [
                KittyClipboardStatus::Done,
                KittyClipboardStatus::Einval,
                KittyClipboardStatus::Enosys,
                KittyClipboardStatus::Eperm,
                KittyClipboardStatus::Eio,
                KittyClipboardStatus::Efbig,
                KittyClipboardStatus::Ebusy,
            ][x % 7],
        },
        11 => GuiReply::KittyClipboardData {
            tag: pieces.first().and_then(|piece| RequestTag::sanitise(piece)),
            outcome: match x % 3 {
                0 => KittyClipboardReadOutcome::Types(
                    (1..pieces.len())
                        .map(|index| {
                            let bytes: &[u8] = pieces.get(index).copied().unwrap_or_default();
                            (text(index), Arc::from(bytes))
                        })
                        .collect(),
                ),
                1 => KittyClipboardReadOutcome::List((1..pieces.len()).map(text).collect()),
                _ => KittyClipboardReadOutcome::Error(KittyClipboardStatus::Enosys),
            },
        },
        _ => GuiReply::KittyPasteEvent {
            location: if x % 2 == 0 {
                ClipboardLocation::Clipboard
            } else {
                ClipboardLocation::Primary
            },
            listing: KittyMimeListing::new((0..pieces.len()).map(text).collect()),
        },
    }
}

/// What an input describes.
#[derive(Debug)]
pub struct Decoded {
    /// The byte that selected the variant.
    pub variant: u8,
    /// The reply to write.
    pub reply: GuiReply,
}

/// Decode `data`, or `None` when it is too short to describe a reply.
#[must_use]
pub fn decode(data: &[u8]) -> Option<Decoded> {
    let [variant, x0, x1, x2, x3, y0, y1, y2, y3, strings @ ..] = data else {
        return None;
    };
    let x = number([*x0, *x1, *x2, *x3]);
    let y = number([*y0, *y1, *y2, *y3]);
    let pieces: Vec<&[u8]> = strings.split(|&b| b == PIECE_SEPARATOR).collect();
    Some(Decoded {
        variant: *variant,
        reply: build_reply(*variant, x, y, &pieces),
    })
}

#[cfg(test)]
mod tests {
    use freminal_terminal_emulator::io::{GuiReply, KittyClipboardStatus};

    use super::{Decoded, VARIANT_COUNT, decode, variant_index};

    /// The start of a seed's name, and the variant such a seed is for.
    const NAMES: &[(&str, u8)] = &[
        ("window_state_", 0),
        ("window_position", 1),
        ("window_size_pixels", 2),
        ("screen_size_pixels", 3),
        ("icon_label_", 4),
        ("window_title_", 5),
        ("clipboard_", 6),
        ("osc99_activation_", 7),
        ("osc99_closed_", 8),
        ("osc99_alive_", 9),
        ("kitty_clipboard_write_", 10),
        ("kitty_clipboard_data_", 11),
        ("paste_event_", 12),
    ];

    /// The write seeds whose names give the status they answer with.
    const STATUSES: &[(&str, KittyClipboardStatus)] = &[
        ("done", KittyClipboardStatus::Done),
        ("einval", KittyClipboardStatus::Einval),
        ("enosys", KittyClipboardStatus::Enosys),
        ("eperm", KittyClipboardStatus::Eperm),
        ("eio", KittyClipboardStatus::Eio),
        ("efbig", KittyClipboardStatus::Efbig),
        ("ebusy", KittyClipboardStatus::Ebusy),
    ];

    #[test]
    fn every_seed_describes_the_reply_its_name_says() {
        let mut variants = Vec::new();
        for (name, bytes) in crate::corpus_files::seeds("gui_reply") {
            let decoded = decode(&bytes);
            assert!(decoded.is_some(), "{name} is too short to be read");
            let Some(Decoded { reply, .. }) = decoded else {
                continue;
            };
            let wanted = NAMES
                .iter()
                .find(|(prefix, _)| name.starts_with(prefix))
                .map(|(_, variant)| *variant);
            assert_eq!(Some(variant_index(&reply)), wanted, "{name}");
            variants.push(variant_index(&reply));

            let status = STATUSES
                .iter()
                .find(|(suffix, _)| name.strip_prefix("kitty_clipboard_write_") == Some(suffix));
            if let Some((_, wanted)) = status {
                assert!(
                    matches!(reply, GuiReply::KittyClipboardWrite { status, .. } if status == *wanted),
                    "{name}: {reply:?}"
                );
            }
        }
        for variant in 0..VARIANT_COUNT {
            assert!(variants.contains(&variant), "no seed for variant {variant}");
        }
    }
}
