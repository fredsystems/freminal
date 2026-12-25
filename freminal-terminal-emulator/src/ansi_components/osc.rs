// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, PrevByte, parse_param_as};
use crate::ansi_components::tracer::{Decimal, lossy_sequence_for_log_bounded};
use freminal_common::buffer_states::ftcs::{
    FtcsMarker, MAX_FTCS_ITEMS, PromptKind, is_known_ftcs_marker, is_primary_prompt_start,
    parse_ftcs_params,
};
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::buffer_states::osc::{AnsiOscToken, AnsiOscType, OscTarget, UrlResponse};
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::program_status::{
    MAX_PROGRAM_STATUS_SEQUENCE_BYTES, PROGRAM_STATUS_FRAMING_BYTES,
};
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::key_value::{KeyValueItem, KeyValueSeparator, tokenize};

use super::osc_clipboard::{MAX_OSC52_WRITE_BYTES, handle_osc_clipboard};
use super::osc_color_control::handle_osc_color_control;
use super::osc_colors::{
    handle_osc_dynamic_colors, handle_osc_palette_color, handle_osc_reset_dynamic_color,
    handle_osc_reset_palette,
};
use super::osc_file_transfer::parse_file_transfer;
use super::osc_iterm2::handle_osc_iterm2;
use super::osc_kitty_clipboard::handle_osc_kitty_clipboard;
use super::osc_notify::{handle_osc_notify_9, handle_osc_notify_99, handle_osc_notify_777};
use super::osc_pointer_shape::handle_osc_pointer_shape;
use super::osc_program_status::handle_osc_program_status;
use super::osc_shell_info::handle_osc_shell_info;
pub use super::osc_text_sizing::MAX_OSC_TEXT_SIZING_BYTES;
use super::osc_text_sizing::handle_osc_text_sizing;

/// Default maximum size of an OSC sequence, in bytes.
///
/// The cap applies to the accumulated OSC body **before its terminator**: the
/// OSC number, its `;` separator and the payload. A sequence whose body,
/// excluding the closing BEL or `ESC \`, is `MAX_OSC_BYTES` or fewer is
/// dispatched; one more byte and it is dropped. (A trailing ESC is not counted
/// until the byte after it shows it was not the start of the terminator.)
///
/// kitty's own cap is 256 KiB (`MAX_ESCAPE_CODE_LENGTH` in `vt-parser.c`).
/// Freminal is deliberately more generous at 1 MiB, and raises it to
/// [`MAX_OSC_LARGE_BYTES`] for the OSC numbers that legitimately carry large
/// payloads.
pub const MAX_OSC_BYTES: usize = 1024 * 1024;

/// Maximum size of an OSC sequence whose number is 1337 (iTerm2 inline images
/// and files), in bytes. Counted exactly like [`MAX_OSC_BYTES`].
///
/// A single inline image is legitimately far larger than 1 MiB. This is far
/// above kitty's 256 KiB cap because Freminal implements the iTerm2 image
/// protocol, which kitty does not. OSC 52 (clipboard) no longer uses this cap;
/// see [`MAX_OSC_CLIPBOARD_BYTES`].
pub const MAX_OSC_LARGE_BYTES: usize = 64 * 1024 * 1024;

/// Slack, in bytes, added to the base64 size of [`MAX_OSC52_WRITE_BYTES`] to
/// form [`MAX_OSC_CLIPBOARD_BYTES`]. It covers the `52;` introducer, the
/// selection parameter (`c`, `p`, `s`, `0`..`7`, or a short combination) and the
/// `;` before the payload.
const OSC_CLIPBOARD_HEADER_ALLOWANCE: usize = 256;

/// Maximum size of an OSC 52 (clipboard) sequence, in bytes. Counted exactly like
/// [`MAX_OSC_BYTES`].
///
/// This is the padded base64 size of [`MAX_OSC52_WRITE_BYTES`]
/// (`4 * ceil(n / 3)`) plus `OSC_CLIPBOARD_HEADER_ALLOWANCE`, so the largest
/// permitted clipboard write is still accumulated, but a hostile multi-megabyte
/// sequence is discarded without being buffered.
/// A sequence over this cap is dropped whole, like any over-limit OSC. The
/// arithmetic saturates rather than wraps, so it cannot overflow in a `const`
/// context.
pub const MAX_OSC_CLIPBOARD_BYTES: usize = MAX_OSC52_WRITE_BYTES
    .div_ceil(3)
    .saturating_mul(4)
    .saturating_add(OSC_CLIPBOARD_HEADER_ALLOWANCE);

/// Maximum length of a window or icon title (OSC 0 / 1 / 2), in bytes.
///
/// No reference terminal bounds title length below its OSC buffer, but a title
/// is displayed in a title bar or tab and 4096 bytes is a resource cap far
/// beyond anything displayable. It bounds the memory a single title (and every
/// copy of it: tab title, title stack, viewport command) can occupy, instead of
/// the 1 MiB [`MAX_OSC_BYTES`] allows. A longer title is truncated at a UTF-8
/// character boundary, not dropped. This is a Freminal policy.
pub const MAX_TITLE_BYTES: usize = 4096;

/// Maximum size of an OSC sequence whose number is 7501 (Program Status), in
/// bytes. Counted exactly like [`MAX_OSC_BYTES`].
///
/// The protocol caps the whole sequence at 4096 bytes, `OSC` through `ST`. The
/// body this layer counts excludes the `ESC ]` before it and the `ESC \` after
/// it, so the body may be 4096 less those four bytes. A sequence over it is
/// dropped without being buffered past the cap. The protocol permits a lower
/// limit, and the body is never useful beyond it.
pub const MAX_OSC_PROGRAM_STATUS_BYTES: usize =
    MAX_PROGRAM_STATUS_SEQUENCE_BYTES - PROGRAM_STATUS_FRAMING_BYTES;

/// Maximum size of an OSC sequence whose number is 5113 (kitty file transfer),
/// in bytes. Counted exactly like [`MAX_OSC_BYTES`].
///
/// A data chunk is at most 4096 bytes, which is 5464 bytes of base64. The file
/// name travels as a base64 string too, so a name of up to 4096 bytes is
/// another 5464. With the metadata keys a legal packet is about 11 KB, inside
/// 16 KiB. A packet over the cap is dropped without being buffered past it.
pub const MAX_OSC_FILE_TRANSFER_BYTES: usize = 16 * 1024;

/// Maximum size of an OSC sequence whose number is 5522 (kitty clipboard), in
/// bytes. Counted exactly like [`MAX_OSC_BYTES`].
///
/// The protocol sends data in packets, each its own sequence, and a packet
/// over 64 KiB is never needed: a sender splits a larger payload across
/// packets. A packet over the cap is dropped without being buffered past it.
pub const MAX_OSC_KITTY_CLIPBOARD_BYTES: usize = 64 * 1024;

/// Maximum size of an OSC sequence whose number is 21 (kitty colour control),
/// in bytes. Counted exactly like [`MAX_OSC_BYTES`].
///
/// A full 256-entry palette set in the long `oklch()` form is about 7 KiB.
/// 16 KiB leaves room above that without letting one sequence buffer the
/// 1 MiB default. A sequence over the cap is dropped without being buffered
/// past it.
pub const MAX_OSC_COLOR_CONTROL_BYTES: usize = 16 * 1024;

const _: () = assert!(MAX_OSC_PROGRAM_STATUS_BYTES < MAX_OSC_COLOR_CONTROL_BYTES);
const _: () = assert!(MAX_OSC_COLOR_CONTROL_BYTES <= MAX_OSC_LARGE_BYTES);
const _: () = assert!(MAX_OSC_PROGRAM_STATUS_BYTES < MAX_OSC_FILE_TRANSFER_BYTES);
const _: () = assert!(MAX_OSC_FILE_TRANSFER_BYTES < MAX_OSC_KITTY_CLIPBOARD_BYTES);
const _: () = assert!(MAX_OSC_KITTY_CLIPBOARD_BYTES < MAX_OSC_LARGE_BYTES);

/// Which byte cap applies to the OSC sequence being accumulated.
#[derive(Eq, PartialEq, Debug, Clone, Copy)]
enum OscLimit {
    /// The OSC number has not been examined yet. Every sequence starts here,
    /// and the cap is the smallest of all, [`MAX_OSC_PROGRAM_STATUS_BYTES`], so
    /// a body is classified exactly once: the first time it grows past that.
    /// Until then the per-byte check is one length comparison.
    Unclassified,
    /// [`MAX_OSC_BYTES`].
    Default,
    /// [`MAX_OSC_CLIPBOARD_BYTES`]: the OSC number is 52.
    Clipboard,
    /// [`MAX_OSC_LARGE_BYTES`]: the OSC number is 1337.
    Large,
    /// [`MAX_OSC_PROGRAM_STATUS_BYTES`]: the OSC number is 7501.
    ProgramStatus,
    /// [`MAX_OSC_TEXT_SIZING_BYTES`]: the OSC number is 66.
    TextSizing,
    /// [`MAX_OSC_FILE_TRANSFER_BYTES`]: the OSC number is 5113.
    KittyFileTransfer,
    /// [`MAX_OSC_KITTY_CLIPBOARD_BYTES`]: the OSC number is 5522.
    KittyClipboard,
    /// [`MAX_OSC_COLOR_CONTROL_BYTES`]: the OSC number is 21.
    ColorControl,
    /// The body is already past [`MAX_OSC_PROGRAM_STATUS_BYTES`] and its OSC
    /// number is still unfinished (no `;` yet), but it could still turn out to
    /// be 21, 52, 66, 1337, 5113, 5522 or 7501. The body is a compact form of the number (see
    /// [`canonical_selector`]) and the bytes dropped to make it compact are
    /// counted in `dropped`. The cap is chosen when the number completes.
    Pending,
}

impl OscLimit {
    /// The limit with the largest cap of those a [`OscLimit::Pending`] body can
    /// still turn out to have.
    const LARGEST_PENDING: Self = Self::Large;

    const fn max_bytes(self) -> usize {
        match self {
            // `Pending` has no cap of its own: a zero cap sends every byte
            // through `overflow_if_over_cap`, which advances the selector.
            Self::Pending => 0,
            Self::Unclassified | Self::ProgramStatus => MAX_OSC_PROGRAM_STATUS_BYTES,
            Self::Default => MAX_OSC_BYTES,
            Self::Clipboard => MAX_OSC_CLIPBOARD_BYTES,
            Self::Large => MAX_OSC_LARGE_BYTES,
            Self::TextSizing => MAX_OSC_TEXT_SIZING_BYTES,
            Self::KittyFileTransfer => MAX_OSC_FILE_TRANSFER_BYTES,
            Self::KittyClipboard => MAX_OSC_KITTY_CLIPBOARD_BYTES,
            Self::ColorControl => MAX_OSC_COLOR_CONTROL_BYTES,
        }
    }

    /// The limit that applies to a body that has just grown past the smallest
    /// cap. Only here is the OSC number examined, so the common path stays a
    /// single length comparison.
    fn for_body(params: &[u8]) -> Self {
        // Classify the number exactly as `dispatch_body` does before dispatch
        // (`parse_param_as::<AnsiOscToken>`), so a body is never dispatched as
        // OSC 21 / 52 / 66 / 1337 / 5113 / 5522 / 7501 under a cap meant for
        // another number (`052`, `+52`).
        let number = params.split(|b| *b == b';').next().unwrap_or_default();
        match parse_param_as::<AnsiOscToken>(number) {
            Ok(Some(AnsiOscToken::OscValue(21))) => Self::ColorControl,
            Ok(Some(AnsiOscToken::OscValue(52))) => Self::Clipboard,
            Ok(Some(AnsiOscToken::OscValue(66))) => Self::TextSizing,
            Ok(Some(AnsiOscToken::OscValue(1337))) => Self::Large,
            Ok(Some(AnsiOscToken::OscValue(5113))) => Self::KittyFileTransfer,
            Ok(Some(AnsiOscToken::OscValue(5522))) => Self::KittyClipboard,
            Ok(Some(AnsiOscToken::OscValue(7501))) => Self::ProgramStatus,
            _ => Self::Default,
        }
    }
}

/// A short form of an unfinished OSC number that `parse_param_as::<AnsiOscToken>`
/// reads exactly as it reads `number`, and that stays equivalent when more
/// digits (or any other byte) are appended to both.
///
/// The number parses as a `u16`, which accepts an optional `+` and any count of
/// leading zeros. So the form is the digits without the `+` and without
/// redundant leading zeros (`0` for zero). `None` when `number` is not `+`
/// optional and digits, or its value is over `u16::MAX`: it can then never
/// become 21, 52, 66, 1337, 5113, 5522 or 7501.
fn canonical_selector(number: &[u8]) -> Option<Vec<u8>> {
    let digits = number.strip_prefix(b"+").unwrap_or(number);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let first_significant = digits.iter().position(|b| *b != b'0');
    let significant = first_significant.map_or(&b"0"[..], |at| digits.get(at..).unwrap_or(b"0"));
    // At most five significant digits can fit in a `u16`, and the length check
    // keeps the parse below from seeing an unbounded string.
    if significant.len() > 5 {
        return None;
    }
    let value = std::str::from_utf8(significant).ok()?;
    value.parse::<u16>().ok()?;
    Some(significant.to_vec())
}

/// Whether the body of an OSC may stay in the diagnostic trace.
///
/// Terminal output is untrusted, and the body of nearly every OSC is content:
/// titles, working directories, URLs, clipboard data, notifications, file
/// transfers, images, and shell-integration marks that carry command lines.
/// None of it may reach a log. Only the numbers listed here keep their body:
/// their bodies are colour specifications and pointer-shape names, which are
/// what a colour or pointer bug report needs. OSC 21 stays redacted: its keys
/// are chosen by the sender and echoed back, so they are content. So do OSC
/// 30001 and 30101 (the colour stack): the handler accepts and ignores a body
/// after the number, so a body there is whatever the sender wrote.
///
/// The policy is deny-by-default. An OSC that gains a handler is redacted until
/// someone deliberately adds its number here.
const fn is_structural_osc_number(number: u16) -> bool {
    matches!(number, 4 | 10..=19 | 22 | 104 | 110..=119)
}

/// The name a redacted OSC goes by in the trace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OscTraceLabel {
    /// The OSC number, as the dispatcher reads it (`0052` is 52).
    Number(u16),
    /// The number is empty, not numeric, or never finished (a body dropped
    /// while it was still unfinished), so naming it could echo content.
    UnknownNumber,
}

impl std::fmt::Display for OscTraceLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(number) => {
                f.write_str("OSC ")?;
                Decimal(usize::from(*number)).fmt(f)
            }
            Self::UnknownNumber => f.write_str("OSC"),
        }
    }
}

/// What is known of a sequence's OSC number.
///
/// The body that holds the number is released when the sequence is cancelled
/// or dropped over its cap, so the number is decided before that happens and
/// kept here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OscNumberState {
    /// The body is still held: read the number from it.
    InBody,
    /// The body is gone; its number was this.
    Known(u16),
    /// The body is gone, or about to be, and its number never finished.
    Unknown,
}

/// The OSC number of `body`: the text before the first `;`, read as the
/// dispatcher reads it.
///
/// The dispatcher goes through `parse_param_as::<AnsiOscToken>`, which yields a
/// number exactly when the text is non-empty UTF-8 that `u16::from_str`
/// accepts: an optional `+`, then one or more ASCII digits (any count of
/// leading zeros), with a value of at most `u16::MAX`. This is the same rule on
/// bytes, without the UTF-8 check, the string parse, or the `String` an
/// unparsable token allocates, because it runs at the end of every OSC and
/// the answer is only a label. A test holds the two together.
fn osc_number_of(body: &[u8]) -> Option<u16> {
    let end = body.iter().position(|b| *b == b';').unwrap_or(body.len());
    let number = body.get(..end).unwrap_or_default();
    let digits = number.strip_prefix(b"+").unwrap_or(number);
    if digits.is_empty() {
        return None;
    }
    let mut value: u16 = 0;
    for &b in digits {
        let digit = b.checked_sub(b'0').filter(|digit| *digit <= 9)?;
        value = value.checked_mul(10)?.checked_add(u16::from(digit))?;
    }
    Some(value)
}

#[derive(Eq, PartialEq, Debug)]
pub(crate) enum AnsiOscParserState {
    Params,
    Finished,
    /// CAN or SUB cancelled the sequence (ECMA-48 / DEC VT500). It produces no
    /// output (but for a cancelled kitty packet, which is reported without its
    /// body), and the bytes that follow are ordinary data.
    Cancelled,
    /// The body went over its cap; the buffer was released and only what
    /// terminator detection needs is kept.
    Overflow {
        total: usize,
        prev: PrevByte,
    },
    /// An overflowed sequence reached its terminator. It produces no output.
    OverflowFinished,
}

#[derive(Eq, PartialEq, Debug)]
pub struct AnsiOscParser {
    pub(crate) state: AnsiOscParserState,
    pub(crate) params: Vec<u8>,
    pub(crate) intermediates: Vec<u8>,
    limit: OscLimit,
    /// The sequence's OSC number once its body has been released.
    number: OscNumberState,
    /// Body bytes dropped from `params` while the OSC number was unfinished and
    /// only a compact equivalent was kept. Zero except in and after
    /// [`OscLimit::Pending`]. Every cap is checked against `params.len() +
    /// dropped`, the body's true length.
    dropped: usize,
    /// How the sequence ended, recorded the moment its body finishes and read
    /// only when that same body is dispatched. A reply to a query in the
    /// sequence ends with the same terminator.
    terminator: OscTerminator,
}

// OSC Sequence looks like this:
// 1b]11;?1b\

impl Default for AnsiOscParser {
    fn default() -> Self {
        Self::new()
    }
}

impl AnsiOscParser {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: AnsiOscParserState::Params,
            params: Vec::new(),
            intermediates: Vec::new(),
            limit: OscLimit::Unclassified,
            number: OscNumberState::InBody,
            dropped: 0,
            terminator: OscTerminator::St,
        }
    }

    /// A parser part-way through an OSC number made of `len` zeros, as if it
    /// had read them, so a test can reach the over-the-largest-cap path
    /// without feeding it that many bytes.
    #[cfg(test)]
    pub(crate) fn with_unfinished_number(len: usize) -> Self {
        Self {
            params: vec![b'0'],
            limit: OscLimit::Pending,
            dropped: len.saturating_sub(1),
            ..Self::new()
        }
    }

    /// Expose the current OSC body for testing and diagnostics.
    ///
    /// Rendered from `params` (every body byte accepted so far, with
    /// the terminator removed once the sequence finishes), lossily decoded and
    /// bounded to
    /// [`crate::ansi_components::tracer::LOG_SEQUENCE_MAX_BYTES`].
    #[must_use]
    pub fn trace_str(&self) -> String {
        lossy_sequence_for_log_bounded(&self.params)
    }

    /// How the sequence this parser accumulated (or was dropping) must be
    /// shown in the trace once it has ended, however it ended: dispatched,
    /// cancelled, or dropped over its cap. `None` keeps its body, which only
    /// the structural OSC numbers do (see [`is_structural_osc_number`]).
    pub(crate) fn trace_redaction(&self) -> Option<OscTraceLabel> {
        let number = match self.number {
            OscNumberState::Known(number) => Some(number),
            OscNumberState::Unknown => None,
            OscNumberState::InBody => osc_number_of(&self.params),
        };
        match number {
            Some(number) if is_structural_osc_number(number) => None,
            Some(number) => Some(OscTraceLabel::Number(number)),
            None => Some(OscTraceLabel::UnknownNumber),
        }
    }

    /// Record the sequence's OSC number. Call before `params` is released.
    ///
    /// A number still unfinished ([`OscLimit::Pending`]) is unknown: the body
    /// holds only a compact stand-in for it, and it never completed.
    fn capture_number(&mut self) {
        if self.number != OscNumberState::InBody {
            return;
        }
        self.number = match (self.limit, osc_number_of(&self.params)) {
            (OscLimit::Pending, _) | (_, None) => OscNumberState::Unknown,
            (_, Some(number)) => OscNumberState::Known(number),
        };
    }

    /// Push a byte into the parser
    ///
    /// # Errors
    /// Will return an error if the parser is in the `Finished`, `Cancelled` or
    /// `OverflowFinished` state
    ///
    /// Control bytes follow ECMA-48 and the DEC VT500 state machine (as xterm
    /// does): CAN and SUB cancel the sequence with no output (a cancelled
    /// kitty packet is reported without its body); every other C0
    /// byte except BEL and ESC, and DEL, is ignored and does not end it.
    ///
    /// An ESC followed by anything other than `\` (a bare ESC) ends the
    /// sequence: it returns [`ParserOutcome::FinishedAtEsc`] with the body
    /// received so far in `params` (the ESC is not part of it), and the byte
    /// just pushed was not consumed.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn push(&mut self, b: u8) -> ParserOutcome {
        if let AnsiOscParserState::Finished
        | AnsiOscParserState::Cancelled
        | AnsiOscParserState::OverflowFinished = &self.state
        {
            return ParserOutcome::Invalid("Parsed Pushed To Once Finished".to_string());
        }

        match osc_byte_class(b) {
            OscByteClass::Cancel => return self.cancel(b),
            OscByteClass::Ignored => return ParserOutcome::Continue,
            OscByteClass::Body => {}
        }

        match self.state {
            AnsiOscParserState::Params => {
                // A stored ESC is always the last stored byte, because the byte
                // after it either completes `ESC \` (and is then stripped) or
                // ends the sequence here. Any byte after it other than `\`
                // therefore makes it a bare ESC: the body so far is complete
                // and the ESC starts a new escape sequence. Ignored C0 bytes
                // never reach this point, so `ESC LF \` is still ST.
                if b != 0x5c && self.params.last() == Some(&0x1b) {
                    self.params.pop();
                    self.terminator = OscTerminator::St;
                    self.finish_body();
                    return ParserOutcome::FinishedAtEsc;
                }

                self.params.push(b);

                if is_osc_terminator(&self.params) {
                    // Remove exactly the terminator: one byte for BEL, two for
                    // `ESC \`. The two suffixes are disjoint (the last byte is
                    // 0x07 or 0x5c), and a trailing `\` that does not follow
                    // an ESC belongs to the body and must be preserved.
                    let (terminator_len, terminator) = if self.params.ends_with(&[0x1b, 0x5c]) {
                        (2, OscTerminator::St)
                    } else {
                        (1, OscTerminator::Bel)
                    };
                    self.terminator = terminator;
                    self.params
                        .truncate(self.params.len().saturating_sub(terminator_len));
                    self.finish_body();

                    return ParserOutcome::Finished;
                }

                if self.params.len().saturating_add(self.dropped) > self.limit.max_bytes() {
                    self.overflow_if_over_cap();
                }

                ParserOutcome::Continue
            }
            AnsiOscParserState::Overflow { .. } => self.push_overflowed(b),
            AnsiOscParserState::Finished
            | AnsiOscParserState::Cancelled
            | AnsiOscParserState::OverflowFinished => {
                // Guarded by the early-return at the top of `push`, but surface
                // explicitly as an invalid outcome rather than panicking if the
                // invariant ever breaks.
                ParserOutcome::Invalid("OSC parser received byte after termination".to_string())
            }
        }
    }

    /// How many leading bytes of `bytes` are a run of plain body bytes that
    /// [`Self::push_body_run`] can take in one step; zero when none can.
    ///
    /// A run is equivalent to pushing its bytes one at a time because none of
    /// them is a terminator, a cancel, an ignored byte or an ESC, so each one
    /// only extends the body (or, once the body is dropped, the dropped
    /// total). It is cut at the room left under the cap, so it never crosses
    /// the cap: the per-byte path still handles the byte that crosses it and
    /// decides the number's cap. Under S8C1T the run holds ASCII only, which
    /// never continues a UTF-8 character and is never `0x9C`.
    ///
    /// Nothing is a run while the number is unfinished and over the smallest
    /// cap (its counting is per byte), after a stored ESC (the next byte
    /// decides whether it ends the body), or in an overflowed sequence after
    /// an ESC.
    pub(crate) fn body_run_len(&self, bytes: &[u8], s8c1t: S8c1t) -> usize {
        let room = match (&self.state, self.limit) {
            (AnsiOscParserState::Params, limit)
                if limit != OscLimit::Pending && self.params.last() != Some(&0x1b) =>
            {
                limit
                    .max_bytes()
                    .saturating_sub(self.params.len().saturating_add(self.dropped))
            }
            (
                AnsiOscParserState::Overflow {
                    prev: PrevByte::Other,
                    ..
                },
                _,
            ) => usize::MAX,
            _ => return 0,
        };
        let window = bytes.get(..bytes.len().min(room)).unwrap_or_default();
        window
            .iter()
            .position(|&b| !is_run_byte(b, s8c1t))
            .unwrap_or(window.len())
    }

    /// Take a run that [`Self::body_run_len`] approved: the same effect as
    /// pushing each byte. In any other state it does nothing.
    pub(crate) fn push_body_run(&mut self, run: &[u8]) {
        match &mut self.state {
            AnsiOscParserState::Params => self.params.extend_from_slice(run),
            AnsiOscParserState::Overflow { total, .. } => {
                *total = total.saturating_add(run.len());
            }
            AnsiOscParserState::Finished
            | AnsiOscParserState::Cancelled
            | AnsiOscParserState::OverflowFinished => {}
        }
    }

    /// Cancel the sequence on CAN or SUB: no output, buffer released, and the
    /// top-level parser returns to ground so following bytes are data.
    fn cancel(&mut self, b: u8) -> ParserOutcome {
        debug!(
            "OSC cancelled by 0x{b:02x} after {} body bytes",
            self.params.len()
        );
        // The body is released below, so remember its number now.
        self.capture_number();
        self.params = Vec::new();
        self.intermediates = Vec::new();
        self.state = AnsiOscParserState::Cancelled;
        ParserOutcome::Finished
    }

    /// End the body at a terminator (already removed from `params`).
    ///
    /// While the OSC number is unfinished ([`OscLimit::Pending`]) no cap has
    /// been applied to the body yet, so it is applied here against the body's
    /// true length: the cap of the now-complete number, exactly as at `;`. A
    /// body over it is dropped like any other overflowed one
    /// ([`AnsiOscParserState::OverflowFinished`]); otherwise the sequence is
    /// finished and will be dispatched.
    fn finish_body(&mut self) {
        if self.limit == OscLimit::Pending {
            let total = self.params.len().saturating_add(self.dropped);
            self.limit = OscLimit::for_body(&self.params);
            if total > self.limit.max_bytes() {
                // The number never got a `;`, so it was unfinished when the
                // body was dropped.
                self.number = OscNumberState::Unknown;
                tracing::warn!(
                    "OSC sequence over the {}-byte cap dropped: total length {total} bytes",
                    self.limit.max_bytes()
                );
                self.state = AnsiOscParserState::OverflowFinished;
                self.params = Vec::new();
                self.intermediates = Vec::new();
                self.dropped = 0;
                return;
            }
        }
        self.state = AnsiOscParserState::Finished;
    }

    /// Called only once the accumulated body is longer than the current cap and
    /// is not terminated. A trailing ESC may still be the start of the
    /// terminator (and is never body once it is not), so it is not counted. If the rest is still over the cap, the
    /// body's OSC number picks the cap (21 the colour-control one, 52 the clipboard one,
    /// 66 the text-sizing one, 1337 the large one, 5113 the file-transfer one, 5522 the kitty-clipboard one, 7501 the
    /// program-status one, anything else the default) and, if it is still
    /// exceeded, the buffer is dropped.
    fn overflow_if_over_cap(&mut self) {
        let last = self.params.last().copied().unwrap_or_default();
        let uncounted = usize::from(last == 0x1b);
        let counted = |parser: &Self| {
            parser
                .params
                .len()
                .saturating_add(parser.dropped)
                .saturating_sub(uncounted)
        };

        match self.limit {
            // A stored ESC is the start of a terminator or ends the body at
            // the next byte; the number cannot grow past it.
            OscLimit::Pending => {
                if last != 0x1b {
                    self.advance_selector(last);
                }
                // Whatever number this turns out to be, it cannot be within a
                // cap once the body is past the largest one: stop counting.
                if self.limit == OscLimit::Pending
                    && counted(self) > OscLimit::LARGEST_PENDING.max_bytes()
                {
                    // The body is dropped below with its number unfinished;
                    // the limit that replaces `Pending` must not hide that.
                    self.number = OscNumberState::Unknown;
                    self.limit = OscLimit::LARGEST_PENDING;
                }
            }
            OscLimit::Unclassified => {
                if counted(self) <= MAX_OSC_PROGRAM_STATUS_BYTES {
                    return;
                }
                self.classify_past_smallest_cap();
            }
            OscLimit::Default
            | OscLimit::Clipboard
            | OscLimit::Large
            | OscLimit::ProgramStatus
            | OscLimit::TextSizing
            | OscLimit::KittyFileTransfer
            | OscLimit::KittyClipboard
            | OscLimit::ColorControl => {}
        }

        if self.limit == OscLimit::Pending || counted(self) <= self.limit.max_bytes() {
            return;
        }

        self.state = AnsiOscParserState::Overflow {
            total: self.params.len().saturating_add(self.dropped),
            prev: PrevByte::of(last),
        };
        self.capture_number();
        self.params = Vec::new();
        self.intermediates = Vec::new();
        self.dropped = 0;
    }

    /// Choose the cap for a body that has just grown past the smallest one.
    ///
    /// If the OSC number is complete (a `;` has arrived) it picks the cap. If
    /// not, the body is all number, and only the number matters: it is kept as
    /// its [`canonical_selector`] with the rest counted in `dropped`, and the
    /// cap waits for the number to finish. A number that can never be 21, 52, 66,
    /// 1337, 5113, 5522 or 7501 takes the default cap at once and the body is kept as it is.
    fn classify_past_smallest_cap(&mut self) {
        if self.params.contains(&b';') {
            self.limit = OscLimit::for_body(&self.params);
            return;
        }
        match canonical_selector(&self.params) {
            Some(canonical) => {
                self.dropped = self.params.len().saturating_sub(canonical.len());
                self.params = canonical;
                self.limit = OscLimit::Pending;
            }
            None => self.limit = OscLimit::Default,
        }
    }

    /// Account for `last`, the byte just appended to a still-unfinished OSC
    /// number (`params` is a canonical selector followed by `last`).
    ///
    /// `;` finishes the number and picks the cap. A digit keeps the selector
    /// canonical: a zero after a zero, or any digit after a lone zero, replaces
    /// rather than extends it, and the dropped byte is counted. Anything else,
    /// or a number that no longer fits in a `u16`, can never be 21, 52, 66, 1337,
    /// 5113, 5522 or 7501 and takes the default cap; the body is kept as it is.
    fn advance_selector(&mut self, last: u8) {
        if last == b';' {
            self.limit = OscLimit::for_body(&self.params);
            return;
        }
        if !last.is_ascii_digit() {
            self.limit = OscLimit::Default;
            return;
        }
        if self.params.len() == 2 && self.params.first() == Some(&b'0') {
            self.params.remove(0);
            self.dropped = self.dropped.saturating_add(1);
        }
        if canonical_selector(&self.params).is_none() {
            self.limit = OscLimit::Default;
        }
    }

    /// Consume one body byte of an overflowed sequence (control bytes were
    /// already handled by `push`, exactly as within the cap); BEL and `ESC \`
    /// end it with no output, and so does a bare ESC (an ESC followed by any
    /// other byte), which is reported as [`ParserOutcome::FinishedAtEsc`]
    /// without consuming the byte.
    fn push_overflowed(&mut self, b: u8) -> ParserOutcome {
        let AnsiOscParserState::Overflow { total, prev } = &mut self.state else {
            return ParserOutcome::Continue;
        };

        let bare_esc = *prev == PrevByte::Esc && b != 0x5c;
        if !bare_esc {
            *total = total.saturating_add(1);
        }
        let terminated = b == 0x07 || (*prev == PrevByte::Esc && b == 0x5c);
        *prev = PrevByte::of(b);

        if terminated || bare_esc {
            tracing::warn!(
                "OSC sequence over the {}-byte cap dropped: total length {total} bytes",
                self.limit.max_bytes()
            );
            self.state = AnsiOscParserState::OverflowFinished;
            return if bare_esc {
                ParserOutcome::FinishedAtEsc
            } else {
                ParserOutcome::Finished
            };
        }

        ParserOutcome::Continue
    }

    /// Report a dropped OSC 5113 or OSC 5522 packet, once, when its overflowed
    /// sequence has ended. The protocols concatenate packets, so a lost one
    /// must not pass silently: the output carries no body. Every other number
    /// emits nothing.
    ///
    /// The cap in force names the number: it is set from the number alone, and
    /// a number that never finished keeps the largest pending cap, so it is
    /// not reported.
    fn push_oversize(&self, output: &mut Vec<TerminalOutput>) {
        let oversize = match self.limit {
            OscLimit::KittyFileTransfer => AnsiOscType::KittyFileTransferOversize,
            OscLimit::KittyClipboard => AnsiOscType::KittyClipboardOversize,
            _ => return,
        };
        output.push(TerminalOutput::OscResponse(oversize));
    }

    /// Report a cut OSC 5113 or OSC 5522 packet, once, when CAN or SUB has
    /// cancelled it, within its cap or past it. A lost packet must not pass
    /// silently, for the reason given at [`Self::push_oversize`]; the output
    /// carries no body. Every other number emits nothing.
    ///
    /// The number was recorded before the body was released
    /// ([`Self::capture_number`]); one that never finished is not reported.
    fn push_cancelled(&self, output: &mut Vec<TerminalOutput>) {
        let cancelled = match self.number {
            OscNumberState::Known(5113) => AnsiOscType::KittyFileTransferCancelled,
            OscNumberState::Known(5522) => AnsiOscType::KittyClipboardCancelled,
            _ => return,
        };
        output.push(TerminalOutput::OscResponse(cancelled));
    }

    /// Parse the OSC sequence
    ///
    /// # Errors
    /// Will return an error if the parser is in the `Finished` or `InvalidFinished` state
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn ansiparser_inner_osc(
        &mut self,
        b: u8,
        output: &mut Vec<TerminalOutput>,
    ) -> ParserOutcome {
        let push_result = self.push(b);

        // if we failed the push result with ParserOutcome::Invalid, return push_result
        if let ParserOutcome::Invalid(_) = push_result {
            return push_result;
        }

        match self.state {
            AnsiOscParserState::Finished => {
                let dispatched = self.dispatch_body(output);

                // A bare ESC ended the sequence: the top-level parser must go
                // on to parse the byte after that ESC, whatever the dispatch
                // outcome. A dispatch failure has already pushed
                // `TerminalOutput::Invalid`.
                if matches!(push_result, ParserOutcome::FinishedAtEsc) {
                    if let ParserOutcome::Invalid(message) = &dispatched {
                        debug!("Invalid OSC ended by a bare ESC: {message}");
                    }
                    return ParserOutcome::FinishedAtEsc;
                }

                dispatched
            }
            // An overflowed sequence emits nothing until it ends; report exactly
            // what `push` decided (`Continue`, or `Finished` / `FinishedAtEsc`
            // on its end).
            AnsiOscParserState::Overflow { .. } => push_result,
            // A cancelled sequence emits nothing, except that a cancelled
            // kitty packet is reported (see `push_cancelled`).
            AnsiOscParserState::Cancelled => {
                self.push_cancelled(output);
                push_result
            }
            // The end of an overflowed sequence: nothing, except that a
            // dropped kitty packet is reported (see `push_oversize`).
            AnsiOscParserState::OverflowFinished => {
                self.push_oversize(output);
                push_result
            }
            AnsiOscParserState::Params => ParserOutcome::Continue,
        }
    }

    /// End the sequence at an 8-bit C1 ST (`0x9C`): the same as `ESC \` or
    /// BEL. The top-level parser calls this only when 8-bit C1 controls are in
    /// force (S8C1T); otherwise `0x9C` is an ordinary byte of the body, as it is
    /// the continuation byte of some UTF-8 characters.
    ///
    /// A stored trailing ESC is dropped: it was an unfinished `ESC \`, not
    /// body. An overflowed sequence is dropped, as at any other terminator.
    pub fn terminate_c1_st(&mut self, output: &mut Vec<TerminalOutput>) -> ParserOutcome {
        match self.state {
            AnsiOscParserState::Params => {
                if self.params.last() == Some(&0x1b) {
                    self.params.pop();
                }
                self.terminator = OscTerminator::St;
                self.finish_body();
                if self.state == AnsiOscParserState::OverflowFinished {
                    self.push_oversize(output);
                    return ParserOutcome::Finished;
                }
                self.dispatch_body(output)
            }
            AnsiOscParserState::Overflow { total, .. } => {
                tracing::warn!(
                    "OSC sequence over the {}-byte cap dropped: total length {total} bytes",
                    self.limit.max_bytes()
                );
                self.state = AnsiOscParserState::OverflowFinished;
                self.push_oversize(output);
                ParserOutcome::Finished
            }
            AnsiOscParserState::Finished
            | AnsiOscParserState::Cancelled
            | AnsiOscParserState::OverflowFinished => {
                ParserOutcome::Invalid("OSC parser received byte after termination".to_string())
            }
        }
    }

    /// Dispatch the accumulated body (the terminator already stripped).
    ///
    /// The OSC number is everything before the first `;`; the whole body
    /// (number included) is handed to the dispatcher so each target can parse
    /// what it needs.
    fn dispatch_body(&self, output: &mut Vec<TerminalOutput>) -> ParserOutcome {
        let number_bytes = self.params.split(|b| *b == b';').next().unwrap_or_default();

        let Ok(Some(type_number)) = parse_param_as::<AnsiOscToken>(number_bytes) else {
            return invalid_osc_params(&self.params, output);
        };

        let osc_target = OscTarget::from(&type_number);

        dispatch_osc_target(&osc_target, &self.params, self.terminator, output)
    }
}

/// Push `TerminalOutput::Invalid` and build the matching `ParserOutcome` for
/// an OSC body whose number or parameters could not be parsed.
fn invalid_osc_params(raw_params: &[u8], output: &mut Vec<TerminalOutput>) -> ParserOutcome {
    output.push(TerminalOutput::Invalid);
    // The message is logged by the caller, and the body is content: say how
    // long it was, not what it held.
    ParserOutcome::Invalid(format!(
        "Invalid OSC params: body length {}",
        raw_params.len()
    ))
}

/// The text after the first `;` of an OSC body, as UTF-8.
///
/// Used by the title (OSC 0/1/2) and remote-host (OSC 7) targets, whose value
/// is the whole remainder of the body, `;` included. An empty remainder is an
/// empty string. A body with no `;`, or a remainder that is not valid UTF-8,
/// yields `None` (logged at debug with the body length only; never the
/// payload) and the caller emits nothing.
fn osc_text_remainder(raw_params: &[u8]) -> Option<&str> {
    let Some(sep) = raw_params.iter().position(|b| *b == b';') else {
        tracing::debug!(
            "OSC text sequence without a value dropped: body length {}",
            raw_params.len()
        );
        return None;
    };
    let value = raw_params.get(sep + 1..).unwrap_or_default();
    std::str::from_utf8(value)
        .inspect_err(|_| {
            tracing::debug!(
                "OSC text sequence with a non-UTF-8 value dropped: body length {}",
                raw_params.len()
            );
        })
        .ok()
}

/// Push the text remainder of `raw_params` (see [`osc_text_remainder`]) as the
/// response built by `make`, or push nothing if there is none.
fn push_osc_text(
    raw_params: &[u8],
    output: &mut Vec<TerminalOutput>,
    make: fn(String) -> AnsiOscType,
) -> ParserOutcome {
    if let Some(text) = osc_text_remainder(raw_params) {
        output.push(TerminalOutput::OscResponse(make(text.to_owned())));
    }
    ParserOutcome::Finished
}

/// Handle OSC 0 / 1 / 2 (icon name and window title) from the raw body, truncating the text to
/// [`MAX_TITLE_BYTES`] at a UTF-8 character boundary.
fn push_osc_title(
    raw_params: &[u8],
    output: &mut Vec<TerminalOutput>,
    make: fn(String) -> AnsiOscType,
) -> ParserOutcome {
    if let Some(text) = osc_text_remainder(raw_params) {
        let end = text.floor_char_boundary(MAX_TITLE_BYTES);
        let text = text.get(..end).unwrap_or(text);
        output.push(TerminalOutput::OscResponse(make(text.to_owned())));
    }
    ParserOutcome::Finished
}

/// Handle OSC 8 (hyperlink) from the raw body.
///
/// The body after the OSC number is `params ; URI`; see
/// [`UrlResponse::from_osc8_body`]. A malformed hyperlink produces no output.
fn handle_osc_url(raw_params: &[u8], output: &mut Vec<TerminalOutput>) -> ParserOutcome {
    let body = raw_params
        .iter()
        .position(|b| *b == b';')
        .and_then(|sep| raw_params.get(sep + 1..))
        .unwrap_or_default();
    if let Some(response) = UrlResponse::from_osc8_body(body) {
        output.push(TerminalOutput::OscResponse(AnsiOscType::Url(response)));
    } else {
        tracing::debug!(
            "OSC 8 with a non-UTF-8 URI dropped: body length {}",
            raw_params.len()
        );
    }
    ParserOutcome::Finished
}

/// Whether the first item of an FTCS `body` is the bare marker `Z`, which a
/// shell may emit on exit. It carries nothing freminal acts on.
fn is_exit_marker(body: &[u8]) -> bool {
    matches!(
        tokenize(body, KeyValueSeparator::Semicolon, MAX_FTCS_ITEMS).next(),
        Some(Ok(KeyValueItem::Bare(b"Z")))
    )
}

/// Handle OSC 133 (FTCS) from the raw body.
///
/// The FTCS items are everything after the first `;` of `raw_params` (the body
/// is empty when there is no `;`); see
/// [`parse_ftcs_params`](freminal_common::buffer_states::ftcs::parse_ftcs_params).
fn handle_osc_ftcs(raw_params: &[u8], output: &mut Vec<TerminalOutput>) {
    let body = raw_params
        .iter()
        .position(|b| *b == b';')
        .and_then(|sep| raw_params.get(sep + 1..))
        .unwrap_or_default();

    // A new primary prompt from any emitter ends in-flight program-status
    // records; a secondary or continuation prompt does not. The signal is
    // pushed first and carries nothing.
    // The parsed marker answers this for every body that parses; only a body
    // that does not (an `A` whose identifier is unusable still starts a
    // prompt) needs the separate scan.
    let parsed = parse_ftcs_params(body);
    let starts_primary_prompt = match &parsed {
        Some(FtcsMarker::PromptStart { kind, .. } | FtcsMarker::NewCommand { kind, .. }) => {
            *kind == PromptKind::Initial
        }
        Some(_) => false,
        None => is_primary_prompt_start(body),
    };
    if starts_primary_prompt {
        output.push(TerminalOutput::OscResponse(AnsiOscType::PromptStartSeen));
    }

    match parsed {
        // Kitty prompt marks have no effect here. Fresh-line (`L`) is passed
        // on like any other marker: the handler acts on it.
        Some(FtcsMarker::KittyPromptMark) => {
            tracing::debug!("OSC 133: marker without an effect ignored");
        }
        Some(marker) => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::Ftcs(marker)));
        }
        None => handle_unparsed_ftcs(body, raw_params.len()),
    }
}

/// Log an OSC 133 body [`parse_ftcs_params`] produced nothing for.
fn handle_unparsed_ftcs(body: &[u8], raw_len: usize) {
    if is_exit_marker(body) {
        // `Z` is mentioned by the proposal for shell exit but never defined.
        tracing::debug!("OSC 133: exit marker ignored; body length {raw_len}");
    } else if is_known_ftcs_marker(body) {
        // A known marker whose identifier is not UTF-8 or is over the cap:
        // dropped whole, without a warning. The program chose the content, so
        // only the body's length is logged.
        tracing::debug!(
            "OSC 133: marker with an unusable identifier dropped; body length {raw_len}"
        );
    } else {
        // Unknown or malformed OSC 133: the marker letter is not one we
        // recognise (e.g. a future FTCS addition like `E`), or
        // the parameter list was empty. Unlike a known-foreign marker,
        // this is a genuine gap — the OSC 133 surface may have grown a
        // variant we do not handle, or a program sent something
        // malformed. Log it at warn so the unhandled surface can be
        // audited, with no content: kitty's shell integration carries
        // command lines in OSC 133, so the debug line gives the body's
        // length only.
        tracing::warn!("OSC 133: unrecognised or malformed FTCS marker");
        tracing::debug!("OSC 133: unrecognised or malformed FTCS marker; body length {raw_len}");
    }
}

/// Dispatch a finished OSC body to the handler for `osc_target`.
///
/// `raw_params` is the whole OSC body (`number[;rest]`, terminator stripped).
/// Every target consumes it directly. `terminator` is how the sequence ended;
/// the targets that can be queried carry it so the reply ends the same way.
fn dispatch_osc_target(
    osc_target: &OscTarget,
    raw_params: &[u8],
    terminator: OscTerminator,
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    match *osc_target {
        // OSC 10-19 — dynamic colour set / query; OSC 110-119 — reset. Parsed
        // from the raw bytes (a colour name may contain spaces).
        OscTarget::DynamicColors(start_code) => {
            handle_osc_dynamic_colors(start_code, raw_params, terminator, output);
            ParserOutcome::Finished
        }
        OscTarget::ResetDynamicColor(reset_code) => {
            handle_osc_reset_dynamic_color(reset_code, output);
            ParserOutcome::Finished
        }
        // OSC 21 — kitty colour control. Parsed from the raw bytes: the body
        // is `key[=value]` fields, and a value may be a colour name with spaces.
        OscTarget::ColorControl => {
            handle_osc_color_control(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        // OSC 30001 / 30101 — kitty colour stack push and pop. Any body after
        // the number is ignored.
        OscTarget::PushColors => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::PushColors));
            ParserOutcome::Finished
        }
        OscTarget::PopColors => {
            output.push(TerminalOutput::OscResponse(AnsiOscType::PopColors));
            ParserOutcome::Finished
        }
        OscTarget::IconNameAndTitle => {
            push_osc_title(raw_params, output, AnsiOscType::SetIconNameAndTitle)
        }
        OscTarget::TitleBar => push_osc_title(raw_params, output, AnsiOscType::SetTitleBar),
        OscTarget::IconName => push_osc_title(raw_params, output, AnsiOscType::SetIconName),
        OscTarget::Ftcs => {
            handle_osc_ftcs(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::Clipboard => {
            handle_osc_clipboard(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        OscTarget::PaletteColor => {
            handle_osc_palette_color(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        OscTarget::ResetPaletteColor => {
            handle_osc_reset_palette(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::RemoteHost => push_osc_text(raw_params, output, AnsiOscType::RemoteHost),
        OscTarget::Url => handle_osc_url(raw_params, output),
        // OSC 22 — kitty pointer shapes (set / push / pop / query). Parsed from
        // the raw bytes: the body is a comma-separated name list.
        OscTarget::PointerShape => {
            handle_osc_pointer_shape(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        OscTarget::ITerm2 => {
            handle_osc_iterm2(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::ShellInfo => {
            handle_osc_shell_info(raw_params, output);
            ParserOutcome::Finished
        }
        // OSC 7501 — Program Status. Parsed from the raw bytes: the body is a
        // `:`-separated pair list, not a `;`-separated token list.
        OscTarget::ProgramStatus => {
            handle_osc_program_status(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        // OSC 5113 — kitty file transfer. The body after `5113;` is parsed
        // into a command; one that is not a command is reported as malformed,
        // with no body.
        OscTarget::KittyFileTransfer => {
            let body = raw_params
                .iter()
                .position(|b| *b == b';')
                .and_then(|sep| raw_params.get(sep + 1..))
                .unwrap_or_default();
            output.push(TerminalOutput::OscResponse(
                parse_file_transfer(body)
                    .map_or(AnsiOscType::KittyFileTransferMalformed, |command| {
                        AnsiOscType::KittyFileTransfer(Box::new(command))
                    }),
            ));
            ParserOutcome::Finished
        }
        // OSC 5522 — kitty clipboard. Parsed from the raw bytes: the metadata
        // is `:`-separated and the payload is base64 that may follow.
        OscTarget::KittyClipboard => {
            handle_osc_kitty_clipboard(raw_params, output);
            ParserOutcome::Finished
        }
        // OSC 9 / OSC 777 — desktop notifications.  Parsed from the
        // raw bytes so notification bodies containing `;` survive intact.
        OscTarget::Notify9 => {
            handle_osc_notify_9(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::Notify777 => {
            handle_osc_notify_777(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::Notify99 => {
            handle_osc_notify_99(raw_params, terminator, output);
            ParserOutcome::Finished
        }
        // OSC 66 — kitty text sizing. Parsed from the raw bytes: the text
        // after the metadata may contain `;`.
        OscTarget::TextSizing => {
            handle_osc_text_sizing(raw_params, output);
            ParserOutcome::Finished
        }
        OscTarget::Unknown => {
            warn_unknown_osc(raw_params);
            ParserOutcome::Finished
        }
    }
}

/// Unknown OSC sequences are silently consumed (like xterm/VTE). The warn
/// carries only the OSC number, and only when the text before the first `;`
/// parses as a number (an unmapped OSC number); a non-numeric first token is
/// attacker text and is reported as "non-numeric". An adjacent `debug!` gives
/// the body's length and nothing of its content.
fn warn_unknown_osc(raw_params: &[u8]) {
    let number_bytes = raw_params.split(|b| *b == b';').next().unwrap_or_default();
    let number = std::str::from_utf8(number_bytes)
        .ok()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u32>().ok());
    if let Some(n) = number {
        tracing::warn!("Unknown OSC Target (silently consumed): OSC {n}");
    } else {
        tracing::warn!("Unknown OSC Target (silently consumed): non-numeric OSC number");
    }
    tracing::debug!("Unknown OSC; body length {}", raw_params.len());
}

// Detects the full OSC terminator (BEL or `ESC \`) at the end of the accumulated buffer.
// `push` removes exactly the matched terminator once this returns true.
const fn is_osc_terminator(b: &[u8]) -> bool {
    matches!(b, [.., 0x07] | [.., 0x1b, 0x5c])
}

/// How a byte inside an OSC string is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OscByteClass {
    /// Stored in the body (printable, 0x80–0xFF, and the BEL / ESC that the
    /// terminator check needs).
    Body,
    /// Dropped without ending the sequence: every C0 byte other than BEL, ESC,
    /// CAN and SUB, plus DEL (ECMA-48 command strings exclude them; xterm and
    /// the DEC VT500 parser ignore them).
    Ignored,
    /// CAN (0x18) or SUB (0x1A): cancels the sequence.
    Cancel,
}

const fn osc_byte_class(b: u8) -> OscByteClass {
    match b {
        0x18 | 0x1a => OscByteClass::Cancel,
        0x07 | 0x1b => OscByteClass::Body,
        0x00..=0x1f | 0x7f => OscByteClass::Ignored,
        _ => OscByteClass::Body,
    }
}

/// Whether `b` belongs to a run of plain body bytes (see
/// [`AnsiOscParser::body_run_len`]): printable ASCII, plus `0x80`–`0xFF` under
/// S7C1T, where they are body bytes. Under S8C1T the high bytes may be C1
/// controls or UTF-8 and stay on the per-byte path.
const fn is_run_byte(b: u8, s8c1t: S8c1t) -> bool {
    match b {
        0x20..=0x7e => true,
        0x80..=0xff => matches!(s8c1t, S8c1t::SevenBit),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::handle_osc_kitty_clipboard;
    use super::{
        AnsiOscParser, AnsiOscParserState, MAX_OSC_BYTES, MAX_OSC_CLIPBOARD_BYTES,
        MAX_OSC_COLOR_CONTROL_BYTES, MAX_OSC_FILE_TRANSFER_BYTES, MAX_OSC_KITTY_CLIPBOARD_BYTES,
        MAX_OSC_LARGE_BYTES, MAX_OSC_PROGRAM_STATUS_BYTES, MAX_OSC_TEXT_SIZING_BYTES,
        MAX_TITLE_BYTES, OscLimit, OscTraceLabel,
    };
    use crate::ansi::{FreminalAnsiParser, ParserOutcome};
    use crate::ansi_components::osc_clipboard::MAX_OSC52_WRITE_BYTES;
    use freminal_common::buffer_states::file_transfer::{FtAction, SafeString};
    use freminal_common::buffer_states::ftcs::{FinishStatus, FtcsMarker, MarkerKey, PromptKind};
    use freminal_common::buffer_states::modes::s8c1t::S8c1t;
    use freminal_common::buffer_states::osc::{AnsiOscType, OscTarget, UrlResponse};
    use freminal_common::buffer_states::osc_color::{
        ColorRequest, DynamicColorOp, PaletteColorOp, PaletteReset,
    };
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::pointer_shape::{
        PointerShape, PointerShapeEntry, PointerShapeOp, PointerShapeQuery,
    };
    use freminal_common::buffer_states::terminal_output::TerminalOutput;
    use freminal_common::buffer_states::url::Url;
    use freminal_common::colors::DynamicColorSlot;

    fn feed_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        output
    }

    // ------------------------------------------------------------------
    // push() state machine tests
    // ------------------------------------------------------------------

    #[test]
    fn push_after_finished_returns_invalid() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        // Feed a complete BEL-terminated sequence
        for &b in b"10;?\x07" {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        assert_eq!(parser.state, AnsiOscParserState::Finished);
        // Pushing after finish should return Invalid
        let result = parser.push(b'x');
        assert!(matches!(result, ParserOutcome::Invalid(_)));
    }

    // ------------------------------------------------------------------
    // OSC 10 / 11 / 12 — foreground / background / cursor color queries
    // (the full value grammar is tested in `osc_colors`)
    // ------------------------------------------------------------------

    fn dynamic_query(slot: DynamicColorSlot) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::DynamicColors(
            vec![DynamicColorOp {
                slot,
                request: ColorRequest::Query,
            }],
            OscTerminator::Bel,
        ))
    }

    #[test]
    fn a_query_records_the_terminator_that_ended_it() {
        // BEL, `ESC \`, the 8-bit C1 ST and a bare ESC (which also ends a
        // string) each reach dispatch as the terminator they were.
        let bel = feed_osc(b"10;?\x07");
        assert_eq!(bel, [dynamic_query(DynamicColorSlot::Foreground)]);

        let st = feed_osc(b"10;?\x1b\\");
        assert_eq!(
            st,
            [TerminalOutput::OscResponse(AnsiOscType::DynamicColors(
                vec![DynamicColorOp {
                    slot: DynamicColorSlot::Foreground,
                    request: ColorRequest::Query,
                }],
                OscTerminator::St,
            ))]
        );

        let mut parser = AnsiOscParser::new();
        let mut c1 = Vec::new();
        for &b in b"10;?" {
            parser.ansiparser_inner_osc(b, &mut c1);
        }
        assert_eq!(parser.terminate_c1_st(&mut c1), ParserOutcome::Finished);
        assert_eq!(c1, st);

        let mut at_esc = Vec::new();
        let mut parser = AnsiOscParser::new();
        for &b in b"10;?\x1bA" {
            parser.ansiparser_inner_osc(b, &mut at_esc);
        }
        assert_eq!(at_esc, st);
    }

    #[test]
    fn osc10_foreground_query() {
        // OSC 10 ; ? BEL
        assert_eq!(
            feed_osc(b"10;?\x07"),
            [dynamic_query(DynamicColorSlot::Foreground)]
        );
    }

    #[test]
    fn osc11_background_query() {
        // OSC 11 ; ? BEL
        assert_eq!(
            feed_osc(b"11;?\x07"),
            [dynamic_query(DynamicColorSlot::Background)]
        );
    }

    #[test]
    fn osc12_cursor_color_query() {
        // OSC 12 ; ? BEL
        assert_eq!(
            feed_osc(b"12;?\x07"),
            [dynamic_query(DynamicColorSlot::Cursor)]
        );
    }

    // ------------------------------------------------------------------
    // OSC 22 — pointer (cursor) shape
    // ------------------------------------------------------------------

    fn pointer_op(op: PointerShapeOp) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::PointerShape(op, OscTerminator::Bel))
    }

    #[test]
    fn osc22_set_pointer_shape_text() {
        // OSC 22 ; text BEL
        assert_eq!(
            feed_osc(b"22;text\x07"),
            [pointer_op(PointerShapeOp::Set(vec![
                PointerShapeEntry::Shape(PointerShape::Text)
            ]))]
        );
    }

    #[test]
    fn osc22_set_pointer_shape_crosshair() {
        // OSC 22 ; crosshair BEL
        assert_eq!(
            feed_osc(b"22;crosshair\x07"),
            [pointer_op(PointerShapeOp::Set(vec![
                PointerShapeEntry::Shape(PointerShape::Crosshair)
            ]))]
        );
    }

    #[test]
    fn osc22_empty_shape_is_an_unset_entry() {
        // OSC 22 ; BEL — an empty name stores the "unset" entry (kitty).
        assert_eq!(
            feed_osc(b"22;\x07"),
            [pointer_op(PointerShapeOp::Set(vec![
                PointerShapeEntry::Unset
            ]))]
        );
    }

    #[test]
    fn osc22_no_param_is_an_unset_entry() {
        // OSC 22 BEL — no `;` at all is an empty set.
        assert_eq!(
            feed_osc(b"22\x07"),
            [pointer_op(PointerShapeOp::Set(vec![
                PointerShapeEntry::Unset
            ]))]
        );
    }

    #[test]
    fn osc22_unknown_name_is_dropped_not_reset() {
        assert_eq!(
            feed_osc(b"22;banana\x07"),
            [pointer_op(PointerShapeOp::Set(vec![]))]
        );
    }

    #[test]
    fn osc22_push_pop_query_prefixes_through_the_parser() {
        assert_eq!(
            feed_osc(b"22;>wait,help\x07"),
            [pointer_op(PointerShapeOp::Push(vec![
                PointerShape::Wait,
                PointerShape::Help
            ]))]
        );
        assert_eq!(feed_osc(b"22;<\x07"), [pointer_op(PointerShapeOp::Pop)]);
        assert_eq!(
            feed_osc(b"22;?__current__,text\x07"),
            [pointer_op(PointerShapeOp::Query(vec![
                PointerShapeQuery::Current,
                PointerShapeQuery::Supported
            ]))]
        );
    }

    #[test]
    fn osc22_through_the_full_parser_with_st_terminator() {
        let mut parser = FreminalAnsiParser::new();
        let output = parser.push(b"\x1b]22;>fleur\x1b\\");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::PointerShape(
                PointerShapeOp::Push(vec![PointerShape::Move]),
                OscTerminator::St,
            ))]
        );
    }

    // ------------------------------------------------------------------
    // OSC 52 — clipboard (via osc.rs dispatcher)
    // ------------------------------------------------------------------

    #[test]
    fn osc52_query_dispatched_correctly() {
        let output = feed_osc(b"52;c;?\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::QueryClipboard(_, OscTerminator::Bel))
        ));
    }

    // ------------------------------------------------------------------
    // OSC 4 — palette color (via dispatcher)
    // ------------------------------------------------------------------

    #[test]
    fn osc4_dispatched_correctly() {
        let output = feed_osc(b"4;7;rgb:ff/00/00\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::PaletteColors(
                vec![PaletteColorOp {
                    index: 7,
                    request: ColorRequest::Set((0xff, 0x00, 0x00)),
                }],
                OscTerminator::Bel,
            ))]
        );
    }

    // ------------------------------------------------------------------
    // OSC 104 — reset palette (via dispatcher)
    // ------------------------------------------------------------------

    #[test]
    fn osc104_dispatched_correctly() {
        let output = feed_osc(b"104\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(
                AnsiOscType::ResetPaletteColors(PaletteReset::All)
            )]
        );
    }

    // ------------------------------------------------------------------
    // Known-but-unimplemented targets (silently consumed)
    // ------------------------------------------------------------------

    #[test]
    fn osc13_mouse_foreground_silently_consumed() {
        // OSC 13 — MouseForeground — known but unimplemented
        let output = feed_osc(b"13;?\x07");
        assert_eq!(output, []);
    }

    #[test]
    fn osc14_mouse_background_silently_consumed() {
        // OSC 14 — MouseBackground — known but unimplemented
        let output = feed_osc(b"14;?\x07");
        assert_eq!(output, []);
    }

    #[test]
    fn osc66_legacy_colour_scheme_body_draws_nothing() {
        // `66;dark` was once a colour-scheme notification. Under text sizing it
        // is a lone metadata item with no text field, so it produces nothing.
        let output = feed_osc(b"66;dark\x07");
        assert_eq!(output, []);
    }

    // ------------------------------------------------------------------
    // Unknown OSC targets (silently consumed with warn)
    // ------------------------------------------------------------------

    #[test]
    fn unknown_osc_target_silently_consumed() {
        // OSC 999 — totally unknown target
        let output = feed_osc(b"999;whatever\x07");
        assert_eq!(output, []);
    }

    // ------------------------------------------------------------------
    // trace_str coverage
    // ------------------------------------------------------------------

    #[test]
    fn trace_str_returns_string() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in b"10;?\x07" {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        // trace_str renders the accumulated OSC params (bounded for logging)
        let _ = parser.trace_str();
    }

    // =========================================================================
    // Coverage-gap tests
    // =========================================================================

    // ── Empty body after stripping the terminator ───────────────────────────
    // BEL alone terminates the OSC, but after stripping the terminator byte
    // the body is empty, so there is no OSC number and `ansiparser_inner_osc`
    // reports `Invalid`.
    #[test]
    fn empty_osc_just_bel_terminator() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        let result = parser.ansiparser_inner_osc(0x07, &mut output);
        assert!(matches!(result, ParserOutcome::Invalid(_)));
    }

    // ── OSC 133 (FTCS) ──────────────────────────────────────────────────────
    #[test]
    fn osc133_ftcs_prompt_start() {
        // OSC 133 ; A ; freminal=1 ; fid=t1 BEL — FTCS prompt start (freminal format)
        let output = feed_osc(b"133;A;freminal=1;fid=t1\x07");
        assert_eq!(output.len(), 2);
        assert_eq!(output[0], prompt_start_seen());
        assert!(matches!(
            &output[1],
            TerminalOutput::OscResponse(AnsiOscType::Ftcs(_))
        ));
    }

    /// The signal an `OSC 133 ; A` from any emitter pushes ahead of whatever
    /// the tagged-marker gate pushes.
    fn prompt_start_seen() -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::PromptStartSeen)
    }

    #[test]
    fn osc133_prompt_start_signal_only_for_the_bare_a_marker() {
        for seq in [
            &b"133;A\x07"[..],
            b"133;A;aid=1\x07",
            b"133;;A\x07",
            b"133;A;freminal=1;fid=x\x07",
        ] {
            assert_eq!(feed_osc(seq).first(), Some(&prompt_start_seen()), "{seq:?}");
        }
        for seq in [
            &b"133;B\x07"[..],
            b"133;C\x07",
            b"133;D;0\x07",
            b"133;P;k=i\x07",
            b"133;Z\x07",
            b"133;AB\x07",
            b"133;a\x07",
            b"133;x;A\x07",
            b"133;A=1\x07",
            b"133;B;freminal=1;fid=x\x07",
            b"133\x07",
        ] {
            assert!(
                !feed_osc(seq).contains(&prompt_start_seen()),
                "{seq:?} must not signal a prompt start"
            );
        }
    }

    #[test]
    fn osc133_prompt_start_signal_survives_an_unusable_identifier() {
        // The marker does not parse (identifier over the cap), but a primary
        // prompt start is still a prompt start and signals it; a secondary
        // one does not.
        let over = "a".repeat(freminal_common::buffer_states::ftcs::MAX_FTCS_AID_LEN + 1);
        let primary = feed_osc(format!("133;A;aid={over}\x07").as_bytes());
        assert_eq!(primary, [prompt_start_seen()]);
        let secondary = feed_osc(format!("133;A;k=s;aid={over}\x07").as_bytes());
        assert!(secondary.is_empty(), "{secondary:?}");
    }

    #[test]
    fn osc133_ftcs_command_start() {
        // OSC 133 ; B ; freminal=1 ; fid=t1 BEL — FTCS command start (freminal format)
        let output = feed_osc(b"133;B;freminal=1;fid=t1\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::Ftcs(_))
        ));
    }

    #[test]
    fn osc133_ftcs_command_output_start() {
        // OSC 133 ; C ; freminal=1 ; fid=t1 BEL — FTCS output start (freminal format)
        let output = feed_osc(b"133;C;freminal=1;fid=t1\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::Ftcs(_))
        ));
    }

    #[test]
    fn osc133_ftcs_command_done_with_exit_code() {
        // OSC 133 ; D ; 0 ; freminal=1 ; fid=t1 BEL — FTCS done (freminal format)
        let output = feed_osc(b"133;D;0;freminal=1;fid=t1\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::Ftcs(_))
        ));
    }

    #[test]
    fn osc133_ftcs_plain_marker_is_a_foreign_marker() {
        // OSC 133 ; A BEL — a plain marker is parsed, with a foreign key
        let output = feed_osc(b"133;A\x07");
        assert_eq!(
            output,
            [
                prompt_start_seen(),
                TerminalOutput::OscResponse(AnsiOscType::Ftcs(FtcsMarker::PromptStart {
                    key: MarkerKey::foreign(None),
                    kind: PromptKind::Initial,
                    click: None,
                })),
            ]
        );
    }

    #[test]
    fn osc133_ftcs_foreign_marker_is_parsed_with_its_aid() {
        // OSC 133 ; A ; aid=12345 BEL — a marker from another emitter
        let output = feed_osc(b"133;A;aid=12345\x07");
        assert_eq!(
            output,
            [
                prompt_start_seen(),
                TerminalOutput::OscResponse(AnsiOscType::Ftcs(FtcsMarker::PromptStart {
                    key: MarkerKey::foreign(Some("12345".to_owned())),
                    kind: PromptKind::Initial,
                    click: None,
                })),
            ]
        );
    }

    #[test]
    fn osc133_ftcs_unknown_marker_consumed_and_logged() {
        // OSC 133 ; E BEL — `E` is NOT a known FTCS marker, so this is
        // treated as an unrecognised OSC 133: no buffer output, but it IS
        // logged at warn so a new/unknown OSC 133 variant surfaces for
        // auditing rather than vanishing.  The log line carries no payload.
        let output = feed_osc(b"133;E\x07");
        assert_eq!(output, []);
        let events = crate::log_capture::capture(|| {
            assert_eq!(feed_osc(b"133;E\x07"), []);
        });
        assert!(
            !crate::log_capture::warnings(&events).is_empty(),
            "an unknown marker must warn: {events:?}"
        );
    }

    #[test]
    fn osc133_markers_without_an_effect_produce_nothing_and_do_not_warn() {
        for seq in [
            &b"133;k;start_kitty\x07"[..],
            b"133;Z;aid=fish1\x07",
            b"133;Z\x07",
        ] {
            let events = crate::log_capture::capture(|| {
                assert_eq!(feed_osc(seq), [], "{seq:?}");
            });
            assert!(
                crate::log_capture::warnings(&events).is_empty(),
                "{seq:?} must not warn: {events:?}"
            );
        }
    }

    #[test]
    fn osc133_fresh_line_is_passed_on_with_either_terminator() {
        let expected = [TerminalOutput::OscResponse(AnsiOscType::Ftcs(
            FtcsMarker::FreshLine,
        ))];
        assert_eq!(feed_osc(b"133;L\x07"), expected);
        assert_eq!(feed_osc(b"133;L\x1b\\"), expected);
    }

    #[test]
    fn osc133_secondary_prompt_is_not_a_prompt_start_signal() {
        let output = feed_osc(b"133;A;k=s\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::Ftcs(
                FtcsMarker::PromptStart {
                    key: MarkerKey::foreign(None),
                    kind: PromptKind::Secondary,
                    click: None,
                }
            ))]
        );
    }

    #[test]
    fn osc133_new_command_is_a_prompt_start_signal() {
        let output = feed_osc(b"133;N;aid=x\x07");
        assert_eq!(
            output,
            [
                prompt_start_seen(),
                TerminalOutput::OscResponse(AnsiOscType::Ftcs(FtcsMarker::NewCommand {
                    key: MarkerKey::foreign(Some("x".to_owned())),
                    kind: PromptKind::Initial,
                    click: None,
                })),
            ]
        );
    }

    #[test]
    fn osc133_known_foreign_markers_are_parsed() {
        let foreign = MarkerKey::foreign(None);
        for (seq, expected) in [
            (
                b"133;B\x07".as_slice(),
                FtcsMarker::CommandStart {
                    key: foreign.clone(),
                },
            ),
            (
                b"133;C\x07".as_slice(),
                FtcsMarker::OutputStart {
                    key: foreign.clone(),
                },
            ),
            (
                b"133;D;1\x07".as_slice(),
                FtcsMarker::CommandFinished {
                    key: foreign,
                    status: FinishStatus::Code(1),
                },
            ),
        ] {
            let output = feed_osc(seq);
            assert_eq!(ftcs_marker(&output), &expected, "sequence {seq:?}");
        }
    }

    #[test]
    fn osc133_known_marker_with_an_over_long_aid_is_dropped_silently() {
        let mut seq = b"133;C;aid=".to_vec();
        seq.extend(std::iter::repeat_n(b'x', 129));
        seq.push(0x07);
        let events = crate::log_capture::capture(|| {
            assert_eq!(feed_osc(&seq), []);
        });
        assert!(
            crate::log_capture::warnings(&events).is_empty(),
            "a dropped known marker must not warn: {events:?}"
        );
    }

    // ── OSC 7 (RemoteHost) ──────────────────────────────────────────────────
    #[test]
    fn osc7_remote_host() {
        // OSC 7 ; file:///home/user BEL
        let output = feed_osc(b"7;file:///home/user\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::RemoteHost(
                "file:///home/user".to_owned()
            ))]
        );
    }

    // ── Reset color OSCs ────────────────────────────────────────────────────
    #[test]
    fn osc112_reset_cursor_color() {
        // OSC 112 BEL — reset cursor color
        let output = feed_osc(b"112\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::ResetDynamicColor(
                DynamicColorSlot::Cursor
            ))]
        );
    }

    #[test]
    fn osc110_reset_foreground() {
        // OSC 110 BEL — reset foreground color
        let output = feed_osc(b"110\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::ResetDynamicColor(
                DynamicColorSlot::Foreground
            ))]
        );
    }

    #[test]
    fn osc111_reset_background() {
        // OSC 111 BEL — reset background color
        let output = feed_osc(b"111\x07");
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::ResetDynamicColor(
                DynamicColorSlot::Background
            ))]
        );
    }

    // ── OSC 8 (URL) ─────────────────────────────────────────────────────────
    #[test]
    fn osc8_url() {
        // OSC 8 ; ; https://example.com BEL
        let output = feed_osc(b"8;;https://example.com\x07");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::Url(_))
        ));
    }

    // ── OSC title sequences ─────────────────────────────────────────────────
    #[test]
    fn osc0_sets_icon_name_and_title() {
        // OSC 0 ; My Title BEL — set the icon name and the window title
        let output = feed_osc(b"0;My Title\x07");
        assert_eq!(
            output,
            vec![TerminalOutput::OscResponse(
                AnsiOscType::SetIconNameAndTitle("My Title".to_owned())
            )]
        );
    }

    #[test]
    fn osc1_sets_icon_name_only() {
        // OSC 1 ; Icon BEL — set the icon name only
        let output = feed_osc(b"1;Icon\x07");
        assert_eq!(
            output,
            vec![TerminalOutput::OscResponse(AnsiOscType::SetIconName(
                "Icon".to_owned()
            ))]
        );
    }

    #[test]
    fn osc2_sets_window_title_only() {
        // OSC 2 ; Another Title BEL — set the window title only
        let output = feed_osc(b"2;Another Title\x07");
        assert_eq!(
            output,
            vec![TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(
                "Another Title".to_owned()
            ))]
        );
    }

    // ── Terminator stripping removes exactly the terminator ─────────────────
    fn title_of(output: &[TerminalOutput]) -> &str {
        match output {
            [TerminalOutput::OscResponse(AnsiOscType::SetIconNameAndTitle(t))] => t.as_str(),
            other => panic!("expected a single SetIconNameAndTitle, got {other:?}"),
        }
    }

    #[test]
    fn osc_title_ending_in_backslash_bel_keeps_backslash() {
        let output = feed_osc(b"0;C:\\\x07");
        assert_eq!(title_of(&output), "C:\\");
    }

    #[test]
    fn osc_title_ending_in_backslash_st_keeps_backslash() {
        let output = feed_osc(b"0;C:\\\x1b\\");
        assert_eq!(title_of(&output), "C:\\");
    }

    #[test]
    fn osc_title_ending_in_two_backslashes_bel_keeps_both() {
        let output = feed_osc(b"0;a\\\\\x07");
        assert_eq!(title_of(&output), "a\\\\");
    }

    #[test]
    fn osc_body_ending_in_bare_esc_does_not_include_the_esc() {
        // OSC 9 ; hi ESC BEL — the ESC is not followed by `\`, so it ends the
        // string and starts a new escape sequence. It is not part of the body,
        // and BEL is not the terminator but the byte after the ESC.
        let (output, outcome) = feed_osc_with_outcome(b"9;hi\x1b\x07");
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
        assert_eq!(output.len(), 1);
        match &output[0] {
            TerminalOutput::OscResponse(AnsiOscType::Notify { body, .. }) => {
                assert_eq!(body, "hi");
            }
            other => panic!("expected Notify, got {other:?}"),
        }
    }

    #[test]
    fn push_strips_one_byte_for_bel_and_two_for_st() {
        let mut bel = AnsiOscParser::new();
        for &b in b"0;a\\\x07" {
            bel.push(b);
        }
        assert_eq!(bel.params, b"0;a\\");

        let mut st = AnsiOscParser::new();
        for &b in b"0;a\\\x1b\\" {
            st.push(b);
        }
        assert_eq!(st.params, b"0;a\\");

        // A bare ESC is not part of the body either: ESC BEL ends the string at
        // the ESC, and BEL is left for the new escape sequence.
        let mut esc_bel = AnsiOscParser::new();
        let mut last = ParserOutcome::Continue;
        for &b in b"0;a\x1b\x07" {
            last = esc_bel.push(b);
        }
        assert_eq!(last, ParserOutcome::FinishedAtEsc);
        assert_eq!(esc_bel.params, b"0;a");
    }

    // ── ST terminator (ESC \) ───────────────────────────────────────────────
    #[test]
    fn osc_with_st_terminator() {
        // OSC 0 ; Title ESC \ — terminated with ST instead of BEL
        let output = feed_osc(b"0;Title\x1b\\");
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::SetIconNameAndTitle(_))
        ));
    }

    // ── Raw-body dispatch ───────────────────────────────────────────────────

    /// Feed a full OSC body and return both the output and the outcome of the
    /// final byte.
    fn feed_osc_with_outcome(payload: &[u8]) -> (Vec<TerminalOutput>, ParserOutcome) {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        let mut outcome = ParserOutcome::Continue;
        for &b in payload {
            outcome = parser.ansiparser_inner_osc(b, &mut output);
        }
        (output, outcome)
    }

    fn assert_no_invalid(output: &[TerminalOutput], outcome: &ParserOutcome) {
        assert!(
            !output.iter().any(|o| matches!(o, TerminalOutput::Invalid)),
            "unexpected TerminalOutput::Invalid in {output:?}"
        );
        assert_eq!(*outcome, ParserOutcome::Finished);
    }

    fn assert_invalid(payload: &[u8]) {
        let (output, outcome) = feed_osc_with_outcome(payload);
        assert!(
            output.iter().any(|o| matches!(o, TerminalOutput::Invalid)),
            "expected TerminalOutput::Invalid for {payload:?}, got {output:?}"
        );
        assert!(
            matches!(&outcome, ParserOutcome::Invalid(m) if m.starts_with("Invalid OSC params: body length ")),
            "unexpected outcome {outcome:?}"
        );
    }

    #[test]
    fn osc9_with_latin1_byte_reaches_handler() {
        // The OSC 9 handler validates UTF-8 itself and drops the payload. It
        // emits nothing, so its own debug line is the proof it ran.
        let events = crate::log_capture::capture(|| {
            let (output, outcome) = feed_osc_with_outcome(b"9;naiv\xe9\x07");
            assert_no_invalid(&output, &outcome);
            assert_eq!(output, []);
        });
        assert!(
            events
                .iter()
                .any(|(_, m)| m.contains("OSC notification: non-UTF-8 payload")),
            "the OSC 9 handler did not run: {events:?}"
        );
    }

    #[test]
    fn osc9_valid_notification_still_dispatched() {
        let (output, outcome) = feed_osc_with_outcome(b"9;hello; world\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::Notify { .. })
        ));
    }

    #[test]
    fn osc777_with_latin1_byte_reaches_handler() {
        // The handler emits nothing for a non-UTF-8 payload, so its own
        // debug line is the proof it ran.
        let events = crate::log_capture::capture(|| {
            let (output, outcome) = feed_osc_with_outcome(b"777;notify;t\xe9;body\x07");
            assert_no_invalid(&output, &outcome);
            assert_eq!(output, []);
        });
        assert!(
            events
                .iter()
                .any(|(_, m)| m.contains("OSC notification: non-UTF-8 payload")),
            "the OSC 777 handler did not run: {events:?}"
        );
    }

    #[test]
    fn osc99_with_latin1_byte_reaches_handler() {
        // A Latin-1 byte inside the value of an unknown metadata key does not
        // make the sequence Invalid, and the OSC 99 handler still emits its
        // command (a plain, complete payload).
        let (output, outcome) = feed_osc_with_outcome(b"99;i=1:d=1:z=naiv\xe9;hello\x07");
        assert_no_invalid(&output, &outcome);
        assert!(
            matches!(
                output.as_slice(),
                [TerminalOutput::OscResponse(AnsiOscType::Notify99(..))]
            ),
            "the OSC 99 handler did not emit a command: {output:?}"
        );
    }

    #[test]
    fn osc1337_with_latin1_byte_reaches_handler() {
        // Unrecognised iTerm2 sub-command carrying a non-UTF-8 byte: the
        // handler reports it as unknown; the parser must not flag the
        // sequence invalid.
        let (output, outcome) = feed_osc_with_outcome(b"1337;SetMark\xe9=1\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::ITerm2Unknown)]
        );
    }

    #[test]
    fn osc1338_with_latin1_byte_reaches_handler() {
        // The handler emits nothing for a non-UTF-8 path, so its own warn is
        // the proof it ran.
        let events = crate::log_capture::capture(|| {
            let (output, outcome) = feed_osc_with_outcome(b"1338;HISTFILE=/home/\xe9/h\x07");
            assert_no_invalid(&output, &outcome);
            assert_eq!(output, []);
        });
        assert!(
            crate::log_capture::warnings(&events)
                .iter()
                .any(|(_, m)| m.contains("OSC 1338 HISTFILE=: non-UTF-8 path")),
            "the OSC 1338 handler did not run: {events:?}"
        );
    }

    #[test]
    fn osc1338_valid_histfile_still_dispatched() {
        let (output, outcome) = feed_osc_with_outcome(b"1338;HISTFILE=/home/u/h\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output.len(), 1);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::ShellInfoHistFile(_))
        ));
    }

    #[test]
    fn osc52_with_a_non_utf8_byte_is_a_bad_payload_not_invalid() {
        // No target tokenises the body any more: OSC 52 takes its parameters
        // as raw bytes, so a non-UTF-8 byte is an invalid base64 character
        // and the write is discarded, as for any other bad character.
        let (output, outcome) = feed_osc_with_outcome(b"52;c;\xe9\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output, []);
    }

    #[test]
    fn osc52_all_digit_payload_is_data_not_a_number() {
        // "1234" is valid base64 (three bytes); a numeric tokeniser would have
        // read it as a number and dropped it.
        let (output, outcome) = feed_osc_with_outcome(b"52;c;1234\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(
                freminal_common::buffer_states::window_manipulation::Osc52Selection::Clipboard,
                freminal_common::buffer_states::window_manipulation::Osc52Payload::new(vec![
                    0xd7, 0x6d, 0xf8
                ]),
            ))]
        );
    }

    #[test]
    fn osc22_with_non_utf8_name_is_an_unknown_name_not_invalid() {
        let (output, outcome) = feed_osc_with_outcome(b"22;\xe9\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output, [pointer_op(PointerShapeOp::Set(vec![]))]);
    }

    // ── Colour targets split the raw body ───────────────────────────────────

    #[test]
    fn colour_targets_with_non_utf8_byte_are_skipped_not_invalid() {
        // A non-UTF-8 value is an invalid colour spec: skipped, never
        // `Invalid`. (OSC 10-12, 4 and 104 used to tokenise.)
        for payload in [
            &b"10;\xe9\x07"[..],
            b"11;\xe9\x07",
            b"12;\xe9\x07",
            b"4;1;\xe9\x07",
            b"104;\xe9\x07",
            b"110;\xe9\x07",
        ] {
            let (output, outcome) = feed_osc_with_outcome(payload);
            assert_no_invalid(&output, &outcome);
        }
    }

    #[test]
    fn non_utf8_in_later_pair_of_osc4_keeps_the_valid_pair() {
        let (output, outcome) = feed_osc_with_outcome(b"4;1;red;2;\xe9\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(AnsiOscType::PaletteColors(
                vec![PaletteColorOp {
                    index: 1,
                    request: ColorRequest::Set((255, 0, 0)),
                }],
                OscTerminator::Bel,
            ))]
        );
    }

    #[test]
    fn empty_osc_number_is_invalid() {
        assert_invalid(b";body\x07");
        assert_invalid(b"\x07");
    }

    #[test]
    fn non_numeric_osc_number_is_unknown_not_invalid() {
        let (output, outcome) = feed_osc_with_outcome(b"abc;body\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output, []);
    }

    #[test]
    fn non_utf8_osc_number_is_invalid() {
        assert_invalid(b"\xe9;body\x07");
        assert_invalid(b"9\xe9;body\x07");
    }

    #[test]
    fn unknown_target_with_non_utf8_body_consumed_without_invalid() {
        let (output, outcome) = feed_osc_with_outcome(b"999;\xe9\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(output, []);
    }

    #[test]
    fn logging_targets_with_non_utf8_body_consumed_without_invalid() {
        for payload in [&b"13;\xe9\x07"[..], b"66;\xe9\x07"] {
            let (output, outcome) = feed_osc_with_outcome(payload);
            assert_no_invalid(&output, &outcome);
            assert_eq!(output, []);
        }
    }

    // ── Titles and OSC 7 take the full remainder ────────────────────────────

    fn feed_text_osc(payload: &[u8]) -> Vec<TerminalOutput> {
        let (output, outcome) = feed_osc_with_outcome(payload);
        assert_no_invalid(&output, &outcome);
        output
    }

    fn set_title(text: &str) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(text.to_owned()))
    }

    #[test]
    fn osc2_title_keeps_semicolons() {
        assert_eq!(feed_text_osc(b"2;a;b\x07"), [set_title("a;b")]);
    }

    #[test]
    fn osc0_numeric_title_is_text() {
        assert_eq!(
            feed_text_osc(b"0;123\x07"),
            [TerminalOutput::OscResponse(
                AnsiOscType::SetIconNameAndTitle("123".to_owned())
            )]
        );
    }

    #[test]
    fn osc0_question_mark_title_is_text() {
        assert_eq!(
            feed_text_osc(b"0;?\x07"),
            [TerminalOutput::OscResponse(
                AnsiOscType::SetIconNameAndTitle("?".to_owned())
            )]
        );
    }

    #[test]
    fn osc2_empty_remainder_is_empty_title() {
        assert_eq!(feed_text_osc(b"2;\x07"), [set_title("")]);
    }

    #[test]
    fn osc2_without_separator_produces_no_output() {
        assert_eq!(feed_text_osc(b"2\x07"), []);
    }

    #[test]
    fn osc_title_non_utf8_produces_no_output_and_is_not_invalid() {
        for payload in [&b"2;t\xe9\x07"[..], b"0;t\xe9\x07", b"2;ok;\xe9\x07"] {
            assert_eq!(feed_text_osc(payload), []);
        }
    }

    #[test]
    fn osc1_icon_name_maps_to_set_icon_name() {
        assert_eq!(
            feed_text_osc(b"1;icon\x07"),
            [TerminalOutput::OscResponse(AnsiOscType::SetIconName(
                "icon".to_owned()
            ))]
        );
    }

    #[test]
    fn osc7_keeps_semicolons_in_uri() {
        assert_eq!(
            feed_text_osc(b"7;file://host/a;b\x07"),
            [TerminalOutput::OscResponse(AnsiOscType::RemoteHost(
                "file://host/a;b".to_owned()
            ))]
        );
    }

    #[test]
    fn osc7_without_separator_or_non_utf8_produces_no_output() {
        for payload in [&b"7\x07"[..], b"7;file://h\xe9/\x07"] {
            assert_eq!(feed_text_osc(payload), []);
        }
    }

    // ── OSC 8 parsed from the raw body ──────────────────────────────────────

    fn hyperlink(id: Option<&str>, url: &str) -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::Url(UrlResponse::Url(Url {
            id: id.map(str::to_owned),
            url: url.to_owned(),
        })))
    }

    fn hyperlink_end() -> TerminalOutput {
        TerminalOutput::OscResponse(AnsiOscType::Url(UrlResponse::End))
    }

    #[test]
    fn osc8_url_with_semicolon_is_one_link() {
        assert_eq!(
            feed_text_osc(b"8;;http://a;b\x07"),
            [hyperlink(None, "http://a;b")]
        );
    }

    #[test]
    fn osc8_id_is_parsed_from_params() {
        assert_eq!(
            feed_text_osc(b"8;foo=1:id=x;u\x07"),
            [hyperlink(Some("x"), "u")]
        );
    }

    #[test]
    fn osc8_empty_uri_and_bare_number_end_the_link() {
        for payload in [&b"8;;\x07"[..], b"8\x07", b"8;id=x\x07"] {
            assert_eq!(feed_text_osc(payload), [hyperlink_end()]);
        }
    }

    #[test]
    fn osc8_non_utf8_uri_produces_no_output_and_is_not_invalid() {
        for payload in [&b"8;;http://e\xe9\x07"[..], b"8;;ok;\xe9\x07"] {
            assert_eq!(feed_text_osc(payload), []);
        }
    }

    #[test]
    fn osc8_non_utf8_params_do_not_invalidate_the_sequence() {
        assert_eq!(
            feed_text_osc(b"8;\xe9=1:id=x;u\x07"),
            [hyperlink(Some("x"), "u")]
        );
    }

    // ── OSC 133 parsed from the raw body ────────────────────────────────────

    fn ftcs_marker(output: &[TerminalOutput]) -> &FtcsMarker {
        // A prompt start also pushes the prompt-start signal ahead of it.
        match output {
            [TerminalOutput::OscResponse(AnsiOscType::Ftcs(marker))]
            | [
                TerminalOutput::OscResponse(AnsiOscType::PromptStartSeen),
                TerminalOutput::OscResponse(AnsiOscType::Ftcs(marker)),
            ] => marker,
            other => panic!("expected a single FTCS marker, got {other:?}"),
        }
    }

    #[test]
    fn osc133_non_utf8_aid_drops_the_marker_without_invalid() {
        // A non-UTF-8 identifier drops the marker, but does not make the
        // sequence Invalid.
        let (output, outcome) = feed_osc_with_outcome(b"133;A;aid=\xe9;freminal=1;fid=x\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(
            output,
            [prompt_start_seen()],
            "no FTCS marker, only the signal"
        );
    }

    #[test]
    fn osc133_non_utf8_fid_is_a_foreign_marker_without_invalid() {
        let (output, outcome) = feed_osc_with_outcome(b"133;A;freminal=1;fid=\xe9\x07");
        assert_no_invalid(&output, &outcome);
        assert_eq!(
            ftcs_marker(&output),
            &FtcsMarker::PromptStart {
                key: MarkerKey::foreign(None),
                kind: PromptKind::Initial,
                click: None,
            }
        );
    }

    #[test]
    fn osc133_exit_code_with_leading_zeros_and_empty_fields() {
        let output = feed_osc(b"133;D;;007;;freminal=1;fid=t1\x07");
        assert_eq!(
            ftcs_marker(&output),
            &FtcsMarker::CommandFinished {
                key: MarkerKey::freminal("t1"),
                status: FinishStatus::Code(7),
            }
        );
    }

    #[test]
    fn osc133_without_body_is_consumed_without_output() {
        for payload in [&b"133\x07"[..], b"133;\x07", b"133;;\x07"] {
            let (output, outcome) = feed_osc_with_outcome(payload);
            assert_no_invalid(&output, &outcome);
            assert_eq!(output, [], "payload {payload:?}");
        }
    }

    // ── Byte caps ───────────────────────────────────────────────────────────

    /// An OSC body `prefix` padded with `x` to exactly `len` bytes.
    fn body_of_len(prefix: &[u8], len: usize) -> Vec<u8> {
        let mut body = prefix.to_vec();
        body.resize(len, b'x');
        body
    }

    /// A parser that has already accepted `body`, without a terminator.
    ///
    /// Sets `params` directly so the 64 MiB boundaries do not need a 64 MiB
    /// byte-at-a-time loop. The limit stays `Unclassified`, exactly as if the
    /// bytes had been pushed, because the OSC number is only examined once a
    /// push crosses the smallest cap.
    fn parser_with_body(body: Vec<u8>) -> AnsiOscParser {
        let mut parser = AnsiOscParser::new();
        parser.params = body;
        parser
    }

    #[test]
    fn exactly_at_cap_is_dispatched_with_bel_and_with_st() {
        // The cap counts the body before its terminator: `2;` + title.
        let body = body_of_len(b"2;", MAX_OSC_BYTES);
        for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output.len(), 1);
            let TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(title)) = &output[0] else {
                panic!("expected a title, got {:?}", output[0]);
            };
            // Dispatched, then truncated to the title cap.
            assert_eq!(title.len(), MAX_TITLE_BYTES);
        }
    }

    #[test]
    fn one_byte_over_cap_is_dropped() {
        let body = body_of_len(b"2;", MAX_OSC_BYTES + 1);
        for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output, []);
        }
    }

    #[test]
    fn cap_body_followed_by_a_bare_esc_is_dispatched_unless_over_the_cap() {
        // The ESC is not body: a MAX-byte body then ESC is exactly at the cap
        // and is dispatched; a MAX + 1 byte body is dropped.
        let mut at_cap = body_of_len(b"2;", MAX_OSC_BYTES);
        at_cap.extend_from_slice(b"\x1b\x07");
        let (output, outcome) = feed_osc_with_outcome(&at_cap);
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
        let [TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(title))] = output.as_slice()
        else {
            panic!("a MAX body must be dispatched, got {output:?}");
        };
        // Dispatched (not dropped), then truncated to the title cap.
        assert_eq!(title.len(), MAX_TITLE_BYTES);

        let mut over = body_of_len(b"2;", MAX_OSC_BYTES + 1);
        over.extend_from_slice(b"\x1b\x07");
        let (output, outcome) = feed_osc_with_outcome(&over);
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
        assert_eq!(output, [], "a MAX + 1 body must not be dispatched");
    }

    /// Feed `OSC 2 ; <title> BEL` and return the single resulting title.
    fn feed_title(title: &str) -> String {
        let payload = format!("2;{title}\x07");
        let output = feed_osc(payload.as_bytes());
        let [TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(t))] = output.as_slice() else {
            panic!("expected a single SetTitleBar, got {output:?}");
        };
        t.clone()
    }

    #[test]
    fn one_mebibyte_title_is_truncated_to_the_title_cap() {
        let title = "a".repeat(MAX_OSC_BYTES - 2);
        let result = feed_title(&title);
        assert_eq!(result.len(), MAX_TITLE_BYTES);
        assert!(result.bytes().all(|b| b == b'a'));
    }

    #[test]
    fn short_title_is_unchanged() {
        assert_eq!(feed_title("hello"), "hello");
        let at_cap = "b".repeat(MAX_TITLE_BYTES);
        assert_eq!(feed_title(&at_cap), at_cap);
    }

    #[test]
    fn icon_name_title_is_truncated_too() {
        let payload = format!("1;{}\x07", "i".repeat(MAX_TITLE_BYTES + 100));
        let output = feed_osc(payload.as_bytes());
        let [TerminalOutput::OscResponse(AnsiOscType::SetIconName(t))] = output.as_slice() else {
            panic!("expected a single SetIconName, got {output:?}");
        };
        assert_eq!(t.len(), MAX_TITLE_BYTES);
    }

    #[test]
    fn title_truncation_respects_utf8_char_boundaries() {
        // 2-byte (4096 is a multiple of 2: lands exactly on a boundary) and
        // 3-byte (4096 = 3 * 1365 + 1: the cap falls mid-character) chars.
        for (ch, width) in [("é", 2_usize), ("中", 3_usize)] {
            let title = ch.repeat(MAX_OSC_BYTES / width - 2);
            let result = feed_title(&title);
            assert!(result.len() <= MAX_TITLE_BYTES, "{ch}: {}", result.len());
            assert!(
                result.len() > MAX_TITLE_BYTES - width,
                "{ch}: truncated more than one character"
            );
            assert_eq!(result.len() % width, 0, "{ch}: split a character");
            assert!(result.chars().all(|c| c.to_string() == ch));
        }
    }

    #[test]
    fn remote_host_text_is_not_truncated() {
        let host = "h".repeat(MAX_TITLE_BYTES * 2);
        let payload = format!("7;{host}\x07");
        let output = feed_osc(payload.as_bytes());
        let [TerminalOutput::OscResponse(AnsiOscType::RemoteHost(h))] = output.as_slice() else {
            panic!("expected a single RemoteHost, got {output:?}");
        };
        assert_eq!(h.len(), MAX_TITLE_BYTES * 2);
    }

    #[test]
    fn raised_cap_body_followed_by_a_bare_esc_is_dropped_only_over_the_cap() {
        // The same holds under the raised caps (OSC 52 / 1337). Pre-filled so
        // the test does not push 64 MiB byte by byte.
        for (prefix, limit, cap) in [
            (&b"52;c;"[..], OscLimit::Clipboard, MAX_OSC_CLIPBOARD_BYTES),
            (&b"1337;File=x:"[..], OscLimit::Large, MAX_OSC_LARGE_BYTES),
        ] {
            let mut at_cap = parser_with_body(body_of_len(prefix, cap));
            at_cap.limit = limit;
            assert_eq!(at_cap.push(0x1b), ParserOutcome::Continue);
            assert_eq!(at_cap.push(0x07), ParserOutcome::FinishedAtEsc);
            assert_eq!(at_cap.state, AnsiOscParserState::Finished);
            assert_eq!(at_cap.params.len(), cap);

            let mut over = parser_with_body(body_of_len(prefix, cap));
            over.limit = limit;
            assert_eq!(over.push(b'x'), ParserOutcome::Continue);
            assert!(matches!(over.state, AnsiOscParserState::Overflow { .. }));
            assert_eq!(over.push(0x1b), ParserOutcome::Continue);
            assert_eq!(over.push(0x07), ParserOutcome::FinishedAtEsc);
            assert_eq!(over.state, AnsiOscParserState::OverflowFinished);
            assert_eq!(over.params.capacity(), 0);
        }
    }

    #[test]
    fn cap_body_followed_by_a_bare_esc_warns_without_payload() {
        let mut over = body_of_len(b"2;SECRETMARK", MAX_OSC_BYTES + 1);
        over.extend_from_slice(b"\x1b\x07");
        let events = crate::log_capture::capture(|| {
            let (output, _) = feed_osc_with_outcome(&over);
            assert_eq!(output, []);
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        assert!(warns[0].1.contains("OSC") && !warns[0].1.contains("SECRETMARK"));
    }

    #[test]
    fn overflow_warns_with_introducer_and_length_but_not_payload() {
        // A body at the cap carrying the marker, then one more byte (over the
        // cap) and BEL: the terminator is part of the reported total.
        let mut parser = parser_with_body(body_of_len(b"2;SECRETMARK", MAX_OSC_BYTES));
        let events = crate::log_capture::capture(|| {
            assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            assert_eq!(parser.push(0x07), ParserOutcome::Finished);
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        let total = MAX_OSC_BYTES + 2;
        assert!(warns[0].1.contains("OSC"), "{warns:?}");
        assert!(
            warns[0].1.contains(&format!("total length {total} bytes")),
            "{warns:?}"
        );
        assert!(!warns[0].1.contains("SECRETMARK"), "{warns:?}");
    }

    #[test]
    fn overflow_releases_the_buffer() {
        let mut parser = AnsiOscParser::new();
        for &b in &body_of_len(b"2;", MAX_OSC_BYTES + 1) {
            assert_eq!(parser.push(b), ParserOutcome::Continue);
        }
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        assert_eq!(parser.params.capacity(), 0);
    }

    #[test]
    fn large_cap_applies_to_osc_52_and_osc_1337_but_not_osc_2() {
        for prefix in [&b"52;c;"[..], &b"1337;File=inline=1:"[..]] {
            let mut parser = AnsiOscParser::new();
            for &b in &body_of_len(prefix, MAX_OSC_BYTES + 1024) {
                assert_eq!(parser.push(b), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{prefix:?}");
            assert_eq!(parser.params.len(), MAX_OSC_BYTES + 1024, "{prefix:?}");
        }

        for prefix in [
            &b"2;"[..],
            &b"522;"[..],
            &b"13370;"[..],
            &b"no-semicolon"[..],
        ] {
            let mut parser = AnsiOscParser::new();
            for &b in &body_of_len(prefix, MAX_OSC_BYTES + 1024) {
                assert_eq!(parser.push(b), ParserOutcome::Continue);
            }
            assert!(
                matches!(parser.state, AnsiOscParserState::Overflow { .. }),
                "{prefix:?}"
            );
            assert_eq!(parser.params.capacity(), 0, "{prefix:?}");
        }
    }

    #[test]
    fn osc_52_over_the_default_cap_is_dispatched() {
        // 1.2 MB of base64 'A' (a multiple of four) after `52;c;`: over the
        // default OSC cap, under the clipboard cap, decoding to 900 000 bytes.
        let mut payload = b"52;c;".to_vec();
        payload.resize(5 + 1_200_000, b'A');
        payload.push(0x07);
        let (output, outcome) = feed_osc_with_outcome(&payload);
        assert_eq!(outcome, ParserOutcome::Finished);
        assert_eq!(output.len(), 1);
        assert!(
            matches!(
                output[0],
                TerminalOutput::OscResponse(AnsiOscType::SetClipboard(..))
            ),
            "{:?}",
            output[0]
        );
    }

    #[test]
    fn osc_52_clipboard_cap_is_the_base64_size_of_the_write_cap_plus_allowance() {
        // 4 * ceil(1 MiB / 3) = 1_398_104, plus the 256-byte header allowance.
        assert_eq!(MAX_OSC_CLIPBOARD_BYTES, 1_398_104 + 256);
        const {
            assert!(MAX_OSC_CLIPBOARD_BYTES > MAX_OSC_BYTES);
            assert!(MAX_OSC_CLIPBOARD_BYTES < MAX_OSC_LARGE_BYTES);
        }
        // The largest permitted write, encoded, fits under the cap with room
        // for the introducer.
        assert!(
            freminal_common::base64::encode(&vec![0_u8; MAX_OSC52_WRITE_BYTES]).len() + 5
                <= MAX_OSC_CLIPBOARD_BYTES
        );
    }

    #[test]
    fn osc_52_over_the_clipboard_cap_is_discarded_without_buffering_it() {
        // An OSC 52 far over the clipboard cap (the old 64 MiB cap is no longer
        // reachable) is not accumulated: the buffer is released as soon as the
        // body passes the clipboard cap, stays released for the rest of the
        // body, and the sequence emits nothing.
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        let mut max_buffered = 0_usize;
        let mut push = |b: u8| {
            let outcome = parser.ansiparser_inner_osc(b, &mut output);
            max_buffered = max_buffered.max(parser.params.len());
            outcome
        };
        for &b in b"52;c;" {
            assert_eq!(push(b), ParserOutcome::Continue);
        }
        for _ in 0..(4 * MAX_OSC_CLIPBOARD_BYTES) {
            assert_eq!(push(b'A'), ParserOutcome::Continue);
        }
        assert_eq!(push(0x07), ParserOutcome::Finished);
        assert!(
            max_buffered <= MAX_OSC_CLIPBOARD_BYTES + 1,
            "buffered {max_buffered} bytes"
        );
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
        assert_eq!(parser.params.capacity(), 0);
        assert_eq!(output, []);
    }

    #[test]
    fn osc_52_body_exactly_at_the_clipboard_cap_is_dispatched_and_one_over_is_dropped() {
        let mut parser = parser_with_body(body_of_len(b"52;c;", MAX_OSC_CLIPBOARD_BYTES - 1));
        assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
        assert_eq!(parser.state, AnsiOscParserState::Params);
        assert_eq!(parser.params.len(), MAX_OSC_CLIPBOARD_BYTES);
        assert_eq!(parser.push(0x07), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::Finished);

        let mut parser = parser_with_body(body_of_len(b"52;c;", MAX_OSC_CLIPBOARD_BYTES));
        assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        assert_eq!(parser.params.capacity(), 0);
        assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
        assert_eq!(parser.push(b'\\'), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
    }

    #[test]
    fn osc_1337_keeps_the_large_cap() {
        // 1337 is still accumulated well past the clipboard cap.
        let mut parser = AnsiOscParser::new();
        for &b in &body_of_len(b"1337;File=inline=1:", MAX_OSC_CLIPBOARD_BYTES + 1024) {
            assert_eq!(parser.push(b), ParserOutcome::Continue);
        }
        assert_eq!(parser.state, AnsiOscParserState::Params);
        assert_eq!(parser.params.len(), MAX_OSC_CLIPBOARD_BYTES + 1024);
    }

    #[test]
    fn large_cap_exactly_at_cap_is_dispatched_and_one_over_is_dropped() {
        let prefix = b"1337;File=inline=1:";
        // At the cap: BEL completes it.
        let mut parser = parser_with_body(body_of_len(prefix, MAX_OSC_LARGE_BYTES - 1));
        assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
        assert_eq!(parser.state, AnsiOscParserState::Params);
        assert_eq!(parser.params.len(), MAX_OSC_LARGE_BYTES);
        assert_eq!(parser.push(0x07), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::Finished);
        assert_eq!(parser.params.len(), MAX_OSC_LARGE_BYTES);

        // One byte over: dropped, and ST ends it with no output.
        let mut parser = parser_with_body(body_of_len(prefix, MAX_OSC_LARGE_BYTES));
        assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        assert_eq!(parser.params.capacity(), 0);
        assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
        assert_eq!(parser.push(b'\\'), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
    }

    #[test]
    fn overflowed_osc_ends_only_at_bel_or_a_real_st() {
        let overflowed = || {
            let mut parser = parser_with_body(body_of_len(b"2;", MAX_OSC_BYTES));
            assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
            parser
        };

        // A lone backslash does not end it.
        let mut parser = overflowed();
        assert_eq!(parser.push(b'\\'), ParserOutcome::Continue);
        assert_eq!(parser.push(b'\\'), ParserOutcome::Continue);
        // ESC `\` is the real ST.
        assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
        assert_eq!(parser.push(b'\\'), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);

        // BEL ends it.
        let mut parser = overflowed();
        assert_eq!(parser.push(0x07), ParserOutcome::Finished);
    }

    #[test]
    fn overflowed_osc_ends_at_a_bare_esc() {
        let overflowed = || {
            let mut parser = parser_with_body(body_of_len(b"2;", MAX_OSC_BYTES));
            assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
            parser
        };

        // An ESC followed by anything but `\` ends it, dropped, with the
        // following byte left unconsumed for the new escape sequence.
        for next in [b'x', b'[', 0x1b, 0x07] {
            let mut parser = overflowed();
            assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
            assert_eq!(parser.push(next), ParserOutcome::FinishedAtEsc, "{next:#x}");
            assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
        }

        // The byte after the ESC is not part of the reported total.
        let mut parser = overflowed();
        let events = crate::log_capture::capture(|| {
            assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
            assert_eq!(parser.push(b'['), ParserOutcome::FinishedAtEsc);
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        let total = MAX_OSC_BYTES + 2;
        assert!(
            warns[0].1.contains(&format!("total length {total} bytes")),
            "{warns:?}"
        );
    }

    // ------------------------------------------------------------------
    // Control bytes inside an OSC: ECMA-48 / DEC VT500, as xterm
    // ------------------------------------------------------------------

    #[test]
    fn c0_bytes_inside_an_osc_are_ignored_and_do_not_end_it() {
        // LF, CR, TAB, NUL, other C0 and DEL are dropped; the title survives
        // and nothing leaks out as text.
        for control in [0x0a, 0x0d, 0x09, 0x00, 0x01, 0x1f, 0x7f] {
            let mut bytes = b"\x1b]2;ab".to_vec();
            bytes.push(control);
            bytes.extend_from_slice(b"cd\x07after");
            let output = FreminalAnsiParser::new().push(&bytes);
            assert_eq!(
                output,
                vec![
                    TerminalOutput::OscResponse(AnsiOscType::SetTitleBar("abcd".to_owned())),
                    TerminalOutput::Data(b"after".to_vec()),
                ],
                "control 0x{control:02x}"
            );
        }
    }

    #[test]
    fn ignored_c0_between_esc_and_backslash_still_terminates() {
        // VT500 executes C0 in the escape state without leaving it, so
        // `ESC LF \` is still ST.
        let output = FreminalAnsiParser::new().push(b"\x1b]2;t\x1b\x0a\\x");
        assert_eq!(
            output,
            vec![
                TerminalOutput::OscResponse(AnsiOscType::SetTitleBar("t".to_owned())),
                TerminalOutput::Data(b"x".to_vec()),
            ]
        );
    }

    #[test]
    fn can_and_sub_cancel_an_osc_with_no_output() {
        for cancel in [0x18, 0x1a] {
            let mut parser = AnsiOscParser::new();
            let mut output = Vec::new();
            for &b in b"2;secret" {
                assert_eq!(
                    parser.ansiparser_inner_osc(b, &mut output),
                    ParserOutcome::Continue
                );
            }
            assert_eq!(
                parser.ansiparser_inner_osc(cancel, &mut output),
                ParserOutcome::Finished
            );
            assert_eq!(parser.state, AnsiOscParserState::Cancelled);
            assert_eq!(output, []);
            assert_eq!(parser.params.capacity(), 0);
            assert!(matches!(parser.push(b'x'), ParserOutcome::Invalid(_)));
        }
    }

    #[test]
    fn bytes_after_can_are_ordinary_data() {
        // The spec-defined outcome: the cancelled sequence emits nothing and
        // what follows the CAN is data, not an OSC (so the BEL rings).
        let output = FreminalAnsiParser::new().push(b"\x1b]2;a\x18bc\x07");
        assert_eq!(
            output,
            vec![TerminalOutput::Data(b"bc".to_vec()), TerminalOutput::Bell]
        );
    }

    /// The body-free output a packet of the number `prefix` opens with makes
    /// when CAN or SUB cuts it.
    fn cancelled_output(prefix: &[u8]) -> TerminalOutput {
        TerminalOutput::OscResponse(if prefix.starts_with(b"5113") {
            AnsiOscType::KittyFileTransferCancelled
        } else {
            AnsiOscType::KittyClipboardCancelled
        })
    }

    #[test]
    fn can_and_sub_report_a_cancelled_kitty_packet_within_the_cap() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for cancel in [0x18, 0x1a] {
                // Short, at the cap, and the smallest body that has no `;` yet.
                for len in [prefix.len(), 64, cap] {
                    let mut parser = AnsiOscParser::new();
                    let mut output = Vec::new();
                    for &b in &body_of_len(prefix, len) {
                        assert_eq!(
                            parser.ansiparser_inner_osc(b, &mut output),
                            ParserOutcome::Continue
                        );
                    }
                    assert_eq!(output, [], "nothing before the cancel");
                    assert_eq!(
                        parser.ansiparser_inner_osc(cancel, &mut output),
                        ParserOutcome::Finished
                    );
                    assert_eq!(parser.state, AnsiOscParserState::Cancelled);
                    assert_eq!(
                        output,
                        [cancelled_output(prefix)],
                        "{prefix:?} len {len} cancel 0x{cancel:02x}"
                    );
                    assert_eq!(parser.params.capacity(), 0);
                }
            }
        }
    }

    #[test]
    fn can_and_sub_report_a_cancelled_kitty_packet_after_the_cap() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for cancel in [0x18, 0x1a] {
                let mut parser = AnsiOscParser::new();
                let mut output = Vec::new();
                for &b in &body_of_len(prefix, cap + 1) {
                    parser.ansiparser_inner_osc(b, &mut output);
                }
                assert!(
                    matches!(parser.state, AnsiOscParserState::Overflow { .. }),
                    "{prefix:?}"
                );
                assert_eq!(output, [], "an overflowed packet is silent until it ends");
                assert_eq!(
                    parser.ansiparser_inner_osc(cancel, &mut output),
                    ParserOutcome::Finished
                );
                assert_eq!(parser.state, AnsiOscParserState::Cancelled);
                assert_eq!(
                    output,
                    [cancelled_output(prefix)],
                    "{prefix:?} cancel 0x{cancel:02x}"
                );
            }
        }
    }

    #[test]
    fn a_cancelled_kitty_packet_is_reported_before_the_text_that_follows() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for cancel in [0x18u8, 0x1a] {
                for len in [32, cap + 1] {
                    let mut bytes = b"\x1b]".to_vec();
                    bytes.extend(body_of_len(prefix, len));
                    bytes.push(cancel);
                    bytes.extend_from_slice(b"hello");
                    assert_eq!(
                        FreminalAnsiParser::new().push(&bytes),
                        vec![
                            cancelled_output(prefix),
                            TerminalOutput::Data(b"hello".to_vec())
                        ],
                        "{prefix:?} len {len} cancel 0x{cancel:02x}"
                    );
                }
            }
        }
    }

    #[test]
    fn can_and_sub_report_nothing_for_other_numbers() {
        for prefix in [&b"52;"[..], b"7501;", b"1337;", b"2;", b"5523;", b"55220;"] {
            for cancel in [0x18, 0x1a] {
                for len in [prefix.len(), 64, MAX_OSC_PROGRAM_STATUS_BYTES + 10] {
                    let mut parser = AnsiOscParser::new();
                    let mut output = Vec::new();
                    for &b in &body_of_len(prefix, len) {
                        parser.ansiparser_inner_osc(b, &mut output);
                    }
                    parser.ansiparser_inner_osc(cancel, &mut output);
                    assert_eq!(parser.state, AnsiOscParserState::Cancelled);
                    assert_eq!(output, [], "{prefix:?} len {len}");
                }
            }
        }
    }

    #[test]
    fn a_cancelled_body_with_an_unfinished_number_reports_nothing() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for _ in 0..=MAX_OSC_PROGRAM_STATUS_BYTES {
            parser.ansiparser_inner_osc(b'0', &mut output);
        }
        parser.ansiparser_inner_osc(0x18, &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn control_bytes_in_an_overflowed_osc_follow_the_same_rules() {
        let mut parser = parser_with_body(body_of_len(b"2;", MAX_OSC_BYTES));
        assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        // Ignored: the sequence continues.
        assert_eq!(parser.push(0x0a), ParserOutcome::Continue);
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        // An ignored byte between ESC and `\` does not break ST.
        assert_eq!(parser.push(0x1b), ParserOutcome::Continue);
        assert_eq!(parser.push(0x0d), ParserOutcome::Continue);
        assert_eq!(parser.push(b'\\'), ParserOutcome::Finished);
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);

        let mut cancelled = parser_with_body(body_of_len(b"2;", MAX_OSC_BYTES));
        assert_eq!(cancelled.push(b'x'), ParserOutcome::Continue);
        assert_eq!(cancelled.push(0x1a), ParserOutcome::Finished);
        assert_eq!(cancelled.state, AnsiOscParserState::Cancelled);
    }

    #[test]
    fn overflowed_osc_cancelled_by_can_is_followed_by_text() {
        let mut bytes = b"\x1b]2;".to_vec();
        bytes.extend(std::iter::repeat_n(b'T', MAX_OSC_BYTES + 10));
        bytes.extend_from_slice(b"\x18hello");
        let output = FreminalAnsiParser::new().push(&bytes);
        assert_eq!(output, vec![TerminalOutput::Data(b"hello".to_vec())]);
    }

    #[test]
    fn overflowed_sequence_is_followed_by_normal_text() {
        for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
            let mut bytes = b"\x1b]2;".to_vec();
            bytes.extend(std::iter::repeat_n(b'T', MAX_OSC_BYTES + 10));
            bytes.extend_from_slice(terminator);
            bytes.extend_from_slice(b"hello");

            let mut parser = FreminalAnsiParser::new();
            let output = parser.push(&bytes);
            assert_eq!(output, vec![TerminalOutput::Data(b"hello".to_vec())]);
        }
    }

    #[test]
    fn at_cap_sequence_through_the_full_parser_is_dispatched() {
        let mut bytes = b"\x1b]".to_vec();
        bytes.extend(body_of_len(b"2;", MAX_OSC_BYTES));
        bytes.extend_from_slice(b"\x07hello");

        let mut parser = FreminalAnsiParser::new();
        let output = parser.push(&bytes);
        assert_eq!(output.len(), 2);
        assert!(matches!(
            &output[0],
            TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(_))
        ));
        assert_eq!(output[1], TerminalOutput::Data(b"hello".to_vec()));
    }

    #[test]
    fn osc_limit_for_numerically_equal_osc_numbers() {
        for body in [&b"52;c;x"[..], b"052;c;x", b"0052", b"+52;c;x"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Clipboard, "{body:?}");
        }
        for body in [&b"1337;File=x"[..], b"01337;File=x", b"+1337;File=x"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Large, "{body:?}");
        }
    }

    #[test]
    fn osc_limit_for_program_status_numbers() {
        for body in [
            &b"7501;state=idle"[..],
            b"07501;state=idle",
            b"+7501;x",
            b"7501",
        ] {
            assert_eq!(
                OscLimit::for_body(body),
                OscLimit::ProgramStatus,
                "{body:?}"
            );
        }
        for body in [&b"75010;x"[..], b"750;x", b"7501x;x", b"17501;x"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Default, "{body:?}");
        }
    }

    // ── OSC 66 cap ──────────────────────────────────────────────────────────

    /// The most a valid metadata field holds, every key set.
    const WIDEST_TEXT_SIZING_METADATA: &str = "s=7:w=7:n=14:d=15:v=2:h=2";

    /// The whole parser's output for `ESC ] 66 ; metadata ; <text_len bytes> BEL`.
    fn text_sizing_through_parser(metadata: &str, text_len: usize) -> Vec<TerminalOutput> {
        let mut bytes = format!("\x1b]66;{metadata};").into_bytes();
        bytes.extend(std::iter::repeat_n(b'a', text_len));
        bytes.push(0x07);
        FreminalAnsiParser::new().push(&bytes)
    }

    #[test]
    fn osc_limit_for_text_sizing_numbers() {
        for body in [&b"66;s=2;x"[..], b"066;s=2;x", b"+66;x", b"66"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::TextSizing, "{body:?}");
        }
        for body in [&b"660;x"[..], b"6;x", b"166;x", b"66x;x"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Default, "{body:?}");
        }
        assert_eq!(OscLimit::TextSizing.max_bytes(), MAX_OSC_TEXT_SIZING_BYTES);
    }

    #[test]
    fn text_sizing_cap_is_its_selector_metadata_and_text() {
        assert_eq!(MAX_OSC_TEXT_SIZING_BYTES, 16 + 2 + 256 + 4096);
        // The cap is past the smallest cap, so classification is exercised.
        const {
            assert!(MAX_OSC_TEXT_SIZING_BYTES > MAX_OSC_PROGRAM_STATUS_BYTES);
            assert!(MAX_OSC_TEXT_SIZING_BYTES < MAX_OSC_BYTES);
        }
    }

    #[test]
    fn text_sizing_text_at_its_cap_with_widest_metadata_is_accepted() {
        let output = text_sizing_through_parser(WIDEST_TEXT_SIZING_METADATA, 4096);
        let [TerminalOutput::OscResponse(AnsiOscType::TextSizing(sizing, text))] =
            output.as_slice()
        else {
            panic!("expected one text sizing response, got {output:?}");
        };
        assert_eq!(text.len(), 4096);
        assert_eq!(sizing.scale.get(), 7);
        assert_eq!(sizing.width.get(), 7);
    }

    #[test]
    fn a_padded_number_with_the_widest_metadata_and_longest_text_is_accepted() {
        // The longest number the cap allows: a `+` and fifteen digits.
        for number in ["0066", "+000000000000066", "0000000000000066"] {
            let metadata = format!("s={}2", "0".repeat(256 - 3));
            let mut bytes = format!("\x1b]{number};{metadata};").into_bytes();
            bytes.extend(std::iter::repeat_n(b'a', 4096));
            bytes.push(0x07);
            let output = FreminalAnsiParser::new().push(&bytes);
            assert!(
                matches!(
                    output.as_slice(),
                    [TerminalOutput::OscResponse(AnsiOscType::TextSizing(..))]
                ),
                "{number}: {output:?}"
            );
        }
    }

    #[test]
    fn a_number_padded_past_the_allowance_is_dropped_when_the_rest_is_full() {
        // Metadata padded to its own cap, so the number is the only slack.
        let metadata = format!("s={}2", "0".repeat(256 - 3));
        let number = format!("{}66", "0".repeat(16));
        let mut bytes = format!("\x1b]{number};{metadata};").into_bytes();
        bytes.extend(std::iter::repeat_n(b'a', 4096));
        bytes.push(0x07);
        assert_eq!(FreminalAnsiParser::new().push(&bytes), []);
    }

    #[test]
    fn text_sizing_text_one_past_its_cap_is_ignored() {
        let output = text_sizing_through_parser(WIDEST_TEXT_SIZING_METADATA, 4097);
        assert_eq!(output, []);
    }

    #[test]
    fn text_sizing_body_at_the_osc_cap_is_accepted_and_one_past_is_dropped() {
        // Metadata padded with leading zeros to its own cap, text at its cap:
        // the body is exactly `MAX_OSC_TEXT_SIZING_BYTES`.
        let metadata = format!("s={}2", "0".repeat(256 - 3));
        let output = text_sizing_through_parser(&metadata, 4096);
        assert!(
            matches!(
                output.as_slice(),
                [TerminalOutput::OscResponse(AnsiOscType::TextSizing(..))]
            ),
            "{output:?}"
        );

        let mut body = format!("66;{metadata};").into_bytes();
        body.resize(MAX_OSC_TEXT_SIZING_BYTES + 1, b'a');
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in &body {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        // Over the cap: the body is released, never buffered further.
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        assert_eq!(parser.params.len(), 0);
        parser.ansiparser_inner_osc(0x07, &mut output);
        assert_eq!(output, []);
    }

    #[test]
    fn text_sizing_text_with_a_c1_control_is_ignored_through_the_parser() {
        // U+0085 is `C2 85`; C0 controls never reach the text because the OSC
        // layer strips them, but a C1 control is ordinary body bytes.
        let output = FreminalAnsiParser::new().push("\x1b]66;;a\u{85}b\x07".as_bytes());
        assert_eq!(output, []);
        let output = FreminalAnsiParser::new().push("\x1b]66;;a\u{a0}b\x07".as_bytes());
        assert!(matches!(
            output.as_slice(),
            [TerminalOutput::OscResponse(AnsiOscType::TextSizing(..))]
        ));
    }

    #[test]
    fn text_sizing_is_not_a_structural_osc_number() {
        // The trace redacts the body of OSC 66.
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in b"66;s=2;SECRETPAYLOAD\x07" {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        assert_eq!(parser.trace_redaction(), Some(OscTraceLabel::Number(66)));
    }

    // ── OSC 7501 cap ────────────────────────────────────────────────────────

    #[test]
    fn program_status_cap_is_the_sequence_limit_less_its_framing() {
        assert_eq!(MAX_OSC_PROGRAM_STATUS_BYTES, 4092);
        const {
            assert!(MAX_OSC_PROGRAM_STATUS_BYTES < MAX_OSC_BYTES);
        }
    }

    /// `OSC 7501 ; state=idle:pad=xxx...` whose body (number included, before
    /// the terminator) is exactly `len` bytes.
    fn program_status_body(len: usize) -> Vec<u8> {
        body_of_len(b"7501;state=idle:pad=", len)
    }

    fn idle_report(terminator: OscTerminator) -> TerminalOutput {
        use freminal_common::buffer_states::program_status::{
            ProgramStatusCommand, ProgramStatusReport, ReportedState,
        };
        TerminalOutput::OscResponse(AnsiOscType::ProgramStatus(
            ProgramStatusCommand::Report(ProgramStatusReport::Set {
                id: None,
                state: ReportedState::Idle,
                app: None,
                title: None,
                msg: None,
            }),
            terminator,
        ))
    }

    #[test]
    fn program_status_body_exactly_at_the_cap_is_dispatched() {
        let body = program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES);
        assert_eq!(body.len(), 4092);
        for (terminator, expected) in [
            (&b"\x07"[..], OscTerminator::Bel),
            (&b"\x1b\\"[..], OscTerminator::St),
        ] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output, [idle_report(expected)]);
        }
    }

    #[test]
    fn program_status_body_one_over_the_cap_is_dropped_without_output() {
        let body = program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES + 1);
        for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output, []);
        }
    }

    #[test]
    fn program_status_cap_through_the_full_parser() {
        let mut at = b"\x1b]".to_vec();
        at.extend(program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES));
        at.extend_from_slice(b"\x1b\\hello");
        assert_eq!(
            FreminalAnsiParser::new().push(&at),
            vec![
                idle_report(OscTerminator::St),
                TerminalOutput::Data(b"hello".to_vec())
            ]
        );

        let mut over = b"\x1b]".to_vec();
        over.extend(program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES + 1));
        over.extend_from_slice(b"\x1b\\hello");
        assert_eq!(
            FreminalAnsiParser::new().push(&over),
            vec![TerminalOutput::Data(b"hello".to_vec())]
        );
    }

    #[test]
    fn program_status_body_at_the_cap_followed_by_a_bare_esc_is_dispatched() {
        // The ESC is not body: a body exactly at the cap then ESC is at the
        // cap and is dispatched; one byte more is dropped.
        let mut at = program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES);
        at.extend_from_slice(b"\x1b\x07");
        let (output, outcome) = feed_osc_with_outcome(&at);
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
        assert_eq!(output, [idle_report(OscTerminator::St)]);

        let mut over = program_status_body(MAX_OSC_PROGRAM_STATUS_BYTES + 1);
        over.extend_from_slice(b"\x1b\x07");
        let (output, outcome) = feed_osc_with_outcome(&over);
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
        assert_eq!(output, []);
    }

    #[test]
    fn program_status_over_the_cap_is_never_buffered_past_the_cap() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        let mut max_buffered = 0_usize;
        let mut push = |b: u8| {
            let outcome = parser.ansiparser_inner_osc(b, &mut output);
            max_buffered = max_buffered.max(parser.params.len());
            outcome
        };
        for &b in b"7501;state=idle:pad=" {
            assert_eq!(push(b), ParserOutcome::Continue);
        }
        for _ in 0..(10 * MAX_OSC_PROGRAM_STATUS_BYTES) {
            assert_eq!(push(b'y'), ParserOutcome::Continue);
        }
        assert_eq!(push(0x07), ParserOutcome::Finished);
        assert!(
            max_buffered <= MAX_OSC_PROGRAM_STATUS_BYTES + 1,
            "buffered {max_buffered} bytes"
        );
        assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
        assert_eq!(parser.params.capacity(), 0);
        assert_eq!(output, []);
    }

    #[test]
    fn program_status_overflow_warns_without_payload() {
        let mut parser = AnsiOscParser::new();
        let mut body = b"7501;state=idle:msg=SECRETMARK:pad=".to_vec();
        body.resize(MAX_OSC_PROGRAM_STATUS_BYTES + 1, b'y');
        let events = crate::log_capture::capture(|| {
            for &b in &body {
                parser.push(b);
            }
            assert_eq!(parser.push(0x07), ParserOutcome::Finished);
        });
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        assert!(warns[0].1.contains("4092-byte cap"), "{warns:?}");
        assert!(!warns[0].1.contains("SECRETMARK"), "{warns:?}");
    }

    #[test]
    fn other_osc_numbers_are_unaffected_by_the_program_status_cap() {
        // Past 4092 bytes and well under the default cap: still dispatched.
        let at_4093 = body_of_len(b"2;", MAX_OSC_PROGRAM_STATUS_BYTES + 1);
        let at_10k = body_of_len(b"2;", 10_000);
        for body in [at_4093, at_10k] {
            let mut payload = body;
            payload.push(0x07);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert!(
                matches!(
                    output.as_slice(),
                    [TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(_))]
                ),
                "{output:?}"
            );
        }

        // The look-alike numbers are not 7501 and keep the default cap.
        for prefix in [&b"75010;"[..], b"750;", b"17501;", b"7501x;"] {
            let mut parser = AnsiOscParser::new();
            for &b in &body_of_len(prefix, 10_000) {
                assert_eq!(parser.push(b), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{prefix:?}");
            assert_eq!(parser.params.len(), 10_000, "{prefix:?}");
        }

        // Clipboard and iTerm2 keep their raised caps.
        for prefix in [&b"52;c;"[..], &b"1337;File=inline=1:"[..]] {
            let mut parser = AnsiOscParser::new();
            for &b in &body_of_len(prefix, MAX_OSC_PROGRAM_STATUS_BYTES + 100) {
                assert_eq!(parser.push(b), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{prefix:?}");
        }
    }

    // ── OSC 21 cap ──────────────────────────────────────────────────────────

    /// `OSC 21 ; foreground=?;...` padded with empty fields so the body
    /// (number included, before the terminator) is exactly `len` bytes.
    fn color_control_body(len: usize) -> Vec<u8> {
        let mut body = b"21;foreground=?".to_vec();
        body.resize(len, b';');
        body
    }

    fn foreground_query(terminator: OscTerminator) -> TerminalOutput {
        use freminal_common::buffer_states::osc_color_control::{
            ColorControlItem, ColorControlKey, ColorControlOp,
        };
        TerminalOutput::OscResponse(AnsiOscType::ColorControl(
            vec![ColorControlItem::Known {
                key: ColorControlKey::Slot(freminal_common::colors::DynamicColorSlot::Foreground),
                op: ColorControlOp::Query,
            }],
            terminator,
        ))
    }

    #[test]
    fn osc_limit_for_colour_control_number() {
        for body in [&b"21;foreground=?"[..], b"021;x", b"+21;x", b"21"] {
            assert_eq!(OscLimit::for_body(body), OscLimit::ColorControl, "{body:?}");
        }
        for body in [&b"210;x"[..], b"2;x", b"121;x", b"21x;x", b"22;x"] {
            assert_ne!(OscLimit::for_body(body), OscLimit::ColorControl, "{body:?}");
        }
    }

    #[test]
    fn colour_control_body_exactly_at_the_cap_is_dispatched() {
        let body = color_control_body(MAX_OSC_COLOR_CONTROL_BYTES);
        assert_eq!(body.len(), MAX_OSC_COLOR_CONTROL_BYTES);
        for (terminator, expected) in [
            (&b"\x07"[..], OscTerminator::Bel),
            (&b"\x1b\\"[..], OscTerminator::St),
        ] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output, [foreground_query(expected)]);
        }
    }

    #[test]
    fn colour_control_body_one_over_the_cap_is_dropped_without_output() {
        let body = color_control_body(MAX_OSC_COLOR_CONTROL_BYTES + 1);
        for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
            let mut payload = body.clone();
            payload.extend_from_slice(terminator);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished);
            assert_eq!(output, []);
        }
    }

    // ── OSC 5113 and OSC 5522 caps ──────────────────────────────────────────

    /// Builds the output a number dispatches a body to. A 5113 filler holds no
    /// `key=value` item, so it is a malformed command.
    type RawVariant = fn(&[u8]) -> AnsiOscType;

    fn malformed_file_transfer(_body: &[u8]) -> AnsiOscType {
        AnsiOscType::KittyFileTransferMalformed
    }

    /// What the dispatcher makes of an OSC 5522 body (number included).
    fn clipboard_output(body: &[u8]) -> AnsiOscType {
        let mut output = Vec::new();
        handle_osc_kitty_clipboard(body, &mut output);
        match output.pop() {
            Some(TerminalOutput::OscResponse(response)) => response,
            other => panic!("expected one OSC response, got {other:?}"),
        }
    }

    /// For each number: its introducer, its cap, and the output it makes.
    const KITTY_RAW_CASES: [(&[u8], usize, RawVariant); 2] = [
        (
            b"5113;",
            MAX_OSC_FILE_TRANSFER_BYTES,
            malformed_file_transfer,
        ),
        (b"5522;", MAX_OSC_KITTY_CLIPBOARD_BYTES, clipboard_output),
    ];

    #[test]
    fn a_pending_body_is_judged_against_the_largest_cap_it_can_still_get() {
        // A pending body is judged against the largest cap it can still get.
        for limit in [OscLimit::KittyFileTransfer, OscLimit::KittyClipboard] {
            assert!(limit.max_bytes() <= OscLimit::LARGEST_PENDING.max_bytes());
        }
    }

    #[test]
    fn osc_limit_for_kitty_file_transfer_and_clipboard_numbers() {
        for body in [&b"5113;ac=send"[..], b"05113;ac=send", b"+5113;x", b"5113"] {
            assert_eq!(
                OscLimit::for_body(body),
                OscLimit::KittyFileTransfer,
                "{body:?}"
            );
        }
        for body in [&b"5522;type=write"[..], b"05522;x", b"+5522;x", b"5522"] {
            assert_eq!(
                OscLimit::for_body(body),
                OscLimit::KittyClipboard,
                "{body:?}"
            );
        }
        for body in [
            &b"51130;x"[..],
            b"511;x",
            b"15113;x",
            b"5113x;x",
            b"5523;x",
            b"55220;x",
        ] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Default, "{body:?}");
        }
    }

    #[test]
    fn kitty_bodies_exactly_at_the_cap_are_dispatched_as_raw_bodies() {
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            let body = body_of_len(prefix, cap);
            assert_eq!(body.len(), cap);
            for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
                let mut payload = body.clone();
                payload.extend_from_slice(terminator);
                let (output, outcome) = feed_osc_with_outcome(&payload);
                assert_eq!(outcome, ParserOutcome::Finished, "{prefix:?}");
                assert_eq!(
                    output,
                    [TerminalOutput::OscResponse(raw(&body))],
                    "{prefix:?}"
                );
            }
        }
    }

    #[test]
    fn kitty_bodies_one_over_the_cap_yield_only_the_oversize_output() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            let body = body_of_len(prefix, cap + 1);
            for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
                let mut payload = body.clone();
                payload.extend_from_slice(terminator);
                let (output, outcome) = feed_osc_with_outcome(&payload);
                assert_eq!(outcome, ParserOutcome::Finished, "{prefix:?}");
                assert_eq!(output, [oversize_output(prefix)], "{prefix:?}");
            }
        }
    }

    /// The body-free output an over-cap packet of the number `prefix` opens
    /// with makes.
    fn oversize_output(prefix: &[u8]) -> TerminalOutput {
        TerminalOutput::OscResponse(if prefix.starts_with(b"5113") {
            AnsiOscType::KittyFileTransferOversize
        } else {
            AnsiOscType::KittyClipboardOversize
        })
    }

    #[test]
    fn kitty_caps_through_the_full_parser() {
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            let at = body_of_len(prefix, cap);
            let mut bytes = b"\x1b]".to_vec();
            bytes.extend_from_slice(&at);
            bytes.extend_from_slice(b"\x1b\\hello");
            assert_eq!(
                FreminalAnsiParser::new().push(&bytes),
                vec![
                    TerminalOutput::OscResponse(raw(&at)),
                    TerminalOutput::Data(b"hello".to_vec())
                ],
                "{prefix:?}"
            );

            let mut over = b"\x1b]".to_vec();
            over.extend(body_of_len(prefix, cap + 1));
            over.extend_from_slice(b"\x1b\\hello");
            assert_eq!(
                FreminalAnsiParser::new().push(&over),
                vec![
                    oversize_output(prefix),
                    TerminalOutput::Data(b"hello".to_vec())
                ],
                "{prefix:?}"
            );
        }
    }

    #[test]
    fn kitty_bodies_over_the_cap_are_never_buffered_past_it() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            let mut parser = AnsiOscParser::new();
            let mut output = Vec::new();
            let mut max_buffered = 0_usize;
            let mut push = |b: u8| {
                let outcome = parser.ansiparser_inner_osc(b, &mut output);
                max_buffered = max_buffered.max(parser.params.len());
                outcome
            };
            for &b in prefix {
                assert_eq!(push(b), ParserOutcome::Continue);
            }
            for _ in 0..(4 * cap) {
                assert_eq!(push(b'y'), ParserOutcome::Continue);
            }
            assert_eq!(push(0x07), ParserOutcome::Finished);
            assert!(max_buffered <= cap + 1, "buffered {max_buffered} bytes");
            assert_eq!(parser.state, AnsiOscParserState::OverflowFinished);
            assert_eq!(parser.params.capacity(), 0);
            assert_eq!(output, [oversize_output(prefix)]);
        }
    }

    #[test]
    fn padded_kitty_numbers_keep_their_own_cap() {
        // Enough leading zeros to put the body past the smallest cap before the
        // number is complete: the number's own cap must still apply at `;`.
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            for lead in [&b""[..], b"+"] {
                let introducer = padded(lead, 5000, prefix);
                let (mut parser, max_held) = push_all(&introducer);
                assert!(max_held <= MAX_OSC_PROGRAM_STATUS_BYTES + 1, "{max_held}");
                assert_eq!(
                    parser.limit,
                    OscLimit::for_body(prefix),
                    "{lead:?} {prefix:?}"
                );
                // The body is counted at its true length, padding included.
                let room = cap - introducer.len();
                for _ in 0..room {
                    assert_eq!(parser.push(b'A'), ParserOutcome::Continue);
                }
                assert_eq!(parser.state, AnsiOscParserState::Params, "{prefix:?}");
                // At the cap: dispatched as the number it is.
                let mut at = Vec::new();
                assert_eq!(
                    parser.ansiparser_inner_osc(0x07, &mut at),
                    ParserOutcome::Finished
                );
                assert!(
                    matches!(at.as_slice(), [out] if is_raw_output_of(out, raw)),
                    "{lead:?} {prefix:?}: {at:?}"
                );

                // One byte more is over the cap and dropped.
                let (mut parser, _) = push_all(&introducer);
                for _ in 0..=room {
                    assert_eq!(parser.push(b'A'), ParserOutcome::Continue);
                }
                assert!(
                    matches!(
                        parser.state,
                        AnsiOscParserState::Overflow { total, .. } if total == cap + 1
                    ),
                    "{lead:?} {prefix:?}"
                );
                assert_eq!(parser.params.capacity(), 0);
            }
        }
    }

    #[test]
    fn a_kitty_number_unfinished_at_the_terminator_is_capped_at_its_own_cap() {
        // No `;` ever arrives: the number is compacted while it is padded and
        // judged at the terminator. Under the cap it is dispatched, over it
        // dropped.
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            // The introducer without its `;`.
            let number = prefix.strip_suffix(b";").unwrap_or(prefix);
            let mut under = padded(b"", 5000, number);
            under.push(0x07);
            let (output, outcome) = feed_osc_with_outcome(&under);
            assert_eq!(outcome, ParserOutcome::Finished, "{number:?}");
            assert!(
                matches!(output.as_slice(), [out] if is_raw_output_of(out, raw)),
                "{number:?}: {output:?}"
            );

            let mut over = padded(b"", cap, number);
            over.push(0x07);
            let (output, outcome) = feed_osc_with_outcome(&over);
            assert_eq!(outcome, ParserOutcome::Finished, "{number:?}");
            assert_eq!(output, [oversize_output(prefix)], "{number:?}");
        }
    }

    #[test]
    fn the_kitty_numbers_never_reach_the_unknown_osc_path() {
        for (prefix, _, raw) in KITTY_RAW_CASES {
            let body = body_of_len(prefix, 32);
            let mut payload = body.clone();
            payload.push(0x07);
            let mut output = Vec::new();
            let events = crate::log_capture::capture(|| {
                output = feed_osc_with_outcome(&payload).0;
            });
            assert_eq!(output, [TerminalOutput::OscResponse(raw(&body))]);
            assert!(
                events
                    .iter()
                    .all(|(_, text)| !text.contains("Unknown OSC") && !text.contains("unknown")),
                "{prefix:?}: {events:?}"
            );
            assert_eq!(
                crate::log_capture::warnings(&events).len(),
                0,
                "{prefix:?}: {events:?}"
            );
        }

        // A neighbouring number is still unknown, so the capture sees it.
        let mut output = Vec::new();
        let events = crate::log_capture::capture(|| {
            output = feed_osc_with_outcome(b"5114;x\x07").0;
        });
        assert_eq!(output, []);
        assert!(
            events
                .iter()
                .any(|(_, text)| text.contains("Unknown OSC Target")),
            "{events:?}"
        );
    }

    #[test]
    fn no_kitty_body_byte_reaches_a_log_line_in_the_parser() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            let marked = |len: usize| {
                let mut body = prefix.to_vec();
                body.extend_from_slice(b"SECRETMARK");
                body.resize(len, b'x');
                body.push(0x07);
                body
            };
            for len in [32, cap, cap + 1] {
                let payload = marked(len);
                let events = crate::log_capture::capture(|| {
                    let _ = feed_osc_with_outcome(&payload);
                });
                assert!(
                    events.iter().all(|(_, text)| !text.contains("SECRETMARK")),
                    "{prefix:?} {len}: {events:?}"
                );
            }
        }
    }

    #[test]
    fn the_kitty_caps_do_not_change_the_other_numbers_caps() {
        use OverflowExpected::{Dropped, Kept};
        // The same body length lands on each side of a cap, depending on number.
        let past_file_transfer = MAX_OSC_FILE_TRANSFER_BYTES + 1;
        let past_kitty_clipboard = MAX_OSC_KITTY_CLIPBOARD_BYTES + 1;
        let past_program_status = MAX_OSC_PROGRAM_STATUS_BYTES + 1;
        let cases = [
            (&b"7501;state=idle:pad="[..], past_program_status, Dropped),
            (b"7501;state=idle:pad=", MAX_OSC_PROGRAM_STATUS_BYTES, Kept),
            (b"52;c;", past_file_transfer, Kept),
            (b"52;c;", past_kitty_clipboard, Kept),
            (b"1337;File=inline=1:", past_kitty_clipboard, Kept),
            (b"2;", past_kitty_clipboard, Kept),
        ];
        for (prefix, len, expected) in cases {
            let mut payload = body_of_len(prefix, len);
            payload.push(0x07);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished, "{prefix:?} {len}");
            match expected {
                Dropped => assert_eq!(output, [], "{prefix:?} {len}"),
                Kept => assert_eq!(output.len(), 1, "{prefix:?} {len}: {output:?}"),
            }
        }
    }

    #[test]
    fn an_over_cap_kitty_packet_reports_once_however_it_ends() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            let over = body_of_len(prefix, cap + 1);
            let padded_over = {
                let mut body = padded(b"", 5000, prefix);
                body.resize(cap + 1, b'x');
                body
            };
            for (name, body) in [("plain", over), ("padded", padded_over)] {
                // BEL, `ESC \`, and a bare ESC that ends it before the next byte.
                for terminator in [&b"\x07"[..], b"\x1b\\", b"\x1bx"] {
                    let mut payload = body.clone();
                    payload.extend_from_slice(terminator);
                    let mut parser = AnsiOscParser::new();
                    let mut output = Vec::new();
                    for &b in &payload {
                        let outcome = parser.ansiparser_inner_osc(b, &mut output);
                        if outcome != ParserOutcome::Continue {
                            break;
                        }
                    }
                    assert_eq!(
                        output,
                        [oversize_output(prefix)],
                        "{name} {prefix:?} {terminator:?}"
                    );
                }

                // An 8-bit C1 ST, while still in the body and once overflowed.
                let mut parser = AnsiOscParser::new();
                let mut output = Vec::new();
                for &b in &body {
                    parser.ansiparser_inner_osc(b, &mut output);
                }
                assert_eq!(output, [], "{name} {prefix:?}: nothing before the end");
                assert_eq!(parser.terminate_c1_st(&mut output), ParserOutcome::Finished);
                assert_eq!(output, [oversize_output(prefix)], "{name} {prefix:?} C1");
            }

            // A number that never finishes, ended by C1 ST while it is pending.
            let number = prefix.strip_suffix(b";").unwrap_or(prefix);
            let mut parser = AnsiOscParser::new();
            let mut output = Vec::new();
            for &b in &padded(b"", cap, number) {
                parser.ansiparser_inner_osc(b, &mut output);
            }
            assert_eq!(parser.terminate_c1_st(&mut output), ParserOutcome::Finished);
            assert_eq!(output, [oversize_output(prefix)], "pending {prefix:?} C1");
        }
    }

    #[test]
    fn an_over_cap_packet_of_another_number_still_yields_nothing() {
        for (prefix, len) in [
            (&b"2;"[..], MAX_OSC_BYTES + 1),
            (b"7501;state=idle:pad=", MAX_OSC_PROGRAM_STATUS_BYTES + 1),
            (b"52;c;", MAX_OSC_CLIPBOARD_BYTES + 1),
            (b"75010;", MAX_OSC_BYTES + 1),
            (b"51130;", MAX_OSC_BYTES + 1),
        ] {
            for terminator in [&b"\x07"[..], b"\x1b\\", b"\x1bx"] {
                let mut payload = body_of_len(prefix, len);
                payload.extend_from_slice(terminator);
                let mut parser = AnsiOscParser::new();
                let mut output = Vec::new();
                for &b in &payload {
                    if parser.ansiparser_inner_osc(b, &mut output) != ParserOutcome::Continue {
                        break;
                    }
                }
                assert_eq!(output, [], "{prefix:?} {terminator:?}");
            }
        }
        // A number that never finished is not reported either.
        let mut payload = padded(b"", MAX_OSC_LARGE_BYTES + 1, b"5113");
        payload.push(0x07);
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in &payload {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        assert_eq!(output, []);
    }

    #[test]
    fn the_packet_after_an_oversize_one_is_parsed_normally() {
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            let mut bytes = b"\x1b]".to_vec();
            bytes.extend(body_of_len(prefix, cap + 1));
            bytes.extend_from_slice(b"\x1b\\\x1b]");
            let next = body_of_len(prefix, 64);
            bytes.extend_from_slice(&next);
            bytes.extend_from_slice(b"\x07tail");
            assert_eq!(
                FreminalAnsiParser::new().push(&bytes),
                vec![
                    oversize_output(prefix),
                    TerminalOutput::OscResponse(raw(&next)),
                    TerminalOutput::Data(b"tail".to_vec()),
                ],
                "{prefix:?}"
            );
        }
    }

    #[test]
    fn an_oversize_report_carries_no_body_byte() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            let mut body = prefix.to_vec();
            body.extend_from_slice(b"SECRETMARK");
            body.resize(cap + 1, b'x');
            body.push(0x07);
            let mut output = Vec::new();
            let events = crate::log_capture::capture(|| {
                output = feed_osc_with_outcome(&body).0;
            });
            assert_eq!(output, [oversize_output(prefix)]);
            assert!(
                events.iter().all(|(_, text)| !text.contains("SECRETMARK")),
                "{prefix:?}: {events:?}"
            );
            let shown = format!("{output:?} {}", output.len());
            assert!(!shown.contains("SECRETMARK"), "{shown}");
        }
    }

    // ── OSC 5113 dispatch and cancelled kitty packets ───────────────────────

    #[test]
    fn a_file_transfer_command_is_dispatched_as_a_parsed_command() {
        let output = FreminalAnsiParser::new().push(b"\x1b]5113;ac=send;id=test;sz=3\x1b\\tail");
        let [
            TerminalOutput::OscResponse(AnsiOscType::KittyFileTransfer(command)),
            TerminalOutput::Data(tail),
        ] = output.as_slice()
        else {
            panic!("unexpected output: {output:?}");
        };
        assert_eq!(command.action, FtAction::Send);
        assert_eq!(command.id.as_ref().map(SafeString::as_str), Some("test"));
        assert_eq!(command.size, Some(3));
        assert_eq!(tail, b"tail");

        // The spec's example, ended by BEL.
        let output = FreminalAnsiParser::new()
            .push(b"\x1b]5113;ac=send;id=test;n=c29tZWZpbGU=;sz=3;d=AQID\x07");
        assert!(
            matches!(
                output.as_slice(),
                [TerminalOutput::OscResponse(AnsiOscType::KittyFileTransfer(
                    _
                ))]
            ),
            "{output:?}"
        );
    }

    #[test]
    fn a_file_transfer_body_that_is_not_a_command_is_malformed() {
        for body in [
            &b"5113;"[..],
            b"5113",
            b"5113;garbage",
            b"5113;id=x",
            b"5113;ac=bogus",
            b"5113;ac=send;zip=gzip",
        ] {
            let mut payload = body.to_vec();
            payload.push(0x07);
            let (output, outcome) = feed_osc_with_outcome(&payload);
            assert_eq!(outcome, ParserOutcome::Finished, "{body:?}");
            assert_eq!(
                output,
                [TerminalOutput::OscResponse(
                    AnsiOscType::KittyFileTransferMalformed
                )],
                "{body:?}"
            );
        }
    }

    #[test]
    fn a_file_transfer_command_with_too_many_keys_is_malformed() {
        let mut body = b"5113;ac=send".to_vec();
        for index in 0..freminal_common::buffer_states::file_transfer::MAX_FT_KEYS {
            body.extend_from_slice(format!(";k{index}=v").as_bytes());
        }
        body.push(0x07);
        let (output, _) = feed_osc_with_outcome(&body);
        assert_eq!(
            output,
            [TerminalOutput::OscResponse(
                AnsiOscType::KittyFileTransferMalformed
            )]
        );
    }

    #[test]
    fn a_cancelled_kitty_packet_within_its_cap_reports_once_and_leaves_data() {
        for (prefix, _, _) in KITTY_RAW_CASES {
            for cancel in [0x18_u8, 0x1a] {
                let mut bytes = b"\x1b]".to_vec();
                bytes.extend_from_slice(prefix);
                bytes.extend_from_slice(b"ac=send;id=SECRETMARK");
                bytes.push(cancel);
                bytes.extend_from_slice(b"hello");
                assert_eq!(
                    FreminalAnsiParser::new().push(&bytes),
                    vec![
                        cancelled_output(prefix),
                        TerminalOutput::Data(b"hello".to_vec())
                    ],
                    "{prefix:?} 0x{cancel:02x}"
                );
            }
        }
    }

    #[test]
    fn a_cancelled_kitty_packet_at_its_cap_reports_once() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for cancel in [0x18_u8, 0x1a] {
                let mut bytes = b"\x1b]".to_vec();
                bytes.extend(body_of_len(prefix, cap));
                bytes.push(cancel);
                bytes.extend_from_slice(b"hello");
                assert_eq!(
                    FreminalAnsiParser::new().push(&bytes),
                    vec![
                        cancelled_output(prefix),
                        TerminalOutput::Data(b"hello".to_vec())
                    ],
                    "{prefix:?} 0x{cancel:02x}"
                );
            }
        }
    }

    #[test]
    fn a_cancelled_kitty_packet_over_its_cap_reports_cancelled_not_oversize() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for over_by in [1, 10, 4 * cap] {
                for cancel in [0x18_u8, 0x1a] {
                    let mut bytes = b"\x1b]".to_vec();
                    bytes.extend(body_of_len(prefix, cap + over_by));
                    bytes.push(cancel);
                    bytes.extend_from_slice(b"hello");
                    assert_eq!(
                        FreminalAnsiParser::new().push(&bytes),
                        vec![
                            cancelled_output(prefix),
                            TerminalOutput::Data(b"hello".to_vec())
                        ],
                        "{prefix:?} +{over_by} 0x{cancel:02x}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_cancelled_padded_kitty_packet_reports_once() {
        // The number is padded past the smallest cap before its `;` arrives.
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for cancel in [0x18_u8, 0x1a] {
                let introducer = padded(b"", 5000, prefix);
                for len in [introducer.len() + 100, cap + 100] {
                    let mut parser = AnsiOscParser::new();
                    let mut output = Vec::new();
                    let mut body = introducer.clone();
                    body.resize(len, b'x');
                    for &b in &body {
                        parser.ansiparser_inner_osc(b, &mut output);
                    }
                    assert_eq!(output, [], "nothing before the cancel");
                    assert_eq!(
                        parser.ansiparser_inner_osc(cancel, &mut output),
                        ParserOutcome::Finished
                    );
                    assert_eq!(output, [cancelled_output(prefix)], "{prefix:?} {len}");
                }
            }
        }
    }

    #[test]
    fn a_cancelled_kitty_packet_reports_through_the_parser_directly() {
        for (prefix, _, _) in KITTY_RAW_CASES {
            for cancel in [0x18_u8, 0x1a] {
                let mut parser = AnsiOscParser::new();
                let mut output = Vec::new();
                for &b in prefix {
                    parser.ansiparser_inner_osc(b, &mut output);
                }
                assert_eq!(
                    parser.ansiparser_inner_osc(cancel, &mut output),
                    ParserOutcome::Finished
                );
                assert_eq!(parser.state, AnsiOscParserState::Cancelled);
                assert_eq!(output, [cancelled_output(prefix)]);
                assert_eq!(parser.params.capacity(), 0);
                assert!(matches!(parser.push(b'x'), ParserOutcome::Invalid(_)));
            }
        }
    }

    #[test]
    fn a_cancelled_packet_of_another_number_still_yields_nothing() {
        for prefix in [
            &b"2;"[..],
            b"52;c;",
            b"1337;File=inline=1:",
            b"7501;state=idle",
            b"51130;",
            b"5114;",
            b"5112;",
            b"05;",
        ] {
            for len in [prefix.len() + 8, MAX_OSC_BYTES + 10] {
                for cancel in [0x18_u8, 0x1a] {
                    let mut bytes = body_of_len(prefix, len);
                    bytes.push(cancel);
                    let mut parser = AnsiOscParser::new();
                    let mut output = Vec::new();
                    for &b in &bytes {
                        parser.ansiparser_inner_osc(b, &mut output);
                    }
                    assert_eq!(output, [], "{prefix:?} {len} 0x{cancel:02x}");
                }
            }
        }
        // A number that never finished is not reported either.
        for cancel in [0x18_u8, 0x1a] {
            let mut bytes = padded(b"", MAX_OSC_PROGRAM_STATUS_BYTES + 10, b"5113");
            bytes.push(cancel);
            let mut parser = AnsiOscParser::new();
            let mut output = Vec::new();
            for &b in &bytes {
                parser.ansiparser_inner_osc(b, &mut output);
            }
            assert_eq!(output, [], "0x{cancel:02x}");
        }
    }

    #[test]
    fn the_packet_after_a_cancelled_kitty_packet_is_parsed_normally() {
        for (prefix, cap, raw) in KITTY_RAW_CASES {
            let mut bytes = b"\x1b]".to_vec();
            bytes.extend(body_of_len(prefix, cap + 1));
            bytes.extend_from_slice(b"\x18\x1b]");
            let next = body_of_len(prefix, 64);
            bytes.extend_from_slice(&next);
            bytes.extend_from_slice(b"\x07tail");
            assert_eq!(
                FreminalAnsiParser::new().push(&bytes),
                vec![
                    cancelled_output(prefix),
                    TerminalOutput::OscResponse(raw(&next)),
                    TerminalOutput::Data(b"tail".to_vec()),
                ],
                "{prefix:?}"
            );
        }
    }

    #[test]
    fn a_cancelled_kitty_packet_carries_no_body_byte() {
        for (prefix, cap, _) in KITTY_RAW_CASES {
            for len in [32, cap + 1] {
                let mut body = prefix.to_vec();
                body.extend_from_slice(b"SECRETMARK");
                body.resize(len, b'x');
                body.push(0x18);
                let mut output = Vec::new();
                let events = crate::log_capture::capture(|| {
                    let mut parser = AnsiOscParser::new();
                    for &b in &body {
                        parser.ansiparser_inner_osc(b, &mut output);
                    }
                });
                assert_eq!(output, [cancelled_output(prefix)]);
                assert!(
                    events.iter().all(|(_, text)| !text.contains("SECRETMARK")),
                    "{prefix:?} {len}: {events:?}"
                );
                let shown = format!("{output:?}");
                assert!(!shown.contains("SECRETMARK"), "{shown}");
            }
        }
    }

    /// Whether a body is expected to survive its cap.
    enum OverflowExpected {
        Dropped,
        Kept,
    }

    /// Whether `output` is the raw-body output `raw` builds, whatever the body.
    fn is_raw_output_of(output: &TerminalOutput, raw: RawVariant) -> bool {
        matches!(
            output,
            TerminalOutput::OscResponse(response)
                if std::mem::discriminant(response)
                    == std::mem::discriminant(&raw(b""))
        )
    }

    // ── Padded OSC numbers ──────────────────────────────────────────────────

    /// `lead`, then `zeros` zeros, then `rest`.
    fn padded(lead: &[u8], zeros: usize, rest: &[u8]) -> Vec<u8> {
        let mut body = lead.to_vec();
        body.resize(lead.len() + zeros, b'0');
        body.extend_from_slice(rest);
        body
    }

    /// What `dispatch_body` would route an OSC number to, or `None` if it
    /// rejects the number.
    fn target_of(number: &[u8]) -> Option<OscTarget> {
        use crate::ansi::parse_param_as;
        use freminal_common::buffer_states::osc::AnsiOscToken;

        match parse_param_as::<AnsiOscToken>(number) {
            Ok(Some(token)) => Some(OscTarget::from(&token)),
            _ => None,
        }
    }

    /// Push every byte of `body` into a fresh parser, tracking the most bytes
    /// ever held in `params`.
    fn push_all(body: &[u8]) -> (AnsiOscParser, usize) {
        let mut parser = AnsiOscParser::new();
        let mut max_held = 0_usize;
        for &b in body {
            assert_eq!(parser.push(b), ParserOutcome::Continue);
            max_held = max_held.max(parser.params.len());
        }
        (parser, max_held)
    }

    #[test]
    fn padded_osc_52_over_the_default_cap_is_dispatched_through_the_full_parser() {
        // 4093 zeros put the body past the smallest cap before the number is
        // complete; the clipboard cap must still apply once `52;` arrives.
        let mut bytes = b"\x1b]".to_vec();
        bytes.extend(padded(b"", 4093, b"52;c;"));
        bytes.resize(bytes.len() + 1_200_000, b'A');
        bytes.push(0x07);
        let output = FreminalAnsiParser::new().push(&bytes);
        assert!(
            matches!(
                output.as_slice(),
                [TerminalOutput::OscResponse(AnsiOscType::SetClipboard(..))]
            ),
            "{:?}",
            output.len()
        );
    }

    #[test]
    fn padded_osc_7501_past_the_cap_is_dropped_without_buffering() {
        for lead in [&b""[..], b"+"] {
            let body = padded(lead, 5000, b"7501;state=idle");
            let (parser, max_held) = push_all(&body);
            assert!(
                matches!(parser.state, AnsiOscParserState::Overflow { .. }),
                "{lead:?}"
            );
            assert_eq!(parser.params.capacity(), 0, "{lead:?}");
            assert!(max_held <= MAX_OSC_PROGRAM_STATUS_BYTES + 1, "{max_held}");
            let AnsiOscParserState::Overflow { total, .. } = parser.state else {
                continue;
            };
            assert_eq!(total, body.len(), "{lead:?}");
        }
    }

    #[test]
    fn padded_osc_7501_is_never_buffered_past_the_number() {
        // Once compacted, the number is a few bytes however long the padding.
        let (parser, max_held) = push_all(&padded(b"", 200_000, b"750"));
        assert_eq!(parser.limit, OscLimit::Pending);
        assert_eq!(parser.params, b"750");
        assert_eq!(parser.dropped, 200_000);
        assert!(max_held <= MAX_OSC_PROGRAM_STATUS_BYTES + 1, "{max_held}");
    }

    #[test]
    fn padded_osc_66_keeps_the_text_sizing_cap() {
        // Enough leading zeros to put the body past the smallest cap before the
        // number is complete: the text sizing cap must still apply at `;`.
        for lead in [&b""[..], b"+"] {
            let introducer = padded(lead, MAX_OSC_PROGRAM_STATUS_BYTES + 8, b"66;s=2;");
            let (mut parser, max_held) = push_all(&introducer);
            assert!(max_held <= MAX_OSC_PROGRAM_STATUS_BYTES + 1, "{max_held}");
            assert_eq!(parser.limit, OscLimit::TextSizing, "{lead:?}");
            let room = MAX_OSC_TEXT_SIZING_BYTES - introducer.len();
            for _ in 0..room {
                assert_eq!(parser.push(b'a'), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{lead:?}");
            let mut at = Vec::new();
            parser.ansiparser_inner_osc(0x07, &mut at);
            assert!(
                matches!(
                    at.as_slice(),
                    [TerminalOutput::OscResponse(AnsiOscType::TextSizing(..))]
                ),
                "{lead:?}: {at:?}"
            );

            // One byte more is over the cap and dropped.
            let (mut parser, _) = push_all(&introducer);
            for _ in 0..=room {
                assert_eq!(parser.push(b'a'), ParserOutcome::Continue);
            }
            assert!(
                matches!(
                    parser.state,
                    AnsiOscParserState::Overflow { total, .. }
                        if total == MAX_OSC_TEXT_SIZING_BYTES + 1
                ),
                "{lead:?}"
            );
            assert_eq!(parser.params.capacity(), 0);
        }
    }

    #[test]
    fn osc_66_split_across_writes_keeps_the_text_sizing_cap() {
        // The number split between reads, plain and padded past the smallest
        // cap: the sequence is still recognised and capped as OSC 66.
        for zeros in [0, MAX_OSC_PROGRAM_STATUS_BYTES + 8] {
            let mut first = b"\x1b]".to_vec();
            first.extend(padded(b"", zeros, b"6"));
            let mut parser = FreminalAnsiParser::new();
            assert_eq!(parser.push(&first), []);
            let output = parser.push(b"6;s=2;ab\x07");
            assert!(
                matches!(
                    output.as_slice(),
                    [TerminalOutput::OscResponse(AnsiOscType::TextSizing(..))]
                ),
                "{zeros}: {output:?}"
            );

            // Over the cap across the same split: dropped.
            let mut parser = FreminalAnsiParser::new();
            assert_eq!(parser.push(&first), []);
            let mut rest = b"6;s=2;".to_vec();
            rest.resize(MAX_OSC_TEXT_SIZING_BYTES + 1 - (first.len() - 2), b'a');
            rest.push(0x07);
            assert_eq!(parser.push(&rest), [], "{zeros}");
        }
    }

    #[test]
    fn padded_osc_1337_keeps_the_large_cap() {
        for lead in [&b""[..], b"+"] {
            let body = padded(lead, 4093, b"1337;File=inline=1:");
            let (mut parser, _) = push_all(&body);
            assert_eq!(parser.limit, OscLimit::Large, "{lead:?}");
            // Well past the default cap, still accumulating, counted truly.
            let more = vec![b'x'; MAX_OSC_BYTES + 1024];
            for &b in &more {
                assert_eq!(parser.push(b), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{lead:?}");
            assert_eq!(
                parser.params.len() + parser.dropped,
                body.len() + more.len(),
                "{lead:?}"
            );
        }
    }

    #[test]
    fn padded_osc_52_keeps_the_clipboard_cap_and_counts_the_true_length() {
        let body = padded(b"", 4093, b"052;c;");
        let (mut parser, _) = push_all(&body);
        assert_eq!(parser.limit, OscLimit::Clipboard);
        let room = MAX_OSC_CLIPBOARD_BYTES - body.len();
        for _ in 0..room {
            assert_eq!(parser.push(b'A'), ParserOutcome::Continue);
        }
        assert_eq!(parser.state, AnsiOscParserState::Params);
        assert_eq!(parser.push(b'A'), ParserOutcome::Continue);
        assert!(matches!(
            parser.state,
            AnsiOscParserState::Overflow { total, .. } if total == MAX_OSC_CLIPBOARD_BYTES + 1
        ));
    }

    #[test]
    fn padded_non_special_numbers_keep_the_default_cap() {
        for (lead, rest) in [
            (&b""[..], &b"2;"[..]),
            (b"+", b"2;"),
            (b"", b"7502;"),
            (b"", b"65536;"),
            (b"", b"99999;"),
            (b"", b"123456;"),
        ] {
            let body = padded(lead, 5000, rest);
            let (mut parser, _) = push_all(&body);
            assert_eq!(parser.limit, OscLimit::Default, "{lead:?} {rest:?}");
            assert_eq!(parser.params.len() + parser.dropped, body.len());
            // Over the smallest cap, under the default one: still accumulating.
            for _ in 0..10_000 {
                assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{rest:?}");
            let more = MAX_OSC_BYTES - parser.params.len() - parser.dropped;
            for _ in 0..more {
                assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            }
            assert_eq!(parser.state, AnsiOscParserState::Params, "{rest:?}");
            assert_eq!(parser.push(b'x'), ParserOutcome::Continue);
            assert!(
                matches!(parser.state, AnsiOscParserState::Overflow { .. }),
                "{rest:?}"
            );
        }
    }

    #[test]
    fn non_digit_in_a_long_number_takes_the_default_cap() {
        let body = padded(b"", 4093, b"x");
        let (parser, _) = push_all(&body);
        assert_eq!(parser.limit, OscLimit::Default);
        assert_eq!(parser.params.len() + parser.dropped, body.len());
        // What is kept still reads as the full number does.
        assert_eq!(target_of(&parser.params), target_of(&body));

        // A number that is not digits at all is kept whole.
        let body = body_of_len(b"no-semicolon", 5000);
        let (parser, _) = push_all(&body);
        assert_eq!(parser.limit, OscLimit::Default);
        assert_eq!(parser.params, body);
        assert_eq!(parser.dropped, 0);
    }

    #[test]
    fn compact_selector_reads_the_same_as_the_original() {
        let cases: Vec<Vec<u8>> = vec![
            padded(b"", 5000, b""),
            padded(b"+", 5000, b""),
            padded(b"", 5000, b"52"),
            padded(b"+", 5000, b"1337"),
            padded(b"", 5000, b"7501"),
            padded(b"", 5000, b"5113"),
            padded(b"+", 5000, b"5522"),
            padded(b"", 5000, b"65535"),
            padded(b"", 5000, b"65536"),
            padded(b"", 5000, b"999999"),
            padded(b"", 5000, b"0"),
        ];
        for original in cases {
            let canonical = super::canonical_selector(&original);
            let expected = target_of(&original);
            match canonical {
                Some(canonical) => {
                    assert!(canonical.len() <= 5);
                    assert_eq!(target_of(&canonical), expected, "{canonical:?}");
                    // And it stays equivalent when anything is appended to both.
                    for suffix in [&b"0"[..], b"7", b"x", b"+", b"-"] {
                        let mut full = original.clone();
                        full.extend_from_slice(suffix);
                        let mut short = canonical.clone();
                        short.extend_from_slice(suffix);
                        assert_eq!(
                            target_of(&short),
                            target_of(&full),
                            "{canonical:?} {suffix:?}"
                        );
                    }
                }
                None => assert!(
                    !matches!(
                        expected,
                        Some(
                            OscTarget::Clipboard
                                | OscTarget::ITerm2
                                | OscTarget::ProgramStatus
                                | OscTarget::KittyFileTransfer
                                | OscTarget::KittyClipboard
                        )
                    ),
                    "{original:?}"
                ),
            }
        }
        assert_eq!(super::canonical_selector(b"+000"), Some(b"0".to_vec()));
        assert_eq!(super::canonical_selector(b"0052"), Some(b"52".to_vec()));
        assert_eq!(super::canonical_selector(b"+"), None);
        assert_eq!(super::canonical_selector(b"-5"), None);
        assert_eq!(super::canonical_selector(b"5x"), None);
        assert_eq!(super::canonical_selector(b"65536"), None);
    }

    #[test]
    fn terminator_while_the_number_is_unfinished_dispatches_as_without_padding() {
        for (padding, plain) in [
            (padded(b"", 5000, b"52"), b"52".to_vec()),
            (padded(b"", 5000, b"0"), b"0".to_vec()),
            (padded(b"", 5000, b"2"), b"2".to_vec()),
            (padded(b"", 5000, b"1337"), b"1337".to_vec()),
            (padded(b"", 5000, b"70000"), b"70000".to_vec()),
        ] {
            for terminator in [&b"\x07"[..], &b"\x1b\\"[..]] {
                let mut long = padding.clone();
                long.extend_from_slice(terminator);
                let mut short = plain.clone();
                short.extend_from_slice(terminator);
                assert_eq!(
                    feed_osc_with_outcome(&long),
                    feed_osc_with_outcome(&short),
                    "{plain:?} {terminator:?}"
                );
            }
        }
    }

    // ── Caps applied at a terminator while the number is unfinished ─────────

    /// A terminator, the S8C1T mode the parser needs to read it, and what the
    /// bytes `[m` after it parse as when no OSC precedes them.
    struct Terminator {
        bytes: &'static [u8],
        mode: S8c1t,
        tail_alone: &'static [u8],
    }

    const TERMINATORS: [Terminator; 4] = [
        Terminator {
            bytes: b"\x07",
            mode: S8c1t::SevenBit,
            tail_alone: b"[m",
        },
        Terminator {
            bytes: b"\x1b\\",
            mode: S8c1t::SevenBit,
            tail_alone: b"[m",
        },
        Terminator {
            bytes: b"\x9c",
            mode: S8c1t::EightBit,
            tail_alone: b"[m",
        },
        // A bare ESC ends the OSC and starts the next sequence: `ESC [ m`.
        Terminator {
            bytes: b"\x1b",
            mode: S8c1t::SevenBit,
            tail_alone: b"\x1b[m",
        },
    ];

    /// `body`, `terminator`, then `[m`, through the full parser.
    fn parse_terminated(body: &[u8], terminator: &Terminator) -> Vec<TerminalOutput> {
        let mut parser = FreminalAnsiParser::new();
        parser.s8c1t_mode = terminator.mode;
        let mut bytes = if terminator.mode == S8c1t::EightBit {
            b"\x9d".to_vec()
        } else {
            b"\x1b]".to_vec()
        };
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(terminator.bytes);
        bytes.extend_from_slice(b"[m");
        parser.push(&bytes)
    }

    /// What the bytes after the terminator parse as on their own.
    fn parse_tail_alone(terminator: &Terminator) -> Vec<TerminalOutput> {
        let mut parser = FreminalAnsiParser::new();
        parser.s8c1t_mode = terminator.mode;
        parser.push(terminator.tail_alone)
    }

    #[test]
    fn padded_104_one_byte_over_the_default_cap_is_dropped_at_every_terminator() {
        let body = padded(b"", MAX_OSC_BYTES + 1 - 3, b"104");
        assert_eq!(body.len(), MAX_OSC_BYTES + 1);
        for terminator in &TERMINATORS {
            let output = parse_terminated(&body, terminator);
            assert_eq!(
                output,
                parse_tail_alone(terminator),
                "{:?}",
                terminator.bytes
            );
        }
    }

    #[test]
    fn padded_104_exactly_at_the_default_cap_is_dispatched_at_every_terminator() {
        let body = padded(b"", MAX_OSC_BYTES - 3, b"104");
        assert_eq!(body.len(), MAX_OSC_BYTES);
        for terminator in &TERMINATORS {
            let output = parse_terminated(&body, terminator);
            let mut expected = vec![TerminalOutput::OscResponse(
                AnsiOscType::ResetPaletteColors(PaletteReset::All),
            )];
            expected.extend(parse_tail_alone(terminator));
            assert_eq!(output, expected, "{:?}", terminator.bytes);
        }
    }

    #[test]
    fn padded_52_over_the_default_cap_within_the_clipboard_cap_is_not_dropped() {
        const { assert!(MAX_OSC_CLIPBOARD_BYTES > MAX_OSC_BYTES + 1) };
        let body = padded(b"", MAX_OSC_BYTES + 1 - 2, b"52");
        for terminator in &TERMINATORS {
            // A bare `52` produces no output either way, so what shows it was
            // dispatched (and rejected as a payload-less clipboard command)
            // and not dropped is that no overflow was logged.
            let mut output = Vec::new();
            let events = crate::log_capture::capture(|| {
                output = parse_terminated(&body, terminator);
            });
            assert!(
                !crate::log_capture::warnings(&events)
                    .iter()
                    .any(|w| w.1.contains("-byte cap dropped")),
                "{:?}: {events:?}",
                terminator.bytes
            );
            assert_eq!(
                output,
                parse_terminated(b"52", terminator),
                "{:?}",
                terminator.bytes
            );
        }
    }

    #[test]
    fn padded_52_over_the_clipboard_cap_is_dropped_at_every_terminator() {
        let body = padded(b"", MAX_OSC_CLIPBOARD_BYTES + 1 - 2, b"52");
        for terminator in &TERMINATORS {
            assert_eq!(
                parse_terminated(&body, terminator),
                parse_tail_alone(terminator),
                "{:?}",
                terminator.bytes
            );
        }
    }

    #[test]
    fn pending_body_past_the_largest_cap_overflows_without_waiting_for_a_terminator() {
        let largest = OscLimit::LARGEST_PENDING.max_bytes();
        assert!(largest >= MAX_OSC_BYTES);
        assert!(largest >= MAX_OSC_CLIPBOARD_BYTES);
        assert!(largest >= MAX_OSC_PROGRAM_STATUS_BYTES);

        let mut parser = AnsiOscParser::new();
        parser.limit = OscLimit::Pending;
        parser.params = b"0".to_vec();
        // The next zero is dropped (the selector stays `0`) and the body is
        // exactly the largest cap, which is still within it.
        parser.dropped = largest - 2;
        assert_eq!(parser.push(b'0'), ParserOutcome::Continue);
        assert_eq!(parser.state, AnsiOscParserState::Params);
        assert_eq!(parser.limit, OscLimit::Pending);

        assert_eq!(parser.push(b'0'), ParserOutcome::Continue);
        assert!(
            matches!(
                parser.state,
                AnsiOscParserState::Overflow { total, .. } if total == largest + 1
            ),
            "{:?}",
            parser.state
        );
        assert_eq!(parser.params.capacity(), 0);
    }

    #[test]
    fn bare_esc_while_the_number_is_unfinished_ends_the_sequence() {
        let mut long = padded(b"", 5000, b"52");
        long.extend_from_slice(b"\x1b[");
        let mut short = b"52".to_vec();
        short.extend_from_slice(b"\x1b[");
        assert_eq!(feed_osc_with_outcome(&long), feed_osc_with_outcome(&short));
        let (_, outcome) = feed_osc_with_outcome(&long);
        assert_eq!(outcome, ParserOutcome::FinishedAtEsc);
    }

    #[test]
    fn osc_limit_default_for_other_osc_numbers() {
        let overlong = "99999999999999999999;x".to_string();
        for body in [
            &b"2;title"[..],
            b"52x;c;x",
            b"5;c;x",
            b";52",
            b"",
            overlong.as_bytes(),
        ] {
            assert_eq!(OscLimit::for_body(body), OscLimit::Default, "{body:?}");
        }
    }

    /// How the trace shows `body` once it is terminated with BEL.
    fn redaction_of(body: &[u8]) -> Option<OscTraceLabel> {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in body {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        parser.ansiparser_inner_osc(0x07, &mut output);
        parser.trace_redaction()
    }

    #[test]
    fn only_structural_osc_numbers_keep_their_body_in_the_trace() {
        let structural = [4_u16, 10, 11, 19, 22, 104, 110, 115, 119];
        for number in structural {
            let body = format!("{number};x");
            assert_eq!(redaction_of(body.as_bytes()), None, "{body}");
        }
        // The colour-stack numbers ignore a body, so one is content, not structure.
        let content = [
            0_u16, 1, 2, 3, 5, 7, 8, 9, 20, 21, 23, 52, 66, 99, 103, 105, 109, 120, 133, 777, 1337,
            1338, 5113, 5522, 7501, 30001, 30101,
        ];
        for number in content {
            let body = format!("{number};x");
            assert_eq!(
                redaction_of(body.as_bytes()),
                Some(OscTraceLabel::Number(number)),
                "{body}"
            );
        }
    }

    #[test]
    fn the_trace_reads_the_osc_number_as_the_dispatcher_does() {
        for body in [&b"052;x"[..], b"+52;x", b"00000052;x", b"52"] {
            assert_eq!(
                redaction_of(body),
                Some(OscTraceLabel::Number(52)),
                "{body:?}"
            );
        }
        // Padded structural numbers are still structural.
        assert_eq!(redaction_of(b"0004;1;rgb:00/00/00"), None);
    }

    #[test]
    fn an_osc_without_a_numeric_number_is_redacted_without_one() {
        for body in [&b";x"[..], b"abc;x", b"\xff;x", b"", b"65536;x", b"-1;x"] {
            assert_eq!(
                redaction_of(body),
                Some(OscTraceLabel::UnknownNumber),
                "{body:?}"
            );
        }
    }

    #[test]
    fn the_trace_number_scan_agrees_with_the_dispatcher_parse() {
        use super::osc_number_of;
        use crate::ansi::parse_param_as;
        use freminal_common::buffer_states::osc::AnsiOscToken;

        let bodies: [&[u8]; 28] = [
            b"",
            b";x",
            b"0",
            b"0;x",
            b"52",
            b"052;x",
            b"+52;x",
            b"+052",
            b"++52",
            b"+",
            b"+;x",
            b"-1;x",
            b"-0",
            b"65535;x",
            b"65536;x",
            b"99999999999999999999;x",
            b"000000000000000000000052;x",
            b"5 2;x",
            b" 52;x",
            b"52 ;x",
            b"5_2",
            b"abc;x",
            b"52a",
            b"\xff;x",
            b"5\xff",
            b"\xef\xbc\x95",
            b"\xd9\xa5",
            b"1e3",
        ];
        for body in bodies {
            let number = body.split(|b| *b == b';').next().unwrap_or_default();
            let dispatcher = match parse_param_as::<AnsiOscToken>(number) {
                Ok(Some(AnsiOscToken::OscValue(value))) => Some(value),
                _ => None,
            };
            assert_eq!(osc_number_of(body), dispatcher, "{body:?}");
        }
    }

    #[test]
    fn the_label_names_the_number_or_leaves_it_out() {
        assert_eq!(OscTraceLabel::Number(7501).to_string(), "OSC 7501");
        assert_eq!(OscTraceLabel::UnknownNumber.to_string(), "OSC");
    }

    #[test]
    fn a_cancelled_osc_keeps_its_number_for_the_trace() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in b"52;c;x\x18" {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        assert_eq!(parser.params.capacity(), 0);
        assert_eq!(parser.trace_redaction(), Some(OscTraceLabel::Number(52)));
    }

    #[test]
    fn a_cancelled_osc_with_its_number_unfinished_is_unknown() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for _ in 0..=MAX_OSC_PROGRAM_STATUS_BYTES {
            parser.ansiparser_inner_osc(b'0', &mut output);
        }
        assert_eq!(parser.limit, OscLimit::Pending);
        parser.ansiparser_inner_osc(0x18, &mut output);
        assert_eq!(parser.trace_redaction(), Some(OscTraceLabel::UnknownNumber));
    }

    #[test]
    fn an_overflowed_osc_keeps_its_number_for_the_trace() {
        let mut parser = AnsiOscParser::new();
        let mut output = Vec::new();
        for &b in b"9;" {
            parser.ansiparser_inner_osc(b, &mut output);
        }
        for _ in 0..=MAX_OSC_BYTES {
            parser.ansiparser_inner_osc(b'a', &mut output);
        }
        assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
        assert_eq!(parser.trace_redaction(), Some(OscTraceLabel::Number(9)));
    }
}
