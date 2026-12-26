// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Presentation state reports for [`TerminalHandler`]: the answers to DECRQPSR
//! (`CSI Ps $ w`).
//!
//! `Ps` 1 is the cursor information report (DECCIR, `DCS 1 $ u ... ST`) and
//! `Ps` 2 the tab stop report (DECTABSR, `DCS 2 $ u ... ST`), as in DEC STD 070
//! §5.13.2 and the VT510 manual. The byte layout of the DECCIR body follows
//! xterm's (`charproc.c`, `CASE_DECRQPSR`).
//!
//! The body of each report is built by small pure functions of the state it
//! reports, so each field and each bit has its own test.

use std::fmt::Write as _;

use freminal_buffer::buffer::WrapState;
use freminal_common::buffer_states::{
    charset::{CharacterSet, CharsetSlot, CharsetState},
    cursor::ReverseVideo,
    fonts::{BlinkState, FontWeight, UnderlineStyle},
    modes::decom::Decom,
    terminal_output::PresentationStateReport,
};

use super::TerminalHandler;

/// The page number DECCIR reports. freminal has one page, and STD 070 has a
/// single-page terminal report page 1.
const PAGE: u8 = 1;

/// The base of every DECCIR flag byte (`Srend`, `Satt`, `Sflag`, `Scss`): bit
/// 7 clear and bit 6 set, so the byte is always a printable character
/// (`@` is no flags set).
const FLAG_BYTE_BASE: u8 = 0x40;

impl TerminalHandler {
    /// Answer a DECRQPSR request with the report it names.
    pub fn handle_presentation_state_report(&self, report: PresentationStateReport) {
        match report {
            PresentationStateReport::CursorInformation => self.report_cursor_information(),
            PresentationStateReport::TabStops => self.report_tab_stops(),
        }
    }

    /// DECCIR: `DCS 1 $ u Pr ; Pc ; Pp ; Srend ; Satt ; Sflag ; Pgl ; Pgr ;
    /// Scss ; Sdesig ST`.
    ///
    /// The row and column are the cursor's absolute screen position, 1-based.
    /// They ignore DECOM and DECLRMM, unlike CPR: the report describes the
    /// state DECSC saves, which is the absolute position (xterm sends the
    /// screen row and column). A cursor holding a pending wrap is on the
    /// column last written, which is the column reported: the line's last
    /// column, which is the right margin, or the screen edge for text written
    /// right of the margin.
    fn report_cursor_information(&self) {
        let position = self.buffer.cursor_screen_pos();
        let format = self.current_format();
        let rendition = rendition_byte(
            format.colors.reverse_video,
            format.attributes.blink(),
            format.attributes.decorations().underline_style(),
            format.attributes.font_weight(),
        );
        let flags = state_flags(
            self.buffer.wrap_state(),
            self.charset.single_shift(),
            self.buffer.is_decom_enabled(),
        );
        let gl = slot_digit(self.charset.gl());
        let gr = slot_digit(self.charset.gr());
        let sizes = character_set_size_byte(self.charset);
        let designators = designator_finals(self.charset);

        let row = position.y + 1;
        let col = position.x + 1;
        let (rendition, flags) = (char::from(rendition), char::from(flags));
        let (attributes, sizes) = (char::from(SELECTIVE_ERASE_NONE), char::from(sizes));
        let (gl, gr) = (char::from(gl), char::from(gr));
        let mut body =
            format!("1$u{row};{col};{PAGE};{rendition};{attributes};{flags};{gl};{gr};{sizes};");
        body.extend(designators.into_iter().map(char::from));
        self.write_dcs_response(&body);
    }

    /// DECTABSR: `DCS 2 $ u` followed by the 1-based column of every tab stop
    /// inside the current width, separated by `/`; no stop at all gives just
    /// `2$u`.
    ///
    /// The list is never truncated: a truncated list restored through DECRSPS
    /// would silently lose stops. It is bounded by the width, and the reply
    /// goes through the same bounded reply queue as every other reply.
    ///
    /// The exact length is worked out before the body is built, so a report
    /// the reply byte budget would drop anyway (and counts as dropped) costs
    /// no allocation.
    fn report_tab_stops(&self) {
        let (stops, width) = (self.buffer.tab_stops(), self.buffer.terminal_width());
        let framing = self.dcs_response().len() + self.st_response().len();
        if self.drop_reply_if_over_budget(framing + tab_stop_report_len(stops, width)) {
            return;
        }
        self.write_dcs_response(&tab_stop_report_body(stops, width));
    }
}

/// `Satt` of DECCIR: the DECSCA selective-erase attribute. freminal has no
/// selective erase and cells carry no protected bit, so it is never set.
const SELECTIVE_ERASE_NONE: u8 = FLAG_BYTE_BASE;

/// `Srend` of DECCIR: the rendition of the characters written next.
///
/// Bit 4 (8) is reverse video, bit 3 (4) blink, bit 2 (2) underline and bit 1
/// (1) bold. Faint is a separate rendition and does not set the bold bit.
/// Bits 5 and 6 are never set: there is no second rendition byte (STD 070 has
/// the extension bit always reset on the VT420, and xterm never sets it), and
/// xterm's report never marks the rendition invisible.
///
/// The underline bit is set for every underline style, since STD 070 means
/// "underline rendition selected". xterm sets it only for plain SGR 4; the
/// styles freminal adds (double, curly, dotted, dashed) have no xterm
/// counterpart to follow.
fn rendition_byte(
    reverse: ReverseVideo,
    blink: BlinkState,
    underline: UnderlineStyle,
    weight: FontWeight,
) -> u8 {
    let mut byte = FLAG_BYTE_BASE;
    if reverse == ReverseVideo::On {
        byte |= 0b1000;
    }
    if matches!(blink, BlinkState::Slow | BlinkState::Fast) {
        byte |= 0b0100;
    }
    if underline != UnderlineStyle::None {
        byte |= 0b0010;
    }
    if weight == FontWeight::Bold {
        byte |= 0b0001;
    }
    byte
}

/// `Sflag` of DECCIR: bit 4 (8) a pending autowrap, bit 3 (4) a pending SS3,
/// bit 2 (2) a pending SS2, bit 1 (1) origin mode (DECOM).
fn state_flags(wrap: WrapState, single_shift: Option<CharsetSlot>, origin: Decom) -> u8 {
    let mut byte = FLAG_BYTE_BASE;
    if wrap == WrapState::Pending {
        byte |= 0b1000;
    }
    byte |= match single_shift {
        Some(CharsetSlot::G3) => 0b0100,
        Some(CharsetSlot::G2) => 0b0010,
        // A single shift is only ever SS2 or SS3.
        Some(CharsetSlot::G0 | CharsetSlot::G1) | None => 0,
    };
    if origin == Decom::OriginMode {
        byte |= 0b0001;
    }
    byte
}

/// The ASCII digit (`0`..=`3`) of the slot GL or GR invokes: `Pgl` and `Pgr`
/// of DECCIR.
const fn slot_digit(slot: CharsetSlot) -> u8 {
    match slot {
        CharsetSlot::G0 => b'0',
        CharsetSlot::G1 => b'1',
        CharsetSlot::G2 => b'2',
        CharsetSlot::G3 => b'3',
    }
}

/// `Scss` of DECCIR: bit n is set when slot Gn holds a 96-character set.
fn character_set_size_byte(charset: CharsetState) -> u8 {
    const SLOTS: [(CharsetSlot, u8); 4] = [
        (CharsetSlot::G0, 0b0001),
        (CharsetSlot::G1, 0b0010),
        (CharsetSlot::G2, 0b0100),
        (CharsetSlot::G3, 0b1000),
    ];
    SLOTS
        .into_iter()
        .filter(|&(slot, _)| holds_96_character_set(charset.set(slot)))
        .fold(FLAG_BYTE_BASE, |byte, (_, bit)| byte | bit)
}

/// Whether `set` is a 96-character set. Every set freminal models (ASCII, the
/// UK national set and DEC Special Graphics) is a 94-character set; the match
/// is exhaustive so a 96-character set added later must be answered here.
const fn holds_96_character_set(set: CharacterSet) -> bool {
    match set {
        CharacterSet::Ascii | CharacterSet::UnitedKingdom | CharacterSet::DecSpecialGraphics => {
            false
        }
    }
}

/// `Sdesig` of DECCIR: the designator final of G0, G1, G2 and G3, in that
/// order with no separator (STD 070 puts the field last because a designator
/// can contain `;`).
fn designator_finals(charset: CharsetState) -> [u8; 4] {
    [
        CharsetSlot::G0,
        CharsetSlot::G1,
        CharsetSlot::G2,
        CharsetSlot::G3,
    ]
    .map(|slot| charset.set(slot).designator_final())
}

/// The length in bytes of [`tab_stop_report_body`], worked out without
/// building it.
fn tab_stop_report_len(stops: &[bool], width: usize) -> usize {
    let mut len = "2$u".len();
    let mut count = 0usize;
    for (column, _) in stops
        .iter()
        .take(width)
        .enumerate()
        .filter(|&(_, &is_stop)| is_stop)
    {
        len += decimal_digits(column + 1);
        count += 1;
    }
    len + count.saturating_sub(1)
}

/// The number of decimal digits of `value`.
const fn decimal_digits(mut value: usize) -> usize {
    let mut digits = 1;
    while value >= 10 {
        value /= 10;
        digits += 1;
    }
    digits
}

/// The DECTABSR body: `2$u`, then the 1-based column of every set stop within
/// `width` joined by `/`.
fn tab_stop_report_body(stops: &[bool], width: usize) -> String {
    let in_width = || stops.iter().take(width).enumerate();
    // Up to five digits and a separator per stop; the capacity is only a hint.
    let count = in_width().filter(|&(_, &is_stop)| is_stop).count();
    let mut body = String::with_capacity(3 + count * 6);
    body.push_str("2$u");
    let mut first = true;
    for (column, _) in in_width().filter(|&(_, &is_stop)| is_stop) {
        if !first {
            body.push('/');
        }
        first = false;
        // Writing into a `String` cannot fail.
        let _ = write!(body, "{}", column + 1);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendition_default_is_at_sign() {
        assert_eq!(
            rendition_byte(
                ReverseVideo::Off,
                BlinkState::None,
                UnderlineStyle::None,
                FontWeight::Normal
            ),
            b'@'
        );
    }

    #[test]
    fn rendition_sets_one_bit_per_attribute() {
        let none = (
            ReverseVideo::Off,
            BlinkState::None,
            UnderlineStyle::None,
            FontWeight::Normal,
        );
        assert_eq!(
            rendition_byte(ReverseVideo::On, none.1, none.2, none.3),
            b'H'
        );
        assert_eq!(
            rendition_byte(none.0, BlinkState::Slow, none.2, none.3),
            b'D'
        );
        assert_eq!(
            rendition_byte(none.0, BlinkState::Fast, none.2, none.3),
            b'D'
        );
        assert_eq!(
            rendition_byte(none.0, none.1, UnderlineStyle::Single, none.3),
            b'B'
        );
        assert_eq!(
            rendition_byte(none.0, none.1, none.2, FontWeight::Bold),
            b'A'
        );
    }

    #[test]
    fn rendition_underline_bit_is_set_for_every_style() {
        for style in [
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ] {
            assert_eq!(
                rendition_byte(
                    ReverseVideo::Off,
                    BlinkState::None,
                    style,
                    FontWeight::Normal
                ),
                b'B',
                "{style:?}"
            );
        }
    }

    #[test]
    fn rendition_combines_bits_and_never_sets_the_high_ones() {
        assert_eq!(
            rendition_byte(
                ReverseVideo::Off,
                BlinkState::None,
                UnderlineStyle::Single,
                FontWeight::Bold
            ),
            b'C'
        );
        assert_eq!(
            rendition_byte(
                ReverseVideo::On,
                BlinkState::Fast,
                UnderlineStyle::Curly,
                FontWeight::Bold
            ),
            b'O'
        );
    }

    #[test]
    fn flags_default_is_at_sign() {
        assert_eq!(
            state_flags(WrapState::Settled, None, Decom::NormalCursor),
            b'@'
        );
    }

    #[test]
    fn flags_set_one_bit_per_state() {
        assert_eq!(
            state_flags(WrapState::Pending, None, Decom::NormalCursor),
            b'H'
        );
        assert_eq!(
            state_flags(
                WrapState::Settled,
                Some(CharsetSlot::G3),
                Decom::NormalCursor
            ),
            b'D'
        );
        assert_eq!(
            state_flags(
                WrapState::Settled,
                Some(CharsetSlot::G2),
                Decom::NormalCursor
            ),
            b'B'
        );
        assert_eq!(
            state_flags(WrapState::Settled, None, Decom::OriginMode),
            b'A'
        );
    }

    #[test]
    fn flags_combine() {
        assert_eq!(
            state_flags(WrapState::Pending, Some(CharsetSlot::G3), Decom::OriginMode),
            b'M'
        );
    }

    #[test]
    fn slot_digits_are_zero_to_three() {
        assert_eq!(slot_digit(CharsetSlot::G0), b'0');
        assert_eq!(slot_digit(CharsetSlot::G1), b'1');
        assert_eq!(slot_digit(CharsetSlot::G2), b'2');
        assert_eq!(slot_digit(CharsetSlot::G3), b'3');
    }

    #[test]
    fn every_modelled_set_is_a_94_character_set() {
        let mut charset = CharsetState::default();
        assert_eq!(character_set_size_byte(charset), b'@');
        charset.designate(CharsetSlot::G1, CharacterSet::DecSpecialGraphics);
        charset.designate(CharsetSlot::G3, CharacterSet::UnitedKingdom);
        assert_eq!(character_set_size_byte(charset), b'@');
    }

    #[test]
    fn designators_follow_slot_order() {
        let mut charset = CharsetState::default();
        assert_eq!(&designator_finals(charset), b"BBBB");
        charset.designate(CharsetSlot::G1, CharacterSet::DecSpecialGraphics);
        charset.designate(CharsetSlot::G2, CharacterSet::UnitedKingdom);
        assert_eq!(&designator_finals(charset), b"B0AB");
        charset.designate(CharsetSlot::G0, CharacterSet::UnitedKingdom);
        charset.designate(CharsetSlot::G3, CharacterSet::DecSpecialGraphics);
        assert_eq!(&designator_finals(charset), b"A0A0");
    }

    #[test]
    fn tab_stop_body_lists_one_based_columns() {
        let mut stops = vec![false; 20];
        stops[8] = true;
        stops[16] = true;
        assert_eq!(tab_stop_report_body(&stops, 20), "2$u9/17");
    }

    #[test]
    fn tab_stop_body_without_stops_is_just_the_prefix() {
        assert_eq!(tab_stop_report_body(&[false; 10], 10), "2$u");
        assert_eq!(tab_stop_report_body(&[], 0), "2$u");
    }

    #[test]
    fn tab_stop_body_reports_first_and_last_columns() {
        let mut stops = vec![false; 12];
        stops[0] = true;
        stops[11] = true;
        assert_eq!(tab_stop_report_body(&stops, 12), "2$u1/12");
    }

    #[test]
    fn tab_stop_body_ignores_stops_beyond_the_width() {
        let mut stops = vec![false; 30];
        stops[4] = true;
        stops[25] = true;
        assert_eq!(tab_stop_report_body(&stops, 10), "2$u5");
    }

    #[test]
    fn tab_stop_length_is_the_length_of_the_body() {
        let all = vec![true; 12_000];
        let sparse: Vec<bool> = (0..300).map(|c| c % 7 == 0).collect();
        let cases: [(&[bool], usize); 6] = [
            (&[], 0),
            (&[false; 10], 10),
            (&sparse, 300),
            (&sparse, 40),
            (&all, 12_000),
            (&all, 9),
        ];
        for (stops, width) in cases {
            assert_eq!(
                tab_stop_report_len(stops, width),
                tab_stop_report_body(stops, width).len(),
                "width {width}"
            );
        }
    }
}
