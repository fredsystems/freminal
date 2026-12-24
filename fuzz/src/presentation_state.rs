//! The presentation-state report oracles of `terminal_state`: what must hold of
//! every cursor information report (DECCIR) and every tab stop report
//! (DECTABSR) the emulator writes back.
//!
//! A DECCIR is `DCS 1 $ u Pr ; Pc ; 1 ; R ; @ ; F ; g ; h ; @ ; D D D D ST`:
//! row, column, page, rendition, attributes, flags, the two locked-shift sets,
//! the character-set size, and one designator final per graphic set. A
//! DECTABSR is `DCS 2 $ u c / c / ... ST`: the tab columns, ascending. Neither
//! restore (DECRSPS) nor a state-table request (DECRQTSR) ever produces a
//! reply, so no oracle is needed for them beyond the framing check every reply
//! already passes.
//!
//! Both checks read the reply only, never emulator state, so they cannot agree
//! with the emulator by construction. The row and column are checked to be
//! positive decimal numbers without a leading zero but not against the grid:
//! DECCOLM can change the width inside a chunk, so the size the harness knows
//! after the chunk is not always the size the report was built at.

use crate::reply_body;

/// The rule a presentation-state report broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationViolation {
    /// A DECCIR does not have ten `;`-separated fields.
    FieldCount,
    /// The row or column is empty, zero, has a leading zero or is not decimal.
    Position,
    /// The page is not `1`.
    Page,
    /// The rendition byte is outside `0x40..=0x4F`.
    Rendition,
    /// The attribute byte is not `@`.
    Attributes,
    /// The flag byte is outside `0x40..=0x4F`.
    Flags,
    /// A locked-shift field is not one digit in `0..=3`.
    LockedShift,
    /// The character-set size field is not `@`.
    CharsetSize,
    /// The designators are not four finals from `B`, `A`, `0`.
    Designators,
    /// A tab column is empty, zero, has a leading zero or is not decimal.
    TabColumn,
    /// The tab columns do not strictly increase.
    TabOrder,
}

/// The body of a DCS reply that starts with `kind`, if `reply` is one.
fn dcs_body<'a>(reply: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    let is_dcs = reply.starts_with(b"\x1bP") || reply.starts_with(&[0x90]);
    if !is_dcs {
        return None;
    }
    let (_, body) = reply_body(reply).ok()?;
    body.strip_prefix(kind)
}

/// Whether a reply is a cursor information report (`DCS 1 $ u`, 7- or 8-bit).
#[must_use]
pub fn is_cursor_information_report(reply: &[u8]) -> bool {
    dcs_body(reply, b"1$u").is_some()
}

/// Whether a reply is a tab stop report (`DCS 2 $ u`, 7- or 8-bit).
#[must_use]
pub fn is_tab_stop_report(reply: &[u8]) -> bool {
    dcs_body(reply, b"2$u").is_some()
}

/// A positive decimal number written without a leading zero.
fn positive_decimal(field: &[u8]) -> bool {
    matches!(field.first(), Some(b'1'..=b'9')) && field.iter().all(u8::is_ascii_digit)
}

/// One byte from `range`.
fn one_byte_in(field: &[u8], range: std::ops::RangeInclusive<u8>) -> bool {
    matches!(field, [byte] if range.contains(byte))
}

/// Check one cursor information report from the reply alone.
///
/// # Errors
///
/// The first rule broken, as a [`PresentationViolation`]. A reply that is not
/// a cursor information report at all is a `FieldCount` violation.
pub fn check_cursor_information_report(reply: &[u8]) -> Result<(), PresentationViolation> {
    let body = dcs_body(reply, b"1$u").ok_or(PresentationViolation::FieldCount)?;
    let fields: Vec<&[u8]> = body.split(|&byte| byte == b';').collect();
    let [
        row,
        column,
        page,
        rendition,
        attributes,
        flags,
        gl,
        gr,
        size,
        designators,
    ] = fields.as_slice()
    else {
        return Err(PresentationViolation::FieldCount);
    };
    if !positive_decimal(row) || !positive_decimal(column) {
        return Err(PresentationViolation::Position);
    }
    if *page != b"1" {
        return Err(PresentationViolation::Page);
    }
    if !one_byte_in(rendition, 0x40..=0x4F) {
        return Err(PresentationViolation::Rendition);
    }
    if *attributes != b"@" {
        return Err(PresentationViolation::Attributes);
    }
    if !one_byte_in(flags, 0x40..=0x4F) {
        return Err(PresentationViolation::Flags);
    }
    if !one_byte_in(gl, b'0'..=b'3') || !one_byte_in(gr, b'0'..=b'3') {
        return Err(PresentationViolation::LockedShift);
    }
    if *size != b"@" {
        return Err(PresentationViolation::CharsetSize);
    }
    if designators.len() != 4 || !designators.iter().all(|byte| b"BA0".contains(byte)) {
        return Err(PresentationViolation::Designators);
    }
    Ok(())
}

/// Check one tab stop report from the reply alone: empty, or strictly
/// increasing positive decimal columns separated by single `/`.
///
/// # Errors
///
/// The first rule broken, as a [`PresentationViolation`]. A reply that is not
/// a tab stop report at all is a `TabColumn` violation.
pub fn check_tab_stop_report(reply: &[u8]) -> Result<(), PresentationViolation> {
    let body = dcs_body(reply, b"2$u").ok_or(PresentationViolation::TabColumn)?;
    if body.is_empty() {
        return Ok(());
    }
    let mut previous = 0usize;
    for field in body.split(|&byte| byte == b'/') {
        if !positive_decimal(field) {
            return Err(PresentationViolation::TabColumn);
        }
        let column: usize = std::str::from_utf8(field)
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or(PresentationViolation::TabColumn)?;
        if column <= previous {
            return Err(PresentationViolation::TabOrder);
        }
        previous = column;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cir(body: &str) -> Vec<u8> {
        format!("\x1bP1$u{body}\x1b\\").into_bytes()
    }

    fn tabs(body: &str) -> Vec<u8> {
        format!("\x1bP2$u{body}\x1b\\").into_bytes()
    }

    #[test]
    fn good_cursor_reports_pass_in_both_framings() {
        let good = [
            "1;1;1;@;@;@;0;2;@;BBBB",
            "24;80;1;K;@;K;3;3;@;0AB0",
            "132;300;1;O;@;O;1;2;@;AAAA",
        ];
        for body in good {
            assert_eq!(
                check_cursor_information_report(&cir(body)),
                Ok(()),
                "{body}"
            );
            let mut raw = vec![0x90];
            raw.extend_from_slice(b"1$u");
            raw.extend_from_slice(body.as_bytes());
            raw.push(0x9c);
            assert!(is_cursor_information_report(&raw));
            assert_eq!(check_cursor_information_report(&raw), Ok(()), "{body}");
        }
    }

    #[test]
    fn bad_cursor_reports_name_the_rule() {
        let cases = [
            ("1;1;1;@;@;@;0;2;@;BBB", PresentationViolation::Designators),
            (
                "1;1;1;@;@;@;0;2;@;BBBBB",
                PresentationViolation::Designators,
            ),
            ("1;1;1;@;@;@;0;2;@;BBBC", PresentationViolation::Designators),
            ("1;1;2;@;@;@;0;2;@;BBBB", PresentationViolation::Page),
            ("1;1;1;P;@;@;0;2;@;BBBB", PresentationViolation::Rendition),
            ("1;1;1;?;@;@;0;2;@;BBBB", PresentationViolation::Rendition),
            ("1;1;1;@;A;@;0;2;@;BBBB", PresentationViolation::Attributes),
            ("1;1;1;@;@;P;0;2;@;BBBB", PresentationViolation::Flags),
            ("1;1;1;@;@;@;4;2;@;BBBB", PresentationViolation::LockedShift),
            ("1;1;1;@;@;@;0;;@;BBBB", PresentationViolation::LockedShift),
            ("1;1;1;@;@;@;0;2;A;BBBB", PresentationViolation::CharsetSize),
            ("01;1;1;@;@;@;0;2;@;BBBB", PresentationViolation::Position),
            ("1;0;1;@;@;@;0;2;@;BBBB", PresentationViolation::Position),
            (";1;1;@;@;@;0;2;@;BBBB", PresentationViolation::Position),
            ("1;1;1;@;@;@;0;2;@", PresentationViolation::FieldCount),
            ("1;1;1;@;@;@;0;2;@;BBBB;", PresentationViolation::FieldCount),
        ];
        for (body, violation) in cases {
            assert_eq!(
                check_cursor_information_report(&cir(body)),
                Err(violation),
                "{body}"
            );
        }
    }

    #[test]
    fn good_tab_reports_pass() {
        for body in ["", "1", "9/17/25", "1/2/3", "9/1000"] {
            assert!(is_tab_stop_report(&tabs(body)));
            assert_eq!(check_tab_stop_report(&tabs(body)), Ok(()), "{body}");
        }
        assert_eq!(check_tab_stop_report(b"\x902$u9/17\x9c"), Ok(()));
    }

    #[test]
    fn bad_tab_reports_name_the_rule() {
        let cases = [
            ("17/9", PresentationViolation::TabOrder),
            ("9/9", PresentationViolation::TabOrder),
            ("09", PresentationViolation::TabColumn),
            ("0", PresentationViolation::TabColumn),
            ("9//17", PresentationViolation::TabColumn),
            ("/9", PresentationViolation::TabColumn),
            ("9/", PresentationViolation::TabColumn),
            ("9/x", PresentationViolation::TabColumn),
            ("9/17 ", PresentationViolation::TabColumn),
        ];
        for (body, violation) in cases {
            assert_eq!(check_tab_stop_report(&tabs(body)), Err(violation), "{body}");
        }
    }

    #[test]
    fn other_replies_are_not_presentation_reports() {
        for reply in [
            &b"\x1b[0n"[..],
            b"\x1bP1$r0m\x1b\\",
            b"\x1bP>|freminal\x1b\\",
            b"",
        ] {
            assert!(!is_cursor_information_report(reply), "{reply:?}");
            assert!(!is_tab_stop_report(reply), "{reply:?}");
        }
    }
}
