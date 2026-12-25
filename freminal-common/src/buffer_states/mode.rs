// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::fmt;

use crate::buffer_states::modes::{
    ReportMode,
    allow_alt_screen::AllowAltScreen,
    allow_column_mode_switch::AllowColumnModeSwitch,
    alt_sends_escape::AltSendsEscape,
    alternate_scroll::AlternateScroll,
    application_escape_key::ApplicationEscapeKey,
    decanm::Decanm,
    decarm::Decarm,
    decawm::Decawm,
    decbkm::Decbkm,
    decckm::Decckm,
    deccolm::Deccolm,
    declrmm::Declrmm,
    decnkm::Decnkm,
    decnrcm::Decnrcm,
    decom::Decom,
    decsclm::Decsclm,
    decscnm::Decscnm,
    decsdm::Decsdm,
    dectcem::Dectcem,
    grapheme::GraphemeClustering,
    hilite_mouse_tracking::HiliteMouseTracking,
    in_band_resize_mode::InBandResizeMode,
    irm::Irm,
    kam::Kam,
    keypad::KeypadMode,
    lnm::Lnm,
    meta_sends_eighth_bit::MetaSendsEighthBit,
    meta_sends_escape::MetaSendsEscape,
    mouse::{MouseEncoding, MouseTrack},
    numlock_overrides_keypad::NumLockOverridesKeypad,
    paste_events::PasteEvents,
    private_color_registers::PrivateColorRegisters,
    reverse_wrap_around::ReverseWrapAround,
    rl_bracket::RlBracket,
    srm::Srm,
    sync_updates::SynchronizedUpdates,
    theme::{ColorScheme, ColorSchemeReporting},
    unknown::{ModeNamespace, UnknownMode},
    urxvt_mouse::UrxvtMouse,
    xt_rev_wrap2::XtRevWrap2,
    xtcblink::XtCBlink,
    xtextscrn::{AltScreen47, AltScreen1047, SaveCursor1048, XtExtscrn},
    xtmsewin::XtMseWin,
};

#[allow(clippy::module_name_repetitions)]
#[derive(Debug, Eq, PartialEq, Default, Clone, Copy)]
pub enum SetMode {
    DecSet,
    #[default]
    DecRst,
    DecQuery,
}

impl fmt::Display for SetMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DecSet => write!(f, "Mode Set"),
            Self::DecRst => write!(f, "Mode Reset"),
            Self::DecQuery => write!(f, "Mode Query"),
        }
    }
}

#[derive(Debug, Eq, PartialEq, Default)]
pub struct TerminalModes {
    pub cursor_key: Decckm,
    pub bracketed_paste: RlBracket,
    pub focus_reporting: XtMseWin,
    pub mouse_tracking: MouseTrack,
    /// The wire format for mouse reports, set independently of `mouse_tracking`.
    ///
    /// `?1005` → `Utf8`, `?1006` → `Sgr`, `?1016` → `SgrPixels`.
    /// Default is `X11` (legacy binary encoding).
    pub mouse_encoding: MouseEncoding,
    pub synchronized_updates: SynchronizedUpdates,
    pub invert_screen: Decscnm,
    pub repeat_keys: Decarm,
    pub line_feed_mode: Lnm,
    pub keypad_mode: KeypadMode,
    pub backarrow_key_mode: Decbkm,
    /// `?1036`: whether legacy Alt+text is prefixed with `ESC`. Defaults to set.
    pub meta_sends_escape: MetaSendsEscape,
    /// `?1039`: stored and reported, read by nothing else.
    pub alt_sends_escape: AltSendsEscape,
    pub alternate_scroll: AlternateScroll,
    /// `?2031`: whether a change of `color_scheme` is reported to the
    /// application unprompted (`CSI ? 997 ; Ps n`).
    pub color_scheme_reporting: ColorSchemeReporting,
    /// The terminal's effective colour scheme, pushed by the GUI through
    /// `InputEvent::ColorSchemeUpdate` when the pane starts and whenever the
    /// configured theme mode or the operating-system preference changes it.
    /// Answers `CSI ? 996 n`.
    pub color_scheme: ColorScheme,
}

#[derive(Eq, PartialEq, Debug, Default, Clone)]
pub enum Mode {
    #[default]
    NoOp,
    // Cursor keys mode
    // https://vt100.net/docs/vt100-ug/chapter3.html
    AllowAltScreen(AllowAltScreen),
    AllowColumnModeSwitch(AllowColumnModeSwitch),
    AlternateScroll(AlternateScroll),
    Decckm(Decckm),
    Decawm(Decawm),
    Decanm(Decanm),
    Dectem(Dectcem),
    Deccolm(Deccolm),
    Declrmm(Declrmm),
    Decsclm(Decsclm),
    UrxvtMouse(UrxvtMouse),
    Decnkm(Decnkm),
    Decbkm(Decbkm),
    Decnrcm(Decnrcm),
    Decscnm(Decscnm),
    Decom(Decom),
    Decsdm(Decsdm),
    Decarm(Decarm),
    LineFeedMode(Lnm),
    Irm(Irm),
    XtCBlink(XtCBlink),
    XtExtscrn(XtExtscrn),
    AltScreen47(AltScreen47),
    AltScreen1047(AltScreen1047),
    SaveCursor1048(SaveCursor1048),
    XtMseWin(XtMseWin),
    BracketedPaste(RlBracket),
    MouseMode(MouseTrack),
    /// Mouse encoding format (?1005/?1006/?1016) — orthogonal to `MouseMode`.
    MouseEncodingMode(MouseEncoding),
    ReverseWrapAround(ReverseWrapAround),
    XtRevWrap2(XtRevWrap2),
    SynchronizedUpdates(SynchronizedUpdates),
    GraphemeClustering(GraphemeClustering),
    ColorSchemeReporting(ColorSchemeReporting),
    /// Paste events (`?5522`): a paste is reported as a kitty clipboard packet.
    PasteEvents(PasteEvents),
    ApplicationEscapeKey(ApplicationEscapeKey),
    InBandResizeMode(InBandResizeMode),
    PrivateColorRegisters(PrivateColorRegisters),
    /// Keyboard Action Mode (ANSI 2) — recognised, not implemented.
    Kam(Kam),
    /// Send/Receive Mode (ANSI 12) — recognised, not implemented.
    Srm(Srm),
    /// Hilite mouse tracking (`?1001`) — recognised, not implemented. Not a
    /// `MouseMode`: it never reports events or changes the tracking level.
    HiliteMouseTracking(HiliteMouseTracking),
    /// Meta sets the eighth bit (`?1034`) — recognised, not implemented.
    MetaSendsEighthBit(MetaSendsEighthBit),
    /// `NumLock` overrides the application keypad (`?1035`) — reported as
    /// permanently set, because the keypad's `NumLock`-on keys always send
    /// their character; set and reset change nothing.
    NumLockOverridesKeypad(NumLockOverridesKeypad),
    /// Meta sends escape (`?1036`) -- gates the legacy Alt prefix.
    MetaSendsEscape(MetaSendsEscape),
    /// Alt sends escape (`?1039`) -- stored and reported only.
    AltSendsEscape(AltSendsEscape),
    /// DECRQM for a mode with no handler. `namespace` records whether the
    /// query carried the `?` prefix so the reply can keep the same form.
    UnknownQuery {
        namespace: ModeNamespace,
        params: Vec<u8>,
    },
    Unknown(UnknownMode),
}

impl Mode {
    /// Map a mouse-tracking param to the appropriate `MouseMode` variant.
    const fn mouse_mode(mode: SetMode, set: MouseTrack, query_id: usize) -> Self {
        match mode {
            SetMode::DecSet => Self::MouseMode(set),
            SetMode::DecRst => Self::MouseMode(MouseTrack::NoTracking),
            SetMode::DecQuery => Self::MouseMode(MouseTrack::Query(query_id)),
        }
    }

    /// Map a mouse-encoding param to the appropriate `MouseEncodingMode` variant.
    const fn mouse_encoding_mode(mode: SetMode, set: MouseEncoding, query_id: usize) -> Self {
        match mode {
            SetMode::DecSet => Self::MouseEncodingMode(set),
            SetMode::DecRst => Self::MouseEncodingMode(MouseEncoding::X11),
            SetMode::DecQuery => Self::MouseMode(MouseTrack::Query(query_id)),
        }
    }

    #[must_use]
    pub fn terminal_mode_from_params(params: &[u8], mode: SetMode) -> Self {
        match params {
            // https://vt100.net/docs/vt510-rm/DECCKM.html
            b"?1" => Self::Decckm(Decckm::new(&mode)),
            b"?2" => Self::Decanm(Decanm::new(&mode)),
            b"?3" => Self::Deccolm(Deccolm::new(&mode)),
            b"?4" => Self::Decsclm(Decsclm::new(&mode)),
            b"?5" => Self::Decscnm(Decscnm::new(&mode)),
            b"?6" => Self::Decom(Decom::new(&mode)),
            b"?7" => Self::Decawm(Decawm::new(&mode)),
            b"?8" => Self::Decarm(Decarm::new(&mode)),
            b"?9" => Self::mouse_mode(mode, MouseTrack::XtMsex10, 9),
            b"?12" => Self::XtCBlink(XtCBlink::new(&mode)),
            b"2" => Self::Kam(Kam::new(&mode)),
            b"4" => Self::Irm(Irm::new(&mode)),
            b"12" => Self::Srm(Srm::new(&mode)),
            b"20" => Self::LineFeedMode(Lnm::new(&mode)),
            b"?25" => Self::Dectem(Dectcem::new(&mode)),
            b"?40" => Self::AllowColumnModeSwitch(AllowColumnModeSwitch::new(&mode)),
            b"?45" => Self::ReverseWrapAround(ReverseWrapAround::new(&mode)),
            b"?42" => Self::Decnrcm(Decnrcm::new(&mode)),
            b"?66" => Self::Decnkm(Decnkm::new(&mode)),
            b"?67" => Self::Decbkm(Decbkm::new(&mode)),
            b"?69" => Self::Declrmm(Declrmm::new(&mode)),
            b"?80" => Self::Decsdm(Decsdm::new(&mode)),
            b"?1000" => Self::mouse_mode(mode, MouseTrack::XtMseX11, 1000),
            b"?1001" => Self::HiliteMouseTracking(HiliteMouseTracking::new(&mode)),
            b"?1002" => Self::mouse_mode(mode, MouseTrack::XtMseBtn, 1002),
            b"?1003" => Self::mouse_mode(mode, MouseTrack::XtMseAny, 1003),
            b"?1004" => Self::XtMseWin(XtMseWin::new(&mode)),
            b"?1005" => Self::mouse_encoding_mode(mode, MouseEncoding::Utf8, 1005),
            b"?1006" => Self::mouse_encoding_mode(mode, MouseEncoding::Sgr, 1006),
            // ?1015 (urxvt mouse): recognised, never implemented — the format
            // clashes with DL / SD / window manipulation sequences and ?1006
            // (SGR) replaces it. DECRQM answers permanently reset.
            b"?1015" => Self::UrxvtMouse(UrxvtMouse::new(&mode)),
            b"?1007" => Self::AlternateScroll(AlternateScroll::new(&mode)),
            b"?1016" => Self::mouse_encoding_mode(mode, MouseEncoding::SgrPixels, 1016),
            b"?1034" => Self::MetaSendsEighthBit(MetaSendsEighthBit::new(&mode)),
            b"?1035" => Self::NumLockOverridesKeypad(NumLockOverridesKeypad::new(&mode)),
            b"?1036" => Self::MetaSendsEscape(MetaSendsEscape::new(&mode)),
            b"?1039" => Self::AltSendsEscape(AltSendsEscape::new(&mode)),
            b"?1045" => Self::XtRevWrap2(XtRevWrap2::new(&mode)),
            b"?1046" => Self::AllowAltScreen(AllowAltScreen::new(&mode)),
            b"?1049" => Self::XtExtscrn(XtExtscrn::new(&mode)),
            b"?47" => Self::AltScreen47(AltScreen47::new(&mode)),
            b"?1047" => Self::AltScreen1047(AltScreen1047::new(&mode)),
            b"?1048" => Self::SaveCursor1048(SaveCursor1048::new(&mode)),
            b"?1070" => Self::PrivateColorRegisters(PrivateColorRegisters::new(&mode)),
            b"?2004" => Self::BracketedPaste(RlBracket::new(&mode)),
            b"?2026" => Self::SynchronizedUpdates(SynchronizedUpdates::new(&mode)),
            b"?2027" => Self::GraphemeClustering(GraphemeClustering::new(&mode)),
            b"?2031" => Self::ColorSchemeReporting(ColorSchemeReporting::new(&mode)),
            b"?5522" => Self::PasteEvents(PasteEvents::new(&mode)),
            b"?7727" => Self::ApplicationEscapeKey(ApplicationEscapeKey::new(&mode)),
            b"?2048" => Self::InBandResizeMode(InBandResizeMode::new(&mode)),
            _ => {
                let is_dec = params.first() == Some(&b'?');
                let output_params = params
                    .to_vec()
                    .iter()
                    .skip(usize::from(is_dec))
                    .copied()
                    .collect::<Vec<u8>>();

                let namespace = if is_dec {
                    ModeNamespace::Dec
                } else {
                    ModeNamespace::Ansi
                };

                if mode == SetMode::DecQuery {
                    Self::UnknownQuery {
                        namespace,
                        params: output_params,
                    }
                } else {
                    Self::Unknown(UnknownMode::new(&output_params, mode, namespace))
                }
            }
        }
    }
}

impl ReportMode for Mode {
    fn report(&self, override_mode: Option<SetMode>) -> String {
        match self {
            Self::NoOp => "NoOp".into(),
            Self::AllowAltScreen(allow_alt_screen) => allow_alt_screen.report(override_mode),
            Self::AllowColumnModeSwitch(allow_column_mode_switch) => {
                allow_column_mode_switch.report(override_mode)
            }
            Self::AlternateScroll(alternate_scroll) => alternate_scroll.report(override_mode),
            Self::Decarm(decarm) => decarm.report(override_mode),
            Self::Decckm(decckm) => decckm.report(override_mode),
            Self::Decom(decom) => decom.report(override_mode),
            Self::Decsdm(decsdm) => decsdm.report(override_mode),
            Self::Deccolm(deccolm) => deccolm.report(override_mode),
            Self::Declrmm(declrmm) => declrmm.report(override_mode),
            Self::Decnkm(decnkm) => decnkm.report(override_mode),
            Self::Decbkm(decbkm) => decbkm.report(override_mode),
            Self::Decnrcm(decnrcm) => decnrcm.report(override_mode),
            Self::Decsclm(decsclm) => decsclm.report(override_mode),
            Self::UrxvtMouse(urxvt) => urxvt.report(override_mode),
            Self::Decawm(decawm) => decawm.report(override_mode),
            Self::Decanm(decanm) => decanm.report(override_mode),
            Self::Dectem(dectem) => dectem.report(override_mode),
            Self::Decscnm(decscnm) => decscnm.report(override_mode),
            Self::LineFeedMode(lnm) => lnm.report(override_mode),
            Self::Irm(irm) => irm.report(override_mode),
            Self::XtCBlink(xt_cblink) => xt_cblink.report(override_mode),
            Self::XtExtscrn(xt_extscrn) => xt_extscrn.report(override_mode),
            Self::AltScreen47(alt47) => alt47.report(override_mode),
            Self::AltScreen1047(alt1047) => alt1047.report(override_mode),
            Self::SaveCursor1048(sc1048) => sc1048.report(override_mode),
            Self::XtMseWin(xt_mse_win) => xt_mse_win.report(override_mode),
            Self::BracketedPaste(rl_bracket) => rl_bracket.report(override_mode),
            Self::MouseMode(mouse_mode) => mouse_mode.report(override_mode),
            Self::MouseEncodingMode(mouse_encoding) => mouse_encoding.report(override_mode),
            Self::ReverseWrapAround(reverse_wrap_around) => {
                reverse_wrap_around.report(override_mode)
            }
            Self::XtRevWrap2(xt_rev_wrap2) => xt_rev_wrap2.report(override_mode),
            Self::SynchronizedUpdates(sync_updates) => sync_updates.report(override_mode),
            Self::GraphemeClustering(grapheme_clustering) => {
                grapheme_clustering.report(override_mode)
            }
            Self::ColorSchemeReporting(reporting) => reporting.report(override_mode),
            Self::PasteEvents(paste_events) => paste_events.report(override_mode),
            Self::ApplicationEscapeKey(aek) => aek.report(override_mode),
            Self::InBandResizeMode(mok) => mok.report(override_mode),
            Self::PrivateColorRegisters(pcr) => pcr.report(override_mode),
            Self::Kam(kam) => kam.report(override_mode),
            Self::Srm(srm) => srm.report(override_mode),
            Self::HiliteMouseTracking(hilite) => hilite.report(override_mode),
            Self::MetaSendsEighthBit(meta) => meta.report(override_mode),
            Self::NumLockOverridesKeypad(numlock) => numlock.report(override_mode),
            Self::MetaSendsEscape(meta) => meta.report(override_mode),
            Self::AltSendsEscape(alt) => alt.report(override_mode),
            Self::Unknown(mode) => mode.report(override_mode),
            Self::UnknownQuery { namespace, params } => {
                let digits = params.iter().map(|&x| x as char).collect::<String>();
                match namespace {
                    ModeNamespace::Dec => format!("?{digits};0$y"),
                    ModeNamespace::Ansi => format!("{digits};0$y"),
                }
            }
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoOp => write!(f, "NoOp"),
            Self::AllowAltScreen(allow_alt_screen) => write!(f, "{allow_alt_screen}"),
            Self::AllowColumnModeSwitch(allow_column_mode_switch) => {
                write!(f, "{allow_column_mode_switch}")
            }
            Self::AlternateScroll(alternate_scroll) => write!(f, "{alternate_scroll}"),
            Self::Decarm(decarm) => write!(f, "{decarm}"),
            Self::Decckm(decckm) => write!(f, "{decckm}"),
            Self::Decawm(decawm) => write!(f, "{decawm}"),
            Self::Decanm(decanm) => write!(f, "{decanm}"),
            Self::Decom(decom) => write!(f, "{decom}"),
            Self::Decsdm(decsdm) => write!(f, "{decsdm}"),
            Self::Dectem(dectem) => write!(f, "{dectem}"),
            Self::Decscnm(decscnm) => write!(f, "{decscnm}"),
            Self::Decsclm(decsclm) => write!(f, "{decsclm}"),
            Self::UrxvtMouse(urxvt) => write!(f, "{urxvt}"),
            Self::Deccolm(deccolm) => write!(f, "{deccolm}"),
            Self::Declrmm(declrmm) => write!(f, "{declrmm}"),
            Self::Decnkm(decnkm) => write!(f, "{decnkm}"),
            Self::Decbkm(decbkm) => write!(f, "{decbkm}"),
            Self::Decnrcm(decnrcm) => write!(f, "{decnrcm}"),
            Self::LineFeedMode(lnm) => write!(f, "{lnm}"),
            Self::Irm(irm) => write!(f, "{irm}"),
            Self::XtCBlink(xt_cblink) => write!(f, "{xt_cblink}"),
            Self::MouseMode(mouse_mode) => write!(f, "{mouse_mode}"),
            Self::MouseEncodingMode(mouse_encoding) => {
                write!(f, "MouseEncoding({mouse_encoding})")
            }
            Self::XtMseWin(xt_mse_win) => write!(f, "{xt_mse_win}"),
            Self::XtExtscrn(xt_extscrn) => write!(f, "{xt_extscrn}"),
            Self::AltScreen47(alt47) => write!(f, "{alt47}"),
            Self::AltScreen1047(alt1047) => write!(f, "{alt1047}"),
            Self::SaveCursor1048(sc1048) => write!(f, "{sc1048}"),
            Self::BracketedPaste(bracketed_paste) => write!(f, "{bracketed_paste}"),
            Self::ReverseWrapAround(reverse_wrap_around) => write!(f, "{reverse_wrap_around}"),
            Self::XtRevWrap2(xt_rev_wrap2) => write!(f, "{xt_rev_wrap2}"),
            Self::SynchronizedUpdates(sync_updates) => write!(f, "{sync_updates}"),
            Self::GraphemeClustering(grapheme_clustering) => write!(f, "{grapheme_clustering}"),
            Self::ColorSchemeReporting(reporting) => write!(f, "{reporting}"),
            Self::PasteEvents(paste_events) => write!(f, "{paste_events}"),
            Self::ApplicationEscapeKey(aek) => write!(f, "{aek}"),
            Self::InBandResizeMode(mok) => write!(f, "{mok}"),
            Self::PrivateColorRegisters(pcr) => write!(f, "{pcr}"),
            Self::Kam(kam) => write!(f, "{kam}"),
            Self::Srm(srm) => write!(f, "{srm}"),
            Self::HiliteMouseTracking(hilite) => write!(f, "{hilite}"),
            Self::MetaSendsEighthBit(meta) => write!(f, "{meta}"),
            Self::NumLockOverridesKeypad(numlock) => write!(f, "{numlock}"),
            Self::MetaSendsEscape(meta) => write!(f, "{meta}"),
            Self::AltSendsEscape(alt) => write!(f, "{alt}"),
            Self::Unknown(params) => write!(f, "{params}"),
            Self::UnknownQuery { namespace, params } => {
                write!(
                    f,
                    "{namespace} Unknown Query({})",
                    String::from_utf8_lossy(params)
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── ?7727 (Application Escape Key) ──────────────────────────────

    #[test]
    fn parse_7727_dec_set() {
        let mode = Mode::terminal_mode_from_params(b"?7727", SetMode::DecSet);
        assert_eq!(mode, Mode::ApplicationEscapeKey(ApplicationEscapeKey::Set));
    }

    #[test]
    fn parse_7727_dec_rst() {
        let mode = Mode::terminal_mode_from_params(b"?7727", SetMode::DecRst);
        assert_eq!(
            mode,
            Mode::ApplicationEscapeKey(ApplicationEscapeKey::Reset)
        );
    }

    #[test]
    fn parse_7727_dec_query() {
        let mode = Mode::terminal_mode_from_params(b"?7727", SetMode::DecQuery);
        assert_eq!(
            mode,
            Mode::ApplicationEscapeKey(ApplicationEscapeKey::Query)
        );
    }

    // ── ?2048 (InBandResizeMode) ─────────────────────────────────

    #[test]
    fn parse_2048_dec_set() {
        let mode = Mode::terminal_mode_from_params(b"?2048", SetMode::DecSet);
        assert_eq!(mode, Mode::InBandResizeMode(InBandResizeMode::Set));
    }

    #[test]
    fn parse_2048_dec_rst() {
        let mode = Mode::terminal_mode_from_params(b"?2048", SetMode::DecRst);
        assert_eq!(mode, Mode::InBandResizeMode(InBandResizeMode::Reset));
    }

    #[test]
    fn parse_2048_dec_query() {
        let mode = Mode::terminal_mode_from_params(b"?2048", SetMode::DecQuery);
        assert_eq!(mode, Mode::InBandResizeMode(InBandResizeMode::Query));
    }

    // ── Report round-trips ──────────────────────────────────────────

    #[test]
    fn report_application_escape_key_set() {
        let mode = Mode::ApplicationEscapeKey(ApplicationEscapeKey::Set);
        assert_eq!(mode.report(None), "?7727;1$y");
    }

    #[test]
    fn report_in_band_resize_mode_set() {
        let mode = Mode::InBandResizeMode(InBandResizeMode::Set);
        assert_eq!(mode.report(None), "?2048;1$y");
    }

    // ── Display ─────────────────────────────────────────────────────

    #[test]
    fn display_application_escape_key() {
        let s = format!("{}", Mode::ApplicationEscapeKey(ApplicationEscapeKey::Set));
        assert_ne!(s, "");
    }

    #[test]
    fn display_in_band_resize_mode() {
        let s = format!("{}", Mode::InBandResizeMode(InBandResizeMode::Reset));
        assert_ne!(s, "");
    }
    // ── ?69 (DECLRMM) ───────────────────────────────────────────────

    #[test]
    fn parse_69_dec_set() {
        let mode = Mode::terminal_mode_from_params(b"?69", SetMode::DecSet);
        assert_eq!(
            mode,
            Mode::Declrmm(super::super::modes::declrmm::Declrmm::Enabled)
        );
    }

    #[test]
    fn parse_69_dec_rst() {
        let mode = Mode::terminal_mode_from_params(b"?69", SetMode::DecRst);
        assert_eq!(
            mode,
            Mode::Declrmm(super::super::modes::declrmm::Declrmm::Disabled)
        );
    }

    #[test]
    fn parse_69_dec_query() {
        let mode = Mode::terminal_mode_from_params(b"?69", SetMode::DecQuery);
        assert_eq!(
            mode,
            Mode::Declrmm(super::super::modes::declrmm::Declrmm::Query)
        );
    }

    #[test]
    fn report_declrmm_enabled() {
        let mode = Mode::Declrmm(super::super::modes::declrmm::Declrmm::Enabled);
        assert_eq!(mode.report(None), "?69;1$y");
    }

    #[test]
    fn report_declrmm_disabled() {
        let mode = Mode::Declrmm(super::super::modes::declrmm::Declrmm::Disabled);
        assert_eq!(mode.report(None), "?69;2$y");
    }

    #[test]
    fn display_declrmm() {
        use super::super::modes::declrmm::Declrmm;
        let s = format!("{}", Mode::Declrmm(Declrmm::Enabled));
        assert_ne!(s, "");
    }

    // ── ?2031 colour-scheme reporting parse ──────────────────────────

    #[test]
    fn parse_2031_dec_set() {
        let mode = Mode::terminal_mode_from_params(b"?2031", SetMode::DecSet);
        assert_eq!(
            mode,
            Mode::ColorSchemeReporting(ColorSchemeReporting::Enabled)
        );
    }

    #[test]
    fn parse_2031_dec_rst() {
        let mode = Mode::terminal_mode_from_params(b"?2031", SetMode::DecRst);
        assert_eq!(
            mode,
            Mode::ColorSchemeReporting(ColorSchemeReporting::Disabled)
        );
    }

    #[test]
    fn parse_2031_dec_query() {
        let mode = Mode::terminal_mode_from_params(b"?2031", SetMode::DecQuery);
        assert_eq!(
            mode,
            Mode::ColorSchemeReporting(ColorSchemeReporting::Query)
        );
    }

    #[test]
    fn report_2031_enabled_ps1_disabled_ps2() {
        let mode = Mode::ColorSchemeReporting(ColorSchemeReporting::Enabled);
        assert_eq!(mode.report(None), "?2031;1$y");
        let mode = Mode::ColorSchemeReporting(ColorSchemeReporting::Disabled);
        assert_eq!(mode.report(None), "?2031;2$y");
    }

    #[test]
    fn terminal_modes_default_colour_scheme_state() {
        let modes = TerminalModes::default();
        assert_eq!(modes.color_scheme, ColorScheme::Dark);
        assert_eq!(modes.color_scheme_reporting, ColorSchemeReporting::Disabled);
    }

    // ── ?5522 paste events ───────────────────────────────────────────

    #[test]
    fn parse_5522_set_reset_and_query() {
        assert_eq!(
            Mode::terminal_mode_from_params(b"?5522", SetMode::DecSet),
            Mode::PasteEvents(PasteEvents::Enabled)
        );
        assert_eq!(
            Mode::terminal_mode_from_params(b"?5522", SetMode::DecRst),
            Mode::PasteEvents(PasteEvents::Disabled)
        );
        assert_eq!(
            Mode::terminal_mode_from_params(b"?5522", SetMode::DecQuery),
            Mode::PasteEvents(PasteEvents::Query)
        );
    }

    #[test]
    fn report_5522_follows_the_state_and_display_names_it() {
        assert_eq!(
            Mode::PasteEvents(PasteEvents::Enabled).report(None),
            "?5522;1$y"
        );
        assert_eq!(
            Mode::PasteEvents(PasteEvents::Disabled).report(None),
            "?5522;2$y"
        );
        assert!(format!("{}", Mode::PasteEvents(PasteEvents::Enabled)).contains("5522"));
    }

    // ── Mode::NoOp ──────────────────────────────────────────────────

    #[test]
    fn display_noop() {
        assert_eq!(format!("{}", Mode::NoOp), "NoOp");
    }

    #[test]
    fn report_noop() {
        assert_eq!(Mode::NoOp.report(None), "NoOp");
    }

    // ── Mode::UnknownQuery ──────────────────────────────────────────

    #[test]
    fn report_unknown_query_dec_decrpm_format() {
        let mode = Mode::UnknownQuery {
            namespace: ModeNamespace::Dec,
            params: vec![b'4', b'7'],
        };
        assert_eq!(mode.report(None), "?47;0$y");
    }

    #[test]
    fn report_unknown_query_ansi_decrpm_format_has_no_question_mark() {
        let mode = Mode::UnknownQuery {
            namespace: ModeNamespace::Ansi,
            params: vec![b'4', b'7'],
        };
        assert_eq!(mode.report(None), "47;0$y");
    }

    #[test]
    fn display_unknown_query() {
        let mode = Mode::UnknownQuery {
            namespace: ModeNamespace::Dec,
            params: vec![b'4', b'7'],
        };
        let s = format!("{mode}");
        assert!(s.contains("Unknown Query"), "got: {s}");
    }

    #[test]
    fn display_unknown_query_prints_the_mode_as_digits() {
        let mode = Mode::UnknownQuery {
            namespace: ModeNamespace::Dec,
            params: b"9999".to_vec(),
        };
        assert_eq!(format!("{mode}"), "DEC Unknown Query(9999)");
        let mode = Mode::UnknownQuery {
            namespace: ModeNamespace::Ansi,
            params: b"77".to_vec(),
        };
        assert_eq!(format!("{mode}"), "ANSI Unknown Query(77)");
    }

    // ── Delegating Display arms ─────────────────────────────────────

    #[test]
    fn display_decckm() {
        use super::super::modes::decckm::Decckm;
        let s = format!("{}", Mode::Decckm(Decckm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decawm() {
        let s = format!("{}", Mode::Decawm(Decawm::AutoWrap));
        assert_ne!(s, "");
    }

    #[test]
    fn display_irm() {
        use super::super::modes::irm::Irm;
        let s = format!("{}", Mode::Irm(Irm::Insert));
        assert_ne!(s, "");
    }

    #[test]
    fn display_mouse_encoding_mode() {
        use super::super::modes::mouse::MouseEncoding;
        let s = format!("{}", Mode::MouseEncodingMode(MouseEncoding::Sgr));
        assert!(s.contains("MouseEncoding"), "got: {s}");
    }

    #[test]
    fn display_private_color_registers() {
        use super::super::modes::private_color_registers::PrivateColorRegisters;
        let s = format!(
            "{}",
            Mode::PrivateColorRegisters(PrivateColorRegisters::Private)
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_unknown_mode() {
        use super::super::modes::unknown::{ModeNamespace, UnknownMode};
        let m = UnknownMode::new(b"99", SetMode::DecSet, ModeNamespace::Dec);
        let s = format!("{}", Mode::Unknown(m));
        assert_ne!(s, "");
    }

    // ── Delegating ReportMode arms ─────────────────────────────────

    #[test]
    fn report_decawm_auto_wrap() {
        let mode = Mode::Decawm(Decawm::AutoWrap);
        assert_eq!(mode.report(None), "?7;1$y");
    }

    #[test]
    fn report_irm_insert() {
        use super::super::modes::irm::Irm;
        let mode = Mode::Irm(Irm::Insert);
        assert_eq!(mode.report(None), "4;1$y");
    }

    #[test]
    fn report_private_color_registers_private() {
        use super::super::modes::private_color_registers::PrivateColorRegisters;
        let mode = Mode::PrivateColorRegisters(PrivateColorRegisters::Private);
        assert_eq!(mode.report(None), "?1070;1$y");
    }

    #[test]
    fn report_mouse_mode_no_tracking() {
        use super::super::modes::mouse::MouseTrack;
        let mode = Mode::MouseMode(MouseTrack::NoTracking);
        // NoTracking → mode_number=0, set_mode=0 (DecRst/None path)
        assert_eq!(mode.report(None), "?0;0$y");
    }

    #[test]
    fn report_mouse_encoding_mode_x11() {
        use super::super::modes::mouse::MouseEncoding;
        let mode = Mode::MouseEncodingMode(MouseEncoding::X11);
        // X11 → mode_number=0, set_mode=0 (X11 is default/reset)
        assert_eq!(mode.report(None), "?0;0$y");
    }

    // ── SetMode Display ─────────────────────────────────────────────

    #[test]
    fn display_set_mode_dec_set() {
        assert_eq!(format!("{}", SetMode::DecSet), "Mode Set");
    }

    #[test]
    fn display_set_mode_dec_rst() {
        assert_eq!(format!("{}", SetMode::DecRst), "Mode Reset");
    }

    #[test]
    fn display_set_mode_dec_query() {
        assert_eq!(format!("{}", SetMode::DecQuery), "Mode Query");
    }

    // ── ReportMode delegates not yet exercised ──────────────────────

    #[test]
    fn report_allow_alt_screen() {
        use super::super::modes::allow_alt_screen::AllowAltScreen;
        let mode = Mode::AllowAltScreen(AllowAltScreen::Allow);
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_allow_column_mode_switch() {
        use super::super::modes::allow_column_mode_switch::AllowColumnModeSwitch;
        let mode = Mode::AllowColumnModeSwitch(AllowColumnModeSwitch::AllowColumnModeSwitch);
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_alternate_scroll() {
        use super::super::modes::alternate_scroll::AlternateScroll;
        let mode = Mode::AlternateScroll(AlternateScroll::Enabled);
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decarm() {
        use super::super::modes::decarm::Decarm;
        let mode = Mode::Decarm(Decarm::RepeatKey);
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decckm() {
        use super::super::modes::decckm::Decckm;
        let mode = Mode::Decckm(Decckm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decom() {
        use super::super::modes::decom::Decom;
        let mode = Mode::Decom(Decom::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decsdm() {
        use super::super::modes::decsdm::Decsdm;
        let mode = Mode::Decsdm(Decsdm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_deccolm() {
        use super::super::modes::deccolm::Deccolm;
        let mode = Mode::Deccolm(Deccolm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decnkm() {
        use super::super::modes::decnkm::Decnkm;
        let mode = Mode::Decnkm(Decnkm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decbkm() {
        use super::super::modes::decbkm::Decbkm;
        let mode = Mode::Decbkm(Decbkm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decnrcm() {
        use super::super::modes::decnrcm::Decnrcm;
        let mode = Mode::Decnrcm(Decnrcm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decsclm() {
        use super::super::modes::decsclm::Decsclm;
        let mode = Mode::Decsclm(Decsclm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decanm() {
        use super::super::modes::decanm::Decanm;
        let mode = Mode::Decanm(Decanm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_dectem() {
        use super::super::modes::dectcem::Dectcem;
        let mode = Mode::Dectem(Dectcem::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_decscnm() {
        use super::super::modes::decscnm::Decscnm;
        let mode = Mode::Decscnm(Decscnm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_line_feed_mode() {
        use super::super::modes::lnm::Lnm;
        let mode = Mode::LineFeedMode(Lnm::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_xt_cblink() {
        use super::super::modes::xtcblink::XtCBlink;
        let mode = Mode::XtCBlink(XtCBlink::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_xt_extscrn() {
        use super::super::modes::xtextscrn::XtExtscrn;
        let mode = Mode::XtExtscrn(XtExtscrn::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_alt_screen47() {
        use super::super::modes::xtextscrn::AltScreen47;
        let mode = Mode::AltScreen47(AltScreen47::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_save_cursor1048() {
        use super::super::modes::xtextscrn::SaveCursor1048;
        let mode = Mode::SaveCursor1048(SaveCursor1048::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_xt_mse_win() {
        use super::super::modes::xtmsewin::XtMseWin;
        let mode = Mode::XtMseWin(XtMseWin::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_bracketed_paste() {
        use super::super::modes::rl_bracket::RlBracket;
        let mode = Mode::BracketedPaste(RlBracket::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_reverse_wrap_around() {
        use super::super::modes::reverse_wrap_around::ReverseWrapAround;
        let mode = Mode::ReverseWrapAround(ReverseWrapAround::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_xt_rev_wrap2() {
        use super::super::modes::xt_rev_wrap2::XtRevWrap2;
        let mode = Mode::XtRevWrap2(XtRevWrap2::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_synchronized_updates() {
        use super::super::modes::sync_updates::SynchronizedUpdates;
        let mode = Mode::SynchronizedUpdates(SynchronizedUpdates::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_grapheme_clustering() {
        use super::super::modes::grapheme::GraphemeClustering;
        let mode = Mode::GraphemeClustering(GraphemeClustering::new(&SetMode::DecSet));
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    #[test]
    fn report_unknown_mode() {
        use super::super::modes::unknown::{ModeNamespace, UnknownMode};
        let m = UnknownMode::new(b"99", SetMode::DecSet, ModeNamespace::Dec);
        let mode = Mode::Unknown(m);
        let s = mode.report(None);
        assert_ne!(s, "");
    }

    // ── Display delegates not yet exercised ─────────────────────────

    #[test]
    fn display_allow_alt_screen() {
        use super::super::modes::allow_alt_screen::AllowAltScreen;
        let s = format!("{}", Mode::AllowAltScreen(AllowAltScreen::Allow));
        assert_ne!(s, "");
    }

    #[test]
    fn display_allow_column_mode_switch() {
        use super::super::modes::allow_column_mode_switch::AllowColumnModeSwitch;
        let s = format!(
            "{}",
            Mode::AllowColumnModeSwitch(AllowColumnModeSwitch::AllowColumnModeSwitch)
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_alternate_scroll() {
        use super::super::modes::alternate_scroll::AlternateScroll;
        let s = format!("{}", Mode::AlternateScroll(AlternateScroll::Enabled));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decarm() {
        use super::super::modes::decarm::Decarm;
        let s = format!("{}", Mode::Decarm(Decarm::RepeatKey));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decanm() {
        use super::super::modes::decanm::Decanm;
        let s = format!("{}", Mode::Decanm(Decanm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decom() {
        use super::super::modes::decom::Decom;
        let s = format!("{}", Mode::Decom(Decom::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decsdm() {
        use super::super::modes::decsdm::Decsdm;
        let s = format!("{}", Mode::Decsdm(Decsdm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_dectem() {
        use super::super::modes::dectcem::Dectcem;
        let s = format!("{}", Mode::Dectem(Dectcem::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decscnm() {
        use super::super::modes::decscnm::Decscnm;
        let s = format!("{}", Mode::Decscnm(Decscnm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decsclm() {
        use super::super::modes::decsclm::Decsclm;
        let s = format!("{}", Mode::Decsclm(Decsclm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_deccolm() {
        use super::super::modes::deccolm::Deccolm;
        let s = format!("{}", Mode::Deccolm(Deccolm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decnkm() {
        use super::super::modes::decnkm::Decnkm;
        let s = format!("{}", Mode::Decnkm(Decnkm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decbkm() {
        use super::super::modes::decbkm::Decbkm;
        let s = format!("{}", Mode::Decbkm(Decbkm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_decnrcm() {
        use super::super::modes::decnrcm::Decnrcm;
        let s = format!("{}", Mode::Decnrcm(Decnrcm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_line_feed_mode() {
        use super::super::modes::lnm::Lnm;
        let s = format!("{}", Mode::LineFeedMode(Lnm::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_xt_cblink() {
        use super::super::modes::xtcblink::XtCBlink;
        let s = format!("{}", Mode::XtCBlink(XtCBlink::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_mouse_mode() {
        use super::super::modes::mouse::MouseTrack;
        let s = format!("{}", Mode::MouseMode(MouseTrack::XtMseX11));
        assert_ne!(s, "");
    }

    #[test]
    fn display_xt_mse_win() {
        use super::super::modes::xtmsewin::XtMseWin;
        let s = format!("{}", Mode::XtMseWin(XtMseWin::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_xt_extscrn() {
        use super::super::modes::xtextscrn::XtExtscrn;
        let s = format!("{}", Mode::XtExtscrn(XtExtscrn::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn report_alt_screen1047() {
        use super::super::modes::xtextscrn::AltScreen1047;
        let mode = Mode::AltScreen1047(AltScreen1047::new(&SetMode::DecSet));
        assert_eq!(mode.report(None), "?1047;1$y");
        let mode = Mode::AltScreen1047(AltScreen1047::new(&SetMode::DecRst));
        assert_eq!(mode.report(None), "?1047;2$y");
        let mode = Mode::AltScreen1047(AltScreen1047::new(&SetMode::DecQuery));
        assert_eq!(mode.report(None), "?1047;0$y");
    }

    #[test]
    fn display_alt_screen1047() {
        use super::super::modes::xtextscrn::AltScreen1047;
        let s = format!(
            "{}",
            Mode::AltScreen1047(AltScreen1047::new(&SetMode::DecSet))
        );
        assert_eq!(s, "AltScreen1047 (SET) Alternate Screen");
    }

    #[test]
    fn parse_1047_is_distinct_from_47() {
        use super::super::modes::xtextscrn::{AltScreen47, AltScreen1047};
        assert_eq!(
            Mode::terminal_mode_from_params(b"?1047", SetMode::DecSet),
            Mode::AltScreen1047(AltScreen1047::Alternate)
        );
        assert_eq!(
            Mode::terminal_mode_from_params(b"?1047", SetMode::DecRst),
            Mode::AltScreen1047(AltScreen1047::Primary)
        );
        assert_eq!(
            Mode::terminal_mode_from_params(b"?1047", SetMode::DecQuery),
            Mode::AltScreen1047(AltScreen1047::Query)
        );
        assert_eq!(
            Mode::terminal_mode_from_params(b"?47", SetMode::DecSet),
            Mode::AltScreen47(AltScreen47::Alternate)
        );
    }

    #[test]
    fn display_alt_screen47() {
        use super::super::modes::xtextscrn::AltScreen47;
        let s = format!("{}", Mode::AltScreen47(AltScreen47::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_save_cursor1048() {
        use super::super::modes::xtextscrn::SaveCursor1048;
        let s = format!(
            "{}",
            Mode::SaveCursor1048(SaveCursor1048::new(&SetMode::DecSet))
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_bracketed_paste() {
        use super::super::modes::rl_bracket::RlBracket;
        let s = format!("{}", Mode::BracketedPaste(RlBracket::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_reverse_wrap_around() {
        use super::super::modes::reverse_wrap_around::ReverseWrapAround;
        let s = format!(
            "{}",
            Mode::ReverseWrapAround(ReverseWrapAround::new(&SetMode::DecSet))
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_xt_rev_wrap2() {
        use super::super::modes::xt_rev_wrap2::XtRevWrap2;
        let s = format!("{}", Mode::XtRevWrap2(XtRevWrap2::new(&SetMode::DecSet)));
        assert_ne!(s, "");
    }

    #[test]
    fn display_synchronized_updates() {
        use super::super::modes::sync_updates::SynchronizedUpdates;
        let s = format!(
            "{}",
            Mode::SynchronizedUpdates(SynchronizedUpdates::new(&SetMode::DecSet))
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_grapheme_clustering() {
        use super::super::modes::grapheme::GraphemeClustering;
        let s = format!(
            "{}",
            Mode::GraphemeClustering(GraphemeClustering::new(&SetMode::DecSet))
        );
        assert_ne!(s, "");
    }

    #[test]
    fn display_color_scheme_reporting() {
        let s = format!(
            "{}",
            Mode::ColorSchemeReporting(ColorSchemeReporting::Enabled)
        );
        assert_ne!(s, "");
    }
}
