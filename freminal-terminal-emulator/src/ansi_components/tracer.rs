// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Diagnostics for raw escape-sequence bytes.
//!
//! A ring buffer of the most recent control-sequence bytes (pushing is
//! allocation-free), plus helpers that render byte slices for logs, with
//! bounded variants for potentially huge payloads.
//!
//! The ring holds control sequences only. Program content is in it as a
//! length: the body of a string sequence is replaced when the string ends
//! (`redact_string`), and printed text is counted (`count_text`) rather than
//! stored. The one exception: a byte that cuts a broken VT52 character short
//! is pushed as part of the character, then dropped and counted in the same
//! step. The trace is logged when a later sequence fails, so anything in it
//! can reach a log.
//!
//! Only the top-level `FreminalAnsiParser` owns a [`SequenceTracer`]. The
//! per-sequence sub-parsers (CSI, OSC, DCS, APC, standard) must NOT embed one:
//! the buffer is 8 KB, and every escape sequence constructs and moves a fresh
//! sub-parser, so an embedded tracer costs ~16 KB of memset + memmove per
//! sequence. Sub-parsers render diagnostics from the bytes they already
//! accumulate, via the bounded helpers below.

use crate::ansi_components::osc::OscTraceLabel;

/// The most bytes [`SequenceTracer::redact_string`] can keep after the label.
const MAX_KEEP_TAIL: usize = 8;

/// Pushes everything written to it into the ring, so formatted text lands in
/// the trace without an intermediate `String`.
struct RingWriter<'a>(&'a mut SequenceTracer);

impl std::fmt::Write for RingWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.push_slice(s.as_bytes());
        Ok(())
    }
}

/// Enough digits for the largest `usize`, 20 on a 64-bit target.
const MAX_DECIMAL_DIGITS: usize = 20;

/// What surrounds the length of a run of printed text in the trace; the same
/// wording as a redacted string's label.
const TEXT_LABEL_HEAD: &[u8] = b"text (";
const TEXT_LABEL_TAIL: &[u8] = b" bytes, redacted)";

/// The whole label for a one-digit and for a two-digit run, with zeros where
/// the digits go. Most runs are this short (the text between two sequences),
/// and a label of a length known at compile time is a few stores.
const ONE_DIGIT_TEXT_LABEL: [u8; 24] = *b"text (0 bytes, redacted)";
const TWO_DIGIT_TEXT_LABEL: [u8; 25] = *b"text (00 bytes, redacted)";

/// Room for the label of the longest run.
const MAX_TEXT_LABEL: usize = TEXT_LABEL_HEAD.len() + MAX_DECIMAL_DIGITS + TEXT_LABEL_TAIL.len();

/// Write `value` in decimal at the end of `digits` and return those bytes.
fn decimal_digits(value: usize, digits: &mut [u8; MAX_DECIMAL_DIGITS]) -> &[u8] {
    let mut start = digits.len();
    let mut rest = value;
    loop {
        start = start.saturating_sub(1);
        let digit = u8::try_from(rest % 10).unwrap_or_default();
        if let Some(slot) = digits.get_mut(start) {
            *slot = b'0' + digit;
        }
        rest /= 10;
        if rest == 0 || start == 0 {
            break;
        }
    }
    digits.get(start..).unwrap_or_default()
}

/// A number rendered in decimal straight into the formatter.
///
/// The standard integer `Display` goes through padding and sign handling that
/// a label never needs; this runs once per redacted sequence.
pub(crate) struct Decimal(pub(crate) usize);

impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut digits = [b'0'; MAX_DECIMAL_DIGITS];
        f.write_str(std::str::from_utf8(decimal_digits(self.0, &mut digits)).unwrap_or_default())
    }
}

/// What a redacted string sequence is called in the trace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StringLabel {
    /// An OSC, named by its number when that is safe to say.
    Osc(OscTraceLabel),
    /// A device control string. Its body is always content (sixel, DECRQSS,
    /// tmux-wrapped sequences of any kind), so it has no allowlist.
    Dcs,
    /// An application program command (kitty graphics and others). Always
    /// content, for the same reason as [`Self::Dcs`].
    Apc,
    /// A start-of-string or privacy-message string, consumed and ignored.
    Discarded,
}

impl std::fmt::Display for StringLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Osc(label) => label.fmt(f),
            Self::Dcs => f.write_str("DCS"),
            Self::Apc => f.write_str("APC"),
            Self::Discarded => f.write_str("SOS/PM"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SequenceTracer {
    buf: [u8; 8192],
    len: usize,
    idx: usize,
    /// Every byte ever pushed (wrapping), so a position in the stream can be
    /// remembered across later pushes and the ring's wrap-around.
    pushed: usize,
    /// `pushed` as it was where the string sequence now being traced began.
    string_start: usize,
    /// Bytes counted since the last byte written to the ring: printed text
    /// and the controls counted with it. They are written as a label, not as
    /// bytes.
    text_run: usize,
}

impl Default for SequenceTracer {
    fn default() -> Self {
        Self::new()
    }
}

impl SequenceTracer {
    pub(crate) const fn new() -> Self {
        Self {
            buf: [0; 8192],
            len: 0,
            idx: 0,
            pushed: 0,
            string_start: 0,
            text_run: 0,
        }
    }

    pub(crate) const fn clear(&mut self) {
        self.len = 0;
        self.idx = 0;
        self.text_run = 0;
    }

    /// Count one byte of printed text, or of a control counted with it. The
    /// byte itself is not taken. The count is written as a label ahead of the
    /// next byte pushed.
    pub(crate) const fn count_text(&mut self) {
        self.text_run = self.text_run.saturating_add(1);
    }

    /// Write the label for any counted text into the ring.
    #[inline]
    fn flush_text(&mut self) {
        if self.text_run != 0 {
            self.write_text_label();
        }
    }

    /// Runs once for each stretch of text ahead of a sequence, so it must not
    /// allocate or go through the formatter. Out of line to keep
    /// [`Self::push`], which runs for every byte of a sequence, small.
    #[inline(never)]
    fn write_text_label(&mut self) {
        let run = std::mem::take(&mut self.text_run);
        // `run % 10` and, below 100, `run / 10` are each one digit.
        let units = b'0' + u8::try_from(run % 10).unwrap_or_default();
        if run < 10 {
            let mut label = ONE_DIGIT_TEXT_LABEL;
            label[TEXT_LABEL_HEAD.len()] = units;
            self.write_array(&label);
        } else if run < 100 {
            let mut label = TWO_DIGIT_TEXT_LABEL;
            label[TEXT_LABEL_HEAD.len()] = b'0' + u8::try_from(run / 10).unwrap_or_default();
            label[TEXT_LABEL_HEAD.len() + 1] = units;
            self.write_array(&label);
        } else {
            self.write_long_text_label(run);
        }
    }

    /// The label for a run of any length, composed first so the ring is
    /// written once.
    fn write_long_text_label(&mut self, run: usize) {
        let mut label = [0_u8; MAX_TEXT_LABEL];
        let mut digits = [b'0'; MAX_DECIMAL_DIGITS];
        let mut len = 0;
        for part in [
            TEXT_LABEL_HEAD,
            decimal_digits(run, &mut digits),
            TEXT_LABEL_TAIL,
        ] {
            if let Some(dst) = label.get_mut(len..len + part.len()) {
                dst.copy_from_slice(part);
                len += part.len();
            }
        }
        self.write_slice(label.get(..len).unwrap_or_default());
    }

    /// [`Self::write_slice`] for bytes of a fixed length, which is a plain
    /// store when they do not cross the end of the ring.
    #[inline]
    fn write_array<const N: usize>(&mut self, bytes: &[u8; N]) {
        let cap = self.buf.len();
        if let Some(dst) = self
            .buf
            .get_mut(self.idx..)
            .and_then(<[u8]>::first_chunk_mut::<N>)
        {
            *dst = *bytes;
            self.idx = (self.idx + N) % cap;
            self.len = (self.len + N).min(cap);
            self.pushed = self.pushed.wrapping_add(N);
        } else {
            self.write_slice(bytes);
        }
    }

    pub(crate) fn push(&mut self, b: u8) {
        self.flush_text();
        self.buf[self.idx] = b;
        self.idx = (self.idx + 1) % self.buf.len();
        self.pushed = self.pushed.wrapping_add(1);
        self.len += usize::from(self.len < self.buf.len());
    }

    /// Push `bytes` as if by [`Self::push`] one at a time, in at most two
    /// copies: the ring is updated once, not per byte.
    pub(crate) fn push_slice(&mut self, bytes: &[u8]) {
        self.flush_text();
        self.write_slice(bytes);
    }

    /// [`Self::push_slice`] without writing out counted text first.
    fn write_slice(&mut self, bytes: &[u8]) {
        let cap = self.buf.len();
        let total = bytes.len();
        // Only the newest `cap` bytes can still be in the ring afterwards; the
        // write position moves past the skipped ones all the same.
        let skipped = total.saturating_sub(cap);
        let kept = bytes.get(skipped..).unwrap_or_default();
        let start = (self.idx + skipped) % cap;
        let first = kept.len().min(cap - start);
        let (head, wrapped) = kept.split_at(first);
        if let Some(dst) = self.buf.get_mut(start..start + first) {
            dst.copy_from_slice(head);
        }
        if let Some(dst) = self.buf.get_mut(..wrapped.len()) {
            dst.copy_from_slice(wrapped);
        }
        self.idx = (self.idx + total) % cap;
        self.len = (self.len + total).min(cap);
        self.pushed = self.pushed.wrapping_add(total);
    }

    /// Remember that a string sequence began `introducer_len` bytes ago (its
    /// introducer is already pushed), so [`Self::redact_string`] can find it.
    pub(crate) const fn begin_string(&mut self, introducer_len: usize) {
        self.string_start = self.pushed.wrapping_sub(introducer_len);
    }

    /// Replace the bytes of the string sequence begun by [`Self::begin_string`]
    /// with `label (N bytes, redacted)`, keeping the last `keep_tail` bytes
    /// as they are.
    ///
    /// For a sequence whose content must never reach a log. Nothing of it
    /// stays in the ring, so no later diagnostic can show it, whichever
    /// sequence fails next. `N` is the sequence's true length, even past the
    /// ring's size, which it replaces whole.
    ///
    /// Works in place on the ring, so the cost is the label plus the kept
    /// tail, not the ring's size: strings that are redacted routinely (every
    /// title, hyperlink and prompt mark) must not copy 8 KiB each time.
    /// `keep_tail` is at most [`MAX_KEEP_TAIL`]; a larger value is lowered to
    /// it. The kept bytes are pushed again after the label, so `pushed` keeps
    /// counting one per byte and a later [`Self::begin_string`] that reaches
    /// back into them still finds its introducer.
    pub(crate) fn redact_string(&mut self, keep_tail: usize, label: impl std::fmt::Display) {
        use std::fmt::Write as _;

        let cap = self.buf.len();
        let keep_tail = keep_tail.min(MAX_KEEP_TAIL);
        let tail_len = keep_tail.min(self.len);

        let mut tail = [0_u8; MAX_KEEP_TAIL];
        let tail_start = (self.idx + cap - tail_len) % cap;
        for (offset, slot) in tail.iter_mut().take(tail_len).enumerate() {
            *slot = self.buf[(tail_start + offset) % cap];
        }

        let string_len = self
            .pushed
            .wrapping_sub(self.string_start)
            .saturating_sub(tail_len);
        let in_ring = string_len.min(self.len - tail_len);

        // Step back over the string's bytes that are still in the ring and the
        // tail, then write the label and the tail where they were.
        let removed = in_ring + tail_len;
        self.idx = (self.idx + cap - removed) % cap;
        self.len -= removed;

        // Written straight into the ring: a redaction happens for every
        // title, hyperlink and prompt mark, so it must not allocate.
        // `RingWriter::write_str` never fails and `label`'s `Display` impls
        // only forward to it, so there is no error to report.
        let _ = write!(
            RingWriter(self),
            "{label} ({} bytes, redacted)",
            Decimal(string_len)
        );
        self.push_slice(tail.get(..tail_len).unwrap_or_default());
    }

    /// Forget the newest byte, as if it had not been pushed.
    ///
    /// For a byte that was traced but not consumed, because the caller will
    /// feed it again: it must not appear twice. Also for a byte that turns out
    /// to be printed text, which is then counted instead.
    pub(crate) const fn drop_last_byte(&mut self) {
        if self.len == 0 {
            return;
        }
        self.idx = (self.idx + self.buf.len() - 1) % self.buf.len();
        self.len -= 1;
        self.pushed = self.pushed.wrapping_sub(1);
    }

    #[must_use]
    pub fn as_str(&self) -> String {
        String::from_utf8_lossy(&self.to_bytes()).into_owned()
    }

    /// Return the traced bytes in order, oldest-to-newest, followed by the
    /// label for any text counted since the newest of them.
    ///
    /// Unlike [`Self::as_str`], this is lossless: it never applies UTF-8
    /// replacement. Use it when the exact bytes matter (diagnostics that must
    /// let a reader reconstruct the offending sequence).
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let end = self.idx;
        let start = (self.idx + self.buf.len() - self.len) % self.buf.len();
        let mut out = Vec::with_capacity(self.len);
        if self.len == 0 {
            // `start == end` here too, which below would mean a full ring.
        } else if start < end {
            out.extend_from_slice(&self.buf[start..end]);
        } else {
            out.extend_from_slice(&self.buf[start..]);
            out.extend_from_slice(&self.buf[..end]);
        }
        if self.text_run != 0 {
            let mut digits = [b'0'; MAX_DECIMAL_DIGITS];
            out.extend_from_slice(TEXT_LABEL_HEAD);
            out.extend_from_slice(decimal_digits(self.text_run, &mut digits));
            out.extend_from_slice(TEXT_LABEL_TAIL);
        }
        out
    }

    /// Render the traced bytes as an unambiguous, reconstruction-faithful
    /// string for logging (see [`escape_sequence_for_log`]).
    #[must_use]
    pub fn as_escaped(&self) -> String {
        escape_sequence_for_log(&self.to_bytes())
    }
}

/// Render a raw escape-sequence byte slice as an unambiguous, printable,
/// reconstruction-faithful string for logging.
///
/// Escape-sequence payloads routinely contain non-printable control bytes
/// (`ESC`, `ST`, `BEL`), 8-bit C1 introducers, and non-UTF-8 binary (base64
/// padding, DCS/APC bodies). Rendering them with `String::from_utf8_lossy`
/// destroys that detail — every unrepresentable byte collapses to U+FFFD, so
/// the log no longer identifies the exact bytes that were received. This
/// function is lossless in the sense that the original bytes can be
/// reconstructed from its output:
///
/// - Printable ASCII (`0x20..=0x7E`) is emitted verbatim, **except** the
///   backslash, which is doubled (`\\`), and the double quote, which is
///   escaped (`\"`) — both so the escaping is unambiguous. Nearly every call
///   site embeds the result inside a quoted log string (e.g.
///   `"raw sequence: \"{}\""`), so an unescaped `"` in the payload would break
///   the surrounding quoting.
/// - Every other byte — C0/C1 controls, `DEL`, and all bytes `>= 0x80` — is
///   emitted as a `\xNN` two-digit lowercase hex escape.
///
/// The result is safe to embed in a quoted log line and unambiguously
/// identifies the exact bytes received.
#[must_use]
pub fn escape_sequence_for_log(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    // Worst case every byte becomes a 4-char `\xNN` escape.
    let mut out = String::with_capacity(bytes.len().saturating_mul(4));
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            0x20..=0x7E => out.push(b as char),
            _ => {
                out.push_str("\\x");
                // Two lowercase hex digits, no allocation.
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// Maximum number of sequence bytes rendered into a single log line or
/// diagnostic string by [`escape_sequence_for_log_bounded`] and
/// [`lossy_sequence_for_log_bounded`].
///
/// Sub-parsers no longer carry an 8 KB ring buffer, so they hand the bytes they
/// already accumulate to the logger. OSC 52 / iTerm2 image payloads can be
/// megabytes, so the rendered form keeps only the first and last
/// `LOG_SEQUENCE_MAX_BYTES / 2` bytes and notes how many were omitted.
pub const LOG_SEQUENCE_MAX_BYTES: usize = 256;

/// Split `bytes` for bounded logging: the whole slice when it fits in
/// [`LOG_SEQUENCE_MAX_BYTES`], otherwise its head, its tail, and the number of
/// bytes omitted between them.
const fn bounded_log_parts(bytes: &[u8]) -> (&[u8], &[u8], usize) {
    if bytes.len() <= LOG_SEQUENCE_MAX_BYTES {
        return (bytes, &[], 0);
    }
    let half = LOG_SEQUENCE_MAX_BYTES / 2;
    let (head, _) = bytes.split_at(half);
    let (_, tail) = bytes.split_at(bytes.len() - half);
    (head, tail, bytes.len() - LOG_SEQUENCE_MAX_BYTES)
}

/// The longest protocol name or selector that is logged as text.
const MAX_LOGGED_SELECTOR_BYTES: usize = 32;

/// A protocol name or selector (a DECRQSS selector, an XTGETTCAP capability
/// name, an OSC 99 identifier), as a log may show it.
///
/// These come from the program, which can put any bytes in them, so a log may
/// repeat one only when it looks like the identifier it claims to be: one to
/// [`MAX_LOGGED_SELECTOR_BYTES`] bytes, each ASCII alphanumeric or one of
/// `_ . -` or `extra` (the bytes the selectors of that protocol use).
/// Anything else is reported as `<N bytes>`, so a body cannot reach the log
/// by being sent as a "name".
#[must_use]
pub(crate) fn selector_for_log(bytes: &[u8], extra: &[u8]) -> String {
    let looks_like_name = (1..=MAX_LOGGED_SELECTOR_BYTES).contains(&bytes.len())
        && bytes.iter().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-') || extra.contains(b)
        });
    if looks_like_name {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        format!("<{} bytes>", bytes.len())
    }
}

/// Like [`escape_sequence_for_log`], but bounded to [`LOG_SEQUENCE_MAX_BYTES`].
///
/// A longer sequence is rendered as `<head>...[N bytes omitted]...<tail>`,
/// where head and tail are each escaped exactly as by
/// [`escape_sequence_for_log`].
#[must_use]
pub fn escape_sequence_for_log_bounded(bytes: &[u8]) -> String {
    let (head, tail, omitted) = bounded_log_parts(bytes);
    if omitted == 0 {
        return escape_sequence_for_log(head);
    }
    format!(
        "{}...[{omitted} bytes omitted]...{}",
        escape_sequence_for_log(head),
        escape_sequence_for_log(tail)
    )
}

/// Render `bytes` with lossy UTF-8 decoding, bounded like
/// [`escape_sequence_for_log_bounded`].
///
/// Bounded to [`LOG_SEQUENCE_MAX_BYTES`]. Used for human-readable
/// `recent='...'` diagnostics where the escaped form is unnecessary.
#[must_use]
pub fn lossy_sequence_for_log_bounded(bytes: &[u8]) -> String {
    let (head, tail, omitted) = bounded_log_parts(bytes);
    if omitted == 0 {
        return String::from_utf8_lossy(head).into_owned();
    }
    format!(
        "{}...[{omitted} bytes omitted]...{}",
        String::from_utf8_lossy(head),
        String::from_utf8_lossy(tail)
    )
}

/// A `Display` wrapper that renders at most [`LOG_SEQUENCE_MAX_BYTES`] of the
/// wrapped value's `Display` output, followed by `...[truncated]` when cut.
///
/// Unlike formatting with `to_string()` and then bounding, formatting stops as
/// soon as the cap is reached, so a large payload is never copied in full.
/// (A value whose own `Display` builds a large intermediate string still pays
/// for that; this bounds everything after it.)
pub struct BoundedDisplay<'a, T: std::fmt::Display>(pub &'a T);

/// Collects up to [`LOG_SEQUENCE_MAX_BYTES`] bytes, then refuses more.
struct CappedText {
    text: String,
    truncated: Truncation,
}

/// Whether [`CappedText`] had to drop output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Truncation {
    Complete,
    Truncated,
}

impl std::fmt::Write for CappedText {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let room = LOG_SEQUENCE_MAX_BYTES.saturating_sub(self.text.len());
        if s.len() <= room {
            self.text.push_str(s);
            return Ok(());
        }
        let mut cut = room;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        self.text.push_str(&s[..cut]);
        self.truncated = Truncation::Truncated;
        // Stop the wrapped formatter; `BoundedDisplay` swallows this error.
        Err(std::fmt::Error)
    }
}

impl<T: std::fmt::Display> std::fmt::Display for BoundedDisplay<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        let mut capped = CappedText {
            text: String::new(),
            truncated: Truncation::Complete,
        };
        // An error here is either our own cap sentinel or the wrapped
        // `Display` failing; both just end the rendering.
        let _ = write!(capped, "{}", self.0);
        f.write_str(&capped.text)?;
        if capped.truncated == Truncation::Truncated {
            f.write_str("...[truncated]")?;
        }
        Ok(())
    }
}

/// A small helper trait that standardizes how parsers collect and present
/// the raw bytes of the *current* sequence they are parsing.
pub trait SequenceTraceable {
    fn seq_tracer(&mut self) -> &mut SequenceTracer;
    fn seq_tracer_ref(&self) -> &SequenceTracer;

    fn append_trace(&mut self, b: u8) {
        self.seq_tracer().push(b);
    }

    fn clear_trace(&mut self) {
        self.seq_tracer().clear();
    }

    fn current_trace_str(&self) -> String {
        self.seq_tracer_ref().as_str()
    }

    /// The current sequence trace rendered as a reconstruction-faithful,
    /// escaped string suitable for diagnostics (see [`escape_sequence_for_log`]).
    fn current_trace_escaped(&self) -> String {
        self.seq_tracer_ref().as_escaped()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BoundedDisplay, LOG_SEQUENCE_MAX_BYTES, SequenceTraceable, SequenceTracer,
        escape_sequence_for_log, escape_sequence_for_log_bounded, lossy_sequence_for_log_bounded,
    };

    #[test]
    fn bounded_display_passes_short_values_through() {
        assert_eq!(BoundedDisplay(&"hello").to_string(), "hello");
        let exact = "x".repeat(LOG_SEQUENCE_MAX_BYTES);
        assert_eq!(BoundedDisplay(&exact).to_string(), exact);
    }

    #[test]
    fn bounded_display_truncates_long_values() {
        let long = "y".repeat(100 * 1024);
        let rendered = BoundedDisplay(&long).to_string();
        assert_eq!(
            rendered,
            format!("{}...[truncated]", "y".repeat(LOG_SEQUENCE_MAX_BYTES))
        );
    }

    #[test]
    fn bounded_display_cuts_on_a_char_boundary() {
        // 'é' is two bytes; an odd cap position must not split it.
        let long = format!("a{}", "é".repeat(LOG_SEQUENCE_MAX_BYTES));
        let rendered = BoundedDisplay(&long).to_string();
        let kept = rendered.trim_end_matches("...[truncated]");
        assert!(kept.len() <= LOG_SEQUENCE_MAX_BYTES);
        assert!(kept.len() >= LOG_SEQUENCE_MAX_BYTES - 1);
        assert!(rendered.ends_with("...[truncated]"));
    }

    /// Minimal `SequenceTraceable` host so the trait's default methods can be
    /// exercised directly (rather than only via real parsers).
    struct TraceHost {
        tracer: SequenceTracer,
    }

    impl SequenceTraceable for TraceHost {
        fn seq_tracer(&mut self) -> &mut SequenceTracer {
            &mut self.tracer
        }
        fn seq_tracer_ref(&self) -> &SequenceTracer {
            &self.tracer
        }
    }

    #[test]
    fn escape_printable_ascii_is_verbatim() {
        assert_eq!(
            escape_sequence_for_log(b"1337;SetUserVar"),
            "1337;SetUserVar"
        );
    }

    #[test]
    fn escape_backslash_is_doubled() {
        assert_eq!(escape_sequence_for_log(b"a\\b"), "a\\\\b");
    }

    #[test]
    fn escape_double_quote_is_escaped() {
        // Call sites embed the output inside a quoted log string, so a raw `"`
        // in the payload must be escaped to keep the surrounding quoting intact.
        assert_eq!(escape_sequence_for_log(b"a\"b"), "a\\\"b");
        // Mixed backslash + quote (e.g. a JSON-ish OSC payload).
        assert_eq!(escape_sequence_for_log(b"\\\""), "\\\\\\\"");
    }

    #[test]
    fn escape_control_bytes_as_hex() {
        // ESC, BEL, ST-final backslash handled as controls / doubled backslash.
        assert_eq!(escape_sequence_for_log(&[0x1b, b'[', b'm']), "\\x1b[m");
        assert_eq!(escape_sequence_for_log(&[0x07]), "\\x07");
        assert_eq!(escape_sequence_for_log(&[0x00, 0x1f]), "\\x00\\x1f");
    }

    #[test]
    fn escape_high_and_c1_bytes_as_hex() {
        // 8-bit CSI introducer (0x9b) and arbitrary high bytes.
        assert_eq!(
            escape_sequence_for_log(&[0x9b, 0xff, 0x80]),
            "\\x9b\\xff\\x80"
        );
    }

    #[test]
    fn escape_non_utf8_is_lossless() {
        // A byte sequence that is NOT valid UTF-8 must round-trip through the
        // escaper without information loss (no U+FFFD).
        let raw = &[b'A', 0xC3, 0x28, b'B'];
        let escaped = escape_sequence_for_log(raw);
        assert_eq!(escaped, "A\\xc3(B");
        assert!(!escaped.contains('\u{fffd}'));
    }

    #[test]
    fn tracer_as_escaped_matches_free_fn() {
        let mut tracer = SequenceTracer::new();
        for &b in &[0x1b, b'[', b'3', b'8', b';', b'2', b'm'] {
            tracer.push(b);
        }
        assert_eq!(tracer.as_escaped(), "\\x1b[38;2m");
        assert_eq!(
            tracer.as_escaped(),
            escape_sequence_for_log(&tracer.to_bytes())
        );
    }

    #[test]
    fn current_trace_escaped_renders_traced_bytes() {
        // Directly exercise the public trait method: it must render the current
        // trace using the same lossless escaping as `escape_sequence_for_log`,
        // including non-printable and non-UTF-8 bytes.
        let mut host = TraceHost {
            tracer: SequenceTracer::new(),
        };
        for &b in &[0x1b, b'[', b'3', b'8', b';', 0xff, b'"'] {
            host.append_trace(b);
        }
        assert_eq!(host.current_trace_escaped(), "\\x1b[38;\\xff\\\"");
        // Empty trace renders as an empty string.
        let empty = TraceHost {
            tracer: SequenceTracer::new(),
        };
        assert_eq!(empty.current_trace_escaped(), "");
    }

    #[test]
    fn tracer_to_bytes_is_lossless() {
        let mut tracer = SequenceTracer::new();
        for &b in &[0x9c, 0xff, b'x'] {
            tracer.push(b);
        }
        assert_eq!(tracer.to_bytes(), vec![0x9c, 0xff, b'x']);
    }

    #[test]
    fn new_tracer_is_empty() {
        let tracer = SequenceTracer::new();
        assert_eq!(tracer.as_str(), "");
    }

    #[test]
    fn default_tracer_is_empty() {
        let tracer = SequenceTracer::default();
        assert_eq!(tracer.as_str(), "");
    }

    #[test]
    fn push_and_as_str_basic() {
        let mut tracer = SequenceTracer::new();
        tracer.push(b'A');
        tracer.push(b'B');
        tracer.push(b'C');
        assert_eq!(tracer.as_str(), "ABC");
    }

    #[test]
    fn clear_resets_tracer() {
        let mut tracer = SequenceTracer::new();
        tracer.push(b'X');
        tracer.clear();
        assert_eq!(tracer.as_str(), "");
    }

    #[test]
    fn as_str_wraps_around_ring_buffer() {
        let mut tracer = SequenceTracer::new();
        // Fill more than the ring buffer capacity (8192 bytes)
        // to exercise the wraparound branch in as_str().
        // We push 8193 bytes: 8192 'A' bytes + 1 'B' byte.
        // After wrap, the buffer contains 8191 'A' + 1 'B' (the oldest 'A' is overwritten).
        for _ in 0..8192 {
            tracer.push(b'A');
        }
        // Now push one more byte to force wraparound
        tracer.push(b'B');
        let s = tracer.as_str();
        // The result is exactly 8192 bytes long (buffer capacity)
        assert_eq!(s.len(), 8192);
        // The last character should be 'B'
        assert!(s.ends_with('B'));
        // The remaining 8191 characters should all be 'A'
        assert!(s.chars().take(8191).all(|c| c == 'A'));
    }

    #[test]
    fn bounded_escape_short_input_matches_unbounded() {
        let raw = b"1337;File=inline=1\x1b";
        assert_eq!(
            escape_sequence_for_log_bounded(raw),
            escape_sequence_for_log(raw)
        );
        assert_eq!(escape_sequence_for_log_bounded(b""), "");
    }

    #[test]
    fn bounded_escape_at_limit_is_not_truncated() {
        let raw = vec![b'a'; LOG_SEQUENCE_MAX_BYTES];
        assert_eq!(escape_sequence_for_log_bounded(&raw).len(), raw.len());
    }

    #[test]
    fn bounded_escape_one_past_limit_omits_one_byte() {
        let mut raw = vec![b'H'; LOG_SEQUENCE_MAX_BYTES / 2];
        raw.push(b'M');
        raw.extend(vec![b'T'; LOG_SEQUENCE_MAX_BYTES / 2]);
        assert_eq!(raw.len(), LOG_SEQUENCE_MAX_BYTES + 1);
        assert_eq!(
            escape_sequence_for_log_bounded(&raw),
            format!(
                "{}...[1 bytes omitted]...{}",
                "H".repeat(LOG_SEQUENCE_MAX_BYTES / 2),
                "T".repeat(LOG_SEQUENCE_MAX_BYTES / 2)
            )
        );
    }

    #[test]
    fn bounded_escape_truncates_to_head_and_tail() {
        let mut raw = vec![b'H'; LOG_SEQUENCE_MAX_BYTES / 2];
        raw.extend(vec![b'M'; 5000]);
        raw.extend(vec![b'T'; LOG_SEQUENCE_MAX_BYTES / 2]);
        let rendered = escape_sequence_for_log_bounded(&raw);
        let omitted = raw.len() - LOG_SEQUENCE_MAX_BYTES;
        assert_eq!(
            rendered,
            format!(
                "{}...[{omitted} bytes omitted]...{}",
                "H".repeat(LOG_SEQUENCE_MAX_BYTES / 2),
                "T".repeat(LOG_SEQUENCE_MAX_BYTES / 2)
            )
        );
        assert!(!rendered.contains('M'));
    }

    #[test]
    fn bounded_lossy_matches_from_utf8_lossy_and_truncates() {
        assert_eq!(lossy_sequence_for_log_bounded(b"ab\xffc"), "ab\u{fffd}c");
        let raw = vec![b'x'; 10_000];
        let rendered = lossy_sequence_for_log_bounded(&raw);
        assert!(rendered.contains("[9744 bytes omitted]"));
        assert!(rendered.len() < 400);
    }

    #[test]
    fn redact_string_replaces_the_sequence_and_keeps_what_came_before() {
        let mut tracer = SequenceTracer::new();
        for &b in b"before\x1b]" {
            tracer.push(b);
        }
        tracer.begin_string(2);
        for &b in b"7501;SECRET" {
            tracer.push(b);
        }
        tracer.redact_string(0, "OSC 7501");
        assert_eq!(tracer.as_str(), "beforeOSC 7501 (13 bytes, redacted)");
    }

    #[test]
    fn redact_string_keeps_the_requested_tail() {
        let mut tracer = SequenceTracer::new();
        for &b in b"\x1b]7501;SECRET\x1b[" {
            tracer.push(b);
        }
        tracer.begin_string(0);
        // Nothing pushed since `begin_string`: only the tail is left.
        tracer.redact_string(2, "X");
        assert_eq!(
            tracer.as_str(),
            "\x1b]7501;SECRETX (0 bytes, redacted)\x1b["
        );

        let mut tracer = SequenceTracer::new();
        for &b in b"\x1b]" {
            tracer.push(b);
        }
        tracer.begin_string(2);
        for &b in b"7501;SECRET\x1b[" {
            tracer.push(b);
        }
        tracer.redact_string(2, "OSC 7501");
        assert_eq!(tracer.as_str(), "OSC 7501 (13 bytes, redacted)\x1b[");
    }

    #[test]
    fn redact_string_past_the_ring_replaces_it_whole() {
        let mut tracer = SequenceTracer::new();
        for &b in b"before" {
            tracer.push(b);
        }
        tracer.begin_string(0);
        for _ in 0..20_000 {
            tracer.push(b'S');
        }
        tracer.redact_string(0, "OSC 7501");
        assert_eq!(tracer.as_str(), "OSC 7501 (20000 bytes, redacted)");
    }

    fn push_all(tracer: &mut SequenceTracer, bytes: &[u8]) {
        for &b in bytes {
            tracer.push(b);
        }
    }

    /// A tracer holding `8192 - back` bytes, so its next write is `back`
    /// bytes before the end of the buffer and anything longer pushed next
    /// crosses the wrap.
    fn full_tracer_wrapping_in(back: usize) -> SequenceTracer {
        let mut tracer = SequenceTracer::new();
        for _ in 0..(8192 - back) {
            tracer.push(b'x');
        }
        tracer
    }

    #[test]
    fn redact_string_spanning_the_wrap_point_is_replaced() {
        // The string starts two bytes before the end of the buffer and
        // continues past it.
        let mut tracer = full_tracer_wrapping_in(4);
        push_all(&mut tracer, b"ab\x1b]");
        tracer.begin_string(2);
        push_all(&mut tracer, b"SECRETSECRET");
        tracer.redact_string(0, "OSC 52");
        let label = "OSC 52 (14 bytes, redacted)";
        let expected = format!("{}ab{label}", "x".repeat(8192 - 2 - label.len()));
        assert_eq!(tracer.as_str(), expected);
        assert!(!tracer.as_str().contains("SECRET"));
    }

    #[test]
    fn redact_string_keeps_a_prefix_that_spans_the_wrap_point() {
        // "ab" sits on either side of the end of the buffer.
        let mut tracer = full_tracer_wrapping_in(1);
        push_all(&mut tracer, b"ab\x1b]");
        tracer.begin_string(2);
        push_all(&mut tracer, b"SECRET");
        tracer.redact_string(0, "OSC 52");
        let label = "OSC 52 (8 bytes, redacted)";
        let bytes = tracer.to_bytes();
        assert_eq!(bytes.len(), 8192);
        assert!(bytes.ends_with(format!("ab{label}").as_bytes()));
        assert!(bytes.starts_with(b"xxxx"));
    }

    #[test]
    fn redact_string_keeps_the_tail_across_the_wrap_point() {
        let mut tracer = full_tracer_wrapping_in(3);
        push_all(&mut tracer, b"\x1b]SECRET\x1b[");
        // Begun at the introducer, ten bytes back.
        tracer.begin_string(10);
        tracer.redact_string(2, "OSC 52");
        assert!(tracer.as_str().ends_with("OSC 52 (8 bytes, redacted)\x1b["));
        assert!(!tracer.as_str().contains("SECRET"));
    }

    #[test]
    fn redact_string_longer_than_the_ring_keeps_one_or_two_tail_bytes() {
        for (keep_tail, tail) in [(1_usize, &b"\x1b"[..]), (2, &b"\x1b["[..])] {
            let mut tracer = SequenceTracer::new();
            push_all(&mut tracer, b"before\x1b]");
            tracer.begin_string(2);
            for _ in 0..20_000 {
                tracer.push(b'S');
            }
            push_all(&mut tracer, tail);
            tracer.redact_string(keep_tail, "X");
            assert_eq!(
                tracer.as_str(),
                format!(
                    "X ({} bytes, redacted){}",
                    20_002,
                    String::from_utf8_lossy(tail)
                )
            );
        }
    }

    #[test]
    fn redact_string_with_a_label_longer_than_the_ring_keeps_its_newest_bytes() {
        let mut tracer = SequenceTracer::new();
        push_all(&mut tracer, b"before\x1b]");
        tracer.begin_string(2);
        push_all(&mut tracer, b"SECRET\x1b[");
        let long = "L".repeat(9000);
        tracer.redact_string(2, &long);
        let text = format!("{long} (8 bytes, redacted)\x1b[");
        assert_eq!(tracer.as_str(), text[text.len() - 8192..]);
    }

    #[test]
    fn redact_string_lowers_an_oversized_keep_tail() {
        let mut tracer = SequenceTracer::new();
        push_all(&mut tracer, b"0123456789\x1b]");
        tracer.begin_string(2);
        tracer.redact_string(100, "X");
        // Only the last eight bytes are kept; the string's length counts the
        // rest.
        assert!(tracer.as_str().ends_with("(0 bytes, redacted)456789\x1b]"));
    }

    #[test]
    fn two_redacted_sequences_in_a_row_stay_consistent() {
        let mut tracer = SequenceTracer::new();
        push_all(&mut tracer, b"\x1b]");
        tracer.begin_string(2);
        push_all(&mut tracer, b"1;S1\x1b]");
        tracer.redact_string(2, "A");
        // The kept `ESC ]` is the introducer of the second sequence.
        tracer.begin_string(2);
        push_all(&mut tracer, b"2;S2");
        tracer.redact_string(0, "B");
        assert_eq!(
            tracer.as_str(),
            "A (6 bytes, redacted)B (6 bytes, redacted)"
        );
    }

    #[test]
    fn push_slice_matches_pushing_each_byte() {
        // Lengths below, at, and past the ring size, from positions before,
        // on, and after the wrap point.
        for start in [0_usize, 1, 8000, 8191, 8192, 8193] {
            for len in [0_usize, 1, 5, 191, 192, 8191, 8192, 8193, 20_000] {
                let bytes: Vec<u8> = (0..len)
                    .map(|i| u8::try_from(i % 251).unwrap_or_default())
                    .collect();
                let mut one_by_one = SequenceTracer::new();
                let mut in_bulk = SequenceTracer::new();
                for _ in 0..start {
                    one_by_one.push(b'.');
                    in_bulk.push(b'.');
                }
                push_all(&mut one_by_one, &bytes);
                in_bulk.push_slice(&bytes);
                assert_eq!(in_bulk, one_by_one, "start {start}, len {len}");
            }
        }
    }

    #[test]
    fn decimal_renders_like_the_integer_display() {
        for value in [0_usize, 1, 9, 10, 99, 100, 7501, 65_535, 20_000, usize::MAX] {
            assert_eq!(super::Decimal(value).to_string(), value.to_string());
        }
    }

    #[test]
    fn drop_last_byte_forgets_the_newest_byte_only() {
        let mut tracer = SequenceTracer::new();
        tracer.drop_last_byte();
        assert_eq!(tracer.as_str(), "");

        push_all(&mut tracer, b"x\x1b[");
        tracer.drop_last_byte();
        assert_eq!(tracer.as_str(), "x\x1b");
        // Fed again, it is there once; positions still line up.
        tracer.push(b'[');
        tracer.begin_string(2);
        tracer.redact_string(0, "OSC");
        assert_eq!(tracer.as_str(), "xOSC (2 bytes, redacted)");
    }

    fn count(tracer: &mut SequenceTracer, bytes: usize) {
        for _ in 0..bytes {
            tracer.count_text();
        }
    }

    #[test]
    fn counted_text_is_a_label_ahead_of_the_next_pushed_byte() {
        let mut tracer = SequenceTracer::new();
        count(&mut tracer, 12);
        tracer.push(0x1b);
        count(&mut tracer, 3);
        tracer.push_slice(b"[m");
        assert_eq!(
            tracer.as_str(),
            "text (12 bytes, redacted)\x1btext (3 bytes, redacted)[m"
        );
    }

    #[test]
    fn rendering_with_counted_text_pending_appends_the_label_without_writing_it() {
        let mut tracer = SequenceTracer::new();
        count(&mut tracer, 2);
        // Nothing in the ring yet.
        assert_eq!(tracer.as_str(), "text (2 bytes, redacted)");
        tracer.push(b'x');
        count(&mut tracer, 5);
        let before = tracer.clone();
        let rendered = "text (2 bytes, redacted)xtext (5 bytes, redacted)";
        assert_eq!(tracer.as_str(), rendered);
        assert_eq!(tracer.to_bytes(), rendered.as_bytes());
        assert_eq!(tracer.as_escaped(), rendered);
        assert_eq!(tracer, before);
        // Counting carries on where it was.
        count(&mut tracer, 1);
        assert!(tracer.as_str().ends_with("xtext (6 bytes, redacted)"));
    }

    #[test]
    fn counted_text_longer_than_the_ring_is_still_one_label() {
        let mut tracer = SequenceTracer::new();
        count(&mut tracer, 20_000);
        tracer.push(0x1b);
        assert_eq!(tracer.as_str(), "text (20000 bytes, redacted)\x1b");
    }

    #[test]
    fn the_text_label_is_written_across_the_wrap_point() {
        let mut tracer = full_tracer_wrapping_in(3);
        count(&mut tracer, 7);
        tracer.push(0x1b);
        let text = tracer.as_str();
        assert_eq!(text.len(), 8192);
        assert!(text.ends_with("xxxtext (7 bytes, redacted)\x1b"));
    }

    /// Every way of writing the label (one digit, two digits, longer) on both
    /// sides of each boundary, clear of the end of the ring and across it.
    #[test]
    fn the_text_label_names_the_exact_length_wherever_it_is_written() {
        for run in [1, 9, 10, 99, 100, 101, 1000] {
            let label = format!("text ({run} bytes, redacted)");
            // How far ahead of the end of the ring the label starts: room to
            // spare, an exact fit, then crossing after all but one byte, part
            // way and after one byte.
            for back in [
                label.len() + 5,
                label.len(),
                label.len() - 1,
                label.len() / 2,
                1,
            ] {
                let mut tracer = full_tracer_wrapping_in(back);
                count(&mut tracer, run);
                let pending = tracer.as_str();
                let expected = format!("{}{label}", "x".repeat(8192 - back));
                assert_eq!(pending, expected, "pending: run {run}, back {back}");

                tracer.push(0x1b);
                let expected = format!("{expected}\x1b");
                let newest = &expected[expected.len().saturating_sub(8192)..];
                assert_eq!(tracer.as_str(), newest, "written: run {run}, back {back}");
            }
        }
    }

    #[test]
    fn a_redacted_string_after_counted_text_keeps_the_text_label() {
        let mut tracer = SequenceTracer::new();
        count(&mut tracer, 4);
        push_all(&mut tracer, b"\x1b]");
        tracer.begin_string(2);
        push_all(&mut tracer, b"SECRET\x07");
        tracer.redact_string(0, "OSC 52");
        assert_eq!(
            tracer.as_str(),
            "text (4 bytes, redacted)OSC 52 (9 bytes, redacted)"
        );
    }

    #[test]
    fn clear_drops_counted_text() {
        let mut tracer = SequenceTracer::new();
        count(&mut tracer, 9);
        tracer.clear();
        assert_eq!(tracer.as_str(), "");
        tracer.push(b'A');
        assert_eq!(tracer.as_str(), "A");
    }
}
