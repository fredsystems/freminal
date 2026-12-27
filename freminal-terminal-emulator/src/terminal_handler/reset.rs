// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The reset table: which [`TerminalHandler`] state RIS and DECSTR reset.
//!
//! [`TerminalHandler::reset`] destructures the handler with no `..`, so a new
//! field cannot be added without being classified here -- either reset per
//! kind, or bound to `_` with the reason it survives.  RIS follows xterm's
//! `ReallyReset` and kitty's `do_screen_reset`; DECSTR follows xterm's
//! `CASE_DECSTR` and the VT510 Table 5-9 subset.  Where a terminal departs
//! from the literal table (e.g. DECAWM), the binding says so.
//!
//! `TerminalState` owns a further slice of reset state (DECCKM, DECNKM, the
//! parser) and resets it itself.

use std::time::Instant;

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent,
    charset::CharsetState,
    format_tag::FormatTag,
    ftcs::{FtcsState, MarkerKey, ShellIntegrationPresence},
    modes::{
        allow_column_mode_switch::AllowColumnModeSwitch,
        application_escape_key::ApplicationEscapeKey, decanm::Decanm, decawm::Decawm,
        declrmm::Declrmm, decnrcm::Decnrcm, decom::Decom, decsdm::Decsdm, dectcem::Dectcem,
        in_band_resize_mode::InBandResizeMode, irm::Irm, paste_events::PasteEvents,
        private_color_registers::PrivateColorRegisters, reverse_wrap_around::ReverseWrapAround,
        s8c1t::S8c1t, xt_rev_wrap2::XtRevWrap2,
    },
    progress::ProgressReport,
    prompt_click::PromptClickTarget,
    sixel::MAX_PALETTE,
};

use super::{
    KittyClipboardReads, KittyClipboardWrite, KittyKeyboardStack, KittyTransfer,
    MultipartImageState, PointerShapeStack, ProgramStatusRecords, ScreenScoped, TerminalHandler,
    Vt52SavedModes, color_stack::ColorStack, color_state::ColorState, cursor_ops::SavedDecscState,
    notify_99::PendingOsc99,
};

/// Which reset [`TerminalHandler::reset`] performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    /// RIS (`ESC c`): back to the initial state, screen content included.
    Hard,
    /// DECSTR (`CSI ! p`): the Table 5-9 subset of modes and attributes; the
    /// screen content and the live cursor position are left alone.
    Soft,
}

/// RIS returns the parser-facing modes to their defaults: ANSI mode (dropping
/// the charset and modes saved on entering VT52) and 7-bit controls.
fn reset_parser_modes(
    vt52_mode: &mut Decanm,
    vt52_saved_charset: &mut Option<CharsetState>,
    vt52_saved_modes: &mut Option<Vt52SavedModes>,
    s8c1t_mode: &mut S8c1t,
) {
    *vt52_mode = Decanm::Ansi;
    *vt52_saved_charset = None;
    *vt52_saved_modes = None;
    *s8c1t_mode = S8c1t::SevenBit;
}

/// The persistent Sixel palette of shared-register mode.
type SharedSixelPalette = Option<Box<[(u8, u8, u8); MAX_PALETTE]>>;

/// RIS returns Sixel display to scrolling mode, gives each image its own colour
/// registers again and discards the persistent shared palette.
fn reset_sixel(
    sixel_display_mode: &mut Decsdm,
    private_color_registers: &mut PrivateColorRegisters,
    sixel_shared_palette: &mut SharedSixelPalette,
) {
    *sixel_display_mode = Decsdm::ScrollingMode;
    *private_color_registers = PrivateColorRegisters::Private;
    *sixel_shared_palette = None;
}

/// RIS discards the transfers and accumulators the OSC and APC protocols were
/// holding: the iTerm2 multipart transfer, the Kitty transfer and the OSC 99
/// accumulators.
///
/// A kitty clipboard write being collected is dropped unanswered too: the
/// packets that would complete it were sent to a terminal that no longer holds
/// the state they continue. DECSTR keeps it.
fn reset_in_flight_transfers(
    multipart_state: &mut Option<MultipartImageState>,
    kitty_transfer: &mut KittyTransfer,
    pending_osc99: &mut PendingOsc99,
    kitty_clipboard_write: &mut KittyClipboardWrite,
) {
    *multipart_state = None;
    *kitty_transfer = KittyTransfer::Idle;
    pending_osc99.clear();
    *kitty_clipboard_write = KittyClipboardWrite::Idle;
}

/// RIS re-enables column-mode switching and forgets the width saved before a
/// DECCOLM switch.
const fn reset_column_mode(
    allow_column_mode_switch: &mut AllowColumnModeSwitch,
    pre_deccolm_width: &mut Option<usize>,
) {
    *allow_column_mode_switch = AllowColumnModeSwitch::AllowColumnModeSwitch;
    *pre_deccolm_width = None;
}

/// Both resets turn off `modifyOtherKeys`, return insert/replace mode to
/// replace and disable national replacement character sets.
const fn reset_input_modes(
    modify_other_keys_level: &mut u8,
    insert_mode: &mut Irm,
    nrc_mode: &mut Decnrcm,
) {
    *modify_other_keys_level = 0;
    *insert_mode = Irm::Replace;
    *nrc_mode = Decnrcm::NrcDisabled;
}

/// Both resets turn off reverse wraparound (`?45`) and its extended form
/// (`?1045`).
fn reset_reverse_wrap(reverse_wrap: &mut ReverseWrapAround, xt_rev_wrap2: &mut XtRevWrap2) {
    *reverse_wrap = ReverseWrapAround::default();
    *xt_rev_wrap2 = XtRevWrap2::Disabled;
}

/// Both resets return the progress report to its default and forget when it
/// was last updated.
fn reset_progress(progress: &mut ProgressReport, progress_updated_at: &mut Option<Instant>) {
    *progress = ProgressReport::default();
    *progress_updated_at = None;
}

/// Both resets empty the pointer-shape and kitty keyboard stacks of both
/// screens.
fn clear_stacks(
    pointer_shape_stack: &mut ScreenScoped<PointerShapeStack>,
    kitty_keyboard_stack: &mut ScreenScoped<KittyKeyboardStack>,
) {
    for stack in pointer_shape_stack.both_mut() {
        stack.clear();
    }
    for stack in kitty_keyboard_stack.both_mut() {
        stack.clear();
    }
}

/// RIS forgets what the shell's OSC 133 markers told the handler: the prompt
/// phase, the last exit code, the command that was running, whether
/// freminal's own shell integration had been seen and the prompt a click may
/// land in (it went with the screen; DECSTR leaves the screen, so it keeps
/// the target).
fn reset_shell_state(
    ftcs_state: &mut FtcsState,
    last_exit_code: &mut Option<i32>,
    running_command: &mut Option<MarkerKey>,
    presence: &mut ShellIntegrationPresence,
    prompt_click: &mut Option<PromptClickTarget>,
) {
    *ftcs_state = FtcsState::default();
    *last_exit_code = None;
    *running_command = None;
    *presence = ShellIntegrationPresence::default();
    *prompt_click = None;
}

/// RIS turns off the application escape key (`?7727`) and in-band resize
/// reports (`?2048`); DECSTR keeps both.
const fn reset_report_toggles(
    application_escape_key: &mut ApplicationEscapeKey,
    in_band_resize_enabled: &mut InBandResizeMode,
) {
    *application_escape_key = ApplicationEscapeKey::Reset;
    *in_band_resize_enabled = InBandResizeMode::Reset;
}

/// The buffer half of DECSTR.  Resets auto-wrap, origin mode, the scroll region and the
/// left/right margins, and records "home, default charset" as the DECSC state
/// of the **active** screen only, all without moving the live cursor.
///
/// Every step that touches DECOM or a margin homes the cursor as a side
/// effect, so the live position is captured first and restored last.
fn soft_reset_buffer(buffer: &mut Buffer, saved_decsc: &mut ScreenScoped<Option<SavedDecscState>>) {
    // DECAWM -> on: xterm's own resource default, and what kitty, Ghostty and
    // WezTerm do, against the literal VT510 Table 5-9.
    buffer.set_wrap(Decawm::AutoWrap);

    let live_pos = buffer.cursor_screen_pos();
    // xterm's soft reset (`ReallyReset`) leaves the live cursor and its wrap
    // flag alone, so a pending wrap survives it.
    let live_wrap = buffer.wrap_state();

    // DECOM -> Absolute (off).  `Buffer::set_decom` homes the cursor; that
    // homed position is captured into the *saved* cursor (DECSC state) via
    // `save_cursor()` -- Table 5-9 wants DECSC at home position after DECSTR,
    // and the saved cursor's attributes are already default. The homing
    // settled the wrap, so the saved slot is the home position with no pending
    // wrap. xterm copies the live flag into that slot instead; kitty, like
    // this, leaves the slot settled, so a restore then print does not wrap.
    buffer.set_decom(Decom::NormalCursor);
    buffer.save_cursor();
    *saved_decsc.get_mut(buffer.kind()) = Some(SavedDecscState {
        charset: CharsetState::default(),
        format: FormatTag::default(),
    });

    // DECSTBM -> top = 1, bottom = page length.
    buffer.reset_scroll_region_to_full();

    // Deliberate deviation from Table 5-9: disabling DECLRMM also resets the
    // left/right margins to full width, for consistency with the DECSTBM reset
    // just above.
    buffer.set_declrmm(Declrmm::Disabled);

    buffer.set_cursor_pos(Some(live_pos.x), Some(live_pos.y));
    buffer.set_wrap_state(live_wrap);

    // SGR -> normal rendition, for subsequently-written characters.
    buffer.set_format(FormatTag::default());
}

/// Forget the DECSC state saved on both screens (RIS).
fn clear_saved_cursors(saved_decsc: &mut ScreenScoped<Option<SavedDecscState>>) {
    for slot in saved_decsc.both_mut() {
        *slot = None;
    }
}

/// Reset the colour overrides.
///
/// Both kinds clear the palette overrides. RIS also clears the foreground,
/// background, cursor and selection overrides, the transparent background
/// colours (back to the configured ones; DECSTR keeps them), and the saved
/// colour stack: a
/// stack that survived would restore the colours from before the reset (xterm
/// keeps its stack across RIS; kitty clears it). DECSTR keeps the stack, as
/// xterm's soft reset does. The theme inside `color_state` is configuration:
/// it survives both.
fn reset_colors(color_state: &mut ColorState, color_stack: &mut ColorStack, kind: ResetKind) {
    color_state.reset_palette_all();
    match kind {
        ResetKind::Hard => {
            color_state.reset_dynamic_all();
            color_state.reset_transparent_all();
            color_stack.clear();
        }
        ResetKind::Soft => {}
    }
}

/// RIS resets the buffers, forgets the cursors saved on either screen, and
/// returns DECSACE to the stream (xterm clears it only in `ReallyReset`'s RIS
/// branch).
fn reset_screen_state(
    buffer: &mut Buffer,
    saved_decsc: &mut ScreenScoped<Option<SavedDecscState>>,
    attribute_change_extent: &mut AttributeChangeExtent,
) {
    buffer.full_reset();
    clear_saved_cursors(saved_decsc);
    *attribute_change_extent = AttributeChangeExtent::Stream;
}

/// Turn paste events off, and forget the one-time passwords an outstanding
/// paste event issued: they go with the mode that sent them.
fn reset_paste_events(paste_events: &mut PasteEvents, reads: &mut KittyClipboardReads) {
    *paste_events = PasteEvents::Disabled;
    reads.paste_tokens.clear();
}

/// RIS-only session state: the in-flight transfers (see
/// [`reset_in_flight_transfers`]) and every program-status record.
///
/// Program Status Protocol, "Records and ids": RIS removes every record. The
/// records' placements are emptied by `buffer.full_reset()`. DECSTR keeps both.
fn reset_session_records(
    multipart_state: &mut Option<MultipartImageState>,
    kitty_transfer: &mut KittyTransfer,
    pending_osc99: &mut PendingOsc99,
    kitty_clipboard_write: &mut KittyClipboardWrite,
    program_status: &mut ProgramStatusRecords,
) {
    reset_in_flight_transfers(
        multipart_state,
        kitty_transfer,
        pending_osc99,
        kitty_clipboard_write,
    );
    program_status.clear_all();
}

impl TerminalHandler {
    /// Reset the handler per the reset table.  See the module documentation.
    ///
    /// `Hard` does not restore the DECCOLM width; [`Self::full_reset`] does,
    /// because that needs the buffer's pre-reset width.
    pub(crate) fn reset(&mut self, kind: ResetKind) {
        // No `..`: adding a field without classifying it is a compile error.
        let Self {
            buffer,
            current_format,
            show_cursor,
            cursor_visual_style,
            configured_cursor_visual_style,
            charset,
            vt52_saved_charset,
            vt52_saved_modes,
            saved_modes,
            saved_decsc,
            write_tx: _,                   // transport: survives both
            dropped_replies: _,            // diagnostic counter: survives both
            reply_budget: _,               // transport: survives both
            control_tx: _,                 // transport: survives both
            pending_resize: _,             // transport: survives both
            window_commands: _,            // already-emitted events in transit: survives both
            pending_command_events: _,     // already-emitted events in transit: survives both
            last_command_block_closure: _, // one-shot, read in the same output: survives both
            running_command,
            shell_integration_presence: presence,
            last_graphic_char,
            ascii_cell_scratch: _, // reusable buffer, holds no state between chunks: survives both
            current_working_directory: _, // describes the process, not the screen: survives both
            shell_histfile: _,     // describes the process, not the screen: survives both
            ftcs_state,
            last_exit_code,
            prompt_click: click,
            color_state,
            color_stack,
            allow_column_mode_switch,
            allow_alt_screen: _, // xterm does not reset it: survives both
            pre_deccolm_width,
            reflow_log: _, // consumers' anchor history: `full_reset` invalidates it, soft keeps it
            output_generation: _, // only advances: rewound, an old corpus looks current and its stale matches stay on screen
            host_capabilities: _, // host facts (config + platform), not terminal state: survives both
            file_transfer_password: _, // configuration, not terminal state: survives both
            term_name: _,         // the spawned child's TERM, not terminal state: survives both
            pointer_shape_stack,
            progress,
            progress_updated_at,
            multipart_state: multipart,
            kitty_transfer: transfer,
            kitty_transfer_counter: _, // an identity source, not protocol state: survives both
            cell_pixel_width: _,       // font metrics, not terminal state: survives both
            cell_pixel_height: _,      // font metrics, not terminal state: survives both
            cell_size_knowledge: _,    // describes the font metrics above: survives both
            tmux_passthrough_queue: _, // payloads awaiting the parser: survives both
            batch_attention: _,        // says a payload or a hold is waiting: survives both
            reclaim_work: _, // counts input against the cluster table, which a reset keeps: survives both
            modify_other_keys_level,
            application_escape_key,
            in_band_resize_enabled,
            paste_events,
            sixel_display_mode: sixel_mode,
            private_color_registers: color_registers,
            nrc_mode,
            reverse_wrap,
            xt_rev_wrap2,
            vt52_mode,
            insert_mode,
            attribute_change_extent,
            sixel_shared_palette: shared_palette,
            s8c1t_mode,
            kitty_keyboard_stack,
            pending_osc99: osc99,
            program_status,
            multi_cursor,
            consent_requests: _, // not screen state; a reset must not orphan a shown prompt: survives both
            paced_replies: _, // a transfer is not screen state; a reset must not truncate one: survives both
            file_transfers: _, // a transfer is not screen state; a reset must not abort one: survives both
            kitty_clipboard_write: clip_write,
            kitty_clipboard_reads, // a read in flight and its allow-list survive both; paste passwords do not
            image_consent: _,      // grant, denial, waiting request and refusal notice survive both
        } = self;

        // ── Reset by both kinds ──────────────────────────────────────────
        *show_cursor = Dectcem::Show;
        *cursor_visual_style = configured_cursor_visual_style.clone();
        *charset = CharsetState::default();
        *current_format = FormatTag::default();
        reset_colors(color_state, color_stack, kind);
        clear_stacks(pointer_shape_stack, kitty_keyboard_stack);
        reset_progress(progress, progress_updated_at);
        reset_input_modes(modify_other_keys_level, insert_mode, nrc_mode);
        reset_reverse_wrap(reverse_wrap, xt_rev_wrap2);
        reset_paste_events(paste_events, kitty_clipboard_reads);
        saved_modes.clear_side_effect_free(); // other saved modes survive: see `saved_modes.rs`
        // The spec removes the extra cursors on reset; their colours go with them.
        multi_cursor.reset();

        // ── Reset per kind ───────────────────────────────────────────────
        match kind {
            ResetKind::Hard => {
                reset_screen_state(buffer, saved_decsc, attribute_change_extent);
                *last_graphic_char = None;
                reset_shell_state(ftcs_state, last_exit_code, running_command, presence, click);
                reset_column_mode(allow_column_mode_switch, pre_deccolm_width);
                reset_session_records(multipart, transfer, osc99, clip_write, program_status);
                reset_report_toggles(application_escape_key, in_band_resize_enabled);
                reset_sixel(sixel_mode, color_registers, shared_palette);
                reset_parser_modes(vt52_mode, vt52_saved_charset, vt52_saved_modes, s8c1t_mode);
            }
            // Soft keeps (today's behaviour, no table row): the REP
            // character, FTCS state, the running command and the shell-integration
            // latch (the command is still running), the colour overrides, the
            // saved colour stack (xterm's soft reset leaves it alone), ?40, the
            // sixel and S8C1T/DECANM state (and with it the pre-VT52
            // charset and modes, which leaving VT52 mode restores; DECSTR
            // is a CSI sequence, which VT52 mode never dispatches, so no
            // save is held when it arrives), ?7727, ?2048, OSC 99
            // accumulators, in-flight image transfers and placements.
            // It also keeps every program-status record: the Program
            // Status Protocol's "Records and ids" section says RIS removes them
            // and DECSTR does not, because the records describe programs
            // the terminal is hosting, not modes DECSTR resets.
            // It keeps the DECSACE selection too: VT510 Table 5-9 does not
            // list it, and xterm clears it only for RIS (kitty also clears it
            // on DECSTR).
            ResetKind::Soft => soft_reset_buffer(buffer, saved_decsc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ResetKind;
    use crate::terminal_handler::TerminalHandler;
    use freminal_common::buffer_states::mode::Mode;
    use freminal_common::buffer_states::osc_notify_99::parse_osc_99;
    use freminal_common::buffer_states::sixel::{MAX_PALETTE, default_sixel_palette};

    /// A shared palette that differs from the default, so "kept" and "reset"
    /// cannot be confused.
    fn custom_palette() -> Box<[(u8, u8, u8); MAX_PALETTE]> {
        let mut palette = default_sixel_palette();
        palette[1] = (1, 2, 3);
        Box::new(palette)
    }

    #[test]
    fn ris_discards_the_sixel_shared_palette() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.sixel_shared_palette = Some(custom_palette());

        handler.reset(ResetKind::Hard);

        assert!(
            handler.sixel_shared_palette.is_none(),
            "RIS must discard the persistent sixel palette (xterm ReallyReset)"
        );
    }

    #[test]
    fn ris_returns_the_attribute_change_extent_to_the_stream() {
        use freminal_common::buffer_states::attribute_change_extent::AttributeChangeExtent;

        let mut handler = TerminalHandler::new(80, 24);
        handler.attribute_change_extent = AttributeChangeExtent::Rectangle;

        handler.reset(ResetKind::Hard);

        assert_eq!(
            handler.attribute_change_extent,
            AttributeChangeExtent::Stream
        );
    }

    #[test]
    fn decstr_keeps_the_attribute_change_extent() {
        use freminal_common::buffer_states::attribute_change_extent::AttributeChangeExtent;

        let mut handler = TerminalHandler::new(80, 24);
        handler.attribute_change_extent = AttributeChangeExtent::Rectangle;

        handler.reset(ResetKind::Soft);

        assert_eq!(
            handler.attribute_change_extent,
            AttributeChangeExtent::Rectangle,
            "VT510 Table 5-9 has no DECSACE row; xterm clears it only for RIS"
        );
    }

    #[test]
    fn decstr_keeps_the_sixel_shared_palette() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.sixel_shared_palette = Some(custom_palette());

        handler.reset(ResetKind::Soft);

        assert!(
            handler.sixel_shared_palette.is_some(),
            "DECSTR keeps the sixel state: the reset table has no row for it"
        );
    }

    #[test]
    fn both_resets_clear_only_the_bare_form_saved_modes() {
        use freminal_common::buffer_states::{
            mode::SetMode,
            xtsave::{SavedModeKey, XtModeSelection},
        };

        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let mut handler = TerminalHandler::new(80, 24);
            let hidden = Mode::terminal_mode_from_params(b"?25", SetMode::DecRst);
            let origin_on = Mode::terminal_mode_from_params(b"?6", SetMode::DecSet);
            handler.store_saved_mode(SavedModeKey::CursorVisible, hidden);
            handler.store_saved_mode(SavedModeKey::Origin, origin_on.clone());

            handler.reset(kind);

            assert_eq!(
                handler.mode_to_restore(
                    SavedModeKey::CursorVisible,
                    &XtModeSelection::SideEffectFree
                ),
                Mode::terminal_mode_from_params(b"?25", SetMode::DecSet),
                "{kind:?} returns the bare set to its defaults"
            );
            assert_eq!(
                handler.mode_to_restore(
                    SavedModeKey::Origin,
                    &XtModeSelection::Listed(vec![SavedModeKey::Origin])
                ),
                origin_on,
                "{kind:?} keeps entries outside the bare set"
            );
        }
    }

    #[test]
    fn both_resets_keep_the_cell_size_knowledge() {
        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let mut handler = TerminalHandler::new(80, 24);
            handler.reset(kind);
            assert_eq!(
                handler.grid_pixel_size(80, 24),
                (0, 0),
                "{kind:?} must not invent a cell size"
            );

            handler.handle_resize(80, 24, 9, 17);
            handler.reset(kind);
            assert_eq!(
                handler.grid_pixel_size(80, 24),
                (80 * 9, 24 * 17),
                "{kind:?} must keep the reported font metrics"
            );
        }
    }

    /// A handler holding an accumulating identified transfer, an
    /// accumulating id-less one, and a tombstone, none of them finished.
    fn handler_with_pending_osc99() -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        for (metadata, payload) in [
            ("i=held:d=0", &b"head"[..]),
            ("i=dropped:d=0:e=1", b"@@@@"),
            // Last: an identified chunk discards an accumulating id-less one.
            ("d=0", b"head"),
        ] {
            let chunk = parse_osc_99(metadata.as_bytes(), payload).expect("a valid sequence");
            assert!(handler.reassemble_osc99(&chunk).is_none());
        }
        assert_eq!(handler.pending_osc99.identified_len(), 2);
        assert!(handler.pending_osc99.get(None).is_some());
        handler
    }

    #[test]
    fn decstr_keeps_the_pending_osc99_state() {
        let mut handler = handler_with_pending_osc99();

        handler.reset(ResetKind::Soft);

        assert_eq!(
            handler.pending_osc99.identified_len(),
            2,
            "DECSTR keeps in-flight OSC 99 transfers: the reset table has no row for them"
        );
        assert!(handler.pending_osc99.get(None).is_some());

        // And they still complete: the tail of the kept transfer joins it.
        let tail = parse_osc_99(b"i=held", b"-tail").expect("a valid sequence");
        let finalized = handler
            .reassemble_osc99(&tail)
            .expect("the kept transfer finalizes");
        assert_eq!(finalized.title, "head-tail");
    }

    #[test]
    fn both_resets_leave_a_pending_consent_request_pending() {
        use crate::terminal_handler::{ConsentReceipt, ProtocolOwner, SessionKey};
        use freminal_common::buffer_states::{
            consent::{ConsentAnswer, ConsentDecision, ConsentProtocol, SessionChoice},
            window_manipulation::WindowManipulation,
        };

        for kind in [ResetKind::Hard, ResetKind::Soft] {
            let mut handler = TerminalHandler::new(80, 24);
            let owner = ProtocolOwner::FileTransfer(SessionKey::new(3));
            let id = handler
                .request_consent(
                    ConsentProtocol::file_send(),
                    SessionChoice::NotOffered,
                    owner,
                )
                .expect("a request is accepted");
            assert!(matches!(
                handler.take_window_commands().as_slice(),
                [WindowManipulation::RequestConsent { .. }]
            ));

            handler.reset(kind);

            assert_eq!(
                handler.deliver_consent(id, ConsentAnswer::Decided(ConsentDecision::Allowed)),
                ConsentReceipt::Delivered {
                    owner,
                    decision: ConsentDecision::Allowed
                },
                "{kind:?} must not orphan a prompt the GUI is showing"
            );
        }
    }

    #[test]
    fn ris_clears_the_pending_osc99_state() {
        let mut handler = handler_with_pending_osc99();

        handler.reset(ResetKind::Hard);

        assert!(
            handler.pending_osc99.is_empty(),
            "RIS must discard every in-flight OSC 99 transfer, tombstones included"
        );
        handler.pending_osc99.assert_costs_consistent();

        // A tail arriving after RIS starts afresh instead of joining the old head.
        let tail = parse_osc_99(b"i=held", b"tail").expect("a valid sequence");
        let finalized = handler
            .reassemble_osc99(&tail)
            .expect("a fresh complete notification finalizes");
        assert_eq!(finalized.title, "tail");
    }
}
