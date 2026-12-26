// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::{
    buffer_states::{
        attribute_change_extent::AttributeChangeExtent,
        charset::{CharacterSet, CharsetSlot},
        color_stack::ColorStackIndex,
        mode::Mode,
        multi_cursor::MultiCursorCommand,
        osc::AnsiOscType,
        window_manipulation::WindowManipulation,
        xtsave::XtModeSelection,
        xtsmgraphics::{GraphicsAttributeAction, GraphicsAttributeItem},
    },
    cursor::CursorVisualStyle,
    sgr::SelectGraphicRendition,
};

/// Tab Clear mode (`CSI Ps g`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabClearMode {
    /// Ps=0 — clear tab stop at current column (default).
    CurrentColumn,
    /// Ps=1 — clear line tab stop at current line (no-op: line tabulation unsupported).
    CurrentLine,
    /// Ps=2 — same as Ps=1 semantically (no-op).
    CurrentLineAlt,
    /// Ps=3 — clear all character tab stops.
    AllCharacter,
    /// Ps=4 — clear all line tab stops (no-op: line tabulation unsupported).
    AllLine,
    /// Ps=5 — clear all tab stops (equivalent to Ps=3).
    All,
}

/// Error returned when a `CSI Ps g` param is not one of 0–5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownTabClearMode(pub usize);

impl TryFrom<usize> for TabClearMode {
    type Error = UnknownTabClearMode;
    fn try_from(v: usize) -> Result<Self, Self::Error> {
        match v {
            0 => Ok(Self::CurrentColumn),
            1 => Ok(Self::CurrentLine),
            2 => Ok(Self::CurrentLineAlt),
            3 => Ok(Self::AllCharacter),
            4 => Ok(Self::AllLine),
            5 => Ok(Self::All),
            other => Err(UnknownTabClearMode(other)),
        }
    }
}

/// Which cursor-position request a `CSI Ps n` with `Ps = 6` was.
///
/// The two forms ask for the same row and column but expect differently framed
/// replies: an application that sent the private form parses the `?` introducer
/// and the page parameter to tell the answer apart from a key report such as
/// F3 with modifiers (`CSI 1 ; 2 R`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorReportForm {
    /// CPR (`CSI 6 n`): reply `CSI row ; col R`.
    Cpr,
    /// DECXCPR (`CSI ? 6 n`): reply `CSI ? row ; col ; page R`.
    Decxcpr,
}

/// Which operating-status request a `CSI Ps n` with `Ps = 5` was.
///
/// Both forms ask whether the terminal is working, but an application that sent
/// the private form (DECDSR) parses the `?` introducer on the answer, so the
/// reply is framed for the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceStatusForm {
    /// DSR (`CSI 5 n`): reply `CSI 0 n`.
    Ansi,
    /// DECDSR (`CSI ? 5 n`): reply `CSI ? 0 n`.
    DecPrivate,
}

/// A DEC private status request (`CSI ? Ps n`, DECDSR) that is answered with a
/// fixed report of what this terminal does not have.
///
/// The operating-status (`Ps = 5`), cursor-position (`Ps = 6`) and colour-theme
/// (`Ps = 996`) requests have their own outputs; these are the remaining ones
/// xterm answers (`charproc.c`, `CASE_DSR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecStatusQuery {
    /// `Ps = 15`: printer status.
    Printer,
    /// `Ps = 25`: user-defined key (DECUDK) status.
    UserDefinedKeys,
    /// `Ps = 26`: keyboard status.
    Keyboard,
    /// `Ps = 55`: locator status.
    LocatorStatus,
    /// `Ps = 56`: locator type.
    LocatorType,
    /// `Ps = 62`: macro space (DECMSR).
    MacroSpace,
    /// `Ps = 63`: memory checksum (DECCKSR), carrying the request id the reply
    /// echoes (`0` when the request omitted it); the parser caps it at 65535.
    MemoryChecksum { pid: u16 },
    /// `Ps = 75`: data integrity.
    DataIntegrity,
    /// `Ps = 85`: multiple-session status.
    MultiSession,
}

/// Which presentation state a DECRQPSR request (`CSI Ps $ w`) asks for.
///
/// DEC STD 070 §5.13.2 and the VT510 manual define `Ps` 1 as the cursor
/// information report (DECCIR) and `Ps` 2 as the tab stop report (DECTABSR);
/// `Ps` 0 is ignored, and so is every other value (xterm's `CASE_DECRQPSR`
/// answers only 1 and 2), so neither has a variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentationStateReport {
    /// `Ps` 1: the cursor information report, DECCIR (`DCS 1 $ u ... ST`).
    CursorInformation,
    /// `Ps` 2: the tab stop report, DECTABSR (`DCS 2 $ u ... ST`).
    TabStops,
}

/// The four raw rectangle parameters of a DEC rectangle control, as sent.
///
/// Values are 1-based. A field is `None` when its parameter was absent or 0,
/// which both mean the default; the buffer resolves the defaults against the
/// screen, the origin mode and the margins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RectangleParams {
    /// Top row (`Pt`).
    pub top: Option<usize>,
    /// Left column (`Pl`).
    pub left: Option<usize>,
    /// Bottom row (`Pb`).
    pub bottom: Option<usize>,
    /// Right column (`Pr`).
    pub right: Option<usize>,
}

/// High-level actions produced by the ANSI/OSC parser.
///
/// This enum represents normalized terminal effects (cursor movement,
/// erasures, SGR, window ops, etc.) emitted by parsing.
/// The set may grow; match exhaustively with a wildcard for forward-compat.
///
/// All referenced types (`SelectGraphicRendition`, `Mode`, etc.) are defined
/// within this crate (`freminal-common`).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalOutput {
    SetCursorPos {
        x: Option<usize>,
        y: Option<usize>,
    },
    SetCursorPosRel {
        x: Option<i32>,
        y: Option<i32>,
    },
    /// CUB (`CSI Ps D`): move the cursor `n` columns backward, `n >= 1`.
    ///
    /// The move follows the reverse-wrap rules of `Buffer::cursor_back`: it
    /// wraps to the row above under `?45` and `?1045`, and a cursor in the
    /// pending-wrap state moves from the last column.
    CursorBackward(usize),
    ClearDisplayfromCursortoEndofDisplay,
    ClearDisplayfromStartofDisplaytoCursor,
    ClearScrollbackandDisplay,
    ClearDisplay,
    /// `CSI 22 J`: push the visible screen into the scrollback, then leave the
    /// screen as `ClearDisplay` does (kitty's misc protocol, "Scrolling the
    /// screen into the scrollback"). On the alternate screen, which has no
    /// scrollback, it is `ClearDisplay`.
    ClearDisplayToScrollback,
    CarriageReturn,
    ClearLineForwards,
    ClearLineBackwards,
    ClearLine,
    Newline,
    Backspace,
    Bell,
    Tab,
    ApplicationKeypadMode,
    NormalKeypadMode,
    InsertLines(usize),
    DeleteLines(usize),
    /// SU — Scroll Up Ps lines (content moves up, blank at bottom)
    ScrollUp(usize),
    /// SD — Scroll Down Ps lines (content moves down, blank at top)
    ScrollDown(usize),
    /// Unscroll (kitty `CSI Ps + T`) — scroll down Ps lines, pulling the
    /// newest scrollback lines back onto the top of the screen
    Unscroll(usize),
    Delete(usize),
    Erase(usize),
    Sgr(SelectGraphicRendition),
    Data(Vec<u8>),
    Mode(Mode),
    // ich (8.3.64 of ecma-48)
    InsertSpaces(usize),
    OscResponse(AnsiOscType),
    /// DSR `Ps = 6`: report the cursor position, framed for the request form.
    CursorReport(CursorReportForm),
    /// DSR ?996 — Color theme query.
    /// Respond with `CSI ? 997 ; Ps n` where Ps = 1 (light) or 2 (dark).
    ColorThemeReport,
    /// DSR `Ps = 5`: report the operating status, framed for the request form.
    DeviceStatusReport(DeviceStatusForm),
    /// A DEC private status request other than the operating status, the cursor
    /// position and the colour theme.
    DecStatusReport(DecStatusQuery),
    Invalid,
    Skipped,
    /// `ESC ( F`, `ESC ) F`, `ESC * F`, `ESC + F`: designate `set` into `slot`.
    DesignateCharset {
        slot: CharsetSlot,
        set: CharacterSet,
    },
    /// SO, SI, LS2 (`ESC n`) and LS3 (`ESC o`): invoke `slot` into GL.
    InvokeGl(CharsetSlot),
    /// LS1R (`ESC ~`), LS2R (`ESC }`) and LS3R (`ESC |`): invoke `slot` into GR.
    InvokeGr(CharsetSlot),
    /// SS2 (`ESC N`, 0x8E) and SS3 (`ESC O`, 0x8F): map the next printable
    /// character through `slot`.
    SingleShift(CharsetSlot),
    CursorVisualStyle(CursorVisualStyle),
    /// DECSCUSR `Ps = 0` (or an omitted `Ps`): restore the *configured* cursor
    /// style, not a fixed shape. kitty, Ghostty and `WezTerm` all treat `0` as
    /// "the default style", which is the user's configuration; `Ps = 1` stays
    /// an explicit blinking block ([`TerminalOutput::CursorVisualStyle`]).
    CursorVisualStyleDefault,
    WindowManipulation(WindowManipulation),
    RequestDeviceAttributes,
    SetLeftAndRightMargins {
        left_margin: usize,
        right_margin: usize,
    },
    /// A bare `CSI s`. The parser cannot see left and right margin mode, so
    /// the handler decides: with DECLRMM set it is DECSLRM with every
    /// parameter defaulted (the margins go to the full width and the cursor
    /// homes); with it reset it is SCOSC, a save cursor (xterm
    /// `CASE_ANSI_SC`). `CSI Pl ; Pr s` is [`Self::SetLeftAndRightMargins`],
    /// which does nothing while DECLRMM is reset.
    SaveCursorOrSetLeftAndRightMargins,
    SetTopAndBottomMargins {
        top_margin: usize,
        bottom_margin: usize,
    },
    EightBitControl,
    SevenBitControl,
    AnsiConformanceLevelOne,
    AnsiConformanceLevelTwo,
    AnsiConformanceLevelThree,
    DoubleLineHeightTop,
    DoubleLineHeightBottom,
    SingleWidthLine,
    DoubleWidthLine,
    ScreenAlignmentTest,
    CharsetDefault,
    CharsetUTF8,
    SaveCursor,
    RestoreCursor,
    /// XTSAVE (`CSI ? Pm s`): save the selected modes into the one save slot.
    SaveModes(XtModeSelection),
    /// XTRESTORE (`CSI ? Pm r`): restore the selected modes from the save slot.
    RestoreModes(XtModeSelection),
    CursorToLowerLeftCorner,
    ResetDevice,
    /// DECSTR — Soft Terminal Reset (`CSI ! p`).
    ///
    /// Resets a subset of modes and attributes to their power-on defaults
    /// (see Table 5-9, VT510 Programmer Reference). Unlike `ResetDevice`
    /// (RIS), this does not clear screen content, scrollback, images, the
    /// palette, the window title, tab stops, or the alternate-screen flag,
    /// and it does not move the live cursor.
    SoftReset,
    MemoryLock,
    MemoryUnlock,
    DeviceControlString(Vec<u8>),
    ApplicationProgramCommand(Vec<u8>),
    /// A kitty graphics APC (`ESC _ G ...`) was over the parser's size cap and
    /// was dropped.
    ///
    /// Carries nothing from the dropped payload, which is never retained. It
    /// is emitted at the position in the byte stream where the APC would have
    /// been dispatched, so the handler can abandon a chunked transfer the
    /// dropped chunk belonged to.
    KittyGraphicsDropped,
    RequestDeviceNameAndVersion,
    RequestSecondaryDeviceAttributes {
        param: usize,
    }, // for ESC[>c / ESC[>Ps c
    /// ESC D — IND (Index): move cursor down, scroll if at bottom margin
    Index,
    /// ESC M — RI (Reverse Index): move cursor up, scroll if at top margin
    ReverseIndex,
    /// ESC E — NEL (Next Line): move cursor to col 0 of next line, scroll if at bottom
    NextLine,
    /// ESC H — HTS (Horizontal Tab Set): set a tab stop at the current cursor column
    HorizontalTabSet,
    /// CSI Ps g — TBC (Tab Clear): Ps=0 clear at current column, Ps=3 clear all
    TabClear(TabClearMode),
    /// CSI ? 5 W — DECST8C (Set Tab at Every 8 Columns): discard all custom tab
    /// stops and restore the default set, one every 8 columns.
    ResetTabStops,
    /// CSI Ps I — CHT (Cursor Forward Tabulation): advance cursor by Ps tab stops
    CursorForwardTab(usize),
    /// CSI Ps Z — CBT (Cursor Backward Tabulation): move cursor back by Ps tab stops
    CursorBackwardTab(usize),
    /// CSI Ps b — REP (Repeat): repeat the preceding graphic character Ps times
    RepeatCharacter(usize),
    /// CSI ? u — Kitty keyboard protocol query.
    /// Respond with `CSI ? flags u` where `flags` is the current stack-top value.
    KittyKeyboardQuery,
    /// CSI > flags u — Push keyboard flags onto the Kitty keyboard protocol stack.
    ///
    /// `flags` is the raw bitmask from the CSI parameter.
    KittyKeyboardPush(u32),
    /// CSI < number u — Pop `number` entries from the Kitty keyboard protocol stack.
    ///
    /// If `number` is 0 or absent, defaults to 1.  Popping more entries than are
    /// on the stack empties the stack and resets all flags (not an error per the spec).
    KittyKeyboardPop(u32),
    /// CSI = flags ; mode u — Set the current Kitty keyboard protocol flags.
    ///
    /// `flags` is the bitmask; `mode` is 1 (replace, default), 2 (OR), or 3 (AND-NOT / clear).
    KittyKeyboardSet {
        flags: u32,
        mode: u32,
    },
    /// CSI > 4 ; Pv m — xterm `modifyOtherKeys` resource.
    ///
    /// Level 0: disabled (default).
    /// Level 1: modified keys that would produce control chars get extended format.
    /// Level 2: ALL modified keys get extended format.
    ModifyOtherKeys(u8),
    /// CSI = c — Tertiary Device Attributes (DA3, VT400+).
    /// Respond with `DCS ! | <8 hex digits> ST`.
    RequestTertiaryDeviceAttributes,
    /// CSI Ps x — DECREQTPARM: Request Terminal Parameters.
    /// Ps=0 → respond with `CSI 2 ; ... x`; Ps=1 → respond with `CSI 3 ; ... x`.
    RequestTerminalParameters(u8),
    /// CSI ? Pi ; Pa ; Pv S — XTSMGRAPHICS: set or request a graphics attribute.
    ///
    /// The handler answers with `CSI ? Pi ; Ps [; Pv ...] S`.
    GraphicsAttributeRequest {
        item: GraphicsAttributeItem,
        action: GraphicsAttributeAction,
    },
    /// ENQ (0x05) — transmit the answerback message back to the PTY.
    ///
    /// The VT100 spec requires the terminal to send its configured answerback
    /// string when it receives ENQ.  Most modern terminals respond with an
    /// empty string.
    Enq,
    /// `CSI > ... SP q` — a kitty multiple-cursors request: set or clear extra
    /// cursors, set the shared colour pair, or a query.
    MultiCursor(MultiCursorCommand),
    /// `CSI Pm # P` (XTPUSHCOLORS) — push the dynamic and ANSI-palette colours
    /// onto the colour stack, or store them into a slot without pushing.
    PushColors(ColorStackIndex),
    /// `CSI Pm # Q` (XTPOPCOLORS) — pop the colour stack, or restore from a
    /// slot without popping.
    PopColors(ColorStackIndex),
    /// `CSI # R` (XTREPORTCOLORS) — report the colour stack's depth and
    /// pointer.
    ReportColorStack,
    /// DECCARA (`CSI Pt ; Pl ; Pb ; Pr ; Ps... $ r`): change the attributes of
    /// the cells in `area` by applying `attributes` (SGR values, in order)
    /// to each. The parser sends `[Reset]` when the sequence carries no
    /// attribute values at all. An empty list (every value was rejected) changes
    /// no attribute; the rectangle extent still stores default blanks where
    /// nothing is drawn, as xterm still marks those cells drawn.
    ChangeAttributesInRectangle {
        area: RectangleParams,
        attributes: Vec<SelectGraphicRendition>,
    },
    /// DECSACE (`CSI Ps * x`): select which cells DECCARA changes.
    SelectAttributeChangeExtent(AttributeChangeExtent),
    /// DECRQPSR (`CSI Ps $ w`): request a presentation state report. The
    /// handler answers with `DCS Ps $ u ... ST`.
    RequestPresentationStateReport(PresentationStateReport),
}

// Inherently large: exhaustive `Display` impl for all `TerminalOutput` variants used in
// diagnostic output. Each arm is a single format call; splitting is not warranted.
#[allow(clippy::too_many_lines)]
impl std::fmt::Display for TerminalOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SetCursorPos { x, y } => {
                write!(f, "SetCursorPos: x: {x:?}, y: {y:?}")
            }
            Self::SetCursorPosRel { x, y } => {
                write!(f, "SetCursorPosRel: x: {x:?}, y: {y:?}")
            }
            Self::CursorBackward(n) => write!(f, "CursorBackward: {n}"),
            Self::ClearDisplayfromCursortoEndofDisplay => write!(f, "ClearForwards"),
            Self::ClearScrollbackandDisplay => write!(f, "ClearAll"),
            Self::ClearDisplayfromStartofDisplaytoCursor => write!(f, "ClearBackwards"),
            Self::ClearDisplay => write!(f, "ClearDisplay"),
            Self::ClearDisplayToScrollback => write!(f, "ClearDisplayToScrollback"),
            Self::CarriageReturn => write!(f, "CarriageReturn"),
            Self::ClearLineForwards => write!(f, "ClearLineForwards"),
            Self::ClearLineBackwards => write!(f, "ClearLineBackwards"),
            Self::ClearLine => write!(f, "ClearLine"),
            Self::Newline => write!(f, "Newline"),
            Self::Backspace => write!(f, "Backspace"),
            Self::Bell => write!(f, "Bell"),
            Self::Tab => write!(f, "Tab"),
            Self::InsertLines(n) => write!(f, "InsertLines({n})"),
            Self::DeleteLines(n) => write!(f, "DeleteLines({n})"),
            Self::ScrollUp(n) => write!(f, "ScrollUp({n})"),
            Self::ScrollDown(n) => write!(f, "ScrollDown({n})"),
            Self::Unscroll(n) => write!(f, "Unscroll({n})"),
            Self::Delete(n) => write!(f, "Delete({n})"),
            Self::Erase(n) => write!(f, "Erase({n})"),
            Self::Sgr(sgr) => write!(f, "Sgr({sgr:?})"),
            Self::Data(data) => {
                write!(f, "Data({})", String::from_utf8_lossy(data))
            }
            Self::Mode(mode) => write!(f, "SetMode({mode})"),
            Self::InsertSpaces(n) => write!(f, "InsertSpaces({n})"),
            Self::OscResponse(n) => write!(f, "OscResponse({n})"),
            Self::DesignateCharset { slot, set } => {
                write!(f, "DesignateCharset({slot:?}, {set:?})")
            }
            Self::InvokeGl(slot) => write!(f, "InvokeGl({slot:?})"),
            Self::InvokeGr(slot) => write!(f, "InvokeGr({slot:?})"),
            Self::SingleShift(slot) => write!(f, "SingleShift({slot:?})"),
            Self::Invalid => write!(f, "Invalid"),
            Self::CursorReport(_) => write!(f, "CursorReport"),
            Self::ColorThemeReport => write!(f, "ColorThemeReport"),
            Self::DeviceStatusReport(_) => write!(f, "DeviceStatusReport"),
            Self::DecStatusReport(_) => write!(f, "DecStatusReport"),
            Self::Skipped => write!(f, "Skipped"),
            Self::ApplicationKeypadMode => write!(f, "ApplicationKeypadMode"),
            Self::NormalKeypadMode => write!(f, "NormalKeypadMode"),
            Self::CursorVisualStyle(cursor_visual_style) => {
                write!(f, "CursorVisualStyle({cursor_visual_style:?})")
            }
            Self::CursorVisualStyleDefault => write!(f, "CursorVisualStyleDefault"),
            Self::WindowManipulation(window_manipulation) => {
                write!(f, "WindowManipulation({window_manipulation:?})")
            }
            Self::SetLeftAndRightMargins {
                left_margin,
                right_margin,
            } => {
                write!(f, "SetLeftAndRightMargins({left_margin}, {right_margin})")
            }
            Self::SaveCursorOrSetLeftAndRightMargins => {
                write!(f, "SaveCursorOrSetLeftAndRightMargins")
            }
            Self::SetTopAndBottomMargins {
                top_margin,
                bottom_margin,
            } => {
                write!(f, "SetTopAndBottomMargins({top_margin}, {bottom_margin})")
            }
            Self::RequestDeviceAttributes => write!(f, "RequestDeviceAttributes"),
            Self::EightBitControl => write!(f, "EightBitControl"),
            Self::SevenBitControl => write!(f, "SevenBitControl"),
            Self::AnsiConformanceLevelOne => write!(f, "AnsiConformanceLevelOne"),
            Self::AnsiConformanceLevelTwo => write!(f, "AnsiConformanceLevelTwo"),
            Self::AnsiConformanceLevelThree => write!(f, "AnsiConformanceLevelThree"),
            Self::DoubleLineHeightTop => write!(f, "DoubleLineHeightTop"),
            Self::DoubleLineHeightBottom => write!(f, "DoubleLineHeightBottom"),
            Self::SingleWidthLine => write!(f, "SingleWidthLine"),
            Self::DoubleWidthLine => write!(f, "DoubleWidthLine"),
            Self::ScreenAlignmentTest => write!(f, "ScreenAlignmentTest"),
            Self::CharsetDefault => write!(f, "CharsetDefault"),
            Self::CharsetUTF8 => write!(f, "CharsetUTF8"),
            Self::SaveCursor => write!(f, "SaveCursor"),
            Self::RestoreCursor => write!(f, "RestoreCursor"),
            Self::SaveModes(selection) => write!(f, "SaveModes({selection})"),
            Self::RestoreModes(selection) => write!(f, "RestoreModes({selection})"),
            Self::CursorToLowerLeftCorner => write!(f, "CursorToLowerLeftCorner"),
            Self::ResetDevice => write!(f, "ResetDevice"),
            Self::SoftReset => write!(f, "SoftReset"),
            Self::MemoryLock => write!(f, "MemoryLock"),
            Self::MemoryUnlock => write!(f, "MemoryUnlock"),
            Self::DeviceControlString(data) => {
                write!(f, "DeviceControlString({})", String::from_utf8_lossy(data))
            }
            Self::ApplicationProgramCommand(data) => {
                write!(
                    f,
                    "ApplicationProgramCommand({})",
                    String::from_utf8_lossy(data)
                )
            }
            Self::KittyGraphicsDropped => write!(f, "KittyGraphicsDropped"),
            Self::RequestDeviceNameAndVersion => write!(f, "RequestDeviceNameAndVersion"),
            Self::RequestSecondaryDeviceAttributes { param } => {
                write!(f, "RequestSecondaryDeviceAttributes({param})")
            }
            Self::Index => write!(f, "Index"),
            Self::ReverseIndex => write!(f, "ReverseIndex"),
            Self::NextLine => write!(f, "NextLine"),
            Self::HorizontalTabSet => write!(f, "HorizontalTabSet"),
            Self::TabClear(mode) => write!(f, "TabClear({mode:?})"),
            Self::ResetTabStops => write!(f, "ResetTabStops"),
            Self::CursorForwardTab(n) => write!(f, "CursorForwardTab({n})"),
            Self::CursorBackwardTab(n) => write!(f, "CursorBackwardTab({n})"),
            Self::RepeatCharacter(n) => write!(f, "RepeatCharacter({n})"),
            Self::KittyKeyboardQuery => write!(f, "KittyKeyboardQuery"),
            Self::KittyKeyboardPush(flags) => write!(f, "KittyKeyboardPush({flags})"),
            Self::KittyKeyboardPop(n) => write!(f, "KittyKeyboardPop({n})"),
            Self::KittyKeyboardSet { flags, mode } => {
                write!(f, "KittyKeyboardSet(flags={flags}, mode={mode})")
            }
            Self::ModifyOtherKeys(level) => write!(f, "ModifyOtherKeys({level})"),
            Self::RequestTertiaryDeviceAttributes => write!(f, "RequestTertiaryDeviceAttributes"),
            Self::RequestTerminalParameters(ps) => write!(f, "RequestTerminalParameters({ps})"),
            Self::GraphicsAttributeRequest { item, action } => {
                write!(
                    f,
                    "GraphicsAttributeRequest(item={item:?}, action={action:?})"
                )
            }
            Self::Enq => write!(f, "Enq"),
            Self::MultiCursor(command) => write!(f, "MultiCursor({command:?})"),
            Self::PushColors(index) => write!(f, "PushColors({index:?})"),
            Self::PopColors(index) => write!(f, "PopColors({index:?})"),
            Self::ReportColorStack => write!(f, "ReportColorStack"),
            Self::ChangeAttributesInRectangle { area, attributes } => {
                write!(
                    f,
                    "ChangeAttributesInRectangle(area={area:?}, attributes={attributes:?})"
                )
            }
            Self::SelectAttributeChangeExtent(extent) => {
                write!(f, "SelectAttributeChangeExtent({extent:?})")
            }
            Self::RequestPresentationStateReport(report) => {
                write!(f, "RequestPresentationStateReport({report:?})")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_charset_variants() {
        assert_eq!(TerminalOutput::CharsetDefault.to_string(), "CharsetDefault");
        assert_eq!(TerminalOutput::CharsetUTF8.to_string(), "CharsetUTF8");
        assert_eq!(
            TerminalOutput::DesignateCharset {
                slot: CharsetSlot::G1,
                set: CharacterSet::DecSpecialGraphics,
            }
            .to_string(),
            "DesignateCharset(G1, DecSpecialGraphics)"
        );
        assert_eq!(
            TerminalOutput::InvokeGl(CharsetSlot::G2).to_string(),
            "InvokeGl(G2)"
        );
        assert_eq!(
            TerminalOutput::InvokeGr(CharsetSlot::G3).to_string(),
            "InvokeGr(G3)"
        );
        assert_eq!(
            TerminalOutput::SingleShift(CharsetSlot::G2).to_string(),
            "SingleShift(G2)"
        );
    }

    #[test]
    fn display_presentation_state_report_variants() {
        assert_eq!(
            TerminalOutput::RequestPresentationStateReport(
                PresentationStateReport::CursorInformation
            )
            .to_string(),
            "RequestPresentationStateReport(CursorInformation)"
        );
        assert_eq!(
            TerminalOutput::RequestPresentationStateReport(PresentationStateReport::TabStops)
                .to_string(),
            "RequestPresentationStateReport(TabStops)"
        );
    }

    #[test]
    fn display_cursor_control_variants() {
        assert_eq!(TerminalOutput::SaveCursor.to_string(), "SaveCursor");
        assert_eq!(TerminalOutput::RestoreCursor.to_string(), "RestoreCursor");
        assert_eq!(
            TerminalOutput::SaveModes(XtModeSelection::SideEffectFree).to_string(),
            "SaveModes(SideEffectFree)"
        );
        assert_eq!(
            TerminalOutput::RestoreModes(XtModeSelection::Listed(Vec::new())).to_string(),
            "RestoreModes([])"
        );
        assert_eq!(
            TerminalOutput::CursorToLowerLeftCorner.to_string(),
            "CursorToLowerLeftCorner"
        );
        assert_eq!(
            TerminalOutput::CursorReport(CursorReportForm::Cpr).to_string(),
            "CursorReport"
        );
        assert_eq!(
            TerminalOutput::CursorReport(CursorReportForm::Decxcpr).to_string(),
            "CursorReport"
        );
    }

    #[test]
    fn display_device_control_string() {
        let data = b"hello".to_vec();
        let s = TerminalOutput::DeviceControlString(data).to_string();
        assert!(s.contains("DeviceControlString"), "got: {s}");
        assert!(s.contains("hello"), "got: {s}");
    }

    #[test]
    fn display_application_program_command() {
        let data = b"cmd".to_vec();
        let s = TerminalOutput::ApplicationProgramCommand(data).to_string();
        assert!(s.contains("ApplicationProgramCommand"), "got: {s}");
        assert!(s.contains("cmd"), "got: {s}");
    }

    #[test]
    fn display_kitty_graphics_dropped_carries_no_payload() {
        assert_eq!(
            TerminalOutput::KittyGraphicsDropped.to_string(),
            "KittyGraphicsDropped"
        );
    }

    #[test]
    fn display_kitty_keyboard_variants() {
        assert_eq!(
            TerminalOutput::KittyKeyboardQuery.to_string(),
            "KittyKeyboardQuery"
        );
        let s = TerminalOutput::KittyKeyboardPush(7).to_string();
        assert!(s.contains("KittyKeyboardPush"), "got: {s}");
        assert!(s.contains('7'), "got: {s}");
        let s2 = TerminalOutput::KittyKeyboardPop(1).to_string();
        assert!(s2.contains("KittyKeyboardPop"), "got: {s2}");
        let s3 = TerminalOutput::KittyKeyboardSet { flags: 3, mode: 1 }.to_string();
        assert!(s3.contains("KittyKeyboardSet"), "got: {s3}");
    }

    #[test]
    fn display_multi_cursor() {
        let output = TerminalOutput::MultiCursor(MultiCursorCommand::Query(
            crate::buffer_states::multi_cursor::MultiCursorQuery::Support,
        ));
        assert_eq!(output.to_string(), "MultiCursor(Query(Support))");
    }

    #[test]
    fn display_change_attributes_in_rectangle() {
        let output = TerminalOutput::ChangeAttributesInRectangle {
            area: RectangleParams {
                top: Some(2),
                left: None,
                bottom: Some(5),
                right: Some(9),
            },
            attributes: vec![SelectGraphicRendition::Reset],
        };
        assert_eq!(
            output.to_string(),
            "ChangeAttributesInRectangle(area=RectangleParams { top: Some(2), left: None, bottom: Some(5), right: Some(9) }, attributes=[Reset])"
        );
    }

    #[test]
    fn display_select_attribute_change_extent() {
        assert_eq!(
            TerminalOutput::SelectAttributeChangeExtent(AttributeChangeExtent::Rectangle)
                .to_string(),
            "SelectAttributeChangeExtent(Rectangle)"
        );
        assert_eq!(
            TerminalOutput::SelectAttributeChangeExtent(AttributeChangeExtent::Stream).to_string(),
            "SelectAttributeChangeExtent(Stream)"
        );
    }

    #[test]
    fn rectangle_params_default_is_all_absent() {
        let area = RectangleParams::default();
        assert_eq!(area.top, None);
        assert_eq!(area.left, None);
        assert_eq!(area.bottom, None);
        assert_eq!(area.right, None);
    }

    #[test]
    fn display_enq() {
        assert_eq!(TerminalOutput::Enq.to_string(), "Enq");
    }

    #[test]
    fn display_misc_unit_variants() {
        assert_eq!(TerminalOutput::ResetDevice.to_string(), "ResetDevice");
        assert_eq!(TerminalOutput::SoftReset.to_string(), "SoftReset");
        assert_eq!(TerminalOutput::MemoryLock.to_string(), "MemoryLock");
        assert_eq!(TerminalOutput::MemoryUnlock.to_string(), "MemoryUnlock");
        assert_eq!(TerminalOutput::Index.to_string(), "Index");
        assert_eq!(TerminalOutput::ReverseIndex.to_string(), "ReverseIndex");
        assert_eq!(TerminalOutput::NextLine.to_string(), "NextLine");
        assert_eq!(
            TerminalOutput::HorizontalTabSet.to_string(),
            "HorizontalTabSet"
        );
        assert_eq!(
            TerminalOutput::EightBitControl.to_string(),
            "EightBitControl"
        );
        assert_eq!(
            TerminalOutput::SevenBitControl.to_string(),
            "SevenBitControl"
        );
        assert_eq!(
            TerminalOutput::ScreenAlignmentTest.to_string(),
            "ScreenAlignmentTest"
        );
        assert_eq!(
            TerminalOutput::RequestDeviceNameAndVersion.to_string(),
            "RequestDeviceNameAndVersion"
        );
        assert_eq!(
            TerminalOutput::RequestTertiaryDeviceAttributes.to_string(),
            "RequestTertiaryDeviceAttributes"
        );
        assert_eq!(
            TerminalOutput::AnsiConformanceLevelOne.to_string(),
            "AnsiConformanceLevelOne"
        );
        assert_eq!(
            TerminalOutput::AnsiConformanceLevelTwo.to_string(),
            "AnsiConformanceLevelTwo"
        );
        assert_eq!(
            TerminalOutput::AnsiConformanceLevelThree.to_string(),
            "AnsiConformanceLevelThree"
        );
        assert_eq!(
            TerminalOutput::DoubleLineHeightTop.to_string(),
            "DoubleLineHeightTop"
        );
        assert_eq!(
            TerminalOutput::DoubleLineHeightBottom.to_string(),
            "DoubleLineHeightBottom"
        );
        assert_eq!(
            TerminalOutput::SingleWidthLine.to_string(),
            "SingleWidthLine"
        );
        assert_eq!(
            TerminalOutput::DoubleWidthLine.to_string(),
            "DoubleWidthLine"
        );
        assert_eq!(
            TerminalOutput::ColorThemeReport.to_string(),
            "ColorThemeReport"
        );
        assert_eq!(
            TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi).to_string(),
            "DeviceStatusReport"
        );
        assert_eq!(
            TerminalOutput::DeviceStatusReport(DeviceStatusForm::DecPrivate).to_string(),
            "DeviceStatusReport"
        );
        assert_eq!(
            TerminalOutput::DecStatusReport(DecStatusQuery::MemoryChecksum { pid: 3 }).to_string(),
            "DecStatusReport"
        );
    }

    #[test]
    fn display_request_terminal_parameters() {
        let s = TerminalOutput::RequestTerminalParameters(0).to_string();
        assert!(s.contains("RequestTerminalParameters"), "got: {s}");
    }

    #[test]
    fn display_graphics_attribute_request() {
        let s = TerminalOutput::GraphicsAttributeRequest {
            item: GraphicsAttributeItem::SixelGeometry,
            action: GraphicsAttributeAction::ReadMaximum,
        }
        .to_string();
        assert_eq!(
            s,
            "GraphicsAttributeRequest(item=SixelGeometry, action=ReadMaximum)"
        );
    }

    #[test]
    fn display_insert_delete_lines() {
        let s = TerminalOutput::InsertLines(3).to_string();
        assert_eq!(s, "InsertLines(3)");
        let s = TerminalOutput::DeleteLines(7).to_string();
        assert_eq!(s, "DeleteLines(7)");
    }

    #[test]
    fn display_set_left_and_right_margins() {
        let s = TerminalOutput::SetLeftAndRightMargins {
            left_margin: 2,
            right_margin: 10,
        }
        .to_string();
        assert_eq!(s, "SetLeftAndRightMargins(2, 10)");
    }

    #[test]
    fn display_save_cursor_or_set_left_and_right_margins() {
        assert_eq!(
            TerminalOutput::SaveCursorOrSetLeftAndRightMargins.to_string(),
            "SaveCursorOrSetLeftAndRightMargins"
        );
    }

    #[test]
    fn display_repeat_character() {
        let s = TerminalOutput::RepeatCharacter(5).to_string();
        assert_eq!(s, "RepeatCharacter(5)");
    }

    #[test]
    fn display_modify_other_keys() {
        let s = TerminalOutput::ModifyOtherKeys(2).to_string();
        assert_eq!(s, "ModifyOtherKeys(2)");
    }
}
