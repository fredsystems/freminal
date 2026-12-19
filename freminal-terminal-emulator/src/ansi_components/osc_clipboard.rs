// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::buffer_states::osc::{AnsiOscToken, AnsiOscType};
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// Maximum decoded size, in bytes, of an OSC 52 clipboard write.
///
/// A set whose decoded payload is larger, or whose text after lossy UTF-8
/// conversion is larger, is dropped with no `SetClipboard` emitted. The
/// parser's accumulation cap for OSC 52 is derived from this value; see
/// [`MAX_OSC_CLIPBOARD_BYTES`](crate::ansi_components::osc::MAX_OSC_CLIPBOARD_BYTES).
pub const MAX_OSC52_WRITE_BYTES: usize = 1024 * 1024;

/// Handle OSC 52 clipboard set/query.
///
/// `params[0]` = `OscValue(52)`, `params[1]` = selection string, `params[2]` = base64 or `?`.
pub(super) fn handle_osc_clipboard(
    params: &[Option<AnsiOscToken>],
    raw_params: &[u8],
    output: &mut Vec<TerminalOutput>,
) {
    let selection = match params.get(1) {
        Some(Some(AnsiOscToken::String(s))) => s.clone(),
        _ => "c".to_string(), // default to clipboard
    };

    match params.get(2) {
        Some(Some(AnsiOscToken::String(data))) if data == "?" => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(
                selection,
            )));
        }
        Some(Some(AnsiOscToken::String(data))) => {
            match freminal_common::base64::decode(data.as_bytes()) {
                Ok(decoded_bytes) if decoded_bytes.len() > MAX_OSC52_WRITE_BYTES => {
                    tracing::debug!(
                        "OSC 52: clipboard write dropped: {} decoded bytes exceeds the {MAX_OSC52_WRITE_BYTES}-byte cap",
                        decoded_bytes.len()
                    );
                }
                Ok(decoded_bytes) => {
                    // Each invalid byte becomes U+FFFD (three bytes), so the text
                    // can be up to three times the decoded size; the cap applies
                    // to what is handed on as well as to what was decoded.
                    let content = String::from_utf8_lossy(&decoded_bytes).into_owned();
                    if content.len() > MAX_OSC52_WRITE_BYTES {
                        tracing::debug!(
                            "OSC 52: clipboard write dropped: {} bytes of text after UTF-8 conversion exceeds the {MAX_OSC52_WRITE_BYTES}-byte cap",
                            content.len()
                        );
                        return;
                    }
                    output.push(TerminalOutput::OscResponse(AnsiOscType::SetClipboard(
                        selection, content,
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
        _ => {
            tracing::warn!("OSC 52: missing or invalid payload");
            tracing::debug!(
                "OSC 52: missing or invalid payload; sequence length {} bytes",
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
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    fn feed_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        output
    }

    #[test]
    fn osc52_query_default_clipboard_selection() {
        // OSC 52 ; c ; ? BEL — query the clipboard
        let payload = b"52;c;?\x07";
        let output = feed_osc(payload);
        assert_eq!(output.len(), 1);
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(sel)) => {
                assert_eq!(sel, "c");
            }
            other => panic!("Expected QueryClipboard, got: {other:?}"),
        }
    }

    #[test]
    fn osc52_set_clipboard_valid_base64() {
        // OSC 52 ; c ; <base64("hello")> BEL
        let b64 = freminal_common::base64::encode(b"hello");
        let mut payload = format!("52;c;{b64}").into_bytes();
        payload.push(0x07);
        let output = feed_osc(&payload);
        assert_eq!(output.len(), 1);
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::SetClipboard(sel, content)) => {
                assert_eq!(sel, "c");
                assert_eq!(content, "hello");
            }
            other => panic!("Expected SetClipboard, got: {other:?}"),
        }
    }

    #[test]
    fn osc52_set_clipboard_custom_selection() {
        // OSC 52 ; p ; <base64("world")> BEL — selection "p" (primary)
        let b64 = freminal_common::base64::encode(b"world");
        let mut payload = format!("52;p;{b64}").into_bytes();
        payload.push(0x07);
        let output = feed_osc(&payload);
        assert_eq!(output.len(), 1);
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::SetClipboard(sel, content)) => {
                assert_eq!(sel, "p");
                assert_eq!(content, "world");
            }
            other => panic!("Expected SetClipboard, got: {other:?}"),
        }
    }

    #[test]
    fn osc52_invalid_base64_no_output() {
        // OSC 52 ; c ; !!!invalid!!! BEL — invalid base64 → warn, no output
        let payload = b"52;c;!!!invalid!!!\x07";
        let output = feed_osc(payload);
        assert_eq!(output, []);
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
    fn osc52_missing_payload_no_output() {
        // OSC 52 BEL — only one param, no payload
        let payload = b"52\x07";
        let output = feed_osc(payload);
        assert_eq!(output, []);
    }

    #[test]
    fn osc52_query_with_st_terminator() {
        // OSC 52 ; c ; ? ST (ESC \)
        let payload = b"52;c;?\x1b\\";
        let output = feed_osc(payload);
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(_))
        ));
    }

    #[test]
    fn osc52_default_selection_when_missing() {
        // OSC 52 ; ; ? BEL — empty selection → default "c"
        let payload = b"52;;?\x07";
        let output = feed_osc(payload);
        assert_eq!(output.len(), 1);
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(sel)) => {
                assert_eq!(sel, "c");
            }
            other => panic!("Expected QueryClipboard, got: {other:?}"),
        }
    }

    fn feed_set_of_len(decoded_len: usize) -> Vec<TerminalOutput> {
        let b64 = freminal_common::base64::encode(&vec![b'a'; decoded_len]);
        let mut payload = format!("52;c;{b64}").into_bytes();
        payload.push(0x07);
        feed_osc(&payload)
    }

    #[test]
    fn osc52_set_of_exactly_the_write_cap_is_emitted() {
        let output = feed_set_of_len(MAX_OSC52_WRITE_BYTES);
        let [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(sel, content))] =
            output.as_slice()
        else {
            panic!(
                "expected a single SetClipboard, got {} outputs",
                output.len()
            );
        };
        assert_eq!(sel, "c");
        assert_eq!(content.len(), MAX_OSC52_WRITE_BYTES);
    }

    #[test]
    fn osc52_set_one_byte_over_the_write_cap_is_dropped() {
        let output = feed_set_of_len(MAX_OSC52_WRITE_BYTES + 1);
        assert_eq!(output, []);
    }

    fn feed_set_of_bytes(decoded: &[u8]) -> Vec<TerminalOutput> {
        let b64 = freminal_common::base64::encode(decoded);
        let mut payload = format!("52;c;{b64}").into_bytes();
        payload.push(0x07);
        feed_osc(&payload)
    }

    /// Bytes that decode under the cap but whose lossy UTF-8 text is `text_len`
    /// bytes long: each `0xFF` becomes U+FFFD (three bytes), and the remainder
    /// is made up with ASCII.
    fn invalid_utf8_expanding_to(text_len: usize) -> Vec<u8> {
        let replacement_len = char::REPLACEMENT_CHARACTER.len_utf8();
        let mut decoded = vec![0xFF; text_len / replacement_len];
        decoded.resize(decoded.len() + text_len % replacement_len, b'a');
        decoded
    }

    #[test]
    fn osc52_set_of_invalid_utf8_expanding_past_the_write_cap_is_dropped() {
        // 1 MiB of decoded bytes is within the decoded cap, but every byte is
        // invalid UTF-8 and the lossy text would be three times the cap.
        let output = feed_set_of_bytes(&vec![0xFF; MAX_OSC52_WRITE_BYTES]);
        assert!(
            output.is_empty(),
            "expected no output, got {} outputs",
            output.len()
        );
    }

    #[test]
    fn osc52_set_of_invalid_utf8_expanding_one_byte_past_the_write_cap_is_dropped() {
        let decoded = invalid_utf8_expanding_to(MAX_OSC52_WRITE_BYTES + 1);
        assert!(decoded.len() <= MAX_OSC52_WRITE_BYTES);
        let output = feed_set_of_bytes(&decoded);
        assert!(
            output.is_empty(),
            "expected no output, got {} outputs",
            output.len()
        );
    }

    #[test]
    fn osc52_set_of_invalid_utf8_expanding_to_exactly_the_write_cap_is_emitted() {
        let output = feed_set_of_bytes(&invalid_utf8_expanding_to(MAX_OSC52_WRITE_BYTES));
        let [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(_, content))] =
            output.as_slice()
        else {
            panic!(
                "expected a single SetClipboard, got {} outputs",
                output.len()
            );
        };
        assert_eq!(content.len(), MAX_OSC52_WRITE_BYTES);
    }

    #[test]
    fn osc52_set_of_invalid_utf8_expanding_to_just_under_the_write_cap_is_emitted() {
        let output = feed_set_of_bytes(&invalid_utf8_expanding_to(MAX_OSC52_WRITE_BYTES - 1));
        let [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(_, content))] =
            output.as_slice()
        else {
            panic!(
                "expected a single SetClipboard, got {} outputs",
                output.len()
            );
        };
        assert_eq!(content.len(), MAX_OSC52_WRITE_BYTES - 1);
    }

    #[test]
    fn osc52_query_is_unaffected_by_the_write_cap() {
        // A query carries no payload; it must still be reported.
        let output = feed_osc(b"52;c;?\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(_))
        ));
    }
}
