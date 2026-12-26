//! The presentation-state report oracles of `terminal_state`: what must hold of
//! every cursor information report (DECCIR) and every tab stop report
//! (DECTABSR) the emulator writes back.
//!
//! A DECCIR is `DCS 1 $ u Pr ; Pc ; 1 ; R ; @ ; F ; g ; h ; @ ; D D D D ST`:
//! row, column, page, rendition, attributes, flags, the slots invoked into GL
//! and GR, the character-set size, and one designator final per graphic set. A
//! DECTABSR is `DCS 2 $ u c / c / ... ST`: the tab columns, ascending. Neither
//! restore (DECRSPS) nor a terminal state report request (DECRQTSR) ever
//! produces a reply; [`check_restore_silent`] asserts that for the restore.
//!
//! [`check_round_trip`] is the oracle for the restore itself: a report fed
//! back as a DECRSPS must leave the state it reported, so asking again gives
//! the same report. [`check_report_present`] says when a report that did not
//! come back is a failure and when it is legitimately absent.
//!
//! Both checks read the reply only, never emulator state, so they cannot agree
//! with the emulator by construction. The row and column are checked to be
//! positive decimal numbers without a leading zero but not against the grid:
//! DECCOLM can change the width inside a chunk, so the size the harness knows
//! after the chunk is not always the size the report was built at. They are
//! checked against a fixed cap instead: the widest row the buffer can hold,
//! which bounds a column exactly and serves as a generous cap for a row.

use freminal_buffer::compact_row::MAX_COMPACT_ROW_WIDTH;
use freminal_common::buffer_states::modes::decanm::Decanm;

use crate::reply_body;

/// The largest row, column or tab column a report may carry: the widest row
/// the buffer can hold. It bounds a column exactly; for a row it is only a
/// generous sanity cap.
const POSITION_CAP: usize = MAX_COMPACT_ROW_WIDTH;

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

/// A positive decimal number written without a leading zero, and no larger
/// than [`POSITION_CAP`].
fn capped_position(field: &[u8]) -> bool {
    matches!(field.first(), Some(b'1'..=b'9'))
        && field.iter().all(u8::is_ascii_digit)
        && decimal_value(field).is_some_and(|value| value <= POSITION_CAP)
}

/// The value of a run of decimal digits, `None` on overflow.
fn decimal_value(field: &[u8]) -> Option<usize> {
    std::str::from_utf8(field).ok()?.parse().ok()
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
    if !capped_position(row) || !capped_position(column) {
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
        if !capped_position(field) {
            return Err(PresentationViolation::TabColumn);
        }
        let column = decimal_value(field).ok_or(PresentationViolation::TabColumn)?;
        if column <= previous {
            return Err(PresentationViolation::TabOrder);
        }
        previous = column;
    }
    Ok(())
}

/// Which report a round trip covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    /// DECCIR, `DCS 1 $ u`; restored by `DCS 1 $ t`.
    CursorInformation,
    /// DECTABSR, `DCS 2 $ u`; restored by `DCS 2 $ t`.
    TabStops,
}

impl ReportKind {
    /// The selective parameter, as the digit of both the report and the
    /// restore.
    const fn digit(self) -> char {
        match self {
            Self::CursorInformation => '1',
            Self::TabStops => '2',
        }
    }

    /// The request that asks for this report (DECRQPSR).
    #[must_use]
    pub const fn request(self) -> &'static [u8] {
        match self {
            Self::CursorInformation => b"\x1b[1$w",
            Self::TabStops => b"\x1b[2$w",
        }
    }

    /// Whether `reply` is a report of this kind.
    #[must_use]
    pub fn is_report(self, reply: &[u8]) -> bool {
        match self {
            Self::CursorInformation => is_cursor_information_report(reply),
            Self::TabStops => is_tab_stop_report(reply),
        }
    }

    /// The data of a report of this kind: everything after `1$u` or `2$u`.
    fn data(self, reply: &[u8]) -> Option<&[u8]> {
        let kind: &[u8] = match self {
            Self::CursorInformation => b"1$u",
            Self::TabStops => b"2$u",
        };
        dcs_body(reply, kind)
    }

    /// The 7-bit DECRSPS that restores the report `reply`, or `None` when
    /// `reply` is not a report of this kind.
    #[must_use]
    pub fn restore_request(self, reply: &[u8]) -> Option<Vec<u8>> {
        let data = self.data(reply)?;
        let mut request = format!("\x1bP{}$t", self.digit()).into_bytes();
        request.extend_from_slice(data);
        request.extend_from_slice(b"\x1b\\");
        Some(request)
    }
}

/// The report taken after a restore differs from the one it restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundTripViolation {
    /// One of the two replies is not a report of the kind.
    NotAReport,
    /// The data of the two reports differ.
    Differ {
        /// The data of the report that was restored.
        before: Vec<u8>,
        /// The data of the report taken afterwards.
        after: Vec<u8>,
    },
}

/// Check that restoring `before` left the state it reported: the report taken
/// afterwards (`after`) carries the same data.
///
/// # Errors
///
/// [`RoundTripViolation::NotAReport`] when either reply is not a report of
/// `kind`, [`RoundTripViolation::Differ`] when their data differ.
pub fn check_round_trip(
    kind: ReportKind,
    before: &[u8],
    after: &[u8],
) -> Result<(), RoundTripViolation> {
    let (Some(first), Some(second)) = (kind.data(before), kind.data(after)) else {
        return Err(RoundTripViolation::NotAReport);
    };
    if first == second {
        Ok(())
    } else {
        Err(RoundTripViolation::Differ {
            before: first.to_vec(),
            after: second.to_vec(),
        })
    }
}

/// A request for a report got no report, and nothing explains it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingReportViolation {
    /// No report came back, no reply was counted as dropped, and the terminal
    /// was in ANSI mode, where `ESC [` opens a CSI.
    Unexplained,
}

/// Decide whether the absence of a report is a failure.
///
/// A request is answered while its own bytes are processed, so a report that
/// is missing has one of two legitimate causes: the reply was dropped (the
/// byte budget or a full queue, which bumps the dropped-reply counter, here
/// `dropped_after > dropped_before`), or the terminal was in VT52 mode, where
/// `ESC [` is not a CSI introducer. Anything else is a request that was
/// swallowed or never answered.
///
/// # Errors
///
/// [`MissingReportViolation::Unexplained`] when `report` is `None` with
/// neither cause.
pub fn check_report_present(
    report: Option<&[u8]>,
    dropped_before: u64,
    dropped_after: u64,
    mode: Decanm,
) -> Result<(), MissingReportViolation> {
    if report.is_some() || dropped_after > dropped_before || mode == Decanm::Vt52 {
        Ok(())
    } else {
        Err(MissingReportViolation::Unexplained)
    }
}

/// A restore (DECRSPS) produced output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreNoise {
    /// The restore wrote these bytes back to the application.
    Reply(Vec<u8>),
    /// The restore pushed this many window commands for the GUI.
    WindowCommands(usize),
}

/// Check that a restore wrote nothing back and asked the GUI for nothing.
///
/// `replies` is everything written after the restore bytes were fed and
/// before anything else was. In the harness nothing else can release a reply
/// there: a paced stream is only released by an explicit pump, which the
/// harness never calls, and file transfer is refused, so no held output
/// resumes.
///
/// # Errors
///
/// The first stray reply, else the window commands.
pub fn check_restore_silent(
    replies: &[Vec<u8>],
    window_commands: usize,
) -> Result<(), RestoreNoise> {
    if let Some(reply) = replies.first() {
        return Err(RestoreNoise::Reply(reply.clone()));
    }
    if window_commands > 0 {
        return Err(RestoreNoise::WindowCommands(window_commands));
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

    #[test]
    fn positions_and_columns_above_the_widest_row_are_rejected() {
        let widest = MAX_COMPACT_ROW_WIDTH;
        assert_eq!(
            check_cursor_information_report(&cir(&format!("{widest};{widest};1;@;@;@;0;2;@;BBBB"))),
            Ok(())
        );
        for body in [
            format!("{};1;1;@;@;@;0;2;@;BBBB", widest + 1),
            format!("1;{};1;@;@;@;0;2;@;BBBB", widest + 1),
            format!("1;{};1;@;@;@;0;2;@;BBBB", "9".repeat(40)),
        ] {
            assert_eq!(
                check_cursor_information_report(&cir(&body)),
                Err(PresentationViolation::Position),
                "{body}"
            );
        }
        assert_eq!(check_tab_stop_report(&tabs(&widest.to_string())), Ok(()));
        for body in [(widest + 1).to_string(), "9".repeat(40)] {
            assert_eq!(
                check_tab_stop_report(&tabs(&body)),
                Err(PresentationViolation::TabColumn),
                "{body}"
            );
        }
    }

    #[test]
    fn a_restore_request_carries_the_report_data_in_the_7bit_form() {
        let report = cir("3;4;1;@;@;@;0;2;@;BBBB");
        assert_eq!(
            ReportKind::CursorInformation.restore_request(&report),
            Some(b"\x1bP1$t3;4;1;@;@;@;0;2;@;BBBB\x1b\\".to_vec())
        );
        assert_eq!(
            ReportKind::TabStops.restore_request(b"\x902$u9/17\x9c"),
            Some(b"\x1bP2$t9/17\x1b\\".to_vec())
        );
        assert_eq!(ReportKind::TabStops.restore_request(&report), None);
        assert_eq!(
            ReportKind::TabStops.restore_request(&tabs("")),
            Some(b"\x1bP2$t\x1b\\".to_vec())
        );
    }

    #[test]
    fn a_round_trip_that_changes_the_report_is_caught() {
        let one = cir("3;4;1;@;@;@;0;2;@;BBBB");
        let same_in_8bit = b"\x901$u3;4;1;@;@;@;0;2;@;BBBB\x9c".to_vec();
        assert_eq!(
            check_round_trip(ReportKind::CursorInformation, &one, &same_in_8bit),
            Ok(())
        );
        let other = cir("3;5;1;@;@;@;0;2;@;BBBB");
        assert_eq!(
            check_round_trip(ReportKind::CursorInformation, &one, &other),
            Err(RoundTripViolation::Differ {
                before: b"3;4;1;@;@;@;0;2;@;BBBB".to_vec(),
                after: b"3;5;1;@;@;@;0;2;@;BBBB".to_vec(),
            })
        );
        assert_eq!(
            check_round_trip(ReportKind::TabStops, &tabs("9/17"), &tabs("9/17/25")),
            Err(RoundTripViolation::Differ {
                before: b"9/17".to_vec(),
                after: b"9/17/25".to_vec(),
            })
        );
        assert_eq!(
            check_round_trip(ReportKind::TabStops, &tabs("9/17"), &tabs("9/17")),
            Ok(())
        );
        assert_eq!(
            check_round_trip(ReportKind::TabStops, &one, &tabs("9")),
            Err(RoundTripViolation::NotAReport)
        );
        assert_eq!(
            check_round_trip(ReportKind::TabStops, &tabs("9"), b""),
            Err(RoundTripViolation::NotAReport)
        );
    }

    #[test]
    fn a_missing_report_needs_a_drop_or_vt52() {
        let report = cir("1;1;1;@;@;@;0;2;@;BBBB");
        assert_eq!(
            check_report_present(None, 3, 3, Decanm::Ansi),
            Err(MissingReportViolation::Unexplained)
        );
        assert_eq!(check_report_present(None, 3, 4, Decanm::Ansi), Ok(()));
        assert_eq!(check_report_present(None, 3, 3, Decanm::Vt52), Ok(()));
        assert_eq!(
            check_report_present(Some(&report), 3, 3, Decanm::Ansi),
            Ok(())
        );
    }

    #[test]
    fn a_restore_that_writes_or_asks_the_gui_is_caught() {
        assert_eq!(check_restore_silent(&[], 0), Ok(()));
        assert_eq!(
            check_restore_silent(&[b"\x1b[0n".to_vec()], 0),
            Err(RestoreNoise::Reply(b"\x1b[0n".to_vec()))
        );
        assert_eq!(
            check_restore_silent(&[], 2),
            Err(RestoreNoise::WindowCommands(2))
        );
    }
}
