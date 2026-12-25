// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::buffer_states::window_manipulation::{Osc52Payload, Osc52Selection};

/// Maximum decoded size, in bytes, of an OSC 52 clipboard write.
///
/// A set whose decoded payload is larger is dropped with no `SetClipboard`
/// emitted. The parser's accumulation cap for OSC 52 is derived from this
/// value; see
/// [`MAX_OSC_CLIPBOARD_BYTES`](crate::ansi_components::osc::MAX_OSC_CLIPBOARD_BYTES).
pub const MAX_OSC52_WRITE_BYTES: usize = 1024 * 1024;

/// Handle OSC 52 clipboard set/query.
///
/// `raw_params` is the whole body, `52[;Pc[;Pd]]`, taken as raw bytes: `Pd` is
/// base64 and so can be all digits (`1234`), which a numeric tokeniser would
/// read as a number and drop. `Pc` names the locations (see
/// [`Osc52Selection::parse`]); with none supported the sequence does nothing.
/// `Pd` is `?` for a query, otherwise base64 of the bytes to write; data that
/// decodes to nothing is a write of nothing, which clears the locations.
///
/// `terminator` is how the sequence ended; a query's reply ends with it.
pub(super) fn handle_osc_clipboard(
    raw_params: &[u8],
    terminator: OscTerminator,
    output: &mut Vec<TerminalOutput>,
) {
    let mut fields = raw_params.split(|b| *b == b';').skip(1);
    let pc = fields.next();
    let Some(data) = fields.next() else {
        tracing::warn!("OSC 52: missing payload");
        tracing::debug!(
            "OSC 52: missing payload; sequence length {} bytes",
            raw_params.len()
        );
        return;
    };

    let Some(selection) = Osc52Selection::parse(pc.unwrap_or_default()) else {
        tracing::debug!(
            "OSC 52: no supported selection named (Pc is {} bytes); ignored",
            pc.map_or(0, <[u8]>::len)
        );
        return;
    };

    if data == b"?" {
        output.push(TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(
            selection, terminator,
        )));
        return;
    }

    match freminal_common::base64::decode(data) {
        Ok(decoded_bytes) if decoded_bytes.len() > MAX_OSC52_WRITE_BYTES => {
            tracing::debug!(
                "OSC 52: clipboard write dropped: {} decoded bytes exceeds the {MAX_OSC52_WRITE_BYTES}-byte cap",
                decoded_bytes.len()
            );
        }
        Ok(decoded_bytes) => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::SetClipboard(
                selection,
                Osc52Payload::new(decoded_bytes),
            )));
        }
        Err(_) => {
            // The decode error names the offending byte, which is
            // program-controlled content, so only the length is logged.
            tracing::warn!("OSC 52: invalid base64 payload ({} bytes)", data.len());
            tracing::debug!(
                "OSC 52: invalid base64 payload; sequence length {} bytes",
                raw_params.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::osc::AnsiOscParser;
    use super::MAX_OSC52_WRITE_BYTES;
    use crate::log_capture::{capture, warnings};
    use freminal_common::buffer_states::osc::AnsiOscType;
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;
    use freminal_common::buffer_states::window_manipulation::{Osc52Payload, Osc52Selection};

    fn feed_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        output
    }

    fn set(selection: Osc52Selection, bytes: &[u8]) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::SetClipboard(
            selection,
            Osc52Payload::new(bytes.to_vec()),
        ))
    }

    fn query(selection: Osc52Selection) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(selection, OscTerminator::Bel))
    }

    /// `OSC 52 ; <pc> ; <base64(data)> BEL`.
    fn feed_set(pc: &str, data: &[u8]) -> Vec<TerminalOutput> {
        let mut payload = format!("52;{pc};{}", freminal_common::base64::encode(data)).into_bytes();
        payload.push(0x07);
        feed_osc(&payload)
    }

    /// `OSC 52 ; <pc> ; ? BEL`.
    fn feed_query(pc: &str) -> Vec<TerminalOutput> {
        feed_osc(format!("52;{pc};?\x07").as_bytes())
    }

    #[test]
    fn osc52_query_default_clipboard_selection() {
        assert_eq!(feed_osc(b"52;c;?\x07"), [query(Osc52Selection::Clipboard)]);
    }

    #[test]
    fn osc52_set_clipboard_valid_base64() {
        assert_eq!(
            feed_set("c", b"hello"),
            [set(Osc52Selection::Clipboard, b"hello")]
        );
    }

    #[test]
    fn osc52_each_selection_character_is_honoured() {
        for (pc, expected) in [
            ("c", Osc52Selection::Clipboard),
            ("s", Osc52Selection::Clipboard),
            ("p", Osc52Selection::Primary),
            ("cp", Osc52Selection::ClipboardThenPrimary),
            ("pc", Osc52Selection::PrimaryThenClipboard),
            ("", Osc52Selection::Clipboard),
        ] {
            assert_eq!(feed_set(pc, b"x"), [set(expected, b"x")], "Pc {pc:?}");
            assert_eq!(feed_query(pc), [query(expected)], "query Pc {pc:?}");
        }
    }

    #[test]
    fn osc52_selections_q_and_cut_buffers_are_dropped() {
        for pc in ["q", "0", "1", "2", "3", "4", "5", "6", "7", "x", "07", "q0"] {
            assert_eq!(feed_set(pc, b"x"), [], "write, Pc {pc:?}");
            assert_eq!(feed_query(pc), [], "query, Pc {pc:?}");
        }
    }

    #[test]
    fn osc52_a_dropped_character_does_not_hide_a_supported_one() {
        assert_eq!(feed_set("0p7", b"x"), [set(Osc52Selection::Primary, b"x")]);
    }

    #[test]
    fn osc52_all_digit_payload_is_written() {
        // "1234" is valid base64 for three bytes; it must not be read as a
        // number.
        assert_eq!(
            feed_osc(b"52;c;1234\x07"),
            [set(Osc52Selection::Clipboard, &[0xd7, 0x6d, 0xf8])]
        );
    }

    #[test]
    fn osc52_empty_data_is_a_write_of_nothing() {
        assert_eq!(
            feed_osc(b"52;c;\x07"),
            [set(Osc52Selection::Clipboard, b"")]
        );
        assert_eq!(feed_osc(b"52;p;\x07"), [set(Osc52Selection::Primary, b"")]);
    }

    #[test]
    fn osc52_binary_data_is_passed_unchanged() {
        let bytes: Vec<u8> = (0..=255).collect();
        assert_eq!(
            feed_set("c", &bytes),
            [set(Osc52Selection::Clipboard, &bytes)]
        );
    }

    #[test]
    fn osc52_invalid_base64_no_output() {
        // OSC 52 ; c ; !!!invalid!!! BEL — invalid base64 → warn, no output
        let payload = b"52;c;!!!invalid!!!\x07";
        let output = feed_osc(payload);
        assert_eq!(output, []);
    }

    #[test]
    fn osc52_invalid_base64_variants_discard_the_write() {
        // Misplaced padding and a dangling single character.
        for data in ["YQ=A", "Y", "YWJj=", "=YWJj"] {
            let payload = format!("52;c;{data}\x07");
            assert_eq!(feed_osc(payload.as_bytes()), [], "{data}");
        }
    }

    #[test]
    fn osc52_trailing_padding_is_optional() {
        assert_eq!(
            feed_osc(b"52;c;YQ\x07"),
            [set(Osc52Selection::Clipboard, b"a")]
        );
        assert_eq!(
            feed_osc(b"52;c;YQ==\x07"),
            [set(Osc52Selection::Clipboard, b"a")]
        );
    }

    #[test]
    fn osc52_invalid_base64_warn_carries_no_payload_byte() {
        // 'Y','W','!','j' -- the '!' is byte 0x21, which Base64Error's Display
        // would print. The warn must not.
        let events = capture(|| {
            let output = feed_osc(b"52;c;YW!j\x07");
            assert_eq!(output, []);
        });
        let warns = warnings(&events);
        assert!(!warns.is_empty(), "expected a warn, got: {events:?}");
        for (level, text) in warns {
            assert!(!text.contains("0x"), "{level} line dumped a byte: {text}");
        }
    }

    #[test]
    fn osc52_no_log_line_carries_any_payload() {
        // A valid write, an invalid one, a query, a dropped selection and an
        // oversized write, each with a recognisable payload or selection; no
        // line may contain it.
        let b64 = freminal_common::base64::encode(b"SECRETDATA");
        let events = capture(|| {
            feed_set("c", b"SECRETDATA");
            feed_osc(format!("52;c;{b64}!\x07").as_bytes());
            feed_osc(format!("52;q;{b64}\x07").as_bytes());
            feed_osc(b"52;SECRETSEL;?\x07");
            feed_set("c", &vec![b'a'; MAX_OSC52_WRITE_BYTES + 1]);
        });
        for (level, text) in &events {
            assert!(
                !text.contains("SECRET") && !text.contains(&b64),
                "{level} line carries payload: {text}"
            );
        }
    }

    #[test]
    fn osc52_missing_payload_no_output() {
        // OSC 52 BEL — only one param, no payload
        assert_eq!(feed_osc(b"52\x07"), []);
        // OSC 52 ; c BEL — a selection and no payload field at all.
        assert_eq!(feed_osc(b"52;c\x07"), []);
    }

    #[test]
    fn osc52_query_with_st_terminator() {
        // OSC 52 ; c ; ? ST (ESC \)
        assert_eq!(
            feed_osc(b"52;c;?\x1b\\"),
            [TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(
                Osc52Selection::Clipboard,
                OscTerminator::St
            ))]
        );
    }

    #[test]
    fn osc52_default_selection_when_missing() {
        // OSC 52 ; ; ? BEL — empty selection → s0 → the clipboard
        assert_eq!(feed_osc(b"52;;?\x07"), [query(Osc52Selection::Clipboard)]);
    }

    #[test]
    fn osc52_set_of_exactly_the_write_cap_is_emitted() {
        let output = feed_set("c", &vec![b'a'; MAX_OSC52_WRITE_BYTES]);
        let [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(sel, content))] =
            output.as_slice()
        else {
            panic!(
                "expected a single SetClipboard, got {} outputs",
                output.len()
            );
        };
        assert_eq!(*sel, Osc52Selection::Clipboard);
        assert_eq!(content.len(), MAX_OSC52_WRITE_BYTES);
    }

    #[test]
    fn osc52_set_one_byte_over_the_write_cap_is_dropped() {
        assert_eq!(feed_set("c", &vec![b'a'; MAX_OSC52_WRITE_BYTES + 1]), []);
    }

    #[test]
    fn osc52_set_of_invalid_utf8_at_the_write_cap_is_emitted_unchanged() {
        // Binary data is not converted, so there is no second cap on a text
        // expansion: the decoded size is the only limit.
        let bytes = vec![0xFF; MAX_OSC52_WRITE_BYTES];
        assert_eq!(
            feed_set("c", &bytes),
            [set(Osc52Selection::Clipboard, &bytes)]
        );
    }

    #[test]
    fn osc52_query_is_unaffected_by_the_write_cap() {
        // A query carries no payload; it must still be reported.
        assert_eq!(feed_osc(b"52;c;?\x07"), [query(Osc52Selection::Clipboard)]);
    }
}
