// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! winit event loop and `ApplicationHandler` implementation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::time::Instant;

use freminal_clipboard::{BackendKind, ReadToken, SelectionKind};
use tracing::{debug, error, info};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes};

use crate::app_reads::{AppReads, AppTokens, AppWrites};
use crate::clipboard::{ClipboardHost, ReadRequest, idle_control_flow};
use crate::egui_integration::EguiState;
use crate::error::Error;
use crate::frame_pacing::frame_interval;
use crate::frame_watchdog::FrameWatchdog;
use crate::gl_context::GlState;
use crate::input_since_frame::InputSinceFrame;
use crate::key_record::KeyRecord;
use crate::keypad_route::{KeyDelivery, KeypadKeystrokes, is_keypad_key};
use crate::monitor_placement::{
    DesktopUnits, MonitorArea, MonitorPlacement, MonitorTarget, place_on_monitor,
};
use crate::monitor_size::RefreshCause;
use crate::paste::{
    MiddleClickRead, PasteAction, PasteTarget, PasteWindow, PendingPastes, ShortcutPlatform,
    claim_terminal_paste, middle_click_read, paste_action,
};
use crate::repaint_schedule::{
    FrameFollowUp, MIN_REPAINT_INTERVAL, RepaintSchedule, clamp_repaint_delay,
};
use crate::{
    App, FrameSignals, GlContextState, PointerButton, PointerButtonAction, PointerButtonEvent,
    PointerMotionEvent, PointerMotionPositions, PointerPresenceLoss, RawKeyEvent, UserAttention,
    UserEvent, WindowConfig, WindowFocusState, WindowGeometry, WindowHandle, WindowId,
    WindowMinimizedState, WindowOp,
};

use conv2::{ApproxFrom, ConvUtil, RoundToZero};

/// Convert an `f64` logical dimension to `u32`, clamping non-positive and
/// non-finite values to 0 and saturating on overflow.  Used for logical
/// window sizes, which should never realistically exceed `u32::MAX`.
///
/// Positive sub-pixel values (e.g. `0.25`) are rounded *up* so that any
/// strictly-positive dimension yields at least `1`.  `round()` would map
/// such values to `0`, turning a "tiny but non-empty" window into a
/// zero-size window on round-trip through persisted state.
fn logical_dim_to_u32(v: f64) -> u32 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    <u32 as ApproxFrom<f64, RoundToZero>>::approx_from(v.ceil()).unwrap_or(u32::MAX)
}

/// Convert a rounded `f64` logical coordinate to `i32`, saturating on
/// overflow in either direction.  Used for logical window positions which
/// can be negative on multi-monitor setups.
fn logical_coord_to_i32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    <i32 as ApproxFrom<f64, RoundToZero>>::approx_from(v.round()).unwrap_or_else(|_| {
        if v.is_sign_negative() {
            i32::MIN
        } else {
            i32::MAX
        }
    })
}

/// The earlier of two optional instants; `None` only when both are `None`.
fn earlier_of(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, None) => a,
        (None, b) => b,
    }
}

/// Map winit's `Focused` payload to the focus state the app is told.
const fn focus_state_from(focused: bool) -> WindowFocusState {
    if focused {
        WindowFocusState::Focused
    } else {
        WindowFocusState::Unfocused
    }
}

/// Map `Window::is_minimized` to the minimized state the app is told.
///
/// winit answers `None` where the platform cannot tell, which is reported as
/// unknown rather than guessed.
const fn minimized_state_from(minimized: Option<bool>) -> WindowMinimizedState {
    match minimized {
        Some(true) => WindowMinimizedState::Minimized,
        Some(false) => WindowMinimizedState::NotMinimized,
        None => WindowMinimizedState::Unknown,
    }
}

/// Re-sample whether `window` is minimized into its tracked geometry.
fn record_minimized(geometry: &RefCell<HashMap<WindowId, WindowGeometry>>, window: &Window) {
    geometry
        .borrow_mut()
        .entry(WindowId(window.id()))
        .or_default()
        .minimized = minimized_state_from(window.is_minimized());
}

/// What the event loop does about a [`WindowOp::RequestClose`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestCloseOutcome {
    /// The app agreed: close the window.
    Close,
    /// The app vetoed the close: the window stays open.
    Keep,
    /// The window was already gone (an earlier op in the same batch closed
    /// it): the app is not asked about it again.
    AlreadyClosed,
}

/// Whether a window the loop still tracks is open, for [`request_close_outcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowPresence {
    /// The window is in the loop's map.
    Open,
    /// The window is not in the loop's map.
    Gone,
}

impl WindowPresence {
    /// Presence of the window `id` in `windows`.
    fn of<V>(windows: &HashMap<winit::window::WindowId, V>, id: winit::window::WindowId) -> Self {
        if windows.contains_key(&id) {
            Self::Open
        } else {
            Self::Gone
        }
    }
}

/// Decide a [`WindowOp::RequestClose`]: an OS-style close request the app
/// answers.
///
/// `app_agrees` is the app's [`App::on_close_requested`] verdict (`true`
/// closes). It is asked only for a window that is still open, so a window an
/// earlier op of the same batch already closed is never asked about twice.
fn request_close_outcome(
    presence: WindowPresence,
    app_agrees: impl FnOnce() -> bool,
) -> RequestCloseOutcome {
    match presence {
        WindowPresence::Gone => RequestCloseOutcome::AlreadyClosed,
        WindowPresence::Open if app_agrees() => RequestCloseOutcome::Close,
        WindowPresence::Open => RequestCloseOutcome::Keep,
    }
}

/// The windows among `watchdogs` whose requested redraw has gone unanswered
/// past its deadline at `now`, in iteration order.
///
/// Taking the expiry disarms each watchdog, so a window is reported once per
/// arming, not on every call.
fn take_expired_windows<'a>(
    watchdogs: impl IntoIterator<Item = (winit::window::WindowId, &'a mut FrameWatchdog)>,
    now: Instant,
) -> Vec<winit::window::WindowId> {
    watchdogs
        .into_iter()
        .filter_map(|(id, watchdog)| watchdog.take_expired(now).then_some(id))
        .collect()
}

/// The winit attention type for `kind`, `None` to cancel a request.
const fn winit_user_attention(kind: UserAttention) -> Option<winit::window::UserAttentionType> {
    match kind {
        UserAttention::Informational => Some(winit::window::UserAttentionType::Informational),
        UserAttention::Critical => Some(winit::window::UserAttentionType::Critical),
        UserAttention::Reset => None,
    }
}

/// Fallback wake interval used when pointer motion was
/// suppressed, egui asked for an immediate repaint purely because of those
/// suppressed events, and the app itself requested no delay at all.
///
/// Deliberately bounded rather than "never repaint": the app requests nothing
/// when there is no blink schedule to honour (e.g. `DECTCEM` has hidden the
/// cursor under btop/vim), and in that state an unbounded wait would stall the
/// window until an unrelated event happened to arrive.
///
/// Every in-frame freminal repaint need (bell flash,
/// cursor trail, animated images, gutter hover, scrollbar damage) is routed through
/// `app_requested_delay`, so the only remaining unrepresented need here is
/// egui's OWN chrome animation — e.g. a hover/tooltip fade still settling
/// after the pointer moved off chrome onto terminal content. egui's raw
/// delay is `ZERO` from the suppressed events regardless, so that need is
/// indistinguishable from "nothing needs a repaint" and the fallback must
/// stay bounded — `Duration::MAX` would freeze such a fade at partial alpha
/// until an unrelated event arrived.
///
/// 500ms (not 250ms) is chosen to equal the cursor-blink period
/// requested at `app_impl.rs`'s per-pane scheduling, so that turning the
/// cursor blink OFF can never schedule MORE frames than leaving it on. The
/// 250ms would produce exactly that perversity: blink-on floored at a 2fps
/// wake, blink-off (no `app_requested_delay` at all) fell back to 4fps —
/// disabling the blink made the idle GUI repaint *more* often, not less.
///
/// ## Scheduling cadence (review SHOULD-FIX #2/#3)
///
/// Even when something egui-internal legitimately wants a wake, this
/// fallback only guarantees a wake every 500ms rather than every frame — a
/// bounded but coarser cadence than an unsuppressed frame would give it.
/// This is the risk the paragraph above describes. freminal's own chrome
/// widgets are constructed every frame (there is no cache-driven skip), so
/// the only residual risk here is cadence, not whether an egui-internal
/// animation living inside one of them ever runs at all.
const SUPPRESSED_POINTER_FALLBACK_DELAY: std::time::Duration =
    std::time::Duration::from_millis(500);

/// Decide the repaint delay to actually schedule, given what
/// egui asked for and whether the only thing that happened since the previous
/// frame was pointer motion the app classified as needing no frame.
///
/// egui's `InputState::wants_repaint_after` returns `Duration::ZERO` whenever
/// its event queue is non-empty. Suppressed pointer events are still handed to
/// `on_window_event` (egui's pointer state must stay fresh), so they sit in
/// that queue and egui re-arms an immediate frame from *inside* the frame —
/// a self-sustaining ~60fps loop that input-side suppression alone cannot
/// break. When `input` is [`InputSinceFrame::SuppressedPointerOnly`], that
/// zero is attributable to those events and is overridden with whatever the
/// app itself asked for. Any other classification — including
/// [`InputSinceFrame::RealInput`] that merely *also* saw suppressed motion —
/// leaves egui's delay alone, because a real event needs its follow-up frame.
///
/// The fallback is deliberately bounded, NOT `Duration::MAX`: the app requests
/// nothing when it has no blink schedule to honour (e.g. `DECTCEM` hid the
/// cursor under btop/vim), and an unbounded wait there would stall the window
/// until an unrelated event arrived. A stalled terminal is far worse than an
/// occasional redundant frame.
///
/// Pure so the liveness-critical substitution is unit-testable without a live
/// event loop — this is the highest-risk logic here.
fn effective_repaint_delay(
    input: InputSinceFrame,
    repaint_delay: std::time::Duration,
    app_requested_delay: Option<std::time::Duration>,
) -> std::time::Duration {
    if input == InputSinceFrame::SuppressedPointerOnly && repaint_delay.is_zero() {
        app_requested_delay.unwrap_or(SUPPRESSED_POINTER_FALLBACK_DELAY)
    } else {
        repaint_delay
    }
}

impl PasteWindow for WindowState {
    fn inject_paste(&mut self, text: String) {
        self.egui.inject_paste(text);
    }

    fn inject_middle_click_paste(&mut self, pos: egui::Pos2, text: String) {
        self.egui.inject_middle_click_paste(pos, text);
    }

    fn schedule_input_repaint(&mut self) {
        self.schedule.request_next_frame(Instant::now());
        // Real input scheduled a frame — see the pointer fast path for why
        // this invalidates the suppression premise.
        self.input_since_frame.record_real_input();
    }

    fn focused_text_edit(&self) -> Option<egui::Id> {
        self.egui.focused_text_edit()
    }

    fn text_edit_under_pointer(&self) -> Option<egui::Id> {
        self.egui.text_edit_under_pointer()
    }
}

/// Returns `true` for the narrow set of physical keys that the pinned egui cannot
/// deliver: print/pause/menu keys, keypad operators and digits, and the
/// media keys winit's `KeyCode` exposes. These are intercepted
/// BEFORE egui-winit sees them and routed to [`App::on_raw_key_event`]
/// instead, except a keypad key meant for a text field or the application's
/// own interface ([`KeypadKeystrokes::deliver`]); every other key falls
/// through to egui unchanged.
const fn is_blocked_key(key_code: winit::keyboard::KeyCode) -> bool {
    use winit::keyboard::KeyCode;

    // egui unifies the keypad with the main row, so the physical distinction
    // is otherwise lost.
    if is_keypad_key(key_code) {
        return true;
    }
    matches!(
        key_code,
        // System keys.
        KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::ContextMenu
            // Media keys.
            | KeyCode::MediaPlayPause
            | KeyCode::MediaStop
            | KeyCode::MediaTrackNext
            | KeyCode::MediaTrackPrevious
            | KeyCode::AudioVolumeUp
            | KeyCode::AudioVolumeDown
            | KeyCode::AudioVolumeMute
    )
}

/// Convert a winit physical cursor position to egui logical points (lossy
/// `f64` -> `f32` narrowing via `conv2`'s default approximation, matching the
/// `window.scale_factor().approx_as::<f32>()` conversion in
/// `egui_integration.rs`). Returns `None` for a non-finite or non-positive
/// scale factor — the caller treats an unknown position conservatively.
///
/// LOAD-BEARING ASSUMPTION: the chrome-interactive rects this position is
/// hit-tested against (via `App::is_chrome_interactive_at`) are captured in
/// egui **logical points**, which equal `physical / egui.pixels_per_point()`.
/// We divide by `window.scale_factor()` instead, and those are only equal
/// while `egui.pixels_per_point() == window.scale_factor()` — i.e. while
/// egui's zoom factor is exactly 1.0. Freminal guarantees this by setting
/// `Options::zoom_with_keyboard = false` (`gui/rendering.rs`) and never
/// calling `Context::set_zoom_factor`. If egui zoom is ever enabled, this
/// divisor is wrong and the region hit-test silently misclassifies chrome as
/// terminal (a stale-chrome-under-interaction bug) — see
/// `Documents/EGUI_UPGRADE_ASSUMPTIONS.md` A13. Fix then: derive the divisor
/// from `ctx.pixels_per_point()` rather than `window.scale_factor()`.
fn physical_to_logical_pos(
    pos: winit::dpi::PhysicalPosition<f64>,
    scale: f64,
) -> Option<egui::Pos2> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let x = (pos.x / scale).approx_as::<f32>().ok()?;
    let y = (pos.y / scale).approx_as::<f32>().ok()?;
    Some(egui::pos2(x, y))
}

/// Chrome-border drag latch update: tracks presses that started over a
/// chrome-interactive region so a drag that later moves the pointer off that
/// region (the latch stays set) is not mistaken for terminal-content
/// motion by [`should_schedule_cursor_moved`]. Saturating in both directions
/// so an unbalanced press/release sequence (e.g. a release delivered to a
/// different window) can never underflow or runaway-accumulate.
fn update_chrome_drag_latch(
    current: u32,
    button_state: winit::event::ElementState,
    is_over_chrome: Option<bool>,
) -> u32 {
    match button_state {
        // Conservative: an unknown position (`None`) counts as "over chrome"
        // for latch purposes, same as the force-Full decision itself.
        winit::event::ElementState::Pressed if is_over_chrome.unwrap_or(true) => {
            current.saturating_add(1)
        }
        winit::event::ElementState::Pressed => current,
        winit::event::ElementState::Released => current.saturating_sub(1),
    }
}

/// The mapping + convert-or-ignore decision the `MouseInput`
/// arm applies to build an `App::on_pointer_button` event, extracted as a
/// pure function (mirroring `should_schedule_cursor_moved`'s existing
/// precedent) so the mapping is unit-testable without a live `Handler`.
/// Returns `None` for buttons `PointerButton::from_winit` does not convert
/// (`Other(_)`, a raw driver-specific code) — that is safely ignored, not
/// guessed. `Left`/`Right`/`Middle`/`Back`/`Forward` all convert.
///
/// `modifiers` is transported into the event verbatim; this crate does not
/// interpret it (see [`PointerButtonEvent`]'s doc).
fn pointer_button_event_for(
    button: winit::event::MouseButton,
    state: winit::event::ElementState,
    modifiers: egui::Modifiers,
) -> Option<PointerButtonEvent> {
    let button = PointerButton::from_winit(button)?;
    let action = match state {
        winit::event::ElementState::Pressed => PointerButtonAction::Pressed,
        winit::event::ElementState::Released => PointerButtonAction::Released,
    };
    Some(PointerButtonEvent {
        button,
        action,
        modifiers,
    })
}

/// Should THIS `CursorMoved` event actually schedule a
/// repaint (i.e. request a next frame on `WindowState::schedule`)?
///
/// `chrome_drag_latched` (`chrome_drag_pressed_count > 0`) always forces
/// `true` — a chrome-border drag in progress must keep repainting regardless
/// of the app's opinion.
///
/// Otherwise: `previous_needed || current_needed`. `current_needed` is
/// `App::pointer_motion_needs_repaint`'s answer for THIS event's position;
/// `previous_needed` is that same answer for the PRIOR `CursorMoved` event.
/// The `previous_needed` half is the edge-detect: on a needed -> not-needed
/// transition (`previous_needed == true`, `current_needed == false`), this
/// still evaluates `true` — i.e. the transition frame itself is repainted —
/// so chrome the pointer just left (e.g. a hover tint) is redrawn one final
/// time before suppression begins on the FOLLOWING event (where
/// `previous_needed` has by then been updated to `false`). A
/// not-needed -> needed transition schedules via `current_needed` alone, and
/// two consecutive not-needed events correctly suppress
/// (`false || false == false`).
///
/// Pure, so directly unit-testable without a live event loop.
#[must_use]
pub const fn should_schedule_cursor_moved(
    chrome_drag_latched: bool,
    previous_needed: bool,
    current_needed: bool,
) -> bool {
    chrome_drag_latched || previous_needed || current_needed
}

/// Owns the "what was the last observed `CursorMoved` position" invariant
/// for one window. Formerly a bare
/// `Option<egui::Pos2>` field (`last_cursor_pos`) mutated inline at three
/// call sites (`CursorMoved`, `CursorLeft`, `MouseInput`'s chrome
/// hit-test), with a free-standing `cursor_moved_positions` helper existing
/// solely to make the two-field assignment testable — a trivial helper with
/// no real ownership of the invariant it named
/// (`freminal-extend-or-extract`). This type is that home: it owns the
/// state, and its three methods are exactly the three ways callers need to
/// use it.
#[derive(Debug, Default)]
struct PointerMotionHistory {
    /// The most recently observed `CursorMoved` position, or `None` before
    /// the first one (since window creation, or since [`Self::clear`] was
    /// last called).
    last: Option<egui::Pos2>,
}

impl PointerMotionHistory {
    /// Record this frame's converted `CursorMoved` position and return the
    /// [`PointerMotionPositions`] pair for `App::pointer_motion_needs_repaint`
    /// — `previous` is whatever was recorded before THIS call, `current` is
    /// `pos`. `None` in, `None` out: `pos` UNCONDITIONALLY overwrites the
    /// recorded position (matching the old bare-field behavior
    /// exactly — a conversion failure, `physical_to_logical_pos` returning
    /// `None` for a non-finite/non-positive scale factor, discards whatever
    /// prior position was known), and the caller's own conservative
    /// "treated as needed" path takes over when `observe` returns `None`.
    fn observe(&mut self, pos: Option<egui::Pos2>) -> Option<PointerMotionPositions> {
        let previous = self.last;
        self.last = pos;
        pos.map(|current| PointerMotionPositions { previous, current })
    }

    /// Reset to "no known position" — called from `WindowEvent::CursorLeft`.
    /// The pointer re-entering the window starts a fresh "first motion"
    /// with no known prior position, even though the window itself is not
    /// new.
    const fn clear(&mut self) {
        self.last = None;
    }

    /// The most recently observed position, or `None` if none has been
    /// observed since creation or the last [`Self::clear`]. Serves the
    /// `MouseInput` arm's chrome hit-test, which needs "where is the
    /// pointer right now" independent of the motion-pair bookkeeping
    /// [`Self::observe`] performs.
    const fn current(&self) -> Option<egui::Pos2> {
        self.last
    }
}

/// Per-window state.
struct WindowState {
    window: Window,
    gl: GlState,
    egui: EguiState,
    /// This window's pending repaint deadlines.
    schedule: RepaintSchedule,
    /// Pointer-motion history: owns the last-observed
    /// `CursorMoved` position and builds the `PointerMotionPositions` pair
    /// `App::pointer_motion_needs_repaint` needs. `None`/cleared before the
    /// first `CursorMoved` (or after the pointer has left the window) — the
    /// region hit-test then has no position to test and callers treat that
    /// conservatively.
    pointer_history: PointerMotionHistory,
    /// Chrome-border drag latch: incremented on a button press whose
    /// position is over (or unknown, conservatively) a chrome-interactive
    /// region, decremented on release. While `> 0`, pointer motion is
    /// treated as chrome-affecting by [`should_schedule_cursor_moved`]
    /// regardless of the current pointer position, so a drag that moves off
    /// the sensor mid-drag is not mistaken for terminal-content motion.
    chrome_drag_pressed_count: u32,
    /// Whether the PREVIOUS `CursorMoved` event decided a
    /// repaint was needed (before the chrome-drag-latch override). Consulted
    /// by [`should_schedule_cursor_moved`] to edge-detect a needed ->
    /// not-needed transition, so the frame where the pointer stops mattering
    /// (e.g. leaves a hover-sensitive region) is still repainted exactly
    /// once before suppression begins — otherwise stale chrome (e.g. a hover
    /// tint the pointer just left) would linger until the next unrelated
    /// repaint (up to the ~500ms blink interval). `true` before the first
    /// `CursorMoved`, matching this trait method's conservative default.
    pointer_motion_needed_last: bool,
    /// What kind of input arrived since the last frame; consumed by the next
    /// frame.
    ///
    /// Suppressed pointer events are still handed to `on_window_event` (egui's
    /// pointer state must stay fresh), so they queue in egui's
    /// `RawInput.events` until the next `take_egui_input`.
    /// `InputState::wants_repaint_after` returns `Duration::ZERO` whenever
    /// that queue is non-empty, so egui re-arms a 16ms frame from *inside* the
    /// frame no matter how thoroughly we suppressed the input-side scheduling
    /// — a self-sustaining ~60fps loop. This classification lets the
    /// `RedrawRequested` arm recognise that specific case (only suppressed
    /// motion arrived) and substitute the app's own requested delay for
    /// egui's zero, without mistaking real input that was also followed by
    /// suppressed motion for it.
    input_since_frame: InputSinceFrame,
    /// Notices a requested redraw that no frame answers, which happens on
    /// platforms that withhold frames from a hidden window. Armed by
    /// [`Self::request_redraw`], cleared by every frame that runs.
    frame_watchdog: FrameWatchdog,
    /// The keypad keystrokes egui was given the press of.
    keypad_keystrokes: KeypadKeystrokes,
}

impl WindowState {
    /// Ask winit for a redraw of this window and start timing the answer.
    ///
    /// Every redraw request in the event loop goes through here so the
    /// watchdog sees all of them: a request that is not followed by a frame
    /// within the watchdog interval is reported to the app.
    fn request_redraw(&mut self, now: Instant) {
        self.window.request_redraw();
        self.frame_watchdog.arm(now);
    }

    /// Re-derive the PTY frame interval from the cached monitor refresh rate.
    ///
    /// Reads the cache the monitor-size refresh maintains, so it costs no
    /// monitor query: call it wherever that cache may have changed.
    ///
    /// The cache is refreshed only by geometry events (`Moved`, `Resized`,
    /// `ScaleFactorChanged`, and the deferred retry). A refresh-rate change on
    /// the same monitor (a display mode change that does not move or resize the
    /// window) is therefore picked up only at the next such event. The wrong
    /// interval until then is a pacing error, not a correctness one, and on
    /// Wayland frame callbacks throttle redraws regardless.
    fn sync_pty_frame_interval(&mut self) {
        self.schedule
            .set_pty_frame_interval(frame_interval(self.egui.monitor_refresh_millihertz()));
    }

    /// The earliest instant this window needs the loop to wake, from its
    /// repaint schedule or its frame watchdog.
    fn next_wake(&self) -> Option<Instant> {
        earlier_of(self.schedule.earliest(), self.frame_watchdog.deadline())
    }

    /// Release this window's GPU resources before its state is dropped.
    ///
    /// Makes the window's GL context current, runs `before_painter` (the
    /// `App::on_window_destroying` hook, so the app can delete its own GL
    /// objects while the context is still current and the painter's shared
    /// `glow::Context` is still alive), then frees the egui-glow painter's
    /// OpenGL objects (program, textures, VBO/EBO) with `destroy()`;
    /// otherwise the painter's `Drop` impl logs a "you forgot to call
    /// `destroy()`" resource-leak warning. This runs on every window close
    /// (including the standalone settings window) and at event-loop exit.
    ///
    /// If the context cannot be made current, **no GL call is issued**: with
    /// unshared contexts the names are per-context, so deleting them in
    /// whichever context is current would destroy another window's objects.
    /// The hook still runs, told the context is
    /// [`GlContextState::Unavailable`], so the app can drop its handles
    /// without GL; the painter is left undestroyed (its `Drop` logs the leak).
    fn destroy_egui(&mut self, before_painter: impl FnOnce(&glow::Context, GlContextState)) {
        let made_current = self.gl.make_current();
        if let Err(e) = &made_current {
            tracing::warn!(
                "make_current failed during painter teardown; skipping GL teardown: {e}"
            );
        }
        let context = GlContextState::from_make_current(&made_current);
        before_painter(self.egui.glow(), context);
        if context.is_current() {
            self.egui.destroy_painter();
        }
    }
}

/// Move `window` onto the monitor `placement` names (see
/// [`crate::place_on_monitor`]).
///
/// On Wayland the compositor decides placement, as it does for a plain
/// position, so the request is ignored. An index with no monitor behind it
/// logs a warning and falls back to treating `placement.position` as absolute
/// desktop coordinates, as a window without a monitor does.
fn place_window_on_monitor(
    event_loop: &ActiveEventLoop,
    window: &winit::window::Window,
    placement: MonitorTarget,
) {
    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::ActiveEventLoopExtWayland as _;
        if event_loop.is_wayland() {
            tracing::debug!(
                "monitor {} requested for a window; ignored on Wayland, where the \
                 compositor places windows",
                placement.monitor
            );
            return;
        }
    }

    let monitors: Vec<MonitorArea> = event_loop
        .available_monitors()
        .map(|monitor| MonitorArea {
            position: monitor.position().into(),
            size: monitor.size().into(),
            scale_factor: monitor.scale_factor(),
        })
        .collect();
    let current: winit::dpi::LogicalSize<u32> =
        window.inner_size().to_logical(window.scale_factor());
    match place_on_monitor(
        placement,
        (current.width, current.height),
        &monitors,
        DesktopUnits::NATIVE,
    ) {
        Some(MonitorPlacement::Physical(position)) => {
            window.set_outer_position(position);
            return;
        }
        Some(MonitorPlacement::Logical(position)) => {
            window.set_outer_position(position);
            return;
        }
        None => {}
    }

    tracing::warn!(
        "monitor {} requested for a window, but {} monitor(s) are known; placing it as if no \
         monitor were given",
        placement.monitor,
        monitors.len()
    );
    if let Some((x, y)) = placement.position {
        window.set_outer_position(winit::dpi::LogicalPosition::new(x, y));
    }
}

/// Translate a [`WindowConfig`] into the winit attributes the window is
/// created with.
fn window_attributes(config: &WindowConfig) -> WindowAttributes {
    let mut attrs = WindowAttributes::default().with_title(&config.title);

    if let Some((w, h)) = config.inner_size {
        attrs = attrs.with_inner_size(winit::dpi::LogicalSize::new(w, h));
    }

    // With a monitor the position is relative to it, so it is applied once
    // the window exists and the monitor list can be read.
    if config.monitor.is_none()
        && let Some((x, y)) = config.position
    {
        attrs = attrs.with_position(winit::dpi::LogicalPosition::new(x, y));
    }

    if config.transparent {
        attrs = attrs.with_transparent(true);
    }

    if let Some(ref icon_data) = config.icon {
        if let Ok(icon) = winit::window::Icon::from_rgba(
            icon_data.rgba.clone(),
            icon_data.width,
            icon_data.height,
        ) {
            attrs = attrs.with_window_icon(Some(icon));
        } else {
            error!("Failed to create window icon from RGBA data");
        }
    }

    #[cfg(target_os = "linux")]
    {
        use winit::platform::wayland::WindowAttributesExtWayland;
        if let Some(ref app_id) = config.app_id {
            attrs = attrs.with_name(app_id, "");
        }
    }

    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attrs = attrs.with_option_as_alt(config.option_as_alt.to_winit());
    }

    attrs
}

/// Apply an Option-as-Alt setting to an existing window.
#[cfg(target_os = "macos")]
fn apply_option_as_alt(window: &winit::window::Window, value: crate::OptionAsAlt) {
    use winit::platform::macos::WindowExtMacOS;
    window.set_option_as_alt(value.to_winit());
}

/// Option composition is a macOS behaviour; other platforms have nothing to
/// change.
#[cfg(not(target_os = "macos"))]
const fn apply_option_as_alt(_window: &winit::window::Window, _value: crate::OptionAsAlt) {}

/// The most times `process_pending_ops` hands out clipboard answers and
/// executes what their callbacks queued before it stops and leaves the rest for
/// the next pass.
const MAX_ANSWER_ROUNDS: usize = 8;

/// What one round of answering clipboard reads came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnswerRound {
    /// There were no answers to hand out, or the callbacks queued no
    /// operations: nothing is left over.
    Settled,
    /// Answers were handed out and the operations their callbacks queued were
    /// executed, which can have produced answers of its own.
    Applied,
}

/// How [`run_answer_rounds`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnswerRoundsEnd {
    /// A round settled: nothing is left over.
    Settled,
    /// Every round applied more work. What the last round's operations
    /// produced (a refusal, or a read the clipboard answered at once) has not
    /// been delivered, and no event is on its way to do so.
    OutOfRounds,
}

/// Runs `round` until it settles, for at most [`MAX_ANSWER_ROUNDS`] rounds.
fn run_answer_rounds(mut round: impl FnMut() -> AnswerRound) -> AnswerRoundsEnd {
    for _ in 0..MAX_ANSWER_ROUNDS {
        if round() == AnswerRound::Settled {
            return AnswerRoundsEnd::Settled;
        }
    }
    AnswerRoundsEnd::OutOfRounds
}

/// Main application handler that owns the `App` and all window state.
struct Handler<A: App> {
    app: A,
    initial_config: Option<WindowConfig>,
    windows: HashMap<winit::window::WindowId, WindowState>,
    proxy: EventLoopProxy<UserEvent>,
    /// The process's clipboard, started with the first window and released in
    /// `exiting`.
    clipboard: ClipboardHost,
    /// The clipboard reads started for pastes and not yet answered.
    pastes: PendingPastes<winit::window::WindowId>,
    /// The clipboard reads the application asked for and has not been
    /// answered.
    app_reads: AppReads<WindowId>,
    /// The results of the application's content writes, until they are
    /// delivered.
    app_writes: AppWrites<WindowId>,
    /// Allocator of the tokens those reads carry, shared with every
    /// `WindowHandle`.
    app_tokens: AppTokens,
    /// Scratch buffer for pending `WindowOp`s queued by `WindowHandle`.
    pending_ops: RefCell<Vec<WindowOp>>,
    /// Last-known geometry for each window, updated on Resized / Moved.
    ///
    /// Shared with `WindowHandle` via `&RefCell` so the `App` can query
    /// live geometry during its `update()` callback.
    geometry: RefCell<HashMap<WindowId, WindowGeometry>>,
}

impl<A: App> Handler<A> {
    fn create_window_from_config(&mut self, event_loop: &ActiveEventLoop, config: &WindowConfig) {
        let attrs = window_attributes(config);

        let window = match event_loop.create_window(attrs) {
            Ok(w) => w,
            Err(e) => {
                error!("Failed to create window: {e}");
                return;
            }
        };

        // Before the window is mapped, so the Wayland guest's data device
        // exists before the compositor decides what to send it.
        self.clipboard.ensure_started(&window, &self.proxy);

        if let Some(monitor) = config.monitor {
            place_window_on_monitor(
                event_loop,
                &window,
                MonitorTarget {
                    monitor,
                    position: config.position,
                    size: config.inner_size,
                },
            );
        }

        let gl = match GlState::new(event_loop, &window, config.transparent) {
            Ok(gl) => gl,
            Err(e) => {
                error!("Failed to create GL context: {e}");
                return;
            }
        };

        let egui = match EguiState::new(&window, &gl) {
            Ok(egui) => egui,
            Err(e) => {
                error!("Failed to create egui state: {e}");
                return;
            }
        };

        let winit_id = window.id();
        let window_id = WindowId(winit_id);
        let phys = window.inner_size();

        let mut schedule = RepaintSchedule::default();
        schedule.request_next_frame(Instant::now());
        let mut state = WindowState {
            window,
            gl,
            egui,
            schedule,
            pointer_history: PointerMotionHistory::default(),
            chrome_drag_pressed_count: 0,
            pointer_motion_needed_last: true,
            input_since_frame: InputSinceFrame::default(),
            frame_watchdog: FrameWatchdog::default(),
            keypad_keystrokes: KeypadKeystrokes::default(),
        };

        state.sync_pty_frame_interval();
        let minimized = minimized_state_from(state.window.is_minimized());
        self.windows.insert(winit_id, state);

        // Seed geometry from the freshly-created window so the app can query
        // it even before the first Resized / Moved event arrives.  We store
        // geometry in logical pixels for consistency with `WindowConfig`.
        let scale = self.windows[&winit_id].window.scale_factor();
        let logical_size: winit::dpi::LogicalSize<f64> = phys.to_logical(scale);
        let outer_pos_logical = self.windows[&winit_id]
            .window
            .outer_position()
            .ok()
            .map(|p| {
                let lp: winit::dpi::LogicalPosition<f64> = p.to_logical(scale);
                (logical_coord_to_i32(lp.x), logical_coord_to_i32(lp.y))
            });
        self.geometry.borrow_mut().insert(
            window_id,
            WindowGeometry {
                size: Some((
                    logical_dim_to_u32(logical_size.width),
                    logical_dim_to_u32(logical_size.height),
                )),
                position: outer_pos_logical,
                focus: WindowFocusState::default(),
                minimized,
            },
        );

        // Request an immediate redraw so the first frame renders as soon as
        // the event loop is ready.  The schedule alone only fires in
        // `about_to_wait`, which may not schedule a second frame quickly
        // enough for the terminal to display the initial shell prompt.
        if let Some(state) = self.windows.get_mut(&winit_id) {
            state.request_redraw(Instant::now());
        }

        let handle = WindowHandle {
            proxy: &self.proxy,
            pending_ops: &self.pending_ops,
            geometry: &self.geometry,
            app_tokens: &self.app_tokens,
            selections: self.clipboard.selection_support(),
        };
        self.app.on_window_created(
            window_id,
            &self.windows[&winit_id].egui.ctx,
            &handle,
            (phys.width, phys.height),
        );

        // Process any ops queued during on_window_created.
        self.process_pending_ops(event_loop);

        debug!("Window created: {winit_id:?}");
    }

    fn close_window(&mut self, winit_id: winit::window::WindowId) {
        if let Some(mut state) = self.windows.remove(&winit_id) {
            // Let the app free its own GL objects, then free the egui-glow
            // painter's GPU resources, all while this window's GL context is
            // still current; then drop in dependency order:
            // egui (painter) -> gl context -> window.
            let window_id = WindowId(winit_id);
            state.destroy_egui(|gl, ctx| self.app.on_window_destroying(window_id, gl, ctx));
            drop(state.egui);
            drop(state.gl);
            drop(state.window);
            self.geometry.borrow_mut().remove(&WindowId(winit_id));
            debug!("Window closed: {winit_id:?}");
        }
    }

    /// Compute the earliest repaint deadline across all windows.
    fn earliest_deadline(&self) -> Option<Instant> {
        self.windows
            .values()
            .filter_map(WindowState::next_wake)
            .min()
    }

    /// Drain and execute all pending `WindowOp`s queued by `WindowHandle`,
    /// then hand the application the answers to its clipboard reads that are
    /// ready, which includes a read it just asked for when the backend
    /// answered at once.
    ///
    /// An answer's callback can queue operations of its own (a repaint of the
    /// window the text was pasted into). They are executed here too, for at
    /// most [`MAX_ANSWER_ROUNDS`] rounds: a callback that asks for another read
    /// on every answer must not keep the event loop here for ever. When the
    /// rounds run out the rest waits for the next pass, which is requested
    /// with a wake: an answer the last round queued (a refusal, or a read
    /// the clipboard answered at once) has no event of its own coming.
    fn process_pending_ops(&mut self, event_loop: &ActiveEventLoop) {
        self.apply_pending_ops(event_loop);
        let end = run_answer_rounds(|| {
            if self.deliver_clipboard_answers() == 0 || self.pending_ops.borrow().is_empty() {
                return AnswerRound::Settled;
            }
            self.apply_pending_ops(event_loop);
            AnswerRound::Applied
        });
        if end == AnswerRoundsEnd::OutOfRounds
            && self
                .proxy
                .send_event(UserEvent::ClipboardReadReady)
                .is_err()
        {
            debug!("the event loop has exited, the remaining clipboard answers are dropped");
        }
    }

    /// Hands the application the answers of its clipboard reads that are
    /// ready and the results of its content writes, each with the window it
    /// was requested for whether or not that window still exists. Returns how
    /// many were delivered.
    fn deliver_clipboard_answers(&mut self) -> usize {
        let answers = self.app_reads.take_answers(&mut self.clipboard);
        let results = self.app_writes.take_answers();
        let delivered = answers.len() + results.len();
        if delivered == 0 {
            return 0;
        }
        let handle = WindowHandle {
            proxy: &self.proxy,
            pending_ops: &self.pending_ops,
            geometry: &self.geometry,
            app_tokens: &self.app_tokens,
            selections: self.clipboard.selection_support(),
        };
        for answer in answers {
            self.app.on_clipboard_read(
                answer.window,
                answer.token,
                answer.kind,
                answer.outcome,
                &handle,
            );
        }
        for result in results {
            self.app.on_clipboard_write(
                result.window,
                result.token,
                result.kind,
                result.result,
                &handle,
            );
        }
        delivered
    }

    /// Execute the `WindowOp`s queued so far.
    fn apply_pending_ops(&mut self, event_loop: &ActiveEventLoop) {
        let ops: Vec<WindowOp> = self.pending_ops.borrow_mut().drain(..).collect();
        for op in ops {
            match op {
                WindowOp::CreateWindow(config) => {
                    self.create_window_from_config(event_loop, &config);
                }
                WindowOp::CloseWindow(id) => {
                    self.close_window(id.0);
                    if self.windows.is_empty() {
                        event_loop.exit();
                    }
                }
                WindowOp::RequestClose(id) => {
                    // Same path as an OS close request: the app decides. Ops
                    // were drained above, so anything queued from here on
                    // waits for the next pass. `on_close_requested` takes no
                    // handle, so it cannot queue any itself.
                    let presence = WindowPresence::of(&self.windows, id.0);
                    if request_close_outcome(presence, || self.app.on_close_requested(id))
                        == RequestCloseOutcome::Close
                    {
                        self.close_window(id.0);
                        if self.windows.is_empty() {
                            event_loop.exit();
                        }
                    }
                }
                WindowOp::RequestRepaint(id) => {
                    if let Some(state) = self.windows.get_mut(&id.0) {
                        let now = Instant::now();
                        state.schedule.request_next_frame(now);
                        state.request_redraw(now);
                    }
                }
                WindowOp::RequestRepaintAfter(id, delay) => {
                    if let Some(state) = self.windows.get_mut(&id.0) {
                        // Same 16ms floor as every other repaint-scheduling
                        // path. This same-thread `WindowOp` path
                        // has no sub-16ms caller today, but flooring it keeps
                        // the "no scheduling path can drive the GUI past
                        // ~60fps" invariant true for every caller, present and
                        // future.
                        //
                        // An explicit deadline, not a next-frame request: an
                        // earlier frame (a 16ms follow-up, say) must not spend
                        // it, so it is kept until a frame runs at or after it.
                        state
                            .schedule
                            .request_at_or_after(Instant::now() + clamp_repaint_delay(delay));
                    }
                }
                WindowOp::SetTitle(id, title) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        state.window.set_title(&title);
                    }
                }
                WindowOp::RequestUserAttention(id, kind) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        state
                            .window
                            .request_user_attention(winit_user_attention(kind));
                    }
                }
                WindowOp::SetOptionAsAlt(id, value) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        apply_option_as_alt(&state.window, value);
                    }
                }
                WindowOp::SetVisible(id, visible) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        state.window.set_visible(visible);
                    }
                }
                WindowOp::SetMinimized(id, minimized) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        state.window.set_minimized(minimized);
                    }
                }
                WindowOp::FocusWindow(id) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        state.window.focus_window();
                    }
                }
                WindowOp::PlaceOnMonitor(id, placement) => {
                    if let Some(state) = self.windows.get(&id.0) {
                        place_window_on_monitor(event_loop, &state.window, placement);
                    }
                }
                WindowOp::SetClipboardText(kind, text) => {
                    self.clipboard.write_copies(vec![(kind, text)]);
                }
                WindowOp::RequestClipboardText(id, kind, token) => {
                    self.start_app_read(id, kind, &ReadRequest::Text, token);
                }
                WindowOp::RequestClipboardMimeList(id, kind, token) => {
                    self.start_app_read(id, kind, &ReadRequest::MimeList, token);
                }
                WindowOp::RequestClipboardMime(id, kind, mime, token) => {
                    self.start_app_read(id, kind, &ReadRequest::Mime(mime), token);
                }
                WindowOp::SetClipboardContent(id, kind, content, token) => {
                    self.app_writes
                        .write(&mut self.clipboard, id, kind, &content, token);
                }
            }
        }
    }

    /// Starts the clipboard read `what` for the application, to be answered
    /// under `token` for window `id`.
    fn start_app_read(
        &mut self,
        id: WindowId,
        kind: SelectionKind,
        what: &ReadRequest,
        token: ReadToken,
    ) {
        self.app_reads
            .request(&mut self.clipboard, id, kind, what, token);
    }

    /// Where a key event of `window` that [`is_blocked_key`] names goes.
    fn blocked_key_delivery(
        &mut self,
        window: winit::window::WindowId,
        event: &WindowEvent,
    ) -> KeyDelivery {
        let Self { app, windows, .. } = self;
        let Some(state) = windows.get_mut(&window) else {
            return KeyDelivery::Raw;
        };
        let Some(record) = KeyRecord::from_window_event(event) else {
            return KeyDelivery::Raw;
        };
        state
            .keypad_keystrokes
            .deliver(&record, state.egui.focused_widget(), || {
                app.keypad_key_use(WindowId(window), &state.egui.ctx)
            })
    }

    /// Starts a clipboard read for a terminal paste into `window`. The text is
    /// injected when the read completes, which can be before this returns
    /// (arboard) or on a later wake (another Wayland client has to send it).
    /// Returns how many pastes were delivered before returning.
    fn request_paste(&mut self, window: winit::window::WindowId) -> usize {
        self.pastes
            .request(&mut self.clipboard, &mut self.windows, window)
    }

    /// Starts a clipboard read for a paste into the text field `field` of
    /// `window`, which is dropped if `field` loses keyboard focus before the
    /// read completes. Returns how many pastes were delivered before
    /// returning.
    fn request_text_field_paste(
        &mut self,
        window: winit::window::WindowId,
        field: egui::Id,
    ) -> usize {
        self.pastes
            .request_text_field(&mut self.clipboard, &mut self.windows, window, field)
    }

    /// Starts a read of the PRIMARY selection for a middle-click paste into the
    /// text field `field` of `window`, at `pos` (egui points). Returns how many
    /// pastes were delivered before returning.
    fn request_middle_click_paste(
        &mut self,
        window: winit::window::WindowId,
        field: egui::Id,
        pos: egui::Pos2,
    ) -> usize {
        self.pastes
            .request_middle_click(&mut self.clipboard, &mut self.windows, window, field, pos)
    }

    /// Delivers the pastes whose clipboard reads have completed.
    fn serve_completed_pastes(&mut self) -> usize {
        self.pastes
            .serve_completed(&mut self.clipboard, &mut self.windows)
    }

    /// Update `ControlFlow` based on the nearest repaint deadline and the
    /// clipboard backend (see [`idle_control_flow`]).
    fn update_control_flow(&self, event_loop: &ActiveEventLoop) {
        // Before the first window there is no clipboard yet, and nothing for
        // the far deadline to serve.
        let backend = self.clipboard.backend().unwrap_or(BackendKind::Arboard);
        event_loop.set_control_flow(idle_control_flow(
            backend,
            self.earliest_deadline(),
            Instant::now(),
        ));
    }
}

impl<A: App> ApplicationHandler<UserEvent> for Handler<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        info!("Event loop resumed");
        if let Some(config) = self.initial_config.take() {
            self.create_window_from_config(event_loop, &config);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        winit_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        // Mouse-motion events arrive at 100+ Hz on macOS.  We pass them to
        // egui for pointer position tracking but only schedule a repaint if
        // egui actually wants one (e.g. menu hover highlight).  We skip the
        // full window_event path to avoid unnecessary work.
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        ) {
            // Where a middle press asked for PRIMARY to be pasted into the
            // focused text field; the read is started once `state`'s borrow of
            // the window map ends.
            let mut middle_click_paste_at = None;
            if let Some(state) = self.windows.get_mut(&winit_id) {
                let response = state.egui.on_window_event(&state.window, &event);
                // Whether THIS pointer event should schedule
                // a repaint. Defaults to egui-winit's own opinion (always
                // `true` for all five event kinds handled in this fast path
                // — see `should_schedule_cursor_moved`'s doc) and is
                // narrowed ONLY inside the `CursorMoved` arm below, the sole
                // event kind `App::pointer_motion_needs_repaint` gates
                // (`MouseInput`/`MouseWheel`/`CursorEntered`/`CursorLeft`
                // are discrete, rare, and stay unconditional — deliberate
                // scope limit).
                let mut schedule_repaint = response.repaint;
                match event {
                    WindowEvent::CursorMoved { position, .. } => {
                        let scale = state.window.scale_factor();
                        let logical_pos = physical_to_logical_pos(position, scale);
                        // `PointerMotionHistory::observe` unconditionally
                        // overwrites the recorded position with
                        // `logical_pos` (matching the old bare-field
                        // behavior exactly) and returns the
                        // `PointerMotionPositions` pair for THIS event, or
                        // `None` only when `logical_pos` itself is `None`
                        // (the position could not be converted — a
                        // non-finite/non-positive scale factor).
                        let positions = state.pointer_history.observe(logical_pos);

                        // The synchronous, PTY-agnostic motion
                        // hook. Deliberately unconditional and independent
                        // of the repaint-scheduling decision computed below
                        // — `App::on_pointer_moved` runs on every motion
                        // event regardless of what
                        // `App::pointer_motion_needs_repaint` answers for
                        // the same event, so an app can deliver an
                        // immediate PTY mouse-tracking report even on a
                        // frame the repaint gate suppresses. Skipped only
                        // when the position itself could not be converted,
                        // mirroring `app_says_needed`'s own conservative
                        // treatment of that case just below.
                        if let Some(pos) = logical_pos {
                            self.app.on_pointer_moved(
                                WindowId(winit_id),
                                PointerMotionEvent {
                                    pos,
                                    modifiers: state.egui.modifiers(),
                                },
                            );
                        }

                        // Decide (from `previous` as well as `current`) whether this
                        // pointer-motion event needs a repaint AT ALL.
                        // `positions.is_none()` (position could not be
                        // converted to logical points — a non-finite/
                        // non-positive scale factor) is conservative:
                        // treated as needed.
                        let app_says_needed = positions.is_none_or(|positions| {
                            self.app
                                .pointer_motion_needs_repaint(WindowId(winit_id), positions)
                        });
                        schedule_repaint = should_schedule_cursor_moved(
                            state.chrome_drag_pressed_count > 0,
                            state.pointer_motion_needed_last,
                            app_says_needed,
                        );

                        #[cfg(feature = "frame-profiling")]
                        if schedule_repaint {
                            state.egui.record_pointer_frame_scheduled();
                        } else {
                            state.egui.record_pointer_frame_suppressed();
                        }

                        state.pointer_motion_needed_last = app_says_needed;
                    }
                    WindowEvent::CursorLeft { .. } => {
                        // The pointer is gone — a stale position must not be
                        // used to wrongly classify a later event.
                        state.pointer_history.clear();
                        // Reset the edge-detect latch too —
                        // a stale "not needed" from before the pointer left
                        // must not suppress the first `CursorMoved` after it
                        // re-enters (at a possibly unrelated position).
                        state.pointer_motion_needed_last = true;
                        // Tell the app so
                        // it can reset any held-button/report-baseline
                        // state that can no longer be trusted once the
                        // pointer has left the window.
                        self.app.on_pointer_presence_lost(
                            WindowId(winit_id),
                            PointerPresenceLoss::LeftWindow,
                        );
                    }
                    WindowEvent::MouseInput {
                        state: btn_state,
                        button,
                        ..
                    } => {
                        let is_over_chrome = state
                            .pointer_history
                            .current()
                            .map(|pos| self.app.is_chrome_interactive_at(WindowId(winit_id), pos));
                        state.chrome_drag_pressed_count = update_chrome_drag_latch(
                            state.chrome_drag_pressed_count,
                            btn_state,
                            is_over_chrome,
                        );

                        // Synchronous, PTY-agnostic held-button
                        // observation. Button press/release PTY report
                        // emission itself stays exactly where it is today,
                        // in the frame-time `Event::PointerButton` path.
                        if let Some(event) =
                            pointer_button_event_for(button, btn_state, state.egui.modifiers())
                        {
                            self.app.on_pointer_button(WindowId(winit_id), event);
                        }

                        // egui-winit's clipboard is off, so it never turns a
                        // middle press into `Event::MiddleClickPaste`. With a
                        // text field focused (so a middle press elsewhere
                        // costs no read), a press does it here, from PRIMARY,
                        // bound to the field under the pointer: that is the
                        // one egui's text edit inserts into. The press itself
                        // has already reached egui.
                        //
                        // The egui lookups copy state (the pointer set, a
                        // text edit's undo history), so they are made only
                        // for a middle press, the one event that can start a
                        // read; `middle_click_read` skips every other event
                        // whatever they answer.
                        if button == winit::event::MouseButton::Middle
                            && btn_state == winit::event::ElementState::Pressed
                            && let MiddleClickRead::Start { field } = middle_click_read(
                                state.egui.focused_widget(),
                                state.egui.text_edit_under_pointer(),
                                self.clipboard.selection_support(),
                                button,
                                btn_state,
                            )
                            && let Some(pos) = state.pointer_history.current()
                        {
                            middle_click_paste_at = Some((pos, field));
                        }
                    }
                    WindowEvent::CursorEntered { .. } | WindowEvent::MouseWheel { .. } => {
                        // Nothing to do beyond the `on_window_event` call
                        // above and the `schedule_repaint` default
                        // (egui-winit's own `repaint: true` for both these
                        // events). Kept as an explicit arm (rather than
                        // folded into the wildcard below) because the
                        // fast-path `matches!` guard above restricts `event`
                        // to the five pointer variants, and the
                        // `unreachable!` wildcard requires every one of them
                        // handled by name.
                    }
                    _ => unreachable!(
                        "matches! guard above restricts event to the five pointer variants"
                    ),
                }

                // `InputSinceFrame::SuppressedPointerOnly` must mean "the
                // ONLY input since the last frame was pointer motion we
                // classified as needing no frame". So ANY event that
                // genuinely schedules — a click, a wheel tick, a pointer
                // enter/leave, or a `CursorMoved` the app said mattered —
                // records real input, and a suppressed motion arriving
                // afterwards can no longer downgrade it.
                //
                // Without this, a suppressed motion followed by a click
                // would leave the classification suppressed-only when the
                // click's own frame runs, and the `RedrawRequested` override
                // would then substitute the app's long delay for the
                // immediate follow-up frame the click legitimately needed.
                // Likewise a click followed by a suppressed motion must not
                // be reclassified as suppressed-only.
                if schedule_repaint {
                    state.input_since_frame.record_real_input();
                    state
                        .schedule
                        .request_next_frame(Instant::now() + MIN_REPAINT_INTERVAL);
                } else {
                    state.input_since_frame.record_suppressed_pointer();
                }
            }
            if let Some((pos, field)) = middle_click_paste_at {
                self.request_middle_click_paste(winit_id, field, pos);
            }
            self.update_control_flow(event_loop);
            return;
        }

        // Intercept paste shortcuts before egui-winit can consume them.
        //
        // egui-winit's clipboard is an in-memory stub, so its own paste
        // shortcut would swallow the key and paste nothing. Freminal reads the
        // clipboard itself (asynchronously, see `paste`) and injects the text
        // as an `Event::Paste` for the window the key was pressed in.
        //
        // The Paste key, macOS Cmd + V and Shift + Insert (Windows, or any
        // platform with a text field focused) are taken whole, unless the
        // application claims a terminal paste for a binding of its own. Such a
        // press, like a lone Ctrl + V (vim's visual-block mode, readline's
        // quoted-insert) or macOS Cmd + Shift + V in the terminal, is
        // forwarded as a key with egui-winit's clipboard shortcuts off for
        // that one event and nothing is pasted; in a text field all of these
        // are pastes.
        if let winit::event::WindowEvent::KeyboardInput {
            event:
                winit::event::KeyEvent {
                    ref logical_key,
                    physical_key,
                    state: key_state,
                    ..
                },
            is_synthetic,
            ..
        } = event
        {
            let action = self
                .windows
                .get(&winit_id)
                .map_or(PasteAction::Ignore, |state| {
                    let mods = state.egui.modifiers();
                    let action = paste_action(
                        ShortcutPlatform::HOST,
                        state.egui.focused_widget(),
                        logical_key,
                        physical_key,
                        mods,
                        key_state,
                    );
                    claim_terminal_paste(action, logical_key, physical_key, mods, |key, held| {
                        self.app.paste_key_use(WindowId(winit_id), key, held)
                    })
                });
            // egui-winit ignores a press winit synthesised at a focus change,
            // so it produces no key for a paste to accompany, and a text
            // field never pastes for one.
            let action = match action {
                PasteAction::ForwardAsKey | PasteAction::Paste(PasteTarget::TextField)
                    if is_synthetic =>
                {
                    PasteAction::Ignore
                }
                other => other,
            };

            match action {
                PasteAction::Ignore => {}
                PasteAction::Paste(target) => {
                    // Don't pass to egui-winit: its stub clipboard would
                    // produce an empty paste.
                    match target {
                        PasteTarget::Terminal => {
                            self.request_paste(winit_id);
                        }
                        PasteTarget::TextField => {
                            // The key was classified from the same focus
                            // state, so a field is expected. Without one there
                            // is nothing to bind the paste to, and an unbound
                            // paste could land in the wrong widget.
                            let field = self
                                .windows
                                .get(&winit_id)
                                .and_then(|state| state.egui.focused_text_edit());
                            if let Some(field) = field {
                                self.request_text_field_paste(winit_id, field);
                            } else {
                                debug!("text field paste dropped: no text field has focus");
                            }
                        }
                    }
                    self.update_control_flow(event_loop);
                    return;
                }
                PasteAction::ForwardAsKey => {
                    if let Some(state) = self.windows.get_mut(&winit_id) {
                        let response = state.egui.forward_paste_shortcut(&state.window, &event);
                        if let Some(record) = KeyRecord::from_window_event(&event) {
                            state.keypad_keystrokes.note_given_to_egui(&record);
                        }
                        // Real input scheduled a frame — see the pointer fast
                        // path for why this invalidates the suppression premise.
                        state.input_since_frame.record_real_input();
                        if response.repaint {
                            state.schedule.request_next_frame(Instant::now());
                        }
                        self.update_control_flow(event_loop);
                        return;
                    }
                }
            }
        }

        // Intercept the narrow set of physical keys the pinned egui cannot deliver
        // (keypad operators/digits, media, print/pause/menu)
        // BEFORE egui-winit sees them, and route them to
        // `App::on_raw_key_event` instead. Every other key falls through to
        // egui unchanged — this must stay narrow (see `is_blocked_key`) — and
        // so does a keypad key that something other than the terminal is to
        // be typed into.
        //
        // The app receives the key's record, built by the window's own key
        // recorder so the per-side modifier state is applied; it has no egui
        // events. No policy is decided here.
        if let winit::event::WindowEvent::KeyboardInput {
            event:
                winit::event::KeyEvent {
                    physical_key: winit::keyboard::PhysicalKey::Code(key_code),
                    ..
                },
            ..
        } = event
            && is_blocked_key(key_code)
            && self.blocked_key_delivery(winit_id, &event) == KeyDelivery::Raw
        {
            if let Some(state) = self.windows.get_mut(&winit_id) {
                if let Some(record) = state.egui.record_intercepted_key(&event) {
                    self.app
                        .on_raw_key_event(WindowId(winit_id), RawKeyEvent { record });
                }
                state.schedule.request_next_frame(Instant::now());
                // Real input scheduled a frame — see the pointer fast path for
                // why this invalidates the suppression premise.
                state.input_since_frame.record_real_input();
            }
            // Don't pass to egui-winit: it would drop the key or unify it with
            // its main-row twin.
            self.update_control_flow(event_loop);
            return;
        }

        // Pass to egui first
        let egui_consumed = if let Some(state) = self.windows.get_mut(&winit_id) {
            let response = state.egui.on_window_event(&state.window, &event);

            // Real input invalidates the suppression premise — see the
            // pointer fast path for why.
            //
            // `RedrawRequested` MUST be excluded: `egui-winit` reports
            // `repaint: true` unconditionally for it, and it is the event
            // that drives every frame, so treating it as "real input" here
            // would record real input every single frame, defeating the
            // `RedrawRequested` override entirely.
            if !matches!(event, WindowEvent::RedrawRequested) {
                state.input_since_frame.record_real_input();
            }

            if response.repaint {
                state.schedule.request_next_frame(Instant::now());
            }

            response.consumed
        } else {
            return;
        };

        match event {
            WindowEvent::CloseRequested => {
                let window_id = WindowId(winit_id);
                if self.app.on_close_requested(window_id) {
                    self.close_window(winit_id);
                    if self.windows.is_empty() {
                        event_loop.exit();
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                let focus = focus_state_from(focused);
                self.geometry
                    .borrow_mut()
                    .entry(WindowId(winit_id))
                    .or_default()
                    .focus = focus;
                if let Some(state) = self.windows.get(&winit_id) {
                    record_minimized(&self.geometry, &state.window);
                }
                if focus == WindowFocusState::Unfocused {
                    // Safety net: a chrome-border drag interrupted by
                    // focus loss (e.g. alt-tab mid-drag) must not leave the latch
                    // stuck non-zero, which would force every subsequent pointer
                    // event `Full` forever.
                    if let Some(state) = self.windows.get_mut(&winit_id) {
                        state.chrome_drag_pressed_count = 0;
                    }
                    // Same pointer-presence-loss
                    // notification as `CursorLeft` — losing focus means no
                    // further pointer/button events are guaranteed to arrive for
                    // this window until it regains focus, so any held-button
                    // state the app derived from earlier observations can no
                    // longer be trusted.
                    self.app.on_pointer_presence_lost(
                        WindowId(winit_id),
                        PointerPresenceLoss::FocusLost,
                    );
                }
            }
            WindowEvent::Occluded(_) => {
                // Occlusion is the moment a window is most likely to have just
                // been minimized or restored.
                if let Some(state) = self.windows.get(&winit_id) {
                    record_minimized(&self.geometry, &state.window);
                }
            }
            WindowEvent::Resized(size) => {
                let scale = self
                    .windows
                    .get(&winit_id)
                    .map_or(1.0, |s| s.window.scale_factor());
                if let Some(state) = self.windows.get_mut(&winit_id)
                    && let (Some(w), Some(h)) =
                        (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
                {
                    if let Err(e) = state.gl.make_current() {
                        error!("make_current failed during resize for {winit_id:?}: {e}");
                    } else {
                        state.gl.resize(w, h);
                    }
                    let now = Instant::now();
                    state.schedule.request_next_frame(now);
                    state.request_redraw(now);
                }
                // A resize can carry the window to another monitor.
                if let Some(state) = self.windows.get_mut(&winit_id) {
                    state
                        .egui
                        .refresh_monitor_size(&state.window, scale, RefreshCause::Geometry);
                    state.sync_pty_frame_interval();
                }
                // Track geometry in logical pixels (matches WindowConfig).
                let logical: winit::dpi::LogicalSize<f64> = size.to_logical(scale);
                let mut geom = self.geometry.borrow_mut();
                let entry = geom.entry(WindowId(winit_id)).or_default();
                entry.size = Some((
                    logical_dim_to_u32(logical.width),
                    logical_dim_to_u32(logical.height),
                ));
            }
            WindowEvent::Moved(pos) => {
                let scale = self
                    .windows
                    .get(&winit_id)
                    .map_or(1.0, |s| s.window.scale_factor());
                // Moving the window can change which monitor it is on.
                if let Some(state) = self.windows.get_mut(&winit_id) {
                    state
                        .egui
                        .refresh_monitor_size(&state.window, scale, RefreshCause::Geometry);
                    state.sync_pty_frame_interval();
                }
                let logical: winit::dpi::LogicalPosition<f64> = pos.to_logical(scale);
                let mut geom = self.geometry.borrow_mut();
                let entry = geom.entry(WindowId(winit_id)).or_default();
                entry.position = Some((
                    logical_coord_to_i32(logical.x),
                    logical_coord_to_i32(logical.y),
                ));
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                // Use the event's new factor: `window.scale_factor()` may not
                // have caught up on every platform when this is delivered.
                if let Some(state) = self.windows.get_mut(&winit_id) {
                    state.egui.refresh_monitor_size(
                        &state.window,
                        scale_factor,
                        RefreshCause::ScaleFactor,
                    );
                    state.sync_pty_frame_interval();
                }
            }
            WindowEvent::RedrawRequested => {
                // Split borrows by destructuring
                let Self {
                    app,
                    windows,
                    proxy,
                    pending_ops,
                    geometry,
                    clipboard,
                    pastes,
                    app_tokens,
                    ..
                } = self;
                let Some(state) = windows.get_mut(&winit_id) else {
                    return;
                };
                let window_id = WindowId(winit_id);
                let clear_color = app.clear_color(window_id);

                let handle = WindowHandle {
                    proxy,
                    pending_ops,
                    geometry,
                    app_tokens,
                    selections: clipboard.selection_support(),
                };

                // Ensure this window's GL context is current before rendering.
                if let Err(e) = state.gl.make_current() {
                    error!("make_current failed for {winit_id:?}: {e}");
                    return;
                }

                // A frame is running, so the redraw that was asked for was
                // not withheld. A failed `make_current` above is not a frame.
                state.frame_watchdog.frame_ran();
                // The frame starts here; the schedule paces PTY-requested
                // frames from this instant, not from when the frame ends.
                state.schedule.begin_frame(Instant::now());

                // Collect raw input, let app hook modify it, then run the frame.
                //
                // The key records are taken with the events they index and are
                // delivered to the app below, inside the first update pass:
                // egui hands only that pass the events, so only that pass may
                // receive the records.
                let taken = state.egui.take_egui_input(&state.window);
                // `take_egui_input` retries a debounced monitor refresh, which
                // can have changed the refresh rate.
                state.sync_pty_frame_interval();
                let mut raw_input = taken.raw_input;
                let mut key_records = taken.key_records;
                app.raw_input_hook(window_id, &mut raw_input);

                // Fetch the partial-present flag up front (immutable borrow of
                // `app`, released before the `ui_fn` mutable borrow) so the
                // windowing layer can publish the authoritative decision into
                // it mid-frame without a second `&mut app` borrow.
                let present_flag = app.present_partial_flag(window_id);

                let frame_output = state.egui.run_frame(
                    &state.window,
                    &state.gl,
                    clear_color,
                    raw_input,
                    present_flag.as_ref(),
                    |ctx, gl| {
                        key_records.deliver_once(|record| app.on_key_record(window_id, record));
                        app.update(window_id, ctx, gl, &handle);
                        FrameSignals {
                            frame_damage: app.take_frame_damage(window_id),
                            band_range: app.take_terminal_band_range(window_id),
                            terminal_requested_delay: app.take_terminal_requested_delay(window_id),
                        }
                    },
                );

                // Text egui copied this frame goes to the system clipboard.
                clipboard.write_copies(frame_output.copies);

                // Process egui viewport commands.
                let mut should_close = false;
                let mut paste_requested = false;
                for cmd in frame_output.commands {
                    process_viewport_command(
                        &state.window,
                        cmd,
                        &mut should_close,
                        &mut paste_requested,
                    );
                }

                // Honour `ViewportCommand::RequestPaste` (e.g. the terminal
                // right-click "Paste" menu entry). egui-winit does not action
                // this command itself in our custom integration — unlike
                // eframe, which we replaced — so we read the clipboard and
                // inject `Event::Paste` here, as the keyboard paste
                // interceptor does.
                //
                // An injected paste sits in egui's queue until the NEXT
                // frame, so that frame must run: `follow_up` tells the
                // schedule to request it after this frame's own scheduling. A
                // read that completes later schedules its own frame.
                let follow_up =
                    if paste_requested && pastes.request(clipboard, windows, winit_id) > 0 {
                        FrameFollowUp::InjectedInput
                    } else {
                        FrameFollowUp::None
                    };

                let Some(state) = windows.get_mut(&winit_id) else {
                    self.update_control_flow(event_loop);
                    return;
                };

                // Honour egui's repaint_delay but clamp to the shared
                // MIN_REPAINT_INTERVAL floor to prevent unbounded rendering
                // from zero-delay requests (hover state, tooltip updates).
                // This ensures layout-settling frames still fire while keeping
                // idle CPU near zero.
                // egui re-arms the frame schedule from inside
                // the frame. `InputState::wants_repaint_after` returns
                // `Duration::ZERO` whenever `!events.is_empty()`, and the
                // pointer events we deliberately suppressed are still in that
                // queue (they must be — egui's pointer state has to stay
                // fresh). So egui asks for an immediate repaint, we floor it
                // to 16ms, and the loop sustains ~60fps even though every one
                // of those events was classified as needing no frame.
                //
                // When the ONLY thing that happened since the last frame was
                // suppressed pointer motion, substitute the app's own
                // requested delay (e.g. the 500ms cursor blink) for egui's
                // zero. This overrides egui's judgement, but on OUR evidence
                // (we classified the events) rather than by pattern-matching
                // egui internals.
                // NOTE for future refactors: this `take` deliberately sits
                // AFTER the `make_current` and window-lookup early-returns
                // above. If we bail before this point the classification is
                // simply left in place for the next successful pass, which is
                // correct — do not move it earlier without re-checking that.
                let input_since_frame = state.input_since_frame.take();
                let effective_delay = effective_repaint_delay(
                    input_since_frame,
                    frame_output.repaint_delay,
                    frame_output.app_requested_delay,
                );

                // This frame satisfied every next-frame request and every
                // explicit deadline at or before now; explicit deadlines still
                // in the future survive it. The effective delay replaces the
                // cleared next-frame request, and an injected paste is
                // scheduled after that so the replacement cannot erase it.
                state
                    .schedule
                    .finish_frame(Instant::now(), effective_delay, follow_up);
                match follow_up {
                    FrameFollowUp::None => {}
                    // The injected paste is input the next frame consumes, so
                    // it counts as real input for that frame.
                    FrameFollowUp::InjectedInput => state.input_since_frame.record_real_input(),
                }

                // Process any ops queued during update.
                self.process_pending_ops(event_loop);

                if should_close {
                    // Route through `on_close_requested` so the app can run
                    // its normal shutdown/save logic.  `ViewportCommand::Close`
                    // (e.g. from a PTY exit triggering a last-pane close) used
                    // to bypass this hook, which meant `auto_save_session`
                    // and other cleanup never ran when the terminal exited
                    // itself.
                    let window_id = WindowId(winit_id);
                    if self.app.on_close_requested(window_id) {
                        self.close_window(winit_id);
                        if self.windows.is_empty() {
                            event_loop.exit();
                        }
                    }
                }
            }
            _ => {
                if !egui_consumed {
                    // App could handle other events here in the future
                }
            }
        }

        self.update_control_flow(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::RequestRepaint(id) => {
                if let Some(state) = self.windows.get_mut(&id.0) {
                    // Schedule rather than calling request_redraw() directly,
                    // throttled to the shared MIN_REPAINT_INTERVAL floor (same
                    // as window_event / RequestRepaintAfter) to prevent
                    // unbounded rendering.
                    state
                        .schedule
                        .request_next_frame(Instant::now() + MIN_REPAINT_INTERVAL);
                }
            }
            UserEvent::RequestRepaintAfter(id, delay) => {
                if let Some(state) = self.windows.get_mut(&id.0) {
                    // The schedule floors the caller-supplied delay to this
                    // window's PTY frame interval, one refresh period of its
                    // monitor, so `Duration::ZERO` means "the next frame". The
                    // other repaint paths (the in-frame
                    // `frame_output.repaint_delay`, `RequestRepaint`, the
                    // same-thread `WindowOp`) still floor at
                    // `MIN_REPAINT_INTERVAL`. Without a floor, a cross-thread
                    // caller (the PTY consumer thread's `post_event`) could
                    // request a wake that `min`s below any deadline already
                    // scheduled and drive the GUI faster than the display can
                    // show, so the floor applies to every caller of this path,
                    // not just the one we know about today.
                    //
                    // The delay is measured from the start of the last frame,
                    // not from now, so frames still begin at least a delay
                    // apart; but a request never runs sooner than a short
                    // coalescing window from now, so the rest of a chunked
                    // update that arrives just after it is drawn by the same
                    // frame instead of a second one. See
                    // `RepaintSchedule::request_throttled_frame`.
                    //
                    // This is a throttled "soonest frame" wake, so any frame
                    // that runs satisfies it (a next-frame request), unlike
                    // `WindowOp::RequestRepaintAfter`'s at-or-after deadline.
                    // The deadline is always in the future and cannot spin the
                    // loop: `take_due` spends it when it fires, even if the
                    // platform withholds the frame, and only another request
                    // can schedule more.
                    state
                        .schedule
                        .request_throttled_frame(Instant::now(), delay);
                }
            }
            UserEvent::ClipboardReadReady => {
                let held = self.clipboard.pump();
                let delivered = self.serve_completed_pastes();
                debug!(held, delivered, "clipboard woke the event loop");
                // The application's answers, and what its callbacks queue.
                self.process_pending_ops(event_loop);
            }
        }

        // Ensure the event loop wakes at the earliest deadline so timer-based
        // repaints actually fire.  Without this, the loop may stay in `Wait`
        // indefinitely on platforms where `about_to_wait` is not called after
        // `user_event` (observed on macOS).
        self.update_control_flow(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // The Wayland guest's own queue is drained here: a request from another
        // client reaches only that queue, and this is the one place every wake
        // passes through.
        self.clipboard.dispatch();

        // Check if any windows need repaint based on timers.
        // Clear the due deadlines immediately so spurious wake-ups between
        // now and the actual `RedrawRequested` delivery don't re-fire
        // `request_redraw()` on every pass through `about_to_wait`.
        let now = Instant::now();
        let ids: Vec<winit::window::WindowId> = self.windows.keys().copied().collect();
        for winit_id in &ids {
            if let Some(state) = self.windows.get_mut(winit_id)
                && state.schedule.take_due(now)
            {
                state.request_redraw(now);
            }
        }

        // A window whose requested redraw has gone unanswered past the
        // watchdog deadline is being withheld frames (see `FrameWatchdog`).
        // Tell the app so it can do the work that must not wait for a frame.
        let expired = take_expired_windows(
            self.windows
                .iter_mut()
                .map(|(id, state)| (*id, &mut state.frame_watchdog)),
            now,
        );
        let mut hook_ran = false;
        for winit_id in &expired {
            // Split borrows by destructuring, as the `RedrawRequested` arm does.
            let Self {
                app,
                windows,
                proxy,
                pending_ops,
                geometry,
                clipboard,
                app_tokens,
                ..
            } = self;
            let Some(state) = windows.get(winit_id) else {
                continue;
            };
            // The one consumer of the minimized state outside a frame is the
            // hook below, so this is where it must be fresh: sampling it on
            // every resize event instead would cost a platform round trip per
            // event of a drag.
            record_minimized(geometry, &state.window);
            let handle = WindowHandle {
                proxy,
                pending_ops,
                geometry,
                app_tokens,
                selections: clipboard.selection_support(),
            };
            app.on_frame_withheld(WindowId(*winit_id), &handle);
            hook_ran = true;
        }
        if hook_ran {
            self.process_pending_ops(event_loop);
        }

        self.update_control_flow(event_loop);
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        shut_down(&mut self.app, &mut self.clipboard, &mut self.windows);
    }
}

/// What `exiting` does, apart from the event loop it is called with.
///
/// The clipboard goes first, before any window and before winit drops the event
/// loop: `run_app` disconnects the Wayland display when the loop is dropped, which
/// happens before the handler is, and the guest clipboard must be gone by then.
/// The event loop is shutting down irreversibly, so any window still in the map
/// (e.g. when `exit()` was called without routing every window through
/// `close_window`) has its egui-glow painter torn down so it does not leak or warn
/// on drop. The app is told last ([`App::on_exiting`]), once its per-window state
/// is gone.
fn shut_down<A: App>(
    app: &mut A,
    clipboard: &mut ClipboardHost,
    windows: &mut HashMap<winit::window::WindowId, WindowState>,
) {
    clipboard.release();
    let ids: Vec<winit::window::WindowId> = windows.keys().copied().collect();
    for winit_id in ids {
        if let Some(state) = windows.get_mut(&winit_id) {
            state.destroy_egui(|gl, ctx| {
                app.on_window_destroying(WindowId(winit_id), gl, ctx);
            });
        }
    }
    windows.clear();
    debug!("Event loop exiting; all painters destroyed");
    app.on_exiting();
}

/// Side-effect flags a viewport command raises that the caller must action
/// after the per-frame command loop completes (rather than inline, because
/// each needs `&mut` access to state the command loop has borrowed).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ViewportCommandFlags {
    /// The window should be closed (via `on_close_requested`).
    should_close: bool,
    /// A clipboard paste was requested (e.g. the right-click "Paste" menu).
    paste_requested: bool,
}

/// Classify a viewport command into the deferred side-effect flags it raises.
///
/// Pure and window-free so it is unit-testable without a live event loop. The
/// window-affecting commands (title, size, focus, …) return the default
/// (no flags) and are actioned by [`process_viewport_command`].
const fn viewport_command_flags(cmd: &egui::ViewportCommand) -> ViewportCommandFlags {
    match cmd {
        egui::ViewportCommand::Close => ViewportCommandFlags {
            should_close: true,
            paste_requested: false,
        },
        egui::ViewportCommand::RequestPaste => ViewportCommandFlags {
            should_close: false,
            paste_requested: true,
        },
        _ => ViewportCommandFlags {
            should_close: false,
            paste_requested: false,
        },
    }
}

/// Process a single egui `ViewportCommand` by mapping it to the corresponding
/// winit `Window` API call.
///
/// Commands that require closing the window set `*should_close = true`; the
/// caller is responsible for actually closing the window after the frame
/// completes (to avoid mutating the window map during iteration).
///
/// `ViewportCommand::RequestPaste` sets `*paste_requested = true` instead of
/// being handled inline: starting the paste (`PendingPastes::request`) needs
/// `&mut` access to the window map and the clipboard, and this function holds
/// only the one window. The caller starts the paste after the command loop
/// completes.
fn process_viewport_command(
    window: &Window,
    cmd: egui::ViewportCommand,
    should_close: &mut bool,
    paste_requested: &mut bool,
) {
    let flags = viewport_command_flags(&cmd);
    *should_close |= flags.should_close;
    *paste_requested |= flags.paste_requested;

    match cmd {
        // No-op inline:
        // - `Close` / `RequestPaste` are deferred via `viewport_command_flags`
        //   above and actioned by the caller after the command loop.
        // - `CancelClose`: close is synchronous via `on_close_requested`, so
        //   there is no queued deferred close to cancel.
        egui::ViewportCommand::Close
        | egui::ViewportCommand::RequestPaste
        | egui::ViewportCommand::CancelClose => {}
        egui::ViewportCommand::Title(title) => {
            window.set_title(&title);
        }
        egui::ViewportCommand::Minimized(minimized) => {
            window.set_minimized(minimized);
        }
        egui::ViewportCommand::Maximized(maximized) => {
            window.set_maximized(maximized);
        }
        egui::ViewportCommand::Fullscreen(fullscreen) => {
            if fullscreen {
                window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
            } else {
                window.set_fullscreen(None);
            }
        }
        egui::ViewportCommand::InnerSize(size) => {
            let _ = window.request_inner_size(winit::dpi::LogicalSize::new(size.x, size.y));
        }
        egui::ViewportCommand::OuterPosition(pos) => {
            window.set_outer_position(winit::dpi::LogicalPosition::new(pos.x, pos.y));
        }
        egui::ViewportCommand::Visible(visible) => {
            window.set_visible(visible);
        }
        egui::ViewportCommand::RequestUserAttention(kind) => {
            let winit_kind = match kind {
                egui::UserAttentionType::Informational => {
                    Some(winit::window::UserAttentionType::Informational)
                }
                egui::UserAttentionType::Critical => {
                    Some(winit::window::UserAttentionType::Critical)
                }
                egui::UserAttentionType::Reset => None,
            };
            window.request_user_attention(winit_kind);
        }
        egui::ViewportCommand::Focus => {
            window.focus_window();
        }
        // Commands we don't handle yet — log and ignore.
        _ => {
            tracing::trace!("Unhandled viewport command: {cmd:?}");
        }
    }
}

/// Entry point — replaces the old `eframe::run_native()` call.
///
/// Creates the event loop, opens the initial window with the given config,
/// and runs the application until all windows are closed.
///
/// # Errors
///
/// Returns [`Error::EventLoopCreation`] if the winit event loop fails to
/// initialise or exits with an error.
#[allow(clippy::too_many_lines)]
pub fn run(config: WindowConfig, app: impl App + 'static) -> Result<(), Error> {
    let event_loop = EventLoop::with_user_event()
        .build()
        .map_err(|e| Error::EventLoopCreation(format!("{e}")))?;

    let proxy = event_loop.create_proxy();

    let mut handler = Handler {
        app,
        initial_config: Some(config),
        windows: HashMap::new(),
        proxy,
        clipboard: ClipboardHost::new(),
        pastes: PendingPastes::default(),
        app_reads: AppReads::default(),
        app_writes: AppWrites::default(),
        app_tokens: AppTokens::default(),
        pending_ops: RefCell::new(Vec::new()),
        geometry: RefCell::new(HashMap::new()),
    };

    event_loop
        .run_app(&mut handler)
        .map_err(|e| Error::EventLoopCreation(format!("event loop exited with error: {e}")))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AnswerRound, AnswerRoundsEnd, App, MAX_ANSWER_ROUNDS, PointerMotionHistory,
        RequestCloseOutcome, SUPPRESSED_POINTER_FALLBACK_DELAY, ViewportCommandFlags, WindowId,
        WindowPresence, earlier_of, effective_repaint_delay, focus_state_from, is_blocked_key,
        logical_coord_to_i32, logical_dim_to_u32, minimized_state_from, physical_to_logical_pos,
        pointer_button_event_for, request_close_outcome, run_answer_rounds,
        should_schedule_cursor_moved, take_expired_windows, update_chrome_drag_latch,
        viewport_command_flags, winit_user_attention,
    };
    use crate::frame_watchdog::{FRAME_WITHHELD_AFTER, FrameWatchdog};
    use crate::input_since_frame::InputSinceFrame;
    use crate::tests::DummyApp;
    use crate::{
        PointerButton, PointerButtonAction, PointerButtonEvent, PointerMotionEvent,
        PointerMotionPositions,
    };
    use crate::{UserAttention, WindowFocusState, WindowMinimizedState};
    use std::collections::HashMap;
    use winit::keyboard::KeyCode;

    #[test]
    fn answer_rounds_that_settle_leave_nothing_over() {
        let mut rounds = 0;
        let end = run_answer_rounds(|| {
            rounds += 1;
            if rounds < 3 {
                AnswerRound::Applied
            } else {
                AnswerRound::Settled
            }
        });
        assert_eq!(end, AnswerRoundsEnd::Settled);
        assert_eq!(rounds, 3);
    }

    #[test]
    fn answer_rounds_that_never_settle_stop_at_the_bound_and_say_so() {
        // The caller wakes the loop on this result: without it the answer
        // queued by the last round would wait for an unrelated event.
        let mut rounds = 0;
        let end = run_answer_rounds(|| {
            rounds += 1;
            AnswerRound::Applied
        });
        assert_eq!(end, AnswerRoundsEnd::OutOfRounds);
        assert_eq!(rounds, MAX_ANSWER_ROUNDS);
    }

    #[test]
    fn answer_rounds_that_settle_on_the_last_round_leave_nothing_over() {
        let mut rounds = 0;
        let end = run_answer_rounds(|| {
            rounds += 1;
            if rounds == MAX_ANSWER_ROUNDS {
                AnswerRound::Settled
            } else {
                AnswerRound::Applied
            }
        });
        assert_eq!(end, AnswerRoundsEnd::Settled);
    }

    #[test]
    fn earlier_of_picks_the_earlier_and_ignores_none() {
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_millis(5);
        assert_eq!(earlier_of(Some(now), Some(later)), Some(now));
        assert_eq!(earlier_of(Some(later), Some(now)), Some(now));
        assert_eq!(earlier_of(Some(later), None), Some(later));
        assert_eq!(earlier_of(None, Some(now)), Some(now));
        assert_eq!(earlier_of(None, None), None);
    }

    #[test]
    fn watchdog_deadline_is_the_wake_when_no_repaint_is_scheduled() {
        // A window with nothing scheduled must still wake for its watchdog,
        // or `ControlFlow::Wait` would sleep through a withheld frame.
        let now = std::time::Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        assert_eq!(
            earlier_of(None, watchdog.deadline()),
            Some(now + FRAME_WITHHELD_AFTER)
        );
    }

    #[test]
    fn watchdog_deadline_yields_to_an_earlier_scheduled_repaint() {
        let now = std::time::Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        let scheduled = now + std::time::Duration::from_millis(16);
        assert_eq!(
            earlier_of(Some(scheduled), watchdog.deadline()),
            Some(scheduled)
        );
    }

    fn winit_window(n: u64) -> winit::window::WindowId {
        winit::window::WindowId::from(n)
    }

    #[test]
    fn a_close_request_for_an_open_window_closes_it_when_the_app_agrees() {
        // `DummyApp` agrees to every close.
        let mut app = DummyApp::default();
        let id = WindowId(winit_window(1));

        let outcome = request_close_outcome(WindowPresence::Open, || app.on_close_requested(id));

        assert_eq!(outcome, RequestCloseOutcome::Close);
    }

    #[test]
    fn a_close_request_the_app_vetoes_keeps_the_window() {
        let outcome = request_close_outcome(WindowPresence::Open, || false);

        assert_eq!(outcome, RequestCloseOutcome::Keep);
    }

    #[test]
    fn a_close_request_for_a_window_already_closed_does_not_ask_the_app() {
        let mut asked = false;

        let outcome = request_close_outcome(WindowPresence::Gone, || {
            asked = true;
            true
        });

        assert_eq!(outcome, RequestCloseOutcome::AlreadyClosed);
        assert!(!asked, "the app is not asked about a window that is gone");
    }

    #[test]
    fn window_presence_follows_the_map() {
        let mut windows: HashMap<winit::window::WindowId, &str> = HashMap::new();
        windows.insert(winit_window(1), "open");

        assert_eq!(
            WindowPresence::of(&windows, winit_window(1)),
            WindowPresence::Open
        );
        assert_eq!(
            WindowPresence::of(&windows, winit_window(2)),
            WindowPresence::Gone
        );
    }

    #[test]
    fn only_windows_past_their_deadline_are_reported_withheld() {
        let now = std::time::Instant::now();
        let mut expired = FrameWatchdog::default();
        expired.arm(now);
        let mut pending = FrameWatchdog::default();
        pending.arm(now + FRAME_WITHHELD_AFTER);
        let mut disarmed = FrameWatchdog::default();
        let at = now + FRAME_WITHHELD_AFTER;

        let reported = take_expired_windows(
            [
                (winit_window(1), &mut expired),
                (winit_window(2), &mut pending),
                (winit_window(3), &mut disarmed),
            ],
            at,
        );

        assert_eq!(
            reported,
            [winit_window(1)],
            "window 2 was armed later and window 3 has no request outstanding"
        );
    }

    #[test]
    fn a_withheld_window_is_reported_once_until_it_is_armed_again() {
        let now = std::time::Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        let at = now + FRAME_WITHHELD_AFTER;

        let first = take_expired_windows([(winit_window(1), &mut watchdog)], at);
        let second = take_expired_windows([(winit_window(1), &mut watchdog)], at);
        watchdog.arm(at);
        let rearmed = take_expired_windows(
            [(winit_window(1), &mut watchdog)],
            at + FRAME_WITHHELD_AFTER,
        );

        assert_eq!(first, [winit_window(1)]);
        assert_eq!(second, [], "the expiry disarmed it");
        assert_eq!(rearmed, [winit_window(1)], "a new request arms it again");
    }

    #[test]
    fn user_attention_maps_onto_winit_and_reset_cancels() {
        assert_eq!(
            winit_user_attention(UserAttention::Informational),
            Some(winit::window::UserAttentionType::Informational)
        );
        assert_eq!(
            winit_user_attention(UserAttention::Critical),
            Some(winit::window::UserAttentionType::Critical)
        );
        assert_eq!(winit_user_attention(UserAttention::Reset), None);
    }

    #[test]
    fn focus_event_maps_to_named_focus_state() {
        assert_eq!(focus_state_from(true), WindowFocusState::Focused);
        assert_eq!(focus_state_from(false), WindowFocusState::Unfocused);
    }

    #[test]
    fn minimized_sample_maps_unknown_platform_answer_to_unknown() {
        assert_eq!(
            minimized_state_from(Some(true)),
            WindowMinimizedState::Minimized
        );
        assert_eq!(
            minimized_state_from(Some(false)),
            WindowMinimizedState::NotMinimized
        );
        assert_eq!(minimized_state_from(None), WindowMinimizedState::Unknown);
    }

    #[test]
    fn window_geometry_defaults_to_unknown_focus_and_minimized() {
        let geometry = crate::WindowGeometry::default();
        assert_eq!(geometry.focus, WindowFocusState::Unknown);
        assert_eq!(geometry.minimized, WindowMinimizedState::Unknown);
    }

    #[test]
    fn request_paste_command_sets_only_paste_flag() {
        // Regression: the terminal right-click
        // "Paste" menu sends `ViewportCommand::RequestPaste`. Before the fix
        // this command fell through to the catch-all log-and-ignore arm, so
        // right-click paste silently did nothing.
        assert_eq!(
            viewport_command_flags(&egui::ViewportCommand::RequestPaste),
            ViewportCommandFlags {
                should_close: false,
                paste_requested: true,
            }
        );
    }

    #[test]
    fn close_command_sets_only_close_flag() {
        assert_eq!(
            viewport_command_flags(&egui::ViewportCommand::Close),
            ViewportCommandFlags {
                should_close: true,
                paste_requested: false,
            }
        );
    }

    #[test]
    fn window_affecting_commands_raise_no_flags() {
        // Title / focus / etc. are actioned inline against the winit window
        // and must not set the deferred flags.
        assert_eq!(
            viewport_command_flags(&egui::ViewportCommand::Title("x".to_owned())),
            ViewportCommandFlags::default()
        );
        assert_eq!(
            viewport_command_flags(&egui::ViewportCommand::Focus),
            ViewportCommandFlags::default()
        );
        assert_eq!(
            viewport_command_flags(&egui::ViewportCommand::CancelClose),
            ViewportCommandFlags::default()
        );
    }

    #[test]
    fn logical_dim_to_u32_clamps_non_positive_and_non_finite() {
        assert_eq!(logical_dim_to_u32(0.0), 0);
        assert_eq!(logical_dim_to_u32(-1.0), 0);
        assert_eq!(logical_dim_to_u32(f64::NAN), 0);
        assert_eq!(logical_dim_to_u32(f64::NEG_INFINITY), 0);
    }

    #[test]
    fn logical_dim_to_u32_ceils_positive_subpixel_to_one() {
        // Regression: `round()` maps 0.25 to 0, which would persist a
        // zero-size window.  `ceil()` guarantees any strictly positive
        // dimension becomes at least 1.
        assert_eq!(logical_dim_to_u32(0.25), 1);
        assert_eq!(logical_dim_to_u32(0.5), 1);
        assert_eq!(logical_dim_to_u32(0.99), 1);
        assert_eq!(logical_dim_to_u32(1.0), 1);
        assert_eq!(logical_dim_to_u32(1.01), 2);
        assert_eq!(logical_dim_to_u32(1280.0), 1280);
    }

    #[test]
    fn logical_dim_to_u32_saturates_on_overflow() {
        assert_eq!(logical_dim_to_u32(f64::INFINITY), 0);
        // A value well beyond u32::MAX saturates rather than panicking.
        assert_eq!(logical_dim_to_u32(1.0e20), u32::MAX);
    }

    #[test]
    fn logical_coord_to_i32_handles_edge_cases() {
        assert_eq!(logical_coord_to_i32(0.0), 0);
        assert_eq!(logical_coord_to_i32(f64::NAN), 0);
        assert_eq!(logical_coord_to_i32(100.4), 100);
        assert_eq!(logical_coord_to_i32(-100.4), -100);
        assert_eq!(logical_coord_to_i32(1.0e20), i32::MAX);
        assert_eq!(logical_coord_to_i32(-1.0e20), i32::MIN);
    }

    #[test]
    fn is_blocked_key_covers_the_egui_blocked_set() {
        // A representative key from each blocked group.
        assert!(is_blocked_key(KeyCode::PrintScreen));
        assert!(is_blocked_key(KeyCode::Pause));
        assert!(is_blocked_key(KeyCode::ContextMenu));
        assert!(is_blocked_key(KeyCode::NumpadEnter));
        assert!(is_blocked_key(KeyCode::NumpadDivide));
        assert!(is_blocked_key(KeyCode::NumpadMultiply));
        assert!(is_blocked_key(KeyCode::NumpadSubtract));
        assert!(is_blocked_key(KeyCode::NumpadAdd));
        assert!(is_blocked_key(KeyCode::NumpadEqual));
        assert!(is_blocked_key(KeyCode::NumpadComma));
        assert!(is_blocked_key(KeyCode::NumpadDecimal));
        assert!(is_blocked_key(KeyCode::NumpadStar));
        assert!(is_blocked_key(KeyCode::Numpad0));
        assert!(is_blocked_key(KeyCode::Numpad9));
        assert!(is_blocked_key(KeyCode::MediaPlayPause));
        assert!(is_blocked_key(KeyCode::MediaStop));
        assert!(is_blocked_key(KeyCode::MediaTrackNext));
        assert!(is_blocked_key(KeyCode::MediaTrackPrevious));
        assert!(is_blocked_key(KeyCode::AudioVolumeUp));
        assert!(is_blocked_key(KeyCode::AudioVolumeDown));
        assert!(is_blocked_key(KeyCode::AudioVolumeMute));
    }

    #[test]
    fn is_blocked_key_does_not_intercept_normal_keys() {
        // egui delivers these keys today; the intercept must stay narrow
        // and never swallow them. CapsLock/NumLock/ScrollLock are no longer
        // intercepted — they fall through to
        // egui like any other normal-ish key (accepted gap: egui drops them).
        assert!(!is_blocked_key(KeyCode::CapsLock));
        assert!(!is_blocked_key(KeyCode::ScrollLock));
        assert!(!is_blocked_key(KeyCode::NumLock));
        assert!(!is_blocked_key(KeyCode::KeyA));
        assert!(!is_blocked_key(KeyCode::Digit1));
        assert!(!is_blocked_key(KeyCode::Enter));
        assert!(!is_blocked_key(KeyCode::ArrowUp));
        assert!(!is_blocked_key(KeyCode::ArrowDown));
        assert!(!is_blocked_key(KeyCode::ArrowLeft));
        assert!(!is_blocked_key(KeyCode::ArrowRight));
        assert!(!is_blocked_key(KeyCode::Space));
        assert!(!is_blocked_key(KeyCode::Escape));
        assert!(!is_blocked_key(KeyCode::AltRight));
    }

    #[test]
    fn update_chrome_drag_latch_press_over_chrome_increments() {
        assert_eq!(
            update_chrome_drag_latch(0, winit::event::ElementState::Pressed, Some(true)),
            1
        );
    }

    #[test]
    fn update_chrome_drag_latch_press_off_chrome_is_unchanged() {
        assert_eq!(
            update_chrome_drag_latch(0, winit::event::ElementState::Pressed, Some(false)),
            0
        );
    }

    #[test]
    fn update_chrome_drag_latch_press_unknown_position_is_conservative_increment() {
        assert_eq!(
            update_chrome_drag_latch(0, winit::event::ElementState::Pressed, None),
            1
        );
    }

    #[test]
    fn update_chrome_drag_latch_release_decrements() {
        assert_eq!(
            update_chrome_drag_latch(1, winit::event::ElementState::Released, Some(true)),
            0
        );
    }

    #[test]
    fn update_chrome_drag_latch_release_at_zero_saturates() {
        assert_eq!(
            update_chrome_drag_latch(0, winit::event::ElementState::Released, Some(true)),
            0
        );
    }

    // ── `should_schedule_cursor_moved` ───────────────────────────────────

    #[test]
    fn should_schedule_cursor_moved_latched_forces_true_regardless_of_app_opinion() {
        // A chrome-border drag in progress must keep repainting even if the
        // app says this position no longer needs one, and even if the
        // previous event also said "not needed".
        assert!(should_schedule_cursor_moved(true, false, false));
        assert!(should_schedule_cursor_moved(true, true, true));
    }

    #[test]
    fn should_schedule_cursor_moved_steady_needed_schedules() {
        // Both this event and the last agree a repaint is needed (e.g.
        // hovering over chrome, or an active selection drag) -> schedule.
        assert!(should_schedule_cursor_moved(false, true, true));
    }

    #[test]
    fn should_schedule_cursor_moved_steady_not_needed_suppresses() {
        // Two consecutive "not needed" events (steady motion over static
        // terminal content) -> suppress. This is the headline case.
        assert!(!should_schedule_cursor_moved(false, false, false));
    }

    #[test]
    fn should_schedule_cursor_moved_needed_to_not_needed_transition_still_schedules_once() {
        // Edge detect: the LAST event needed a repaint, THIS event does not
        // (e.g. the pointer just left a hover-sensitive region) -> this
        // transition frame still schedules, so stale chrome (a hover tint)
        // is repainted one final time before suppression begins.
        assert!(should_schedule_cursor_moved(false, true, false));
    }

    #[test]
    fn should_schedule_cursor_moved_not_needed_to_needed_transition_schedules() {
        // The reverse transition schedules via `current_needed` alone.
        assert!(should_schedule_cursor_moved(false, false, true));
    }

    // ── `PointerMotionHistory` ───────────────────────────────────────────

    #[test]
    fn pointer_motion_history_starts_with_no_position() {
        let history = PointerMotionHistory::default();
        assert_eq!(history.current(), None);
    }

    #[test]
    fn pointer_motion_history_first_motion_has_no_previous() {
        // The very first `CursorMoved` a window observes: `last` was still
        // `None` when captured, so `previous` is `None` even though a real
        // `current` position exists.
        let mut history = PointerMotionHistory::default();
        let current = egui::Pos2::new(10.0, 20.0);
        let positions = history
            .observe(Some(current))
            .expect("Some(pos) in must yield Some(positions) out");
        assert_eq!(positions.previous, None);
        assert_eq!(positions.current, current);
        assert_eq!(history.current(), Some(current));
    }

    #[test]
    fn pointer_motion_history_second_motion_carries_the_prior_position() {
        // A subsequent motion: `previous` is exactly the position recorded
        // by the FIRST `observe` call, NOT a copy of this call's `current`.
        let mut history = PointerMotionHistory::default();
        let previous = egui::Pos2::new(10.0, 20.0);
        let current = egui::Pos2::new(11.0, 20.0);
        history.observe(Some(previous));
        let positions = history
            .observe(Some(current))
            .expect("Some(pos) in must yield Some(positions) out");
        assert_eq!(positions.previous, Some(previous));
        assert_eq!(positions.current, current);
        assert_ne!(
            positions.previous,
            Some(positions.current),
            "previous must not silently become a copy of current"
        );
        assert_eq!(history.current(), Some(current));
    }

    #[test]
    fn pointer_motion_history_clear_makes_the_next_observe_behave_like_first_motion() {
        // `WindowEvent::CursorLeft` calls `clear()` (event_loop.rs's
        // `CursorLeft` arm). The next `observe` after that is therefore
        // built with `previous = None` exactly as it would be for a
        // brand-new window, even though this window has seen motion before.
        let mut history = PointerMotionHistory::default();
        history.observe(Some(egui::Pos2::new(1.0, 1.0)));
        history.clear();
        assert_eq!(history.current(), None);

        let current = egui::Pos2::new(5.0, 5.0);
        let positions = history
            .observe(Some(current))
            .expect("Some(pos) in must yield Some(positions) out");
        assert_eq!(positions.previous, None);
        assert_eq!(positions.current, current);
    }

    #[test]
    fn pointer_motion_history_observe_none_returns_none_and_discards_the_prior_position() {
        // A conversion failure (`physical_to_logical_pos` returning `None`
        // for a non-finite/non-positive scale factor) unconditionally
        // overwrites the recorded position with `None`, matching the
        // the old bare-field behavior exactly -- the prior position is
        // discarded, not preserved for a later `observe`.
        let mut history = PointerMotionHistory::default();
        history.observe(Some(egui::Pos2::new(1.0, 1.0)));

        assert_eq!(history.observe(None), None);
        assert_eq!(history.current(), None);

        // The NEXT real observe therefore has no previous position either,
        // exactly as if this were a brand-new window.
        let current = egui::Pos2::new(9.0, 9.0);
        let positions = history
            .observe(Some(current))
            .expect("Some(pos) in must yield Some(positions) out");
        assert_eq!(positions.previous, None);
    }

    // ── `CursorMoved` dispatch driven by a live `App`, not
    // hand-supplied booleans (`event_loop.rs:809-845`) ────────────────────
    //
    // The tests above pin `should_schedule_cursor_moved` in isolation, fed
    // literal `true`/`false`. These tests instead call the SAME function in
    // the SAME order the `CursorMoved` arm of `Handler::window_event` does,
    // fed by `App::pointer_motion_needs_repaint`'s REAL answer from a live
    // `App` (`DummyApp`, configured the same way) — pinning the app-to-dispatch
    // wiring itself, not just the pure helper.
    //
    // `Handler::window_event` cannot be called directly from a unit test:
    // `WindowState` (`event_loop.rs:457-507`) holds a real
    // `winit::window::Window` plus a live GL context (`GlState`/
    // `EguiState`), neither constructible without an actual display/GL
    // driver, so a `Handler<A>` cannot exist headlessly. This is as close
    // to the real dispatch path as a unit test can get without one.

    #[test]
    fn cursor_moved_dispatch_conservative_app_schedules_at_steady_state() {
        // The trait-default (conservative) app answers "needed" for every
        // position, so dispatch — fed that REAL answer, not a literal
        // `true` — schedules every event, matching the "every
        // pointer motion repaints" default behavior.
        let app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        let current_needed = app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos,
            },
        );
        let previous_needed = true; // `WindowState::pointer_motion_needed_last`'s initial value
        assert!(should_schedule_cursor_moved(
            false, // no chrome-border drag in progress
            previous_needed,
            current_needed,
        ));
    }

    #[test]
    fn cursor_moved_dispatch_suppressing_app_suppresses_at_steady_state() {
        // A suppressing app answers "not needed"; once the edge-detect latch
        // (`previous_needed`) has also settled to `false`, dispatch fed that
        // REAL answer suppresses the repaint — the headline case,
        // now proven against a live `App` instead of literal bools.
        let app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        let current_needed = app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos,
            },
        );
        assert!(
            !current_needed,
            "the configured app must actually answer false"
        );

        let previous_needed = false; // steady state after the one-time edge-detect frame
        assert!(!should_schedule_cursor_moved(
            false,
            previous_needed,
            current_needed
        ));
    }

    #[test]
    fn cursor_moved_dispatch_suppressing_app_still_schedules_the_transition_frame() {
        // Edge-detect: the FIRST event after a live app starts suppressing
        // still schedules once (`previous_needed` is still `true` from the
        // prior conservative answer), driven by the app's real transition.
        let app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        let current_needed = app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos,
            },
        );
        let previous_needed = true;
        assert!(should_schedule_cursor_moved(
            false,
            previous_needed,
            current_needed
        ));
    }

    #[test]
    fn cursor_moved_dispatch_chrome_drag_latch_overrides_a_suppressing_app() {
        // A chrome-border drag in progress must keep repainting even though
        // the app itself would suppress — proven with the app's real
        // (suppressing) answer, not a literal `false`.
        let app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        let current_needed = app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos,
            },
        );
        assert!(should_schedule_cursor_moved(true, false, current_needed));
    }

    // ── `App::on_pointer_moved` dispatch, and
    // `pointer_button_event_for` (the `MouseInput` arm's mapping) ────────

    #[test]
    fn cursor_moved_dispatch_calls_on_pointer_moved_even_when_repaint_is_suppressed() {
        // Same live-`App` pattern as the tests above, but proving the
        // NEW hook: `App::on_pointer_moved` must fire for this event even
        // though the same app's `pointer_motion_needs_repaint` answer for
        // the identical position is `false` — the two axes are uncoupled
        // not one gating the other.
        let mut app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        // Mirror the real arm's relative order: the motion hook runs, then
        // the repaint-scheduling decision is computed from the same app.
        let event = PointerMotionEvent {
            pos,
            modifiers: egui::Modifiers::default(),
        };
        app.on_pointer_moved(window_id, event);
        let current_needed = app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos,
            },
        );

        assert!(!current_needed, "the configured app must suppress repaint");
        assert_eq!(
            app.pointer_moved_calls,
            vec![event],
            "on_pointer_moved must have fired despite the suppressing repaint answer"
        );
    }

    #[test]
    fn pointer_button_event_for_converts_supported_buttons_with_the_right_action() {
        use winit::event::{ElementState, MouseButton};

        let mods = egui::Modifiers::default();
        assert_eq!(
            pointer_button_event_for(MouseButton::Left, ElementState::Pressed, mods),
            Some(PointerButtonEvent {
                button: PointerButton::Left,
                action: PointerButtonAction::Pressed,
                modifiers: mods,
            })
        );
        assert_eq!(
            pointer_button_event_for(MouseButton::Right, ElementState::Released, mods),
            Some(PointerButtonEvent {
                button: PointerButton::Right,
                action: PointerButtonAction::Released,
                modifiers: mods,
            })
        );
        assert_eq!(
            pointer_button_event_for(MouseButton::Middle, ElementState::Pressed, mods),
            Some(PointerButtonEvent {
                button: PointerButton::Middle,
                action: PointerButtonAction::Pressed,
                modifiers: mods,
            })
        );
    }

    #[test]
    fn pointer_button_event_for_transports_modifiers_verbatim() {
        use winit::event::{ElementState, MouseButton};

        let mods = egui::Modifiers {
            shift: true,
            ..egui::Modifiers::default()
        };
        let event = pointer_button_event_for(MouseButton::Right, ElementState::Pressed, mods)
            .expect("Right is a supported button");
        assert_eq!(
            event.modifiers, mods,
            "modifiers must be transported verbatim -- freminal-windowing does not interpret them"
        );
    }

    #[test]
    fn pointer_button_event_for_ignores_only_other() {
        use winit::event::{ElementState, MouseButton};

        let mods = egui::Modifiers::default();
        assert_eq!(
            pointer_button_event_for(MouseButton::Other(3), ElementState::Pressed, mods),
            None
        );
    }

    #[test]
    fn pointer_button_event_for_converts_back_and_forward() {
        // Review correction: Back/Forward must convert (not be ignored), so
        // a physically-held Back/Forward button can still drive `?1002`
        // motion reporting via the existing unsupported-button fallback in
        // `freminal::gui::mouse`'s encoders, matching the pre-hook behavior.
        use winit::event::{ElementState, MouseButton};

        let mods = egui::Modifiers::default();
        assert_eq!(
            pointer_button_event_for(MouseButton::Back, ElementState::Pressed, mods),
            Some(PointerButtonEvent {
                button: PointerButton::Back,
                action: PointerButtonAction::Pressed,
                modifiers: mods,
            })
        );
        assert_eq!(
            pointer_button_event_for(MouseButton::Forward, ElementState::Released, mods),
            Some(PointerButtonEvent {
                button: PointerButton::Forward,
                action: PointerButtonAction::Released,
                modifiers: mods,
            })
        );
    }

    // ── `effective_repaint_delay` (liveness-critical) ────────────────────
    //
    // This is the substitution that breaks egui's self-sustaining ~60fps
    // re-arm loop. It is the highest-risk logic here, so every branch
    // is pinned here — especially the fallback, because getting that wrong
    // stalls the window instead of merely wasting a frame.

    const MS16: std::time::Duration = std::time::Duration::from_millis(16);
    const MS500: std::time::Duration = std::time::Duration::from_millis(500);
    const SUPPRESSED: InputSinceFrame = InputSinceFrame::SuppressedPointerOnly;

    #[test]
    fn effective_repaint_delay_substitutes_app_delay_when_suppressed_and_egui_wants_immediate() {
        // The headline case: egui asked for an immediate repaint purely because
        // suppressed pointer events sit in its queue; the app only wants a
        // 500ms blink wake. Without the substitution this is a 16ms-floored
        // frame, i.e. ~60fps for zero visible change.
        assert_eq!(
            effective_repaint_delay(SUPPRESSED, std::time::Duration::ZERO, Some(MS500)),
            MS500
        );
    }

    #[test]
    fn effective_repaint_delay_falls_back_to_bounded_delay_when_app_wants_nothing() {
        // Cursor hidden via DECTCEM (btop/vim): the app requests no delay at
        // all. Must NOT become `Duration::MAX`/no-schedule — that stalls the
        // window until an unrelated event arrives.
        let got = effective_repaint_delay(SUPPRESSED, std::time::Duration::ZERO, None);
        assert_eq!(got, SUPPRESSED_POINTER_FALLBACK_DELAY);
        assert!(
            got < std::time::Duration::from_secs(1),
            "fallback must be a bounded wake, got {got:?}"
        );
    }

    #[test]
    fn effective_repaint_delay_fallback_is_never_faster_than_the_blink_period() {
        // Perversity pin: the fallback must be `>= 500ms`, the
        // cursor-blink period `app_impl.rs` schedules per-pane. With a 250ms
        // fallback, turning the cursor blink OFF
        // (no `app_requested_delay` at all -> this fallback) scheduled MORE
        // frames (4fps) than leaving the blink ON (2fps at the 500ms floor).
        // A future edit that shrinks this constant back below the blink
        // period would silently reintroduce that "blink-off is worse than
        // blink-on" perversity — this test exists so that regresses loudly.
        assert!(
            SUPPRESSED_POINTER_FALLBACK_DELAY >= std::time::Duration::from_millis(500),
            "fallback ({SUPPRESSED_POINTER_FALLBACK_DELAY:?}) must be >= the 500ms blink period"
        );
    }

    #[test]
    fn effective_repaint_delay_passes_egui_delay_through_when_not_suppressed() {
        // Nothing was suppressed, so egui's request is authoritative even when
        // it is zero — a real interaction needs the immediate frame.
        assert_eq!(
            effective_repaint_delay(
                InputSinceFrame::Nothing,
                std::time::Duration::ZERO,
                Some(MS500)
            ),
            std::time::Duration::ZERO
        );
        assert_eq!(
            effective_repaint_delay(InputSinceFrame::Nothing, MS16, Some(MS500)),
            MS16
        );
    }

    #[test]
    fn effective_repaint_delay_substitutes_only_for_suppressed_pointer_only() {
        // A key press followed by a suppressed `CursorMoved` before the frame
        // runs is `RealInput`, not suppressed-only: the key's follow-up frame
        // must stay immediate instead of becoming the 500ms blink wake.
        let mut input = InputSinceFrame::default();
        input.record_real_input();
        input.record_suppressed_pointer();
        assert_eq!(
            effective_repaint_delay(input, std::time::Duration::ZERO, Some(MS500)),
            std::time::Duration::ZERO
        );
        assert_eq!(
            effective_repaint_delay(input, std::time::Duration::ZERO, None),
            std::time::Duration::ZERO
        );

        // Nothing at all since the last frame: egui's request is authoritative.
        assert_eq!(
            effective_repaint_delay(
                InputSinceFrame::Nothing,
                std::time::Duration::ZERO,
                Some(MS500)
            ),
            std::time::Duration::ZERO
        );

        // Suppressed motion alone still substitutes.
        let mut input = InputSinceFrame::default();
        input.record_suppressed_pointer();
        assert_eq!(
            effective_repaint_delay(input, std::time::Duration::ZERO, Some(MS500)),
            MS500
        );
    }

    #[test]
    fn effective_repaint_delay_never_overrides_a_nonzero_egui_request() {
        // Suppression only ever reinterprets a ZERO delay. A non-zero egui
        // request is a genuine animation/timer cadence and must survive, or we
        // would stutter egui-driven animations.
        assert_eq!(effective_repaint_delay(SUPPRESSED, MS16, Some(MS500)), MS16);
        assert_eq!(effective_repaint_delay(SUPPRESSED, MS16, None), MS16);
    }

    #[test]
    fn effective_repaint_delay_preserves_max_when_not_suppressed() {
        // `Duration::MAX` means "egui needs no further frame". It must pass
        // through untouched so the caller's `< 1 hour` check still parks the
        // window correctly.
        assert_eq!(
            effective_repaint_delay(InputSinceFrame::Nothing, std::time::Duration::MAX, None),
            std::time::Duration::MAX
        );
    }

    // ── drag-latch multi-press/multi-release SEQUENCES ───────────────────
    //
    // The single-call tests above pin each transition in isolation. These
    // chain `update_chrome_drag_latch` across realistic multi-step event
    // sequences (nested presses, unbalanced release), which is the only
    // coverage of that saturating press/release state machine as a
    // sequence rather than one call at a time.

    /// Press ON chrome -> pointer moves OFF chrome mid-drag -> release. The
    /// latch must go to 1 on the press, stay at 1 while the pointer moves
    /// off chrome mid-drag (motion doesn't touch the latch), and land back
    /// at exactly 0 after release.
    #[test]
    fn drag_latch_sequence_press_on_chrome_move_off_release_stays_full_throughout() {
        use winit::event::ElementState::{Pressed, Released};

        let mut latch = 0u32;

        // Press over chrome -> latch 1.
        latch = update_chrome_drag_latch(latch, Pressed, Some(true));
        assert_eq!(latch, 1);

        // Pointer moves OFF chrome (over terminal content) while dragging;
        // motion alone never touches the latch.
        assert_eq!(latch, 1);

        // Release (delivered while pointer is off chrome) -> latch drops.
        latch = update_chrome_drag_latch(latch, Released, Some(false));
        assert_eq!(latch, 0);
    }

    /// Nested/rapid presses (e.g. a second button pressed before the first
    /// releases) must balance out to exactly 0.
    #[test]
    fn drag_latch_sequence_nested_presses_balance_to_zero() {
        use winit::event::ElementState::{Pressed, Released};

        let mut latch = 0u32;
        latch = update_chrome_drag_latch(latch, Pressed, Some(true));
        latch = update_chrome_drag_latch(latch, Pressed, Some(true));
        assert_eq!(latch, 2);

        latch = update_chrome_drag_latch(latch, Released, Some(false));
        assert_eq!(latch, 1);

        latch = update_chrome_drag_latch(latch, Released, Some(false));
        assert_eq!(latch, 0);
    }

    /// A press that STARTS over terminal content does NOT latch (a press
    /// explicitly `Some(false)` -- over terminal content -- never increments
    /// the latch; the conservative "counts as chrome" treatment applies only
    /// to the *unknown* (`None`) case), so subsequent releases over terminal
    /// content leave it at 0 throughout.
    #[test]
    fn drag_latch_sequence_press_on_terminal_never_latches() {
        use winit::event::ElementState::{Pressed, Released};

        let mut latch = 0u32;
        // Press over terminal content -> no latch.
        latch = update_chrome_drag_latch(latch, Pressed, Some(false));
        assert_eq!(latch, 0);
        // Release over terminal content -> still 0.
        latch = update_chrome_drag_latch(latch, Released, Some(false));
        assert_eq!(latch, 0);
    }

    /// An unbalanced release (delivered without a matching press, e.g. to a
    /// different window) must saturate at 0, never underflow to `u32::MAX`.
    #[test]
    fn drag_latch_sequence_unbalanced_release_saturates_not_underflows() {
        use winit::event::ElementState::{Pressed, Released};

        let mut latch = 0u32;
        // Spurious release first.
        latch = update_chrome_drag_latch(latch, Released, Some(true));
        assert_eq!(latch, 0);
        // A subsequent real press still latches correctly (not offset by the
        // spurious release).
        latch = update_chrome_drag_latch(latch, Pressed, Some(true));
        assert_eq!(latch, 1);
        latch = update_chrome_drag_latch(latch, Released, Some(true));
        assert_eq!(latch, 0);
    }

    // ── physical -> logical pointer position conversion ──────────────────

    #[test]
    fn physical_to_logical_pos_normal_scale_halves_at_scale_two() {
        let pos = winit::dpi::PhysicalPosition::new(100.0, 50.0);
        let logical = physical_to_logical_pos(pos, 2.0).expect("scale 2.0 is valid");
        assert!((logical.x - 50.0).abs() < f32::EPSILON);
        assert!((logical.y - 25.0).abs() < f32::EPSILON);
    }

    #[test]
    fn physical_to_logical_pos_scale_one_is_identity() {
        let pos = winit::dpi::PhysicalPosition::new(123.0, 45.0);
        let logical = physical_to_logical_pos(pos, 1.0).expect("scale 1.0 is valid");
        assert!((logical.x - 123.0).abs() < f32::EPSILON);
        assert!((logical.y - 45.0).abs() < f32::EPSILON);
    }

    #[test]
    fn physical_to_logical_pos_invalid_scale_is_none() {
        let pos = winit::dpi::PhysicalPosition::new(10.0, 10.0);
        assert!(physical_to_logical_pos(pos, 0.0).is_none());
        assert!(physical_to_logical_pos(pos, -1.0).is_none());
        assert!(physical_to_logical_pos(pos, f64::NAN).is_none());
        assert!(physical_to_logical_pos(pos, f64::INFINITY).is_none());
    }

    fn config_at(position: Option<(i32, i32)>, monitor: Option<u32>) -> crate::WindowConfig {
        crate::WindowConfig {
            title: "test".to_owned(),
            inner_size: None,
            position,
            monitor,
            transparent: false,
            icon: None,
            app_id: None,
            option_as_alt: crate::OptionAsAlt::None,
        }
    }

    #[test]
    fn a_position_without_a_monitor_is_set_at_creation() {
        let attrs = super::window_attributes(&config_at(Some((10, 20)), None));
        assert_eq!(
            attrs.position,
            Some(winit::dpi::LogicalPosition::new(10, 20).into())
        );
    }

    #[test]
    fn a_position_relative_to_a_monitor_is_not_set_at_creation() {
        let attrs = super::window_attributes(&config_at(Some((10, 20)), Some(1)));
        assert_eq!(attrs.position, None);
    }

    #[test]
    fn shutting_down_tells_the_app_exactly_once() {
        let mut app = DummyApp::default();
        let mut clipboard = crate::clipboard::ClipboardHost::new();
        let mut windows = HashMap::new();

        super::shut_down(&mut app, &mut clipboard, &mut windows);
        assert_eq!(app.exiting_calls, 1);
        assert!(windows.is_empty());
    }
}
