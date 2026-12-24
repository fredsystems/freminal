// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECRSPS — Restore Presentation State (`DCS Ps $ t D...D ST`) for
//! [`TerminalHandler`].
//!
//! `Ps` 1 restores a cursor information report (DECCIR) and `Ps` 2 a tab stop
//! report (DECTABSR), the inverse of the reports in `presentation_state`
//! (DEC STD 070 §5.13.2, VT510 DECRSPS). A restore is never answered.
//!
//! The field readers follow xterm's (`misc.c`, `restore_DECCIR` and
//! `restore_DECTABSR`). DECCIR fields are applied one at a time, in order, and
//! the first invalid one ends the restore with what was applied so far kept:
//! STD 070 allows a restore to leave the state partially restored.

use freminal_common::{
    buffer_states::{
        charset::{CharacterSet, CharsetSlot},
        fonts::UnderlineStyle,
        modes::decom::Decom,
    },
    sgr::SelectGraphicRendition,
};

use super::TerminalHandler;

/// Reads the `;`-separated fields of a DECCIR restore the way xterm does.
struct FieldReader<'a> {
    rest: &'a [u8],
}

impl<'a> FieldReader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    /// The next byte, or `None` at the end of the data.
    fn take_byte(&mut self) -> Option<u8> {
        let (&byte, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(byte)
    }

    /// A numeric field: ASCII digits up to a `;` (consumed) or the end of the
    /// data, with saturating arithmetic.
    ///
    /// A byte that is neither a digit nor `;` ends the number and discards the
    /// rest of the data, so every later field is missing. No digits at all
    /// make the field invalid.
    fn number(&mut self) -> Option<usize> {
        let mut value: Option<usize> = None;
        while let Some(byte) = self.take_byte() {
            match byte {
                b'0'..=b'9' => {
                    let digit = usize::from(byte - b'0');
                    value = Some(value.unwrap_or(0).saturating_mul(10).saturating_add(digit));
                }
                b';' => return value,
                _ => {
                    self.rest = &[];
                    return value;
                }
            }
        }
        value
    }

    /// A single-character field: one byte, then a `;` (consumed) or the end of
    /// the data. A second byte that is not `;` makes the field invalid.
    fn single(&mut self) -> Option<u8> {
        let byte = self.take_byte()?;
        match self.rest.first() {
            None => Some(byte),
            Some(b';') => {
                self.rest = &self.rest[1..];
                Some(byte)
            }
            Some(_) => None,
        }
    }

    /// The `Scss` field: one byte and a following `;` if present, whatever
    /// they are. xterm never rejects it.
    fn skip_single(&mut self) {
        if self.take_byte().is_some() && self.rest.first() == Some(&b';') {
            self.rest = &self.rest[1..];
        }
    }
}

/// The slot a `Pgl` or `Pgr` digit names.
const fn slot_from_digit(digit: u8) -> Option<CharsetSlot> {
    match digit {
        b'0' => Some(CharsetSlot::G0),
        b'1' => Some(CharsetSlot::G1),
        b'2' => Some(CharsetSlot::G2),
        b'3' => Some(CharsetSlot::G3),
        _ => None,
    }
}

/// The 0-based columns a DECTABSR restore sets, in order.
///
/// Digits accumulate (saturating) and `/` ends a number. Any other byte stops
/// the scan, and the number read so far is still applied, as xterm applies the
/// pending number after its loop whichever way it ended. A column is used only
/// when it is within 1 to `width`; empty numbers set nothing.
///
/// xterm refuses column 1 and every column past 1024 because of its own table
/// bounds. freminal accepts every column of the width, so that its own report
/// (which lists column 1 after an HTS there) restores to the same stops.
fn tab_columns(data: &[u8], width: usize) -> Vec<usize> {
    let mut columns = Vec::new();
    let mut number: usize = 0;
    let push = |number: usize, columns: &mut Vec<usize>| {
        if (1..=width).contains(&number) {
            columns.push(number - 1);
        }
    };
    for &byte in data {
        match byte {
            b'0'..=b'9' => {
                number = number
                    .saturating_mul(10)
                    .saturating_add(usize::from(byte - b'0'));
            }
            b'/' => {
                push(number, &mut columns);
                number = 0;
            }
            _ => break,
        }
    }
    push(number, &mut columns);
    columns
}

impl TerminalHandler {
    /// Restore a cursor information report (`DCS 1 $ t ... ST`); `data` is
    /// everything after the `1$t`.
    pub(super) fn restore_cursor_information(&mut self, data: &[u8]) {
        tracing::debug!("DECRSPS cursor information restore ({} bytes)", data.len());
        let (width, height) = self.win_size();
        let mut fields = FieldReader::new(data);

        let Some(row) = fields.number().filter(|row| (1..=height).contains(row)) else {
            tracing::debug!("DECRSPS stopped at the row");
            return;
        };
        let column = self.buffer.cursor_screen_pos().x;
        self.buffer.set_cursor_screen_pos_absolute(column, row - 1);

        let Some(column) = fields
            .number()
            .filter(|column| (1..=width).contains(column))
        else {
            tracing::debug!("DECRSPS stopped at the column");
            return;
        };
        let row = self.buffer.cursor_screen_pos().y;
        self.buffer.set_cursor_screen_pos_absolute(column - 1, row);

        if fields.number() != Some(1) {
            tracing::debug!("DECRSPS stopped at the page");
            return;
        }

        let Some(rendition) = fields.single().filter(|b| b & 0x50 != 0) else {
            tracing::debug!("DECRSPS stopped at the rendition");
            return;
        };
        self.restore_rendition(rendition);

        // The selective-erase attribute is checked and dropped: cells carry no
        // protected state to set.
        if fields.single().is_none_or(|b| b & 0xFE != 0x40) {
            tracing::debug!("DECRSPS stopped at the attributes");
            return;
        }

        let Some(flags) = fields.single().filter(|b| b & 0xF0 == 0x40) else {
            tracing::debug!("DECRSPS stopped at the flags");
            return;
        };
        self.restore_flags(flags);

        let Some(gl) = fields.single().and_then(slot_from_digit) else {
            tracing::debug!("DECRSPS stopped at GL");
            return;
        };
        self.charset.invoke_gl(gl);

        let Some(gr) = fields.single().and_then(slot_from_digit) else {
            tracing::debug!("DECRSPS stopped at GR");
            return;
        };
        self.charset.invoke_gr(gr);

        fields.skip_single();

        self.restore_designators(&mut fields);
    }

    /// Restore a tab stop report: every stop is cleared, then the listed
    /// columns are set.
    pub(super) fn restore_tab_stops(&mut self, data: &[u8]) {
        tracing::debug!("DECRSPS tab stop restore ({} bytes)", data.len());
        let width = self.buffer.terminal_width();
        self.buffer.clear_all_tab_stops();
        for column in tab_columns(data, width) {
            self.buffer.set_tab_stop_at_column(column);
        }
    }

    /// Apply a valid `Srend` byte to the pen the way the matching SGR codes
    /// do, leaving every other attribute alone.
    ///
    /// Blink, underline and bold are set or cleared by their bit; a restored
    /// underline is a single one. Concealment is only ever added: xterm ORs
    /// the invisible bit in and never clears it.
    fn restore_rendition(&mut self, byte: u8) {
        let reverse = if byte & 0b1000 != 0 {
            SelectGraphicRendition::ReverseVideo
        } else {
            SelectGraphicRendition::ResetReverseVideo
        };
        let blink = if byte & 0b0100 != 0 {
            SelectGraphicRendition::SlowBlink
        } else {
            SelectGraphicRendition::NotBlinking
        };
        let underline = SelectGraphicRendition::UnderlineWithStyle(if byte & 0b0010 != 0 {
            UnderlineStyle::Single
        } else {
            UnderlineStyle::None
        });
        let bold = if byte & 0b0001 != 0 {
            SelectGraphicRendition::Bold
        } else {
            SelectGraphicRendition::ResetBold
        };
        for sgr in [reverse, blink, underline, bold] {
            self.handle_sgr(&sgr);
        }
        if byte & 0x10 != 0 {
            self.handle_sgr(&SelectGraphicRendition::Conceal);
        }
    }

    /// Apply a valid `Sflag` byte: the pending single shift, origin mode (set
    /// without homing the cursor) and the pending wrap.
    ///
    /// A pending wrap is applied only when the cursor is on the column where a
    /// print leaves one. xterm accepts it on any column, but the buffer only
    /// ever holds a pending wrap there, and a crafted restore must not build a
    /// state its invariants exclude. It is applied last, after the position and
    /// origin mode, because placing the cursor settles it.
    fn restore_flags(&mut self, byte: u8) {
        if byte & 0b0100 != 0 {
            self.charset.set_single_shift(CharsetSlot::G3);
        } else if byte & 0b0010 != 0 {
            self.charset.set_single_shift(CharsetSlot::G2);
        } else {
            self.charset.clear_single_shift();
        }
        let origin = if byte & 0b0001 != 0 {
            Decom::OriginMode
        } else {
            Decom::NormalCursor
        };
        self.buffer.set_decom_without_homing(origin);
        if byte & 0b1000 != 0 {
            self.buffer.set_pending_wrap_at_wrap_column();
        }
    }

    /// Apply `Sdesig`: the designator of G0 to G3 in order, with no separator.
    ///
    /// A designator with an intermediate (`%`, `&` or `"`) has a final byte
    /// after it, and freminal has no such set, so the slot becomes ASCII, as
    /// does a final it does not model (xterm designates ASCII for an unknown
    /// set in a restore). The data ending before a slot ends the restore.
    fn restore_designators(&mut self, fields: &mut FieldReader<'_>) {
        for slot in [
            CharsetSlot::G0,
            CharsetSlot::G1,
            CharsetSlot::G2,
            CharsetSlot::G3,
        ] {
            let Some(byte) = fields.take_byte() else {
                tracing::debug!("DECRSPS stopped at the designators");
                return;
            };
            let set = if matches!(byte, b'%' | b'&' | b'"') {
                if fields.take_byte().is_none() {
                    tracing::debug!("DECRSPS stopped at a designator final");
                    return;
                }
                CharacterSet::Ascii
            } else {
                CharacterSet::from_designator_final(byte).unwrap_or(CharacterSet::Ascii)
            };
            self.charset.designate(slot, set);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_reads_digits_up_to_a_semicolon() {
        let mut f = FieldReader::new(b"12;7");
        assert_eq!(f.number(), Some(12));
        assert_eq!(f.number(), Some(7));
        assert_eq!(f.number(), None);
    }

    #[test]
    fn number_without_digits_is_invalid() {
        assert_eq!(FieldReader::new(b"").number(), None);
        assert_eq!(FieldReader::new(b";1").number(), None);
        assert_eq!(FieldReader::new(b"x1").number(), None);
    }

    #[test]
    fn number_stops_at_a_foreign_byte_and_discards_the_rest() {
        let mut f = FieldReader::new(b"12x;5;6");
        assert_eq!(f.number(), Some(12));
        assert_eq!(f.number(), None);
    }

    #[test]
    fn number_saturates() {
        let mut f = FieldReader::new(b"99999999999999999999999999999;1");
        assert_eq!(f.number(), Some(usize::MAX));
        assert_eq!(f.number(), Some(1));
    }

    #[test]
    fn single_takes_one_byte_then_a_semicolon_or_the_end() {
        let mut f = FieldReader::new(b"A;B");
        assert_eq!(f.single(), Some(b'A'));
        assert_eq!(f.single(), Some(b'B'));
        assert_eq!(f.single(), None);
    }

    #[test]
    fn single_rejects_a_second_byte() {
        assert_eq!(FieldReader::new(b"AB;").single(), None);
        assert_eq!(FieldReader::new(b"").single(), None);
    }

    #[test]
    fn skip_single_consumes_one_byte_and_its_separator() {
        let mut f = FieldReader::new(b"@;BBBB");
        f.skip_single();
        assert_eq!(f.take_byte(), Some(b'B'));
        let mut f = FieldReader::new(b"@@BBBB");
        f.skip_single();
        assert_eq!(f.take_byte(), Some(b'@'));
    }

    #[test]
    fn slot_digits() {
        assert_eq!(slot_from_digit(b'0'), Some(CharsetSlot::G0));
        assert_eq!(slot_from_digit(b'3'), Some(CharsetSlot::G3));
        assert_eq!(slot_from_digit(b'4'), None);
        assert_eq!(slot_from_digit(b'A'), None);
    }

    #[test]
    fn tab_columns_are_zero_based() {
        assert_eq!(tab_columns(b"9/17", 80), vec![8, 16]);
        assert_eq!(tab_columns(b"1/80", 80), vec![0, 79]);
    }

    #[test]
    fn tab_columns_apply_the_number_at_an_invalid_byte_but_stop() {
        assert_eq!(tab_columns(b"9/17x25", 80), vec![8, 16]);
    }

    #[test]
    fn tab_columns_ignore_empty_zero_and_out_of_range_numbers() {
        assert_eq!(tab_columns(b"", 80), Vec::<usize>::new());
        assert_eq!(tab_columns(b"/9//17/", 80), vec![8, 16]);
        assert_eq!(tab_columns(b"0/81/5", 80), vec![4]);
        assert_eq!(tab_columns(b"99999999999999999999999999999/3", 80), vec![2]);
    }
}
