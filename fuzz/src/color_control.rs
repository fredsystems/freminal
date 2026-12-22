//! The OSC 21 reply oracle of `terminal_state`: what must hold of every
//! kitty colour-control reply the emulator writes back.
//!
//! A reply is `OSC 21 ; key=value ; ... ST`, built from colours the emulator
//! formats itself and from unknown key names a program chose. The key names
//! reach the reply only as unpadded base64, so a program cannot put a control
//! byte or a separator into its own reply. [`check_color_control_reply`] is
//! pure: it names the first rule a reply breaks and holds none of the bytes.

use crate::reply_body;

/// The seven dynamic-colour key names `OSC 21` replies use.
const SLOT_NAMES: [&str; 7] = [
    "foreground",
    "background",
    "selection_background",
    "selection_foreground",
    "cursor",
    "cursor_text",
    "visual_bell",
];

/// The key of a field that echoes a key the emulator did not recognise.
const UNKNOWN_KEY: &str = "unknown";

/// Which rule an OSC 21 reply broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorControlViolation {
    /// The reply is not one framed OSC sequence.
    Unframed,
    /// A byte outside printable ASCII (`0x20..=0x7e`) in the body.
    NotPrintableAscii {
        /// Offset in the body.
        offset: usize,
    },
    /// A field with no `=`.
    FieldWithoutEquals {
        /// Index of the field after `21`, counting from 0.
        field: usize,
    },
    /// A key that is not a slot name, a palette index or `unknown`.
    BadKey {
        /// Index of the field.
        field: usize,
    },
    /// A value that is not allowed for its key.
    BadValue {
        /// Index of the field.
        field: usize,
    },
}

/// Whether a reply is an OSC 21 reply, which is the reply the oracle checks.
///
/// The introducer must be OSC (`ESC ]` or the 8-bit `0x9D`): a cursor position
/// report on row 21 is `CSI 21 ; col R`, whose body also starts with `21;`.
#[must_use]
pub fn is_color_control_reply(reply: &[u8]) -> bool {
    let is_osc = reply.starts_with(b"\x1b]") || reply.starts_with(&[0x9d]);
    is_osc && reply_body(reply).is_ok_and(|(_, body)| body.starts_with(b"21;"))
}

/// A palette index key: decimal `0..=255`, no sign, no leading zero.
fn is_palette_index(key: &str) -> bool {
    !key.is_empty()
        && key.bytes().all(|byte| byte.is_ascii_digit())
        && (key == "0" || !key.starts_with('0'))
        && key.parse::<u8>().is_ok()
}

/// A colour value: empty, or `rgb:` and three 2-digit lowercase hex groups.
fn is_color_value(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let Some(groups) = value.strip_prefix("rgb:") else {
        return false;
    };
    let mut count = 0usize;
    for group in groups.split('/') {
        count += 1;
        if group.len() != 2
            || !group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return false;
        }
    }
    count == 3
}

/// An unpadded base64 value: non-empty, `[A-Za-z0-9+/]` only.
fn is_unpadded_base64(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

/// Check one reply whose body starts with `21;`.
///
/// The body is printable ASCII. Every `;`-separated field after `21` is
/// `key=value`: the key is one of the seven slot names or a palette index
/// (colour values), or `unknown` (a non-empty unpadded base64 value).
///
/// # Errors
///
/// The first rule broken, as a [`ColorControlViolation`].
pub fn check_color_control_reply(reply: &[u8]) -> Result<(), ColorControlViolation> {
    let (_, body) = reply_body(reply).map_err(|_| ColorControlViolation::Unframed)?;
    if let Some(offset) = body.iter().position(|byte| !(0x20..=0x7e).contains(byte)) {
        return Err(ColorControlViolation::NotPrintableAscii { offset });
    }
    let text = std::str::from_utf8(body).map_err(|_| ColorControlViolation::Unframed)?;
    let Some(fields) = text.strip_prefix("21;") else {
        return Err(ColorControlViolation::Unframed);
    };
    for (field, text) in fields.split(';').enumerate() {
        let Some((key, value)) = text.split_once('=') else {
            return Err(ColorControlViolation::FieldWithoutEquals { field });
        };
        let value_ok = if key == UNKNOWN_KEY {
            is_unpadded_base64(value)
        } else if SLOT_NAMES.contains(&key) || is_palette_index(key) {
            is_color_value(value)
        } else {
            return Err(ColorControlViolation::BadKey { field });
        };
        if !value_ok {
            return Err(ColorControlViolation::BadValue { field });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_replies_are_accepted_in_both_framings() {
        let accepted: [&[u8]; 8] = [
            b"\x1b]21;foreground=rgb:ff/00/00\x1b\\",
            b"\x9d21;foreground=rgb:ff/00/00\x9c",
            b"\x1b]21;cursor_text=;visual_bell=\x1b\\",
            b"\x1b]21;0=rgb:00/00/00;255=rgb:ab/cd/ef\x1b\\",
            b"\x1b]21;unknown=bm9uc2Vuc2U;background=rgb:00/00/ff\x1b\\",
            b"\x1b]21;unknown=a+/Z\x07",
            b"\x1b]21;selection_background=rgb:01/02/03;selection_foreground=\x1b\\",
            b"\x1b]21;cursor=rgb:0a/b0/5c\x1b\\",
        ];
        for reply in accepted {
            assert!(is_color_control_reply(reply), "{reply:?}");
            assert_eq!(check_color_control_reply(reply), Ok(()), "{reply:?}");
        }
    }

    #[test]
    fn only_osc_21_replies_are_selected() {
        assert!(!is_color_control_reply(b"\x1b]11;rgb:0000/0000/0000\x1b\\"));
        assert!(!is_color_control_reply(b"\x1b]210;x\x1b\\"));
        assert!(!is_color_control_reply(b"\x1b[0n"));
        // A cursor position report on row 21 has a body that starts `21;` too.
        assert!(!is_color_control_reply(b"\x1b[21;12R"));
        assert!(!is_color_control_reply(b"\x9b21;12R"));
        assert!(!is_color_control_reply(b""));
    }

    #[test]
    fn a_non_printable_byte_is_rejected_with_its_offset() {
        assert_eq!(
            check_color_control_reply("\x1b]21;unknown=a\u{e9}\x1b\\".as_bytes()),
            Err(ColorControlViolation::NotPrintableAscii { offset: 12 })
        );
        assert_eq!(
            check_color_control_reply(b"\x1b]21;cursor=\x7f\x1b\\"),
            Err(ColorControlViolation::NotPrintableAscii { offset: 10 }),
        );
    }

    #[test]
    fn a_field_without_equals_is_rejected() {
        assert_eq!(
            check_color_control_reply(b"\x1b]21;foreground=;cursor\x1b\\"),
            Err(ColorControlViolation::FieldWithoutEquals { field: 1 })
        );
        assert_eq!(
            check_color_control_reply(b"\x1b]21;\x1b\\"),
            Err(ColorControlViolation::FieldWithoutEquals { field: 0 })
        );
    }

    #[test]
    fn bad_keys_are_rejected() {
        for reply in [
            &b"\x1b]21;Foreground=rgb:00/00/00\x1b\\"[..],
            b"\x1b]21;256=rgb:00/00/00\x1b\\",
            b"\x1b]21;007=rgb:00/00/00\x1b\\",
            b"\x1b]21;-1=rgb:00/00/00\x1b\\",
            b"\x1b]21;=rgb:00/00/00\x1b\\",
            b"\x1b]21;nonsense=?\x1b\\",
        ] {
            assert_eq!(
                check_color_control_reply(reply),
                Err(ColorControlViolation::BadKey { field: 0 }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn bad_values_are_rejected() {
        for reply in [
            &b"\x1b]21;foreground=#ff0000\x1b\\"[..],
            b"\x1b]21;foreground=rgb:FF/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/00/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ffff/00/00\x1b\\",
            b"\x1b]21;foreground=rgb:ff/0g/00\x1b\\",
            b"\x1b]21;foreground=?\x1b\\",
            b"\x1b]21;unknown=\x1b\\",
            b"\x1b]21;unknown=bm9u==\x1b\\",
            b"\x1b]21;unknown=a b\x1b\\",
        ] {
            assert_eq!(
                check_color_control_reply(reply),
                Err(ColorControlViolation::BadValue { field: 0 }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn an_unframed_reply_is_rejected() {
        assert_eq!(
            check_color_control_reply(b"21;foreground="),
            Err(ColorControlViolation::Unframed)
        );
    }

    /// Feed a committed `terminal_state` seed through the emulator the way the
    /// target does, and return the `21;` replies and the deepest colour stack.
    fn run_seed(name: &str) -> (Vec<Vec<u8>>, usize) {
        use freminal_terminal_emulator::interface::TerminalEmulator;

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("seeds/terminal_state")
            .join(name);
        let data = crate::corpus_files::read(&path);
        let [cols_byte, rows_byte, seed, stream @ ..] = data.as_slice() else {
            panic!("seed {name} has no header");
        };
        let (cols, rows) = crate::grid_size(*cols_byte, *rows_byte);
        let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
        assert!(emulator.set_win_size(cols, rows, 8, 16).is_ok());
        let mut replies = Vec::new();
        let mut deepest = 0;
        for chunk in crate::split_chunks(*seed, 4, stream) {
            emulator.handle_incoming_data(chunk);
            emulator.internal.window_commands.clear();
            deepest = deepest.max(emulator.internal.handler.color_stack_depth());
            for write in write_rx.try_iter() {
                if let freminal_common::pty_write::PtyWrite::Write(reply) = write
                    && is_color_control_reply(&reply)
                {
                    replies.push(reply);
                }
            }
        }
        (replies, deepest)
    }

    #[test]
    fn the_color_seeds_reach_osc_21_replies_and_the_stack() {
        for name in [
            "color_stack_push_modify_pop",
            "color_stack_eleven_pushes_report_eleven_pops",
            "color_stack_indexed_store_restore",
            "osc21_queries_interleaved_with_da1",
            "osc21_dynamic_cursor_decscnm_sgr7",
            "color_stack_ris_and_decstr",
            "color_stack_across_alternate_screen",
            "osc21_600_fields_with_stack",
        ] {
            let (replies, deepest) = run_seed(name);
            assert!(!replies.is_empty(), "{name} produced no OSC 21 reply");
            for reply in &replies {
                assert_eq!(check_color_control_reply(reply), Ok(()), "{name}");
            }
            if name.starts_with("color_stack") {
                assert!(deepest > 0, "{name} never pushed");
            }
        }
        let (_, deepest) = run_seed("color_stack_eleven_pushes_report_eleven_pops");
        assert_eq!(
            deepest,
            freminal_common::buffer_states::color_stack::COLOR_STACK_DEPTH
        );
    }
}
