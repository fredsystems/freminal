// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::error::InternalStateError;
use freminal_common::{
    buffer_states::{
        cursor::CursorPos,
        ftcs::FtcsMarker,
        mode::SetMode,
        mode::{Mode, TerminalModes},
        modes::{
            MouseModeNumber, ReportMode,
            alt_sends_escape::AltSendsEscape,
            alternate_scroll::AlternateScroll,
            decanm::Decanm,
            decarm::Decarm,
            decbkm::Decbkm,
            decckm::Decckm,
            decnkm::Decnkm,
            decsclm::Decsclm,
            decscnm::ScreenInversion,
            keypad::KeypadMode,
            lnm::Lnm,
            meta_sends_escape::MetaSendsEscape,
            mouse::{MouseEncoding, MouseTrack},
            s8c1t::S8c1t,
            sync_updates::SynchronizedUpdates,
            theme::{ColorScheme, ColorSchemeReporting},
            urxvt_mouse::UrxvtMouse,
            xtextscrn::SaveCursor1048,
            xtmsewin::XtMseWin,
        },
        osc::AnsiOscType,
        terminal_output::TerminalOutput,
        window_manipulation::WindowManipulation,
        xtsave::{SavedModeKey, XtModeSelection},
    },
    cursor::CursorVisualStyle,
    host_capabilities::CommandEndModeReset,
    terminal_size::{DEFAULT_HEIGHT, DEFAULT_WIDTH},
};

use std::time::Instant;

use crate::{
    ansi::{FreminalAnsiParser, Utf8Tracker, apply_parser_mode_change},
    ansi_components::dcs::{ReplayModes, passthrough_payload_is_kitty_graphics},
    input::{FocusReport, TerminalInputPayload},
    io::{FreminalTerminalSize, PtyWrite},
};

use conv2::ValueFrom;

use super::deferred_outputs::{DeferredOutputs, Pending, ResumedOutput};
use crate::terminal_handler::{
    BatchAttention, CommandBlockClosure, InputHold, InputReportingReset, PacedProgress,
    PumpTrigger, ReclaimTrigger, TerminalHandler as NewHandler,
};

/// Deepest tmux DCS passthrough nesting `TerminalState` will process.
///
/// Top-level PTY outputs are depth 0; the payload of a top-level tmux DCS is
/// depth 1, a tmux DCS inside that is depth 2, and so on.  A payload that
/// would be processed at a depth above this limit is dropped (with a
/// payload-free debug line), so four levels of nesting work and a fifth does
/// not.  The cap bounds recursion on hostile input; real use is one level
/// (tmux inside the terminal) or two (tmux inside tmux).
const MAX_TMUX_PASSTHROUGH_DEPTH: usize = 4;

/// The input-side modes VT52 mode takes away, as they were at entry.
///
/// The handler saves and clears the modes it owns when DECANM is reset (see
/// `TerminalHandler::save_and_clear_modes_for_vt52`); the copy of LNM that
/// input encoding reads lives in [`TerminalModes`], so this is its half of
/// the same save. VT52 mode has no line feed mode, and `ESC <` puts it back.
/// DECSCNM is deliberately not saved: xterm clears its reverse-video bit on
/// entry without redrawing, so the screen stays reversed, and freminal leaves
/// reverse video as it is to match what xterm shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Vt52SavedInputModes {
    line_feed_mode: Lnm,
}

#[derive(Debug)]
pub struct TerminalState {
    pub parser: FreminalAnsiParser,
    pub modes: TerminalModes,
    pub write_tx: crossbeam_channel::Sender<PtyWrite>,
    pub leftover_data: Option<Vec<u8>>,
    pub window_commands: Vec<WindowManipulation>,

    /// LNM as it was when VT52 mode was entered; `None` in ANSI mode. RIS
    /// drops it.
    vt52_saved_input_modes: Option<Vt52SavedInputModes>,

    /// Output read while a file-transfer packet is partly applied, to be acted
    /// on once it is done.
    deferred: DeferredOutputs,

    /// The `freminal-buffer` implementation — the sole source of truth for
    /// terminal content, cursor position, and format state.
    pub handler: NewHandler,
}

impl Default for TerminalState {
    /// Creates a `TerminalState` with a disconnected (dropped-receiver) PTY write channel.
    ///
    /// This is provided solely so that the test suite can construct a `TerminalState` without
    /// a live PTY.  In production the emulator is always constructed via `TerminalState::new`
    /// with a real `Sender<PtyWrite>` wired to the PTY consumer thread.
    fn default() -> Self {
        Self::new(crossbeam_channel::unbounded().0, None)
    }
}

impl PartialEq for TerminalState {
    fn eq(&self, other: &Self) -> bool {
        self.parser == other.parser
            && self.modes == other.modes
            && self.leftover_data == other.leftover_data
    }
}

impl TerminalState {
    /// Create a new `TerminalState`.
    ///
    /// `scrollback_limit` overrides the default scrollback history size when
    /// `Some(n)` is provided.  `None` keeps the compiled-in default (10000).
    ///
    /// The terminal starts at the default grid size with an unknown cell
    /// pixel size; use [`Self::with_size`] when the real size is known at
    /// construction.
    #[must_use]
    pub fn new(
        write_tx: crossbeam_channel::Sender<PtyWrite>,
        scrollback_limit: Option<usize>,
    ) -> Self {
        Self::with_size(
            write_tx,
            scrollback_limit,
            &FreminalTerminalSize {
                width: usize::from(DEFAULT_WIDTH),
                height: usize::from(DEFAULT_HEIGHT),
                pixel_width: 0,
                pixel_height: 0,
            },
        )
    }

    /// Create a new `TerminalState` whose terminal model starts at `initial_size`.
    ///
    /// A pane's child process is told its size when it is spawned, so the model
    /// must hold the same grid from the first byte: a model that started at the
    /// default size would report that size until the first resize reached it.
    ///
    /// An axis of `0` falls back to the default width or height.  The cell
    /// pixel size is `pixel_width / width` by `pixel_height / height` and is
    /// recorded as known (so size queries answer with it) only when both
    /// results are non-zero; otherwise the cell size stays unknown until a
    /// resize carries one.
    ///
    /// `scrollback_limit` is as for [`Self::new`].
    #[must_use]
    pub fn with_size(
        write_tx: crossbeam_channel::Sender<PtyWrite>,
        scrollback_limit: Option<usize>,
        initial_size: &FreminalTerminalSize,
    ) -> Self {
        let width = if initial_size.width == 0 {
            usize::from(DEFAULT_WIDTH)
        } else {
            initial_size.width
        };
        let height = if initial_size.height == 0 {
            usize::from(DEFAULT_HEIGHT)
        } else {
            initial_size.height
        };
        // Divide by the size as given, not the fallback: a pixel size spanning
        // a grid of unknown extent says nothing about the cell.
        let cell_pixel_width = initial_size
            .pixel_width
            .checked_div(initial_size.width)
            .and_then(|px| u32::value_from(px).ok())
            .unwrap_or(0);
        let cell_pixel_height = initial_size
            .pixel_height
            .checked_div(initial_size.height)
            .and_then(|px| u32::value_from(px).ok())
            .unwrap_or(0);

        let handler = {
            let mut h = NewHandler::new(width, height)
                .with_reported_cell_size(cell_pixel_width, cell_pixel_height);
            if let Some(limit) = scrollback_limit {
                h = h.with_scrollback_limit(limit);
            }
            // Pass the PtyWrite sender directly so the handler can write
            // escape-sequence responses (DA, CPR, etc.) straight to the PTY
            // without an intermediate forwarding thread.
            h.set_write_tx(write_tx.clone());
            h
        };

        Self {
            parser: FreminalAnsiParser::new(),
            modes: TerminalModes::default(),
            write_tx,
            leftover_data: None,
            window_commands: Vec::new(),
            vt52_saved_input_modes: None,
            deferred: DeferredOutputs::default(),
            handler,
        }
    }

    #[must_use]
    pub(crate) fn cursor_visual_style(&self) -> CursorVisualStyle {
        self.handler.cursor_visual_style()
    }

    #[must_use]
    pub(crate) const fn screen_inversion(&self) -> ScreenInversion {
        self.modes.invert_screen.screen_inversion()
    }

    #[must_use]
    pub fn should_repeat_keys(&self) -> bool {
        self.modes.repeat_keys == Decarm::RepeatKey
    }

    #[must_use]
    pub(crate) const fn show_cursor(&self) -> bool {
        self.handler.show_cursor()
    }

    #[must_use]
    pub(crate) fn skip_draw_always(&self) -> bool {
        self.modes.synchronized_updates == SynchronizedUpdates::DontDraw
    }

    #[must_use]
    pub const fn win_size(&mut self) -> (usize, usize) {
        self.handler.win_size()
    }

    #[must_use]
    pub(crate) fn cursor_pos(&self) -> CursorPos {
        self.handler.cursor_pos()
    }

    pub fn set_win_size(
        &mut self,
        width: usize,
        height: usize,
        cell_pixel_width: u32,
        cell_pixel_height: u32,
    ) {
        self.handler
            .handle_resize(width, height, cell_pixel_width, cell_pixel_height);
    }

    #[must_use]
    pub(crate) const fn cursor_key_mode(&self) -> Decckm {
        self.modes.cursor_key
    }

    /// Record the terminal's effective colour scheme, pushed by the GUI.
    ///
    /// When the scheme actually changes and the application has enabled
    /// `?2031`, the change is reported unprompted with `CSI ? 997 ; Ps n`.
    /// A push that repeats the current scheme sends nothing.
    pub fn set_color_scheme(&mut self, scheme: ColorScheme) {
        if self.modes.color_scheme == scheme {
            return;
        }
        self.modes.color_scheme = scheme;
        if self.modes.color_scheme_reporting == ColorSchemeReporting::Enabled {
            self.write_color_scheme_report();
        }
    }

    /// Send `CSI ? 997 ; Ps n` describing the current colour scheme.
    fn write_color_scheme_report(&self) {
        self.handler
            .write_csi_response(self.modes.color_scheme.report_body());
    }

    /// Send the focus-change escape sequence to the PTY if focus reporting is enabled.
    ///
    /// This is purely a PTY-facing side effect; the GUI tracks the window's
    /// actual focus state itself (queried live from egui) rather than through
    /// any state owned by the terminal handler.
    pub fn send_focus_event(&mut self, focused: bool) {
        if self.modes.focus_reporting == XtMseWin::Disabled {
            return;
        }

        let report = if focused {
            FocusReport::Gained
        } else {
            FocusReport::Lost
        };

        if let Err(e) = self.write_focus_report(report) {
            error!("Failed to write focus change: {e}");
        }

        debug!("Reported focus change to terminal");
    }

    /// Sync a single `TerminalOutput` into `self.modes` when it carries a
    /// mode flag that lives in `TerminalState` rather than `TerminalHandler`.
    ///
    /// ## Mode ownership split
    ///
    /// Terminal modes are split across two layers:
    ///
    /// - **`TerminalHandler` (buffer layer)** owns modes that directly affect
    ///   buffer mutations: DECAWM, DECOM, DECLRMM, DECCOLM, alternate screen
    ///   (`XtExtscrn` / `AltScreen47`), etc.  The handler processes these
    ///   inside `process_outputs()` and updates its own internal state.
    ///   `sync_mode_flags` receives the same output list but hits the
    ///   catch-all `_ => {}` branch for these variants.  (Character-set state,
    ///   including DEC special graphics, is not a mode: it is the handler's
    ///   `CharsetState`.)
    ///
    /// - **`TerminalState.modes` (`TerminalModes`)** owns modes that affect
    ///   input encoding or GUI-visible behaviour: `cursor_key` (DECCKM),
    ///   `bracketed_paste`, `mouse_tracking`, `mouse_encoding`, `focus_reporting`
    ///   (`XtMseWin`), `repeat_keys` (DECARM), `keypad_mode` (DECPAM/DECNKM),
    ///   `invert_screen` (DECSCNM), `synchronized_updates`, `line_feed_mode`,
    ///   `backarrow_key_mode` (DECBKM), `alternate_scroll`,
    ///   `meta_sends_escape` (`?1036`), `alt_sends_escape` (`?1039`), and the
    ///   colour-scheme state (`color_scheme_reporting`, `color_scheme`).
    ///   `?45` reverse wrap and the cursor blink state are owned by the
    ///   handler alone.
    ///
    /// - **`FreminalAnsiParser.vt52_mode` / `s8c1t_mode` (parser layer)** —
    ///   DECANM, S8C1T/S7C1T and RIS also change how the parser reads the
    ///   following bytes.  The parser applies those itself, at the moment it
    ///   emits the output (so they take effect within the same read); this
    ///   function does not write them.
    ///
    /// Query variants are intercepted here: the current state is looked up
    /// and a DECRPM response is sent.
    fn sync_mode_flags(&mut self, output: &TerminalOutput) {
        match output {
            TerminalOutput::Mode(mode) => self.sync_mode(mode),
            // DSR `?996` — answered here, in stream order, because the
            // effective colour scheme is `TerminalState`-owned.
            TerminalOutput::ColorThemeReport => self.write_color_scheme_report(),
            // DECPAM (ESC =) / DECPNM (ESC >)
            TerminalOutput::ApplicationKeypadMode => {
                self.modes.keypad_mode = KeypadMode::Application;
            }
            TerminalOutput::NormalKeypadMode => {
                self.modes.keypad_mode = KeypadMode::Numeric;
            }
            // S8C1T (ESC SP G) / S7C1T (ESC SP F) — mirror the response
            // encoding into the handler.  The parser already applied its own
            // 8-bit C1 recognition when it emitted the output.
            TerminalOutput::EightBitControl => {
                self.handler.set_s8c1t_mode(S8c1t::EightBit);
            }
            TerminalOutput::SevenBitControl => {
                self.handler.set_s8c1t_mode(S8c1t::SevenBit);
            }
            // XTSAVE / XTRESTORE span the handler, the buffer and `modes`, so
            // they run here, in event order, after the handler has ignored
            // them. Handling them here also covers the tmux passthrough path.
            TerminalOutput::SaveModes(selection) => self.save_modes(selection),
            TerminalOutput::RestoreModes(selection) => self.restore_modes(selection),
            // DECSTR (CSI ! p) — soft terminal reset. The handler applies
            // its own subset of Table 5-9 of the VT510 Programmer Reference.
            // Of the `TerminalState`-owned mode fields only DECCKM (cursor
            // keys) and DECNKM (keypad) are on that table, so only those two
            // are reset here, plus `?1036` / `?1039`, which return to their
            // defaults on both resets. Mouse tracking, bracketed paste, focus
            // reporting, synchronized updates, DECSCNM and the rest of
            // `TerminalModes` are deliberately left alone: none are in
            // Table 5-9.
            //
            // This must run here, in event order, rather than as a scan over
            // the whole chunk afterwards: `CSI ! p` followed by `CSI ? 1 h`
            // in one write must leave DECCKM in application mode. Handling
            // it here also covers DECSTR arriving through the tmux
            // passthrough reparse path, which calls this same function.
            TerminalOutput::SoftReset => {
                self.modes.cursor_key = Decckm::Ansi;
                self.modes.keypad_mode = KeypadMode::Numeric;
                self.modes.meta_sends_escape = MetaSendsEscape::default();
                self.modes.alt_sends_escape = AltSendsEscape::default();
            }
            // An OSC 133 marker that closed an open command block: the shell
            // is at its prompt again, so whatever program ran under it is
            // over.  A `D` closes a block explicitly; an `A` or `N` closes
            // the previous block of its key implicitly when the shell moved
            // on without a `D`.  The reset runs for any close, tagged or not.
            // `TerminalState` runs this, not the handler, because the reset
            // spans both owners and must run in event order; it sits here
            // beside the other cross-owner mode work, and the `Ftcs` match
            // keeps the cost off every other output.  The handler has already
            // applied the marker, so its answer is current, and it is read
            // only here, so it cannot leak to a later one.  The reset also
            // runs for a marker reparsed from a tmux passthrough payload, at
            // that depth, and for a shell nested directly in the PTY (an
            // inner `bash` with its own `aid`) closing one of its own blocks:
            // that shell is at its own prompt then, so the reset is just as
            // correct.  A `D` that ends the command the shell started running
            // counts even if scrollback eviction pruned that command's block.
            //
            // Limitation: if an outer full-screen program that uses input
            // reporting forwards a nested shell's OSC 133 markers to the
            // terminal, that shell's close resets modes the outer program
            // still owns.  freminal's own shell integration does not wrap its
            // markers for passthrough, so this needs an outer program that
            // forwards them; a user who hits it turns the reset off with
            // `[shell_integration] reset_input_modes_on_command_end = false`.
            //
            // Trust: any program's marker can close a block, so any program
            // can trigger the reset.  The effect is bounded: the reset only
            // moves modes toward their defaults, which a program can already
            // do with `?1000l` and the like, and it writes nothing back to
            // the application.
            TerminalOutput::OscResponse(AnsiOscType::Ftcs(
                FtcsMarker::CommandFinished { .. }
                | FtcsMarker::PromptStart { .. }
                | FtcsMarker::NewCommand { .. },
            )) => self.reset_input_reporting_on_command_end(),
            _ => {}
        }
    }

    /// The hook for a command-end marker: run the input-reporting reset when
    /// the `D`, `A` or `N` the handler just applied closed an open block and the host
    /// capability asks for it.
    ///
    /// The closure answer is taken first whatever the capability is, so it is
    /// consumed by the `D` it belongs to.
    fn reset_input_reporting_on_command_end(&mut self) {
        let closure = self.handler.take_command_block_closure();
        if closure == CommandBlockClosure::Closed
            && self.handler.host_capabilities().command_end_mode_reset
                == CommandEndModeReset::Enabled
        {
            self.reset_input_reporting();
        }
    }

    /// The input-reporting reset: both halves, together.  This is the only
    /// way to run either.
    ///
    /// The handler half turns off modifyOtherKeys, `?7727`, `?2048` and both
    /// screens' kitty keyboard stacks; the half on `self.modes` returns mouse
    /// tracking, mouse encoding and focus reporting (`?1004`) to their
    /// defaults.  See [`InputReportingReset`] for the set and why it is that
    /// set.  Nothing is written to the application.
    fn reset_input_reporting(&mut self) {
        self.handler.reset_input_reporting();
        InputReportingReset::reset_modes(&mut self.modes);
    }

    /// XTSAVE: store the current value of each selected mode.
    ///
    /// `?1048` is the exception: it stores nothing in the slot, because saving
    /// the cursor is exactly `CSI ? 1048 h`, so that is what runs.
    fn save_modes(&mut self, selection: &XtModeSelection) {
        for &key in selection.keys() {
            if key == SavedModeKey::SavedCursor {
                self.replay_mode(Mode::SaveCursor1048(SaveCursor1048::Save));
            } else if let Some(mode) = self.handler.mode_to_save(key, &self.modes) {
                self.handler.store_saved_mode(key, mode);
            }
        }
    }

    /// XTRESTORE: put each selected mode back to its saved value.  A mode
    /// that was never saved goes to freminal's power-on default for the bare
    /// form and to its reset value for the list form.
    ///
    /// Each value is applied as if the application had sent it, side effects
    /// included: xterm's `restoremodes()` runs each mode's update hook, so
    /// restoring origin mode homes the cursor and restoring `?2048` sends a
    /// size report. `?3` is the exception: `restoremodes()` does not run a
    /// DECCOLM for it but clears the screen, homes the cursor and resizes only
    /// when the width differs, so it goes to
    /// `TerminalHandler::restore_column_mode`.
    fn restore_modes(&mut self, selection: &XtModeSelection) {
        for &key in selection.keys() {
            let mode = self.handler.mode_to_restore(key, selection);
            match mode {
                Mode::Deccolm(deccolm) if key == SavedModeKey::ColumnMode => {
                    self.handler.restore_column_mode(&deccolm);
                }
                mode => self.replay_mode(mode),
            }
        }
    }

    /// Apply `mode` through the same two steps the normal path takes: the
    /// handler, then the `TerminalState` mode flags. A mode output never
    /// queues a tmux passthrough payload, so there is nothing to drain.
    fn replay_mode(&mut self, mode: Mode) {
        let output = TerminalOutput::Mode(mode);
        self.handler.process_output_in_batch(&output);
        self.sync_mode_flags(&output);
    }

    fn sync_mode(&mut self, mode: &Mode) {
        match mode {
            // ── Query variants — respond with DECRPM ──────────
            Mode::Decckm(Decckm::Query)
            | Mode::BracketedPaste(
                freminal_common::buffer_states::modes::rl_bracket::RlBracket::Query,
            )
            | Mode::MouseMode(MouseTrack::Query(_))
            | Mode::XtMseWin(XtMseWin::Query)
            | Mode::Decscnm(freminal_common::buffer_states::modes::decscnm::Decscnm::Query)
            | Mode::Decarm(Decarm::Query)
            | Mode::SynchronizedUpdates(SynchronizedUpdates::Query)
            | Mode::Decnkm(Decnkm::Query)
            | Mode::Decbkm(Decbkm::Query)
            | Mode::MetaSendsEscape(MetaSendsEscape::Query)
            | Mode::AltSendsEscape(AltSendsEscape::Query)
            | Mode::AlternateScroll(AlternateScroll::Query)
            | Mode::ColorSchemeReporting(ColorSchemeReporting::Query) => {
                self.handle_mode_query(mode);
            }
            // ── Set/Reset variants — sync into self.modes ─────
            Mode::Decckm(v) => self.modes.cursor_key = *v,
            Mode::BracketedPaste(v) => self.modes.bracketed_paste = v.clone(),
            Mode::MouseMode(v) => self.modes.mouse_tracking = v.clone(),
            Mode::MouseEncodingMode(v) => self.modes.mouse_encoding = v.clone(),
            Mode::XtMseWin(v) => self.modes.focus_reporting = v.clone(),
            Mode::Decscnm(v) => self.modes.invert_screen = v.clone(),
            Mode::Decarm(v) => self.modes.repeat_keys = *v,
            Mode::SynchronizedUpdates(v) => self.modes.synchronized_updates = v.clone(),
            // `Lnm::Query` is excluded by the handler-owned arm below: a DECRQM
            // for LNM must not overwrite the stored state that input encoding
            // reads.
            Mode::LineFeedMode(v @ (Lnm::NewLine | Lnm::LineFeed)) => {
                self.modes.line_feed_mode = *v;
            }
            Mode::Decnkm(Decnkm::Application) => {
                self.modes.keypad_mode = KeypadMode::Application;
            }
            Mode::Decnkm(Decnkm::Numeric) => {
                self.modes.keypad_mode = KeypadMode::Numeric;
            }
            Mode::Decbkm(v) => self.modes.backarrow_key_mode = *v,
            Mode::MetaSendsEscape(v) => self.modes.meta_sends_escape = *v,
            Mode::AltSendsEscape(v) => self.modes.alt_sends_escape = *v,
            Mode::AlternateScroll(v) => self.modes.alternate_scroll = *v,
            // ── Modes handled entirely by TerminalHandler ──────
            Mode::XtExtscrn(_)
            | Mode::AltScreen47(_)
            | Mode::AltScreen1047(_)
            | Mode::SaveCursor1048(_)
            | Mode::Decawm(_)
            | Mode::Dectem(_)
            | Mode::XtCBlink(_)
            | Mode::Decom(_)
            | Mode::Deccolm(_)
            | Mode::Declrmm(_)
            | Mode::AllowColumnModeSwitch(_)
            | Mode::AllowAltScreen(_)
            | Mode::UnknownQuery { .. }
            | Mode::ApplicationEscapeKey(_)
            | Mode::InBandResizeMode(_)
            | Mode::PasteEvents(_)
            | Mode::GraphemeClustering(_)
            | Mode::Decsdm(_)
            | Mode::Decnrcm(_)
            | Mode::Irm(_)
            | Mode::PrivateColorRegisters(_)
            | Mode::Kam(_)
            | Mode::Srm(_)
            | Mode::HiliteMouseTracking(_)
            | Mode::MetaSendsEighthBit(_)
            | Mode::NumLockOverridesKeypad(_)
            | Mode::ReverseWrapAround(_)
            | Mode::XtRevWrap2(_)
            | Mode::LineFeedMode(Lnm::Query)
            | Mode::Decanm(Decanm::Query)
            | Mode::Decsclm(Decsclm::Query)
            | Mode::UrxvtMouse(UrxvtMouse::Query) => {}
            // DECANM: the handler owns the authoritative `vt52_mode` flag and
            // the parser applied its own copy when it emitted the output. Only
            // the LNM copy here changes: VT52 mode has no line feed mode, and
            // `ESC <` brings it back. DECSCNM is left alone in both directions.
            Mode::Decanm(Decanm::Vt52) => {
                if self.vt52_saved_input_modes.is_none() {
                    self.vt52_saved_input_modes = Some(Vt52SavedInputModes {
                        line_feed_mode: self.modes.line_feed_mode,
                    });
                }
                self.modes.line_feed_mode = Lnm::LineFeed;
            }
            Mode::Decanm(Decanm::Ansi) => {
                if let Some(saved) = self.vt52_saved_input_modes.take() {
                    self.modes.line_feed_mode = saved.line_feed_mode;
                }
            }
            // ── ?2031 colour-scheme reporting Set/Reset ─────────
            Mode::ColorSchemeReporting(v) => self.modes.color_scheme_reporting = *v,
            // ── Modes parsed but not yet acted on ─────────────
            Mode::NoOp | Mode::Decsclm(_) | Mode::UrxvtMouse(_) | Mode::Unknown(_) => {
                debug!("Mode not acted on by either layer: {mode}");
            }
        }
    }

    /// Handle DECRQM query variants — respond with the appropriate DECRPM.
    fn handle_mode_query(&self, mode: &Mode) {
        match mode {
            Mode::Decckm(Decckm::Query) => {
                let resp = self.modes.cursor_key.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::BracketedPaste(
                freminal_common::buffer_states::modes::rl_bracket::RlBracket::Query,
            ) => {
                let resp = self.modes.bracketed_paste.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::MouseMode(MouseTrack::Query(report_mode)) => {
                let ps = match *report_mode {
                    1005 | 1006 | 1016 => {
                        let active_enc_num = self.modes.mouse_encoding.mouse_mode_number();
                        if active_enc_num == *report_mode
                            && self.modes.mouse_encoding != MouseEncoding::X11
                        {
                            1 // set
                        } else {
                            2 // reset
                        }
                    }
                    _ => {
                        let active_num = self.modes.mouse_tracking.mouse_mode_number();
                        if active_num == *report_mode
                            && self.modes.mouse_tracking != MouseTrack::NoTracking
                        {
                            1 // set
                        } else {
                            2 // reset
                        }
                    }
                };
                let resp = format!("?{report_mode};{ps}$y");
                self.handler.write_csi_response(&resp);
            }
            Mode::XtMseWin(XtMseWin::Query) => {
                let resp = self.modes.focus_reporting.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::Decscnm(freminal_common::buffer_states::modes::decscnm::Decscnm::Query) => {
                let resp = self.modes.invert_screen.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::Decarm(Decarm::Query) => {
                let resp = self.modes.repeat_keys.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::SynchronizedUpdates(SynchronizedUpdates::Query) => {
                let resp = self.modes.synchronized_updates.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::Decnkm(Decnkm::Query) => {
                let override_mode = match self.modes.keypad_mode {
                    KeypadMode::Application => SetMode::DecSet,
                    KeypadMode::Numeric => SetMode::DecRst,
                };
                self.handler
                    .write_csi_response(&Decnkm::Application.report(Some(override_mode)));
            }
            Mode::Decbkm(Decbkm::Query) => {
                let resp = self.modes.backarrow_key_mode.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::MetaSendsEscape(MetaSendsEscape::Query) => {
                let resp = self.modes.meta_sends_escape.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::AltSendsEscape(AltSendsEscape::Query) => {
                let resp = self.modes.alt_sends_escape.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::AlternateScroll(AlternateScroll::Query) => {
                let resp = self.modes.alternate_scroll.report(None);
                self.handler.write_csi_response(&resp);
            }
            Mode::ColorSchemeReporting(ColorSchemeReporting::Query) => {
                let resp = self.modes.color_scheme_reporting.report(None);
                self.handler.write_csi_response(&resp);
            }
            _ => {}
        }
    }

    /// Parse `bytes` and act on what they hold, in pieces each ending at a
    /// `DCS tmux;` wrapper, so a mode change inside a wrapper's payload governs
    /// the bytes after it, as it does when the read ends at the wrapper.
    ///
    /// While a file-transfer packet is partly applied, or output is waiting
    /// behind one, the bytes are kept unparsed: what they mean can depend on
    /// the modes that the waiting output has yet to set, so they are parsed
    /// only when it has been acted on (see [`Self::resume_deferred_outputs`]).
    fn parse_and_process(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        loop {
            if self.defers_new_input() {
                self.deferred.push_raw(rest);
                return;
            }
            let entry_modes = ReplayModes {
                vt52_mode: self.parser.vt52_mode,
                s8c1t_mode: self.parser.s8c1t_mode,
            };
            let (parsed, consumed) = self.parser.push_through_tmux_passthrough(rest);

            // Outputs can carry whole DCS/APC/OSC payloads (clipboard text,
            // titles, notification bodies), so only their count is logged.
            trace!(outputs = parsed.len(), "parsed terminal outputs");

            self.process_parsed_outputs(&parsed, entry_modes);

            let Some(remaining) = rest.get(consumed..).filter(|r| !r.is_empty()) else {
                return;
            };
            rest = remaining;
        }
    }

    /// Apply one parsed batch in event order.
    ///
    /// Each output is applied to the handler, then to the `TerminalState`-owned
    /// mode flags, then (for `ResetDevice`) to the `TerminalState` RIS reset,
    /// before the next output is looked at.  This keeps every side effect that
    /// reads or writes state (replies, mode queries, RIS) in the order the
    /// application sent the sequences.
    ///
    /// Any tmux DCS passthrough payload an output queued is processed right
    /// after that output, before the next one, so an inner sequence takes
    /// effect at the position its wrapper occupied on the wire.  The handler's
    /// end-of-batch housekeeping is not run here: a read is processed in
    /// segments, and the caller runs it once per read (see
    /// [`Self::process_outputs_at_depth`]).
    ///
    /// `entry_modes` is the parser's DECANM / S8C1T state from before it parsed
    /// `parsed`.  Folding each output into it, in event order, tracks the mode
    /// in force at every point of the byte stream; once the batch is applied it
    /// is written back to the parser so a mode change that arrived inside a
    /// tmux passthrough payload (which the outer parser never emitted) also
    /// governs the following reads.
    ///
    /// A packet that an output in this batch leaves partly applied keeps back
    /// the outputs after it, in order, until it is done (see
    /// [`Self::resume_deferred_outputs`]); the modes are then not written back
    /// yet.
    fn process_parsed_outputs(&mut self, parsed: &[TerminalOutput], entry_modes: ReplayModes) {
        let mut wire_modes = entry_modes;
        let mut suspended = Vec::new();
        let _ = self.process_outputs_at_depth(parsed, 0, &mut wire_modes, &mut suspended);
        if !suspended.is_empty() {
            // The parser keeps the modes of the bytes it has read; the modes
            // in force here are written back once the rest has been applied.
            self.deferred.restore(suspended, wire_modes);
            return;
        }
        self.parser.vt52_mode = wire_modes.vt52_mode;
        self.parser.s8c1t_mode = wire_modes.s8c1t_mode;
    }

    /// Write as many paced chunks as the reply queue has room for, give a
    /// partly applied file-transfer packet its next step, and act on the
    /// output that waited behind it once it is done.
    pub fn pump_paced_replies(&mut self, trigger: PumpTrigger) -> PacedProgress {
        let progress = self.handler.pump_paced_replies(trigger);
        self.resume_deferred_outputs();
        progress
    }

    /// Whether bytes fed now are kept unparsed instead of acted on: output is
    /// already waiting behind a partly applied file-transfer packet, or the
    /// packet is still held.
    ///
    /// The one answer both [`Self::parse_and_process`] and callers that must
    /// know whether a byte sequence takes effect at once (a reset that is
    /// bracketed by a capture and a restore) read.
    #[must_use]
    pub(crate) fn defers_new_input(&self) -> bool {
        !self.deferred.is_empty() || self.handler.input_hold() == InputHold::Held
    }

    /// Whether output is waiting for a file-transfer packet to be applied.
    #[must_use]
    pub(crate) const fn has_deferred_outputs(&self) -> bool {
        !self.deferred.is_empty()
    }

    /// Act, in order, on the output that waited for a file-transfer packet, if
    /// the packet is done. Stops again, with the rest still waiting, if one of
    /// them leaves another packet partly applied. Notes that output was acted
    /// on, for [`Self::take_resumed_output`].
    ///
    /// The bytes that were read while waiting are parsed only after the
    /// outputs before them are applied, so they are read under the modes those
    /// outputs left the parser in.
    pub(crate) fn resume_deferred_outputs(&mut self) {
        if self.deferred.is_empty() || self.handler.input_hold() == InputHold::Held {
            return;
        }
        let (items, mut wire_modes) = self.deferred.take();
        if !items.is_empty() {
            let mut suspended = Vec::new();
            let mut items = items.into_iter();
            for item in items.by_ref() {
                let hold = match item {
                    Pending::Outputs { outputs, depth } => self.process_outputs_at_depth(
                        &outputs,
                        depth,
                        &mut wire_modes,
                        &mut suspended,
                    ),
                    Pending::Payload { bytes, depth } => {
                        self.process_payload_bytes(&bytes, depth, &mut wire_modes, &mut suspended)
                    }
                };
                if hold == InputHold::Held {
                    break;
                }
            }
            suspended.extend(items);
            if suspended.is_empty() {
                self.parser.vt52_mode = wire_modes.vt52_mode;
                self.parser.s8c1t_mode = wire_modes.s8c1t_mode;
            } else {
                self.deferred.restore(suspended, wire_modes);
            }
        }
        if !self.deferred.has_outputs() {
            let raw = self.deferred.take_raw();
            self.parse_and_process(&raw);
        }
        // The resumed output is a batch of its own: rows it renumbered must
        // reach the reflow log before the consumer builds a snapshot.
        self.handler.record_scroll_reflow_remap();
        self.window_commands
            .extend(self.handler.take_window_commands());
        // Held output can turn entries away like a fresh read can, and the
        // pump that resumes it is not a read, so it needs the same
        // constant-time backstop `handle_incoming_data` ends with. Its bytes
        // were counted toward the work bound when they were read, so none are
        // added here.
        self.handler
            .reclaim_clusters_if_due(ReclaimTrigger::AfterOutput);
        self.deferred.note_resumed();
    }

    /// End file transfer for a program that has ended, and act on all the
    /// output that waited behind a partly applied packet, now.
    ///
    /// The held file fails and every session ends (staged files are deleted,
    /// prompts withdrawn; no new replies are sent, and replies already queued
    /// drain to the closed PTY), and OSC 5113 is ignored from here on. An image
    /// request waiting for the user has its prompt withdrawn and is dropped
    /// unanswered, and later ones are refused without a prompt. With
    /// nothing able to hold during this call, one pass acts on the waiting
    /// outputs in order and then parses the bytes that waited, so what the
    /// program printed last reaches the screen and the waiting work is emptied.
    ///
    /// Safe to call again, and usually there is nothing left to do. But a
    /// change of the host's file-transmission policy lets a later image request
    /// ask the user and hold output once more. A caller that still feeds output
    /// after such a change must call this again whenever output is held.
    pub(crate) fn finish_deferred_work(&mut self) {
        self.handler.end_file_transfers_exited();
        self.handler.end_image_consent_exited();
        self.resume_deferred_outputs();
        self.window_commands
            .extend(self.handler.take_window_commands());
    }

    /// Whether output that had waited was acted on since this was last asked.
    pub(crate) const fn take_resumed_output(&mut self) -> ResumedOutput {
        self.deferred.take_resumed()
    }

    /// Apply `outputs` in event order at tmux nesting `depth`.
    ///
    /// Top-level PTY outputs are depth 0.  The payload of a tmux DCS found at
    /// depth `d` is processed at depth `d + 1`.  A payload that would be
    /// processed at a depth above [`MAX_TMUX_PASSTHROUGH_DEPTH`] is dropped
    /// with a payload-free debug line, and a dropped kitty graphics payload is
    /// reported to the handler as a dropped command.
    ///
    /// For each output: (a) the handler applies it, (b) the `TerminalState`
    /// mode flags are synced, (c) `ResetDevice` applies the `TerminalState`
    /// RIS reset, and only then (d) the tmux payloads the handler queued while
    /// applying it are drained.  Each payload is parsed with a **fresh**
    /// [`FreminalAnsiParser`] seeded with `wire_modes`, the DECANM / S8C1T mode
    /// in force at that output's position in the byte stream (not the outer
    /// parser's end-of-read mode): a payload is a complete sequence, so it
    /// must neither splice into nor leave residue in whatever sequence the
    /// outer parser is part-way through.
    ///
    /// Returns [`InputHold::Held`] when a file-transfer command, here or in a
    /// tmux payload one of the outputs carried, left a packet partly applied.
    /// The work after it is not done: it is added to `suspended`, innermost
    /// first, for the caller to keep and for [`Self::resume_deferred_outputs`]
    /// to run, with the wire modes as they stand at that point.
    fn process_outputs_at_depth(
        &mut self,
        outputs: &[TerminalOutput],
        depth: usize,
        wire_modes: &mut ReplayModes,
        suspended: &mut Vec<Pending>,
    ) -> InputHold {
        for (index, output) in outputs.iter().enumerate() {
            if matches!(output, TerminalOutput::OscResponse(_)) {
                // The handler answers colour queries that depend on what is
                // drawn, and DECSCNM lives here: hand it the state as it
                // stands at this output.
                self.handler.set_screen_inversion(self.screen_inversion());
            }
            self.handler.process_output_in_batch(output);
            self.sync_mode_flags(output);
            if matches!(output, TerminalOutput::ResetDevice) {
                // The parser's in-flight sequence, `leftover_data` and queued
                // window commands belong to bytes after the RIS and survive it.
                self.apply_state_reset();
            }
            apply_parser_mode_change(
                output,
                &mut wire_modes.vt52_mode,
                &mut wire_modes.s8c1t_mode,
            );
            // Plain output reads this one field and goes on.
            if self.handler.batch_attention() == BatchAttention::Needed
                && self.attend_to_batch(depth, wire_modes, suspended) == InputHold::Held
            {
                if let Some(rest) = outputs.get(index + 1..).filter(|rest| !rest.is_empty()) {
                    suspended.push(Pending::Outputs {
                        outputs: rest.to_vec(),
                        depth,
                    });
                }
                return InputHold::Held;
            }
        }
        InputHold::Flowing
    }

    /// The work that follows an output the handler flagged: run the tmux
    /// payloads it queued, then ask whether a file-transfer packet is still
    /// partly applied. Kept out of line so that plain output never pays for it.
    ///
    /// The flag is cleared before the payloads run, so work a payload flags
    /// for itself is not lost, and set again while a hold is outstanding.
    #[inline(never)]
    fn attend_to_batch(
        &mut self,
        depth: usize,
        wire_modes: &mut ReplayModes,
        suspended: &mut Vec<Pending>,
    ) -> InputHold {
        self.handler.clear_batch_attention();
        let hold = if self.process_tmux_passthrough_queue(depth, wire_modes, suspended)
            == InputHold::Held
        {
            InputHold::Held
        } else {
            self.handler.input_hold()
        };
        if hold == InputHold::Held {
            self.handler.require_batch_attention();
        }
        hold
    }

    /// Drain the handler's tmux passthrough queue and process each payload
    /// through a fresh parser, one nesting level below `depth`.
    ///
    /// See [`Self::process_outputs_at_depth`] for the depth semantics and for
    /// what a hold inside a payload leaves in `suspended`: the rest of that
    /// payload, then the payloads queued after it.
    fn process_tmux_passthrough_queue(
        &mut self,
        depth: usize,
        wire_modes: &mut ReplayModes,
        suspended: &mut Vec<Pending>,
    ) -> InputHold {
        let queued = self.handler.take_tmux_passthrough_queue();
        let mut payloads = queued.into_iter();
        while let Some(payload) = payloads.next() {
            let payload_depth = depth + 1;
            if payload_depth > MAX_TMUX_PASSTHROUGH_DEPTH {
                debug!(
                    "tmux passthrough payload dropped: nesting depth {payload_depth} exceeds {MAX_TMUX_PASSTHROUGH_DEPTH} ({} bytes)",
                    payload.len()
                );
                // The payload is never parsed, so a kitty graphics chunk in it
                // is missing from the stream: tell the handler, at the point
                // the payload would have run, so an open transfer is abandoned.
                if passthrough_payload_is_kitty_graphics(&payload, *wire_modes) {
                    self.handler
                        .process_output_in_batch(&TerminalOutput::KittyGraphicsDropped);
                }
                continue;
            }
            if self.process_payload_bytes(&payload, payload_depth, wire_modes, suspended)
                == InputHold::Held
            {
                suspended.extend(payloads.map(|bytes| Pending::Payload {
                    bytes,
                    depth: payload_depth,
                }));
                return InputHold::Held;
            }
        }
        InputHold::Flowing
    }

    /// Parse one tmux payload with a fresh parser seeded with `wire_modes`, and
    /// process it at nesting `depth`, a piece at a time (each ends at a nested
    /// wrapper). A hold leaves what is after it in `suspended`.
    fn process_payload_bytes(
        &mut self,
        payload: &[u8],
        depth: usize,
        wire_modes: &mut ReplayModes,
        suspended: &mut Vec<Pending>,
    ) -> InputHold {
        let mut parser = FreminalAnsiParser::new();
        let mut rest = payload;
        loop {
            parser.vt52_mode = wire_modes.vt52_mode;
            parser.s8c1t_mode = wire_modes.s8c1t_mode;
            let (inner, consumed) = parser.push_through_tmux_passthrough(rest);
            trace!(outputs = inner.len(), "parsed tmux passthrough outputs");
            let hold = self.process_outputs_at_depth(&inner, depth, wire_modes, suspended);
            let remaining = rest.get(consumed..).filter(|r| !r.is_empty());
            if hold == InputHold::Held {
                if let Some(remaining) = remaining {
                    suspended.push(Pending::Payload {
                        bytes: remaining.to_vec(),
                        depth,
                    });
                }
                return InputHold::Held;
            }
            let Some(remaining) = remaining else {
                return InputHold::Flowing;
            };
            rest = remaining;
        }
    }

    /// RIS (ESC c) — reset the state that lives in `TerminalState`.
    ///
    /// The handler has already reset all buffer-level state when it processed
    /// `ResetDevice`.  This resets only what `TerminalState` itself owns, and
    /// only the part of it that RIS reaches:
    ///
    /// - `modes` return to their defaults, **except** `color_scheme`, which
    ///   is GUI-pushed state that is re-pushed only when it next changes
    ///   (`?2031` reporting itself returns to disabled);
    /// - the parser is **not** touched: it reset its own `vt52_mode` and
    ///   `s8c1t_mode` when it emitted `ResetDevice`, and its in-flight sequence
    ///   and pending data belong to bytes that follow the RIS;
    /// - `leftover_data` is kept for the same reason (it holds a split UTF-8
    ///   character that follows the RIS);
    /// - `window_commands` is kept: those events were already emitted and are
    ///   in transit to the GUI.
    ///
    /// `write_tx` is preserved (user configuration).
    fn apply_state_reset(&mut self) {
        let color_scheme = self.modes.color_scheme;
        self.modes = TerminalModes {
            color_scheme,
            ..TerminalModes::default()
        };
        self.vt52_saved_input_modes = None;
    }

    /// Route the settled consent request `id` to its owner, and move the
    /// window commands the owner queued in answer (a permitted kitty clipboard
    /// read goes to the GUI) to the shared queue the GUI drains.
    ///
    /// The handler's own queue is otherwise emptied only after incoming data,
    /// so without this a command queued by an answer would wait for the next
    /// byte of output.
    pub fn deliver_consent(
        &mut self,
        id: freminal_common::buffer_states::consent::ConsentId,
        answer: freminal_common::buffer_states::consent::ConsentAnswer,
    ) -> crate::terminal_handler::ConsentReceipt {
        let receipt = self.handler.deliver_consent(id, answer);
        self.window_commands
            .extend(self.handler.take_window_commands());
        receipt
    }

    /// Process one chunk of raw PTY bytes through the full terminal pipeline.
    ///
    /// ## Pipeline stages
    ///
    /// 1. **UTF-8 reassembly** — prepends any bytes saved from the previous
    ///    call (`leftover_data`) that form an incomplete multi-byte sequence.
    ///
    /// 2. **Tail scan** — scans at most the last 3 bytes of the combined buffer
    ///    looking for a UTF-8 leading byte whose declared sequence length extends
    ///    past the end of the buffer.  If found, those bytes are split off and
    ///    stored in `leftover_data` for the next call.  This is O(1) — no
    ///    full-buffer clone is required.
    ///
    /// 3. **Parser** — feeds the complete (non-trailing) bytes to
    ///    `FreminalAnsiParser::push()`, which produces a `Vec<TerminalOutput>`.
    ///    The parser applies a DECANM / S8C1T / S7C1T / RIS mode change itself as
    ///    it emits the output, so the rest of the same read is parsed under the
    ///    new mode.
    ///
    /// 4. **Event-order processing** — a single pass over the parsed outputs.
    ///    For each `TerminalOutput` item, in order: the handler applies it to
    ///    the buffer (text insertion, cursor movement, erase operations, mode
    ///    changes, replies, etc.); the `TerminalState`-owned mode flags are
    ///    synced (mouse tracking, bracketed paste, focus reporting, etc.); if
    ///    the item is `ResetDevice` (ESC c), the `TerminalState` RIS reset runs
    ///    at that point (modes other than the theme state; `leftover_data`, the
    ///    parser's in-flight sequence and queued window commands survive); and finally
    ///    any DCS tmux passthrough payload the item queued is parsed with a
    ///    fresh parser and processed the same way, recursively, up to
    ///    `MAX_TMUX_PASSTHROUGH_DEPTH` levels, before the next item is looked
    ///    at.  The handler's end-of-batch
    ///    housekeeping runs once after the last top-level item.
    ///
    /// 5. **Window commands** — drains the handler's `window_commands` queue
    ///    into `self.window_commands` so the GUI's `handle_window_manipulation`
    ///    drain loop can pick them up on the next frame.
    pub fn handle_incoming_data(&mut self, incoming: &[u8]) {
        debug!("Handling Incoming Data");
        // Only the length is logged: the bytes are program output and can
        // carry clipboard, title, notification or file content.
        trace!(bytes = incoming.len(), "PTY data received");
        // Once per call: the end-of-output cluster sweep is held back until
        // enough input has gone by since the last one.
        self.handler.note_output_bytes(incoming.len());
        let now = Instant::now();

        // Reassemble with any leftover bytes from a split UTF-8 sequence.
        let mut incoming = self.leftover_data.take().map_or_else(
            || incoming.to_vec(),
            |leftover_data| {
                debug!("We have leftover data: {} bytes", leftover_data.len());
                let mut new_data = Vec::with_capacity(leftover_data.len() + incoming.len());
                new_data.extend_from_slice(&leftover_data);
                new_data.extend_from_slice(incoming);
                trace!("Reassembled buffer: {} bytes", new_data.len());
                self.leftover_data = None;
                new_data
            },
        );

        // Strip any trailing incomplete UTF-8 sequence and save it for next time.
        //
        // A UTF-8 sequence is at most 4 bytes, so any split can leave at most
        // 3 trailing bytes that are part of an incomplete sequence.  We scan
        // only the tail — no full-buffer clone required.
        //
        // The algorithm:
        //   1. Walk backwards over the last 3 bytes (or fewer if the buffer is
        //      shorter) looking for a non-continuation byte (i.e. a leading byte
        //      of a multi-byte sequence: 0xC0–0xFF) that starts a sequence whose
        //      declared length extends past the end of the buffer.
        //   2. If we find such a byte, everything from that position onwards is
        //      the incomplete tail; split it off.
        //   3. If every byte in the tail is a valid ASCII byte or a complete
        //      sequence we leave the buffer unchanged — no allocation at all.
        let split_at: Option<usize> = {
            let len = incoming.len();
            // Scan at most the last 3 bytes (max continuation bytes in UTF-8).
            let scan_start = len.saturating_sub(3);
            let mut found = None;
            for i in (scan_start..len).rev() {
                let b = incoming[i];
                // Leading byte of a 2-byte sequence: 110x xxxx
                // Leading byte of a 3-byte sequence: 1110 xxxx
                // Leading byte of a 4-byte sequence: 1111 0xxx
                let seq_len = if b & 0b1110_0000 == 0b1100_0000 {
                    2
                } else if b & 0b1111_0000 == 0b1110_0000 {
                    3
                } else if b & 0b1111_1000 == 0b1111_0000 {
                    4
                } else {
                    // ASCII or continuation byte — not a leading byte, keep scanning.
                    continue;
                };
                // If the declared sequence extends past the end of the buffer,
                // this leading byte begins an incomplete sequence -- held back
                // only when what is there is a well-formed prefix. An
                // ill-formed tail (`E0 84`: `E0` needs `A0`-`BF` next) is not
                // a character in progress and is processed now, so a C1 byte
                // in it acts under S8C1T without waiting for another read.
                if i + seq_len > len && Utf8Tracker::is_incomplete_prefix(&incoming[i..]) {
                    found = Some(i);
                }
                // Whether or not it's incomplete we stop scanning: a leading byte
                // can only appear once per sequence.
                break;
            }
            found
        };

        if let Some(split) = split_at {
            let leftover_bytes = incoming.split_off(split);
            match self.leftover_data {
                Some(ref mut self_leftover) => {
                    self_leftover.splice(0..0, leftover_bytes);
                }
                None => self.leftover_data = Some(leftover_bytes),
            }
        }

        // The read is parsed in pieces, each ending at a `DCS tmux;` wrapper,
        // so a mode change inside a wrapper's payload governs the bytes after
        // it, as it does when the read ends at the wrapper.
        self.parse_and_process(&incoming);

        // Rows renumbered by scrolling during the batch leave one pending
        // translation in the buffer; move it into the reflow log once, so the
        // batch is one entry however many lines it scrolled.
        self.handler.record_scroll_reflow_remap();

        // Drain window commands queued by the new handler into the shared vec
        // so that the GUI's existing drain loop in handle_window_manipulation
        // can consume them.
        self.window_commands
            .extend(self.handler.take_window_commands());

        // Once per call, never per cell: a flood that never lets the idle
        // tick fire must still recover table room once the table has turned
        // an entry away. A sweep changes no cell's text, so no snapshot or
        // dirty state follows from it.
        self.handler
            .reclaim_clusters_if_due(ReclaimTrigger::AfterOutput);

        let elapsed = now.elapsed();
        if elapsed.as_millis() > 0 {
            debug!("Data processing time: {}ms", elapsed.as_millis());
        } else {
            debug!("Data processing time: {}μs", elapsed.as_micros());
        }

        debug!("Finished handling incoming data");
    }

    /// Write a focus report to the terminal, framed in the application's
    /// current S8C1T mode.
    ///
    /// # Errors
    /// Will return an error if the PTY write channel is closed
    fn write_focus_report(&self, report: FocusReport) -> Result<(), InternalStateError> {
        let bytes = match report.encode(*self.handler.s8c1t_mode()) {
            TerminalInputPayload::Single(c) => vec![c],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        };
        self.write_tx
            .send(PtyWrite::Write(bytes))
            .map_err(|e| InternalStateError::PtySendFailed(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::decscnm::Decscnm;
    use freminal_common::buffer_states::window_manipulation::TitleStackTarget;

    // ── Starting size ──────────────────────────────────────────────

    /// A state built at `size`, and the receiver of everything it writes to the PTY.
    fn state_with_size(
        size: &FreminalTerminalSize,
    ) -> (TerminalState, crossbeam_channel::Receiver<PtyWrite>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (TerminalState::with_size(tx, None, size), rx)
    }

    /// Feed `bytes` and return everything written to the PTY meanwhile.
    fn feed(
        state: &mut TerminalState,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        bytes: &[u8],
    ) -> Vec<u8> {
        state.handle_incoming_data(bytes);
        rx.try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .flatten()
            .collect()
    }

    /// An 80x24 grid of 9x17 pixel cells, as the whole-window pixel size.
    fn size_80x24_cells_9x17() -> FreminalTerminalSize {
        FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 80 * 9,
            pixel_height: 24 * 17,
        }
    }

    #[test]
    fn with_size_starts_the_grid_at_the_given_size() {
        let (mut state, _rx) = state_with_size(&size_80x24_cells_9x17());
        assert_eq!(state.win_size(), (80, 24));
    }

    #[test]
    fn with_size_zero_axes_fall_back_to_the_default_grid() {
        let default = (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT));
        let zero_axis = |width, height| FreminalTerminalSize {
            width,
            height,
            pixel_width: 0,
            pixel_height: 0,
        };

        let (mut both, _rx) = state_with_size(&zero_axis(0, 0));
        assert_eq!(both.win_size(), default);

        let (mut no_width, _rx) = state_with_size(&zero_axis(0, 24));
        assert_eq!(no_width.win_size(), (default.0, 24));

        let (mut no_height, _rx) = state_with_size(&zero_axis(80, 0));
        assert_eq!(no_height.win_size(), (80, default.1));
    }

    #[test]
    fn new_starts_at_the_default_grid_with_an_unknown_cell_size() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        assert_eq!(
            state.win_size(),
            (usize::from(DEFAULT_WIDTH), usize::from(DEFAULT_HEIGHT))
        );
        assert_eq!(feed(&mut state, &rx, b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());
    }

    #[test]
    fn with_size_answers_size_queries_with_the_given_size_before_any_resize() {
        let (mut state, rx) = state_with_size(&size_80x24_cells_9x17());

        // CSI 14 t: text area in pixels, height then width (24 x 17, 80 x 9).
        assert_eq!(
            feed(&mut state, &rx, b"\x1b[14t"),
            b"\x1b[4;408;720t".to_vec()
        );
        // CSI 16 t: cell size in pixels, height then width.
        assert_eq!(feed(&mut state, &rx, b"\x1b[16t"), b"\x1b[6;17;9t".to_vec());
        // CSI 18 t: text area in characters, rows then columns.
        assert_eq!(
            feed(&mut state, &rx, b"\x1b[18t"),
            b"\x1b[8;24;80t".to_vec()
        );
    }

    #[test]
    fn with_size_and_no_pixel_size_leaves_the_cell_size_unknown() {
        let (mut state, rx) = state_with_size(&FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 0,
            pixel_height: 0,
        });

        assert_eq!(state.win_size(), (80, 24));
        assert_eq!(feed(&mut state, &rx, b"\x1b[14t"), b"\x1b[4;0;0t".to_vec());
        assert_eq!(feed(&mut state, &rx, b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());
        assert_eq!(
            feed(&mut state, &rx, b"\x1b[18t"),
            b"\x1b[8;24;80t".to_vec()
        );
    }

    #[test]
    fn with_size_and_one_zero_pixel_axis_leaves_the_cell_size_unknown() {
        let (mut state, rx) = state_with_size(&FreminalTerminalSize {
            width: 80,
            height: 24,
            pixel_width: 80 * 9,
            pixel_height: 0,
        });
        assert_eq!(feed(&mut state, &rx, b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());
    }

    #[test]
    fn with_size_and_a_zero_grid_axis_leaves_the_cell_size_unknown() {
        // A pixel size over a grid of unknown width gives no cell width.
        let (mut state, rx) = state_with_size(&FreminalTerminalSize {
            width: 0,
            height: 24,
            pixel_width: 720,
            pixel_height: 24 * 17,
        });
        assert_eq!(feed(&mut state, &rx, b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());
    }

    #[test]
    fn with_size_cell_size_is_replaced_by_the_first_resize() {
        let (mut state, rx) = state_with_size(&size_80x24_cells_9x17());
        state.set_win_size(100, 30, 10, 20);
        assert_eq!(
            feed(&mut state, &rx, b"\x1b[16t"),
            b"\x1b[6;20;10t".to_vec()
        );
        assert_eq!(state.win_size(), (100, 30));
    }

    // ── Bounded trace logging ──────────────────────────────────────

    #[test]
    fn a_large_dcs_is_traced_by_count_and_never_by_content() {
        let mut bytes = b"\x1bPz".to_vec();
        bytes.extend(std::iter::repeat_n(b'~', 100 * 1024));
        bytes.extend_from_slice(b"\x1b\\");

        let mut state = TerminalState::default();
        let events = crate::log_capture::capture(|| state.handle_incoming_data(&bytes));

        assert!(
            events
                .iter()
                .any(|(level, text)| *level == tracing::Level::TRACE
                    && text.contains("parsed terminal outputs")),
            "the parse must have been traced: {events:?}"
        );
        for (_, text) in &events {
            assert!(
                text.len() <= 1024,
                "unbounded log event: {} bytes",
                text.len()
            );
            assert!(
                !text.contains("~~~~"),
                "log event holds DCS content: {text}"
            );
        }
    }

    // ── TerminalState::default and PartialEq ────────────────────────────────

    #[test]
    fn terminal_state_default_constructs_without_panic() {
        let state = TerminalState::default();
        // Should have fresh parser, default modes, no leftover data
        assert!(state.leftover_data.is_none());
    }

    #[test]
    fn terminal_state_partial_eq_two_fresh_states_are_equal() {
        let a = TerminalState::default();
        let b = TerminalState::default();
        assert_eq!(a, b);
    }

    #[test]
    fn terminal_state_partial_eq_leftover_data_differs() {
        let mut a = TerminalState::default();
        let b = TerminalState::default();
        a.leftover_data = Some(vec![0xC3]); // incomplete UTF-8
        assert_ne!(a, b);
    }

    // ── VT52 entry and the input-side modes ─────────────────────────────────

    #[test]
    fn ris_in_vt52_drops_the_saved_input_modes() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[?5h\x1b[20h\x1b[?2l");
        assert!(state.vt52_saved_input_modes.is_some());
        assert_eq!(state.modes.invert_screen, Decscnm::ReverseDisplay);

        // `ESC c` is ignored by the parser in VT52 mode, so RIS there is
        // reachable only as a parsed output.
        state.process_parsed_outputs(
            &[TerminalOutput::ResetDevice],
            ReplayModes {
                vt52_mode: Decanm::Vt52,
                s8c1t_mode: S8c1t::SevenBit,
            },
        );

        assert!(state.vt52_saved_input_modes.is_none());
        assert_eq!(state.modes.invert_screen, Decscnm::NormalDisplay);
        assert_eq!(state.modes.line_feed_mode, Lnm::LineFeed);
        // With the save gone, a later DECANM set restores nothing.
        state.sync_mode_flags(&TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi)));
        assert_eq!(state.modes.invert_screen, Decscnm::NormalDisplay);
        assert_eq!(state.modes.line_feed_mode, Lnm::LineFeed);
    }

    #[test]
    fn vt52_entry_and_exit_leave_reverse_video_alone() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[?5h");

        state.sync_mode_flags(&TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52)));
        assert_eq!(state.modes.invert_screen, Decscnm::ReverseDisplay);

        state.sync_mode_flags(&TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi)));
        assert_eq!(state.modes.invert_screen, Decscnm::ReverseDisplay);
    }

    #[test]
    fn entering_vt52_twice_keeps_the_first_saved_input_modes() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[?5h\x1b[20h");
        let vt52 = TerminalOutput::Mode(Mode::Decanm(Decanm::Vt52));
        state.sync_mode_flags(&vt52);
        state.sync_mode_flags(&vt52);

        state.sync_mode_flags(&TerminalOutput::Mode(Mode::Decanm(Decanm::Ansi)));

        assert_eq!(state.modes.line_feed_mode, Lnm::NewLine);
    }

    // ── sync_mode_flags with NoOp/Unknown ───────────────────────────────────

    #[test]
    fn sync_mode_flags_noop_mode_does_not_panic() {
        use freminal_common::buffer_states::mode::Mode;
        let mut state = TerminalState::default();
        let output = TerminalOutput::Mode(Mode::NoOp);
        // Must not panic
        state.sync_mode_flags(&output);
    }

    #[test]
    fn sync_mode_flags_unknown_mode_does_not_panic() {
        use freminal_common::buffer_states::mode::Mode;
        use freminal_common::buffer_states::modes::unknown::{ModeNamespace, UnknownMode};
        let mut state = TerminalState::default();
        let unknown = UnknownMode::new(b"9999", SetMode::DecSet, ModeNamespace::Dec);
        let output = TerminalOutput::Mode(Mode::Unknown(unknown));
        state.sync_mode_flags(&output);
    }

    #[test]
    fn sync_mode_flags_application_keypad_mode() {
        use freminal_common::buffer_states::modes::keypad::KeypadMode;
        let mut state = TerminalState::default();
        state.sync_mode_flags(&TerminalOutput::ApplicationKeypadMode);
        assert_eq!(state.modes.keypad_mode, KeypadMode::Application);
    }

    #[test]
    fn sync_mode_flags_normal_keypad_mode() {
        use freminal_common::buffer_states::modes::keypad::KeypadMode;
        let mut state = TerminalState::default();
        state.sync_mode_flags(&TerminalOutput::ApplicationKeypadMode);
        state.sync_mode_flags(&TerminalOutput::NormalKeypadMode);
        assert_eq!(state.modes.keypad_mode, KeypadMode::Numeric);
    }

    // ── DECSTR (CSI ! p) — soft terminal reset, TerminalState-owned modes ──

    #[test]
    fn decstr_resets_decckm_and_keypad_mode() {
        use freminal_common::buffer_states::modes::keypad::KeypadMode;
        let mut state = TerminalState::default();

        // Put DECCKM (cursor keys) and DECNKM (keypad) into their non-default
        // "application" states.
        state.modes.cursor_key = Decckm::Application;
        state.modes.keypad_mode = KeypadMode::Application;

        state.handle_incoming_data(b"\x1b[!p");

        assert_eq!(
            state.modes.cursor_key,
            Decckm::Ansi,
            "DECSTR must reset DECCKM to Normal (Ansi)"
        );
        assert_eq!(
            state.modes.keypad_mode,
            KeypadMode::Numeric,
            "DECSTR must reset DECNKM to Numeric characters"
        );
    }

    #[test]
    fn decstr_does_not_reset_unrelated_modes() {
        use freminal_common::buffer_states::modes::mouse::MouseTrack;
        let mut state = TerminalState::default();

        // Mouse tracking is not in Table 5-9; DECSTR must leave it alone.
        state.modes.mouse_tracking = MouseTrack::XtMseX11;
        state.modes.bracketed_paste =
            freminal_common::buffer_states::modes::rl_bracket::RlBracket::Enabled;

        state.handle_incoming_data(b"\x1b[!p");

        assert_eq!(
            state.modes.mouse_tracking,
            MouseTrack::XtMseX11,
            "DECSTR must not reset mouse tracking"
        );
        assert_eq!(
            state.modes.bracketed_paste,
            freminal_common::buffer_states::modes::rl_bracket::RlBracket::Enabled,
            "DECSTR must not reset bracketed paste"
        );
    }

    // ── leftover UTF-8 reassembly ────────────────────────────────────────────

    #[test]
    fn handle_incoming_data_reassembles_split_utf8() {
        // Split a 2-byte UTF-8 sequence (é = 0xC3 0xA9) across two calls.
        // First call: send just the leading byte 0xC3 (incomplete sequence).
        // Second call: send the continuation byte 0xA9 + a plain ASCII 'A'.
        let mut state = TerminalState::default();

        // Call 1: leading byte of 2-byte UTF-8 → should be saved as leftover
        state.handle_incoming_data(&[0xC3]);
        assert_eq!(
            state.leftover_data,
            Some(vec![0xC3]),
            "leading byte should be held as leftover"
        );

        // Call 2: continuation + 'A' → should prepend leftover and process "é A"
        state.handle_incoming_data(&[0xA9, b'A']);
        assert!(
            state.leftover_data.is_none(),
            "leftover should be cleared after reassembly"
        );
    }

    #[test]
    fn an_ill_formed_utf8_tail_is_processed_now() {
        // `84` cannot continue `E0`, so the tail is not held back: under
        // S8C1T the `84` is IND in this read.
        let mut state = TerminalState::default();
        let before = state.handler.cursor_pos();
        state.handle_incoming_data(b"\x1b G\xe0\x84");
        assert!(state.leftover_data.is_none(), "nothing is held back");
        assert_eq!(state.handler.cursor_pos().y, before.y + 1, "IND moved down");
    }

    #[test]
    fn a_well_formed_incomplete_utf8_tail_is_held_back() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b G\xf0\x9f");
        assert_eq!(state.leftover_data, Some(vec![0xF0, 0x9F]));
        state.handle_incoming_data(b"\x98\x80");
        assert!(state.leftover_data.is_none());
    }

    #[test]
    fn handle_incoming_data_ascii_only_no_leftover() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"Hello");
        assert!(state.leftover_data.is_none());
    }

    // ══════════════════════════════════════════════════════════════════════════
    //  Coverage gap tests
    // ══════════════════════════════════════════════════════════════════════════

    // ── Line 201: send_focus_event write failure ─────────────────────────────
    #[test]
    fn send_focus_event_write_failure_does_not_panic() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut state = TerminalState::new(tx, None);
        // Enable focus reporting
        state.modes.focus_reporting = XtMseWin::Enabled;
        // Drop receiver to cause write failure
        drop(rx);
        // Must not panic — error is logged but not propagated
        state.send_focus_event(true);
        state.send_focus_event(false);
    }

    // ── CSI Ps u with parameters is ignored ─────────────────────────────────
    #[test]
    fn csi_ps_u_with_parameter_does_not_restore_cursor() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[3;4H\x1b7\x1b[10;10H");
        let moved = state.cursor_pos();
        assert_eq!((moved.x, moved.y), (9, 9));

        state.handle_incoming_data(b"\x1b[1u");
        let after = state.cursor_pos();
        assert_eq!((after.x, after.y), (9, 9), "CSI 1 u must not restore");

        state.handle_incoming_data(b"\x1b[u");
        let restored = state.cursor_pos();
        assert_eq!((restored.x, restored.y), (3, 2), "CSI u must restore");
    }

    // ── Lines 372-378: Mouse mode query DECRPM for encoding modes ───────────
    #[test]
    fn handle_mode_query_mouse_encoding_1006_set() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        // Set mouse encoding to SGR (mode 1006)
        state.modes.mouse_encoding = MouseEncoding::Sgr;
        // Query mode 1006 — should report "set" (ps=1)
        state.sync_mode_flags(&TerminalOutput::Mode(Mode::MouseMode(MouseTrack::Query(
            1006,
        ))));
        let msg = rx.try_recv().expect("should have received DECRPM response");
        match msg {
            PtyWrite::Write(bytes) => {
                let resp = String::from_utf8(bytes).expect("valid UTF-8");
                assert!(resp.contains("1006;1"), "Expected set (;1), got: {resp:?}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => panic!("unexpected resize"),
        }
    }

    #[test]
    fn handle_mode_query_mouse_encoding_1005_reset() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        // Default mouse encoding is X11 (mode 0)
        // Query mode 1005 — should report "reset" (ps=2) since encoding is X11
        state.sync_mode_flags(&TerminalOutput::Mode(Mode::MouseMode(MouseTrack::Query(
            1005,
        ))));
        let msg = rx.try_recv().expect("should have received DECRPM response");
        match msg {
            PtyWrite::Write(bytes) => {
                let resp = String::from_utf8(bytes).expect("valid UTF-8");
                assert!(
                    resp.contains("1005;2"),
                    "Expected reset (;2), got: {resp:?}"
                );
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => panic!("unexpected resize"),
        }
    }

    #[test]
    fn handle_mode_query_mouse_encoding_1016_set() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        // Set mouse encoding to SgrPixels (mode 1016)
        state.modes.mouse_encoding = MouseEncoding::SgrPixels;
        // Query mode 1016 — should report "set" (ps=1)
        state.sync_mode_flags(&TerminalOutput::Mode(Mode::MouseMode(MouseTrack::Query(
            1016,
        ))));
        let msg = rx.try_recv().expect("should have received DECRPM response");
        match msg {
            PtyWrite::Write(bytes) => {
                let resp = String::from_utf8(bytes).expect("valid UTF-8");
                assert!(resp.contains("1016;1"), "Expected set (;1), got: {resp:?}");
            }
            PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => panic!("unexpected resize"),
        }
    }

    // ── Lines 512-513, 582-584: handle_incoming_data leftover reassembly ────
    #[test]
    fn handle_incoming_data_leftover_debug_trace_paths() {
        let mut state = TerminalState::default();
        // First call: send leading byte of a 3-byte UTF-8 sequence (e.g. 0xE2)
        state.handle_incoming_data(&[0xE2]);
        assert!(state.leftover_data.is_some());
        // Second call: send part of the continuation (still incomplete)
        // The leftover from first call will be prepended, but 0xE2 0x80 is still
        // incomplete (needs one more byte), so we get new leftover
        state.handle_incoming_data(&[0x80]);
        assert!(state.leftover_data.is_some());
        // Third call: complete the sequence
        state.handle_incoming_data(&[0x94]); // 0xE2 0x80 0x94 = em dash
        assert!(state.leftover_data.is_none());
    }

    /// Wrap `inner` in `levels` nested `ESC P tmux; ... ESC \` envelopes.
    fn tmux_nest(inner: &[u8], levels: usize) -> Vec<u8> {
        let mut bytes = inner.to_vec();
        for _ in 0..levels {
            let mut wrapped = b"\x1bPtmux;".to_vec();
            for &b in &bytes {
                if b == 0x1b {
                    wrapped.push(0x1b);
                }
                wrapped.push(b);
            }
            wrapped.extend_from_slice(b"\x1b\\");
            bytes = wrapped;
        }
        bytes
    }

    #[test]
    fn tmux_passthrough_beyond_the_depth_cap_is_dropped_with_a_payload_free_debug() {
        let inner = b"\x1b]0;SECRETPAYLOAD\x07";
        let mut state = TerminalState::default();
        let events = crate::log_capture::capture(|| {
            state.handle_incoming_data(&tmux_nest(inner, MAX_TMUX_PASSTHROUGH_DEPTH + 1));
        });
        assert!(
            state.window_commands.is_empty(),
            "a dropped payload must not be processed"
        );
        let dropped: Vec<_> = events
            .iter()
            .filter(|(_, text)| text.contains("tmux passthrough payload dropped"))
            .collect();
        assert_eq!(
            dropped.len(),
            1,
            "expected exactly one drop line: {events:?}"
        );
        let (level, text) = dropped[0];
        assert_eq!(*level, tracing::Level::DEBUG);
        assert!(!text.contains("SECRETPAYLOAD"), "drop line leaked: {text}");
        assert!(
            text.contains("depth 5"),
            "drop line must carry the depth: {text}"
        );
    }

    /// First chunk of a 2x2 transfer of image 7, still expecting more data.
    const KITTY_FIRST_CHUNK: &[u8] = b"\x1b_Ga=t,f=24,s=2,v=2,i=7,m=1;AAAAAAAA\x1b\\";
    /// A middle chunk of that transfer.
    const KITTY_MIDDLE_CHUNK: &[u8] = b"\x1b_Gm=1;AAAA\x1b\\";
    /// The reply to a transfer abandoned after a chunk of it was lost.
    const KITTY_EFBIG_REPLY: &[u8] =
        b"\x1b_Gi=7;EFBIG:chunked transfer exceeds the size limit\x1b\\";

    #[test]
    fn dropped_kitty_chunk_is_reported_at_its_position_in_the_stream() {
        // The abandon reply for the lost chunk must precede the reply to the
        // CPR that follows it in the same read.
        let mut wire = KITTY_FIRST_CHUNK.to_vec();
        wire.extend_from_slice(&tmux_nest(
            KITTY_MIDDLE_CHUNK,
            MAX_TMUX_PASSTHROUGH_DEPTH + 1,
        ));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(
            pty_replies(&wire),
            vec![KITTY_EFBIG_REPLY.to_vec(), b"\x1b[1;1R".to_vec()]
        );
    }

    #[test]
    fn kitty_chunk_wrapped_far_beyond_the_depth_cap_is_still_reported() {
        // The payload dropped at the cap is itself a tmux wrapper (ESC doubled
        // once more inside it) around the kitty chunk.
        let mut wire = KITTY_FIRST_CHUNK.to_vec();
        wire.extend_from_slice(&tmux_nest(
            KITTY_MIDDLE_CHUNK,
            MAX_TMUX_PASSTHROUGH_DEPTH + 3,
        ));
        assert_eq!(pty_replies(&wire), vec![KITTY_EFBIG_REPLY.to_vec()]);
    }

    #[test]
    fn non_kitty_payloads_dropped_for_depth_report_nothing() {
        // An OSC and a non-graphics APC in the middle of a transfer leave it
        // intact, so the next chunk is appended without a reply.
        for inner in [&b"\x1b]0;title\x07"[..], b"\x1b_Aignored\x1b\\"] {
            let mut wire = KITTY_FIRST_CHUNK.to_vec();
            wire.extend_from_slice(&tmux_nest(inner, MAX_TMUX_PASSTHROUGH_DEPTH + 1));
            wire.extend_from_slice(b"\x1b[6n");
            assert_eq!(pty_replies(&wire), vec![b"\x1b[1;1R".to_vec()]);
        }
    }

    #[test]
    fn kitty_chunk_after_another_sequence_in_a_payload_dropped_for_depth_is_reported() {
        // The dropped payload is an SGR followed by the chunk, not the chunk
        // alone: the hole in the transfer is the same.
        let mut inner = b"\x1b[m".to_vec();
        inner.extend_from_slice(KITTY_MIDDLE_CHUNK);
        let mut wire = KITTY_FIRST_CHUNK.to_vec();
        wire.extend_from_slice(&tmux_nest(&inner, MAX_TMUX_PASSTHROUGH_DEPTH + 1));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(
            pty_replies(&wire),
            vec![KITTY_EFBIG_REPLY.to_vec(), b"\x1b[1;1R".to_vec()]
        );
    }

    #[test]
    fn kitty_chunk_beyond_the_examined_prefix_of_a_dropped_payload_is_not_reported() {
        // The chunk starts after the bounded prefix that classifies a dropped
        // payload, so the payload is treated as not carrying graphics.
        let mut inner = b"\x1b[m".to_vec();
        inner.resize(4096, b'x');
        inner.extend_from_slice(KITTY_MIDDLE_CHUNK);
        let mut wire = KITTY_FIRST_CHUNK.to_vec();
        wire.extend_from_slice(&tmux_nest(&inner, MAX_TMUX_PASSTHROUGH_DEPTH + 1));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(pty_replies(&wire), vec![b"\x1b[1;1R".to_vec()]);
    }

    #[test]
    fn eight_bit_apc_in_a_payload_dropped_for_depth_reports_nothing() {
        // `ESC 0x9F` is not an APC to the parser that replays a payload, so
        // there is no kitty command to be missing, with 8-bit controls in
        // force or not.
        let mut inner = b"\x1b\x9f".to_vec();
        inner.extend_from_slice(&KITTY_MIDDLE_CHUNK[2..]);
        for s8c1t in [&b""[..], b"\x1b G"] {
            let mut wire = s8c1t.to_vec();
            wire.extend_from_slice(KITTY_FIRST_CHUNK);
            wire.extend_from_slice(&tmux_nest(&inner, MAX_TMUX_PASSTHROUGH_DEPTH + 1));
            let replies = pty_replies(&wire);
            assert!(
                replies.iter().all(|r| !r.windows(5).any(|w| w == b"EFBIG")),
                "{s8c1t:?}: {replies:?}"
            );
        }
    }

    /// The abandon reply under S8C1T, which frames replies with 8-bit C1 controls.
    const KITTY_EFBIG_REPLY_8BIT: &[u8] =
        b"\x9fGi=7;EFBIG:chunked transfer exceeds the size limit\x9c";
    /// A successful transfer's reply under S8C1T.
    const KITTY_OK_REPLY_8BIT: &[u8] = b"\x9fGi=7;OK\x9c";

    /// The SGR and 8-bit C1 APC chunk that make up a middle chunk whose kitty
    /// command is introduced by `0x9F` and is not the payload's first sequence.
    const EIGHT_BIT_MIDDLE_PAYLOAD: &[u8] = b"\x1b[m\x9fGm=1;AAAA\x1b\\";

    #[test]
    fn eight_bit_apc_after_another_sequence_in_a_payload_dropped_for_depth_is_reported_under_s8c1t()
    {
        // Under S8C1T the replay parser would have run the `0x9F G` chunk, so
        // the dropped payload leaves a hole: one abandon reply, in stream
        // order.
        let mut wire = b"\x1b G".to_vec();
        wire.extend_from_slice(KITTY_FIRST_CHUNK);
        wire.extend_from_slice(&tmux_nest(
            EIGHT_BIT_MIDDLE_PAYLOAD,
            MAX_TMUX_PASSTHROUGH_DEPTH + 1,
        ));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(
            pty_replies(&wire),
            vec![KITTY_EFBIG_REPLY_8BIT.to_vec(), b"\x9b1;1R".to_vec()]
        );
    }

    #[test]
    fn eight_bit_apc_after_another_sequence_in_a_payload_dropped_for_depth_reports_nothing_in_seven_bit_mode()
     {
        // Without S8C1T the `0x9F` is text: no kitty command was lost.
        let mut wire = KITTY_FIRST_CHUNK.to_vec();
        wire.extend_from_slice(&tmux_nest(
            EIGHT_BIT_MIDDLE_PAYLOAD,
            MAX_TMUX_PASSTHROUGH_DEPTH + 1,
        ));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(pty_replies(&wire), vec![b"\x1b[1;1R".to_vec()]);
    }

    #[test]
    fn utf8_continuation_0x9f_in_a_payload_dropped_for_depth_reports_nothing_under_s8c1t() {
        // `ß` is C3 9F: that 0x9F is text even with 8-bit controls in force.
        let mut wire = b"\x1b G".to_vec();
        wire.extend_from_slice(KITTY_FIRST_CHUNK);
        wire.extend_from_slice(&tmux_nest(
            b"\x1b[m\xc3\x9fGm=1;AAAA\x1b\\",
            MAX_TMUX_PASSTHROUGH_DEPTH + 1,
        ));
        wire.extend_from_slice(b"\x1b[6n");
        assert_eq!(pty_replies(&wire), vec![b"\x9b1;1R".to_vec()]);
    }

    /// First chunk of a displayed 2x2 transfer of image 7, expecting more data.
    const KITTY_DISPLAY_FIRST_CHUNK: &[u8] =
        b"\x1b_Ga=T,f=24,s=2,v=2,c=1,r=1,i=7,m=1;AAAAAAAA\x1b\\";

    #[test]
    fn tmux_wrapped_kitty_chunk_over_the_dcs_cap_abandons_the_transfer_once() {
        const CAP: usize = 256;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        state.set_win_size(80, 24, 8, 16);
        state.parser = FreminalAnsiParser::with_dcs_cap(CAP);
        let replies = |rx: &crossbeam_channel::Receiver<PtyWrite>| -> Vec<Vec<u8>> {
            rx.try_iter()
                .filter_map(|msg| match msg {
                    PtyWrite::Write(bytes) => Some(bytes),
                    PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
                })
                .collect()
        };

        // Chunk 1, then a middle chunk whose wrapper is over the cap, then the
        // final chunk.
        let mut middle = b"\x1b_Gm=1;".to_vec();
        middle.extend(std::iter::repeat_n(b'A', CAP * 2));
        middle.extend_from_slice(b"\x1b\\");
        state.handle_incoming_data(KITTY_DISPLAY_FIRST_CHUNK);
        state.handle_incoming_data(&tmux_nest(&middle, 1));
        state.handle_incoming_data(b"\x1b_Gm=0;AAAAAAAA\x1b\\");

        assert_eq!(replies(&rx), vec![KITTY_EFBIG_REPLY.to_vec()]);
        assert!(
            state.handler.buffer().placements().is_empty(),
            "an abandoned transfer must not place an image"
        );

        // The final chunk ended the transfer: the next command is accepted.
        state.handle_incoming_data(b"\x1b_Ga=T,f=24,s=1,v=1,c=1,r=1,i=7,q=2;AAAA\x1b\\");
        assert!(
            !state.handler.buffer().placements().is_empty(),
            "the command after the dropped chunk must work"
        );
        assert_eq!(replies(&rx), Vec::<Vec<u8>>::new());
    }

    /// Run a displayed transfer whose middle chunk is `inner` padded past a
    /// 256-byte DCS cap inside one tmux wrapper, after `s8c1t` is fed. Returns
    /// the replies and whether an image was placed.
    fn run_transfer_with_oversize_wrapper(s8c1t: &[u8], inner: &[u8]) -> (Vec<Vec<u8>>, bool) {
        const CAP: usize = 256;
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        state.set_win_size(80, 24, 8, 16);
        state.parser = FreminalAnsiParser::with_dcs_cap(CAP);
        state.handle_incoming_data(s8c1t);
        let mut middle = inner.to_vec();
        middle.extend(std::iter::repeat_n(b'A', CAP * 2));
        middle.extend_from_slice(b"\x1b\\");
        state.handle_incoming_data(KITTY_DISPLAY_FIRST_CHUNK);
        state.handle_incoming_data(&tmux_nest(&middle, 1));
        state.handle_incoming_data(b"\x1b_Gm=0;AAAAAAAA\x1b\\");
        let replies = rx
            .try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .collect();
        let placed = !state.handler.buffer().placements().is_empty();
        (replies, placed)
    }

    #[test]
    fn oversize_wrapper_around_an_eight_bit_apc_chunk_abandons_the_transfer_under_s8c1t() {
        let (replies, placed) = run_transfer_with_oversize_wrapper(b"\x1b G", b"\x1b[m\x9fGm=1;");
        assert_eq!(replies, vec![KITTY_EFBIG_REPLY_8BIT.to_vec()]);
        assert!(!placed, "an abandoned transfer must not place an image");
    }

    #[test]
    fn oversize_wrapper_around_an_eight_bit_apc_chunk_reports_nothing_in_seven_bit_mode() {
        // The `0x9F` is text, so the dropped wrapper held no kitty command and
        // the transfer completes around it.
        let (replies, placed) = run_transfer_with_oversize_wrapper(b"", b"\x1b[m\x9fGm=1;");
        assert_eq!(replies, vec![b"\x1b_Gi=7;OK\x1b\\".to_vec()]);
        assert!(placed);
    }

    #[test]
    fn oversize_wrapper_around_a_utf8_continuation_0x9f_reports_nothing_under_s8c1t() {
        let (replies, placed) =
            run_transfer_with_oversize_wrapper(b"\x1b G", b"\x1b[m\xc3\x9fGm=1;");
        assert_eq!(replies, vec![KITTY_OK_REPLY_8BIT.to_vec()]);
        assert!(placed);
    }

    #[test]
    fn tmux_wrapped_kitty_chunk_at_the_dcs_cap_is_processed() {
        // The same transfer with a wrapper at the cap completes: the cap, not
        // the wrapper, decides.
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        state.set_win_size(80, 24, 8, 16);
        state.parser = FreminalAnsiParser::with_dcs_cap(4096);
        state.handle_incoming_data(KITTY_DISPLAY_FIRST_CHUNK);
        state.handle_incoming_data(&tmux_nest(b"\x1b_Gm=1;\x1b\\", 1));
        state.handle_incoming_data(b"\x1b_Gm=0;AAAAAAAA\x1b\\");
        let replies: Vec<Vec<u8>> = rx
            .try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .collect();
        assert_eq!(replies, vec![b"\x1b_Gi=7;OK\x1b\\".to_vec()]);
    }

    /// xterm ctlseqs: OSC 1 changes the icon name only, so it must not reach
    /// the GUI as a window-title change.
    #[test]
    fn osc_1_does_not_set_the_window_title() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b]1;icon\x07");
        assert!(
            !state
                .window_commands
                .iter()
                .any(|c| matches!(c, WindowManipulation::SetTitleBarText(_))),
            "got {:?}",
            state.window_commands
        );
    }

    /// xterm ctlseqs: OSC 0 sets the icon name and the window title, OSC 1 the
    /// icon name only, OSC 2 the window title only.
    #[test]
    fn osc_0_1_2_set_the_labels_xterm_names() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b]0;both\x07\x1b]1;icon\x07\x1b]2;title\x07");
        assert_eq!(
            state.window_commands,
            vec![
                WindowManipulation::SetIconName("both".to_owned()),
                WindowManipulation::SetTitleBarText("both".to_owned()),
                WindowManipulation::SetIconName("icon".to_owned()),
                WindowManipulation::SetTitleBarText("title".to_owned()),
            ]
        );
    }

    /// `CSI 22 ; Ps t` / `CSI 23 ; Ps t` keep Ps: which labels to save or
    /// restore.
    #[test]
    fn title_stack_sequences_carry_their_target() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[22;1t\x1b[22;2t\x1b[22t\x1b[23;1t\x1b[23;2t\x1b[23;0t");
        assert_eq!(
            state.window_commands,
            vec![
                WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::IconName),
                WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::WindowTitle),
                WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::Both),
                WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::IconName),
                WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::WindowTitle),
                WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::Both),
            ]
        );
    }

    #[test]
    fn tmux_passthrough_at_the_depth_cap_is_processed() {
        let mut state = TerminalState::default();
        state.handle_incoming_data(&tmux_nest(b"\x1b]0;hello\x07", MAX_TMUX_PASSTHROUGH_DEPTH));
        assert!(
            state
                .window_commands
                .iter()
                .any(|c| matches!(c, WindowManipulation::SetTitleBarText(t) if t == "hello")),
            "got {:?}",
            state.window_commands
        );
    }

    // ── DECSTR (CSI ! p) mode reset ordering ────────────────────────────────

    #[test]
    fn decstr_followed_by_mode_setup_in_one_write_keeps_the_later_modes() {
        // Applications commonly send a soft reset and then their own mode
        // setup in a single write. The reset must apply in wire order, so the
        // modes set after it survive.
        use freminal_common::buffer_states::modes::{decckm::Decckm, keypad::KeypadMode};
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[!p\x1b[?1h\x1b=");
        assert_eq!(state.modes.cursor_key, Decckm::Application);
        assert_eq!(state.modes.keypad_mode, KeypadMode::Application);
    }

    #[test]
    fn mode_setup_followed_by_decstr_in_one_write_resets_the_modes() {
        use freminal_common::buffer_states::modes::{decckm::Decckm, keypad::KeypadMode};
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[?1h\x1b=\x1b[!p");
        assert_eq!(state.modes.cursor_key, Decckm::Ansi);
        assert_eq!(state.modes.keypad_mode, KeypadMode::Numeric);
    }

    #[test]
    fn decstr_through_tmux_passthrough_resets_cursor_keys_and_keypad() {
        use freminal_common::buffer_states::modes::{decckm::Decckm, keypad::KeypadMode};
        let mut state = TerminalState::default();
        state.handle_incoming_data(b"\x1b[?1h\x1b=");
        // DCS tmux ; ESC ESC [ ! p ST -- tmux doubles the inner ESC.
        state.handle_incoming_data(b"\x1bPtmux;\x1b\x1b[!p\x1b\\");
        assert_eq!(state.modes.cursor_key, Decckm::Ansi);
        assert_eq!(state.modes.keypad_mode, KeypadMode::Numeric);
    }

    // ── DECRQM replies: only well-formed queries are answered ───────────────

    /// Everything the terminal wrote back to the application while
    /// processing `bytes`.
    fn pty_replies(bytes: &[u8]) -> Vec<Vec<u8>> {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        state.handle_incoming_data(bytes);
        rx.try_iter()
            .filter_map(|msg| match msg {
                PtyWrite::Write(bytes) => Some(bytes),
                PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
            })
            .collect()
    }

    #[test]
    fn decrqm_well_formed_private_query_is_answered() {
        assert_eq!(pty_replies(b"\x1b[?1$p"), vec![b"\x1b[?1;2$y".to_vec()]);
    }

    #[test]
    fn decrqm_malformed_queries_are_not_answered() {
        // Extra or misplaced intermediates make these unrecognised
        // sequences, and a query with no mode number names nothing. None of
        // them may inject a reply into the application's input.
        for seq in [
            &b"\x1b[?1$!p"[..],
            b"\x1b[?1$$p",
            b"\x1b[?1 $p",
            b"\x1b[$!p",
            b"\x1b[!$p",
            b"\x1b[$p",
            b"\x1b[?$p",
        ] {
            assert_eq!(
                pty_replies(seq),
                Vec::<Vec<u8>>::new(),
                "{:?} must not be answered",
                String::from_utf8_lossy(seq)
            );
        }
    }
}

/// What the parser, the handler and `TerminalState` write to the log for
/// sequences whose body is program content.
///
/// Terminal output is untrusted input, and a log line is read by someone who
/// never saw the program's output (a bug report, a shared log file). No log
/// line at any level, trace included, may therefore carry a sequence's body:
/// clipboard text, titles, notification text, paths, object names, base64.
///
/// Each case feeds a sequence holding the marker through the real
/// `handle_incoming_data` path, so the parser, the handler and this module's own
/// logs all run under capture.
#[cfg(test)]
mod payload_free_logs {
    use super::TerminalState;
    use crate::log_capture::capture;
    use freminal_common::base64;
    use freminal_common::host_capabilities::{
        ClipboardRead, CommandEndModeReset, FileTransferPolicy, HostCapabilities,
        KittyClipboardSupport, KittyFileTransmission, Osc99ActivationReport, Osc99AutoExpiry,
        Osc99BodySupport, Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport,
        Osc99IconSupport, Osc99SoundNames, Osc99Support, Osc99UrgencySupport,
    };
    use freminal_common::pty_write::PtyWrite;

    /// The text a program is trusted with and the log must never repeat.
    const MARKER: &str = "SECRETSECRET";

    /// An invalid sequence appended to the case's own bytes, so the parser's
    /// diagnostic for it runs in the same push.
    const SAME_PUSH_INVALID: &[u8] = b"\x1b[99999999999999999999m";

    /// An invalid sequence in a second push, after the case's bytes were
    /// parsed in the first.
    const NEXT_PUSH_INVALID: &[u8] = b"\x1b#9";

    /// How the host is configured for a case.
    #[derive(Clone, Copy)]
    enum Host {
        /// Every default: file transmission refused, clipboard reads denied,
        /// OSC 99 unsupported.
        Default,
        /// File transmission allowed.
        FilesAllowed,
        /// File transmission waits for the user.
        FilesAsking,
        /// OSC 99 honoured.
        Osc99Supported,
    }

    const fn osc99_features() -> Osc99Features {
        Osc99Features {
            activation_report: Osc99ActivationReport::Reported,
            close_events: Osc99CloseEvents::Reported,
            activation_focus: Osc99FocusSupport::Supported,
            auto_expiry: Osc99AutoExpiry::Supported,
            urgency: Osc99UrgencySupport::Supported,
            sound_names: Osc99SoundNames::SystemAndSilent,
            body: Osc99BodySupport::Supported,
            buttons: Osc99ButtonSupport::Supported,
            icons: Osc99IconSupport::Unsupported,
        }
    }

    fn state_for(host: Host) -> (TerminalState, crossbeam_channel::Receiver<PtyWrite>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut state = TerminalState::new(tx, None);
        let capabilities = match host {
            Host::Default => HostCapabilities::default(),
            Host::FilesAllowed => HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Allowed,
                ..HostCapabilities::default()
            },
            Host::FilesAsking => HostCapabilities {
                kitty_file_transmission: KittyFileTransmission::Ask,
                ..HostCapabilities::default()
            },
            Host::Osc99Supported => HostCapabilities {
                osc99: Osc99Support::Supported(osc99_features()),
                kitty_file_transmission: KittyFileTransmission::Refused,
                clipboard_read: ClipboardRead::Denied,
                command_end_mode_reset: CommandEndModeReset::Disabled,
                file_transfer: FileTransferPolicy::Refused,
                kitty_clipboard: KittyClipboardSupport::CONSERVATIVE,
            },
        };
        state.handler.set_host_capabilities(capabilities);
        (state, rx)
    }

    /// Every spelling of `marker` a log might use: the text, the hex a dump
    /// prints, and the decimal list a `{:?}` of bytes prints.
    fn spellings(marker: &str) -> Vec<String> {
        let hex = marker
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        let decimal = marker
            .bytes()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        vec![marker.to_string(), hex, decimal]
    }

    /// Feed `sequence` followed by an invalid one in the same push, then a
    /// second invalid one in a later push, and assert that no log of either
    /// push holds the marker in any spelling, nor any of `also_absent`.
    fn assert_payload_free(host: Host, name: &str, sequence: &[u8], also_absent: &[String]) {
        let mut forbidden = spellings("SECRET");
        forbidden.extend_from_slice(also_absent);

        let (mut state, _rx) = state_for(host);
        let mut first = sequence.to_vec();
        first.extend_from_slice(SAME_PUSH_INVALID);

        let mut logs = capture(|| state.handle_incoming_data(&first));
        logs.extend(capture(|| state.handle_incoming_data(NEXT_PUSH_INVALID)));

        // The capture must have seen the pushes at all, or the check below
        // would pass for the wrong reason.
        assert!(
            logs.iter().any(|(_, m)| m.contains("PTY data received")),
            "{name}: nothing captured: {logs:?}"
        );
        for (level, message) in &logs {
            for needle in &forbidden {
                assert!(
                    !message.contains(needle.as_str()),
                    "{name}: {level} log holds {needle:?}: {message}"
                );
            }
        }
    }

    /// A sequence from `body` between `ESC ]` and BEL.
    fn osc(body: &[u8]) -> Vec<u8> {
        let mut out = b"\x1b]".to_vec();
        out.extend_from_slice(body);
        out.push(0x07);
        out
    }

    /// A string sequence: `introducer` (`_` for APC, `P` for DCS), `body`, `ESC \`.
    fn string_sequence(introducer: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1b, introducer];
        out.extend_from_slice(body);
        out.extend_from_slice(b"\x1b\\");
        out
    }

    fn with_marker(prefix: &str, suffix: &[u8]) -> Vec<u8> {
        let mut out = prefix.as_bytes().to_vec();
        out.extend_from_slice(MARKER.as_bytes());
        out.extend_from_slice(suffix);
        out
    }

    #[test]
    fn osc52_with_a_body_that_is_not_base64_logs_none_of_it() {
        let body = with_marker("52;c;", b"!!SECRET");
        assert_payload_free(Host::Default, "OSC 52 bad base64", &osc(&body), &[]);
    }

    #[test]
    fn osc52_with_a_non_utf8_body_logs_none_of_it() {
        let encoded = base64::encode(&with_marker("", b"\xff\xfe"));
        let body = format!("52;c;{encoded}");
        assert_payload_free(
            Host::Default,
            "OSC 52 non-UTF-8",
            &osc(body.as_bytes()),
            &[encoded],
        );
    }

    #[test]
    fn osc52_query_with_a_secret_selection_logs_none_of_it_while_reads_are_denied() {
        let body = with_marker("52;", b";?");
        assert_payload_free(Host::Default, "OSC 52 query", &osc(&body), &[]);
    }

    #[test]
    fn osc52_missing_its_data_field_logs_none_of_the_selection() {
        let body = with_marker("52;", b"");
        assert_payload_free(Host::Default, "OSC 52 no data", &osc(&body), &[]);
    }

    #[test]
    fn osc9_forms_log_none_of_the_body() {
        for (name, body) in [
            ("non-UTF-8", with_marker("9;", b"\xffSECRET")),
            ("malformed progress", with_marker("9;4;", b"")),
            ("unsupported sub-command", with_marker("9;5;", b"")),
            ("rejected working directory", with_marker("9;9;", b"")),
            ("accepted working directory", with_marker("9;9;/", b"/x")),
            ("plain notification", with_marker("9;", b"")),
        ] {
            assert_payload_free(Host::Default, &format!("OSC 9 {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn osc777_forms_log_none_of_the_body() {
        for (name, body) in [
            ("non-UTF-8", with_marker("777;notify;", b"\xff;SECRET")),
            ("missing payload", b"777".to_vec()),
            ("empty notification", b"777;notify;;".to_vec()),
            ("notification", with_marker("777;notify;", b";SECRET")),
        ] {
            assert_payload_free(Host::Default, &format!("OSC 777 {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn osc99_chunks_log_none_of_their_payload() {
        let mut too_many_items = String::from("99;i=1");
        for _ in 0..80 {
            too_many_items.push_str(":x=1");
        }
        too_many_items.push(';');
        let rejected = with_marker(&too_many_items, b"");
        let invalid_base64 = with_marker("99;i=2:e=1:p=title;", b"!!SECRET");
        let plain = with_marker("99;i=3:p=title;", b"");
        for host in [Host::Default, Host::Osc99Supported] {
            assert_payload_free(host, "OSC 99 rejected", &osc(&rejected), &[]);
            assert_payload_free(host, "OSC 99 bad base64", &osc(&invalid_base64), &[]);
            assert_payload_free(host, "OSC 99 chunk", &osc(&plain), &[]);
        }
    }

    #[test]
    fn osc7_reports_log_none_of_the_path() {
        for (name, body) in [
            ("foreign host", with_marker("7;file://SECRET-host/", b"")),
            ("not a file URI", with_marker("7;http://", b"")),
            ("accepted", with_marker("7;file:///", b"/dir")),
            ("bad escape", with_marker("7;file:///", b"%00")),
        ] {
            assert_payload_free(Host::Default, &format!("OSC 7 {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn osc1337_forms_log_none_of_the_body() {
        let name_b64 = base64::encode(MARKER.as_bytes());
        let cases = [
            (
                "bad base64",
                with_marker("1337;File=inline=1:", b"!!SECRET"),
            ),
            ("unknown sub-command", with_marker("1337;", b"=1")),
            ("no separator", with_marker("1337;File=inline=1;", b"")),
            (
                "unknown argument",
                with_marker("1337;File=", b"=SECRET;inline=1:AAAA"),
            ),
            (
                "part bad base64",
                with_marker("1337;FilePart=", b"!!SECRET"),
            ),
            (
                "multipart with a name",
                format!("1337;MultipartFile=name={name_b64};size=3").into_bytes(),
            ),
            (
                "multipart unknown argument",
                with_marker("1337;MultipartFile=", b"=SECRET"),
            ),
        ];
        for (name, body) in cases {
            assert_payload_free(
                Host::Default,
                &format!("OSC 1337 {name}"),
                &osc(&body),
                std::slice::from_ref(&name_b64),
            );
        }
    }

    #[test]
    fn osc1338_forms_log_none_of_the_body() {
        for (name, body) in [
            ("unknown", with_marker("1338;", b"=1")),
            ("non-UTF-8 path", with_marker("1338;HISTFILE=", b"\xff")),
            ("accepted path", with_marker("1338;HISTFILE=/", b"/history")),
            ("missing sub-command", b"1338".to_vec()),
        ] {
            assert_payload_free(Host::Default, &format!("OSC 1338 {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn osc133_markers_log_none_of_the_body() {
        for (name, body) in [
            ("malformed", with_marker("133;", b";aid=freminal-SECRET")),
            (
                "accepted prompt start",
                with_marker("133;A;aid=freminal-", b""),
            ),
            (
                "accepted command end",
                with_marker("133;D;0;aid=freminal-", b""),
            ),
            ("property", with_marker("133;P;k=", b"")),
        ] {
            assert_payload_free(Host::Default, &format!("OSC 133 {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn osc5113_and_osc5522_log_none_of_the_body() {
        for number in ["5113", "5522", "7501"] {
            let body = with_marker(&format!("{number};"), b"");
            assert_payload_free(Host::Default, &format!("OSC {number}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn titles_and_hyperlinks_log_none_of_the_body() {
        for (name, body) in [
            ("title", with_marker("0;", b"")),
            ("window title", with_marker("2;", b"")),
            ("hyperlink", with_marker("8;;http://", b"/x")),
        ] {
            assert_payload_free(Host::Default, &format!("OSC {name}"), &osc(&body), &[]);
        }
    }

    #[test]
    fn a_non_kitty_apc_logs_none_of_its_body() {
        let body = with_marker("", b"");
        assert_payload_free(Host::Default, "APC", &string_sequence(b'_', &body), &[]);
    }

    #[test]
    fn a_kitty_apc_with_a_bad_value_logs_none_of_it() {
        for (name, body) in [
            ("invalid integer", with_marker("Gi=", b"")),
            ("unknown action", with_marker("Ga=", b";AAAA")),
            ("invalid control pair", with_marker("G", b"")),
        ] {
            assert_payload_free(
                Host::Default,
                &format!("kitty APC {name}"),
                &string_sequence(b'_', &body),
                &[],
            );
        }
    }

    #[test]
    fn a_kitty_file_transmission_logs_none_of_its_path() {
        let path = format!("/tmp/{MARKER}/image.png");
        let encoded = base64::encode(path.as_bytes());
        for host in [Host::Default, Host::FilesAllowed, Host::FilesAsking] {
            for medium in ["f", "t", "s"] {
                let body = format!("Ga=t,t={medium},f=100,i=1;{encoded}");
                assert_payload_free(
                    host,
                    &format!("kitty t={medium}"),
                    &string_sequence(b'_', body.as_bytes()),
                    std::slice::from_ref(&encoded),
                );
            }
        }
    }

    /// The consent requests the state queued for the GUI, which hold the
    /// path as the user is to see it, taken out of the shared queue.
    fn take_consent_ids(
        state: &mut TerminalState,
    ) -> Vec<freminal_common::buffer_states::consent::ConsentId> {
        std::mem::take(&mut state.window_commands)
            .into_iter()
            .filter_map(|command| match command {
                freminal_common::buffer_states::window_manipulation::WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn answering_a_kitty_file_request_logs_none_of_its_path() {
        use freminal_common::buffer_states::consent::{
            ConsentAnswer, ConsentDecision, ConsentNotAsked,
        };

        let path = format!("/tmp/{MARKER}/image.png");
        let encoded = base64::encode(path.as_bytes());
        let mut forbidden = spellings("SECRET");
        forbidden.push(encoded.clone());
        let body = format!("Ga=T,t=f,f=100,i=1;{encoded}");
        let command = string_sequence(b'_', body.as_bytes());

        let answers = [
            ConsentAnswer::Decided(ConsentDecision::Allowed),
            ConsentAnswer::Decided(ConsentDecision::AllowedForSession),
            ConsentAnswer::Decided(ConsentDecision::Denied),
            ConsentAnswer::NotAsked(ConsentNotAsked::PromptQueueFull),
        ];
        for answer in answers {
            let (mut state, _rx) = state_for(Host::FilesAsking);
            let mut logs = capture(|| state.handle_incoming_data(&command));
            let ids = take_consent_ids(&mut state);
            assert_eq!(ids.len(), 1, "the command asked the user: {answer:?}");
            logs.extend(capture(|| {
                let _ = state.deliver_consent(ids[0], answer);
            }));
            // A refusal that follows a deny, a query, a second command, and
            // a pane that ends all log too.
            logs.extend(capture(|| {
                state.handle_incoming_data(&command);
                // A query whose payload decodes to the path, and one whose
                // payload is the raw, undecodable path.
                state.handle_incoming_data(b"\x1b_Ga=q,t=f,f=100,i=2;");
                state.handle_incoming_data(encoded.as_bytes());
                state.handle_incoming_data(b"\x1b\\");
                state.handle_incoming_data(b"\x1b_Ga=q,t=f,f=100,i=3;");
                state.handle_incoming_data(path.as_bytes());
                state.handle_incoming_data(b"\x1b\\");
                state.finish_deferred_work();
            }));
            assert!(
                !logs.is_empty(),
                "the capture saw nothing for {answer:?}, so it proves nothing"
            );
            for (level, message) in &logs {
                for needle in &forbidden {
                    assert!(
                        !message.contains(needle),
                        "{answer:?}: a {level} log carries the path: {message}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_kitty_shared_memory_name_logs_none_of_itself() {
        let name = format!("/{MARKER}-shm");
        let encoded = base64::encode(name.as_bytes());
        let body = format!("Ga=t,t=s,f=100,i=1;{encoded}");
        assert_payload_free(
            Host::FilesAllowed,
            "kitty shm",
            &string_sequence(b'_', body.as_bytes()),
            std::slice::from_ref(&encoded),
        );
        // A name the safety check refuses.
        let unsafe_name = format!("/../{MARKER}");
        let unsafe_encoded = base64::encode(unsafe_name.as_bytes());
        let body = format!("Ga=t,t=s,f=100,i=1;{unsafe_encoded}");
        assert_payload_free(
            Host::FilesAllowed,
            "kitty shm refused name",
            &string_sequence(b'_', body.as_bytes()),
            std::slice::from_ref(&unsafe_encoded),
        );
    }

    #[test]
    fn a_dcs_logs_none_of_its_body() {
        for (name, body) in [
            ("unknown", with_marker("", b"")),
            ("kitty family", with_marker("@kitty-cmd", b"")),
            ("tmux without an escape", with_marker("tmux;", b"")),
        ] {
            assert_payload_free(
                Host::Default,
                &format!("DCS {name}"),
                &string_sequence(b'P', &body),
                &[],
            );
        }
    }

    #[test]
    fn a_tmux_wrapped_osc52_logs_none_of_its_body() {
        // Inside a tmux wrapper every ESC is doubled.
        let encoded = base64::encode(MARKER.as_bytes());
        let wrapped_write = format!("tmux;\x1b\x1b]52;c;{encoded}\x07");
        assert_payload_free(
            Host::Default,
            "tmux OSC 52",
            &string_sequence(b'P', wrapped_write.as_bytes()),
            std::slice::from_ref(&encoded),
        );
        let wrapped_bad = format!("tmux;\x1b\x1b]52;c;{MARKER}!!\x07");
        assert_payload_free(
            Host::Default,
            "tmux OSC 52 bad base64",
            &string_sequence(b'P', wrapped_bad.as_bytes()),
            &[],
        );
    }

    #[test]
    fn a_split_utf8_character_holds_back_bytes_without_logging_them() {
        // A read that ends mid-character keeps the tail for the next read;
        // neither the tail nor the reassembled buffer is logged.
        let (mut state, _rx) = state_for(Host::Default);
        let mut first = with_marker("", b"");
        first.push(0xe2);
        let mut logs = capture(|| state.handle_incoming_data(&first));
        logs.extend(capture(|| {
            state.handle_incoming_data(b"\x82\xacSECRETSECRET");
        }));
        for line in [
            "We have leftover data: 1 bytes",
            "Reassembled buffer: 15 bytes",
        ] {
            assert!(
                logs.iter().any(|(_, message)| message.contains(line)),
                "expected the length-only line {line:?}: {logs:?}"
            );
        }
        for (level, message) in &logs {
            for needle in spellings("SECRET") {
                assert!(
                    !message.contains(needle.as_str()),
                    "{level} log holds {needle:?}: {message}"
                );
            }
        }
    }
}
