// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.
#![allow(clippy::module_name_repetitions)]
use conv2::ConvUtil;
use egui::{Modifiers, PointerButton, Vec2};
use freminal_common::buffer_states::modes::{
    mouse::{MouseEncoding, MouseTrack},
    s8c1t::S8c1t,
};
use freminal_terminal_emulator::input::Introducer;

/// Snapshot of the mouse button and position state from the previous frame.
///
/// Used to detect state transitions (e.g. press → release) and to suppress
/// redundant mouse-tracking reports to the PTY when nothing has changed.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct PreviousMouseState {
    pub(crate) button: PointerButton,
    pub(crate) button_pressed: bool,
    pub(crate) mouse_position: FreminalMousePosition,
    pub(crate) modifiers: Modifiers,
}

impl Default for PreviousMouseState {
    fn default() -> Self {
        Self {
            button: PointerButton::Primary,
            button_pressed: false,
            mouse_position: FreminalMousePosition::new(0, 0),
            modifiers: Modifiers::default(),
        }
    }
}

impl PreviousMouseState {
    /// Create a new `PreviousMouseState` from `self`, updating only the position.
    #[must_use]
    pub const fn new_from_previous_mouse_state(&self, position: FreminalMousePosition) -> Self {
        Self {
            button: self.button,
            button_pressed: self.button_pressed,
            mouse_position: position,
            modifiers: self.modifiers,
        }
    }

    /// Create a new `PreviousMouseState` with all fields specified explicitly.
    #[must_use]
    pub const fn new(
        button: PointerButton,
        button_pressed: bool,
        mouse_position: FreminalMousePosition,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            button,
            button_pressed,
            mouse_position,
            modifiers,
        }
    }

    /// Returns `true` if the CELL-granular mouse position has changed
    /// relative to `new`. Used by cell-based mouse encodings (X11, SGR,
    /// UTF-8), via [`motion_position_changed`], which picks this or
    /// [`Self::pixel_position_changed`] based on the active encoding —
    /// deliberately compares only the cell fields, not the whole
    /// [`FreminalMousePosition`], so gaining pixel fields
    /// cannot change this method's answer for callers that never populate
    /// them.
    #[must_use]
    pub const fn should_report(&self, new: &Self) -> bool {
        self.mouse_position.x_as_character_column != new.mouse_position.x_as_character_column
            || self.mouse_position.y_as_character_row != new.mouse_position.y_as_character_row
    }

    /// Returns `true` if the PIXEL-granular mouse position has changed
    /// relative to `new` — the precision [`MouseEncoding::SgrPixels`]
    /// (`?1016`) needs. Distinct from [`Self::should_report`] so two
    /// pointer moves that stay within one cell still compare unequal here.
    #[must_use]
    pub const fn pixel_position_changed(&self, new: &Self) -> bool {
        self.mouse_position.x_as_physical_pixel != new.mouse_position.x_as_physical_pixel
            || self.mouse_position.y_as_physical_pixel != new.mouse_position.y_as_physical_pixel
    }
}

/// Whether a pointer button is currently held, for
/// [`motion_track_wants_report`]'s `?1002` gate.
///
/// Named domain enum (`freminal-state-representation`), not a bare `bool`:
/// `motion_track_wants_report` takes this instead of `button_pressed: bool`
/// so a call site cannot pass an unnamed `true`/`false`. Each of the two
/// call sites (`handle_pointer_moved` here, and the frame-time
/// selection-drag gate in `write_input_to_terminal`) classifies its own
/// pre-existing `PreviousMouseState::button_pressed: bool` field into this
/// enum inline with an explicit `if`, rather than through a shared
/// `bool`-taking conversion function — a `From<bool>`/`from_button_pressed`
/// helper would itself be exactly the kind of unnamed-bool entry point this
/// enum exists to close off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButtonHold {
    /// A pointer button is currently held down.
    Held,
    /// No pointer button is currently held.
    NotHeld,
}

/// Whether the mouse position changed, for [`motion_track_wants_report`]'s
/// gate — the named-enum return type of [`motion_position_changed`].
///
/// Named domain enum (`freminal-state-representation`), not a bare `bool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionPositionChange {
    /// The position changed (at whatever granularity was compared).
    Changed,
    /// The position did not change.
    Unchanged,
}

/// Whether `mouse_track`'s motion-reporting rule considers this motion
/// event reportable.
///
/// Given whether the tracked position actually changed (at whatever
/// granularity the caller compared — cell for ordinary tracking, pixel for
/// [`MouseEncoding::SgrPixels`], see [`handle_pointer_moved`]) and whether a
/// button is currently held.
///
/// Pure decision, shared by [`handle_pointer_moved`] (which additionally
/// encodes the escape sequence) and the frame-time selection-drag gate in
/// `write_input_to_terminal`, which needs the SAME reportable-or-not
/// decision `handle_pointer_moved` used to return, without asking it to
/// encode bytes nobody will send — PTY motion-report
/// sending lives in the out-of-frame immediate-report hook path
/// (`terminal::pty_mouse_report`), so the frame-time arm must decide
/// whether a report *would* have been sent without producing one.
#[must_use]
pub const fn motion_track_wants_report(
    mouse_track: &MouseTrack,
    button_hold: PointerButtonHold,
    position_change: MotionPositionChange,
) -> bool {
    match mouse_track {
        MouseTrack::XtMseBtn => {
            matches!(button_hold, PointerButtonHold::Held)
                && matches!(position_change, MotionPositionChange::Changed)
        }
        MouseTrack::XtMseAny => matches!(position_change, MotionPositionChange::Changed),
        MouseTrack::NoTracking
        | MouseTrack::XtMsex10
        | MouseTrack::XtMseX11
        | MouseTrack::Query(_) => false,
    }
}

/// GUI-owned, per-pane state for the immediate (out-of-frame) PTY
/// motion-report path.
///
/// Lives on `ViewState` (see that field's doc) — read and written by
/// `FreminalGui::on_pointer_moved` (`terminal::pty_mouse_report`), which
/// runs outside any frame — rather than on `PaneRenderCache`, which is
/// frame-scoped render-cache state and must not gain out-of-frame
/// readers/writers.
///
/// Carries ONLY the last-reported position, per pane: each pane's PTY
/// stream needs its own independent report history, since two panes'
/// terminal content are entirely unrelated. The held pointer BUTTON is
/// deliberately NOT here — see
/// `PerWindowState::held_pointer_button`'s
/// doc for why that is window-owned instead: a physical button press and
/// its matching release are events on the SAME OS pointer device,
/// independent of which pane happens to be active at either moment, and
/// storing that identity per-pane (this type's original shape)
/// could leave a pane's button "permanently held" across a focus change
/// between press and release.
///
/// Deliberately NOT [`PreviousMouseState`]: that type is the frame-local
/// carry `write_input_to_terminal` threads through `InputCarryState` on
/// every call. The underlying concept — "what got last reported, for
/// change-detection" — is related, which is why this type's `position`
/// field has the same shape as `PreviousMouseState::mouse_position`, but
/// the OWNER and LIFETIME differ, and conflating the two would blur which
/// state belongs to which control path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImmediateMouseReportState {
    /// The position (cell + physical-pixel) the last immediate report was
    /// computed from. `None` before the first observed motion in this
    /// pane — deliberately not a synthetic `(0, 0)` default; see
    /// [`motion_position_changed`]'s doc for why that distinction matters.
    pub position: Option<FreminalMousePosition>,
    /// The position carried by the last report actually SENT to the pane's
    /// program (a press, release, motion or wheel report), and nothing else.
    ///
    /// Distinct from `position`: that is the hover baseline, which the motion
    /// hook also advances when it sends nothing and which [`Self::reset`]
    /// clears on presence loss. This one is where the program last saw the
    /// pointer, so it is what the release owed for a forgotten press is sent
    /// at, and it survives presence loss: a held press whose pointer then left
    /// the pane is still released at the cell the program knows.
    pub last_reported: Option<FreminalMousePosition>,
}

impl ImmediateMouseReportState {
    /// Record that a report carrying `position` was sent to the program: the
    /// hover baseline moves with it and the position becomes the one a
    /// forgotten press is released at.
    pub const fn note_sent(&mut self, position: FreminalMousePosition) {
        self.position = Some(position);
        self.last_reported = Some(position);
    }

    /// Reset this pane's report baseline (pointer-presence-loss reset).
    ///
    /// Called when the app observes `App::on_pointer_presence_lost` (the
    /// pointer left the window, or the window lost focus): once no further
    /// pointer events are guaranteed to arrive, `position` can no longer be
    /// trusted as a real "last reported position" baseline for THIS pane —
    /// re-entry or focus-regain must be treated as a fresh start. Setting
    /// `position` back to `None`, rather than leaving it at its last real
    /// value, makes the next observed motion unambiguously "changed" per
    /// [`motion_position_changed`]'s `None`-previous semantics, even if it
    /// lands at the exact same position the pane last reported. The separate
    /// `last_reported` position is left alone: the program still saw the
    /// pointer there.
    pub const fn reset(&mut self) {
        self.position = None;
    }
}

/// A mouse input event to encode for the PTY.
pub enum MouseEvent {
    /// A pointer button press or release.
    Button(PointerButton),
    /// A scroll-wheel delta.
    Scroll(Vec2),
}

/// Terminal mouse position, carrying both cell and pixel coordinates.
///
/// Character-cell coordinates are used by every cell-granular mouse
/// encoding (X11, SGR, UTF-8); physical-pixel coordinates are used only by
/// `MouseEncoding::SgrPixels` (`?1016`).
///
/// Both coordinate pairs are relative to the terminal content area's
/// top-left, zero-based. The pixel fields default to `0` via
/// [`Self::new`] for callers that only need cell precision; use
/// [`Self::new_with_pixels`] when pixel precision is also needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreminalMousePosition {
    pub(crate) x_as_character_column: usize,
    pub(crate) y_as_character_row: usize,
    pub(crate) x_as_physical_pixel: usize,
    pub(crate) y_as_physical_pixel: usize,
}

impl FreminalMousePosition {
    /// Create a new `FreminalMousePosition` from cell coordinates alone.
    /// The physical-pixel fields are `0` — only use this constructor where
    /// the caller is certain `MouseEncoding::SgrPixels` cannot be in play,
    /// or where pixel precision has no effect (e.g. purely cell-based
    /// comparisons via [`PreviousMouseState::should_report`]).
    #[must_use]
    pub const fn new(x_as_character_column: usize, y_as_character_row: usize) -> Self {
        Self {
            x_as_character_column,
            y_as_character_row,
            x_as_physical_pixel: 0,
            y_as_physical_pixel: 0,
        }
    }

    /// Create a new `FreminalMousePosition` with both cell and
    /// physical-pixel coordinates specified explicitly.
    #[must_use]
    pub const fn new_with_pixels(
        x_as_character_column: usize,
        y_as_character_row: usize,
        x_as_physical_pixel: usize,
        y_as_physical_pixel: usize,
    ) -> Self {
        Self {
            x_as_character_column,
            y_as_character_row,
            x_as_physical_pixel,
            y_as_physical_pixel,
        }
    }
}

/// Encode a mouse button press/release event for the PTY.
///
/// `mouse_track` determines whether this tracking level reports button events.
/// `encoding` determines the wire format (X11 or `?1005` binary, or SGR text).
#[must_use]
pub fn handle_pointer_button(
    button: PointerButton,
    current_state: &PreviousMouseState,
    mouse_track: &MouseTrack,
    encoding: &MouseEncoding,
    s8c1t: S8c1t,
) -> Option<Vec<u8>> {
    match mouse_track {
        MouseTrack::XtMsex10 => {
            if current_state.button_pressed {
                // X10 mode reports the button only, in every coordinate
                // encoding: xterm's `EmitButtonCode` leaves the key state
                // (Shift, Meta, Control) to the later tracking modes.
                return Some(encode_x11_mouse_button(
                    ButtonReport::Press(button),
                    Modifiers::NONE,
                    &current_state.mouse_position,
                    encoding,
                    s8c1t,
                ));
            }
            None
        }
        MouseTrack::XtMseX11 | MouseTrack::XtMseBtn | MouseTrack::XtMseAny => {
            let report = if current_state.button_pressed {
                ButtonReport::Press(button)
            } else {
                ButtonReport::Release(button)
            };
            Some(encode_x11_mouse_button(
                report,
                current_state.modifiers,
                &current_state.mouse_position,
                encoding,
                s8c1t,
            ))
        }
        MouseTrack::NoTracking | MouseTrack::Query(_) => None,
    }
}

/// Whether the mouse position has changed between `previous` and `current`.
///
/// Compares at the granularity `encoding` needs (pixel for
/// [`MouseEncoding::SgrPixels`], cell otherwise) — see
/// [`PreviousMouseState::should_report`] and
/// [`PreviousMouseState::pixel_position_changed`] for what each
/// granularity compares. For the `CSI M` encodings (X11 and `?1005`) the
/// cell positions are compared after clamping to the encoding's limit, so
/// moves beyond it, which would all be written as the same past-end byte,
/// count as unchanged.
///
/// `previous == None` (no prior observed position at all — the very
/// first motion event on this report stream, or the report baseline was
/// just reset via [`ImmediateMouseReportState::reset`] after a
/// pointer-presence loss) is unambiguously [`MotionPositionChange::Changed`],
/// regardless of where `current` lands. An earlier
/// implementation substituted a synthetic cell/pixel `(0, 0)` baseline
/// for "no previous position", which conflated "never observed a
/// position" with "previously observed at the origin": a genuine first
/// motion that itself lands at cell/pixel `(0, 0)` would then compare
/// equal to that synthetic baseline and be wrongly treated as
/// unchanged — silently dropping the first `?1003` report of a session
/// that happens to start at the terminal's top-left corner. Threading
/// `Option` through explicitly, rather than a sentinel value, makes that
/// case structurally unrepresentable.
#[must_use]
pub fn motion_position_changed(
    previous: Option<&PreviousMouseState>,
    current: &PreviousMouseState,
    encoding: &MouseEncoding,
) -> MotionPositionChange {
    let Some(previous) = previous else {
        return MotionPositionChange::Changed;
    };
    // The comparison is on the position as the active encoding will write
    // it: xterm clamps to the `CSI M` encodings' limit before comparing
    // (`button.c`, `EditorButton`), so moves that all clamp to the limit
    // are one position. The SGR encodings have no limit.
    let changed = match encoding {
        MouseEncoding::SgrPixels => previous.pixel_position_changed(current),
        MouseEncoding::Sgr => previous.should_report(current),
        MouseEncoding::X11 => CsiMCoding::Byte.position_changed(previous, current),
        MouseEncoding::Utf8 => CsiMCoding::Utf8.position_changed(previous, current),
    };
    if changed {
        MotionPositionChange::Changed
    } else {
        MotionPositionChange::Unchanged
    }
}

/// Encode a mouse motion event for the PTY.
///
/// `mouse_track` determines whether this tracking level reports motion
/// events. `encoding` determines the wire format (X11 or `?1005` binary, or SGR text).
/// `previous_state` is `None` when there is no prior observed position at
/// all (the first motion event on this report stream) — see
/// [`motion_position_changed`]'s doc for why that must NOT be modeled as
/// a synthetic `(0, 0)` `PreviousMouseState`.
#[must_use]
pub fn handle_pointer_moved(
    current_state: &PreviousMouseState,
    previous_state: Option<&PreviousMouseState>,
    mouse_track: &MouseTrack,
    encoding: &MouseEncoding,
    s8c1t: S8c1t,
) -> Option<Vec<u8>> {
    // `?1016` (SgrPixels) motion must be distinguishable at
    // pixel granularity — two moves that stay within one cell must still
    // compare unequal — so the position-changed check is granularity-aware
    // rather than always comparing cell coordinates.
    let position_change = motion_position_changed(previous_state, current_state, encoding);
    let button_hold = if current_state.button_pressed {
        PointerButtonHold::Held
    } else {
        PointerButtonHold::NotHeld
    };

    if !motion_track_wants_report(mouse_track, button_hold, position_change) {
        return None;
    }

    let report = match button_hold {
        PointerButtonHold::Held => ButtonReport::DragMotion(current_state.button),
        PointerButtonHold::NotHeld => ButtonReport::HoverMotion,
    };
    Some(encode_x11_mouse_button(
        report,
        current_state.modifiers,
        &current_state.mouse_position,
        encoding,
        s8c1t,
    ))
}

/// Encode a mouse scroll event for the PTY.
///
/// `mouse_track` determines whether this tracking level reports scroll events.
/// `encoding` determines the wire format (X11 or `?1005` binary, or SGR text).
#[must_use]
pub fn handle_pointer_scroll(
    delta: Vec2,
    current_state: &PreviousMouseState,
    mouse_track: &MouseTrack,
    encoding: &MouseEncoding,
    s8c1t: S8c1t,
) -> Option<Vec<u8>> {
    match mouse_track {
        MouseTrack::XtMseX11 | MouseTrack::XtMseBtn | MouseTrack::XtMseAny => {
            encode_x11_mouse_wheel(
                delta,
                current_state.modifiers,
                &current_state.mouse_position,
                encoding,
                s8c1t,
            )
        }
        MouseTrack::NoTracking | MouseTrack::XtMsex10 | MouseTrack::Query(_) => None,
    }
}

/// A CSI-introduced mouse report: the S8C1T-aware introducer, then `body`.
///
/// Mouse reports are not key events: every function in this module returns
/// the finished wire bytes, which the caller sends raw rather than through
/// the key encoder (which would re-encode each byte under kitty flag 8).
fn csi_report(s8c1t: S8c1t, body: &[u8]) -> Vec<u8> {
    Introducer::Csi.frame(s8c1t, body)
}

/// A CSI-introduced SGR-style (`CSI <`) mouse report with a text body.
fn csi_sgr_report(s8c1t: S8c1t, cb: usize, x: usize, y: usize, final_char: char) -> Vec<u8> {
    csi_report(s8c1t, format!("<{cb};{x};{y}{final_char}").as_bytes())
}

/// How a `CSI M` mouse report (the default encoding and `?1005`) writes
/// each of `Cb`, `Cx` and `Cy`.
///
/// Both follow one rule (xterm `button.c`, `EmitMousePosition`): a 0-based
/// position is clamped to the coding's limit, the limit itself is written as
/// the single past-end byte 0x00, and any other position is written as
/// position + 1 (one-based) + 32 (printability padding). Only the limit and
/// the way a value becomes bytes differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CsiMCoding {
    /// Default encoding: one byte per value, so the limit is 255 - 32
    /// (xterm `MOUSE_LIMIT`).
    Byte,
    /// `?1005`: one UTF-8 encoded code point per value, at most two bytes,
    /// so the limit is 0x7FF - 32 (xterm `EXT_MOUSE_LIMIT`).
    Utf8,
}

impl CsiMCoding {
    /// The 0-based position written as the past-end byte; every position
    /// below it is representable.
    const fn position_limit(self) -> usize {
        match self {
            Self::Byte => 0xFF - 32,
            Self::Utf8 => 0x7FF - 32,
        }
    }

    /// `position` clamped to the limit, as this coding will write it.
    fn clamp_position(self, position: usize) -> usize {
        position.min(self.position_limit())
    }

    /// Whether the cell position differs between `previous` and `current`
    /// once each is clamped as this coding will write it.
    fn position_changed(self, previous: &PreviousMouseState, current: &PreviousMouseState) -> bool {
        let clamped = |state: &PreviousMouseState| {
            (
                self.clamp_position(state.mouse_position.x_as_character_column),
                self.clamp_position(state.mouse_position.y_as_character_row),
            )
        };
        clamped(previous) != clamped(current)
    }

    /// Append `value` (already padded) in this coding.
    fn push_value(self, out: &mut Vec<u8>, value: usize) {
        match self {
            // xterm writes the low eight bits (`CharOf`).
            Self::Byte => out.push((value % 0x100).value_as::<u8>().unwrap_or(0)),
            Self::Utf8 => {
                if let Some(ch) = value.value_as::<u32>().ok().and_then(char::from_u32) {
                    let mut buf = [0_u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                } else {
                    error!("Mouse report value {value} is not a code point; writing 0");
                    out.push(0);
                }
            }
        }
    }

    /// Append a 0-based cell position, clamped to the limit, with the limit
    /// written as the past-end byte 0x00.
    fn push_position(self, out: &mut Vec<u8>, position: usize) {
        if self.clamp_position(position) == self.position_limit() {
            out.push(0);
        } else {
            self.push_value(out, position + 1 + 32);
        }
    }
}

/// A `CSI M Cb Cx Cy` mouse report (xterm ctlseqs, "Normal tracking mode"
/// and "Extended coordinates"). `cb` already carries the 32 padding;
/// `column` and `row` are 0-based cell positions.
fn csi_m_report(s8c1t: S8c1t, coding: CsiMCoding, cb: usize, column: usize, row: usize) -> Vec<u8> {
    let mut body = vec![b'M'];
    coding.push_value(&mut body, cb);
    coding.push_position(&mut body, column);
    coding.push_position(&mut body, row);
    csi_report(s8c1t, &body)
}

fn encode_mouse_for_x11(button: &MouseEvent, pressed: bool) -> usize {
    if pressed {
        match button {
            MouseEvent::Button(PointerButton::Primary) => 0,
            MouseEvent::Button(PointerButton::Middle) => 1,
            MouseEvent::Button(PointerButton::Secondary) => 2,
            MouseEvent::Button(_) => {
                error!("Unsupported mouse button. Treating as left mouse button");
                0
            }
            MouseEvent::Scroll(amount) => {
                if amount.y != 0.0 {
                    if amount.y > 0.0 {
                        return 64;
                    }
                    return 65;
                }

                0
            }
        }
    } else {
        3
    }
}

const fn encode_modifiers_for_x11(modifiers: Modifiers) -> usize {
    let mut cb = 0;

    if modifiers.ctrl || modifiers.command {
        cb += 16;
    }

    if modifiers.shift {
        cb += 4;
    }

    // The X11 mouse protocol uses bit 3 (value 8) for the Meta modifier.
    // In practice, most terminal emulators (including WezTerm) map the Alt key
    // to Meta for mouse reporting purposes, matching the behavior of xterm.
    if modifiers.alt {
        cb += 8;
    }

    cb
}

#[must_use]
fn encode_x11_mouse_wheel(
    delta: Vec2,
    modifiers: Modifiers,
    pos: &FreminalMousePosition,
    encoding: &MouseEncoding,
    s8c1t: S8c1t,
) -> Option<Vec<u8>> {
    // Guard: ignore events with no vertical scroll component.  The terminal
    // mouse wheel protocol only defines vertical scroll (buttons 64/65).  If
    // `delta.y` is zero we must bail out *before* encoding, because:
    //
    // - For X11 encoding, `encode_mouse_for_x11` would produce button code 0
    //   (after the padding of 32 is added), which looks like a left-button
    //   press.
    // - For SGR encoding (padding = 0), button code 0 is an explicit
    //   left-button press — silently emitting phantom clicks in yazi and
    //   similar apps that enable SGR mouse mode.
    //
    // Horizontal-only scroll (`delta.y == 0, delta.x != 0`) is therefore
    // intentionally ignored here.
    if delta.y == 0.0 {
        return None;
    }

    let button_code = encode_mouse_for_x11(&MouseEvent::Scroll(delta), true);
    let modifiers_code = encode_modifiers_for_x11(modifiers);

    // Both X11 and SGR protocols use 1-based coordinates.
    // X11 additionally adds 32 as a "padding" offset to make the byte printable.
    match encoding {
        MouseEncoding::X11 => Some(csi_m_report(
            s8c1t,
            CsiMCoding::Byte,
            32 + button_code + modifiers_code,
            pos.x_as_character_column,
            pos.y_as_character_row,
        )),
        MouseEncoding::Utf8 => Some(csi_m_report(
            s8c1t,
            CsiMCoding::Utf8,
            32 + button_code + modifiers_code,
            pos.x_as_character_column,
            pos.y_as_character_row,
        )),
        MouseEncoding::SgrPixels => {
            // Same SGR framing as `?1006`, but `x`/`y` are
            // one-based PHYSICAL PIXEL coordinates relative to the
            // terminal content area's top-left, not cell column/row.
            let cb = button_code + modifiers_code;
            let x = pos.x_as_physical_pixel + 1;
            let y = pos.y_as_physical_pixel + 1;
            Some(csi_sgr_report(s8c1t, cb, x, y, 'M'))
        }
        MouseEncoding::Sgr => {
            // SGR encoding: coordinates are decimal text — do NOT truncate to
            // u8. Terminals wider or taller than 255 columns/rows would
            // produce wrong output if we truncated before formatting.
            let cb = button_code + modifiers_code;
            let x = pos.x_as_character_column + 1;
            let y = pos.y_as_character_row + 1;
            Some(csi_sgr_report(s8c1t, cb, x, y, 'M'))
        }
    }
}

/// The bit kitty's misc protocol sets on the first number of a mouse-leave
/// report (value 256, "Reporting when the mouse leaves the window").
const LEAVE_REPORT_BIT: usize = 256;

/// The motion bit of a mouse report (value 32), which a leave report also sets.
const MOTION_REPORT_BIT: usize = 32;

/// Encode the report that tells a program the pointer left its pane, as an
/// SGR-pixel (`?1016`) event: `CSI < 288+mods ; x ; y M`.
///
/// The first number is the leave bit (256), the motion bit (32) and the
/// modifier bits; no button bits are set because a leave is only ever
/// reported while no button is held. The position is the pane's last known
/// pointer position, written exactly as an SGR-pixel motion report writes
/// it (one-based physical pixels from the terminal area's top-left). The
/// final byte is `M`, as for every motion report. Receivers are free to
/// ignore everything but the leave bit.
#[must_use]
pub fn encode_sgr_pixel_leave(
    modifiers: Modifiers,
    pos: &FreminalMousePosition,
    s8c1t: S8c1t,
) -> Vec<u8> {
    let cb = LEAVE_REPORT_BIT + MOTION_REPORT_BIT + encode_modifiers_for_x11(modifiers);
    csi_sgr_report(
        s8c1t,
        cb,
        pos.x_as_physical_pixel + 1,
        pos.y_as_physical_pixel + 1,
        'M',
    )
}

/// What a button-or-motion mouse report describes.
///
/// `HoverMotion` is its own variant, with no button identity, because xterm
/// reports motion with no button held as button code 3 ("no button") and an
/// `M` final byte in every encoding (`button.c`, `EditorButton` / `BtnCode`).
/// Carrying the last button here would let an SGR report use that button's
/// identity and the release final byte `m`.
#[derive(Debug, Clone, Copy)]
enum ButtonReport {
    Press(PointerButton),
    Release(PointerButton),
    /// Motion while `button` is held (`?1002` / `?1003` drag).
    DragMotion(PointerButton),
    /// Motion with no button held (`?1003`).
    HoverMotion,
}

fn encode_x11_mouse_button(
    report: ButtonReport,
    modifiers: Modifiers,
    pos: &FreminalMousePosition,
    encoding: &MouseEncoding,
    s8c1t: S8c1t,
) -> Vec<u8> {
    //Normal tracking mode sends an escape sequence on both button press and release. Modifier key (shift, ctrl, meta) information is also sent. It is enabled by specifying parameter 1000 to DECSET. On button press or release, xterm sends CSI M C b C x C y . The low two bits of C b encode button information: 0=MB1 pressed, 1=MB2 pressed, 2=MB3 pressed, 3=release. The next three bits encode the modifiers which were down when the button was pressed and are added together: 4=Shift, 8=Meta, 16=Control

    // X11 and `?1005` share the `CSI M` byte framing: Cb carries the 32
    // printability padding and a release is button 3 with no identity.
    // The SGR encodings start Cb at zero and keep the released button.
    let csi_m_framing = matches!(encoding, MouseEncoding::X11 | MouseEncoding::Utf8);
    let padding = if csi_m_framing { 32 } else { 0 };

    // Only a release is `m` in the SGR encodings; every motion report is `M`.
    let (button_bits, motion, sgr_final) = match report {
        ButtonReport::Press(button) => (
            encode_mouse_for_x11(&MouseEvent::Button(button), true),
            0,
            'M',
        ),
        ButtonReport::Release(button) => (
            if csi_m_framing {
                encode_mouse_for_x11(&MouseEvent::Button(button), false)
            } else {
                encode_mouse_for_x11(&MouseEvent::Button(button), true)
            },
            0,
            'm',
        ),
        ButtonReport::DragMotion(button) => (
            encode_mouse_for_x11(&MouseEvent::Button(button), true),
            MOTION_REPORT_BIT,
            'M',
        ),
        // Button code 3 is "no button" (the same value a CSI M release uses).
        ButtonReport::HoverMotion => (3, MOTION_REPORT_BIT, 'M'),
    };
    let mut cb: usize = padding + motion;
    cb += button_bits;
    cb += encode_modifiers_for_x11(modifiers);

    // Both X11 and SGR protocols use 1-based coordinates.
    // X11 additionally adds 32 as a "padding" offset to make the byte printable.
    match encoding {
        MouseEncoding::X11 => csi_m_report(
            s8c1t,
            CsiMCoding::Byte,
            cb,
            pos.x_as_character_column,
            pos.y_as_character_row,
        ),
        MouseEncoding::Utf8 => csi_m_report(
            s8c1t,
            CsiMCoding::Utf8,
            cb,
            pos.x_as_character_column,
            pos.y_as_character_row,
        ),
        MouseEncoding::SgrPixels => {
            // Same SGR framing as `?1006`, but `x`/`y` are
            // one-based PHYSICAL PIXEL coordinates relative to the
            // terminal content area's top-left, not cell column/row.
            let x = pos.x_as_physical_pixel + 1;
            let y = pos.y_as_physical_pixel + 1;
            csi_sgr_report(s8c1t, cb, x, y, sgr_final)
        }
        MouseEncoding::Sgr => {
            // SGR text encoding: coordinates are decimal — do NOT truncate to u8.
            // Terminals wider or taller than 255 columns/rows would produce wrong
            // output if we truncated before formatting.
            let x = pos.x_as_character_column + 1;
            let y = pos.y_as_character_row + 1;
            csi_sgr_report(s8c1t, cb, x, y, sgr_final)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Vec2;

    // ── Regression tests: correct encoding is used based on separate encoding param ──

    #[test]
    fn sgr_button_press_is_single_contiguous_sequence() {
        let pos = FreminalMousePosition::new(4, 2); // col=4, row=2
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("SGR button press should produce output");

        // The whole sequence must arrive as a single contiguous report.
        let bytes = result;
        // Expected: ESC [ < 0 ; 5 ; 3 M  (1-based, col+1=5, row+1=3)
        let expected = b"\x1b[<0;5;3M";
        assert_eq!(
            bytes, expected,
            "SGR button press sequence fragmented or wrong: got {bytes:?}"
        );
    }

    #[test]
    fn sgr_button_press_wide_terminal_column_not_truncated() {
        // Column 300 would wrap to 44 if truncated to u8 (300 % 256 = 44).
        // With the fix, the decimal SGR string must contain "301" (1-based).
        let pos = FreminalMousePosition::new(300, 10);
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("wide-terminal SGR button press should produce output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        assert!(
            s.contains(";301;"),
            "SGR sequence should contain ';301;' for column 300, got: {s:?}"
        );
    }

    #[test]
    fn sgr_scroll_wide_terminal_row_not_truncated() {
        // Row 260 would wrap to 4 if truncated to u8 (260 % 256 = 4).
        // With the fix, the decimal SGR string must contain "261" (1-based).
        let pos = FreminalMousePosition::new(5, 260);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0), // scroll up
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("wide-terminal SGR scroll should produce output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        assert!(
            s.ends_with(";261M"),
            "SGR scroll sequence should end with ';261M' for row 260, got: {s:?}"
        );
    }

    // ── Zero-delta scroll guard ──

    #[test]
    fn zero_delta_scroll_returns_none_for_sgr() {
        let pos = FreminalMousePosition::new(10, 10);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        // A zero-delta scroll event must produce None, not a phantom click.
        let result = handle_pointer_scroll(
            Vec2::ZERO,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "zero-delta SGR scroll should return None to avoid phantom clicks, got: {result:?}"
        );
    }

    #[test]
    fn zero_delta_scroll_returns_none_for_x11() {
        let pos = FreminalMousePosition::new(10, 10);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::ZERO,
            &state,
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "zero-delta X11 scroll should return None, got: {result:?}"
        );
    }

    #[test]
    fn nonzero_delta_scroll_produces_output_for_sgr() {
        let pos = FreminalMousePosition::new(5, 5);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        // Scroll up (positive y delta) must produce a real mouse report.
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_some(),
            "non-zero SGR scroll should produce output"
        );
        let bytes = result.unwrap();
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // Button code 64 for scroll-up, 1-based coords (5+1=6, 5+1=6)
        assert_eq!(s, "\x1b[<64;6;6M", "SGR scroll-up sequence wrong: {s:?}");
    }

    // ── Horizontal-only scroll returns None ──

    #[test]
    fn horizontal_only_scroll_returns_none_for_sgr() {
        let pos = FreminalMousePosition::new(10, 10);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(3.0, 0.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "horizontal-only SGR scroll should return None, got: {result:?}"
        );
    }

    #[test]
    fn horizontal_only_scroll_returns_none_for_x11() {
        let pos = FreminalMousePosition::new(10, 10);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(-5.0, 0.0),
            &state,
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "horizontal-only X11 scroll should return None, got: {result:?}"
        );
    }

    // ── Unit-delta scroll tests ──

    #[test]
    fn unit_scroll_up_sgr_produces_button_64() {
        let pos = FreminalMousePosition::new(3, 7);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("unit scroll-up should produce output");
        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // Button 64 = scroll up, col 3+1=4, row 7+1=8
        assert_eq!(s, "\x1b[<64;4;8M", "SGR unit scroll-up wrong: {s:?}");
    }

    #[test]
    fn unit_scroll_down_sgr_produces_button_65() {
        let pos = FreminalMousePosition::new(3, 7);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, -1.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("unit scroll-down should produce output");
        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // Button 65 = scroll down, col 3+1=4, row 7+1=8
        assert_eq!(s, "\x1b[<65;4;8M", "SGR unit scroll-down wrong: {s:?}");
    }

    #[test]
    fn unit_scroll_up_x11_produces_button_64() {
        let pos = FreminalMousePosition::new(0, 0);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("unit scroll-up X11 should produce output");
        let bytes = result;
        // X11: ESC [ M <cb> <x> <y>
        // cb = 32 (padding) + 64 (button) = 96
        // x = 0 + 1 + 32 = 33
        // y = 0 + 1 + 32 = 33
        assert_eq!(bytes, b"\x1b[M`!!", "X11 unit scroll-up wrong: {bytes:?}");
    }

    #[test]
    fn unit_scroll_down_x11_produces_button_65() {
        let pos = FreminalMousePosition::new(0, 0);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, -1.0),
            &state,
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("unit scroll-down X11 should produce output");
        let bytes = result;
        // cb = 32 + 65 = 97 = 'a'
        assert_eq!(bytes, b"\x1b[Ma!!", "X11 unit scroll-down wrong: {bytes:?}");
    }

    // ── No-tracking returns None ──

    #[test]
    fn scroll_with_no_tracking_returns_none() {
        let pos = FreminalMousePosition::new(5, 5);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::NoTracking,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "scroll with NoTracking should return None"
        );
    }

    // ── The lazygit scenario: tracking=XtMseAny + encoding=Sgr ──
    // This is the exact combination that was broken before the decoupling fix.
    // lazygit sends: ?1006h (SGR encoding), then ?1000h (X11 tracking), then
    // ?1002h (button tracking), then ?1003h (any-event tracking).  With the
    // old conflated design, ?1003h overwrote the SGR encoding.

    #[test]
    fn lazygit_scenario_any_tracking_sgr_encoding_button_press() {
        let pos = FreminalMousePosition::new(10, 5);
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("any-tracking + SGR encoding should produce output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // Must be SGR format, not X11 binary
        assert!(
            s.starts_with("\x1b[<"),
            "expected SGR format (ESC[<...), got: {s:?}"
        );
        assert_eq!(s, "\x1b[<0;11;6M");
    }

    #[test]
    fn lazygit_scenario_any_tracking_sgr_encoding_motion() {
        let pos = FreminalMousePosition::new(12, 7);
        let current =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let prev_pos = FreminalMousePosition::new(11, 7);
        let previous = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            prev_pos,
            Modifiers::default(),
        );
        let result = handle_pointer_moved(
            &current,
            Some(&previous),
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("any-tracking + SGR encoding should produce motion output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        assert!(
            s.starts_with("\x1b[<"),
            "expected SGR format for motion, got: {s:?}"
        );
        // Motion with no button held: xterm sends button code 3 plus the
        // motion bit (35) and the final byte `M`, never a release `m`.
        assert_eq!(s, "\x1b[<35;13;8M");
    }

    #[test]
    fn lazygit_scenario_any_tracking_sgr_encoding_scroll() {
        let pos = FreminalMousePosition::new(10, 5);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("any-tracking + SGR encoding should produce scroll output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        assert!(
            s.starts_with("\x1b[<"),
            "expected SGR format for scroll, got: {s:?}"
        );
        assert_eq!(s, "\x1b[<64;11;6M");
    }

    // ── Verify X11 encoding works correctly with various tracking levels ──

    #[test]
    fn x11_encoding_with_any_tracking_button_press() {
        let pos = FreminalMousePosition::new(5, 3);
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("any-tracking + X11 encoding should produce output");

        let bytes = result;
        // Must be X11 binary format: ESC [ M <cb> <x> <y>
        assert_eq!(
            bytes[0..3],
            *b"\x1b[M",
            "expected X11 format, got: {bytes:?}"
        );
        // cb = 32 + 0 (left press) = 32, x = 5+1+32 = 38, y = 3+1+32 = 36
        assert_eq!(bytes, b"\x1b[M &$", "X11 button press wrong: {bytes:?}");
    }

    // ── `motion_track_wants_report` ─────────────────────────

    #[test]
    fn motion_track_wants_report_xtmsebtn_needs_both_button_and_position_change() {
        assert!(motion_track_wants_report(
            &MouseTrack::XtMseBtn,
            PointerButtonHold::Held,
            MotionPositionChange::Changed
        ));
        assert!(!motion_track_wants_report(
            &MouseTrack::XtMseBtn,
            PointerButtonHold::NotHeld,
            MotionPositionChange::Changed
        ));
        assert!(!motion_track_wants_report(
            &MouseTrack::XtMseBtn,
            PointerButtonHold::Held,
            MotionPositionChange::Unchanged
        ));
    }

    #[test]
    fn motion_track_wants_report_xtmseany_needs_only_position_change() {
        assert!(motion_track_wants_report(
            &MouseTrack::XtMseAny,
            PointerButtonHold::NotHeld,
            MotionPositionChange::Changed
        ));
        assert!(!motion_track_wants_report(
            &MouseTrack::XtMseAny,
            PointerButtonHold::NotHeld,
            MotionPositionChange::Unchanged
        ));
    }

    #[test]
    fn motion_track_wants_report_other_tracks_never_report_motion() {
        for track in [
            MouseTrack::NoTracking,
            MouseTrack::XtMsex10,
            MouseTrack::XtMseX11,
            MouseTrack::Query(1000),
        ] {
            assert!(!motion_track_wants_report(
                &track,
                PointerButtonHold::Held,
                MotionPositionChange::Changed
            ));
        }
    }

    // ── `ImmediateMouseReportState::reset` ─

    #[test]
    fn immediate_mouse_report_state_reset_clears_a_real_position() {
        let mut report = ImmediateMouseReportState::default();
        report.note_sent(FreminalMousePosition::new(5, 3));
        report.reset();
        assert_eq!(report.position, None);
        assert_eq!(
            report.last_reported,
            Some(FreminalMousePosition::new(5, 3)),
            "presence loss must not erase where the program last saw the pointer"
        );
    }

    #[test]
    fn immediate_mouse_report_state_note_sent_moves_both_positions() {
        let mut report = ImmediateMouseReportState::default();
        report.note_sent(FreminalMousePosition::new(1, 2));
        assert_eq!(report.position, Some(FreminalMousePosition::new(1, 2)));
        assert_eq!(report.last_reported, Some(FreminalMousePosition::new(1, 2)));
    }

    #[test]
    fn immediate_mouse_report_state_reset_is_a_no_op_when_already_none() {
        let mut report = ImmediateMouseReportState::default();
        assert_eq!(report.position, None);
        report.reset();
        assert_eq!(report.position, None);
    }

    // ── `PreviousMouseState::pixel_position_changed` ────────

    #[test]
    fn pixel_position_changed_true_when_pixels_differ_within_the_same_cell() {
        // Same cell (2, 3), different sub-cell pixel offset — must still
        // report a change at pixel granularity.
        let a = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new_with_pixels(2, 3, 20, 30),
            Modifiers::default(),
        );
        let b = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new_with_pixels(2, 3, 21, 30),
            Modifiers::default(),
        );
        assert!(a.pixel_position_changed(&b));
        // `should_report` (cell-granular) must NOT see a change here.
        assert!(!a.should_report(&b));
    }

    #[test]
    fn pixel_position_changed_false_when_pixels_are_identical() {
        let a = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new_with_pixels(2, 3, 20, 30),
            Modifiers::default(),
        );
        let b = a.clone();
        assert!(!a.pixel_position_changed(&b));
    }

    // ── `?1016` (SgrPixels) exact-byte encoding ─────────────

    #[test]
    fn sgr_pixels_button_press_uses_physical_pixel_coordinates() {
        // Cell (4, 2) but pixel (37, 19) — the encoded bytes must reflect
        // the PIXEL position, not the cell position.
        let pos = FreminalMousePosition::new_with_pixels(4, 2, 37, 19);
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("SgrPixels button press should produce output");

        let bytes = result;
        // 1-based pixel coords: 37+1=38, 19+1=20. Cell coords (5, 3) must
        // NOT appear.
        assert_eq!(bytes, b"\x1b[<0;38;20M");
    }

    #[test]
    fn sgr_pixels_wheel_uses_physical_pixel_coordinates() {
        let pos = FreminalMousePosition::new_with_pixels(10, 10, 123, 45);
        let state =
            PreviousMouseState::new(PointerButton::Primary, false, pos, Modifiers::default());
        let result = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("SgrPixels scroll should produce output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // Button 64 = scroll up, 1-based pixel coords 124, 46.
        assert_eq!(s, "\x1b[<64;124;46M");
    }

    #[test]
    fn sgr_pixels_motion_uses_physical_pixel_coordinates_and_uppercase_m_when_not_pressed() {
        let current_pos = FreminalMousePosition::new_with_pixels(12, 7, 200, 100);
        let current = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            current_pos,
            Modifiers::default(),
        );
        let previous_pos = FreminalMousePosition::new_with_pixels(11, 7, 190, 100);
        let previous = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            previous_pos,
            Modifiers::default(),
        );
        let result = handle_pointer_moved(
            &current,
            Some(&previous),
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("SgrPixels motion should produce output");

        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // No button held: code 3 + motion bit 32 = 35, final `M`; pixel coords 201, 101.
        assert_eq!(s, "\x1b[<35;201;101M");
    }

    #[test]
    fn sgr_pixels_two_moves_within_one_cell_produce_two_distinct_reports() {
        // Both positions floor to the same cell (5, 5), but the pixel
        // offset differs — under SgrPixels this must still be treated as
        // motion (the headline distinctness requirement).
        let start_pos = FreminalMousePosition::new_with_pixels(5, 5, 50, 50);
        let start = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            start_pos,
            Modifiers::default(),
        );
        let mid_pos = FreminalMousePosition::new_with_pixels(5, 5, 52, 50);
        let mid =
            PreviousMouseState::new(PointerButton::Primary, false, mid_pos, Modifiers::default());
        let end_pos = FreminalMousePosition::new_with_pixels(5, 5, 55, 50);
        let end =
            PreviousMouseState::new(PointerButton::Primary, false, end_pos, Modifiers::default());

        let first = handle_pointer_moved(
            &mid,
            Some(&start),
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("first sub-cell move should report");
        let second = handle_pointer_moved(
            &end,
            Some(&mid),
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("second sub-cell move should report");

        let first_bytes = first;
        let second_bytes = second;
        assert_ne!(
            first_bytes, second_bytes,
            "two distinct sub-cell pixel positions must produce two distinct reports"
        );
    }

    #[test]
    fn sgr_cell_encoding_unaffected_by_pixel_fields() {
        // Regression guard: ordinary `?1006` SGR output must be byte-for-
        // byte unchanged now that `FreminalMousePosition` also carries
        // pixel fields — this pins that `Sgr`/`X11` never read them.
        let pos = FreminalMousePosition::new_with_pixels(4, 2, 999, 999);
        let state =
            PreviousMouseState::new(PointerButton::Primary, true, pos, Modifiers::default());
        let result = handle_pointer_button(
            PointerButton::Primary,
            &state,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("SGR button press should produce output");

        let bytes = result;
        let expected = b"\x1b[<0;5;3M";
        assert_eq!(
            bytes, expected,
            "SGR cell-based encoding must ignore populated pixel fields"
        );
    }

    // ── first motion at the origin ──

    #[test]
    fn motion_position_changed_is_true_with_no_previous_position_even_at_the_origin() {
        // The headline regression: a genuine first motion landing at cell
        // (0, 0) must NOT compare equal to a "no previous position" state.
        let current = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(0, 0),
            Modifiers::default(),
        );
        assert_eq!(
            motion_position_changed(None, &current, &MouseEncoding::Sgr),
            MotionPositionChange::Changed
        );
        assert_eq!(
            motion_position_changed(None, &current, &MouseEncoding::SgrPixels),
            MotionPositionChange::Changed
        );
    }

    #[test]
    fn motion_position_changed_with_a_real_previous_position_still_compares_normally() {
        let previous = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(0, 0),
            Modifiers::default(),
        );
        let same = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(0, 0),
            Modifiers::default(),
        );
        assert_eq!(
            motion_position_changed(Some(&previous), &same, &MouseEncoding::Sgr),
            MotionPositionChange::Unchanged,
            "identical real positions must still compare unchanged"
        );

        let moved = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(1, 0),
            Modifiers::default(),
        );
        assert_eq!(
            motion_position_changed(Some(&previous), &moved, &MouseEncoding::Sgr),
            MotionPositionChange::Changed
        );
    }

    #[test]
    fn xtmseany_first_motion_at_cell_origin_reports_exact_bytes() {
        // Exact-byte regression: the very first `?1003` motion, landing at
        // cell (0, 0), must produce a real SGR report -- not be silently
        // dropped by a synthetic-zero-baseline comparison.
        let current = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(0, 0),
            Modifiers::default(),
        );
        let result = handle_pointer_moved(
            &current,
            None,
            &MouseTrack::XtMseAny,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        )
        .expect("first motion at the cell origin must report under XtMseAny");
        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        // No button held: code 3 + motion bit 32 = 35, final `M`; 1-based
        // coords (0+1, 0+1) = (1, 1).
        assert_eq!(s, "\x1b[<35;1;1M");
    }

    #[test]
    fn xtmseany_first_motion_at_pixel_origin_reports_exact_bytes() {
        // Same regression, at pixel granularity under SgrPixels.
        let current = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new_with_pixels(0, 0, 0, 0),
            Modifiers::default(),
        );
        let result = handle_pointer_moved(
            &current,
            None,
            &MouseTrack::XtMseAny,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        )
        .expect("first motion at the pixel origin must report under XtMseAny/SgrPixels");
        let bytes = result;
        let s = std::str::from_utf8(&bytes).expect("SGR sequence must be valid UTF-8");
        assert_eq!(s, "\x1b[<35;1;1M");
    }

    #[test]
    fn xtmsebtn_first_motion_still_requires_a_held_button_even_at_the_origin() {
        // `motion_position_changed` being unconditionally `true` on the
        // first motion must not bypass the SEPARATE button-held gate for
        // `?1002` -- a first motion with no button held must still not
        // report.
        let current = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(0, 0),
            Modifiers::default(),
        );
        let result = handle_pointer_moved(
            &current,
            None,
            &MouseTrack::XtMseBtn,
            &MouseEncoding::Sgr,
            S8c1t::SevenBit,
        );
        assert!(
            result.is_none(),
            "?1002 must not report a first motion with no button held, got: {result:?}"
        );
    }

    // ── the CSI introducer follows S8C1T ─────────────────────
    //
    // One row per mouse encoder. The 8-bit column is written out in full,
    // not derived from the 7-bit one.

    fn mouse_position() -> FreminalMousePosition {
        // Cell (col 4, row 2); physical pixel (40, 30).
        FreminalMousePosition::new_with_pixels(4, 2, 40, 30)
    }

    fn state(pressed: bool) -> PreviousMouseState {
        PreviousMouseState::new(
            PointerButton::Primary,
            pressed,
            mouse_position(),
            Modifiers::default(),
        )
    }

    struct MouseRow {
        name: &'static str,
        encoding: MouseEncoding,
        seven_bit: &'static [u8],
        eight_bit: &'static [u8],
    }

    fn assert_mouse_rows(
        rows: &[MouseRow],
        encode: impl Fn(&MouseEncoding, S8c1t) -> Option<Vec<u8>>,
    ) {
        for r in rows {
            for (mode, expected) in [
                (S8c1t::SevenBit, r.seven_bit),
                (S8c1t::EightBit, r.eight_bit),
            ] {
                let out = encode(&r.encoding, mode)
                    .unwrap_or_else(|| panic!("{}: {mode:?} produced no report", r.name));
                assert_eq!(out, expected, "{}: {mode:?}", r.name);
            }
        }
    }

    #[test]
    fn button_reports_follow_s8c1t() {
        let rows = [
            MouseRow {
                name: "X11 press",
                encoding: MouseEncoding::X11,
                seven_bit: b"\x1b[M %#",
                eight_bit: b"\x9bM %#",
            },
            MouseRow {
                name: "SGR press",
                encoding: MouseEncoding::Sgr,
                seven_bit: b"\x1b[<0;5;3M",
                eight_bit: b"\x9b<0;5;3M",
            },
            MouseRow {
                name: "SGR-pixel press",
                encoding: MouseEncoding::SgrPixels,
                seven_bit: b"\x1b[<0;41;31M",
                eight_bit: b"\x9b<0;41;31M",
            },
        ];
        assert_mouse_rows(&rows, |encoding, mode| {
            handle_pointer_button(
                PointerButton::Primary,
                &state(true),
                &MouseTrack::XtMseX11,
                encoding,
                mode,
            )
        });
    }

    #[test]
    fn button_release_reports_follow_s8c1t() {
        let rows = [
            MouseRow {
                name: "X11 release",
                encoding: MouseEncoding::X11,
                seven_bit: b"\x1b[M#%#",
                eight_bit: b"\x9bM#%#",
            },
            MouseRow {
                name: "SGR release",
                encoding: MouseEncoding::Sgr,
                seven_bit: b"\x1b[<0;5;3m",
                eight_bit: b"\x9b<0;5;3m",
            },
            MouseRow {
                name: "SGR-pixel release",
                encoding: MouseEncoding::SgrPixels,
                seven_bit: b"\x1b[<0;41;31m",
                eight_bit: b"\x9b<0;41;31m",
            },
        ];
        assert_mouse_rows(&rows, |encoding, mode| {
            handle_pointer_button(
                PointerButton::Primary,
                &state(false),
                &MouseTrack::XtMseX11,
                encoding,
                mode,
            )
        });
    }

    #[test]
    fn motion_reports_follow_s8c1t() {
        let rows = [
            MouseRow {
                name: "X11 motion",
                encoding: MouseEncoding::X11,
                seven_bit: b"\x1b[MC%#",
                eight_bit: b"\x9bMC%#",
            },
            MouseRow {
                name: "SGR motion",
                encoding: MouseEncoding::Sgr,
                seven_bit: b"\x1b[<35;5;3M",
                eight_bit: b"\x9b<35;5;3M",
            },
            MouseRow {
                name: "SGR-pixel motion",
                encoding: MouseEncoding::SgrPixels,
                seven_bit: b"\x1b[<35;41;31M",
                eight_bit: b"\x9b<35;41;31M",
            },
        ];
        assert_mouse_rows(&rows, |encoding, mode| {
            handle_pointer_moved(&state(false), None, &MouseTrack::XtMseAny, encoding, mode)
        });
    }

    #[test]
    fn wheel_reports_follow_s8c1t() {
        let rows = [
            MouseRow {
                name: "X11 wheel up",
                encoding: MouseEncoding::X11,
                seven_bit: b"\x1b[M`%#",
                eight_bit: b"\x9bM`%#",
            },
            MouseRow {
                name: "SGR wheel up",
                encoding: MouseEncoding::Sgr,
                seven_bit: b"\x1b[<64;5;3M",
                eight_bit: b"\x9b<64;5;3M",
            },
            MouseRow {
                name: "SGR-pixel wheel up",
                encoding: MouseEncoding::SgrPixels,
                seven_bit: b"\x1b[<64;41;31M",
                eight_bit: b"\x9b<64;41;31M",
            },
        ];
        assert_mouse_rows(&rows, |encoding, mode| {
            handle_pointer_scroll(
                Vec2::new(0.0, 1.0),
                &state(false),
                &MouseTrack::XtMseX11,
                encoding,
                mode,
            )
        });
    }

    // ── `?1001` is not a mouse-tracking level ───────────────

    fn pane_terminal_state() -> freminal_terminal_emulator::state::internal::TerminalState {
        let (tx, _rx) = crossbeam_channel::unbounded();
        freminal_terminal_emulator::state::internal::TerminalState::new(tx, None)
    }

    #[test]
    fn hilite_tracking_set_then_click_sends_no_report() {
        let mut terminal = pane_terminal_state();
        terminal.handle_incoming_data(b"\x1b[?1001h");

        assert_eq!(terminal.modes.mouse_tracking, MouseTrack::NoTracking);
        let report = handle_pointer_button(
            PointerButton::Primary,
            &state(true),
            &terminal.modes.mouse_tracking,
            &terminal.modes.mouse_encoding,
            S8c1t::SevenBit,
        );
        assert_eq!(report, None, "?1001h must not make a click report");
    }

    #[test]
    fn hilite_tracking_set_leaves_the_active_tracking_mode_alone() {
        let mut terminal = pane_terminal_state();
        terminal.handle_incoming_data(b"\x1b[?1000h\x1b[?1001h");

        assert_eq!(terminal.modes.mouse_tracking, MouseTrack::XtMseX11);
        let report = handle_pointer_button(
            PointerButton::Primary,
            &state(true),
            &terminal.modes.mouse_tracking,
            &terminal.modes.mouse_encoding,
            S8c1t::SevenBit,
        );
        assert!(report.is_some(), "?1000 tracking must still report clicks");

        terminal.handle_incoming_data(b"\x1b[?1001l");
        assert_eq!(
            terminal.modes.mouse_tracking,
            MouseTrack::XtMseX11,
            "?1001l must not reset the active tracking mode"
        );
    }

    // ── `?1005` UTF-8 extended coordinates ──────────────────
    //
    // xterm ctlseqs, "Extended coordinates", UTF-8 (1005): the `CSI M Cb Cx
    // Cy` framing of the default encoding, with Cb, Cx and Cy each written
    // as a UTF-8 encoded code point. Values below 128 are one byte, so
    // positions below 95 are identical to the default encoding. The
    // largest encodable 0-based position is 2015 (value + 33 < 0x800);
    // xterm clamps a position to 2015 and writes that limit as a single
    // 0x00 byte, the past-end marker.

    fn press_at(column: usize, row: usize) -> PreviousMouseState {
        PreviousMouseState::new(
            PointerButton::Primary,
            true,
            FreminalMousePosition::new(column, row),
            Modifiers::default(),
        )
    }

    fn utf8_press(column: usize, row: usize, s8c1t: S8c1t) -> Vec<u8> {
        handle_pointer_button(
            PointerButton::Primary,
            &press_at(column, row),
            &MouseTrack::XtMseX11,
            &MouseEncoding::Utf8,
            s8c1t,
        )
        .expect("?1000 tracking reports a button press")
    }

    #[test]
    fn utf8_press_at_small_coordinates_matches_x11_bytes() {
        let x11 = handle_pointer_button(
            PointerButton::Primary,
            &press_at(4, 2),
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("X11 press");
        assert_eq!(x11, b"\x1b[M %#");
        assert_eq!(utf8_press(4, 2, S8c1t::SevenBit), x11);
    }

    #[test]
    fn utf8_press_at_last_single_byte_position() {
        // Column 94 (0-based) encodes as 94 + 33 = 127, still one byte.
        assert_eq!(utf8_press(94, 0, S8c1t::SevenBit), b"\x1b[M \x7f!");
    }

    #[test]
    fn utf8_press_at_first_two_byte_position() {
        // Column 95 (0-based) encodes as 128 = U+0080 = C2 80.
        assert_eq!(utf8_press(95, 0, S8c1t::SevenBit), b"\x1b[M \xc2\x80!");
    }

    #[test]
    fn utf8_press_with_both_coordinates_multi_byte() {
        // 200 + 33 = 233 = U+00E9 = C3 A9; 300 + 33 = 333 = U+014D = C5 8D.
        assert_eq!(
            utf8_press(200, 300, S8c1t::SevenBit),
            b"\x1b[M \xc3\xa9\xc5\x8d"
        );
    }

    #[test]
    fn utf8_press_at_last_encodable_position() {
        // 2014 + 33 = 2047 = U+07FF = DF BF, the largest two-byte value.
        assert_eq!(
            utf8_press(2014, 2014, S8c1t::SevenBit),
            b"\x1b[M \xdf\xbf\xdf\xbf"
        );
    }

    #[test]
    fn utf8_press_at_or_beyond_the_limit_writes_the_past_end_marker() {
        // xterm clamps to 2015 and writes the limit as a single 0x00 byte.
        assert_eq!(utf8_press(2015, 0, S8c1t::SevenBit), b"\x1b[M \x00!");
        assert_eq!(utf8_press(0, 5000, S8c1t::SevenBit), b"\x1b[M !\x00");
    }

    #[test]
    fn utf8_press_uses_the_eight_bit_introducer_under_s8c1t() {
        assert_eq!(
            utf8_press(200, 300, S8c1t::EightBit),
            b"\x9bM \xc3\xa9\xc5\x8d"
        );
    }

    #[test]
    fn utf8_release_is_button_three_without_identity() {
        let released = PreviousMouseState::new(
            PointerButton::Secondary,
            false,
            FreminalMousePosition::new(200, 0),
            Modifiers::default(),
        );
        let report = handle_pointer_button(
            PointerButton::Secondary,
            &released,
            &MouseTrack::XtMseX11,
            &MouseEncoding::Utf8,
            S8c1t::SevenBit,
        )
        .expect("?1000 tracking reports a release");
        // cb = 32 + 3 = '#'.
        assert_eq!(report, b"\x1b[M#\xc3\xa9!");
    }

    #[test]
    fn utf8_wheel_encodes_coordinates_as_utf8() {
        let report = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &press_at(200, 300),
            &MouseTrack::XtMseX11,
            &MouseEncoding::Utf8,
            S8c1t::SevenBit,
        )
        .expect("?1000 tracking reports a wheel event");
        // cb = 32 + 64 = '`'.
        assert_eq!(report, b"\x1b[M`\xc3\xa9\xc5\x8d");
    }

    #[test]
    fn utf8_drag_encodes_coordinates_as_utf8() {
        let previous = press_at(199, 300);
        let report = handle_pointer_moved(
            &press_at(200, 300),
            Some(&previous),
            &MouseTrack::XtMseBtn,
            &MouseEncoding::Utf8,
            S8c1t::SevenBit,
        )
        .expect("?1002 tracking reports a drag");
        // cb = 32 + 32 (motion) + 0 = '@'.
        assert_eq!(report, b"\x1b[M@\xc3\xa9\xc5\x8d");
    }

    // ── Default (X11) encoding limit ────────────────────────
    //
    // xterm `button.c`, `EmitMousePosition`, default branch: a position is
    // clamped to 223 (`MOUSE_LIMIT`, 255 - 32) and the limit itself is
    // written as the single past-end byte 0x00; below it the byte is
    // position + 1 + 32, so 222 is the last representable position (0xFF).

    fn x11_press(column: usize, row: usize, s8c1t: S8c1t) -> Vec<u8> {
        handle_pointer_button(
            PointerButton::Primary,
            &press_at(column, row),
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            s8c1t,
        )
        .expect("?1000 tracking reports a button press")
    }

    #[test]
    fn x11_press_at_last_representable_position() {
        assert_eq!(x11_press(222, 222, S8c1t::SevenBit), b"\x1b[M \xff\xff");
    }

    #[test]
    fn x11_press_at_or_beyond_the_limit_writes_the_past_end_marker() {
        assert_eq!(x11_press(223, 0, S8c1t::SevenBit), b"\x1b[M \x00!");
        assert_eq!(x11_press(224, 0, S8c1t::SevenBit), b"\x1b[M \x00!");
        assert_eq!(x11_press(225, 0, S8c1t::SevenBit), b"\x1b[M \x00!");
        assert_eq!(x11_press(0, 223, S8c1t::SevenBit), b"\x1b[M !\x00");
        assert_eq!(x11_press(0, 5000, S8c1t::SevenBit), b"\x1b[M !\x00");
    }

    #[test]
    fn x11_press_beyond_the_limit_uses_the_eight_bit_introducer_under_s8c1t() {
        assert_eq!(x11_press(300, 222, S8c1t::EightBit), b"\x9bM \x00\xff");
    }

    #[test]
    fn x11_release_beyond_the_limit_writes_the_past_end_marker() {
        let released = PreviousMouseState::new(
            PointerButton::Primary,
            false,
            FreminalMousePosition::new(224, 222),
            Modifiers::default(),
        );
        let report = handle_pointer_button(
            PointerButton::Primary,
            &released,
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("?1000 tracking reports a release");
        assert_eq!(report, b"\x1b[M#\x00\xff");
    }

    #[test]
    fn x11_wheel_beyond_the_limit_writes_the_past_end_marker() {
        let report = handle_pointer_scroll(
            Vec2::new(0.0, 1.0),
            &press_at(225, 222),
            &MouseTrack::XtMseX11,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("?1000 tracking reports a wheel event");
        assert_eq!(report, b"\x1b[M`\x00\xff");
    }

    #[test]
    fn x11_drag_beyond_the_limit_writes_the_past_end_marker() {
        let previous = press_at(0, 300);
        let report = handle_pointer_moved(
            &press_at(222, 300),
            Some(&previous),
            &MouseTrack::XtMseBtn,
            &MouseEncoding::X11,
            S8c1t::SevenBit,
        )
        .expect("?1002 tracking reports a drag");
        assert_eq!(report, b"\x1b[M@\xff\x00");
    }

    // ── Drag de-duplication on the encoded position ─────────
    //
    // xterm `button.c`, `EditorButton`: the position is clamped to the
    // encoding's limit before the motion check compares it with the last
    // reported position, so moves that all clamp to the limit report once.

    fn drag(from: usize, to: usize, encoding: &MouseEncoding) -> Option<Vec<u8>> {
        handle_pointer_moved(
            &press_at(to, 0),
            Some(&press_at(from, 0)),
            &MouseTrack::XtMseBtn,
            encoding,
            S8c1t::SevenBit,
        )
    }

    #[test]
    fn x11_drags_past_the_limit_report_once() {
        assert_eq!(
            drag(100, 300, &MouseEncoding::X11),
            Some(b"\x1b[M@\x00!".to_vec())
        );
        assert_eq!(drag(300, 301, &MouseEncoding::X11), None);
    }

    #[test]
    fn utf8_drags_past_the_limit_report_once() {
        assert_eq!(
            drag(100, 3000, &MouseEncoding::Utf8),
            Some(b"\x1b[M@\x00!".to_vec())
        );
        assert_eq!(drag(3000, 3001, &MouseEncoding::Utf8), None);
    }

    #[test]
    fn sgr_drags_past_the_x11_limit_report_each_cell() {
        assert_eq!(
            drag(300, 301, &MouseEncoding::Sgr),
            Some(b"\x1b[<32;302;1M".to_vec())
        );
    }

    #[test]
    fn x11_drag_from_inside_to_beyond_the_limit_reports_the_clamp_once() {
        assert_eq!(
            drag(222, 223, &MouseEncoding::X11),
            Some(b"\x1b[M@\x00!".to_vec())
        );
        assert_eq!(drag(223, 224, &MouseEncoding::X11), None);
    }

    fn press_report_after(modes: &[u8]) -> Vec<u8> {
        let mut terminal = pane_terminal_state();
        terminal.handle_incoming_data(modes);
        handle_pointer_button(
            PointerButton::Primary,
            &press_at(200, 0),
            &terminal.modes.mouse_tracking,
            &terminal.modes.mouse_encoding,
            S8c1t::SevenBit,
        )
        .expect("?1000 tracking reports a button press")
    }

    #[test]
    fn sgr_set_after_utf8_selects_sgr() {
        assert_eq!(
            press_report_after(b"\x1b[?1000h\x1b[?1005h\x1b[?1006h"),
            b"\x1b[<0;201;1M"
        );
    }

    #[test]
    fn utf8_set_after_sgr_selects_utf8() {
        assert_eq!(
            press_report_after(b"\x1b[?1000h\x1b[?1006h\x1b[?1005h"),
            b"\x1b[M \xc3\xa9!"
        );
    }

    // ── Mouse-leave report ────────────────────────────────────────────

    /// A pointer at physical pixel (9, 19): written one-based as `10;20`.
    fn leave_at_pixel_9_19(modifiers: Modifiers, s8c1t: S8c1t) -> Vec<u8> {
        let pos = FreminalMousePosition::new_with_pixels(1, 1, 9, 19);
        encode_sgr_pixel_leave(modifiers, &pos, s8c1t)
    }

    #[test]
    fn leave_without_modifiers_is_288() {
        assert_eq!(
            leave_at_pixel_9_19(Modifiers::NONE, S8c1t::SevenBit),
            b"\x1b[<288;10;20M"
        );
    }

    #[test]
    fn leave_carries_each_modifier_bit() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::NONE
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            leave_at_pixel_9_19(shift, S8c1t::SevenBit),
            b"\x1b[<292;10;20M"
        );
        assert_eq!(
            leave_at_pixel_9_19(alt, S8c1t::SevenBit),
            b"\x1b[<296;10;20M"
        );
        assert_eq!(
            leave_at_pixel_9_19(ctrl, S8c1t::SevenBit),
            b"\x1b[<304;10;20M"
        );
    }

    #[test]
    fn leave_combines_modifier_bits() {
        let all = Modifiers {
            shift: true,
            alt: true,
            ctrl: true,
            ..Modifiers::NONE
        };
        let shift_ctrl = Modifiers {
            shift: true,
            ctrl: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            leave_at_pixel_9_19(all, S8c1t::SevenBit),
            b"\x1b[<316;10;20M"
        );
        assert_eq!(
            leave_at_pixel_9_19(shift_ctrl, S8c1t::SevenBit),
            b"\x1b[<308;10;20M"
        );
    }

    #[test]
    fn leave_uses_the_c1_introducer_under_s8c1t() {
        assert_eq!(
            leave_at_pixel_9_19(Modifiers::NONE, S8c1t::EightBit),
            b"\x9b<288;10;20M"
        );
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            leave_at_pixel_9_19(shift, S8c1t::EightBit),
            b"\x9b<292;10;20M"
        );
    }

    #[test]
    fn leave_position_is_the_pixel_position_of_a_motion_report() {
        // The same position written by the SGR-pixel motion encoder.
        let pos = FreminalMousePosition::new_with_pixels(3, 2, 30, 45);
        let motion = encode_x11_mouse_button(
            ButtonReport::HoverMotion,
            Modifiers::NONE,
            &pos,
            &MouseEncoding::SgrPixels,
            S8c1t::SevenBit,
        );
        let leave = encode_sgr_pixel_leave(Modifiers::NONE, &pos, S8c1t::SevenBit);
        assert!(motion.ends_with(b";31;46M"), "motion: {motion:?}");
        assert!(leave.ends_with(b";31;46M"), "leave: {leave:?}");
    }

    // ── Motion with no button held (xterm `EditorButton` / `BtnCode`) ──

    /// `?1003` motion at cell (4, 2) / pixel (40, 30) with no button held,
    /// after the pointer last used `last`.
    fn hover_after(
        last: PointerButton,
        modifiers: Modifiers,
        encoding: &MouseEncoding,
        s8c1t: S8c1t,
    ) -> Vec<u8> {
        let current = PreviousMouseState::new(
            last,
            false,
            FreminalMousePosition::new_with_pixels(4, 2, 40, 30),
            modifiers,
        );
        handle_pointer_moved(&current, None, &MouseTrack::XtMseAny, encoding, s8c1t)
            .expect("?1003 hover motion must report")
    }

    const ALL_MODS: Modifiers = Modifiers {
        shift: true,
        ctrl: true,
        alt: true,
        ..Modifiers::NONE
    };

    const LAST_BUTTONS: [PointerButton; 3] = [
        PointerButton::Primary,
        PointerButton::Middle,
        PointerButton::Secondary,
    ];

    #[test]
    fn hover_motion_is_button_code_3_with_uppercase_final_whatever_button_was_last() {
        for last in LAST_BUTTONS {
            let none = Modifiers::NONE;
            assert_eq!(
                hover_after(last, none, &MouseEncoding::Sgr, S8c1t::SevenBit),
                b"\x1b[<35;5;3M",
                "SGR after {last:?}"
            );
            assert_eq!(
                hover_after(last, none, &MouseEncoding::SgrPixels, S8c1t::SevenBit),
                b"\x1b[<35;41;31M",
                "SGR-pixel after {last:?}"
            );
            // CSI M: Cb = 32 padding + 32 motion + 3 = 67 ('C').
            assert_eq!(
                hover_after(last, none, &MouseEncoding::X11, S8c1t::SevenBit),
                b"\x1b[MC%#",
                "X11 after {last:?}"
            );
            assert_eq!(
                hover_after(last, none, &MouseEncoding::Utf8, S8c1t::SevenBit),
                b"\x1b[MC%#",
                "UTF-8 after {last:?}"
            );
        }
    }

    #[test]
    fn hover_motion_adds_the_modifier_bits_to_code_3() {
        for last in LAST_BUTTONS {
            // 35 + shift 4 + meta 8 + ctrl 16 = 63.
            assert_eq!(
                hover_after(last, ALL_MODS, &MouseEncoding::Sgr, S8c1t::SevenBit),
                b"\x1b[<63;5;3M"
            );
            assert_eq!(
                hover_after(last, ALL_MODS, &MouseEncoding::SgrPixels, S8c1t::SevenBit),
                b"\x1b[<63;41;31M"
            );
            // 67 + 28 = 95 ('_').
            assert_eq!(
                hover_after(last, ALL_MODS, &MouseEncoding::X11, S8c1t::SevenBit),
                b"\x1b[M_%#"
            );
            assert_eq!(
                hover_after(last, ALL_MODS, &MouseEncoding::Utf8, S8c1t::SevenBit),
                b"\x1b[M_%#"
            );
        }
    }

    #[test]
    fn hover_motion_follows_s8c1t() {
        assert_eq!(
            hover_after(
                PointerButton::Secondary,
                Modifiers::NONE,
                &MouseEncoding::Sgr,
                S8c1t::EightBit
            ),
            b"\x9b<35;5;3M"
        );
        assert_eq!(
            hover_after(
                PointerButton::Secondary,
                Modifiers::NONE,
                &MouseEncoding::SgrPixels,
                S8c1t::EightBit
            ),
            b"\x9b<35;41;31M"
        );
        assert_eq!(
            hover_after(
                PointerButton::Secondary,
                Modifiers::NONE,
                &MouseEncoding::Utf8,
                S8c1t::EightBit
            ),
            b"\x9bMC%#"
        );
    }

    #[test]
    fn button_held_motion_keeps_the_button_identity_in_sgr() {
        let held = |button| {
            let current = PreviousMouseState::new(
                button,
                true,
                FreminalMousePosition::new(4, 2),
                Modifiers::NONE,
            );
            handle_pointer_moved(
                &current,
                None,
                &MouseTrack::XtMseAny,
                &MouseEncoding::Sgr,
                S8c1t::SevenBit,
            )
            .expect("drag motion must report")
        };
        assert_eq!(held(PointerButton::Primary), b"\x1b[<32;5;3M");
        assert_eq!(held(PointerButton::Middle), b"\x1b[<33;5;3M");
        assert_eq!(held(PointerButton::Secondary), b"\x1b[<34;5;3M");
    }

    // ── X10 (`?9`) presses carry the button only ──────────────────

    fn x10_press(button: PointerButton, modifiers: Modifiers, encoding: &MouseEncoding) -> Vec<u8> {
        let state =
            PreviousMouseState::new(button, true, FreminalMousePosition::new(4, 2), modifiers);
        handle_pointer_button(
            button,
            &state,
            &MouseTrack::XtMsex10,
            encoding,
            S8c1t::SevenBit,
        )
        .expect("an X10 press must report")
    }

    #[test]
    fn x10_press_carries_the_button_and_no_modifier_bits() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::NONE
        };
        for modifiers in [Modifiers::NONE, shift, ctrl, alt, ALL_MODS] {
            // Cb is ' ' + button: 0x20 for the primary button, '!' for middle.
            assert_eq!(
                x10_press(PointerButton::Primary, modifiers, &MouseEncoding::X11),
                b"\x1b[M %#",
                "default encoding, {modifiers:?}"
            );
            assert_eq!(
                x10_press(PointerButton::Middle, modifiers, &MouseEncoding::X11),
                b"\x1b[M!%#",
                "default encoding, middle, {modifiers:?}"
            );
            assert_eq!(
                x10_press(PointerButton::Primary, modifiers, &MouseEncoding::Utf8),
                b"\x1b[M %#",
                "?1005, {modifiers:?}"
            );
            assert_eq!(
                x10_press(PointerButton::Primary, modifiers, &MouseEncoding::Sgr),
                b"\x1b[<0;5;3M",
                "SGR, {modifiers:?}"
            );
        }
    }
}
