// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 9 / OSC 777 / OSC 99 — desktop notification parsers.
//!
//! OSC 9 and OSC 777 are one-way, fire-and-forget notification requests. They
//! produce an [`AnsiOscType::Notify`] which the GUI routes to an in-app
//! toast and/or the system notification daemon per the `[notifications]`
//! config.
//!
//! OSC 99 is the kitty stateful notification protocol.  It produces an
//! [`AnsiOscType::Notify99`] carrying a fully-parsed
//! [`freminal_common::buffer_states::osc_notify_99::Osc99Command`].
//! Chunk reassembly, transport to the GUI, and reverse-write are handled
//! downstream.  A sequence the parser rejects produces an
//! [`AnsiOscType::Notify99Rejected`] carrying only its `i=` and `d=`, so the
//! handler can abandon the transfer it belonged to.
//!
//! OSC 9 also carries the conflicting `ConEmu` progress-report sub-protocol
//! (`9;4;<state>[;<value>]`). A valid progress report produces an
//! [`AnsiOscType::Progress`] carrying a typed
//! [`freminal_common::buffer_states::progress::ProgressUpdate`] instead of a
//! notification; a malformed `4` sub-command is discarded. Any body that
//! begins with a `ConEmu` sub-command number (`1`-`12`, alone or followed by
//! `;`) is never a notification: `9;9;<path>` reports the working directory
//! as an [`AnsiOscType::ConEmuWorkingDirectory`] and the other numbers are
//! ignored.
//!
//! Wire formats:
//!
//! ```text
//! OSC 9 ; <body>                                        ST   (iTerm2 / WezTerm)
//! OSC 9 ; 4 ; <state> [ ; <value> ]                     ST   (ConEmu progress)
//! OSC 9 ; 9 ; <path>                                    ST   (ConEmu working directory)
//! OSC 777 ; notify ; <title> ; <body>                   ST   (urxvt)
//! OSC 99  ; <colon-sep key=value metadata> ; <payload>  ST   (kitty)
//! ```
//!
//! We parse all three from the raw (un-split) parameter bytes because
//! notification bodies and payloads may legitimately contain `;` characters,
//! and the upstream semicolon split is too aggressive for free-form text. The
//! OSC parser upstream has already validated byte ranges and stripped the
//! terminator, so `raw_params` contains only the printable payload bytes (e.g.
//! `9;Build finished`, `777;notify;Title;Body`, or
//! `99;i=x:p=title;Hello world`).

use freminal_common::buffer_states::osc::{AnsiOscType, OscNotifySource};
use freminal_common::buffer_states::osc_notify_99::parse_osc_99;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::progress::ProgressUpdate;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// Handle OSC 9 (`iTerm2` / `WezTerm` notification).
///
/// The entire payload after the leading `9;` is the notification body unless
/// it begins with a `ConEmu` sub-command number (see [`conemu_sub_command`]).
/// Sub-commands are never notifications: the progress form
/// `9;4;<state>[;<value>]` becomes an [`AnsiOscType::Progress`] when valid,
/// `9;9;<path>` becomes an [`AnsiOscType::ConEmuWorkingDirectory`], and the
/// rest produce nothing. An empty notification body
/// is silently consumed (nothing useful to display).
pub(super) fn handle_osc_notify_9(raw_params: &[u8], output: &mut Vec<TerminalOutput>) {
    // raw_params looks like: b"9;Build finished"
    let Some(first_semi) = raw_params.iter().position(|&b| b == b';') else {
        // `OSC 9 ST` with no body — nothing to notify.
        tracing::debug!(
            "OSC 9: missing notification body; sequence length {} bytes",
            raw_params.len()
        );
        return;
    };

    let body_bytes = &raw_params[first_semi + 1..];
    if let Some(sub_command) = conemu_sub_command(body_bytes) {
        handle_conemu_sub_command(sub_command, body_bytes, raw_params, output);
        return;
    }

    let Some(body) = decode_utf8(body_bytes, raw_params) else {
        return;
    };

    if body.is_empty() {
        tracing::debug!(
            "OSC 9: empty notification body; sequence length {} bytes",
            raw_params.len()
        );
        return;
    }

    output.push(TerminalOutput::OscResponse(AnsiOscType::Notify {
        source: OscNotifySource::Osc9,
        title: None,
        body,
    }));
}

/// The `ConEmu` sub-command number an OSC 9 body begins with, if any.
///
/// A body is a sub-command when it starts with a number in `1..=12` written
/// without a leading zero, followed by `;` or the end of the body. So `9`,
/// `9;x` and `12;` are sub-commands, while `12ab`, `13;x`, `0;x`, `01;x` and
/// the empty body are ordinary notification text.
fn conemu_sub_command(body: &[u8]) -> Option<u8> {
    let digits = body.iter().take_while(|b| b.is_ascii_digit()).count();
    if !matches!(body.get(digits), None | Some(b';')) {
        return None;
    }
    match &body[..digits] {
        [d @ b'1'..=b'9'] => Some(d - b'0'),
        b"10" => Some(10),
        b"11" => Some(11),
        b"12" => Some(12),
        _ => None,
    }
}

/// Act on a `ConEmu` sub-command carried by an OSC 9 body.
///
/// Sub-commands are never notifications. `4` is a progress report when valid
/// and discarded otherwise, `9` reports the working directory, and every
/// other number is ignored.
fn handle_conemu_sub_command(
    sub_command: u8,
    body_bytes: &[u8],
    raw_params: &[u8],
    output: &mut Vec<TerminalOutput>,
) {
    match sub_command {
        4 => {
            if let Some(update) = parse_conemu_progress_report(body_bytes) {
                output.push(TerminalOutput::OscResponse(AnsiOscType::Progress(update)));
            } else {
                tracing::debug!(
                    "OSC 9;4: malformed progress report (ignored); sequence length {} bytes",
                    raw_params.len()
                );
            }
        }
        9 => {
            // `9` alone carries no path; `9;` carries an empty one, which the
            // handler rejects like any other invalid path.
            let Some(path_bytes) = body_bytes.strip_prefix(b"9;") else {
                tracing::debug!("OSC 9;9: missing working directory (ignored)");
                return;
            };
            let Some(path) = decode_utf8(path_bytes, raw_params) else {
                // An undecodable report is dropped without touching the stored
                // directory, as OSC 7's undecodable text is.
                return;
            };
            output.push(TerminalOutput::OscResponse(
                AnsiOscType::ConEmuWorkingDirectory(path),
            ));
        }
        _ => {
            tracing::debug!(
                "OSC 9;{sub_command}: ConEmu sub-command not supported (ignored); sequence length {} bytes",
                raw_params.len()
            );
        }
    }
}

/// Parse the `ConEmu` / Windows Terminal progress sub-protocol
/// `4;<state>[;<value>]` into a typed [`ProgressUpdate`].
///
/// An **omitted** value field (`4;<state>`) and a **present-but-empty**
/// value field (`4;<state>;`) are treated identically: both mean "no value
/// supplied", resolved through each state's omitted-value rule (see the
/// `match` below).
///
/// The empty-field spelling is a deliberate leniency, not a spec
/// requirement. The ghostty reference documents only `4;<s>` and
/// `4;<s>;<v>`; Windows Terminal documents `4;<state>;<progress>` and says
/// state 3 ignores `<progress>`. Neither describes an empty value field.
/// It is accepted because a stricter rule that rejected the empty field would
/// discard `4;1;`, and a sender writing a `4;<state>;` prefix meant a progress
/// update. The widening is intentional: do not restore the rejection on the
/// assumption that this is a regression.
///
/// Leniency stops at the value field. An empty *state* field (`4;`) is
/// still rejected, and so discarded.
///
/// Returns `None` when the payload does not match the progress-report wire
/// form — including an empty or out-of-range state field, a trailing field
/// beyond `s;v`, a non-numeric value, or a value outside `0..=100` — in
/// which case the caller discards the sequence: a body that starts with the
/// progress sub-command is never shown as a notification.
fn parse_conemu_progress_report(payload: &[u8]) -> Option<ProgressUpdate> {
    let mut fields = payload.split(|&byte| byte == b';');
    let subcommand = fields.next()?;
    let state = fields.next()?;
    if subcommand != b"4" || !matches!(state, [b'0'..=b'4']) {
        return None;
    }

    let value_field = fields.next();
    if fields.next().is_some() {
        // More than `s;v` present — malformed.
        return None;
    }

    let value: Option<u8> = match value_field {
        // Omitted (`4;<state>`) and present-but-empty (`4;<state>;`) are
        // both "no value supplied". See the leniency note in this
        // function's doc comment.
        None | Some([]) => None,
        Some(raw) => {
            let parsed = std::str::from_utf8(raw).ok()?.parse::<u8>().ok()?;
            if parsed > 100 {
                return None;
            }
            Some(parsed)
        }
    };

    match state {
        b"0" => Some(ProgressUpdate::Clear),
        // Freminal's reading of an underspecified case: the spec does not
        // define what an omitted `v` means for state 1 (In progress) —
        // unlike states 2 and 4, which explicitly say "unchanged" — so we
        // treat an omitted value as 0 rather than leaving the previous
        // value in place.
        b"1" => Some(ProgressUpdate::InProgress(value.unwrap_or(0))),
        b"2" => Some(ProgressUpdate::Error(value)),
        b"3" => Some(ProgressUpdate::Indeterminate),
        b"4" => Some(ProgressUpdate::Paused(value)),
        // Unreachable given the `matches!` guard above, but kept exhaustive
        // rather than panicking or asserting on a byte pattern.
        _ => None,
    }
}

/// Handle OSC 777 (urxvt extension command; only `notify` is a notification).
///
/// Canonical form is `777;notify;TITLE;BODY`. The remainder after `notify;`
/// is split on the first `;` into title and body:
///
/// - `notify;TITLE;BODY` → title = `TITLE`, body = `BODY`.
/// - `notify;TITLE`      → title = `TITLE`, body = `""` (empty).
/// - a payload without the `notify;` prefix names some other rxvt-unicode
///   extension, which freminal does not run: it is dropped, and only its
///   length is logged.
///
/// An entirely empty notification is silently consumed.
pub(super) fn handle_osc_notify_777(raw_params: &[u8], output: &mut Vec<TerminalOutput>) {
    // raw_params looks like: b"777;notify;Title;Body"
    let Some(first_semi) = raw_params.iter().position(|&b| b == b';') else {
        tracing::debug!(
            "OSC 777: missing payload; sequence length {} bytes",
            raw_params.len()
        );
        return;
    };

    let rest = &raw_params[first_semi + 1..];
    let Some(rest) = decode_utf8(rest, raw_params) else {
        return;
    };

    let Osc777Command::Notify { title, body } = parse_777_payload(&rest) else {
        tracing::debug!(
            "OSC 777: not a notify request, dropped; sequence length {} bytes",
            raw_params.len()
        );
        return;
    };

    // Nothing to show if both fields are empty.
    if title.is_empty() && body.is_empty() {
        tracing::debug!(
            "OSC 777: empty notification; sequence length {} bytes",
            raw_params.len()
        );
        return;
    }

    output.push(TerminalOutput::OscResponse(AnsiOscType::Notify {
        source: OscNotifySource::Osc777,
        title: Some(title),
        body,
    }));
}

/// Handle OSC 99 (kitty stateful desktop notification).
///
/// Wire form: `ESC ] 99 ; <metadata> ; <payload> ST`.
///
/// `raw_params` is the full printable byte sequence with the OSC framing and
/// terminator already stripped, e.g. `b"99;i=x:p=title;Hello world"`.
///
/// Splitting rules (parse-path only — no reassembly):
///
/// 1. Find the **first** `;`.  Everything before it is the leading number
///    (`99`) which is discarded.  If there is no `;` at all the sequence is
///    malformed and is silently consumed (like `handle_osc_notify_9`).
/// 2. In the remainder, find the **next** `;` (the second overall).  Bytes
///    before it are the `<metadata>` region; bytes after it are the
///    `<payload>` region.  Only the second `;` is used as a split point — a
///    payload may legitimately contain further `;` characters.
/// 3. If the remainder has **no** second `;`, the entire remainder is treated
///    as `<metadata>` and the payload is empty (`&[]`).
///
/// The metadata and payload byte slices are then forwarded to
/// [`parse_osc_99`] which returns a typed [`Osc99Command`].  On success an
/// [`AnsiOscType::Notify99`] is appended to `output`.  On error the failure
/// is logged at `debug!` level and an [`AnsiOscType::Notify99Rejected`]
/// naming the rejected chunk's transfer is appended instead, so the handler
/// can abandon it rather than let the rest of it assemble into a truncated
/// notification.  The parser only fails on its two size guards (an
/// oversized sequence or too many metadata items); every other irregularity
/// is ignored by the parser itself.
///
/// OSC 99 payloads can carry notification text, icon data, and other
/// application metadata, so the raw sequence must never be copied into logs
/// (even at `debug`). Diagnostics below describe the failure without echoing
/// the payload.
///
/// `terminator` is how the chunk ended; a `p=?` query's reply ends with it.
pub(super) fn handle_osc_notify_99(
    raw_params: &[u8],
    terminator: OscTerminator,
    output: &mut Vec<TerminalOutput>,
) {
    // Step 1: find the first `;`, separating "99" from the rest.
    let Some(first_semi) = raw_params.iter().position(|&b| b == b';') else {
        tracing::debug!("OSC 99: missing first `;` (malformed sequence)");
        return;
    };

    // The remainder after "99;".
    let remainder = &raw_params[first_semi + 1..];

    // Step 2: split the remainder on the SECOND overall `;` (first in remainder).
    // Everything before it is <metadata>; everything after is <payload>.
    // If there is no second `;`, <metadata> = entire remainder, <payload> = &[].
    let (metadata, payload) = remainder
        .iter()
        .position(|&b| b == b';')
        .map_or((remainder, &[][..]), |second_semi| {
            (&remainder[..second_semi], &remainder[second_semi + 1..])
        });

    match parse_osc_99(metadata, payload) {
        Ok(cmd) => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::Notify99(
                cmd, terminator,
            )));
        }
        Err(e) => {
            // `Osc99ParseError` is only ever a size-guard failure; its Display
            // carries numbers, never sequence content, so it is safe to log.
            tracing::debug!("OSC 99: chunk rejected: {e}");
            output.push(TerminalOutput::OscResponse(AnsiOscType::Notify99Rejected(
                e.rejected().clone(),
            )));
        }
    }
}

/// What an OSC 777 payload asks for.
#[derive(Debug, Eq, PartialEq)]
enum Osc777Command {
    /// `notify;TITLE[;BODY]`, the one rxvt-unicode extension that is a
    /// desktop notification.
    Notify { title: String, body: String },
    /// Any other extension name: not run by freminal.
    OtherExtension,
}

/// Classify an OSC 777 payload (already stripped of the leading `777;`).
fn parse_777_payload(payload: &str) -> Osc777Command {
    let Some(after) = payload.strip_prefix("notify;") else {
        return Osc777Command::OtherExtension;
    };
    // `after` is `TITLE` or `TITLE;BODY`.  Split on the first `;` only, so a
    // body containing further semicolons is preserved.
    let (title, body) = after.split_once(';').unwrap_or((after, ""));
    Osc777Command::Notify {
        title: title.to_owned(),
        body: body.to_owned(),
    }
}

/// Decode notification payload bytes as UTF-8, logging and bailing on
/// invalid input rather than lossy-decoding (which would corrupt the
/// displayed text).
fn decode_utf8(bytes: &[u8], raw_params: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes).map_or_else(
        |_| {
            tracing::debug!(
                "OSC notification: non-UTF-8 payload (ignored); sequence length {} bytes",
                raw_params.len()
            );
            None
        },
        |s| Some(s.to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::super::osc::AnsiOscParser;
    use crate::log_capture::capture;
    use freminal_common::buffer_states::osc::{AnsiOscType, OscNotifySource};
    use freminal_common::buffer_states::osc_notify_99::{
        MAX_OSC99_METADATA_ITEMS, MAX_OSC99_SEQUENCE_BYTES, Osc99ChunkState, Osc99Command,
        Osc99PayloadEncoding, Osc99PayloadType, Osc99RejectedChunk,
    };
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::progress::ProgressUpdate;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    fn feed_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        output
    }

    fn expect_notify(output: &[TerminalOutput]) -> (OscNotifySource, &Option<String>, &str) {
        assert_eq!(output.len(), 1, "expected one output, got: {output:?}");
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::Notify {
                source,
                title,
                body,
            }) => (*source, title, body.as_str()),
            other => panic!("expected Notify, got: {other:?}"),
        }
    }

    fn expect_progress(output: &[TerminalOutput]) -> ProgressUpdate {
        assert_eq!(output.len(), 1, "expected one output, got: {output:?}");
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::Progress(update)) => *update,
            other => panic!("expected Progress, got: {other:?}"),
        }
    }

    // ── OSC 9 ────────────────────────────────────────────────────────────

    #[test]
    fn osc9_basic_body_bel() {
        let output = feed_osc(b"9;Build finished\x07");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc9);
        assert_eq!(*title, None);
        assert_eq!(body, "Build finished");
    }

    #[test]
    fn osc9_basic_body_st_terminator() {
        let output = feed_osc(b"9;Done\x1b\\");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc9);
        assert_eq!(*title, None);
        assert_eq!(body, "Done");
    }

    #[test]
    fn osc9_body_with_semicolons_preserved() {
        // A body containing semicolons must survive intact (no token split).
        let output = feed_osc(b"9;a;b;c\x07");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc9);
        assert_eq!(*title, None);
        assert_eq!(body, "a;b;c");
    }

    #[test]
    fn osc9_progress_clear() {
        let output = feed_osc(b"9;4;0\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Clear);
    }

    #[test]
    fn osc9_progress_clear_with_explicit_value() {
        // The spec table doesn't define a value for s=0; freminal still
        // validates a trailing `v` field the same way it does for every
        // other state, and simply ignores the value once state 0 is
        // resolved to `Clear`.
        let output = feed_osc(b"9;4;0;0\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Clear);
    }

    #[test]
    fn osc9_progress_in_progress_with_value() {
        let output = feed_osc(b"9;4;1;42\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::InProgress(42));
    }

    #[test]
    fn osc9_progress_in_progress_at_100() {
        let output = feed_osc(b"9;4;1;100\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::InProgress(100));
    }

    #[test]
    fn osc9_progress_in_progress_value_omitted_defaults_to_zero() {
        // Freminal's reading of the underspecified omitted-value case for
        // state 1 (see the parser's doc comment).
        let output = feed_osc(b"9;4;1\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::InProgress(0));
    }

    #[test]
    fn osc9_progress_error_with_value() {
        let output = feed_osc(b"9;4;2;10\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Error(Some(10)));
    }

    #[test]
    fn osc9_progress_error_value_omitted() {
        let output = feed_osc(b"9;4;2\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Error(None));
    }

    #[test]
    fn osc9_progress_indeterminate() {
        let output = feed_osc(b"9;4;3\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Indeterminate);
    }

    #[test]
    fn osc9_progress_paused_with_value() {
        let output = feed_osc(b"9;4;4;5\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Paused(Some(5)));
    }

    #[test]
    fn osc9_progress_paused_value_omitted() {
        let output = feed_osc(b"9;4;4\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Paused(None));
    }

    // ── Empty value field spelling (deliberate leniency) ─────────────────
    //
    // Neither the ghostty reference nor the Windows Terminal docs describe
    // an empty value field (`9;4;<state>;`). We accept it rather than discard
    // it; see the doc comment on
    // `parse_conemu_progress_report`. Each test below pairs with the
    // omitted-value test for the same state above, showing both spellings
    // resolve identically.

    #[test]
    fn osc9_progress_clear_empty_value_field() {
        let output = feed_osc(b"9;4;0;\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Clear);
    }

    #[test]
    fn osc9_progress_in_progress_empty_value_field() {
        let output = feed_osc(b"9;4;1;\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::InProgress(0));
    }

    #[test]
    fn osc9_progress_error_empty_value_field() {
        let output = feed_osc(b"9;4;2;\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Error(None));
    }

    #[test]
    fn osc9_progress_indeterminate_empty_value_field() {
        let output = feed_osc(b"9;4;3;\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Indeterminate);
    }

    #[test]
    fn osc9_progress_paused_empty_value_field() {
        let output = feed_osc(b"9;4;4;\x1b\\");
        assert_eq!(expect_progress(&output), ProgressUpdate::Paused(None));
    }

    #[test]
    fn osc9_progress_retention_survives_empty_value_field_spelling() {
        // The retention semantics (`ProgressReport::apply`) must hold up
        // when the "no value supplied" state arrives via the empty-field
        // spelling, not just the omitted spelling: 50% in progress, then
        // `9;4;2;` (empty value field) must land on Error with the
        // percentage still 50, not reset.
        use freminal_common::buffer_states::progress::{ProgressReport, ProgressState};

        let mut report = ProgressReport::default();

        let in_progress = feed_osc(b"9;4;1;50\x1b\\");
        report.apply(expect_progress(&in_progress));
        assert_eq!(report.state(), ProgressState::InProgress);
        assert_eq!(report.percent(), 50);

        let error_empty_value = feed_osc(b"9;4;2;\x1b\\");
        report.apply(expect_progress(&error_empty_value));
        assert_eq!(report.state(), ProgressState::Error);
        assert_eq!(report.percent(), 50);
    }

    #[test]
    fn osc9_invalid_progress_form_is_discarded() {
        let output = feed_osc(b"9;4;build finished\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_above_100_is_discarded() {
        let output = feed_osc(b"9;4;1;101\x07");
        assert!(output.is_empty(), "got: {output:?}");
        let output = feed_osc(b"9;4;99\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_state_out_of_range_is_discarded() {
        let output = feed_osc(b"9;4;5;10\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_empty_value_field_is_accepted_as_progress() {
        // `9;4;1;` — a present-but-empty value field is treated the same as
        // an omitted one (deliberate leniency; see the doc comment on
        // `parse_conemu_progress_report`), NOT rejected as it was under the
        // earlier, stricter rule.
        let output = feed_osc(b"9;4;1;\x07");
        assert_eq!(expect_progress(&output), ProgressUpdate::InProgress(0));
    }

    #[test]
    fn osc9_progress_extra_field_is_discarded() {
        let output = feed_osc(b"9;4;1;50;extra\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_numeric_extra_field_is_discarded() {
        // A third, purely numeric field is still one field too many
        // (`s;v` is the maximum).
        let output = feed_osc(b"9;4;1;50;7\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_non_numeric_value_is_discarded() {
        let output = feed_osc(b"9;4;1;abc\x07");
        assert!(output.is_empty(), "got: {output:?}");
        let output = feed_osc(b"9;4;x\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_absent_state_field_is_discarded() {
        // Bare `9;4` is the progress sub-command with no state.
        let output = feed_osc(b"9;4\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_progress_empty_state_field_is_discarded() {
        // The empty-field leniency only applies to the *value* field
        // (`9;4;1;`); an empty state never matches.
        let output = feed_osc(b"9;4;\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    // ── ConEmu sub-commands ──────────────────────────────────────────────

    #[test]
    fn conemu_sub_command_detection_table() {
        for n in 1..=12_u8 {
            let bare = n.to_string();
            assert_eq!(super::conemu_sub_command(bare.as_bytes()), Some(n), "{n}");
            let semi = format!("{n};");
            assert_eq!(super::conemu_sub_command(semi.as_bytes()), Some(n), "{n};");
            let args = format!("{n};arg;more");
            assert_eq!(
                super::conemu_sub_command(args.as_bytes()),
                Some(n),
                "{args}"
            );
        }
        for text in [
            "",
            "0",
            "0;x",
            "01;x",
            "012",
            "13;x",
            "13",
            "12ab",
            "10x",
            "1a",
            "100;x",
            "Build finished",
            ";9",
            " 9;x",
            "4 ;x",
        ] {
            assert_eq!(super::conemu_sub_command(text.as_bytes()), None, "{text:?}");
        }
    }

    #[test]
    fn osc9_sub_commands_never_notify() {
        for n in 1..=12_u8 {
            for body in [format!("{n}"), format!("{n};"), format!("{n};arg;more")] {
                let raw = format!("9;{body}\x07");
                let output = feed_osc(raw.as_bytes());
                for item in &output {
                    assert!(
                        !matches!(
                            item,
                            TerminalOutput::OscResponse(AnsiOscType::Notify { .. })
                        ),
                        "{raw:?} produced a notification: {output:?}"
                    );
                }
                if n != 9 {
                    // None of these bodies is a valid progress report, and
                    // only `9` reports a working directory.
                    assert!(output.is_empty(), "{raw:?} produced: {output:?}");
                }
            }
        }
    }

    #[test]
    fn osc9_bare_progress_sub_command_is_discarded() {
        for raw in [&b"9;4\x07"[..], b"9;4;\x07", b"9;4;1;101\x07", b"9;4;x\x07"] {
            assert!(feed_osc(raw).is_empty(), "{raw:?}");
        }
    }

    #[test]
    fn osc9_working_directory_emits_the_raw_path() {
        let output = feed_osc(b"9;9;/abs/path\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(
                AnsiOscType::ConEmuWorkingDirectory("/abs/path".to_owned())
            )]
        );
    }

    #[test]
    fn osc9_working_directory_keeps_quotes_and_semicolons() {
        let output = feed_osc(b"9;9;\"/a;b\"\x1b\\");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(
                AnsiOscType::ConEmuWorkingDirectory("\"/a;b\"".to_owned())
            )]
        );
    }

    #[test]
    fn osc9_working_directory_empty_path_is_forwarded_for_rejection() {
        let output = feed_osc(b"9;9;\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(
                AnsiOscType::ConEmuWorkingDirectory(String::new())
            )]
        );
    }

    #[test]
    fn osc9_working_directory_without_path_is_ignored() {
        assert_eq!(feed_osc(b"9;9\x07"), []);
    }

    #[test]
    fn osc9_working_directory_non_utf8_is_ignored() {
        let mut output = Vec::new();
        super::handle_osc_notify_9(b"9;9;/a\xFF", &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn osc9_text_not_starting_with_a_sub_command_still_notifies() {
        for text in ["12ab", "13;hello", "0;x", "01;x", "Build finished", "10x"] {
            let raw = format!("9;{text}\x07");
            let output = feed_osc(raw.as_bytes());
            let (source, title, body) = expect_notify(&output);
            assert_eq!(source, OscNotifySource::Osc9, "{text:?}");
            assert_eq!(*title, None, "{text:?}");
            assert_eq!(body, text);
        }
    }

    #[test]
    fn osc9_empty_body_no_output() {
        let output = feed_osc(b"9;\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc9_missing_body_no_output() {
        // `OSC 9 ST` with no semicolon — the upstream parser produces a single
        // `9` token; dispatch reaches us but raw_params has no `;`.
        let output = feed_osc(b"9\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    // ── OSC 777 ──────────────────────────────────────────────────────────

    #[test]
    fn osc777_notify_title_body() {
        let output = feed_osc(b"777;notify;Title;Body text\x07");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc777);
        assert_eq!(title.as_deref(), Some("Title"));
        assert_eq!(body, "Body text");
    }

    #[test]
    fn osc777_notify_title_only() {
        let output = feed_osc(b"777;notify;Just a title\x07");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc777);
        assert_eq!(title.as_deref(), Some("Just a title"));
        assert_eq!(body, "");
    }

    #[test]
    fn osc777_body_with_semicolons_preserved() {
        let output = feed_osc(b"777;notify;T;a;b;c\x07");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc777);
        assert_eq!(title.as_deref(), Some("T"));
        assert_eq!(body, "a;b;c");
    }

    #[test]
    fn osc777_without_notify_prefix_is_dropped_with_only_its_length_logged() {
        // Another rxvt-unicode extension name: not a notification.
        let events = crate::log_capture::capture(|| {
            for payload in [
                &b"777;raw message\x07"[..],
                b"777;notify\x07",
                b"777;osc-title;secret text\x07",
            ] {
                assert_eq!(feed_osc(payload), [], "{payload:?}");
            }
        });
        let dropped = events
            .iter()
            .filter(|(_, m)| m.contains("not a notify request"))
            .count();
        assert_eq!(dropped, 3, "{events:?}");
        for (_, text) in &events {
            assert!(
                !text.contains("secret") && !text.contains("raw message"),
                "{text}"
            );
        }
    }

    #[test]
    fn osc777_st_terminator() {
        let output = feed_osc(b"777;notify;T;B\x1b\\");
        let (source, title, body) = expect_notify(&output);
        assert_eq!(source, OscNotifySource::Osc777);
        assert_eq!(title.as_deref(), Some("T"));
        assert_eq!(body, "B");
    }

    #[test]
    fn osc777_empty_notify_no_output() {
        // `notify;` with nothing after it → empty title, empty body → consumed.
        let output = feed_osc(b"777;notify;\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc777_missing_payload_no_output() {
        let output = feed_osc(b"777\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    // ── Direct-call coverage for error branches ──────────────────────────

    #[test]
    fn notify9_non_utf8_direct_call() {
        let mut output = Vec::new();
        let mut raw = b"9;".to_vec();
        raw.extend_from_slice(&[0xFF, 0xFE, 0xFD]);
        super::handle_osc_notify_9(&raw, &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn notify9_missing_semicolon_direct_call() {
        let mut output = Vec::new();
        super::handle_osc_notify_9(b"9", &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn notify777_non_utf8_direct_call() {
        let mut output = Vec::new();
        let mut raw = b"777;".to_vec();
        raw.extend_from_slice(&[0xFF, 0xFE, 0xFD]);
        super::handle_osc_notify_777(&raw, &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn notify777_missing_semicolon_direct_call() {
        let mut output = Vec::new();
        super::handle_osc_notify_777(b"777", &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn parse_777_payload_variants() {
        assert_eq!(
            super::parse_777_payload("notify;T;B"),
            super::Osc777Command::Notify {
                title: "T".to_owned(),
                body: "B".to_owned()
            }
        );
        assert_eq!(
            super::parse_777_payload("notify;T"),
            super::Osc777Command::Notify {
                title: "T".to_owned(),
                body: String::new()
            }
        );
        for other in ["raw body", "notify", "notifyT;B", ""] {
            assert_eq!(
                super::parse_777_payload(other),
                super::Osc777Command::OtherExtension,
                "{other:?}"
            );
        }
    }

    // ── OSC 99 ───────────────────────────────────────────────────────────

    /// Extract the `Osc99Command` from a single-element output, panicking on mismatch.
    fn expect_notify99(output: &[TerminalOutput]) -> &Osc99Command {
        assert_eq!(output.len(), 1, "expected one output, got: {output:?}");
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::Notify99(cmd, _)) => cmd,
            other => panic!("expected Notify99, got: {other:?}"),
        }
    }

    /// Extract the rejected chunk from a single-element output, panicking on
    /// mismatch.
    fn expect_notify99_rejected(output: &[TerminalOutput]) -> &Osc99RejectedChunk {
        assert_eq!(output.len(), 1, "expected one output, got: {output:?}");
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::Notify99Rejected(rejected)) => rejected,
            other => panic!("expected Notify99Rejected, got: {other:?}"),
        }
    }

    #[test]
    fn osc99_title_payload_bel() {
        // 99 ; p=title ; Hello  BEL
        let output = feed_osc(b"99;p=title;Hello\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload_type, Osc99PayloadType::Title);
        assert_eq!(cmd.payload, b"Hello");
    }

    #[test]
    fn osc99_empty_metadata_uses_defaults() {
        // 99 ;; Just a title  BEL  — second `;` immediately → metadata empty
        let output = feed_osc(b"99;;Just a title\x07");
        let cmd = expect_notify99(&output);
        // Default payload type is Title.
        assert_eq!(cmd.payload_type, Osc99PayloadType::Title);
        assert_eq!(cmd.payload, b"Just a title");
    }

    #[test]
    fn osc99_payload_with_semicolons_preserved() {
        // Only the SECOND `;` splits — further `;` in the payload survive.
        // 99 ; p=body ; a;b;c  BEL
        let output = feed_osc(b"99;p=body;a;b;c\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload_type, Osc99PayloadType::Body);
        assert_eq!(cmd.payload, b"a;b;c");
    }

    #[test]
    fn osc99_query_form_no_second_semicolon() {
        // 99 ; i=abc:p=?  BEL  — no second `;`: entire remainder is metadata, payload empty.
        let output = feed_osc(b"99;i=abc:p=?\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload_type, Osc99PayloadType::Query);
        assert_eq!(cmd.id, Some("abc".to_owned()));
        assert_eq!(cmd.payload, b"");
    }

    #[test]
    fn osc99_base64_payload_kept_raw() {
        // The parser leaves base64 undecoded; reassembly decodes the stream.
        // 99 ; e=1 ; SGVsbG8=  BEL
        let output = feed_osc(b"99;e=1;SGVsbG8=\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload, b"SGVsbG8=");
        assert_eq!(cmd.payload_encoding, Osc99PayloadEncoding::Base64);
    }

    #[test]
    fn osc99_plain_payload_has_plain_encoding() {
        let output = feed_osc(b"99;;Hello\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload_encoding, Osc99PayloadEncoding::Plain);
    }

    #[test]
    fn osc99_missing_first_semicolon_no_output() {
        // "99" with no `;` at all — malformed, silently consumed.
        let output = feed_osc(b"99\x07");
        assert!(output.is_empty(), "got: {output:?}");
    }

    #[test]
    fn osc99_bare_metadata_token_is_ignored_and_payload_still_parsed() {
        // "foo" has no `=`: the parser skips it rather than failing the sequence.
        let output = feed_osc(b"99;foo;body\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload_type, Osc99PayloadType::Title);
        assert_eq!(cmd.payload, b"body");
    }

    #[test]
    fn osc99_direct_call_multi_byte_key_is_ignored() {
        // Direct-call test: a multi-char key is skipped, the rest still applies.
        let mut output = Vec::new();
        super::handle_osc_notify_99(b"99;foo=bar:i=x;body", OscTerminator::St, &mut output);
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.id, Some("x".to_owned()));
        assert_eq!(cmd.payload, b"body");
    }

    #[test]
    fn osc99_non_utf8_plain_payload_is_accepted_with_bytes_preserved() {
        let output = feed_osc(b"99;i=1:p=title;\xFF\xFE\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.payload, [0xFF, 0xFE]);
        assert_eq!(cmd.payload_encoding, Osc99PayloadEncoding::Plain);
    }

    #[test]
    fn osc99_illegal_id_characters_are_sanitised() {
        let output = feed_osc(b"99;i=a/b:p=title;x\x07");
        let cmd = expect_notify99(&output);
        assert_eq!(cmd.id, Some("ab".to_owned()));
    }

    #[test]
    fn osc99_too_many_metadata_items_yields_a_rejected_chunk() {
        // 65 items, the id and the not-done marker among them: the sequence
        // is rejected, but its identity survives as a `Notify99Rejected`.
        let mut sequence = b"99;i=mid:d=0:".to_vec();
        sequence.extend(
            vec!["u=1"; MAX_OSC99_METADATA_ITEMS - 1]
                .join(":")
                .into_bytes(),
        );
        sequence.extend_from_slice(b";x\x07");
        let output = feed_osc(&sequence);
        let rejected = expect_notify99_rejected(&output);
        assert_eq!(
            rejected,
            &Osc99RejectedChunk {
                id: Some("mid".to_owned()),
                chunk_state: Osc99ChunkState::More,
            },
            "only the identity of the transfer survives"
        );
    }

    #[test]
    fn osc99_direct_call_oversized_sequence_yields_a_rejected_chunk() {
        // The OSC accumulator caps the body first, so reach the parser's own
        // guard by calling the handler directly.
        let mut raw = b"99;i=1:d=0:p=title;".to_vec();
        raw.extend(std::iter::repeat_n(b'x', MAX_OSC99_SEQUENCE_BYTES));
        let mut output = Vec::new();
        super::handle_osc_notify_99(&raw, OscTerminator::St, &mut output);
        let rejected = expect_notify99_rejected(&output);
        assert_eq!(rejected.id, Some("1".to_owned()));
        assert_eq!(rejected.chunk_state, Osc99ChunkState::More);
    }

    /// A parse failure on an OSC 99 with a huge payload must not copy the
    /// payload into the log: every event stays small.
    #[test]
    fn osc99_parse_error_log_is_bounded() {
        let mut sequence = b"99;".to_vec();
        // Too many metadata items, so the parser rejects it.
        sequence.extend(
            vec!["d=1"; MAX_OSC99_METADATA_ITEMS + 1]
                .join(":")
                .into_bytes(),
        );
        sequence.push(b';');
        sequence.extend(std::iter::repeat_n(0xFFu8, 100_000));
        sequence.push(0x07);

        let events = capture(|| {
            let output = feed_osc(&sequence);
            let _ = expect_notify99_rejected(&output);
        });

        assert!(
            events.iter().any(|(_, text)| text.contains("OSC 99")),
            "the parse error must still be logged: {events:?}"
        );
        for (level, text) in &events {
            assert!(
                text.len() <= 1024,
                "{level} log event is {} bytes; payload must be bounded",
                text.len()
            );
        }
    }
}
