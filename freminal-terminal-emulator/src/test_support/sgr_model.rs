// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! An independent model of what SGR does to a cell's packed attribute word.
//!
//! The terminal handler stores weight, blink and every decoration in one
//! packed three-byte word. This model keeps the same facts as one plain field
//! each and says, per SGR code, which fields that code changes. After every
//! code the real [`FormatTag`] must equal the model field for field, so a code
//! that writes into a neighbouring field, or a clear that misses its own, is a
//! [`Mismatch`] naming the field.
//!
//! The per-code effects follow ECMA-48 8.3.117 and, for the older codes,
//! what the handler has always done: `4` sets a single underline whatever the
//! style was, `21` a double one, `22` clears bold and faint, `221` only bold
//! and `222` only faint. `51` and `52` are one framing state (the last wins),
//! `60`/`61`, `62`/`63` and `64` are three independent ideogram parts that
//! `65` clears together, and `73`/`74` are two independent flags that `75`
//! clears together. Codes that touch no packed field (colours, reverse video's
//! neighbours, fonts, unknown numbers) must leave it untouched. `8` conceals and
//! `28` reveals.
//!
//! Compiled only for this crate's tests and behind the `test-utils` feature,
//! like the rest of [`crate::test_support`].

use freminal_common::buffer_states::{
    cursor::ReverseVideo,
    fonts::{
        BlinkState, Concealment, FontDecorationFlags, FontDecorations, FontWeight, Framing,
        IdeogramOverline, IdeogramStress, IdeogramUnderline, Overline, Subscript, Superscript,
        UnderlineStyle,
    },
    format_tag::FormatTag,
    text_attributes::TextAttributes,
};
use freminal_common::pty_write::PtyWrite;
use freminal_common::sgr::SelectGraphicRendition;

use crate::ansi::FreminalAnsiParser;
use crate::terminal_handler::TerminalHandler;

/// One step of an SGR sequence.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Step {
    /// A bare `CSI <n> m`, as `SelectGraphicRendition::from_usize` reads it.
    Code(usize),
    /// `CSI 4 : <n> m`: an underline with an explicit style.
    Underline(UnderlineStyle),
}

impl Step {
    /// The value the parser hands the handler for this step.
    #[must_use]
    pub fn sgr(self) -> SelectGraphicRendition {
        match self {
            Self::Code(code) => SelectGraphicRendition::from_usize(code),
            Self::Underline(style) => SelectGraphicRendition::UnderlineWithStyle(style),
        }
    }
}

/// An on/off attribute that has no domain enum of its own.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
enum Flag {
    #[default]
    Off,
    On,
}

impl Flag {
    /// Whether `flags` holds `decoration`.
    const fn read(flags: FontDecorationFlags, decoration: FontDecorations) -> Self {
        if flags.contains(decoration) {
            Self::On
        } else {
            Self::Off
        }
    }
}

/// The field a [`Mismatch`] is about.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Field {
    Weight,
    Blink,
    Concealment,
    Underline,
    Italic,
    Faint,
    Strikethrough,
    Overline,
    Framing,
    IdeogramUnderline,
    IdeogramOverline,
    IdeogramStress,
    Superscript,
    Subscript,
    ReverseVideo,
    /// Every field above agrees but the packed word differs, so a bit no
    /// getter reads has been set.
    PackedWord,
}

/// A field whose stored value differs from the model's after a step.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Mismatch {
    /// The field that differs.
    pub field: Field,
    /// The step that was just applied.
    pub step: Step,
}

/// Every field of the packed word, plus reverse video (which lives beside it).
#[derive(Debug, Clone, Copy, Eq, PartialEq, Default)]
pub struct Model {
    weight: FontWeight,
    blink: BlinkState,
    concealment: Concealment,
    underline: UnderlineStyle,
    italic: Flag,
    faint: Flag,
    strikethrough: Flag,
    overline: Overline,
    framing: Framing,
    ideogram_underline: IdeogramUnderline,
    ideogram_overline: IdeogramOverline,
    ideogram_stress: IdeogramStress,
    superscript: Superscript,
    subscript: Subscript,
    reverse: ReverseVideo,
}

impl Model {
    /// The state after `step`: only the field or fields the code owns change.
    pub fn apply(&mut self, step: Step) {
        match step {
            Step::Underline(style) => self.underline = style,
            Step::Code(code) => self.apply_code(code),
        }
    }

    fn apply_code(&mut self, code: usize) {
        match code {
            0 => *self = Self::default(),
            1 => self.weight = FontWeight::Bold,
            2 => self.faint = Flag::On,
            3 => self.italic = Flag::On,
            4 => self.underline = UnderlineStyle::Single,
            5 => self.blink = BlinkState::Slow,
            6 => self.blink = BlinkState::Fast,
            7 => self.reverse = ReverseVideo::On,
            8 => self.concealment = Concealment::Concealed,
            9 => self.strikethrough = Flag::On,
            21 => self.underline = UnderlineStyle::Double,
            22 => {
                self.weight = FontWeight::Normal;
                self.faint = Flag::Off;
            }
            23 => self.italic = Flag::Off,
            24 => self.underline = UnderlineStyle::None,
            25 => self.blink = BlinkState::None,
            27 => self.reverse = ReverseVideo::Off,
            28 => self.concealment = Concealment::Visible,
            29 => self.strikethrough = Flag::Off,
            51 => self.framing = Framing::Framed,
            52 => self.framing = Framing::Encircled,
            53 => self.overline = Overline::On,
            54 => self.framing = Framing::None,
            55 => self.overline = Overline::Off,
            60 => self.ideogram_underline = IdeogramUnderline::Single,
            61 => self.ideogram_underline = IdeogramUnderline::Double,
            62 => self.ideogram_overline = IdeogramOverline::Single,
            63 => self.ideogram_overline = IdeogramOverline::Double,
            64 => self.ideogram_stress = IdeogramStress::Marked,
            65 => {
                self.ideogram_underline = IdeogramUnderline::None;
                self.ideogram_overline = IdeogramOverline::None;
                self.ideogram_stress = IdeogramStress::Off;
            }
            73 => self.superscript = Superscript::On,
            74 => self.subscript = Subscript::On,
            75 => {
                self.superscript = Superscript::Off;
                self.subscript = Subscript::Off;
            }
            221 => self.weight = FontWeight::Normal,
            222 => self.faint = Flag::Off,
            // Colours, fonts, proportional spacing and unknown
            // numbers own no packed field.
            _ => {}
        }
    }

    /// The packed word the model says `tag` must hold.
    #[must_use]
    pub fn attributes(&self) -> TextAttributes {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(self.underline);
        for (flag, decoration) in [
            (self.italic, FontDecorations::Italic),
            (self.faint, FontDecorations::Faint),
            (self.strikethrough, FontDecorations::Strikethrough),
        ] {
            if flag == Flag::On {
                flags.insert(decoration);
            }
        }
        flags.set_overline(self.overline);
        flags.set_framing(self.framing);
        flags.set_ideogram_underline(self.ideogram_underline);
        flags.set_ideogram_overline(self.ideogram_overline);
        flags.set_ideogram_stress(self.ideogram_stress);
        flags.set_superscript(self.superscript);
        flags.set_subscript(self.subscript);
        let mut attrs = TextAttributes::new(self.weight, flags, self.blink);
        attrs.set_concealment(self.concealment);
        attrs
    }

    /// Compare `tag` with the model, field by field and then as a whole word.
    ///
    /// # Errors
    ///
    /// The first field whose stored value differs, with the `step` just
    /// applied; or [`Field::PackedWord`] when every getter agrees but the word
    /// does not.
    pub fn check(&self, tag: &FormatTag, step: Step) -> Result<(), Mismatch> {
        let attrs = tag.attributes;
        let flags = attrs.decorations();
        let fail = |field| Err(Mismatch { field, step });
        if attrs.font_weight() != self.weight {
            return fail(Field::Weight);
        }
        if attrs.blink() != self.blink {
            return fail(Field::Blink);
        }
        if attrs.concealment() != self.concealment {
            return fail(Field::Concealment);
        }
        if flags.underline_style() != self.underline
            || flags.contains(FontDecorations::Underline) != self.underline.is_active()
        {
            return fail(Field::Underline);
        }
        if Flag::read(flags, FontDecorations::Italic) != self.italic {
            return fail(Field::Italic);
        }
        if Flag::read(flags, FontDecorations::Faint) != self.faint {
            return fail(Field::Faint);
        }
        if Flag::read(flags, FontDecorations::Strikethrough) != self.strikethrough {
            return fail(Field::Strikethrough);
        }
        if flags.overline() != self.overline {
            return fail(Field::Overline);
        }
        if flags.framing() != self.framing {
            return fail(Field::Framing);
        }
        if flags.ideogram_underline() != self.ideogram_underline {
            return fail(Field::IdeogramUnderline);
        }
        if flags.ideogram_overline() != self.ideogram_overline {
            return fail(Field::IdeogramOverline);
        }
        if flags.ideogram_stress() != self.ideogram_stress {
            return fail(Field::IdeogramStress);
        }
        if flags.superscript() != self.superscript {
            return fail(Field::Superscript);
        }
        if flags.subscript() != self.subscript {
            return fail(Field::Subscript);
        }
        if tag.colors.reverse_video != self.reverse {
            return fail(Field::ReverseVideo);
        }
        if attrs != self.attributes() {
            return fail(Field::PackedWord);
        }
        Ok(())
    }
}

/// Why a DECRQSS report did not reproduce the state it was asked about.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ReportFailure {
    /// The query produced no reply, or a reply that is not `DCS 1 $ r ... m ST`.
    Malformed,
    /// Replaying the reported parameters gave different attributes or colours.
    Differs {
        /// The parameter list the handler reported.
        reported: String,
    },
}

/// The DECRQSS round-trip oracle: ask a handler for its SGR state, replay the
/// answer on a second handler, and compare.
///
/// Every field of the packed word is compared (weight, blink, underline style,
/// italic, faint, strikethrough, overline, framing, the three ideogram parts,
/// superscript, subscript), as are reverse video and the foreground,
/// background and underline colours. Nothing the model tracks is excluded:
/// `build_sgr_response` reports each of them (faint as 2, double underline as
/// `4:2`, overline as 53). What the report cannot carry is state the format
/// does not hold: the hyperlink and the `start`/`end` range of a tag, which are
/// not compared. A named underline colour would come back as a palette index;
/// no step of the model sets one, so none is exercised.
pub struct ReportProbe {
    replies: crossbeam_channel::Receiver<PtyWrite>,
    replay: TerminalHandler,
}

impl ReportProbe {
    /// Attach the probe to `handler`, which from now on writes its replies to
    /// the probe.
    #[must_use]
    pub fn attach(handler: &mut TerminalHandler) -> Self {
        let (tx, replies) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        Self {
            replies,
            replay: TerminalHandler::new(2, 2),
        }
    }

    /// Send `DCS $ q m ST` to `handler` and check that its answer reproduces
    /// the handler's format.
    ///
    /// # Errors
    /// A [`ReportFailure`] naming what went wrong.
    pub fn check(&mut self, handler: &mut TerminalHandler) -> Result<(), ReportFailure> {
        handler.handle_device_control_string(b"P$qm\x1b\\");
        let Ok(PtyWrite::Write(bytes)) = self.replies.try_recv() else {
            return Err(ReportFailure::Malformed);
        };
        let params = bytes
            .strip_prefix(b"\x1bP1$r")
            .and_then(|rest| rest.strip_suffix(b"m\x1b\\"))
            .and_then(|rest| std::str::from_utf8(rest).ok())
            .ok_or(ReportFailure::Malformed)?
            .to_string();

        // `CSI 0 ; ... m` resets the replay handler first, so one handler
        // serves every check.
        let mut parser = FreminalAnsiParser::default();
        let sequence = format!("\x1b[{params}m");
        self.replay
            .process_outputs(&parser.push(sequence.as_bytes()));

        let original = handler.current_format();
        let replayed = self.replay.current_format();
        if original.attributes == replayed.attributes && original.colors == replayed.colors {
            Ok(())
        } else {
            Err(ReportFailure::Differs { reported: params })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag_with(attributes: TextAttributes) -> FormatTag {
        FormatTag {
            attributes,
            ..FormatTag::default()
        }
    }

    #[test]
    fn default_model_matches_default_tag() {
        assert_eq!(
            Model::default().check(&FormatTag::default(), Step::Code(0)),
            Ok(())
        );
    }

    #[test]
    fn a_bleeding_clear_is_reported_by_field() {
        // A tag where the "clear" for 54 also dropped the overline.
        let mut model = Model::default();
        model.apply(Step::Code(51));
        model.apply(Step::Code(53));
        model.apply(Step::Code(54));
        let mut flags = FontDecorationFlags::empty();
        flags.set_framing(Framing::None);
        let bled = tag_with(TextAttributes::new(
            FontWeight::Normal,
            flags,
            BlinkState::None,
        ));
        assert_eq!(
            model.check(&bled, Step::Code(54)),
            Err(Mismatch {
                field: Field::Overline,
                step: Step::Code(54),
            })
        );
    }

    #[test]
    fn a_report_round_trip_of_the_new_codes_is_clean() {
        let mut handler = TerminalHandler::new(80, 24);
        let mut probe = ReportProbe::attach(&mut handler);
        for code in [51, 53, 60, 62, 64, 73, 74, 1, 2, 3, 5, 9, 7, 31, 42] {
            handler.handle_sgr(&Step::Code(code).sgr());
        }
        handler.handle_sgr(&Step::Underline(UnderlineStyle::Curly).sgr());
        assert_eq!(probe.check(&mut handler), Ok(()));
    }

    #[test]
    fn a_report_that_drops_a_field_is_a_difference() {
        // A replay handler that never saw the attributes stands in for a
        // report that left one out: compare against a state it was not given.
        let mut handler = TerminalHandler::new(80, 24);
        let mut probe = ReportProbe::attach(&mut handler);
        handler.handle_sgr(&Step::Code(53).sgr());
        probe.replay.handle_sgr(&Step::Code(74).sgr());
        // The probe resets the replay handler through the reported `0`, so a
        // forged reply is what shows the failure.
        let forged = b"\x1bP1$r0;1m\x1b\\".to_vec();
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        assert!(tx.send(PtyWrite::Write(forged)).is_ok());
        probe.replies = rx;
        // Without a real query the forged reply is the only one read.
        handler.set_write_tx(crossbeam_channel::unbounded::<PtyWrite>().0);
        assert!(matches!(
            probe.check(&mut handler),
            Err(ReportFailure::Differs { .. })
        ));
    }

    #[test]
    fn a_missing_reply_is_malformed() {
        let mut handler = TerminalHandler::new(80, 24);
        let mut probe = ReportProbe::attach(&mut handler);
        handler.set_write_tx(crossbeam_channel::unbounded::<PtyWrite>().0);
        assert_eq!(probe.check(&mut handler), Err(ReportFailure::Malformed));
    }

    #[test]
    fn a_wrong_weight_is_reported() {
        let mut model = Model::default();
        model.apply(Step::Code(1));
        assert_eq!(
            model.check(&FormatTag::default(), Step::Code(1)),
            Err(Mismatch {
                field: Field::Weight,
                step: Step::Code(1),
            })
        );
    }

    #[test]
    fn code_65_and_75_clear_only_their_own_fields() {
        let mut model = Model::default();
        for code in [1, 51, 53, 60, 62, 64, 73, 74] {
            model.apply(Step::Code(code));
        }
        model.apply(Step::Code(65));
        model.apply(Step::Code(75));
        let mut expected = Model::default();
        for code in [1, 51, 53] {
            expected.apply(Step::Code(code));
        }
        assert_eq!(model, expected);
    }
}
