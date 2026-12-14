// Copyright (C) 2024-2026 Fred Clausen
// MIT license, see LICENSE file.

use freminal_common::buffer_states::terminal_output::{
    CursorReportForm, DecStatusQuery, DeviceStatusForm, TerminalOutput,
};
use freminal_terminal_emulator::ansi::FreminalAnsiParser;

fn push_seq(seq: &str) -> Vec<TerminalOutput> {
    let mut parser = FreminalAnsiParser::default();
    parser.push(seq.as_bytes())
}

// ── Standard DSR (ESC[Psn) ───────────────────────────────────────────

#[test]
fn dsr_ps5_produces_device_status_report() {
    let outputs = push_seq("\x1b[5n");
    assert!(
        outputs.iter().any(|o| matches!(
            o,
            TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi)
        )),
        "ESC[5n must produce DeviceStatusReport(Ansi), got: {outputs:?}"
    );
}

#[test]
fn dsr_ps6_produces_cursor_report() {
    let outputs = push_seq("\x1b[6n");
    assert!(
        outputs
            .iter()
            .any(|o| matches!(o, TerminalOutput::CursorReport(CursorReportForm::Cpr))),
        "ESC[6n must produce CursorReport(Cpr), got: {outputs:?}"
    );
}

// ── DEC private DSR (ESC[?Psn) ───────────────────────────────────────

#[test]
fn dec_private_dsr_ps5_produces_device_status_report() {
    let outputs = push_seq("\x1b[?5n");
    assert!(
        outputs.iter().any(|o| matches!(
            o,
            TerminalOutput::DeviceStatusReport(DeviceStatusForm::DecPrivate)
        )),
        "ESC[?5n must produce DeviceStatusReport(DecPrivate), got: {outputs:?}"
    );
}

#[test]
fn dec_private_dsr_ps6_produces_cursor_report() {
    let outputs = push_seq("\x1b[?6n");
    assert!(
        outputs
            .iter()
            .any(|o| matches!(o, TerminalOutput::CursorReport(CursorReportForm::Decxcpr))),
        "ESC[?6n must produce CursorReport(Decxcpr), got: {outputs:?}"
    );
}

#[test]
fn dec_private_dsr_status_queries_produce_dec_status_reports() {
    let cases = [
        ("\x1b[?15n", DecStatusQuery::Printer),
        ("\x1b[?25n", DecStatusQuery::UserDefinedKeys),
        ("\x1b[?26n", DecStatusQuery::Keyboard),
        ("\x1b[?55n", DecStatusQuery::LocatorStatus),
        ("\x1b[?56n", DecStatusQuery::LocatorType),
        ("\x1b[?62n", DecStatusQuery::MacroSpace),
        ("\x1b[?63;9n", DecStatusQuery::MemoryChecksum { pid: 9 }),
        ("\x1b[?63n", DecStatusQuery::MemoryChecksum { pid: 0 }),
        ("\x1b[?75n", DecStatusQuery::DataIntegrity),
        ("\x1b[?85n", DecStatusQuery::MultiSession),
    ];
    for (seq, query) in cases {
        assert_eq!(
            push_seq(seq),
            vec![TerminalOutput::DecStatusReport(query)],
            "{seq:?}"
        );
    }
}

#[test]
fn dsr_dec_private_only_queries_without_the_question_mark_are_invalid() {
    for seq in ["\x1b[15n", "\x1b[26n", "\x1b[62n", "\x1b[63n", "\x1b[85n"] {
        assert_eq!(push_seq(seq), vec![TerminalOutput::Invalid], "{seq:?}");
    }
}

#[test]
fn dec_private_dsr_unanswered_queries_are_invalid() {
    // 53 has no case in xterm.
    for seq in ["\x1b[?53n", "\x1b[?54n"] {
        assert_eq!(push_seq(seq), vec![TerminalOutput::Invalid], "{seq:?}");
    }
}

#[test]
fn dec_private_dsr_without_a_ps_is_invalid() {
    for seq in ["\x1b[?n", "\x1b[?;n"] {
        assert_eq!(push_seq(seq), vec![TerminalOutput::Invalid], "{seq:?}");
    }
}

#[test]
fn dec_private_dsr_reads_only_the_first_two_parameters_capped_at_65535() {
    let huge = "9".repeat(64);
    let cases = [
        (
            "\x1b[?63;70000n".to_string(),
            vec![TerminalOutput::DecStatusReport(
                DecStatusQuery::MemoryChecksum { pid: 65535 },
            )],
        ),
        (
            "\x1b[?63;n".to_string(),
            vec![TerminalOutput::DecStatusReport(
                DecStatusQuery::MemoryChecksum { pid: 65535 },
            )],
        ),
        (
            format!("\x1b[?15;1;{huge}n"),
            vec![TerminalOutput::DecStatusReport(DecStatusQuery::Printer)],
        ),
        (format!("\x1b[?{huge}n"), vec![TerminalOutput::Invalid]),
    ];
    for (seq, expected) in cases {
        assert_eq!(push_seq(&seq), expected, "{seq:?}");
    }
}

// ── No Ps ───────────────────────────────────────────────────────────

#[test]
fn dsr_without_a_ps_is_invalid() {
    // xterm's Ps is DEFAULT, which matches no case, so a bare `CSI n` gets no
    // reply; it is not read as Ps=5.
    for seq in ["\x1b[n", "\x1b[;n", "\x1b[;5n"] {
        assert_eq!(push_seq(seq), vec![TerminalOutput::Invalid], "{seq:?}");
    }
}

#[test]
fn dsr_reads_only_the_first_two_parameters_capped_at_65535() {
    let huge = "9".repeat(70);
    let ansi = vec![TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi)];
    let cpr = vec![TerminalOutput::CursorReport(CursorReportForm::Cpr)];
    let cases = [
        ("\x1b[5;9n".to_string(), ansi.clone()),
        (format!("\x1b[5;1;{huge}n"), ansi),
        (format!("\x1b[6;{huge}n"), cpr),
        ("\x1b[65536n".to_string(), vec![TerminalOutput::Invalid]),
        (format!("\x1b[{huge}n"), vec![TerminalOutput::Invalid]),
    ];
    for (seq, expected) in cases {
        assert_eq!(push_seq(&seq), expected, "{seq:?}");
    }
}

// ── Unknown Ps value ────────────────────────────────────────────────

#[test]
fn dsr_unknown_ps_produces_invalid() {
    let outputs = push_seq("\x1b[99n");
    assert!(
        outputs.iter().any(|o| matches!(o, TerminalOutput::Invalid)),
        "ESC[99n must produce Invalid, got: {outputs:?}"
    );
}

#[test]
fn dec_private_dsr_unknown_ps_produces_invalid() {
    let outputs = push_seq("\x1b[?99n");
    assert!(
        outputs.iter().any(|o| matches!(o, TerminalOutput::Invalid)),
        "ESC[?99n must produce Invalid, got: {outputs:?}"
    );
}

// ── DSR ?996 (Color Theme Query) ────────────────────────────────────

#[test]
fn dec_private_dsr_ps996_produces_color_theme_report() {
    let outputs = push_seq("\x1b[?996n");
    assert!(
        outputs
            .iter()
            .any(|o| matches!(o, TerminalOutput::ColorThemeReport)),
        "ESC[?996n must produce ColorThemeReport, got: {outputs:?}"
    );
}

#[test]
fn standard_dsr_ps996_does_not_produce_color_theme_report() {
    // DSR 996 without the ? prefix is not a valid color theme query.
    // It should produce Invalid, not ColorThemeReport.
    let outputs = push_seq("\x1b[996n");
    assert!(
        !outputs
            .iter()
            .any(|o| matches!(o, TerminalOutput::ColorThemeReport)),
        "ESC[996n (no ? prefix) must NOT produce ColorThemeReport, got: {outputs:?}"
    );
    assert!(
        outputs.iter().any(|o| matches!(o, TerminalOutput::Invalid)),
        "ESC[996n (no ? prefix) must produce Invalid, got: {outputs:?}"
    );
}
