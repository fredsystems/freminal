// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty's colour-control sequence, `OSC 21`, for [`TerminalHandler`].
//!
//! One sequence carries any number of `key[=value]` items. They are applied in
//! wire order, and every query is answered from the state as it stands at that
//! item, so `foreground=white;foreground=?` reports white. The replies to the
//! whole sequence travel in one `OSC 21 ; ... ST` reply, in item order; a
//! sequence with no query and no unknown key sends nothing.
//!
//! The same module owns the colour a dynamic cursor takes
//! ([`TerminalHandler::cursor_cell_foreground`]): the colour of the text on the
//! cell the cursor is drawn over.
//!
//! See <https://sw.kovidgoyal.net/kitty/color-stack/>, "Setting and querying
//! colors".

use freminal_buffer::cell::Cell;
use freminal_common::{
    base64,
    buffer_states::{
        cursor::StateColors,
        modes::decscnm::ScreenInversion,
        osc_color_control::{ColorControlItem, ColorControlKey, ColorControlOp},
        osc_terminator::OscTerminator,
    },
    colors::{ColorSetting, DynamicColorSlot, TransparentColorSetting},
};

use super::{TerminalHandler, osc_colors::rgb_spec_8bit};

/// The name `OSC 21` uses for `slot`.
const fn slot_name(slot: DynamicColorSlot) -> &'static str {
    match slot {
        DynamicColorSlot::Foreground => "foreground",
        DynamicColorSlot::Background => "background",
        DynamicColorSlot::Cursor => "cursor",
        DynamicColorSlot::SelectionBackground => "selection_background",
        DynamicColorSlot::SelectionForeground => "selection_foreground",
        DynamicColorSlot::CursorText => "cursor_text",
        DynamicColorSlot::VisualBell => "visual_bell",
    }
}

/// The key text of a reply field: the canonical name, or the palette key
/// exactly as the sender wrote it (leading zeros included).
fn key_text(key: ColorControlKey) -> String {
    match key {
        ColorControlKey::Slot(slot) => slot_name(slot).to_owned(),
        ColorControlKey::Palette(key) => key.text(),
        ColorControlKey::TransparentBackground(key) => key.text(),
    }
}

/// Whether `item` asks for a dynamic `foreground` or `background`, which has
/// no dynamic form.
const fn is_dynamic_default_colour(item: &ColorControlItem) -> bool {
    matches!(
        item,
        ColorControlItem::Known {
            key: ColorControlKey::Slot(DynamicColorSlot::Foreground | DynamicColorSlot::Background),
            op: ColorControlOp::Dynamic,
        }
    )
}

impl TerminalHandler {
    /// Apply the items of an `OSC 21` sequence and answer its queries.
    ///
    /// - `key=<colour>` sets the colour; `key` alone restores its default.
    /// - `key=` (empty) makes a slot dynamic. `foreground` and `background`
    ///   have no dynamic form, so the field is ignored there, as it is for a
    ///   palette entry; one debug line per sequence counts the ignored ones.
    /// - `key=?` adds `key=<rgb:rr/gg/bb>` to the reply. A slot with no single
    ///   colour to report (dynamic, or `cursor_text` and `visual_bell` at
    ///   their defaults) adds `key=` with nothing after it. A palette key is
    ///   echoed as the sender wrote it, so `007=?` is answered `007=...`.
    /// - `transparent_background_colorN=<colour>[@<opacity>]` sets a
    ///   transparent background colour, `transparent_background_colorN=`
    ///   empties it and the bare key returns it to the configured colour.
    ///   Its query is answered `rgb:rr/gg/bb@opacity`, or with nothing after
    ///   the `=` for an empty slot. The digit may carry leading zeros, which
    ///   the reply echoes as written, like a palette key.
    /// - An unrecognised key adds `unknown=<base64 of the key>`; the key is
    ///   never echoed raw.
    pub(super) fn handle_osc_color_control(
        &mut self,
        items: &[ColorControlItem],
        terminator: OscTerminator,
    ) {
        let ignored = items
            .iter()
            .filter(|item| is_dynamic_default_colour(item))
            .count();
        if ignored > 0 {
            tracing::debug!(
                "OSC 21: {ignored} dynamic foreground/background field(s) not applicable, ignored"
            );
        }
        let mut fields: Vec<String> = Vec::new();
        for item in items {
            match item {
                ColorControlItem::Known { key, op } => {
                    self.apply_color_control(*key, *op, &mut fields);
                }
                ColorControlItem::Unknown(name) => {
                    fields.push(format!("unknown={}", base64::encode_unpadded(name)));
                }
            }
        }
        if !fields.is_empty() {
            self.write_osc_response(&format!("21;{}", fields.join(";")), terminator);
        }
    }

    /// Apply one known item; a query appends its reply field to `fields`.
    fn apply_color_control(
        &mut self,
        key: ColorControlKey,
        op: ColorControlOp,
        fields: &mut Vec<String>,
    ) {
        match (key, op) {
            (ColorControlKey::Slot(slot), ColorControlOp::Set(rgb)) => {
                self.color_state.set_setting(slot, ColorSetting::Fixed(rgb));
            }
            // A dynamic foreground or background is counted and logged once
            // per sequence by the caller; the parser drops a dynamic palette
            // entry. Nothing to do for either.
            (
                ColorControlKey::Slot(DynamicColorSlot::Foreground | DynamicColorSlot::Background)
                | ColorControlKey::Palette(_),
                ColorControlOp::Dynamic,
            ) => {}
            (ColorControlKey::Slot(slot), ColorControlOp::Dynamic) => {
                self.color_state.set_setting(slot, ColorSetting::Dynamic);
            }
            (ColorControlKey::Slot(slot), ColorControlOp::Reset) => {
                self.color_state.reset_dynamic(slot);
            }
            (ColorControlKey::Palette(key), ColorControlOp::Set(rgb)) => {
                self.color_state.set_palette(key.index, rgb);
            }
            (ColorControlKey::Palette(key), ColorControlOp::Reset) => {
                self.color_state.reset_palette(key.index);
            }
            (
                ColorControlKey::TransparentBackground(key),
                ColorControlOp::SetTransparent(color),
            ) => {
                self.color_state
                    .set_transparent_setting(key.index, TransparentColorSetting::Fixed(color));
            }
            // `key=` empties the slot, hiding any configured colour.
            (ColorControlKey::TransparentBackground(key), ColorControlOp::Dynamic) => {
                self.color_state
                    .set_transparent_setting(key.index, TransparentColorSetting::Unset);
            }
            // A bare key returns the slot to its configured colour.
            (ColorControlKey::TransparentBackground(key), ColorControlOp::Reset) => {
                self.color_state.reset_transparent(key.index);
            }
            (key, ColorControlOp::Query) => {
                let value = self.color_control_query_value(key);
                fields.push(format!("{}={value}", key_text(key)));
            }
            // The parser pairs `SetTransparent` only with the transparent keys
            // and `Set` only with the others.
            (_, ColorControlOp::SetTransparent(_))
            | (ColorControlKey::TransparentBackground(_), ColorControlOp::Set(_)) => {}
        }
    }

    /// The value `OSC 21` reports for `key`: `rgb:rr/gg/bb`, empty when the key
    /// has no single colour (a dynamic slot, `cursor_text` / `visual_bell` at
    /// their defaults, or an empty transparent slot), or for a transparent
    /// background colour `rgb:rr/gg/bb@opacity` with the opacity to four
    /// decimals. A transparent colour that follows the window reports the
    /// window background opacity last delivered to this pane.
    fn color_control_query_value(&self, key: ColorControlKey) -> String {
        match key {
            ColorControlKey::Palette(key) => rgb_spec_8bit(self.color_state.palette_rgb(key.index)),
            ColorControlKey::Slot(slot) => self
                .color_state
                .effective_dynamic(slot)
                .map_or_else(String::new, rgb_spec_8bit),
            ColorControlKey::TransparentBackground(key) => self
                .color_state
                .transparent_background_colors()
                .get(key.index)
                .map_or_else(String::new, |color| {
                    let opacity = color
                        .opacity
                        .resolve(self.color_state.window_background_opacity());
                    format!("{}@{opacity:.4}", rgb_spec_8bit(color.rgb))
                }),
        }
    }

    /// The colours of the cell the cursor is drawn over.
    ///
    /// The cursor is drawn at the snapshot cursor position. A wide glyph's text
    /// belongs to its head cell, so a cursor on a continuation cell reads the
    /// head. In the pending-wrap state the cursor stays on the last column, so
    /// it reads that cell. A position with no stored cell (a sparse row) reads
    /// as the default colours, which is what the renderer shows there.
    fn cursor_cell_colors(&self) -> StateColors {
        let pos = self.buffer.cursor_screen_pos();
        let Some(row) = self
            .buffer
            .screen_row_index(pos.y)
            .and_then(|index| self.buffer.rows().get(index))
        else {
            return StateColors::default();
        };
        let cells = row.cells();
        let mut col = pos.x;
        while col > 0 && cells.get(col).is_some_and(Cell::is_continuation) {
            col -= 1;
        }
        cells
            .get(col)
            .map_or_else(StateColors::default, |cell| cell.tag().colors)
    }

    /// The colour the text under the cursor is drawn in, as RGB.
    ///
    /// This is the cell's foreground with its own reverse video (SGR 7)
    /// composed with the whole-screen reverse video (DECSCNM) by XOR, exactly
    /// as the renderer composes them: with DECSCNM on, the opposite accessor of
    /// [`StateColors`] gives the swapped colour, and a cell that is also
    /// reversed swaps back. The result is resolved against the current palette
    /// and default colours.
    pub(super) fn cursor_cell_foreground(&mut self) -> (u8, u8, u8) {
        let colors = self.cursor_cell_colors();
        let color = match self.color_state.screen_inversion() {
            ScreenInversion::Reversed => colors.background_color(),
            ScreenInversion::Normal => colors.color(),
        };
        self.color_state.resolved().rgb(color)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::{
        buffer_states::{
            modes::{decscnm::ScreenInversion, s8c1t::S8c1t},
            osc_terminator::OscTerminator,
        },
        colors::{
            BackgroundTransparency, TransparentBackgroundColor, TransparentBackgroundColors,
            TransparentColorIndex, TransparentOpacity,
        },
        pty_write::PtyWrite,
        themes::CATPPUCCIN_MOCHA,
    };

    use super::super::{TerminalHandler, osc_colors::rgb_spec_16bit};
    use super::rgb_spec_8bit;
    use crate::ansi::FreminalAnsiParser;
    use crate::state::internal::TerminalState;

    type Rx = crossbeam_channel::Receiver<PtyWrite>;

    fn handler_with_rx() -> (TerminalHandler, Rx) {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        (handler, rx)
    }

    fn state_with_rx() -> (TerminalState, Rx) {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        (TerminalState::new(tx, None), rx)
    }

    fn feed(handler: &mut TerminalHandler, bytes: &[u8]) {
        let outputs = FreminalAnsiParser::new().push(bytes);
        handler.process_outputs(&outputs);
    }

    fn replies(rx: &Rx) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
            out.push(bytes);
        }
        out
    }

    /// The exact 7-bit reply for `body`: `ESC ] body ESC \`.
    fn reply(body: &str) -> Vec<u8> {
        let mut v = b"\x1b]".to_vec();
        v.extend_from_slice(body.as_bytes());
        v.extend_from_slice(b"\x1b\\");
        v
    }

    fn spec(rgb: (u8, u8, u8)) -> String {
        rgb_spec_8bit(rgb)
    }

    /// Deliver `window_opacity` the way the host does, with no configured
    /// transparent colours.
    fn deliver_opacity(handler: &mut TerminalHandler, window_opacity: f32) {
        handler.set_background_transparency(BackgroundTransparency {
            window_opacity,
            configured: TransparentBackgroundColors::empty(),
        });
    }

    // ------------------------------------------------------------------
    // Reply framing and content
    // ------------------------------------------------------------------

    #[test]
    fn rgb_spec_8bit_is_two_lowercase_hex_digits_per_channel() {
        assert_eq!(rgb_spec_8bit((0, 0, 0)), "rgb:00/00/00");
        assert_eq!(rgb_spec_8bit((255, 255, 255)), "rgb:ff/ff/ff");
        assert_eq!(rgb_spec_8bit((0x0a, 0xb0, 0x5c)), "rgb:0a/b0/5c");
    }

    #[test]
    fn reply_is_exact_seven_bit_bytes() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;foreground=red;foreground=?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![b"\x1b]21;foreground=rgb:ff/00/00\x1b\\".to_vec()]
        );
    }

    #[test]
    fn reply_is_exact_eight_bit_bytes_under_s8c1t() {
        let (mut handler, rx) = handler_with_rx();
        handler.set_s8c1t_mode(S8c1t::EightBit);
        feed(&mut handler, b"\x1b]21;foreground=red;foreground=?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![b"\x9d21;foreground=rgb:ff/00/00\x9c".to_vec()]
        );
    }

    #[test]
    fn defaults_report_the_theme_and_empty_for_slots_without_a_colour() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;foreground=?;cursor_text=?;visual_bell=?\x1b\\",
        );
        let body = format!(
            "21;foreground={};cursor_text=;visual_bell=",
            spec(CATPPUCCIN_MOCHA.foreground)
        );
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn every_named_slot_reports_its_theme_default() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;background=?;cursor=?;selection_background=?;selection_foreground=?\x1b\\",
        );
        let body = format!(
            "21;background={};cursor={};selection_background={};selection_foreground={}",
            spec(CATPPUCCIN_MOCHA.background),
            spec(CATPPUCCIN_MOCHA.cursor),
            spec(CATPPUCCIN_MOCHA.selection_bg),
            spec(CATPPUCCIN_MOCHA.selection_fg),
        );
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn a_query_sees_a_set_earlier_in_the_same_sequence() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;foreground=white;foreground=?\x1b\\");
        assert_eq!(replies(&rx), vec![reply("21;foreground=rgb:ff/ff/ff")]);
    }

    #[test]
    fn sets_and_resets_alone_send_nothing() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;foreground=red;cursor=;background;1=blue;2\x1b\\",
        );
        assert_eq!(replies(&rx), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_dynamic_slot_queries_as_empty_and_osc_17_answers_the_theme() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;selection_background=;selection_background=?\x1b\\",
        );
        feed(&mut handler, b"\x1b]17;?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![
                reply("21;selection_background="),
                reply(&format!(
                    "17;{}",
                    rgb_spec_16bit(CATPPUCCIN_MOCHA.selection_bg)
                )),
            ]
        );
    }

    #[test]
    fn osc_19_on_a_dynamic_selection_foreground_answers_the_theme() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;selection_foreground=\x1b\\");
        feed(&mut handler, b"\x1b]19;?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![reply(&format!(
                "19;{}",
                rgb_spec_16bit(CATPPUCCIN_MOCHA.selection_fg)
            ))]
        );
    }

    #[test]
    fn dynamic_foreground_and_background_are_ignored() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;foreground=red;background=blue;foreground=;background=\x1b\\",
        );
        feed(&mut handler, b"\x1b]21;foreground=?;background=?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![reply("21;foreground=rgb:ff/00/00;background=rgb:00/00/ff")]
        );
    }

    #[test]
    fn resetting_a_slot_restores_the_theme() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;foreground=red;foreground;foreground=?\x1b\\",
        );
        let body = format!("21;foreground={}", spec(CATPPUCCIN_MOCHA.foreground));
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    // ------------------------------------------------------------------
    // Palette
    // ------------------------------------------------------------------

    #[test]
    fn palette_set_query_and_reset_echo_the_key_as_received() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;1=red;1=?;001=?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![reply("21;1=rgb:ff/00/00;001=rgb:ff/00/00")]
        );

        feed(&mut handler, b"\x1b]21;1;1=?\x1b\\");
        let body = format!("21;1={}", spec(CATPPUCCIN_MOCHA.ansi[1]));
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn a_palette_key_is_echoed_with_exactly_the_leading_zeros_it_had() {
        let (mut handler, rx) = handler_with_rx();
        let theme = |index: usize| spec(CATPPUCCIN_MOCHA.ansi[index]);
        feed(
            &mut handler,
            b"\x1b]21;0=?;00=?;000=?;7=?;007=?;0007=?;255=?;00255=?\x1b\\",
        );
        let body = format!(
            "21;0={};00={};000={};7={};007={};0007={};255={};00255={}",
            theme(0),
            theme(0),
            theme(0),
            theme(7),
            theme(7),
            theme(7),
            spec(handler.color_state.palette_rgb(255)),
            spec(handler.color_state.palette_rgb(255)),
        );
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn a_padded_palette_key_sets_and_resets_the_same_entry() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;007=red;7=?\x1b\\");
        assert_eq!(replies(&rx), vec![reply("21;7=rgb:ff/00/00")]);
        feed(&mut handler, b"\x1b]21;0007;07=?\x1b\\");
        let body = format!("21;07={}", spec(CATPPUCCIN_MOCHA.ansi[7]));
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn a_key_with_thousands_of_zeros_is_echoed_whole_within_the_osc_cap() {
        let (mut handler, rx) = handler_with_rx();
        let zeros = "0".repeat(5000);
        feed(&mut handler, format!("\x1b]21;{zeros}7=?\x1b\\").as_bytes());
        let sent = replies(&rx);
        assert_eq!(sent.len(), 1);
        let expected = format!("21;{zeros}7={}", spec(CATPPUCCIN_MOCHA.ansi[7]));
        assert_eq!(sent[0], reply(&expected));
    }

    #[test]
    fn dynamic_foreground_and_background_fields_are_logged_once_per_sequence() {
        let (mut handler, _rx) = handler_with_rx();
        let events = crate::log_capture::capture(|| {
            feed(
                &mut handler,
                b"\x1b]21;foreground=;background=;foreground=;cursor=\x1b\\",
            );
        });
        let mentions: Vec<_> = events
            .iter()
            .filter(|(_, text)| text.contains("not applicable"))
            .collect();
        assert_eq!(mentions.len(), 1, "{events:?}");
        assert!(mentions[0].1.contains('3'), "{mentions:?}");
    }

    #[test]
    fn a_sequence_without_dynamic_default_fields_logs_nothing_about_them() {
        let (mut handler, _rx) = handler_with_rx();
        let events = crate::log_capture::capture(|| {
            feed(&mut handler, b"\x1b]21;foreground=red;cursor=\x1b\\");
        });
        assert!(
            events
                .iter()
                .all(|(_, text)| !text.contains("not applicable")),
            "{events:?}"
        );
    }

    #[test]
    fn a_palette_set_shares_state_with_osc_4() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]4;5;#102030\x1b\\");
        feed(&mut handler, b"\x1b]21;5=?\x1b\\");
        assert_eq!(replies(&rx), vec![reply("21;5=rgb:10/20/30")]);
    }

    // ------------------------------------------------------------------
    // Unknown keys
    // ------------------------------------------------------------------

    #[test]
    fn an_unknown_key_is_reported_as_unpadded_base64_in_order() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;foreground=red;nonsense=?;foreground=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;unknown=bm9uc2Vuc2U;foreground=rgb:ff/00/00")]
        );
    }

    #[test]
    fn transparent_background_keys_outside_one_to_seven_are_unknown() {
        let (mut handler, rx) = handler_with_rx();
        let engine = freminal_common::base64::encode_unpadded;
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color0=?;transparent_background_color8=red@0.5\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(&format!(
                "21;unknown={};unknown={}",
                engine(b"transparent_background_color0"),
                engine(b"transparent_background_color8"),
            ))]
        );
    }

    // ------------------------------------------------------------------
    // Transparent background colours
    // ------------------------------------------------------------------

    #[test]
    fn a_transparent_key_with_leading_zeros_is_echoed_as_sent_and_names_the_same_slot() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color007=?;transparent_background_color07=red@0.5;transparent_background_color7=?;transparent_background_color007=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color007=;transparent_background_color7=rgb:ff/00/00@0.5000;transparent_background_color007=rgb:ff/00/00@0.5000"
            )]
        );
    }

    #[test]
    fn a_zero_padded_out_of_range_transparent_key_is_unknown() {
        let (mut handler, rx) = handler_with_rx();
        let engine = freminal_common::base64::encode_unpadded;
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color008=?;transparent_background_color00=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(&format!(
                "21;unknown={};unknown={}",
                engine(b"transparent_background_color008"),
                engine(b"transparent_background_color00"),
            ))]
        );
    }

    #[test]
    fn a_set_transparent_colour_is_reported_with_its_colour_and_opacity() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@0.5;transparent_background_color1=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color1=rgb:ff/00/00@0.5000"
            )]
        );
    }

    #[test]
    fn a_set_transparent_colour_is_reported_in_eight_bit_framing_under_s8c1t() {
        let (mut handler, rx) = handler_with_rx();
        handler.set_s8c1t_mode(S8c1t::EightBit);
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color7=red@0.5;transparent_background_color7=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![b"\x9d21;transparent_background_color7=rgb:ff/00/00@0.5000\x9c".to_vec()]
        );
    }

    #[test]
    fn a_transparent_colour_without_an_opacity_follows_the_delivered_window_opacity() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color2=blue;transparent_background_color2=?\x1b\\",
        );
        // Nothing delivered yet: the window is opaque.
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color2=rgb:00/00/ff@1.0000"
            )]
        );

        deliver_opacity(&mut handler, 0.8);
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color2=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color2=rgb:00/00/ff@0.8000"
            )]
        );
    }

    #[test]
    fn a_negative_opacity_follows_the_window_and_a_fixed_one_does_not() {
        let (mut handler, rx) = handler_with_rx();
        deliver_opacity(&mut handler, 0.25);
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@-1;transparent_background_color2=red@0.5;transparent_background_color1=?;transparent_background_color2=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color1=rgb:ff/00/00@0.2500;transparent_background_color2=rgb:ff/00/00@0.5000"
            )]
        );
    }

    #[test]
    fn an_emptied_transparent_slot_queries_as_empty() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color3=red@0.5;transparent_background_color3=;transparent_background_color3=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;transparent_background_color3=")]
        );
    }

    #[test]
    fn resetting_a_transparent_slot_returns_it_to_the_empty_configured_colour() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color4=red@0.5;transparent_background_color4;transparent_background_color4=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;transparent_background_color4=")]
        );
    }

    #[test]
    fn an_untouched_transparent_slot_queries_as_empty() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color5=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;transparent_background_color5=")]
        );
    }

    #[test]
    fn transparent_sets_and_resets_alone_send_nothing() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@0.5;transparent_background_color1=;transparent_background_color1\x1b\\",
        );
        assert_eq!(replies(&rx), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn transparent_and_other_items_are_answered_in_one_reply_in_order() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@0.5;foreground=?;transparent_background_color1=?\x1b\\",
        );
        let body = format!(
            "21;foreground={};transparent_background_color1=rgb:ff/00/00@0.5000",
            spec(CATPPUCCIN_MOCHA.foreground)
        );
        assert_eq!(replies(&rx), vec![reply(&body)]);
    }

    #[test]
    fn a_delivered_configured_colour_answers_for_a_reset_or_untouched_slot_but_not_an_emptied_one()
    {
        let (mut handler, rx) = handler_with_rx();
        let slot = |n: u8| TransparentColorIndex::new(n).expect("slot in 1..=7");
        let configured = TransparentBackgroundColor {
            rgb: (0x10, 0x20, 0x30),
            opacity: TransparentOpacity::Window,
        };
        handler.set_background_transparency(BackgroundTransparency {
            window_opacity: 0.5,
            configured: TransparentBackgroundColors::empty()
                .with(slot(1), Some(configured))
                .with(slot(2), Some(configured))
                .with(slot(3), Some(configured)),
        });

        // Slot 1 is untouched, slot 2 is set then reset with a bare key, slot 3
        // is emptied with `key=`.
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color2=red@0.25;transparent_background_color2;transparent_background_color3=;transparent_background_color1=?;transparent_background_color2=?;transparent_background_color3=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color1=rgb:10/20/30@0.5000;transparent_background_color2=rgb:10/20/30@0.5000;transparent_background_color3="
            )]
        );

        // Delivering a new list replaces the configured colours.
        handler.set_background_transparency(BackgroundTransparency::default());
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;transparent_background_color1=")]
        );
    }

    #[test]
    fn a_nan_window_opacity_is_ignored_and_others_are_clamped() {
        let (mut handler, _rx) = handler_with_rx();
        deliver_opacity(&mut handler, 0.4);
        deliver_opacity(&mut handler, f32::NAN);
        assert!((handler.window_background_opacity() - 0.4).abs() < f32::EPSILON);
        deliver_opacity(&mut handler, 7.0);
        assert!((handler.window_background_opacity() - 1.0).abs() < f32::EPSILON);
        deliver_opacity(&mut handler, -3.0);
        assert!(handler.window_background_opacity().abs() < f32::EPSILON);
    }

    #[test]
    fn the_colour_stack_saves_and_restores_transparent_colours() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@0.5\x1b\\\x1b[#P",
        );
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=blue@0.25;transparent_background_color2=green\x1b\\",
        );
        feed(
            &mut handler,
            b"\x1b[#Q\x1b]21;transparent_background_color1=?;transparent_background_color2=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color1=rgb:ff/00/00@0.5000;transparent_background_color2="
            )]
        );
    }

    #[test]
    fn an_indexed_colour_stack_slot_keeps_transparent_colours() {
        let (mut handler, rx) = handler_with_rx();
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color3=red@0.5\x1b\\\x1b[3#P",
        );
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color3=\x1b\\",
        );
        feed(
            &mut handler,
            b"\x1b[3#Q\x1b]21;transparent_background_color3=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color3=rgb:ff/00/00@0.5000"
            )]
        );
    }

    #[test]
    fn a_hard_reset_clears_transparent_colours_and_a_soft_reset_keeps_them() {
        let (mut handler, rx) = handler_with_rx();
        deliver_opacity(&mut handler, 0.6);
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=red@-1\x1b\\\x1b[!p",
        );
        feed(
            &mut handler,
            b"\x1b]21;transparent_background_color1=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply(
                "21;transparent_background_color1=rgb:ff/00/00@0.6000"
            )],
            "DECSTR keeps the colour and the window opacity"
        );

        feed(
            &mut handler,
            b"\x1bc\x1b]21;transparent_background_color1=?\x1b\\",
        );
        assert_eq!(
            replies(&rx),
            vec![reply("21;transparent_background_color1=")],
            "RIS clears the colour"
        );
        assert!(
            (handler.window_background_opacity() - 0.6).abs() < f32::EPSILON,
            "RIS leaves the window opacity alone"
        );
    }

    #[test]
    fn an_unknown_key_with_control_bytes_never_reaches_the_reply_raw() {
        let (mut handler, rx) = handler_with_rx();
        // The key holds BEL, a C1 byte and DEL; ESC is the sequence terminator's
        // own byte, so it reaches the handler through a directly built item.
        let key: &[u8] = b"a\x07b\x9bc\x7fd\x1be";
        handler.handle_osc_color_control(
            &[
                freminal_common::buffer_states::osc_color_control::ColorControlItem::Unknown(
                    Box::from(key),
                ),
            ],
            OscTerminator::St,
        );
        let sent = replies(&rx);
        assert_eq!(sent.len(), 1);
        let body = &sent[0][2..sent[0].len() - 2];
        let text = std::str::from_utf8(body).expect("reply body is ASCII");
        assert_eq!(
            text,
            format!(
                "21;unknown={}",
                freminal_common::base64::encode_unpadded(key)
            )
        );
        assert!(
            body.iter().all(|b| (0x20..0x7f).contains(b)),
            "reply body must be printable ASCII: {body:?}"
        );
    }

    // ------------------------------------------------------------------
    // Shared state with OSC 10 / 11
    // ------------------------------------------------------------------

    #[test]
    fn osc_10_and_osc_21_share_the_foreground_both_ways() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]10;#102030\x1b\\");
        feed(&mut handler, b"\x1b]21;foreground=?\x1b\\");
        feed(&mut handler, b"\x1b]21;foreground=red\x1b\\");
        feed(&mut handler, b"\x1b]10;?\x1b\\");
        assert_eq!(
            replies(&rx),
            vec![
                reply("21;foreground=rgb:10/20/30"),
                reply("10;rgb:ffff/0000/0000"),
            ]
        );
    }

    // ------------------------------------------------------------------
    // Cache invalidation
    // ------------------------------------------------------------------

    #[test]
    fn cursor_text_and_visual_bell_do_not_rebuild_the_resolved_colours() {
        let (mut handler, _rx) = handler_with_rx();
        let before = handler.resolved_colors();
        feed(
            &mut handler,
            b"\x1b]21;cursor_text=red;visual_bell=blue;cursor_text;visual_bell=;cursor=\x1b\\",
        );
        assert!(Arc::ptr_eq(&before, &handler.resolved_colors()));
    }

    #[test]
    fn a_selection_set_rebuilds_the_resolved_colours() {
        let (mut handler, _rx) = handler_with_rx();
        let before = handler.resolved_colors();
        feed(&mut handler, b"\x1b]21;selection_background=red\x1b\\");
        assert!(!Arc::ptr_eq(&before, &handler.resolved_colors()));
    }

    // ------------------------------------------------------------------
    // A dynamic cursor: OSC 12 answers the cursor cell's foreground
    // ------------------------------------------------------------------

    /// The 16-bit OSC 12 reply body for `rgb`.
    fn osc12(rgb: (u8, u8, u8)) -> Vec<u8> {
        reply(&format!("12;{}", rgb_spec_16bit(rgb)))
    }

    /// Make the cursor dynamic, draw `drawn` and leave the cursor on its first
    /// cell, then query OSC 12.
    fn osc12_over(handler: &mut TerminalHandler, rx: &Rx, drawn: &[u8]) -> Vec<Vec<u8>> {
        feed(handler, b"\x1b]21;cursor=\x1b\\");
        feed(handler, drawn);
        feed(handler, b"\x1b]12;?\x1b\\");
        replies(rx)
    }

    #[test]
    fn a_dynamic_cursor_over_coloured_text_answers_that_colour() {
        let (mut handler, rx) = handler_with_rx();
        let red = CATPPUCCIN_MOCHA.ansi[1];
        assert_eq!(
            osc12_over(&mut handler, &rx, b"\x1b[31mX\x1b[D"),
            vec![osc12(red)]
        );
    }

    #[test]
    fn a_dynamic_cursor_over_reverse_video_text_answers_the_cell_background() {
        let (mut handler, rx) = handler_with_rx();
        assert_eq!(
            osc12_over(&mut handler, &rx, b"\x1b[7mX\x1b[D"),
            vec![osc12(CATPPUCCIN_MOCHA.background)]
        );
    }

    #[test]
    fn a_dynamic_cursor_under_decscnm_swaps_and_sgr_7_swaps_back() {
        let (mut handler, rx) = handler_with_rx();
        handler.set_screen_inversion(ScreenInversion::Reversed);
        let plain = osc12_over(&mut handler, &rx, b"\x1b[31mX\x1b[D");
        assert_eq!(plain, vec![osc12(CATPPUCCIN_MOCHA.background)]);

        let both = osc12_over(&mut handler, &rx, b"\x1b[31;7mX\x1b[D");
        assert_eq!(both, vec![osc12(CATPPUCCIN_MOCHA.ansi[1])]);
    }

    #[test]
    fn a_dynamic_cursor_on_a_wide_continuation_reads_the_head_cell() {
        let (mut handler, rx) = handler_with_rx();
        assert_eq!(
            osc12_over(&mut handler, &rx, "\x1b[31m日\x1b[D".as_bytes()),
            vec![osc12(CATPPUCCIN_MOCHA.ansi[1])]
        );
    }

    #[test]
    fn a_dynamic_cursor_over_an_unwritten_cell_answers_the_default_foreground() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;cursor=\x1b\\\x1b]12;?\x1b\\");
        assert_eq!(replies(&rx), vec![osc12(CATPPUCCIN_MOCHA.foreground)]);
    }

    #[test]
    fn a_dynamic_cursor_in_a_pending_wrap_reads_the_last_column_cell() {
        // In the pending-wrap state the cursor stays on the last column, where
        // it is drawn, so a dynamic cursor takes that cell's colour.
        let (mut handler, rx) = handler_with_rx();
        let mut drawn = b"\x1b[31m".to_vec();
        drawn.extend(std::iter::repeat_n(b'x', 80));
        feed(&mut handler, b"\x1b]21;cursor=\x1b\\");
        feed(&mut handler, &drawn);
        feed(&mut handler, b"\x1b]12;?\x1b\\");
        assert_eq!(replies(&rx), vec![osc12(CATPPUCCIN_MOCHA.ansi[1])]);
    }

    #[test]
    fn a_dynamic_cursor_follows_a_changed_default_foreground() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]10;#102030\x1b\\");
        feed(&mut handler, b"\x1b]21;cursor=\x1b\\\x1b]12;?\x1b\\");
        assert_eq!(replies(&rx), vec![osc12((0x10, 0x20, 0x30))]);
    }

    #[test]
    fn osc_21_cursor_query_stays_empty_even_over_coloured_text() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;cursor=\x1b\\\x1b[31mX\x1b[D");
        feed(&mut handler, b"\x1b]21;cursor=?\x1b\\");
        assert_eq!(replies(&rx), vec![reply("21;cursor=")]);
    }

    #[test]
    fn a_fixed_cursor_still_answers_its_colour_over_any_text() {
        let (mut handler, rx) = handler_with_rx();
        feed(&mut handler, b"\x1b]21;cursor=#010203\x1b\\\x1b[31mX\x1b[D");
        feed(&mut handler, b"\x1b]12;?\x1b\\");
        assert_eq!(replies(&rx), vec![osc12((1, 2, 3))]);
    }

    // ------------------------------------------------------------------
    // Through the real TerminalState
    // ------------------------------------------------------------------

    fn state_feed(state: &mut TerminalState, rx: &Rx, bytes: &[u8]) -> Vec<Vec<u8>> {
        state.handle_incoming_data(bytes);
        replies(rx)
    }

    #[test]
    fn decscnm_reaches_the_handler_before_each_osc_output() {
        let (mut state, rx) = state_with_rx();
        state_feed(&mut state, &rx, b"\x1b]21;cursor=\x1b\\");

        // Text, then DECSCNM on, then the query: all in one read.
        let on = state_feed(&mut state, &rx, b"\x1b[31mX\x1b[D\x1b[?5h\x1b]12;?\x1b\\");
        assert_eq!(on, vec![osc12(CATPPUCCIN_MOCHA.background)]);

        // Off again in the same read as the query.
        let off = state_feed(&mut state, &rx, b"\x1b[?5l\x1b]12;?\x1b\\");
        assert_eq!(off, vec![osc12(CATPPUCCIN_MOCHA.ansi[1])]);
    }

    /// A tmux passthrough envelope carrying `inner`, whose ESCs are doubled.
    fn tmux_wrapped(inner: &[u8]) -> Vec<u8> {
        let mut wrapped = b"\x1bPtmux;".to_vec();
        for &byte in inner {
            wrapped.push(byte);
            if byte == 0x1b {
                wrapped.push(0x1b);
            }
        }
        wrapped.extend_from_slice(b"\x1b\\");
        wrapped
    }

    #[test]
    fn a_tmux_wrapped_osc_21_query_gets_one_plain_reply() {
        let (mut state, rx) = state_with_rx();
        let sent = state_feed(
            &mut state,
            &rx,
            &tmux_wrapped(b"\x1b]21;foreground=?\x1b\\"),
        );
        assert_eq!(
            sent,
            vec![reply(&format!(
                "21;foreground={}",
                spec(CATPPUCCIN_MOCHA.foreground)
            ))]
        );
    }

    #[test]
    fn a_tmux_wrapped_push_and_report_get_a_plain_report() {
        let (mut state, rx) = state_with_rx();
        let sent = state_feed(&mut state, &rx, &tmux_wrapped(b"\x1b[#P\x1b[#R"));
        assert_eq!(sent, vec![b"\x1b[?1;1#Q".to_vec()]);
    }

    #[test]
    fn a_tmux_wrapped_osc_12_query_sees_decscnm_over_a_dynamic_cursor() {
        let (mut state, rx) = state_with_rx();
        state_feed(&mut state, &rx, b"\x1b]21;cursor=\x1b\\");
        let sent = state_feed(
            &mut state,
            &rx,
            b"\x1b[31mX\x1b[D\x1b[?5h\x1bPtmux;\x1b\x1b]12;?\x1b\x1b\\\x1b\\",
        );
        assert_eq!(sent, vec![osc12(CATPPUCCIN_MOCHA.background)]);
    }

    #[test]
    fn a_tmux_wrapped_transparent_colour_query_gets_one_plain_reply() {
        let (mut state, rx) = state_with_rx();
        let sent = state_feed(
            &mut state,
            &rx,
            &tmux_wrapped(
                b"\x1b]21;transparent_background_color1=red@0.5;transparent_background_color1=?\x1b\\",
            ),
        );
        assert_eq!(
            sent,
            vec![reply(
                "21;transparent_background_color1=rgb:ff/00/00@0.5000"
            )]
        );
    }

    #[test]
    fn a_transparent_colour_reply_precedes_a_following_da1_reply() {
        let (mut state, rx) = state_with_rx();
        let sent = state_feed(
            &mut state,
            &rx,
            b"\x1b]21;transparent_background_color1=red@0.5;transparent_background_color1=?\x1b\\\x1b[c",
        );
        assert!(sent.len() >= 2, "expected an OSC reply then a DA1 reply");
        assert_eq!(
            sent[0],
            reply("21;transparent_background_color1=rgb:ff/00/00@0.5000")
        );
        assert!(
            sent[1].starts_with(b"\x1b[?"),
            "second reply is DA1: {:?}",
            sent[1]
        );
    }

    #[test]
    fn an_osc_21_reply_precedes_a_following_da1_reply() {
        let (mut state, rx) = state_with_rx();
        let sent = state_feed(&mut state, &rx, b"\x1b]21;foreground=?\x1b\\\x1b[c");
        assert!(sent.len() >= 2, "expected an OSC reply then a DA1 reply");
        assert_eq!(
            sent[0],
            reply(&format!(
                "21;foreground={}",
                spec(CATPPUCCIN_MOCHA.foreground)
            ))
        );
        assert!(
            sent[1].starts_with(b"\x1b[?"),
            "second reply is DA1: {:?}",
            sent[1]
        );
    }
}
