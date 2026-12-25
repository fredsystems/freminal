// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, PrevByte};
use freminal_common::buffer_states::modes::s8c1t::S8c1t;

/// Parser for the two control strings freminal consumes and ignores: Start of
/// String (`ESC X`, C1 `0x98`) and Privacy Message (`ESC ^`, C1 `0x9E`).
///
/// Both introduce a string that ends at ST, and neither has a meaning here, so
/// the body is dropped as it arrives. The parser stores nothing, so there is
/// no size cap to enforce and nothing to overflow: all it remembers is
/// whether the previous byte was ESC, to recognise `ESC \`. xterm
/// (`CASE_SOS`/`CASE_PM`), kitty and Ghostty likewise consume to ST and
/// discard.
///
/// The string ends at `ESC \`, at C1 ST (decided by the top-level parser,
/// which knows whether 8-bit C1 controls are in force), at a bare ESC (which
/// starts a new escape sequence, as in APC) and at CAN or SUB (which cancel
/// it). BEL is an ordinary body byte, not a terminator.
#[derive(Eq, PartialEq, Debug)]
pub struct DiscardStringParser {
    prev: PrevByte,
}

impl Default for DiscardStringParser {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscardStringParser {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            prev: PrevByte::Other,
        }
    }

    /// How many bytes at the start of `bytes` are plain body: bytes the
    /// string takes with no effect but to stay open, so they can be skipped in
    /// one step.
    ///
    /// A run stops before ESC (which may start the terminator), CAN and SUB
    /// (which cancel), and, under S8C1T, before any byte from `0x80` up: one
    /// may be C1 ST (`0x9C`) or part of a UTF-8 character, which only the
    /// top-level parser's tracker can tell apart. Under S7C1T those bytes are
    /// ordinary body. Nothing is a run right after an ESC, because the next
    /// byte decides whether it ends the string.
    #[must_use]
    pub(crate) fn body_run_len(&self, bytes: &[u8], s8c1t: S8c1t) -> usize {
        if matches!(self.prev, PrevByte::Esc) {
            return 0;
        }
        bytes
            .iter()
            .position(|&b| !is_body_byte(b, s8c1t))
            .unwrap_or(bytes.len())
    }

    /// Take one byte of the string. Emits nothing, ever.
    ///
    /// Returns [`ParserOutcome::Finished`] at `ESC \` and at CAN or SUB,
    /// [`ParserOutcome::FinishedAtEsc`] when `b` follows a bare ESC (`b` is
    /// then the second byte of the escape sequence that ESC starts, and is
    /// not consumed here), and [`ParserOutcome::Continue`] otherwise.
    pub const fn discard_string_inner(&mut self, b: u8) -> ParserOutcome {
        // The range test keeps the common (printable) byte to one comparison.
        if b < 0x1b && matches!(b, 0x18 | 0x1a) {
            return ParserOutcome::Finished;
        }
        if matches!(self.prev, PrevByte::Esc) {
            return if b == b'\\' {
                ParserOutcome::Finished
            } else {
                ParserOutcome::FinishedAtEsc
            };
        }
        self.prev = PrevByte::of(b);
        ParserOutcome::Continue
    }
}

/// Whether `b` is plain body (see [`DiscardStringParser::body_run_len`]).
const fn is_body_byte(b: u8, s8c1t: S8c1t) -> bool {
    !matches!(b, 0x18 | 0x1a | 0x1b) && (b < 0x80 || matches!(s8c1t, S8c1t::SevenBit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parser: &mut DiscardStringParser, bytes: &[u8]) -> Vec<String> {
        bytes
            .iter()
            .map(|&b| parser.discard_string_inner(b).to_string())
            .collect()
    }

    #[test]
    fn parser_stores_no_body() {
        // One byte of state: the previous-byte class and nothing that grows.
        assert!(std::mem::size_of::<DiscardStringParser>() <= 1);
    }

    #[test]
    fn body_bytes_continue_and_bel_does_not_end_it() {
        let mut p = DiscardStringParser::new();
        for b in [b'a', 0x07, 0x00, 0xC3, 0xA9, 0x9C, 0x7F] {
            assert_eq!(p.discard_string_inner(b), ParserOutcome::Continue);
        }
    }

    #[test]
    fn esc_backslash_finishes() {
        let mut p = DiscardStringParser::new();
        assert_eq!(p.discard_string_inner(b'x'), ParserOutcome::Continue);
        assert_eq!(p.discard_string_inner(0x1b), ParserOutcome::Continue);
        assert_eq!(p.discard_string_inner(b'\\'), ParserOutcome::Finished);
    }

    #[test]
    fn bare_esc_finishes_at_esc() {
        let mut p = DiscardStringParser::new();
        assert_eq!(p.discard_string_inner(0x1b), ParserOutcome::Continue);
        assert_eq!(p.discard_string_inner(b'['), ParserOutcome::FinishedAtEsc);
    }

    #[test]
    fn can_and_sub_cancel() {
        for cancel in [0x18, 0x1a] {
            let mut p = DiscardStringParser::new();
            assert_eq!(p.discard_string_inner(b'a'), ParserOutcome::Continue);
            assert_eq!(p.discard_string_inner(cancel), ParserOutcome::Finished);
        }
        // A cancel right after ESC still cancels rather than restarting.
        let mut p = DiscardStringParser::new();
        let outcomes = feed(&mut p, &[0x1b, 0x18]);
        assert_eq!(outcomes, ["Continue", "Finished"]);
    }
}
