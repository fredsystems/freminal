// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! OSC 7501 — Program Status Protocol parser.
//!
//! ```text
//! OSC 7501 ; key=value(:key=value)* ST     report
//! OSC 7501 ; ? ST                          feature detection
//! ```
//!
//! Specification: the Program Status Protocol, revision 0.4
//! (<https://www.superlogical.com/rex/docs/build/program-status>). The parser
//! turns the body into a typed, fully validated
//! [`ProgramStatusCommand`], or says why it produced none.
//!
//! The rules it applies, in the order it applies them to each `key=value`
//! pair:
//!
//! 1. Whitespace (ASCII space) around the key and the value is removed.
//! 2. A key over [`MAX_PROGRAM_STATUS_KEY_BYTES`], and an `id`, `app`, `msg` or
//!    `title` value over its encoded limit, discards the whole report even when
//!    the pair would otherwise be malformed or unknown: a limit is a hard cap.
//! 3. A pair without `=`, or whose value has a byte outside
//!    `[A-Za-z0-9_.,+/=-]`, is skipped and the rest is still processed. The one
//!    exception is `id`: skipping a bad `id` would address the root record,
//!    which the specification forbids, so a bad `id` ignores the whole report.
//! 4. Unknown keys are ignored. A repeated key takes its last value, but every
//!    occurrence is validated, not only the last.
//! 5. `msg` and `title` are base64 UTF-8 with optional padding; undecodable
//!    base64, invalid UTF-8, or a control character (`U+0000`-`U+001F`,
//!    `U+007F`-`U+009F`) discards the whole report. An empty value is absent.
//!
//! A report is returned only if nothing in it was rejected; the caller applies
//! it afterwards, so a discarded report never touches a record. Failures are
//! described by [`ProgramStatusRejection`], whose text never contains the
//! report's content, so it is safe to log.

use super::osc::MAX_OSC_PROGRAM_STATUS_BYTES;
use freminal_common::base64;
use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::program_status::{
    BlockedKind, MAX_PROGRAM_STATUS_APP_BYTES, MAX_PROGRAM_STATUS_ID_BYTES,
    MAX_PROGRAM_STATUS_KEY_BYTES, MAX_PROGRAM_STATUS_MSG_DECODED_BYTES,
    MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES, MAX_PROGRAM_STATUS_SEQUENCE_BYTES,
    MAX_PROGRAM_STATUS_TITLE_DECODED_BYTES, MAX_PROGRAM_STATUS_TITLE_ENCODED_BYTES,
    PROGRAM_STATUS_FRAMING_BYTES, ProgramStatusApp, ProgramStatusCommand, ProgramStatusId,
    ProgramStatusReport, Progress, ReportedState,
};
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::key_value::{KeyValueError, KeyValueItem, KeyValueSeparator, tokenize};
use std::fmt;
use thiserror::Error;

/// The shortest introducer in front of the pairs: `7501;`. OSC numbers may be
/// written with leading zeros, which only makes the introducer longer.
const MIN_INTRODUCER_BYTES: usize = "7501;".len();

/// Longest body after `7501;`, in bytes.
///
/// The specification caps the whole sequence at 4096 bytes. That includes the
/// four bytes of `ESC ]` and `ESC \` (which the OSC layer has already removed)
/// and the introducer, so what is left for the pairs is 4096 - 4 - 5 = 4087.
pub const MAX_PROGRAM_STATUS_BODY_BYTES: usize =
    MAX_PROGRAM_STATUS_SEQUENCE_BYTES - PROGRAM_STATUS_FRAMING_BYTES - MIN_INTRODUCER_BYTES;

/// Most `key=value` items read from one report.
///
/// Every item needs at least one byte, and consecutive items one separator
/// byte, so `n` items take at least `2n - 1` bytes. The most a legal body can
/// hold is therefore `ceil(MAX_PROGRAM_STATUS_BODY_BYTES / 2)`. A legal report
/// can never reach this cap; it is defence in depth for callers that hand the
/// parser a body the OSC layer did not bound.
pub const MAX_PROGRAM_STATUS_ITEMS: usize = MAX_PROGRAM_STATUS_BODY_BYTES.div_ceil(2);

/// Which free-text or identifier field a rejection concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramStatusField {
    /// The `id` key.
    Id,
    /// The `app` key.
    App,
    /// The `title` key.
    Title,
    /// The `msg` key.
    Msg,
}

impl fmt::Display for ProgramStatusField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Id => "id",
            Self::App => "app",
            Self::Title => "title",
            Self::Msg => "msg",
        })
    }
}

/// Why a sequence produced no [`ProgramStatusCommand`]. None of the messages
/// carries any content from the sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProgramStatusRejection {
    /// The body is longer than [`MAX_PROGRAM_STATUS_BODY_BYTES`].
    #[error("sequence over the size limit ({len} body bytes)")]
    SequenceTooLong {
        /// The body length.
        len: usize,
    },
    /// More items than the parser's cap.
    #[error("more than {max} items")]
    TooManyItems {
        /// The item cap that was exceeded.
        max: usize,
    },
    /// A key longer than [`MAX_PROGRAM_STATUS_KEY_BYTES`].
    #[error("key over the size limit ({len} bytes)")]
    KeyTooLong {
        /// The key length.
        len: usize,
    },
    /// A value longer than its encoded limit.
    #[error("{field} value over the size limit ({len} bytes)")]
    ValueTooLong {
        /// The field whose value was too long.
        field: ProgramStatusField,
        /// The value length.
        len: usize,
    },
    /// A `msg` or `title` that decodes to more than its decoded limit.
    #[error("{field} over the decoded size limit ({len} bytes)")]
    DecodedTooLong {
        /// The field that decoded too long.
        field: ProgramStatusField,
        /// The decoded length.
        len: usize,
    },
    /// An `id` that does not match the id grammar. It is never treated as the
    /// root record.
    #[error("malformed id")]
    MalformedId,
    /// A `msg` or `title` that is not valid base64.
    #[error("{field} is not valid base64")]
    InvalidBase64 {
        /// The field that did not decode.
        field: ProgramStatusField,
    },
    /// A `msg` or `title` whose decoded bytes are not UTF-8.
    #[error("{field} is not valid UTF-8")]
    InvalidUtf8 {
        /// The field that is not UTF-8.
        field: ProgramStatusField,
    },
    /// A `msg` or `title` containing a control character.
    #[error("{field} contains a control character")]
    ControlCharacter {
        /// The field that held a control character.
        field: ProgramStatusField,
    },
    /// No usable `state`.
    #[error("missing state")]
    MissingState,
    /// A `state` this terminal does not recognise.
    #[error("unknown state")]
    UnknownState,
}

/// Whether `byte` is in the value set `[A-Za-z0-9_.,+/=-]`.
const fn is_value_byte(byte: u8) -> bool {
    matches!(
        byte,
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b',' | b'+' | b'/' | b'=' | b'-'
    )
}

/// Whether every byte of `value` is in the value set.
fn is_value_set(value: &[u8]) -> bool {
    value.iter().copied().all(is_value_byte)
}

/// `bytes` without leading and trailing ASCII spaces.
fn trim_spaces(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|&b| b != b' ').unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(start, |p| p + 1);
    bytes.get(start..end).unwrap_or_default()
}

/// Parse a `progress` value: a plain decimal integer `0..=100`. Anything else
/// (signs, spaces, text, out of range) is indeterminate.
fn parse_progress(value: &[u8]) -> Progress {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return Progress::Indeterminate;
    }
    std::str::from_utf8(value)
        .ok()
        .and_then(|text| text.parse::<u8>().ok())
        .and_then(Progress::from_percent)
        .unwrap_or(Progress::Indeterminate)
}

/// Decode a `msg` or `title` value into text. The encoded size has already
/// been checked against its limit; an empty result is absent.
fn decode_text(
    field: ProgramStatusField,
    value: &[u8],
    max_decoded: usize,
) -> Result<Option<String>, ProgramStatusRejection> {
    let decoded =
        base64::decode(value).map_err(|_| ProgramStatusRejection::InvalidBase64 { field })?;
    if decoded.len() > max_decoded {
        return Err(ProgramStatusRejection::DecodedTooLong {
            field,
            len: decoded.len(),
        });
    }
    let text =
        String::from_utf8(decoded).map_err(|_| ProgramStatusRejection::InvalidUtf8 { field })?;
    if text.chars().any(char::is_control) {
        return Err(ProgramStatusRejection::ControlCharacter { field });
    }
    Ok(if text.is_empty() { None } else { Some(text) })
}

/// What the pairs of one report said, last value winning.
#[derive(Default)]
struct Pairs<'a> {
    state: Option<&'a [u8]>,
    id: Option<ProgramStatusId>,
    kind: Option<BlockedKind>,
    progress: Option<Progress>,
    app: Option<ProgramStatusApp>,
    title: Option<String>,
    msg: Option<String>,
}

impl<'a> Pairs<'a> {
    /// Check and record one trimmed pair.
    fn apply(&mut self, key: &[u8], value: &'a [u8]) -> Result<(), ProgramStatusRejection> {
        if key.len() > MAX_PROGRAM_STATUS_KEY_BYTES {
            return Err(ProgramStatusRejection::KeyTooLong { len: key.len() });
        }

        match key {
            b"state" => {
                if is_value_set(value) {
                    self.state = Some(value);
                }
            }
            b"id" => {
                if value.len() > MAX_PROGRAM_STATUS_ID_BYTES {
                    return Err(ProgramStatusRejection::ValueTooLong {
                        field: ProgramStatusField::Id,
                        len: value.len(),
                    });
                }
                if !is_value_set(value) {
                    return Err(ProgramStatusRejection::MalformedId);
                }
                self.id =
                    Some(ProgramStatusId::parse(value).ok_or(ProgramStatusRejection::MalformedId)?);
            }
            b"kind" => {
                if is_value_set(value) {
                    self.kind = BlockedKind::parse(value);
                }
            }
            b"progress" => {
                if is_value_set(value) {
                    self.progress = Some(parse_progress(value));
                }
            }
            b"app" => {
                if value.len() > MAX_PROGRAM_STATUS_APP_BYTES {
                    return Err(ProgramStatusRejection::ValueTooLong {
                        field: ProgramStatusField::App,
                        len: value.len(),
                    });
                }
                if is_value_set(value) {
                    self.app = ProgramStatusApp::parse(value);
                }
            }
            b"title" => {
                if value.len() > MAX_PROGRAM_STATUS_TITLE_ENCODED_BYTES {
                    return Err(ProgramStatusRejection::ValueTooLong {
                        field: ProgramStatusField::Title,
                        len: value.len(),
                    });
                }
                if is_value_set(value) {
                    self.title = decode_text(
                        ProgramStatusField::Title,
                        value,
                        MAX_PROGRAM_STATUS_TITLE_DECODED_BYTES,
                    )?;
                }
            }
            b"msg" => {
                if value.len() > MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES {
                    return Err(ProgramStatusRejection::ValueTooLong {
                        field: ProgramStatusField::Msg,
                        len: value.len(),
                    });
                }
                if is_value_set(value) {
                    self.msg = decode_text(
                        ProgramStatusField::Msg,
                        value,
                        MAX_PROGRAM_STATUS_MSG_DECODED_BYTES,
                    )?;
                }
            }
            // Unknown keys are ignored: this is how the protocol is extended.
            _ => {}
        }
        Ok(())
    }

    /// The report these pairs describe.
    fn into_report(self) -> Result<ProgramStatusReport, ProgramStatusRejection> {
        let state = self.state.ok_or(ProgramStatusRejection::MissingState)?;
        let progress = self.progress.unwrap_or(Progress::Indeterminate);
        let state = match state {
            b"clear" => return Ok(ProgramStatusReport::Clear { id: self.id }),
            b"idle" => ReportedState::Idle,
            b"working" => ReportedState::Working { progress },
            // `kind` is honoured only on `blocked`, `progress` only on
            // `working` and `blocked`; on any other state they are dropped
            // here, so they cannot appear on a report that must not carry them.
            b"blocked" => ReportedState::Blocked {
                kind: self.kind,
                progress,
            },
            b"done" => ReportedState::Done,
            b"error" => ReportedState::Error,
            _ => return Err(ProgramStatusRejection::UnknownState),
        };
        Ok(ProgramStatusReport::Set {
            id: self.id,
            state,
            app: self.app,
            title: self.title,
            msg: self.msg,
        })
    }
}

/// Parse the part of an `OSC 7501` body after `7501;`.
///
/// # Errors
///
/// Returns the [`ProgramStatusRejection`] describing why the sequence produced
/// no command: it was over a limit, carried undecodable or control-character
/// text, had a malformed `id`, or had no usable `state`.
pub fn parse_program_status(body: &[u8]) -> Result<ProgramStatusCommand, ProgramStatusRejection> {
    parse_with_item_cap(body, MAX_PROGRAM_STATUS_ITEMS)
}

/// [`parse_program_status`] with an explicit item cap, so the cap's own
/// rejection can be tested without a body the size limit would stop first.
fn parse_with_item_cap(
    body: &[u8],
    max_items: usize,
) -> Result<ProgramStatusCommand, ProgramStatusRejection> {
    if body.len() > MAX_PROGRAM_STATUS_BODY_BYTES {
        return Err(ProgramStatusRejection::SequenceTooLong { len: body.len() });
    }

    if trim_spaces(body) == b"?" {
        return Ok(ProgramStatusCommand::Query);
    }

    let mut pairs = Pairs::default();
    for item in tokenize(body, KeyValueSeparator::Colon, max_items) {
        match item {
            Ok(KeyValueItem::Pair { key, value }) => {
                pairs.apply(trim_spaces(key), trim_spaces(value))?;
            }
            // A segment without `=` is a malformed pair: skipped.
            Ok(KeyValueItem::Bare(_)) => {}
            Err(KeyValueError::TooManyItems { max }) => {
                return Err(ProgramStatusRejection::TooManyItems { max });
            }
        }
    }

    pairs.into_report().map(ProgramStatusCommand::Report)
}

/// Handle OSC 7501 from the raw body (`7501[;pairs]`, terminator stripped).
///
/// A valid report or query is pushed as [`AnsiOscType::ProgramStatus`]. A
/// sequence that is rejected, or that has no body, pushes nothing and leaves a
/// `debug!` line holding the reason and the body length, never the content.
///
/// `terminator` is how the sequence ended; a query's reply ends with it.
pub(super) fn handle_osc_program_status(
    raw_params: &[u8],
    terminator: OscTerminator,
    output: &mut Vec<TerminalOutput>,
) {
    // The OSC layer drops a 7501 body over this cap, measured on its true
    // length even when a zero-padded number was kept in compact form. This
    // check is defence in depth: it measures the body as received here.
    if raw_params.len() > MAX_OSC_PROGRAM_STATUS_BYTES {
        tracing::debug!(
            "OSC 7501: sequence over the size cap ignored: sequence length {}",
            raw_params.len()
        );
        return;
    }
    let Some(body) = raw_params
        .iter()
        .position(|&b| b == b';')
        .and_then(|sep| raw_params.get(sep + 1..))
    else {
        tracing::debug!(
            "OSC 7501: sequence without a body ignored: sequence length {}",
            raw_params.len()
        );
        return;
    };

    match parse_program_status(body) {
        Ok(command) => output.push(TerminalOutput::OscResponse(AnsiOscType::ProgramStatus(
            command, terminator,
        ))),
        Err(reason) => {
            tracing::debug!(
                "OSC 7501: sequence not applied ({reason}): body length {}",
                body.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::FreminalAnsiParser;
    use freminal_common::buffer_states::program_status::{
        MAX_PROGRAM_STATUS_ID_DEPTH, MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES,
    };

    fn parse(body: &str) -> Result<ProgramStatusCommand, ProgramStatusRejection> {
        parse_program_status(body.as_bytes())
    }

    fn b64(text: &str) -> String {
        base64::encode(text.as_bytes())
    }

    /// A `Set` report for the root record, with no app, title or message.
    fn plain(state: ReportedState) -> ProgramStatusCommand {
        ProgramStatusCommand::Report(ProgramStatusReport::Set {
            id: None,
            state,
            app: None,
            title: None,
            msg: None,
        })
    }

    fn set(body: &str) -> (ReportedState, ProgramStatusReport) {
        match parse(body) {
            Ok(ProgramStatusCommand::Report(report @ ProgramStatusReport::Set { state, .. })) => {
                (state, report)
            }
            other => panic!("expected a Set report for {body:?}, got {other:?}"),
        }
    }

    fn id(text: &str) -> Option<ProgramStatusId> {
        ProgramStatusId::parse(text.as_bytes())
    }

    // ── Query ───────────────────────────────────────────────────────────────

    #[test]
    fn query_parses() {
        assert_eq!(parse("?"), Ok(ProgramStatusCommand::Query));
        assert_eq!(parse("  ?  "), Ok(ProgramStatusCommand::Query));
    }

    #[test]
    fn query_must_be_exactly_a_question_mark() {
        // Anything else is a report, and none of these has a usable state.
        for body in ["", "??", "?:", "?=1", "x?", "? ?"] {
            assert_eq!(
                parse(body),
                Err(ProgramStatusRejection::MissingState),
                "{body:?}"
            );
        }
        // A `?` among real pairs is just a bare segment, which is skipped.
        assert_eq!(parse("?:state=idle"), Ok(plain(ReportedState::Idle)));
    }

    // ── States ──────────────────────────────────────────────────────────────

    #[test]
    fn every_state_parses() {
        for (text, state) in [
            ("idle", ReportedState::Idle),
            (
                "working",
                ReportedState::Working {
                    progress: Progress::Indeterminate,
                },
            ),
            (
                "blocked",
                ReportedState::Blocked {
                    kind: None,
                    progress: Progress::Indeterminate,
                },
            ),
            ("done", ReportedState::Done),
            ("error", ReportedState::Error),
        ] {
            assert_eq!(parse(&format!("state={text}")), Ok(plain(state)), "{text}");
        }
    }

    #[test]
    fn clear_parses_with_and_without_id() {
        assert_eq!(
            parse("state=clear"),
            Ok(ProgramStatusCommand::Report(ProgramStatusReport::Clear {
                id: None
            }))
        );
        assert_eq!(
            parse("state=clear:id=build/test"),
            Ok(ProgramStatusCommand::Report(ProgramStatusReport::Clear {
                id: id("build/test")
            }))
        );
    }

    #[test]
    fn clear_ignores_its_other_keys() {
        assert_eq!(
            parse(&format!("state=clear:app=x:msg={}:kind=auth", b64("hi"))),
            Ok(ProgramStatusCommand::Report(ProgramStatusReport::Clear {
                id: None
            }))
        );
    }

    #[test]
    fn missing_state_is_rejected() {
        for body in ["", "app=cargo", "id=a", "msg=aGk=", "state"] {
            assert_eq!(
                parse(body),
                Err(ProgramStatusRejection::MissingState),
                "{body:?}"
            );
        }
    }

    #[test]
    fn unknown_state_is_rejected_not_defaulted() {
        for body in [
            "state=",
            "state=paused",
            "state=IDLE",
            "state=idle,done",
            "state=future:app=x",
        ] {
            assert_eq!(
                parse(body),
                Err(ProgramStatusRejection::UnknownState),
                "{body:?}"
            );
        }
    }

    #[test]
    fn last_state_wins() {
        assert_eq!(
            parse("state=done:state=error"),
            Ok(plain(ReportedState::Error))
        );
        // A later malformed state pair is skipped, so the earlier one stands.
        assert_eq!(
            parse("state=done:state=a b"),
            Ok(plain(ReportedState::Done))
        );
    }

    // ── kind and progress are tied to their states ──────────────────────────

    #[test]
    fn kind_is_honoured_only_with_blocked() {
        for (kind_text, kind) in [
            ("permission", BlockedKind::Permission),
            ("question", BlockedKind::Question),
            ("auth", BlockedKind::Auth),
        ] {
            let (state, _) = set(&format!("state=blocked:kind={kind_text}"));
            assert_eq!(
                state,
                ReportedState::Blocked {
                    kind: Some(kind),
                    progress: Progress::Indeterminate
                }
            );
        }
        for state in ["idle", "working", "done", "error"] {
            let with_kind = parse(&format!("state={state}:kind=auth"));
            let without = parse(&format!("state={state}"));
            assert_eq!(with_kind, without, "{state}");
        }
    }

    #[test]
    fn unknown_kind_is_absent() {
        for kind in ["other", "AUTH", "", "auth ?"] {
            let (state, _) = set(&format!("state=blocked:kind={kind}"));
            assert_eq!(
                state,
                ReportedState::Blocked {
                    kind: None,
                    progress: Progress::Indeterminate
                },
                "{kind:?}"
            );
        }
        // Last value wins, and an unknown last value clears an earlier one.
        let (state, _) = set("state=blocked:kind=auth:kind=nope");
        assert_eq!(
            state,
            ReportedState::Blocked {
                kind: None,
                progress: Progress::Indeterminate
            }
        );
    }

    #[test]
    fn progress_is_honoured_only_with_working_and_blocked() {
        let (state, _) = set("state=working:progress=40");
        assert_eq!(
            state,
            ReportedState::Working {
                progress: Progress::Percent(40)
            }
        );
        let (state, _) = set("state=blocked:progress=7");
        assert_eq!(
            state,
            ReportedState::Blocked {
                kind: None,
                progress: Progress::Percent(7)
            }
        );
        for state in ["idle", "done", "error"] {
            assert_eq!(
                parse(&format!("state={state}:progress=40")),
                parse(&format!("state={state}")),
                "{state}"
            );
        }
    }

    #[test]
    fn progress_boundaries_and_unusable_values() {
        for (text, expected) in [
            ("0", Progress::Percent(0)),
            ("100", Progress::Percent(100)),
            ("007", Progress::Percent(7)),
            ("101", Progress::Indeterminate),
            ("255", Progress::Indeterminate),
            ("256", Progress::Indeterminate),
            ("99999999999999999999", Progress::Indeterminate),
            ("-1", Progress::Indeterminate),
            ("+5", Progress::Indeterminate),
            ("5.5", Progress::Indeterminate),
            ("1,5", Progress::Indeterminate),
            ("fast", Progress::Indeterminate),
            ("", Progress::Indeterminate),
        ] {
            let (state, _) = set(&format!("state=working:progress={text}"));
            assert_eq!(
                state,
                ReportedState::Working { progress: expected },
                "{text:?}"
            );
        }
    }

    // ── Pair grammar ────────────────────────────────────────────────────────

    #[test]
    fn whitespace_around_keys_and_values_is_removed() {
        assert_eq!(
            parse(" state = idle : app = cargo "),
            Ok(ProgramStatusCommand::Report(ProgramStatusReport::Set {
                id: None,
                state: ReportedState::Idle,
                app: ProgramStatusApp::parse(b"cargo"),
                title: None,
                msg: None,
            }))
        );
    }

    #[test]
    fn malformed_pairs_are_skipped_and_the_rest_applies() {
        for body in [
            "junk:state=idle",
            "=:state=idle",
            "state=idle:=x",
            "state=idle:bare",
            "state=idle:Key=1",
            "state=idle:k=a b",
            "state=idle:k=é",
            "state=idle:k=a;b",
            "::state=idle::",
        ] {
            assert_eq!(parse(body), Ok(plain(ReportedState::Idle)), "{body:?}");
        }
    }

    #[test]
    fn a_skipped_malformed_pair_does_not_overwrite_an_earlier_value() {
        // The second `app` has a space, so it is skipped and the first stands.
        let (_, report) = set("state=idle:app=first:app=two words");
        let ProgramStatusReport::Set { app, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(app, ProgramStatusApp::parse(b"first"));
    }

    #[test]
    fn unknown_keys_are_ignored() {
        assert_eq!(
            parse("state=idle:future=whatever:x=1:another=,"),
            Ok(plain(ReportedState::Idle))
        );
    }

    #[test]
    fn duplicate_keys_last_value_wins() {
        let (_, report) = set(&format!(
            "state=idle:app=one:app=two:title={}:title={}:msg={}:msg={}",
            b64("t1"),
            b64("t2"),
            b64("m1"),
            b64("m2")
        ));
        assert_eq!(
            report,
            ProgramStatusReport::Set {
                id: None,
                state: ReportedState::Idle,
                app: ProgramStatusApp::parse(b"two"),
                title: Some("t2".to_owned()),
                msg: Some("m2".to_owned()),
            }
        );
        let (_, report) = set("state=idle:id=a:id=b");
        let ProgramStatusReport::Set { id: got, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(got, id("b"));
    }

    #[test]
    fn every_occurrence_of_a_duplicated_key_is_validated() {
        // The winning (last) value is fine; the first is over its limit or bad.
        let long_app = "a".repeat(MAX_PROGRAM_STATUS_APP_BYTES + 1);
        assert!(matches!(
            parse(&format!("state=idle:app={long_app}:app=ok")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::App,
                ..
            })
        ));
        assert_eq!(
            parse(&format!("state=idle:msg=!!!!:msg={}", b64("ok"))),
            Ok(set_with_msg("ok")),
            "a malformed pair is skipped, not validated as base64"
        );
        assert_eq!(
            parse(&format!("state=idle:msg={}:msg={}", b64("a\nb"), b64("ok"))),
            Err(ProgramStatusRejection::ControlCharacter {
                field: ProgramStatusField::Msg
            })
        );
        assert_eq!(
            parse("state=idle:msg=A:msg=aGk="),
            Err(ProgramStatusRejection::InvalidBase64 {
                field: ProgramStatusField::Msg
            })
        );
        assert_eq!(
            parse("state=idle:id=a b:id=ok"),
            Err(ProgramStatusRejection::MalformedId)
        );
    }

    fn set_with_msg(msg: &str) -> ProgramStatusCommand {
        ProgramStatusCommand::Report(ProgramStatusReport::Set {
            id: None,
            state: ReportedState::Idle,
            app: None,
            title: None,
            msg: Some(msg.to_owned()),
        })
    }

    // ── Keys ────────────────────────────────────────────────────────────────

    #[test]
    fn key_length_boundary() {
        let at = "k".repeat(MAX_PROGRAM_STATUS_KEY_BYTES);
        assert_eq!(
            parse(&format!("state=idle:{at}=1")),
            Ok(plain(ReportedState::Idle))
        );
        let over = "k".repeat(MAX_PROGRAM_STATUS_KEY_BYTES + 1);
        assert_eq!(
            parse(&format!("state=idle:{over}=1")),
            Err(ProgramStatusRejection::KeyTooLong {
                len: MAX_PROGRAM_STATUS_KEY_BYTES + 1
            })
        );
    }

    #[test]
    fn an_over_long_key_discards_the_report_even_when_malformed() {
        // Uppercase, so it would be skipped as malformed, but the limit comes
        // first.
        let over = "K".repeat(MAX_PROGRAM_STATUS_KEY_BYTES + 1);
        assert!(matches!(
            parse(&format!("state=idle:{over}=1")),
            Err(ProgramStatusRejection::KeyTooLong { .. })
        ));
        // A bare segment has no key, so it is only skipped.
        assert_eq!(
            parse(&format!("state=idle:{over}")),
            Ok(plain(ReportedState::Idle))
        );
    }

    // ── app ─────────────────────────────────────────────────────────────────

    #[test]
    fn app_length_boundary() {
        let at = "a".repeat(MAX_PROGRAM_STATUS_APP_BYTES);
        let (_, report) = set(&format!("state=idle:app={at}"));
        let ProgramStatusReport::Set { app, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(app, ProgramStatusApp::parse(at.as_bytes()));

        let over = "a".repeat(MAX_PROGRAM_STATUS_APP_BYTES + 1);
        assert_eq!(
            parse(&format!("state=idle:app={over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::App,
                len: MAX_PROGRAM_STATUS_APP_BYTES + 1
            })
        );
    }

    #[test]
    fn app_outside_its_set_or_empty_is_absent() {
        // `,` and `=` and `/` are in the value set but not the app set.
        for app in ["", "a,b", "a/b", "a=b"] {
            let (_, report) = set(&format!("state=idle:app={app}"));
            let ProgramStatusReport::Set { app: got, .. } = report else {
                panic!("expected Set");
            };
            assert_eq!(got, None, "{app:?}");
        }
    }

    #[test]
    fn app_is_kept_on_every_state() {
        for state in ["idle", "working", "blocked", "done", "error"] {
            let (_, report) = set(&format!("state={state}:app=cargo"));
            let ProgramStatusReport::Set { app, .. } = report else {
                panic!("expected Set");
            };
            assert_eq!(app, ProgramStatusApp::parse(b"cargo"), "{state}");
        }
    }

    // ── id ──────────────────────────────────────────────────────────────────

    #[test]
    fn id_is_parsed_into_the_report() {
        let (_, report) = set("state=idle:id=build/test");
        let ProgramStatusReport::Set { id: got, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(got, id("build/test"));
    }

    #[test]
    fn malformed_id_ignores_the_report_and_never_falls_back_to_root() {
        for body in [
            "state=idle:id=",
            "state=idle:id=/",
            "state=idle:id=a//b",
            "state=idle:id=a/",
            "state=idle:id=/a",
            "state=idle:id=a b",
            "state=idle:id=a,b",
            "state=idle:id=a=b",
            "state=idle:id=é",
            "state=clear:id=a//b",
        ] {
            assert_eq!(
                parse(body),
                Err(ProgramStatusRejection::MalformedId),
                "{body:?}"
            );
        }
    }

    #[test]
    fn id_segment_depth_and_total_boundaries() {
        let seg_at = "s".repeat(MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES);
        assert!(parse(&format!("state=idle:id={seg_at}")).is_ok());
        let seg_over = "s".repeat(MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES + 1);
        assert_eq!(
            parse(&format!("state=idle:id={seg_over}")),
            Err(ProgramStatusRejection::MalformedId)
        );

        let depth_at = ["d"; MAX_PROGRAM_STATUS_ID_DEPTH].join("/");
        assert!(parse(&format!("state=idle:id={depth_at}")).is_ok());
        let depth_over = ["d"; MAX_PROGRAM_STATUS_ID_DEPTH + 1].join("/");
        assert_eq!(
            parse(&format!("state=idle:id={depth_over}")),
            Err(ProgramStatusRejection::MalformedId)
        );

        let fixed = 3 * (MAX_PROGRAM_STATUS_ID_SEGMENT_BYTES + 1);
        let last = "t".repeat(MAX_PROGRAM_STATUS_ID_BYTES - fixed);
        let total_at = format!("{seg_at}/{seg_at}/{seg_at}/{last}");
        assert_eq!(total_at.len(), MAX_PROGRAM_STATUS_ID_BYTES);
        assert!(parse(&format!("state=idle:id={total_at}")).is_ok());
        let total_over = format!("{total_at}t");
        assert_eq!(
            parse(&format!("state=idle:id={total_over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::Id,
                len: MAX_PROGRAM_STATUS_ID_BYTES + 1
            })
        );
    }

    #[test]
    fn an_over_long_id_discards_the_report_even_when_it_would_be_malformed() {
        let over = format!("{}é", "a".repeat(MAX_PROGRAM_STATUS_ID_BYTES));
        assert!(matches!(
            parse(&format!("state=idle:id={over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::Id,
                ..
            })
        ));
    }

    // ── msg and title ───────────────────────────────────────────────────────

    #[test]
    fn msg_and_title_decode_and_padding_is_optional() {
        for (encoded, text) in [
            ("aGk=", "hi"),
            ("aGk", "hi"),
            ("aGVsbG8=", "hello"),
            ("aGVsbG8", "hello"),
            ("w6k=", "é"),
            ("4pyT", "✓"),
        ] {
            let (_, report) = set(&format!("state=done:msg={encoded}:title={encoded}"));
            let ProgramStatusReport::Set { msg, title, .. } = report else {
                panic!("expected Set");
            };
            assert_eq!(msg.as_deref(), Some(text), "{encoded}");
            assert_eq!(title.as_deref(), Some(text), "{encoded}");
        }
    }

    #[test]
    fn empty_msg_and_title_are_absent() {
        for body in ["state=idle:msg=:title=", "state=idle:msg= :title= "] {
            assert_eq!(parse(body), Ok(plain(ReportedState::Idle)), "{body:?}");
        }
        // Padding with nothing to pad is bad base64, not an empty value.
        assert_eq!(
            parse("state=idle:msg===="),
            Err(ProgramStatusRejection::InvalidBase64 {
                field: ProgramStatusField::Msg
            })
        );
    }

    #[test]
    fn an_empty_later_msg_replaces_an_earlier_one_with_absent() {
        assert_eq!(
            parse(&format!("state=idle:msg={}:msg=", b64("hi"))),
            Ok(plain(ReportedState::Idle))
        );
    }

    #[test]
    fn msg_encoded_length_boundary() {
        // 2048 bytes encode (padded) to exactly 2732 characters.
        let text = "a".repeat(MAX_PROGRAM_STATUS_MSG_DECODED_BYTES);
        let at = b64(&text);
        assert_eq!(at.len(), MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES);
        let (_, report) = set(&format!("state=idle:msg={at}"));
        let ProgramStatusReport::Set { msg, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(msg.as_deref(), Some(text.as_str()));

        let over = format!("{at}A");
        assert_eq!(
            parse(&format!("state=idle:msg={over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::Msg,
                len: MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES + 1
            })
        );
    }

    #[test]
    fn msg_decoded_length_boundary() {
        // 2049 bytes encode to exactly 2732 characters (no padding): inside the
        // encoded limit, one byte over the decoded one.
        let over = "a".repeat(MAX_PROGRAM_STATUS_MSG_DECODED_BYTES + 1);
        let encoded = b64(&over);
        assert_eq!(encoded.len(), MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES);
        assert_eq!(
            parse(&format!("state=idle:msg={encoded}")),
            Err(ProgramStatusRejection::DecodedTooLong {
                field: ProgramStatusField::Msg,
                len: MAX_PROGRAM_STATUS_MSG_DECODED_BYTES + 1
            })
        );
    }

    #[test]
    fn title_length_boundaries() {
        // 192 bytes encode to exactly 256 characters.
        let text = "t".repeat(MAX_PROGRAM_STATUS_TITLE_DECODED_BYTES);
        let at = b64(&text);
        assert_eq!(at.len(), MAX_PROGRAM_STATUS_TITLE_ENCODED_BYTES);
        let (_, report) = set(&format!("state=idle:title={at}"));
        let ProgramStatusReport::Set { title, .. } = report else {
            panic!("expected Set");
        };
        assert_eq!(title.as_deref(), Some(text.as_str()));

        let over = format!("{at}A");
        assert_eq!(
            parse(&format!("state=idle:title={over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::Title,
                len: MAX_PROGRAM_STATUS_TITLE_ENCODED_BYTES + 1
            })
        );
    }

    #[test]
    fn an_over_long_text_value_discards_the_report_even_when_malformed() {
        // A byte outside the value set would normally skip the pair; the
        // encoded limit is checked first.
        let over = format!("{}!", "A".repeat(MAX_PROGRAM_STATUS_MSG_ENCODED_BYTES));
        assert!(matches!(
            parse(&format!("state=idle:msg={over}")),
            Err(ProgramStatusRejection::ValueTooLong {
                field: ProgramStatusField::Msg,
                ..
            })
        ));
    }

    #[test]
    fn bad_base64_discards_the_whole_report() {
        for encoded in ["A", "AAAAA", "a=b=", "aG=k", "====x"] {
            for field in ["msg", "title"] {
                assert!(
                    matches!(
                        parse(&format!("state=done:app=x:{field}={encoded}")),
                        Err(ProgramStatusRejection::InvalidBase64 { .. })
                    ),
                    "{field}={encoded}"
                );
            }
        }
    }

    #[test]
    fn interior_padding_discards_the_whole_report() {
        // `YQ==Yg==` is two padded quanta concatenated ("a" then "b"). The
        // one-shot decoder allows padding only at the very end, so the whole
        // report is discarded rather than decoded as "ab".
        for field in ["msg", "title"] {
            assert_eq!(
                parse(&format!("state=done:app=cargo:{field}=YQ==Yg==")),
                Err(ProgramStatusRejection::InvalidBase64 {
                    field: if field == "msg" {
                        ProgramStatusField::Msg
                    } else {
                        ProgramStatusField::Title
                    }
                }),
                "{field}"
            );
        }
        // The same text with padding only at the end is accepted.
        assert_eq!(parse("state=idle:msg=YWI="), Ok(set_with_msg("ab")));
    }

    #[test]
    fn a_text_value_with_a_byte_outside_the_value_set_is_a_skipped_pair() {
        // `!` is outside the value set, so this is a malformed pair, not bad
        // base64: skipped, and the report still applies.
        assert_eq!(parse("state=idle:msg=a!b"), Ok(plain(ReportedState::Idle)));
        assert_eq!(
            parse("state=idle:title=a b"),
            Ok(plain(ReportedState::Idle))
        );
    }

    #[test]
    fn invalid_utf8_discards_the_whole_report() {
        let bad = base64::encode(&[0xff, 0xfe]);
        for field in ["msg", "title"] {
            assert!(matches!(
                parse(&format!("state=idle:{field}={bad}")),
                Err(ProgramStatusRejection::InvalidUtf8 { .. })
            ));
        }
    }

    #[test]
    fn control_characters_discard_the_whole_report() {
        for ch in [
            '\u{0}', '\u{1}', '\t', '\n', '\r', '\u{1b}', '\u{1f}', '\u{7f}', '\u{80}', '\u{85}',
            '\u{9f}',
        ] {
            let text = format!("a{ch}b");
            for field in ["msg", "title"] {
                assert!(
                    matches!(
                        parse(&format!("state=done:{field}={}", b64(&text))),
                        Err(ProgramStatusRejection::ControlCharacter { .. })
                    ),
                    "U+{:04X} in {field}",
                    u32::from(ch)
                );
            }
        }
        // The neighbours that are not control characters are accepted.
        for ch in ['\u{20}', '\u{7e}', '\u{a0}', '\u{ad}'] {
            let text = format!("a{ch}b");
            let (_, report) = set(&format!("state=done:msg={}", b64(&text)));
            let ProgramStatusReport::Set { msg, .. } = report else {
                panic!("expected Set");
            };
            assert_eq!(
                msg.as_deref(),
                Some(text.as_str()),
                "U+{:04X}",
                u32::from(ch)
            );
        }
    }

    #[test]
    fn a_discarded_report_yields_nothing_even_if_other_pairs_were_fine() {
        let result = parse(&format!(
            "state=done:app=cargo:id=a/b:msg={}:title=!!",
            b64("fine")
        ));
        assert!(result.is_ok(), "malformed title pair alone is skipped");
        let result = parse(&format!(
            "state=done:app=cargo:id=a/b:msg={}:title=AAAAA",
            b64("fine")
        ));
        assert_eq!(
            result,
            Err(ProgramStatusRejection::InvalidBase64 {
                field: ProgramStatusField::Title
            })
        );
    }

    // ── Whole-sequence caps ─────────────────────────────────────────────────

    /// `state=idle:pad=yyy...` of exactly `len` bytes.
    fn body_of_len(len: usize) -> String {
        let prefix = "state=idle:pad=";
        format!("{prefix}{}", "y".repeat(len - prefix.len()))
    }

    #[test]
    fn body_length_boundary() {
        assert_eq!(MAX_PROGRAM_STATUS_BODY_BYTES, 4087);
        let at = body_of_len(MAX_PROGRAM_STATUS_BODY_BYTES);
        assert_eq!(at.len(), MAX_PROGRAM_STATUS_BODY_BYTES);
        assert_eq!(parse(&at), Ok(plain(ReportedState::Idle)));

        let over = body_of_len(MAX_PROGRAM_STATUS_BODY_BYTES + 1);
        assert_eq!(
            parse(&over),
            Err(ProgramStatusRejection::SequenceTooLong {
                len: MAX_PROGRAM_STATUS_BODY_BYTES + 1
            })
        );
    }

    #[test]
    fn item_cap_covers_every_legal_body() {
        // `n` items take at least `2n - 1` bytes, so a body of the maximum
        // size cannot hold more items than the cap.
        const {
            assert!(2 * MAX_PROGRAM_STATUS_ITEMS > MAX_PROGRAM_STATUS_BODY_BYTES);
            assert!(2 * (MAX_PROGRAM_STATUS_ITEMS - 1) - 1 < MAX_PROGRAM_STATUS_BODY_BYTES);
        }
        // The densest legal body is accepted as far as items go.
        let dense = vec!["="; MAX_PROGRAM_STATUS_ITEMS].join(":");
        assert_eq!(dense.len(), MAX_PROGRAM_STATUS_BODY_BYTES);
        assert_eq!(parse(&dense), Err(ProgramStatusRejection::MissingState));
    }

    #[test]
    fn item_cap_boundary() {
        // `state=idle` plus `n` extra items, against a cap of `n + 1`.
        let at = format!("state=idle{}", ":x=1".repeat(4));
        assert_eq!(
            parse_with_item_cap(at.as_bytes(), 5),
            Ok(plain(ReportedState::Idle))
        );
        let over = format!("state=idle{}", ":x=1".repeat(5));
        assert_eq!(
            parse_with_item_cap(over.as_bytes(), 5),
            Err(ProgramStatusRejection::TooManyItems { max: 5 })
        );
        // Empty segments do not count toward the cap.
        let empties = format!("state=idle{}", "::".repeat(100));
        assert_eq!(
            parse_with_item_cap(empties.as_bytes(), 1),
            Ok(plain(ReportedState::Idle))
        );
    }

    // ── Log text ────────────────────────────────────────────────────────────

    #[test]
    fn rejection_text_never_contains_report_content() {
        let secret = b64("SECRETWORDS");
        let cases = [
            parse(&format!("state=done:id=SECRETID/{}", "x".repeat(200))),
            parse("state=SECRETSTATE"),
            parse("SECRETKEYSECRETKEYSECRET=1:state=idle"),
            parse(&format!("state=done:msg={}", secret.repeat(200))),
        ];
        for case in cases {
            let text = case.map_or_else(|e| e.to_string(), |_| String::new());
            assert_ne!(text, "");
            assert!(!text.contains("SECRET"), "{text}");
        }
    }

    // ── Through the OSC parser ──────────────────────────────────────────────

    fn feed(bytes: &[u8]) -> Vec<TerminalOutput> {
        FreminalAnsiParser::new().push(bytes)
    }

    fn status(command: ProgramStatusCommand, terminator: OscTerminator) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::ProgramStatus(command, terminator))
    }

    #[test]
    fn report_through_the_parser_with_st_and_bel() {
        let body = format!(
            "7501;state=blocked:kind=permission:app=terraform:msg={}",
            b64("Apply?")
        );
        let report = || {
            ProgramStatusCommand::Report(ProgramStatusReport::Set {
                id: None,
                state: ReportedState::Blocked {
                    kind: Some(BlockedKind::Permission),
                    progress: Progress::Indeterminate,
                },
                app: ProgramStatusApp::parse(b"terraform"),
                title: None,
                msg: Some("Apply?".to_owned()),
            })
        };
        for (bytes_end, terminator) in [
            (&b"\x1b\\"[..], OscTerminator::St),
            (&b"\x07"[..], OscTerminator::Bel),
        ] {
            let mut bytes = b"\x1b]".to_vec();
            bytes.extend_from_slice(body.as_bytes());
            bytes.extend_from_slice(bytes_end);
            assert_eq!(feed(&bytes), [status(report(), terminator)]);
        }
    }

    #[test]
    fn a_number_padded_with_zeros_past_the_cap_is_not_dispatched() {
        let mut padded = b"\x1b]".to_vec();
        padded.extend(std::iter::repeat_n(b'0', MAX_OSC_PROGRAM_STATUS_BYTES + 1));
        padded.extend_from_slice(b"7501;state=idle\x1b\\");
        assert_eq!(feed(&padded), Vec::new());
    }

    #[test]
    fn a_body_exactly_at_the_cap_is_still_dispatched() {
        // The stored body is the number, `;` and the pairs: 4092 bytes.
        let mut body = b"7501;state=idle:zz=".to_vec();
        let fill = MAX_OSC_PROGRAM_STATUS_BYTES - body.len();
        body.extend(std::iter::repeat_n(b'a', fill));
        assert_eq!(body.len(), MAX_OSC_PROGRAM_STATUS_BYTES);
        let mut bytes = b"\x1b]".to_vec();
        bytes.extend_from_slice(&body);
        bytes.extend_from_slice(b"\x1b\\");
        assert_eq!(feed(&bytes).len(), 1);
    }

    #[test]
    fn query_through_the_parser() {
        assert_eq!(
            feed(b"\x1b]7501;?\x1b\\"),
            [status(ProgramStatusCommand::Query, OscTerminator::St)]
        );
        assert_eq!(
            feed(b"\x1b]7501;?\x07"),
            [status(ProgramStatusCommand::Query, OscTerminator::Bel)]
        );
    }

    #[test]
    fn rejected_and_bodiless_sequences_emit_nothing_through_the_parser() {
        for bytes in [
            &b"\x1b]7501\x07"[..],
            b"\x1b]7501;\x07",
            b"\x1b]7501;state=paused\x07",
            b"\x1b]7501;app=cargo\x07",
            b"\x1b]7501;state=idle:id=a//b\x07",
            b"\x1b]7501;state=idle:msg=AAAAA\x07",
        ] {
            assert_eq!(feed(bytes), [], "{bytes:?}");
        }
    }

    #[test]
    fn rejection_is_logged_at_debug_with_the_reason_and_no_payload() {
        let events = crate::log_capture::capture(|| {
            let output = feed(b"\x1b]7501;state=idle:app=SECRETAPPSECRETAPPSECRETAPPSECRETAPP\x07");
            assert_eq!(output, []);
        });
        assert!(
            events
                .iter()
                .any(|(_, m)| m.contains("OSC 7501") && m.contains("over the size limit")),
            "{events:?}"
        );
        assert!(
            events.iter().all(|(_, m)| !m.contains("SECRET")),
            "{events:?}"
        );
        assert!(
            crate::log_capture::warnings(&events).is_empty(),
            "{events:?}"
        );
    }
}
