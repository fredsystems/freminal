// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use conv2::ConvUtil;
use crossbeam_channel::{Receiver, Sender};
use egui::{self, Pos2, Vec2, ViewportCommand};
use freminal_common::buffer_states::window_manipulation::{ResizeExtent, WindowManipulation};
use freminal_common::config::{BellMode, ClipboardWritePolicy, SecurityConfig};
use freminal_common::gui_theme::GuiTheme;
use freminal_common::send_or_log;
use freminal_common::themes::ThemePalette;
use freminal_terminal_emulator::io::{
    GuiReply, InputEvent, KittyClipboardStatus, WindowCommand, WindowStateReport,
};
use freminal_windowing::WindowId;

use crate::gui::chrome_style;
use crate::gui::clipboard_reads::{Osc52Query, Osc52Write};
use crate::gui::consent::{ConsentArrival, ConsentOrigin, ConsentWireEvent, ReplyPath};
use crate::gui::kitty_clipboard::{KittyReadRequest, KittyWriteRequest, admit_write};
use crate::gui::notifications::{NotificationRequest, Osc99Control};
use crate::gui::osc99::{
    Osc99ControlRequest, Osc99DisplayRequest, Osc99IconPrime, Osc99PaneContext, Osc99Request,
    WindowMinimized,
};
use crate::gui::panes::PaneId;
use crate::gui::pty::WindowCommandBudget;
use crate::gui::title_stack::{DEFAULT_WINDOW_LABEL, TitleStack};
use crate::gui::viewport_effects::{ViewportEffect, ViewportFacts};

/// Apply the full palette-derived chrome [`Visuals`](egui::Visuals) and
/// spacing for the initial / window-creation style setup.
///
/// Routes through [`chrome_style::build_visuals`](crate::gui::chrome_style::build_visuals)
/// so the entire chrome (widgets, borders, selection, menus) is themed, not
/// just `window_fill`/`panel_fill`.  Chrome styling never depends on any
/// pane's display mode (DECSCNM reverse video is a per-cell terminal-content
/// concern); the per-frame style hook in `app_impl::update` keeps the
/// visuals in sync with the active `GuiTheme` profile thereafter.
pub(super) fn set_egui_options(
    ctx: &egui::Context,
    theme: &ThemePalette,
    bg_opacity: f32,
    gui_theme: &GuiTheme,
) {
    apply_chrome_visuals(ctx, theme, bg_opacity, gui_theme);
    ctx.options_mut(|options| {
        options.zoom_with_keyboard = false;
    });
}

/// Re-apply the full palette-derived chrome [`Visuals`](egui::Visuals) to match
/// a new theme. Only the frame's style step calls this: a call from elsewhere
/// would leave that step's cache describing a style egui no longer holds.
pub(super) fn update_egui_theme(
    ctx: &egui::Context,
    theme: &ThemePalette,
    bg_opacity: f32,
    gui_theme: &GuiTheme,
) {
    apply_chrome_visuals(ctx, theme, bg_opacity, gui_theme);
}

/// Shared body for [`set_egui_options`] / [`update_egui_theme`]: derive the
/// chrome `Visuals` + spacing from the active palette and the active
/// [`GuiTheme`] profile (the user's persisted `[chrome] profile`),
/// then apply them globally.
///
/// Chrome styling is independent of any pane's display mode; see
/// [`set_egui_options`] doc comment.
fn apply_chrome_visuals(
    ctx: &egui::Context,
    theme: &ThemePalette,
    bg_opacity: f32,
    gui_theme: &GuiTheme,
) {
    let visuals = chrome_style::build_visuals(gui_theme, theme, bg_opacity);
    ctx.global_style_mut(|style| {
        style.visuals = visuals;
        chrome_style::apply_chrome_spacing(style, gui_theme);
    });
}

/// Maximum number of messages that may already be queued on a pane's input
/// channel for [`send_gui_reply`] to add another reply.
const MAX_QUEUED_GUI_REPLIES: usize = 1024;

/// Warn on the first dropped GUI reply and on every this-many-th after it.
const DROP_WARN_EVERY: u32 = 1024;

/// GUI replies dropped because the input channel was backed up.  Diagnostic
/// only; shared by all panes.
static DROPPED_GUI_REPLIES: AtomicU64 = AtomicU64::new(0);

/// Send a structured GUI reply to the pane's PTY thread.
///
/// Used by `handle_window_manipulation` to answer Report* and OSC 52 queries.
/// The PTY thread serialises the reply and frames it according to the
/// application's S8C1T mode, so the GUI never formats escape-sequence bytes.
///
/// The per-pane input channel is unbounded and the report budget slot is
/// released before the PTY thread has consumed the reply, so sustained report
/// traffic while that thread is busy would otherwise grow the channel without
/// limit.  A reply is therefore dropped when the channel already holds
/// [`MAX_QUEUED_GUI_REPLIES`] or more messages.  The channel length counts
/// keystrokes too, so a reply is dropped only behind a large backlog of any
/// kind; keystrokes themselves never go through this function and are never
/// dropped.
pub(super) fn send_gui_reply(reply_tx: &Sender<InputEvent>, reply: GuiReply) {
    if reply_tx.len() >= MAX_QUEUED_GUI_REPLIES {
        let dropped = DROPPED_GUI_REPLIES.fetch_add(1, Ordering::Relaxed);
        if dropped.is_multiple_of(u64::from(DROP_WARN_EVERY)) {
            warn!(
                "Dropping GUI reply: {MAX_QUEUED_GUI_REPLIES} or more messages are already \
                 queued for the PTY thread ({} dropped so far)",
                dropped + 1
            );
        } else {
            debug!("Dropping GUI reply: PTY input queue is full");
        }
        return;
    }
    send_or_log!(
        reply_tx,
        InputEvent::Reply(reply),
        "Failed to send GUI reply to the PTY thread"
    );
}

/// Send a reply that completes an operation the PTY thread is tracking, and so
/// is never dropped for a full queue.
///
/// A kitty clipboard write answer, a kitty clipboard read answer and a paste
/// event each end something the pane's emulator is waiting for: the program is
/// blocked until the reply arrives, and a dropped one leaves it blocked for
/// ever. They are therefore sent however many messages are queued, which is
/// safe because each kind is bounded without a drop:
///
/// - a read answer: the emulator allows one read in flight per pane (a second
///   is answered `EBUSY` by the emulator itself) and the next read cannot start
///   until this answer has been taken, so at most one is ever queued;
/// - a write answer: a pane has one write in the pipeline at a time
///   (`MAX_OUTSTANDING_KITTY_CLIPBOARD_WRITES`), and its slot is freed only when
///   the PTY thread has consumed the write's answer, so at most one write
///   answer per pane is ever waiting here, however slowly the PTY thread reads.
///   Every admitted write is answered once (queued writes by the GUI, a write
///   the policy refuses at once, an unavailable selection, a backend failure);
/// - a paste event: one per paste the user performs, not something a program
///   can produce, and the emulator keeps only the newest while one waits.
///
/// Ordinary replies (reports and OSC 52 answers) still go through
/// [`send_gui_reply`] and are dropped behind a large backlog.
pub(super) fn send_gui_completion(reply_tx: &Sender<InputEvent>, reply: GuiReply) {
    send_or_log!(
        reply_tx,
        InputEvent::Reply(reply),
        "Failed to send GUI completion to the PTY thread"
    );
}

/// Flags for [`handle_window_manipulation`] that control which commands are
/// honoured for a given pane.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct WindowManipFlags {
    /// Whether clipboard read requests are allowed by policy.
    pub allow_clipboard_read: bool,
    /// Which panes may write the system clipboard via OSC 52.
    pub clipboard_write: ClipboardWritePolicy,
    /// Whether this pane is the fully-active pane (active tab + active pane).
    pub is_active: bool,
    /// Whether the window currently has OS focus.
    pub window_focused: bool,
    /// Whether this pane is the only pane in its tab (no splits).
    pub is_only_pane: bool,
    /// Whether window-mutating XTWINOPS operations are honoured
    /// (`[security] allow_window_ops`).
    pub window_ops: WindowOpsPolicy,
    /// Where this pane's OSC 99 requests come from and the pane's state this
    /// frame, stamped onto every collected OSC 99 request.
    pub osc99: Osc99PaneContext,
    /// The tab and pane this pane's consent requests are stamped with.
    pub consent_origin: ConsentOrigin,
}

/// Whether window-mutating XTWINOPS operations (`CSI Ps ; Ps ; Ps t`) are
/// honoured.  Mirrors `[security] allow_window_ops` (xterm's `allowWindowOps`).
///
/// Any program writing to the terminal -- including a remote host over `ssh`
/// or untrusted `cat` output -- can emit these sequences, so the default is
/// [`Self::Refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowOpsPolicy {
    /// Mutating window operations are dropped.  Report-only queries and title
    /// handling are unaffected.  The default.
    Refused,
    /// Mutating window operations are applied, with resize and move targets
    /// clamped to the monitor (see [`clamp_resize_target`] and
    /// [`clamp_move_target`]).
    Allowed,
}

impl WindowOpsPolicy {
    /// The policy selected by the `[security]` section of the config.
    pub(super) const fn from_security(security: &SecurityConfig) -> Self {
        if security.allow_window_ops {
            Self::Allowed
        } else {
            Self::Refused
        }
    }
}

/// Whether `op` changes the OS window (state, size or position) rather than
/// reporting on it or touching the title.
///
/// These are the operations [`WindowOpsPolicy::Refused`] drops: de-iconify,
/// minimize, move, resize (pixels or characters), maximize/restore and the
/// three full-screen operations.  The match is deliberately exhaustive (no
/// wildcard) so a new [`WindowManipulation`] variant cannot be added without
/// being classified here.
const fn is_mutating_window_op(op: &WindowManipulation) -> bool {
    match op {
        WindowManipulation::DeIconifyWindow
        | WindowManipulation::MinimizeWindow
        | WindowManipulation::MoveWindow(_, _)
        | WindowManipulation::ResizeWindow { .. }
        | WindowManipulation::ResizeWindowToLinesAndColumns { .. }
        | WindowManipulation::MaximizeWindow
        | WindowManipulation::RestoreNonMaximizedWindow
        | WindowManipulation::NotFullScreen
        | WindowManipulation::FullScreen
        | WindowManipulation::ToggleFullScreen => true,
        // Raise/Lower/Refresh are accepted no-ops; everything else reports
        // state, manages the title, or is not an XTWINOPS operation at all.
        WindowManipulation::RaiseWindowToTopOfStackingOrder
        | WindowManipulation::LowerWindowToBottomOfStackingOrder
        | WindowManipulation::RefreshWindow
        | WindowManipulation::ReportWindowState
        | WindowManipulation::ReportWindowPositionWholeWindow
        | WindowManipulation::ReportWindowPositionTextArea
        | WindowManipulation::ReportWindowSizeInPixels
        | WindowManipulation::ReportWindowTextAreaSizeInPixels
        | WindowManipulation::ReportRootWindowSizeInPixels
        | WindowManipulation::ReportCharacterSizeInPixels
        | WindowManipulation::ReportTerminalSizeInCharacters
        | WindowManipulation::ReportRootWindowSizeInCharacters
        | WindowManipulation::ReportIconLabel
        | WindowManipulation::ReportTitle
        | WindowManipulation::SetTitleBarText(_)
        | WindowManipulation::SetIconName(_)
        | WindowManipulation::SaveWindowTitleToStack(_)
        | WindowManipulation::RestoreWindowTitleFromStack(_)
        | WindowManipulation::SetClipboard(_, _)
        | WindowManipulation::SetClipboardContent { .. }
        | WindowManipulation::ReadClipboardContent { .. }
        | WindowManipulation::QueryClipboard(..)
        | WindowManipulation::ClipboardReadDenied
        | WindowManipulation::Bell
        | WindowManipulation::Notification { .. }
        | WindowManipulation::Notification99(_)
        | WindowManipulation::Osc99Control { .. }
        | WindowManipulation::Osc99CacheIcon { .. }
        | WindowManipulation::RequestConsent { .. }
        | WindowManipulation::KittyFileImagesRefused(_)
        | WindowManipulation::WithdrawConsent(_) => false,
    }
}

/// Extent, in logical pixels per axis, assumed for the monitor when the
/// windowing layer cannot report its size.  `freminal-windowing` normally
/// reports it (it fills `ViewportInfo::monitor_size` from the window's
/// current monitor), so this applies only when no monitor is available, e.g.
/// on some Wayland compositors.  Large enough never to get in the way of a
/// real display, small enough that a hostile resize or move request cannot
/// ask the window system for an absurd geometry.
const FALLBACK_MONITOR_EXTENT: f32 = 16_384.0;

/// The per-axis bound used to clamp resize and move targets: the reported
/// monitor size, or [`FALLBACK_MONITOR_EXTENT`] when it is unknown (the
/// windowing layer could not report a monitor) or not a usable size
/// (non-finite, or under one pixel on an axis).
fn monitor_bounds(monitor_size: Option<Vec2>) -> Vec2 {
    let axis = |extent: f32| {
        if extent.is_finite() && extent >= 1.0 {
            extent
        } else {
            FALLBACK_MONITOR_EXTENT
        }
    };
    monitor_size.map_or_else(
        || Vec2::splat(FALLBACK_MONITOR_EXTENT),
        |size| Vec2::new(axis(size.x), axis(size.y)),
    )
}

/// Clamp `value` to `[min, max]`; a NaN becomes `min`.  Requires
/// `min <= max` and both finite, which every caller guarantees.
const fn clamp_axis(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    }
}

/// Convert a terminal-supplied count to `f32`, saturating to [`f32::MAX`] if
/// the conversion is refused so the later clamp -- not a silent zero --
/// decides the outcome.
fn count_to_f32(count: usize) -> f32 {
    count.approx_as::<f32>().unwrap_or(f32::MAX)
}

/// A size in egui points as whole physical pixels. Non-finite or negative
/// values (which no real window has) become `0`, "unknown".
fn points_to_physical(size_points: Vec2, pixels_per_point: f32) -> (usize, usize) {
    let axis = |points: f32| {
        (points * pixels_per_point)
            .round()
            .approx_as::<usize>()
            .unwrap_or(0)
    };
    (axis(size_points.x), axis(size_points.y))
}

/// `pixels` physical pixels in points at `pixels_per_point`, the inverse of
/// [`points_to_physical`]. A scale factor that is not a positive finite
/// number is treated as 1.
fn physical_to_points(pixels: usize, pixels_per_point: f32) -> f32 {
    let scale = if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        pixels_per_point
    } else {
        1.0
    };
    count_to_f32(pixels) / scale
}

/// The OS window's inner size in physical pixels, as `(width, height)`.
///
/// Uses the viewport's inner rectangle when the windowing layer has reported
/// one, and `viewport_rect` (the same window area, derived from the window's
/// physical inner size) otherwise. Both are in points, so the result is scaled
/// by `pixels_per_point`.
fn window_inner_physical_size(
    inner_rect: Option<egui::Rect>,
    viewport_rect: egui::Rect,
    pixels_per_point: f32,
) -> (usize, usize) {
    let rect = inner_rect.unwrap_or(viewport_rect);
    points_to_physical(rect.size(), pixels_per_point)
}

/// The screen size in physical pixels, as `(width, height)`.
///
/// `monitor_size` is the current monitor in points and `native_pixels_per_point`
/// the factor that produced it. When the monitor is unknown (some Wayland
/// compositors) or unusable (a zero axis), `window_physical_size` is returned
/// instead.
fn screen_physical_size(
    monitor_size: Option<Vec2>,
    native_pixels_per_point: f32,
    window_physical_size: (usize, usize),
) -> (usize, usize) {
    monitor_size
        .map(|size| points_to_physical(size, native_pixels_per_point))
        .filter(|&(width, height)| width > 0 && height > 0)
        .unwrap_or(window_physical_size)
}

/// Clamp a requested window size (logical pixels) to the monitor, never below
/// 1x1.  `bounds` comes from [`monitor_bounds`].
///
/// The request parameters are `usize`, so a negative size is already
/// impossible; the lower bound only rules out a zero-sized window.
const fn clamp_resize_target(width: f32, height: f32, bounds: Vec2) -> Vec2 {
    Vec2::new(
        clamp_axis(width, 1.0, bounds.x),
        clamp_axis(height, 1.0, bounds.y),
    )
}

/// Clamp a requested window origin (logical pixels) so it stays within
/// `[0, bounds)` on each axis.  `bounds` comes from [`monitor_bounds`].
///
/// The request parameters are `usize`, so a negative coordinate is already
/// impossible (xterm's signed form is rejected at parse time); only the upper
/// bound can be exceeded.
const fn clamp_move_target(x: f32, y: f32, bounds: Vec2) -> Pos2 {
    Pos2::new(
        clamp_axis(x, 0.0, (bounds.x - 1.0).max(0.0)),
        clamp_axis(y, 0.0, (bounds.y - 1.0).max(0.0)),
    )
}

/// One axis of the window size in logical pixels requested by
/// `CSI 8 ; rows ; cols t`: `count` character cells of `cell` pixels plus the
/// `chrome` around the terminal area on that axis.  The cell arithmetic
/// saturates, so a hostile row or column count produces a huge-but-finite
/// size for [`clamp_resize_target`] to cap instead of overflowing.
fn cells_to_points(count: usize, cell: usize, chrome: f32) -> f32 {
    count_to_f32(count.saturating_mul(cell)) + chrome
}

/// The window's inner size in points as of the next effect: the size a
/// resize keeps on an axis whose size was omitted.
///
/// xterm resolves an omitted axis from the geometry the previous resize left
/// (charproc.c `RequestResize`), so the latest `InnerSize` already queued in
/// `effects` wins over the frame's `facts`, which predate it.
fn effective_inner_size(facts: &ViewportFacts, effects: &[ViewportEffect]) -> Vec2 {
    effects
        .iter()
        .rev()
        .find_map(|effect| match effect {
            ViewportEffect::Command(ViewportCommand::InnerSize(size)) => Some(*size),
            _ => None,
        })
        .unwrap_or_else(|| facts.inner_rect.unwrap_or(facts.viewport_rect).size())
}

/// One axis of a resize request, in points (xterm `RequestResize`): an
/// omitted size keeps `current`, 0 is the display's extent `display`, and an
/// exact size is converted by `exact`.
fn resolve_extent(
    extent: ResizeExtent,
    current: f32,
    display: f32,
    exact: impl FnOnce(usize) -> f32,
) -> f32 {
    match extent {
        ResizeExtent::KeepCurrent => current,
        ResizeExtent::Display => display,
        ResizeExtent::Exact(size) => exact(size.get()),
    }
}

/// Whether an OSC 52 clipboard write from a pane is honoured under the
/// pane's `[security] allow_clipboard_write` policy.
///
/// Only [`ClipboardWritePolicy::ActivePane`] consults the pane state, and it
/// requires BOTH that the pane is the fully-active one (`flags.is_active`:
/// active tab and active pane) AND that its window has OS focus
/// (`flags.window_focused`): the policy's contract is "the active pane of the
/// focused window", so an unfocused window's active pane must not write.
const fn clipboard_write_permitted(flags: &WindowManipFlags) -> bool {
    match flags.clipboard_write {
        ClipboardWritePolicy::All => true,
        ClipboardWritePolicy::ActivePane => flags.is_active && flags.window_focused,
        ClipboardWritePolicy::Off => false,
    }
}

/// An OSC 52 clipboard event observed during a frame's window-manipulation
/// drain, collected so the caller can surface a toast after the per-pane
/// loop releases its `win.tabs` borrow (the handler itself has no access to
/// the app-level config/toast stack). See
/// [`FreminalToastCategory::ClipboardRemote`].
///
/// [`FreminalToastCategory::ClipboardRemote`]: freminal_common::config::FreminalToastCategory::ClipboardRemote
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Osc52ToastEvent {
    /// A terminal application wrote text to the system clipboard (OSC 52
    /// set). Carries the byte length of the written payload for the toast
    /// detail (never the content itself — do not leak clipboard data into a
    /// toast).
    Wrote { bytes: usize },
    /// A terminal application attempted to READ the system clipboard (OSC 52
    /// query) but was blocked by `[security] allow_clipboard_read = false`.
    ReadBlocked,
}

/// An [`Osc52ToastEvent`] and the pane whose program caused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Osc52Toast {
    /// What happened.
    pub(super) event: Osc52ToastEvent,
    /// The window and pane the sequence came from.
    pub(super) origin: (WindowId, PaneId),
}

/// Which write list of [`Osc52Events`] a write was queued on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteSource {
    /// `OSC 52`: [`Osc52Events::writes`].
    Osc52,
    /// `OSC 5522`: [`Osc52Events::kitty_writes`].
    Kitty,
}

/// What a window-manipulation drain collected for OSC 52: the events that
/// become toasts, and the queries that still have to be answered.
#[derive(Debug, Default)]
pub(super) struct Osc52Events {
    /// Remote writes and blocked reads, routed to a toast after the drain.
    pub(super) toasts: Vec<Osc52Toast>,
    /// Permitted clipboard queries. The drain cannot read the clipboard (it
    /// has no window handle, and the read is asynchronous), so each waits for
    /// the caller to request the read; the answer is sent to the pane's reply
    /// channel when it arrives.
    pub(super) queries: Vec<Osc52Query>,
    /// Permitted clipboard writes. Like the queries they wait for the caller,
    /// which has the window handle the windowing layer's clipboard needs.
    pub(super) writes: Vec<Osc52Write>,
    /// Permitted kitty clipboard writes (`OSC 5522`), waiting for the same
    /// caller for the same reason.
    pub(super) kitty_writes: Vec<KittyWriteRequest>,
    /// Which of the two write lists each admitted write went to, in the order
    /// the writes arrived. Two writes to one selection must land in that order
    /// whichever protocol made them, and the lists alone cannot say it.
    pub(super) write_order: Vec<WriteSource>,
    /// Kitty clipboard reads (`OSC 5522`) the PTY thread allowed, waiting for
    /// the same caller for the same reason.
    pub(super) kitty_reads: Vec<KittyReadRequest>,
}

/// Maps an [`Osc52ToastEvent`] to the `(title, detail)` pair used for the
/// resulting toast. Pure and free of `egui`/config access so it can be
/// unit-tested directly; the caller (`app_impl::update()`) supplies the
/// category gating and the toast stack via `FreminalGui::route_freminal_toast`.
pub(super) fn osc52_toast_text(event: &Osc52ToastEvent) -> (&'static str, Option<String>) {
    match event {
        Osc52ToastEvent::Wrote { bytes } => (
            "Clipboard updated",
            Some(format!(
                "An application copied {bytes} bytes to the clipboard."
            )),
        ),
        Osc52ToastEvent::ReadBlocked => (
            "Clipboard read blocked",
            Some(
                "An application tried to read the clipboard; blocked by your security settings."
                    .to_owned(),
            ),
        ),
    }
}

/// The window's outer position, or the origin when egui does not know it.
fn viewport_outer_position(facts: &ViewportFacts) -> Pos2 {
    facts
        .outer_rect
        .unwrap_or_else(|| {
            error!("Failed to get viewport position. Using 0 as default");
            egui::Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(0.0, 0.0))
        })
        .min
}

/// The window title egui was given, or `Freminal` when it was given none.
fn viewport_title(facts: &ViewportFacts) -> String {
    facts.title.clone().unwrap_or_else(|| {
        error!("Failed to get viewport title. Using {DEFAULT_WINDOW_LABEL}");
        DEFAULT_WINDOW_LABEL.to_owned()
    })
}

/// Drain and dispatch all pending [`WindowCommand`]s for this pass.
///
/// Needs no egui frame: everything it reads from egui arrives as `facts` and
/// every egui side effect it causes is appended to `effects`, in order, for the
/// caller to apply (a frame applies them at once; a drain that runs without a
/// frame queues them for the next one). Replies and GUI-state writes happen
/// here, at once.
///
/// ## Flow
///
/// 1. **Non-blocking drain** — `window_cmd_rx.try_recv()` is called in a
///    loop until the channel is empty.  All commands queued by the PTY
///    consumer thread since the last frame are processed before rendering.
///    Each drained command is also released from the pane's
///    `window_cmd_budget` (its Report or Viewport count), the cap on how many
///    may be queued while the GUI is not draining.
///
/// 2. **Variant routing** — both `Viewport` and `Report` commands carry
///    the same inner `WindowManipulation` value; the outer tag is not used
///    for routing here (the dispatch is done entirely on the inner value).
///
/// 3. **Viewport operations** — appended to `effects` as
///    [`ViewportEffect::Command`] (`ViewportCommand::…`).  Covers move,
///    resize, minimize/restore, maximize/restore, fullscreen, raise/lower,
///    de-iconify, and resize-to-lines-and-columns.
///
/// 4. **Report queries** — the function measures the current viewport
///    geometry from `facts` (pixel positions, sizes) and the font metrics
///    (`font_width`, `font_height`), then sends the answer to the pane's PTY
///    thread as a structured [`GuiReply`] on `reply_tx` (the pane's shared
///    handle to its input channel, wrapped in [`InputEvent::Reply`]).  The
///    PTY thread serialises the reply and frames it per the application's
///    S8C1T mode; the GUI never formats escape-sequence bytes.  Covered
///    variants:
///    - `ReportWindowState` → `GuiReply::WindowState` (`CSI 1 t` / `CSI 2 t`)
///    - `ReportWindowPosition*` → `GuiReply::WindowPosition` (`CSI 3 ; x ; y t`)
///    - `ReportWindowSizeInPixels` → `GuiReply::WindowSizePixels`
///      (`CSI 4 ; h ; w t`, the window's physical inner size)
///    - `ReportRootWindowSizeInPixels` → `GuiReply::ScreenSizePixels`
///      (`CSI 5 ; h ; w t`, the monitor's physical size, or the window's
///      when the monitor is unknown)
///    - `ReportIconLabel` → `GuiReply::IconLabel` (`OSC L <label> ST`), the
///      pane's icon name
///    - `ReportTitle` → `GuiReply::WindowTitle` (`OSC l <title> ST`)
///
///    **Not handled here** (no-ops in this function):
///    - `ReportWindowTextAreaSizeInPixels`, `ReportCharacterSizeInPixels`,
///      `ReportTerminalSizeInCharacters`,
///      `ReportRootWindowSizeInCharacters` — these are handled synchronously
///      on the PTY thread by `TerminalHandler::handle_window_manipulation` so
///      that responses arrive in the same batch as DA1.  They never reach the
///      GUI's `window_cmd_rx` stream.
///
/// 5. **Window labels** — `SaveWindowTitleToStack` and
///    `RestoreWindowTitleFromStack` push/pop the labels their `Ps` selects
///    from `title_stack`; `SetTitleBarText` queues `ViewportCommand::Title`;
///    `SetIconName` stores the pane's `icon_name`, which nothing displays
///    (xterm's icon name is for a window manager's iconified window; it is
///    kept for `CSI 20 t` and the title stack).
///
/// 6. **OSC 52 clipboard** — `SetClipboard` queues the decoded bytes in
///    [`Osc52Events::writes`]; the caller, which has the window handle, writes
///    them to each location named.  `QueryClipboard` queues one query per
///    location in [`Osc52Events::queries`] when `allow_clipboard_read` is
///    `true`; the caller requests the (asynchronous) clipboard read and the
///    answer is sent when it arrives.  A query the PTY thread denied arrives as
///    `ClipboardReadDenied`: the PTY thread has already answered it, so the
///    GUI only raises the blocked toast.
// Inherently large: handles all `WindowCommand` variants — viewport commands, Report* PTY
// responses, title stack, clipboard. Each variant requires distinct context (facts, reply_tx,
// title_stack). Splitting further would scatter a cohesive protocol handler.
// All arguments are required context that cannot be easily grouped without obscuring intent.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn handle_window_manipulation(
    facts: &ViewportFacts,
    effects: &mut Vec<ViewportEffect>,
    window_cmd_rx: &Receiver<WindowCommand>,
    window_cmd_budget: &WindowCommandBudget,
    reply_tx: &Arc<Sender<InputEvent>>,
    font_width: usize,
    font_height: usize,
    title_stack: &mut TitleStack,
    tab_title: &mut String,
    icon_name: &mut String,
    bell_active: &mut bool,
    bell_since: &mut Option<Instant>,
    bell_mode: BellMode,
    flags: &WindowManipFlags,
    notifications: &mut Vec<NotificationRequest>,
    osc99_requests: &mut Vec<Osc99Request>,
    osc52_events: &mut Osc52Events,
    consent_events: &mut Vec<ConsentWireEvent>,
) -> bool {
    // Whether the shell set (or restored) a title during this frame.  Used
    // by the caller to clear any user-assigned custom tab name, so
    // shell-driven titles take precedence once the user stops pinning a
    // rename.  Returned at end of function.
    let mut shell_set_title = false;
    let origin = (flags.osc99.origin.window_id, flags.osc99.origin.pane_id);
    // Nearly every pane has nothing queued on nearly every pass, so return
    // before the loop: the empty case then costs one channel check. A command
    // that arrives after the check is drained by the next pass, as one arriving
    // after the loop's last `try_recv` is.
    if window_cmd_rx.is_empty() {
        return shell_set_title;
    }
    // Drain all pending WindowCommands for this frame.
    while let Ok(wc) = window_cmd_rx.try_recv() {
        // Every command drained from the channel passes this point before any
        // `continue` or arm below, so each one is released exactly once from its
        // class's count, including ones the policy checks go on to refuse.
        window_cmd_budget.release(&wc);
        let window_event = match wc {
            WindowCommand::Viewport(cmd) | WindowCommand::Report(cmd) => cmd,
        };

        // Window-mutating operations are refused outright unless the user opted
        // in (`[security] allow_window_ops`).  This runs before every other
        // arm so no later arm can act on a refused operation.
        if flags.window_ops == WindowOpsPolicy::Refused && is_mutating_window_op(&window_event) {
            debug!("XTWINOPS {window_event:?} dropped: [security] allow_window_ops is off");
            continue;
        }

        match window_event {
            // ── Viewport-mutating commands: skip for inactive tabs ───
            // An inactive tab must not resize, move, minimize, or fullscreen
            // the shared window.
            WindowManipulation::DeIconifyWindow
            | WindowManipulation::MinimizeWindow
            | WindowManipulation::MoveWindow(_, _)
            | WindowManipulation::ResizeWindow { .. }
            | WindowManipulation::MaximizeWindow
            | WindowManipulation::RestoreNonMaximizedWindow
            | WindowManipulation::ResizeWindowToLinesAndColumns { .. }
            | WindowManipulation::NotFullScreen
            | WindowManipulation::FullScreen
            | WindowManipulation::ToggleFullScreen
                if !flags.is_active => {}

            // ── Resize commands from split panes: suppress ───────────
            // A pane sharing space in a split must not resize the OS
            // window to its own dimensions — that would shrink the
            // window to a fraction of its intended size.
            WindowManipulation::ResizeWindow { .. }
            | WindowManipulation::ResizeWindowToLinesAndColumns { .. }
                if !flags.is_only_pane => {}

            // ── Title: inactive tabs update their own title only ─────
            WindowManipulation::SetTitleBarText(title) if !flags.is_active => {
                tab_title.clone_from(&title);
                shell_set_title = true;
            }

            // ── Title stack: inactive tabs save their own tab title ──
            WindowManipulation::SaveWindowTitleToStack(target) if !flags.is_active => {
                title_stack.push(target, icon_name, tab_title);
            }
            // An empty stack restores nothing (xterm `xtermPopTitle`).
            WindowManipulation::RestoreWindowTitleFromStack(target) if !flags.is_active => {
                if let Some(labels) = title_stack.pop(target) {
                    if let Some(name) = labels.icon_name {
                        *icon_name = name;
                    }
                    if let Some(title) = labels.window_title {
                        *tab_title = title;
                        shell_set_title = true;
                    }
                }
            }
            WindowManipulation::DeIconifyWindow => {
                effects.push(ViewportEffect::Command(ViewportCommand::Minimized(false)));
            }
            WindowManipulation::MinimizeWindow => {
                effects.push(ViewportEffect::Command(ViewportCommand::Minimized(true)));
            }
            WindowManipulation::MoveWindow(x, y) => {
                let bounds = monitor_bounds(facts.monitor_size);
                let target = clamp_move_target(count_to_f32(x), count_to_f32(y), bounds);

                effects.push(ViewportEffect::Command(ViewportCommand::OuterPosition(
                    target,
                )));
            }
            WindowManipulation::ResizeWindow { height, width } => {
                // xterm ctlseqs: the sizes are pixels, the physical pixels
                // `CSI 14 ; 2 t` reports; the windowing layer takes points.
                // The kept and display sizes are already in points.
                let bounds = monitor_bounds(facts.monitor_size);
                let current = effective_inner_size(facts, effects);
                let to_points = |pixels| physical_to_points(pixels, facts.pixels_per_point);
                let requested = Vec2::new(
                    resolve_extent(width, current.x, bounds.x, to_points),
                    resolve_extent(height, current.y, bounds.y, to_points),
                );
                let target = clamp_resize_target(requested.x, requested.y, bounds);

                effects.push(ViewportEffect::Command(ViewportCommand::InnerSize(target)));
            }
            WindowManipulation::MaximizeWindow => {
                effects.push(ViewportEffect::Command(ViewportCommand::Maximized(true)));
            }
            WindowManipulation::RestoreNonMaximizedWindow => {
                effects.push(ViewportEffect::Command(ViewportCommand::Maximized(false)));
            }
            WindowManipulation::ResizeWindowToLinesAndColumns { rows, columns } => {
                let chrome = Vec2::new(
                    facts.content_rect.width() - facts.available_size.x,
                    facts.content_rect.height() - facts.available_size.y,
                );
                let bounds = monitor_bounds(facts.monitor_size);
                let current = effective_inner_size(facts, effects);
                let requested = Vec2::new(
                    resolve_extent(columns, current.x, bounds.x, |cols| {
                        cells_to_points(cols, font_width, chrome.x)
                    }),
                    resolve_extent(rows, current.y, bounds.y, |rows| {
                        cells_to_points(rows, font_height, chrome.y)
                    }),
                );
                let target = clamp_resize_target(requested.x, requested.y, bounds);

                effects.push(ViewportEffect::Command(ViewportCommand::InnerSize(target)));
            }
            WindowManipulation::NotFullScreen => {
                effects.push(ViewportEffect::Command(ViewportCommand::Fullscreen(false)));
            }
            WindowManipulation::FullScreen => {
                effects.push(ViewportEffect::Command(ViewportCommand::Fullscreen(true)));
            }
            WindowManipulation::ToggleFullScreen => {
                effects.push(ViewportEffect::ToggleFullscreen);
            }
            WindowManipulation::ReportWindowState => {
                let state = match facts.minimized {
                    WindowMinimized::Minimized => WindowStateReport::Iconified,
                    WindowMinimized::Restored => WindowStateReport::Normal,
                };
                send_gui_reply(reply_tx, GuiReply::WindowState(state));
            }
            WindowManipulation::ReportWindowPositionWholeWindow => {
                let position = viewport_outer_position(facts);

                let pos_x = position.x.approx_as::<usize>().unwrap_or_else(|e| {
                    error!("Failed to convert position x to usize: {e}. Using 0 as default");
                    0
                });
                let pos_y = position.y.approx_as::<usize>().unwrap_or_else(|e| {
                    error!("Failed to convert position y to usize: {e}. Using 0 as default");
                    0
                });

                send_gui_reply(reply_tx, GuiReply::WindowPosition { x: pos_x, y: pos_y });
            }
            WindowManipulation::ReportWindowPositionTextArea => {
                let position = viewport_outer_position(facts);

                let width_difference = facts.content_rect.width() - facts.available_size.x;
                let height_difference = facts.content_rect.height() - facts.available_size.y;
                let pos_x = (position.x + width_difference)
                    .approx_as::<usize>()
                    .unwrap_or_else(|e| {
                        error!("Failed to convert position x to usize: {e}. Using 0 as default");
                        0
                    });
                let pos_y = (position.y + height_difference)
                    .approx_as::<usize>()
                    .unwrap_or_else(|e| {
                        error!("Failed to convert position y to usize: {e}. Using 0 as default");
                        0
                    });

                send_gui_reply(reply_tx, GuiReply::WindowPosition { x: pos_x, y: pos_y });
            }
            WindowManipulation::ReportWindowSizeInPixels => {
                // `CSI 14 ; 2 t`: the OS window's inner size in physical pixels.
                let (width, height) = window_inner_physical_size(
                    facts.inner_rect,
                    facts.viewport_rect,
                    facts.pixels_per_point,
                );

                send_gui_reply(reply_tx, GuiReply::WindowSizePixels { height, width });
            }
            WindowManipulation::ReportRootWindowSizeInPixels => {
                // `CSI 15 t`: the screen. Where the monitor is not known, the
                // window's physical inner size stands in for it.
                let window = window_inner_physical_size(
                    facts.inner_rect,
                    facts.viewport_rect,
                    facts.pixels_per_point,
                );
                let native_ppp = facts
                    .native_pixels_per_point
                    .unwrap_or(facts.pixels_per_point);
                let (width, height) = screen_physical_size(facts.monitor_size, native_ppp, window);

                send_gui_reply(reply_tx, GuiReply::ScreenSizePixels { height, width });
            }
            // ReportWindowTextAreaSizeInPixels, ReportCharacterSizeInPixels,
            // ReportTerminalSizeInCharacters, and
            // ReportRootWindowSizeInCharacters are handled synchronously by the
            // PTY thread (TerminalHandler::handle_window_manipulation) so that
            // responses arrive in the same batch as DA1.  They never reach here.
            WindowManipulation::ReportWindowTextAreaSizeInPixels
            | WindowManipulation::ReportCharacterSizeInPixels
            | WindowManipulation::ReportTerminalSizeInCharacters
            | WindowManipulation::ReportRootWindowSizeInCharacters => {}
            WindowManipulation::ReportIconLabel => {
                send_gui_reply(reply_tx, GuiReply::IconLabel(icon_name.clone()));
            }
            WindowManipulation::ReportTitle => {
                let title = viewport_title(facts);
                send_gui_reply(reply_tx, GuiReply::WindowTitle(title));
            }
            WindowManipulation::SetTitleBarText(title) => {
                // Update the tab title for the tab bar display.
                tab_title.clone_from(&title);
                shell_set_title = true;
                // Set the window title bar to the active tab's title.
                effects.push(ViewportEffect::Command(ViewportCommand::Title(title)));
            }
            // The icon name is per pane and never displayed, so an inactive
            // pane stores it exactly as the active one does.
            WindowManipulation::SetIconName(name) => {
                *icon_name = name;
            }
            WindowManipulation::SaveWindowTitleToStack(target) => {
                let title = viewport_title(facts);
                title_stack.push(target, icon_name, &title);
            }
            // An empty stack restores nothing (xterm `xtermPopTitle`).
            WindowManipulation::RestoreWindowTitleFromStack(target) => {
                if let Some(labels) = title_stack.pop(target) {
                    if let Some(name) = labels.icon_name {
                        *icon_name = name;
                    }
                    if let Some(title) = labels.window_title {
                        tab_title.clone_from(&title);
                        effects.push(ViewportEffect::Command(ViewportCommand::Title(title)));
                        shell_set_title = true;
                    }
                }
            }
            // These are ignored. eGui doesn't give us a stacking order thing (that I can tell).
            // Refresh window is already happening because we ended up here.
            WindowManipulation::RefreshWindow
            | WindowManipulation::LowerWindowToBottomOfStackingOrder
            | WindowManipulation::RaiseWindowToTopOfStackingOrder => (),

            // OSC 52 clipboard set: write the decoded bytes to each location
            // named. Gated by [security] allow_clipboard_write: a dropped
            // write emits no toast and leaves the clipboard untouched. The
            // write itself, and its toast, wait for a caller with a window
            // handle: only it knows whether a location can be written.
            WindowManipulation::SetClipboard(selection, content) => {
                if clipboard_write_permitted(flags) {
                    osc52_events.writes.push(Osc52Write {
                        selection,
                        bytes: content,
                        origin,
                    });
                    osc52_events.write_order.push(WriteSource::Osc52);
                } else {
                    tracing::debug!(
                        "OSC 52 clipboard write ({} bytes) dropped by policy {:?} (pane active: {}, window focused: {})",
                        content.len(),
                        flags.clipboard_write,
                        flags.is_active,
                        flags.window_focused
                    );
                }
            }

            // Kitty clipboard write (OSC 5522) that the PTY thread finished
            // collecting. It follows the same `allow_clipboard_write` rule as
            // an OSC 52 write, with no prompt, but unlike OSC 52 the program
            // is answered: `EPERM` when the policy refuses, `EINVAL` when a
            // name is unusable. A permitted write waits for a caller with a
            // window handle, which answers it once the clipboard has taken the
            // data.
            WindowManipulation::SetClipboardContent {
                tag,
                location,
                data,
            } => {
                let admitted = if clipboard_write_permitted(flags) {
                    admit_write(reply_tx, tag.clone(), location, data)
                } else {
                    tracing::debug!(
                        "OSC 5522 clipboard write ({} bytes) dropped by policy {:?} (pane active: {}, window focused: {})",
                        data.total_bytes(),
                        flags.clipboard_write,
                        flags.is_active,
                        flags.window_focused
                    );
                    Err(KittyClipboardStatus::Eperm)
                };
                match admitted {
                    Ok(request) => {
                        osc52_events.kitty_writes.push(request);
                        osc52_events.write_order.push(WriteSource::Kitty);
                    }
                    Err(status) => {
                        send_gui_completion(
                            reply_tx,
                            GuiReply::KittyClipboardWrite { tag, status },
                        );
                    }
                }
            }

            // Kitty clipboard read (OSC 5522) the PTY thread allowed after
            // its own policy and consent checks. The read or listing is
            // asynchronous and needs a window handle, so it is queued and
            // answered, once, when every type has arrived.
            WindowManipulation::ReadClipboardContent {
                tag,
                location,
                request,
            } => {
                osc52_events
                    .kitty_reads
                    .push(KittyReadRequest::new(reply_tx, tag, location, request));
            }

            // OSC 52 clipboard query the PTY thread found permitted: read the
            // system clipboard. The read is asynchronous, so the query is
            // queued and answered when the text arrives.
            //
            // The PTY thread forwards a query only while its capabilities
            // allow the read, so the `else` branch is reached only when the
            // config was changed after that and the new capabilities have not
            // reached the PTY thread yet. It fails closed: the clipboard is not
            // read, and the application, whose query the PTY thread did not
            // answer, still gets its empty reply.
            WindowManipulation::QueryClipboard(sel, terminator) => {
                if flags.allow_clipboard_read {
                    for &location in sel.locations() {
                        osc52_events
                            .queries
                            .push(Osc52Query::new(reply_tx, location, terminator));
                    }
                } else {
                    tracing::debug!(
                        "OSC 52 query ({} locations) — blocked by security config",
                        sel.locations().len()
                    );
                    osc52_events.toasts.push(Osc52Toast {
                        event: Osc52ToastEvent::ReadBlocked,
                        origin,
                    });
                    for location in sel.locations() {
                        send_gui_reply(
                            reply_tx,
                            GuiReply::Clipboard {
                                selection: location.reply_selection().into(),
                                base64_payload: String::new(),
                                terminator,
                            },
                        );
                    }
                }
            }

            // OSC 52 clipboard query that policy denied. The PTY thread has
            // already written the empty reply in stream order, so this only
            // raises the "read blocked" toast and sends nothing.
            WindowManipulation::ClipboardReadDenied => {
                osc52_events.toasts.push(Osc52Toast {
                    event: Osc52ToastEvent::ReadBlocked,
                    origin,
                });
            }

            // Terminal bell: dispatch to the visual and/or audio paths based
            // on the user's [bell] mode.  `None` is a silent drop.  Audio is
            // a best-effort system beep (see `gui::platform::system_beep`).
            // In every non-None case, request OS taskbar attention when the
            // window is unfocused so the user notices even off-screen.
            WindowManipulation::Bell => {
                let visual = matches!(bell_mode, BellMode::Visual | BellMode::Both);
                let audio = matches!(bell_mode, BellMode::Audio | BellMode::Both);

                if visual {
                    *bell_active = true;
                    *bell_since = Some(Instant::now());
                }

                if audio {
                    super::platform::system_beep();
                }

                if (visual || audio) && !flags.window_focused {
                    effects.push(ViewportEffect::Command(
                        ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ),
                    ));
                }
            }

            // OSC 9 / OSC 777 desktop notification.  Collect into
            // the out-parameter; the caller in `app_impl::update()` (where
            // `self.config` and the toast stack are in scope) dispatches each
            // request through the `NotificationRouter`.
            WindowManipulation::Notification {
                kind,
                source,
                title,
                body,
            } => {
                notifications.push(NotificationRequest {
                    kind,
                    source: Some(source),
                    title,
                    body,
                    origin: Some(origin),
                });
            }
            // OSC 99 stateful notification. Collect for
            // post-loop routing in `app_impl::update()`, where `self.config`,
            // the toast stack, and the OSC 99 session maps on `FreminalGui`
            // are all borrowable. A `Weak` handle to the pane's reply sender
            // travels alongside the data so the post-loop router (and the
            // long-lived desktop-notification thread) can send reverse
            // reports back to the originating pane WITHOUT keeping its PTY
            // consumer alive: a strong `Sender` clone would hold the input
            // channel open after the pane closed.
            WindowManipulation::Notification99(data) => {
                osc99_requests.push(Osc99Request::Display(Box::new(Osc99DisplayRequest {
                    data: *data,
                    reply_tx: Arc::downgrade(reply_tx),
                    origin: flags.osc99.origin,
                    pane_state: flags.osc99.pane_state,
                })));
            }
            // OSC 99 app→terminal control sequence. Collected
            // alongside a `Weak` reply handle for the originating pane and
            // answered after the drain loop, in order with the frame's other
            // OSC 99 requests.
            WindowManipulation::Osc99Control { id, kind } => {
                osc99_requests.push(Osc99Request::Control(Osc99ControlRequest {
                    control: Osc99Control { id, kind },
                    reply_tx: Arc::downgrade(reply_tx),
                    origin: flags.osc99.origin,
                }));
            }
            // OSC 99 icon priming (`g=` with icon bytes and no text). Nothing
            // is displayed or answered; the caller stores the bytes in the
            // session's icon cache when it reaches this request in the
            // frame's ordered list, so a display after it that names the key
            // finds them.
            WindowManipulation::Osc99CacheIcon { key, data } => {
                osc99_requests.push(Osc99Request::PrimeIcon(Osc99IconPrime { key, data }));
            }
            // A protocol consent request. Queued in the owning window by the
            // caller, with a `Weak` path back to this pane so a closed pane's
            // PTY consumer is not kept alive. A window without focus asks the
            // OS for the user's attention, since the prompt cannot be seen
            // otherwise.
            WindowManipulation::RequestConsent {
                id,
                protocol,
                session,
            } => {
                consent_events.push(ConsentWireEvent::Request(ConsentArrival {
                    origin: flags.consent_origin,
                    reply: ReplyPath::new(reply_tx),
                    id,
                    protocol,
                    session,
                }));
                if !flags.window_focused {
                    effects.push(ViewportEffect::Command(
                        egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ),
                    ));
                }
            }
            // The emulator no longer needs an answer: the prompt goes without
            // one.
            WindowManipulation::WithdrawConsent(id) => {
                consent_events.push(ConsentWireEvent::Withdraw {
                    origin: flags.consent_origin,
                    id,
                });
            }
            // The pane refused image files and has not yet said so. Collected
            // with the consent events, which already carry the pane, and turned
            // into a toast after the drain.
            WindowManipulation::KittyFileImagesRefused(notice) => {
                consent_events.push(ConsentWireEvent::ImageFilesRefused {
                    origin: flags.consent_origin,
                    notice,
                });
            }
        }
    }
    shell_set_title
}

#[cfg(test)]
mod osc52_toast_text_tests {
    use super::{Osc52ToastEvent, osc52_toast_text};

    #[test]
    fn wrote_maps_to_clipboard_updated_with_byte_count() {
        let (title, detail) = osc52_toast_text(&Osc52ToastEvent::Wrote { bytes: 5 });
        assert_eq!(title, "Clipboard updated");
        let detail = detail.expect("write event should carry a detail message");
        assert!(
            detail.contains('5'),
            "detail should mention the byte count: {detail}"
        );
        // Privacy: the detail must never contain clipboard content, only the
        // byte count. This test can't prove a negative for arbitrary content,
        // but it does assert the message is the fixed template, not raw text.
        assert_eq!(detail, "An application copied 5 bytes to the clipboard.");
    }

    #[test]
    fn read_blocked_maps_to_blocked_title() {
        let (title, detail) = osc52_toast_text(&Osc52ToastEvent::ReadBlocked);
        assert_eq!(title, "Clipboard read blocked");
        assert!(detail.is_some());
    }
}

#[cfg(test)]
mod window_manipulation_reply_tests {
    use super::{
        FALLBACK_MONITOR_EXTENT, Osc52Events, Osc52Query, Osc52Toast, Osc52ToastEvent, Osc52Write,
        WindowManipFlags, WindowOpsPolicy, cells_to_points, clamp_move_target, clamp_resize_target,
        clipboard_write_permitted, handle_window_manipulation, is_mutating_window_op,
        monitor_bounds, physical_to_points, screen_physical_size, window_inner_physical_size,
    };
    use crate::gui::frame_drain::WindowFocus;
    use crate::gui::osc99::{
        Osc99ControlRequest, Osc99DisplayRequest, Osc99IconCache, Osc99IconPrime, Osc99Origin,
        Osc99PaneContext, Osc99PaneState, Osc99Request, PaneActivity, PaneKeyboardFocus,
        PaneVisibility, TabActivity, WindowMinimized, ZoomOcclusion,
    };
    use crate::gui::panes::{PaneId, PaneIdGenerator};
    use crate::gui::pty::WindowCommandBudget;
    use crate::gui::title_stack::{DEFAULT_WINDOW_LABEL, MAX_TITLE_STACK_DEPTH, TitleStack};
    use crate::gui::viewport_effects::{ViewportEffect, ViewportFacts};
    use freminal_common::buffer_states::osc_terminator::OscTerminator;
    use freminal_common::buffer_states::window_manipulation::{ResizeExtent, TitleStackTarget};
    use freminal_windowing::WindowId;
    use std::num::NonZeroUsize;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Weak};

    fn exact(value: usize) -> ResizeExtent {
        ResizeExtent::Exact(NonZeroUsize::new(value).unwrap())
    }

    use crossbeam_channel::{Receiver, Sender, unbounded};
    use freminal_common::buffer_states::osc99_notification::{
        Notification99Data, NotificationOccasion, NotificationUrgency, Osc99ActivationFocus,
        Osc99ActivationReporting, Osc99CloseReporting, Osc99ControlKind, Osc99Expiry, Osc99Sound,
    };
    use freminal_common::buffer_states::window_manipulation::{
        Osc52Location, Osc52Selection, WindowManipulation,
    };
    use freminal_common::config::{BellMode, ClipboardWritePolicy, SecurityConfig};
    use freminal_terminal_emulator::io::{
        GuiReply, InputEvent, KittyClipboardStatus, WindowCommand, WindowStateReport,
    };

    /// Everything [`handle_window_manipulation`] produced for one frame, plus
    /// the pane's reply handle so a test controls its lifetime.
    struct Drained {
        replies: Vec<GuiReply>,
        osc52_events: Vec<Osc52Toast>,
        /// The OSC 52 queries left to answer.
        osc52_queries: Vec<Osc52Query>,
        /// The OSC 52 writes left to carry out.
        osc52_writes: Vec<Osc52Write>,
        /// The kitty clipboard writes left to start.
        kitty_writes: Vec<crate::gui::kitty_clipboard::KittyWriteRequest>,
        /// The kitty clipboard reads left to start.
        kitty_reads: Vec<crate::gui::kitty_clipboard::KittyReadRequest>,
        /// Every OSC 99 request, in arrival order.
        osc99: Vec<Osc99Request>,
        /// The pane's only strong sender; dropping it models the pane closing.
        pane_handle: Arc<Sender<InputEvent>>,
    }

    impl Drained {
        /// The display requests, in arrival order.
        fn displays(&self) -> Vec<&Osc99DisplayRequest> {
            self.osc99
                .iter()
                .filter_map(|request| match request {
                    Osc99Request::Display(display) => Some(display.as_ref()),
                    Osc99Request::Control(_) | Osc99Request::PrimeIcon(_) => None,
                })
                .collect()
        }

        /// The control requests, in arrival order.
        fn controls(&self) -> Vec<&Osc99ControlRequest> {
            self.osc99
                .iter()
                .filter_map(|request| match request {
                    Osc99Request::Control(control) => Some(control),
                    Osc99Request::Display(_) | Osc99Request::PrimeIcon(_) => None,
                })
                .collect()
        }

        /// The icon primings, in arrival order.
        fn primes(&self) -> Vec<&Osc99IconPrime> {
            self.osc99
                .iter()
                .filter_map(|request| match request {
                    Osc99Request::PrimeIcon(prime) => Some(prime),
                    Osc99Request::Display(_) | Osc99Request::Control(_) => None,
                })
                .collect()
        }
    }

    /// Run [`handle_window_manipulation`] once over `commands` inside a real
    /// (headless) egui frame.
    ///
    /// Clipboard reads are denied (`allow_clipboard_read: false`, the default),
    /// so no test depends on the host clipboard.
    fn drain_commands(commands: Vec<WindowManipulation>) -> Drained {
        drain_commands_with(commands, test_osc99_context())
    }

    /// The window and pane of [`test_osc99_context`].
    fn test_origin() -> (WindowId, PaneId) {
        (WindowId::for_test(1), PaneId::first())
    }

    /// The OSC 99 context the plain [`drain_commands`] uses: window 1, the
    /// first pane, focused and visible.
    fn test_osc99_context() -> Osc99PaneContext {
        let mut ids = PaneIdGenerator::new(0);
        Osc99PaneContext {
            origin: Osc99Origin {
                window_id: WindowId::for_test(1),
                pane_id: ids.next_id(),
            },
            pane_state: Osc99PaneState::compute(
                WindowFocus::Focused,
                WindowMinimized::Restored,
                TabActivity::Active,
                PaneActivity::Active,
                ZoomOcclusion::NotOccluded,
            ),
        }
    }

    fn drain_commands_with(commands: Vec<WindowManipulation>, osc99: Osc99PaneContext) -> Drained {
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99,
        };
        drain_commands_with_flags(commands, &flags)
    }

    fn drain_commands_with_flags(
        commands: Vec<WindowManipulation>,
        flags: &WindowManipFlags,
    ) -> Drained {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, reply_rx): (_, Receiver<InputEvent>) = unbounded();
        let reply_tx = Arc::new(reply_tx);
        for cmd in commands {
            if let Err(e) = window_cmd_tx.send(WindowCommand::Report(cmd)) {
                panic!("send window command: {e}");
            }
        }

        let mut title_stack = TitleStack::new();
        let mut tab_title = String::new();
        let mut icon_name = DEFAULT_WINDOW_LABEL.to_owned();
        let mut bell_active = false;
        let mut bell_since = None;
        let mut notifications = Vec::new();
        let mut osc99_requests = Vec::new();
        let mut osc52_events = Osc52Events::default();
        let mut consent_events = Vec::new();

        let ctx = egui::Context::default();
        // No painter here, so the egui `TexturesDelta` drop-bomb must be
        // defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut effects = Vec::new();
            handle_window_manipulation(
                &ViewportFacts::from_ui(ui),
                &mut effects,
                &window_cmd_rx,
                &WindowCommandBudget::default(),
                &reply_tx,
                8,
                16,
                &mut title_stack,
                &mut tab_title,
                &mut icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                flags,
                &mut notifications,
                &mut osc99_requests,
                &mut osc52_events,
                &mut consent_events,
            );
            // A frame applies the effects it drained, so the egui output shows them.
            for effect in effects {
                effect.apply(ui.ctx());
            }
        });
        full_output.textures_delta.clear();

        let replies = reply_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::Reply(reply) => reply,
                other => panic!("expected InputEvent::Reply, got {other:?}"),
            })
            .collect();
        Drained {
            replies,
            osc52_events: osc52_events.toasts,
            osc52_queries: osc52_events.queries,
            osc52_writes: osc52_events.writes,
            kitty_writes: osc52_events.kitty_writes,
            kitty_reads: osc52_events.kitty_reads,
            osc99: osc99_requests,
            pane_handle: reply_tx,
        }
    }

    /// Whether the pane under test is the fully-active pane or a background one.
    #[derive(Clone, Copy)]
    enum PaneRole {
        Active,
        Background,
    }

    /// What one title frame produced: the viewport effects it applied and
    /// whether it reported a shell-set title.
    struct TitleFrame {
        effects: Vec<ViewportEffect>,
        shell_set_title: bool,
    }

    /// Run one frame of `commands` through `handle_window_manipulation` for a
    /// pane of the given `role`, mutating the caller's `title_stack`,
    /// `tab_title` and `icon_name` so state persists across frames.
    fn run_title_frame(
        commands: Vec<WindowManipulation>,
        role: PaneRole,
        title_stack: &mut TitleStack,
        tab_title: &mut String,
        icon_name: &mut String,
    ) -> TitleFrame {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, _reply_rx): (_, Receiver<InputEvent>) = unbounded();
        let reply_tx = Arc::new(reply_tx);
        for cmd in commands {
            if let Err(e) = window_cmd_tx.send(WindowCommand::Viewport(cmd)) {
                panic!("send window command: {e}");
            }
        }
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: matches!(role, PaneRole::Active),
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let mut bell_active = false;
        let mut bell_since = None;
        let mut notifications = Vec::new();
        let mut osc99_requests = Vec::new();
        let mut osc52_events = Osc52Events::default();
        let mut consent_events = Vec::new();

        let ctx = egui::Context::default();
        // No painter here: defuse the `TexturesDelta` drop-bomb (A2 in
        // EGUI_UPGRADE_ASSUMPTIONS.md).
        let mut frame = TitleFrame {
            effects: Vec::new(),
            shell_set_title: false,
        };
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut effects = Vec::new();
            frame.shell_set_title = handle_window_manipulation(
                &ViewportFacts::from_ui(ui),
                &mut effects,
                &window_cmd_rx,
                &WindowCommandBudget::default(),
                &reply_tx,
                8,
                16,
                title_stack,
                tab_title,
                icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                &flags,
                &mut notifications,
                &mut osc99_requests,
                &mut osc52_events,
                &mut consent_events,
            );
            // A frame applies the effects it drained, so the egui output shows them.
            for effect in effects {
                frame.effects.push(effect.clone());
                effect.apply(ui.ctx());
            }
        });
        full_output.textures_delta.clear();
        frame
    }

    /// Run one frame in which a pane of `role`, under `policy`, receives an
    /// OSC 52 set of `content`. Returns the toast events and every write the
    /// drain queued for the system clipboard.
    fn run_set_clipboard_frame(
        policy: ClipboardWritePolicy,
        role: PaneRole,
        focus: WindowFocus,
        content: &str,
    ) -> (Vec<Osc52Toast>, Vec<Osc52Write>) {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, _reply_rx): (_, Receiver<InputEvent>) = unbounded();
        let reply_tx = Arc::new(reply_tx);
        let command = WindowManipulation::SetClipboard(
            Osc52Selection::Clipboard,
            freminal_common::buffer_states::window_manipulation::Osc52Payload::new(
                content.as_bytes().to_vec(),
            ),
        );
        if let Err(e) = window_cmd_tx.send(WindowCommand::Report(command)) {
            panic!("send window command: {e}");
        }
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: policy,
            is_active: matches!(role, PaneRole::Active),
            window_focused: focus.is_focused(),
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let mut title_stack = TitleStack::new();
        let mut tab_title = String::new();
        let mut icon_name = DEFAULT_WINDOW_LABEL.to_owned();
        let mut bell_active = false;
        let mut bell_since = None;
        let mut notifications = Vec::new();
        let mut osc99_requests = Vec::new();
        let mut osc52_events = Osc52Events::default();
        let mut consent_events = Vec::new();

        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut effects = Vec::new();
            handle_window_manipulation(
                &ViewportFacts::from_ui(ui),
                &mut effects,
                &window_cmd_rx,
                &WindowCommandBudget::default(),
                &reply_tx,
                8,
                16,
                &mut title_stack,
                &mut tab_title,
                &mut icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                &flags,
                &mut notifications,
                &mut osc99_requests,
                &mut osc52_events,
                &mut consent_events,
            );
            // A frame applies the effects it drained, so the egui output shows them.
            for effect in effects {
                effect.apply(ui.ctx());
            }
        });
        full_output.textures_delta.clear();

        (osc52_events.toasts, osc52_events.writes)
    }

    /// Each drained command releases exactly one slot from its own class's
    /// outstanding count, whatever becomes of it afterwards
    /// (answered, refused by the window-ops policy, or ignored).
    ///
    /// The commands carry the classification production gives them:
    /// `post_event` in `pty.rs` makes `MinimizeWindow`, `SetTitleBarText` and
    /// `SetClipboard` Viewport commands; only the report queries are Reports.
    #[test]
    fn draining_releases_one_slot_per_command_from_its_own_class() {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, _reply_rx): (_, Receiver<InputEvent>) = unbounded();
        let reply_tx = Arc::new(reply_tx);
        for command in [
            WindowCommand::Report(WindowManipulation::ReportWindowState),
            // Refused by `WindowOpsPolicy::Refused`: still a drained command.
            WindowCommand::Viewport(WindowManipulation::MinimizeWindow),
            WindowCommand::Viewport(WindowManipulation::SetTitleBarText("t".to_owned())),
            WindowCommand::Viewport(WindowManipulation::SetClipboard(
                Osc52Selection::Clipboard,
                freminal_common::buffer_states::window_manipulation::Osc52Payload::new(
                    b"x".to_vec(),
                ),
            )),
        ] {
            window_cmd_tx.send(command).expect("send window command");
        }
        let budget = WindowCommandBudget::default();
        budget.reports.store(5, Ordering::Relaxed);
        budget.viewport.store(5, Ordering::Relaxed);
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::Off,
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let mut title_stack = TitleStack::new();
        let mut tab_title = String::new();
        let mut icon_name = DEFAULT_WINDOW_LABEL.to_owned();
        let mut bell_active = false;
        let mut bell_since = None;
        let mut notifications = Vec::new();
        let mut osc99_requests = Vec::new();
        let mut osc52_events = Osc52Events::default();
        let mut consent_events = Vec::new();

        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut effects = Vec::new();
            handle_window_manipulation(
                &ViewportFacts::from_ui(ui),
                &mut effects,
                &window_cmd_rx,
                &budget,
                &reply_tx,
                8,
                16,
                &mut title_stack,
                &mut tab_title,
                &mut icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                &flags,
                &mut notifications,
                &mut osc99_requests,
                &mut osc52_events,
                &mut consent_events,
            );
            // A frame applies the effects it drained, so the egui output shows them.
            for effect in effects {
                effect.apply(ui.ctx());
            }
        });
        full_output.textures_delta.clear();

        assert_eq!(
            budget.reports.load(Ordering::Relaxed),
            4,
            "one Report drained out of five outstanding"
        );
        assert_eq!(
            budget.viewport.load(Ordering::Relaxed),
            2,
            "three Viewport commands drained out of five outstanding"
        );
        assert!(window_cmd_rx.is_empty());
    }

    #[test]
    fn osc52_write_follows_the_clipboard_write_policy_for_every_pane_role_and_focus() {
        use ClipboardWritePolicy::{ActivePane, All, Off};
        use PaneRole::{Active, Background};
        use WindowFocus::{Focused, Unfocused};

        for (policy, role, focus, expect_write) in [
            (ActivePane, Active, Focused, true),
            // The active pane of an UNFOCUSED window must not write.
            (ActivePane, Active, Unfocused, false),
            (ActivePane, Background, Focused, false),
            (ActivePane, Background, Unfocused, false),
            (All, Active, Focused, true),
            (All, Active, Unfocused, true),
            (All, Background, Focused, true),
            (All, Background, Unfocused, true),
            (Off, Active, Focused, false),
            (Off, Active, Unfocused, false),
            (Off, Background, Focused, false),
            (Off, Background, Unfocused, false),
        ] {
            let (events, writes) = run_set_clipboard_frame(policy, role, focus, "payload");
            let label = format!("{policy:?} {} {focus:?}", role_name(role));
            if expect_write {
                assert_eq!(
                    writes,
                    [Osc52Write {
                        selection: Osc52Selection::Clipboard,
                        bytes:
                            freminal_common::buffer_states::window_manipulation::Osc52Payload::new(
                                b"payload".to_vec()
                            ),
                        origin: test_origin(),
                    }],
                    "{label}"
                );
                assert!(
                    events.is_empty(),
                    "{label}: the toast is raised where the write is carried out: {events:?}"
                );
            } else {
                assert!(writes.is_empty(), "{label}: clipboard written");
                assert!(
                    events.is_empty(),
                    "{label}: toast for a dropped write: {events:?}"
                );
            }
        }
    }

    /// A finished kitty clipboard write of one `text/plain` entry, tagged `id`.
    fn kitty_write_command(id: &str, mime: &str) -> WindowManipulation {
        use freminal_common::buffer_states::kitty_clipboard::{ClipboardLocation, RequestTag};
        use freminal_common::buffer_states::window_manipulation::KittyClipboardWriteData;
        WindowManipulation::SetClipboardContent {
            tag: RequestTag::sanitise(id.as_bytes()),
            location: ClipboardLocation::Clipboard,
            data: KittyClipboardWriteData::new(
                vec![(mime.to_owned(), b"payload".to_vec())],
                Vec::new(),
            ),
        }
    }

    fn kitty_write_answer(id: &str, status: KittyClipboardStatus) -> GuiReply {
        GuiReply::KittyClipboardWrite {
            tag: freminal_common::buffer_states::kitty_clipboard::RequestTag::sanitise(
                id.as_bytes(),
            ),
            status,
        }
    }

    #[test]
    fn draining_kitty_clipboard_commands_logs_none_of_the_data_or_type_names() {
        use freminal_common::buffer_states::kitty_clipboard::{
            ClipboardBytes, ClipboardLocation, RequestTag,
        };
        use freminal_common::buffer_states::window_manipulation::{
            KittyClipboardReadRequest, KittyClipboardWriteData,
        };

        let commands = || {
            vec![
                WindowManipulation::SetClipboardContent {
                    tag: RequestTag::sanitise(b"w1"),
                    location: ClipboardLocation::Clipboard,
                    data: KittyClipboardWriteData::new(
                        vec![("x-marker/type".to_owned(), b"MARKERDATA".to_vec())],
                        vec![("x-marker/alias".to_owned(), "x-marker/type".to_owned())],
                    ),
                },
                WindowManipulation::ReadClipboardContent {
                    tag: RequestTag::sanitise(b"r1"),
                    location: ClipboardLocation::Clipboard,
                    request: KittyClipboardReadRequest::Types(vec![ClipboardBytes::new(
                        b"x-marker/type".to_vec(),
                    )]),
                },
            ]
        };
        let mut logged = Vec::new();
        for policy in [ClipboardWritePolicy::Off, ClipboardWritePolicy::ActivePane] {
            let flags = flags_for(policy, PaneRole::Active, WindowFocus::Focused);
            logged.extend(freminal_terminal_emulator::log_capture::capture(|| {
                let _ = drain_commands_with_flags(commands(), &flags);
            }));
        }
        assert!(
            logged
                .iter()
                .any(|(_, message)| message.contains("dropped by policy")),
            "the refused write is logged: {logged:?}"
        );
        for (level, message) in &logged {
            for marker in ["MARKER", "x-marker", "TUFSS0VS"] {
                assert!(
                    !message.contains(marker),
                    "{level} log holds {marker:?}: {message}"
                );
            }
        }
    }

    fn flags_for(
        policy: ClipboardWritePolicy,
        role: PaneRole,
        focus: WindowFocus,
    ) -> WindowManipFlags {
        WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: policy,
            is_active: matches!(role, PaneRole::Active),
            window_focused: focus.is_focused(),
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        }
    }

    #[test]
    fn kitty_clipboard_write_follows_the_clipboard_write_policy_and_a_refusal_is_eperm() {
        use ClipboardWritePolicy::{ActivePane, All, Off};
        use PaneRole::{Active, Background};
        use WindowFocus::{Focused, Unfocused};

        // The same table the OSC 52 write follows: one rule for both.
        for (policy, role, focus, permitted) in [
            (ActivePane, Active, Focused, true),
            (ActivePane, Active, Unfocused, false),
            (ActivePane, Background, Focused, false),
            (ActivePane, Background, Unfocused, false),
            (All, Active, Focused, true),
            (All, Active, Unfocused, true),
            (All, Background, Focused, true),
            (All, Background, Unfocused, true),
            (Off, Active, Focused, false),
            (Off, Active, Unfocused, false),
            (Off, Background, Focused, false),
            (Off, Background, Unfocused, false),
        ] {
            let drained = drain_commands_with_flags(
                vec![kitty_write_command("k1", "text/plain")],
                &flags_for(policy, role, focus),
            );
            let label = format!("{policy:?} {} {focus:?}", role_name(role));
            if permitted {
                assert_eq!(drained.kitty_writes.len(), 1, "{label}: queued");
                assert!(drained.replies.is_empty(), "{label}: answered early");
            } else {
                assert!(drained.kitty_writes.is_empty(), "{label}: written");
                assert_eq!(
                    drained.replies,
                    [kitty_write_answer("k1", KittyClipboardStatus::Eperm)],
                    "{label}"
                );
            }
            assert!(
                drained.osc52_writes.is_empty(),
                "{label}: an OSC 5522 write is not an OSC 52 write"
            );
        }
    }

    #[test]
    fn a_kitty_clipboard_read_is_queued_for_a_caller_with_a_handle_and_not_answered_early() {
        use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
        use freminal_common::buffer_states::window_manipulation::KittyClipboardReadRequest;

        let drained = drain_commands(vec![WindowManipulation::ReadClipboardContent {
            tag: None,
            location: ClipboardLocation::Primary,
            request: KittyClipboardReadRequest::List,
        }]);
        assert_eq!(drained.kitty_reads.len(), 1);
        assert_eq!(drained.replies, vec![]);
        assert!(drained.kitty_writes.is_empty());
        assert!(drained.osc52_queries.is_empty(), "not an OSC 52 query");
    }

    #[test]
    fn a_kitty_clipboard_write_with_an_unusable_name_is_einval_even_when_permitted() {
        let drained = drain_commands_with_flags(
            vec![kitty_write_command("k2", "not a mime")],
            &flags_for(
                ClipboardWritePolicy::All,
                PaneRole::Active,
                WindowFocus::Focused,
            ),
        );
        assert!(drained.kitty_writes.is_empty());
        assert_eq!(
            drained.replies,
            [kitty_write_answer("k2", KittyClipboardStatus::Einval)]
        );
    }

    const fn role_name(role: PaneRole) -> &'static str {
        match role {
            PaneRole::Active => "active pane",
            PaneRole::Background => "background pane",
        }
    }

    #[test]
    fn clipboard_write_permitted_truth_table() {
        // (policy, pane is fully active, window focused, expected)
        for (policy, is_active, window_focused, expected) in [
            (ClipboardWritePolicy::ActivePane, true, true, true),
            (ClipboardWritePolicy::ActivePane, true, false, false),
            (ClipboardWritePolicy::ActivePane, false, true, false),
            (ClipboardWritePolicy::ActivePane, false, false, false),
            (ClipboardWritePolicy::All, true, true, true),
            (ClipboardWritePolicy::All, true, false, true),
            (ClipboardWritePolicy::All, false, true, true),
            (ClipboardWritePolicy::All, false, false, true),
            (ClipboardWritePolicy::Off, true, true, false),
            (ClipboardWritePolicy::Off, true, false, false),
            (ClipboardWritePolicy::Off, false, true, false),
            (ClipboardWritePolicy::Off, false, false, false),
        ] {
            let flags = WindowManipFlags {
                allow_clipboard_read: false,
                clipboard_write: policy,
                is_active,
                window_focused,
                is_only_pane: true,
                window_ops: WindowOpsPolicy::Refused,
                consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
                osc99: test_osc99_context(),
            };
            assert_eq!(
                clipboard_write_permitted(&flags),
                expected,
                "{policy:?} active={is_active} focused={window_focused}"
            );
        }
    }

    /// The labels one pane carries across frames in these tests.
    struct PaneLabels {
        title_stack: TitleStack,
        tab_title: String,
        icon_name: String,
    }

    impl PaneLabels {
        fn new() -> Self {
            Self {
                title_stack: TitleStack::new(),
                tab_title: String::new(),
                icon_name: DEFAULT_WINDOW_LABEL.to_owned(),
            }
        }

        fn run(&mut self, commands: Vec<WindowManipulation>, role: PaneRole) -> TitleFrame {
            run_title_frame(
                commands,
                role,
                &mut self.title_stack,
                &mut self.tab_title,
                &mut self.icon_name,
            )
        }
    }

    const SAVE_BOTH: WindowManipulation =
        WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::Both);
    const RESTORE_BOTH: WindowManipulation =
        WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::Both);

    #[test]
    fn background_pane_title_stack_is_bounded_and_restores_newest_first() {
        let mut labels = PaneLabels::new();
        // A background pane saves its own tab title; vary it per push so the
        // eviction order is observable.
        let mut commands = Vec::new();
        for i in 0..5000 {
            commands.push(WindowManipulation::SetTitleBarText(format!("t{i}")));
            commands.push(SAVE_BOTH);
        }
        labels.run(commands, PaneRole::Background);
        assert_eq!(labels.title_stack.len(), MAX_TITLE_STACK_DEPTH);

        for i in (4990..5000).rev() {
            labels.run(vec![RESTORE_BOTH], PaneRole::Background);
            assert_eq!(labels.tab_title, format!("t{i}"));
        }
        assert!(labels.title_stack.is_empty());
        let frame = labels.run(vec![RESTORE_BOTH], PaneRole::Background);
        assert_eq!(
            labels.tab_title, "t4990",
            "xterm's xtermPopTitle: an empty stack restores nothing"
        );
        assert!(!frame.shell_set_title);
    }

    #[test]
    fn active_pane_title_stack_is_bounded_and_restores_newest_first() {
        let mut labels = PaneLabels::new();
        // The active pane saves the viewport title, which cannot change within
        // a frame; seed 10 distinct, observable entries first via the
        // pre-populated stack, then overflow it.
        for i in 0..MAX_TITLE_STACK_DEPTH {
            labels
                .title_stack
                .push(TitleStackTarget::Both, "icon", &format!("old{i}"));
        }
        labels.run(vec![SAVE_BOTH; 5000], PaneRole::Active);
        assert_eq!(labels.title_stack.len(), MAX_TITLE_STACK_DEPTH);

        // Every pre-seeded entry was evicted by the newer saves.
        for _ in 0..MAX_TITLE_STACK_DEPTH {
            labels.run(vec![RESTORE_BOTH], PaneRole::Active);
            assert_eq!(labels.tab_title, "Freminal");
        }
        assert!(labels.title_stack.is_empty());
    }

    /// xterm ctlseqs: OSC 1 changes the icon name only. It must leave the tab
    /// title alone and not count as a shell-set title, for the active pane
    /// and for a background one.
    #[test]
    fn set_icon_name_leaves_the_tab_title_alone() {
        for role in [PaneRole::Active, PaneRole::Background] {
            let mut labels = PaneLabels::new();
            labels.tab_title = "shell".to_owned();
            labels.run(
                vec![WindowManipulation::SetIconName("icon".to_owned())],
                role,
            );
            assert_eq!(labels.tab_title, "shell");
            assert_eq!(labels.icon_name, "icon");
        }
    }

    /// `CSI 22 ; 1 t` saves the icon name only and `CSI 22 ; 2 t` the title
    /// only; each restore puts back only the label it names.
    #[test]
    fn title_stack_saves_and_restores_icon_name_and_title_independently() {
        for role in [PaneRole::Active, PaneRole::Background] {
            let mut labels = PaneLabels::new();
            labels.tab_title = "title-0".to_owned();
            labels.run(
                vec![
                    WindowManipulation::SetIconName("icon-0".to_owned()),
                    WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::IconName),
                    WindowManipulation::SetIconName("icon-1".to_owned()),
                    WindowManipulation::SetTitleBarText("title-1".to_owned()),
                ],
                role,
            );
            labels.run(
                vec![WindowManipulation::RestoreWindowTitleFromStack(
                    TitleStackTarget::WindowTitle,
                )],
                role,
            );
            assert_eq!(
                labels.tab_title, "title-1",
                "the entry saved no title and no older one did: title unchanged"
            );
            assert_eq!(labels.icon_name, "icon-1", "Ps 2 restores no icon name");
            assert!(labels.title_stack.is_empty(), "the pop consumed the entry");

            labels.run(
                vec![
                    WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::IconName),
                    WindowManipulation::SetIconName("icon-2".to_owned()),
                    WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::IconName),
                ],
                role,
            );
            assert_eq!(labels.icon_name, "icon-1");
            assert_eq!(labels.tab_title, "title-1");
        }
    }

    /// Restoring from an empty stack changes neither label, sets no window
    /// title and reports no shell-set title, whatever `Ps` names: xterm's
    /// `xtermPopTitle` returns false and the restore does nothing.
    #[test]
    fn restore_from_an_empty_stack_changes_nothing() {
        for role in [PaneRole::Active, PaneRole::Background] {
            for target in [
                TitleStackTarget::Both,
                TitleStackTarget::IconName,
                TitleStackTarget::WindowTitle,
            ] {
                let mut labels = PaneLabels::new();
                labels.tab_title = "shell".to_owned();
                labels.icon_name = "icon".to_owned();
                let frame = labels.run(
                    vec![WindowManipulation::RestoreWindowTitleFromStack(target)],
                    role,
                );
                assert_eq!(labels.tab_title, "shell", "{target:?}");
                assert_eq!(labels.icon_name, "icon", "{target:?}");
                assert!(frame.effects.is_empty(), "{target:?}: {:?}", frame.effects);
                assert!(!frame.shell_set_title, "{target:?}");
            }
        }
    }

    /// The replies and OSC 52 toast events from one frame.
    fn run_commands(commands: Vec<WindowManipulation>) -> (Vec<GuiReply>, Vec<Osc52Toast>) {
        let drained = drain_commands(commands);
        (drained.replies, drained.osc52_events)
    }

    fn sample_notification() -> Notification99Data {
        Notification99Data {
            id: Some("n1".to_owned()),
            title: "Title".to_owned(),
            body: None,
            icon_data: None,
            icon_names: Vec::new(),
            icon_cache_key: None,
            buttons: Vec::new(),
            activation_reporting: Osc99ActivationReporting::Silent,
            activation_focus: Osc99ActivationFocus::Focus,
            close_reporting: Osc99CloseReporting::Silent,
            urgency: NotificationUrgency::Normal,
            occasion: NotificationOccasion::Always,
            sound: Osc99Sound::System,
            app_name: None,
            notification_types: Vec::new(),
            expiry: Osc99Expiry::OsDefault,
        }
    }

    #[test]
    fn osc99_requests_carry_the_panes_origin_and_state() {
        let mut ids = PaneIdGenerator::new(7);
        let osc99 = Osc99PaneContext {
            origin: Osc99Origin {
                window_id: WindowId::for_test(42),
                pane_id: ids.next_id(),
            },
            pane_state: Osc99PaneState {
                focus: PaneKeyboardFocus::Unfocused,
                visibility: PaneVisibility::Hidden,
            },
        };
        let drained = drain_commands_with(
            vec![
                WindowManipulation::Notification99(Box::new(sample_notification())),
                WindowManipulation::Osc99Control {
                    id: "n1".to_owned(),
                    kind: Osc99ControlKind::Close,
                },
            ],
            osc99,
        );

        let (displays, controls) = (drained.displays(), drained.controls());
        assert_eq!(displays.len(), 1);
        assert_eq!(displays[0].origin, osc99.origin);
        assert_eq!(displays[0].pane_state, osc99.pane_state);
        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].origin, osc99.origin);
    }

    #[test]
    fn osc99_requests_of_every_kind_are_collected_in_arrival_order() {
        let drained = drain_commands(vec![
            WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![1],
            },
            WindowManipulation::Notification99(Box::new(sample_notification())),
            WindowManipulation::Osc99Control {
                id: "n1".to_owned(),
                kind: Osc99ControlKind::Close,
            },
            WindowManipulation::Notification99(Box::new(sample_notification())),
            WindowManipulation::Osc99Control {
                id: "n1".to_owned(),
                kind: Osc99ControlKind::Alive,
            },
        ]);

        let shape: Vec<&str> = drained
            .osc99
            .iter()
            .map(|request| match request {
                Osc99Request::Display(_) => "display",
                Osc99Request::Control(_) => "control",
                Osc99Request::PrimeIcon(_) => "prime",
            })
            .collect();
        assert_eq!(
            shape,
            ["prime", "display", "control", "display", "control"],
            "one ordered list: the order between kinds is the order the pane emitted them"
        );
    }

    #[test]
    fn osc99_cache_icon_is_collected_and_reaches_the_icon_cache() {
        let drained = drain_commands(vec![
            WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![1, 2, 3],
            },
            // A later priming under the same key replaces the earlier bytes.
            WindowManipulation::Osc99CacheIcon {
                key: "other".to_owned(),
                data: vec![9],
            },
            WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![4, 5],
            },
        ]);
        assert_eq!(
            drained.primes(),
            [
                &Osc99IconPrime {
                    key: "k".to_owned(),
                    data: vec![1, 2, 3]
                },
                &Osc99IconPrime {
                    key: "other".to_owned(),
                    data: vec![9]
                },
                &Osc99IconPrime {
                    key: "k".to_owned(),
                    data: vec![4, 5]
                },
            ],
            "priming is collected in arrival order"
        );
        assert!(drained.displays().is_empty());
        assert!(drained.controls().is_empty());
        assert!(drained.replies.is_empty(), "priming is never answered");

        let mut cache = Osc99IconCache::default();
        for prime in drained.primes() {
            prime.clone().store_in(&mut cache);
        }
        assert_eq!(cache.get("k"), Some([4u8, 5].as_slice()));
        assert_eq!(cache.get("other"), Some([9u8].as_slice()));
        assert_eq!(cache.get("missing"), None);
    }

    #[test]
    fn osc99_handles_stop_upgrading_once_the_pane_handle_drops() {
        let drained = drain_commands(vec![
            WindowManipulation::Notification99(Box::new(sample_notification())),
            WindowManipulation::Osc99Control {
                id: "n1".to_owned(),
                kind: Osc99ControlKind::Alive,
            },
        ]);
        assert_eq!(drained.displays().len(), 1);
        assert_eq!(drained.controls().len(), 1);
        assert!(
            drained.replies.is_empty(),
            "OSC 99 commands are routed, not answered, here"
        );

        let notification_handle = Weak::clone(&drained.displays()[0].reply_tx);
        let control_handle = Weak::clone(&drained.controls()[0].reply_tx);

        // While the pane lives, the collected handles reach its input channel.
        assert!(notification_handle.upgrade().is_some());
        assert!(control_handle.upgrade().is_some());

        // The pane closing drops its only strong handle: a collected handle
        // must not keep the PTY consumer's channel open.
        let Drained { pane_handle, .. } = drained;
        drop(pane_handle);
        assert!(notification_handle.upgrade().is_none());
        assert!(control_handle.upgrade().is_none());
    }

    #[test]
    fn report_title_replies_through_input_channel() {
        let (replies, _) = run_commands(vec![WindowManipulation::ReportTitle]);
        // A default egui context has no viewport title, so the handler falls
        // back to "Freminal".
        assert_eq!(replies, vec![GuiReply::WindowTitle("Freminal".to_owned())]);
    }

    #[test]
    fn report_icon_label_replies_through_input_channel() {
        let (replies, _) = run_commands(vec![WindowManipulation::ReportIconLabel]);
        // Before any OSC 0 / 1 the icon name is the window's initial title.
        assert_eq!(replies, vec![GuiReply::IconLabel("Freminal".to_owned())]);
    }

    /// `CSI 20 t` reports the icon name, not the window title: a title set by
    /// OSC 2 does not change it, and one set by OSC 1 does.
    #[test]
    fn report_icon_label_answers_the_icon_name() {
        let (replies, _) = run_commands(vec![
            WindowManipulation::SetTitleBarText("title".to_owned()),
            WindowManipulation::ReportIconLabel,
            WindowManipulation::SetIconName("icon".to_owned()),
            WindowManipulation::ReportIconLabel,
        ]);
        assert_eq!(
            replies,
            vec![
                GuiReply::IconLabel("Freminal".to_owned()),
                GuiReply::IconLabel("icon".to_owned()),
            ]
        );
    }

    #[test]
    fn report_window_state_replies_normal_when_not_minimized() {
        let (replies, _) = run_commands(vec![WindowManipulation::ReportWindowState]);
        assert_eq!(
            replies,
            vec![GuiReply::WindowState(WindowStateReport::Normal)]
        );
    }

    #[test]
    fn clipboard_read_denied_raises_the_toast_and_sends_no_reply() {
        // The PTY thread has already written the empty reply in stream
        // order; a second one from the GUI would be a duplicate OSC 52 answer.
        let drained = drain_commands(vec![WindowManipulation::ClipboardReadDenied]);
        assert!(
            drained.replies.is_empty(),
            "the GUI must not answer a denied query: {:?}",
            drained.replies
        );
        assert!(
            matches!(
                drained.osc52_events.as_slice(),
                [Osc52Toast {
                    event: Osc52ToastEvent::ReadBlocked,
                    ..
                }]
            ),
            "a denied read must still surface the blocked toast: {:?}",
            drained.osc52_events
        );
        assert!(drained.osc52_queries.is_empty());
    }

    #[test]
    fn a_forwarded_query_is_answered_empty_when_the_gui_config_no_longer_allows_it() {
        // A query forwarded under the PTY thread's old capabilities, reaching
        // the GUI after the config turned the read off: nothing is read, and
        // the application still gets its one empty reply.
        let (replies, events) = run_commands(vec![WindowManipulation::QueryClipboard(
            Osc52Selection::Clipboard,
            OscTerminator::St,
        )]);
        assert_eq!(
            replies,
            vec![GuiReply::Clipboard {
                selection: "c".into(),
                base64_payload: String::new(),
                terminator: OscTerminator::St,
            }]
        );
        assert!(
            matches!(
                events.as_slice(),
                [Osc52Toast {
                    event: Osc52ToastEvent::ReadBlocked,
                    ..
                }]
            ),
            "a denied read must still surface the blocked toast: {events:?}"
        );
    }

    #[test]
    fn a_blocked_clipboard_query_gets_one_empty_reply_per_location_and_logs_a_count() {
        let mut replies = Vec::new();
        let logged = freminal_terminal_emulator::log_capture::capture(|| {
            replies = run_commands(vec![WindowManipulation::QueryClipboard(
                Osc52Selection::PrimaryThenClipboard,
                OscTerminator::St,
            )])
            .0;
        });

        assert_eq!(
            replies,
            vec![
                GuiReply::Clipboard {
                    selection: "p".into(),
                    base64_payload: String::new(),
                    terminator: OscTerminator::St,
                },
                GuiReply::Clipboard {
                    selection: "c".into(),
                    base64_payload: String::new(),
                    terminator: OscTerminator::St,
                },
            ]
        );
        assert!(
            logged
                .iter()
                .any(|(_, text)| text.contains("OSC 52 query (2 locations)")),
            "the blocked query is still logged: {logged:?}"
        );
    }

    #[test]
    fn a_permitted_clipboard_query_is_queued_not_answered_in_the_drain() {
        let flags = WindowManipFlags {
            allow_clipboard_read: true,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let drained = drain_commands_with_flags(
            vec![WindowManipulation::QueryClipboard(
                Osc52Selection::Clipboard,
                OscTerminator::St,
            )],
            &flags,
        );
        // The read is asynchronous: the reply is sent when the text arrives,
        // not by the drain, and a permitted read raises no blocked toast.
        assert!(drained.replies.is_empty(), "{:?}", drained.replies);
        assert_eq!(drained.osc52_events, []);
        assert_eq!(drained.osc52_queries.len(), 1);
        let query = &drained.osc52_queries[0];
        assert_eq!(query.location, Osc52Location::Clipboard);
        // The query follows the pane's reply channel without owning it.
        assert!(query.reply.upgrade().is_some());
        drop(drained.pane_handle);
        assert!(query.reply.upgrade().is_none());
    }

    #[test]
    fn a_blocked_bel_query_is_answered_with_a_bel_terminator_per_location() {
        let replies = run_commands(vec![WindowManipulation::QueryClipboard(
            Osc52Selection::PrimaryThenClipboard,
            OscTerminator::Bel,
        )])
        .0;
        assert_eq!(
            replies,
            vec![
                GuiReply::Clipboard {
                    selection: "p".into(),
                    base64_payload: String::new(),
                    terminator: OscTerminator::Bel,
                },
                GuiReply::Clipboard {
                    selection: "c".into(),
                    base64_payload: String::new(),
                    terminator: OscTerminator::Bel,
                },
            ]
        );
    }

    #[test]
    fn a_permitted_bel_query_is_queued_with_its_terminator_for_every_location() {
        let flags = WindowManipFlags {
            allow_clipboard_read: true,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let drained = drain_commands_with_flags(
            vec![WindowManipulation::QueryClipboard(
                Osc52Selection::PrimaryThenClipboard,
                OscTerminator::Bel,
            )],
            &flags,
        );
        let terminators: Vec<OscTerminator> = drained
            .osc52_queries
            .iter()
            .map(|query| query.terminator)
            .collect();
        assert_eq!(terminators, [OscTerminator::Bel, OscTerminator::Bel]);
    }

    #[test]
    fn a_permitted_query_naming_two_locations_is_queued_once_per_location_in_order() {
        let flags = WindowManipFlags {
            allow_clipboard_read: true,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let drained = drain_commands_with_flags(
            vec![WindowManipulation::QueryClipboard(
                Osc52Selection::PrimaryThenClipboard,
                OscTerminator::St,
            )],
            &flags,
        );
        let locations: Vec<Osc52Location> = drained
            .osc52_queries
            .iter()
            .map(|query| query.location)
            .collect();
        assert_eq!(
            locations,
            [Osc52Location::Primary, Osc52Location::Clipboard]
        );
    }

    #[test]
    fn a_two_location_write_is_queued_with_its_selection_and_bytes_untouched() {
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::All,
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let binary = freminal_common::buffer_states::window_manipulation::Osc52Payload::new(vec![
            0xff, 0x00, 0xfe,
        ]);
        let drained = drain_commands_with_flags(
            vec![WindowManipulation::SetClipboard(
                Osc52Selection::ClipboardThenPrimary,
                binary.clone(),
            )],
            &flags,
        );
        assert_eq!(
            drained.osc52_writes,
            [Osc52Write {
                selection: Osc52Selection::ClipboardThenPrimary,
                bytes: binary,
                origin: test_origin(),
            }]
        );
    }

    #[test]
    fn replies_arrive_in_command_order() {
        let (replies, _) = run_commands(vec![
            WindowManipulation::ReportWindowState,
            WindowManipulation::ReportTitle,
        ]);
        assert_eq!(
            replies,
            vec![
                GuiReply::WindowState(WindowStateReport::Normal),
                GuiReply::WindowTitle("Freminal".to_owned()),
            ]
        );
    }

    // ── XTWINOPS gating and clamping ──────────────

    /// Every [`WindowManipulation`] variant with whether it is a mutating
    /// window operation.  Kept in step with the exhaustive match in
    /// `is_mutating_window_op`: a new variant fails to compile there first.
    fn every_variant_with_mutating_flag() -> Vec<(WindowManipulation, bool)> {
        use freminal_common::buffer_states::osc::OscNotifySource;
        use freminal_common::buffer_states::window_manipulation::NotificationKind;
        vec![
            (WindowManipulation::DeIconifyWindow, true),
            (WindowManipulation::MinimizeWindow, true),
            (WindowManipulation::MoveWindow(1, 2), true),
            (
                WindowManipulation::ResizeWindow {
                    height: exact(1),
                    width: exact(2),
                },
                true,
            ),
            (WindowManipulation::RaiseWindowToTopOfStackingOrder, false),
            (
                WindowManipulation::LowerWindowToBottomOfStackingOrder,
                false,
            ),
            (WindowManipulation::RefreshWindow, false),
            (
                WindowManipulation::ResizeWindowToLinesAndColumns {
                    rows: exact(1),
                    columns: exact(2),
                },
                true,
            ),
            (WindowManipulation::MaximizeWindow, true),
            (WindowManipulation::RestoreNonMaximizedWindow, true),
            (WindowManipulation::NotFullScreen, true),
            (WindowManipulation::FullScreen, true),
            (WindowManipulation::ToggleFullScreen, true),
            (WindowManipulation::ReportWindowState, false),
            (WindowManipulation::ReportWindowPositionWholeWindow, false),
            (WindowManipulation::ReportWindowPositionTextArea, false),
            (WindowManipulation::ReportWindowSizeInPixels, false),
            (WindowManipulation::ReportWindowTextAreaSizeInPixels, false),
            (WindowManipulation::ReportRootWindowSizeInPixels, false),
            (WindowManipulation::ReportCharacterSizeInPixels, false),
            (WindowManipulation::ReportTerminalSizeInCharacters, false),
            (WindowManipulation::ReportRootWindowSizeInCharacters, false),
            (WindowManipulation::ReportIconLabel, false),
            (WindowManipulation::ReportTitle, false),
            (WindowManipulation::SetTitleBarText("t".to_owned()), false),
            (SAVE_BOTH, false),
            (WindowManipulation::SetIconName("i".to_owned()), false),
            (RESTORE_BOTH, false),
            (
                WindowManipulation::SetClipboard(
                    Osc52Selection::Clipboard,
                    freminal_common::buffer_states::window_manipulation::Osc52Payload::new(
                        b"x".to_vec(),
                    ),
                ),
                false,
            ),
            (
                WindowManipulation::QueryClipboard(
                    Osc52Selection::Clipboard,
                    OscTerminator::St,
                ),
                false,
            ),
            (WindowManipulation::ClipboardReadDenied, false),
            (
                WindowManipulation::KittyFileImagesRefused(
                    freminal_common::buffer_states::window_manipulation::ImageRefusalNotice::Blocked,
                ),
                false,
            ),
            (WindowManipulation::Bell, false),
            (
                WindowManipulation::Notification {
                    kind: NotificationKind::OscText,
                    source: OscNotifySource::Osc9,
                    title: None,
                    body: "b".to_owned(),
                },
                false,
            ),
            (
                WindowManipulation::Notification99(Box::new(sample_notification())),
                false,
            ),
            (
                WindowManipulation::Osc99Control {
                    id: "n1".to_owned(),
                    kind: Osc99ControlKind::Close,
                },
                false,
            ),
            (
                WindowManipulation::Osc99CacheIcon {
                    key: "k".to_owned(),
                    data: vec![1],
                },
                false,
            ),
        ]
    }

    #[test]
    fn is_mutating_window_op_classifies_every_variant() {
        for (op, expected) in every_variant_with_mutating_flag() {
            assert_eq!(is_mutating_window_op(&op), expected, "{op:?}");
        }
    }

    #[test]
    fn window_ops_policy_follows_the_security_config() {
        let mut security = SecurityConfig::default();
        assert_eq!(
            WindowOpsPolicy::from_security(&security),
            WindowOpsPolicy::Refused,
            "window operations must be refused by default"
        );
        security.allow_window_ops = true;
        assert_eq!(
            WindowOpsPolicy::from_security(&security),
            WindowOpsPolicy::Allowed
        );
    }

    /// Run `commands` for a pane through one headless frame under `policy` and
    /// return every viewport command egui was asked to send, plus the replies.
    /// The window's inner size in the frames [`run_window_op_frame`] runs.
    const TEST_INNER_SIZE: egui::Vec2 = egui::Vec2::new(800.0, 600.0);

    fn run_window_op_frame(
        commands: Vec<WindowManipulation>,
        policy: WindowOpsPolicy,
        monitor_size: Option<egui::Vec2>,
    ) -> (Vec<egui::ViewportCommand>, Vec<GuiReply>) {
        run_scaled_window_op_frame(commands, policy, monitor_size, None)
    }

    /// [`run_window_op_frame`] on a window whose monitor scale factor is
    /// `native_pixels_per_point` (egui's default, 1, when `None`).
    fn run_scaled_window_op_frame(
        commands: Vec<WindowManipulation>,
        policy: WindowOpsPolicy,
        monitor_size: Option<egui::Vec2>,
        native_pixels_per_point: Option<f32>,
    ) -> (Vec<egui::ViewportCommand>, Vec<GuiReply>) {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, reply_rx): (_, Receiver<InputEvent>) = unbounded();
        let reply_tx = Arc::new(reply_tx);
        for cmd in commands {
            if let Err(e) = window_cmd_tx.send(WindowCommand::Viewport(cmd)) {
                panic!("send window command: {e}");
            }
        }
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: policy,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: test_osc99_context(),
        };
        let mut title_stack = TitleStack::new();
        let mut tab_title = String::new();
        let mut icon_name = DEFAULT_WINDOW_LABEL.to_owned();
        let mut bell_active = false;
        let mut bell_since = None;
        let mut notifications = Vec::new();
        let mut osc99_requests = Vec::new();
        let mut osc52_events = Osc52Events::default();
        let mut consent_events = Vec::new();

        let mut raw = egui::RawInput::default();
        let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.monitor_size = monitor_size;
        viewport.native_pixels_per_point = native_pixels_per_point;
        viewport.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, TEST_INNER_SIZE));
        let ctx = egui::Context::default();
        // No painter here: defuse the `TexturesDelta` drop-bomb (A2 in
        // EGUI_UPGRADE_ASSUMPTIONS.md).
        let mut full_output = ctx.run_ui(raw, |ui| {
            let mut effects = Vec::new();
            handle_window_manipulation(
                &ViewportFacts::from_ui(ui),
                &mut effects,
                &window_cmd_rx,
                &WindowCommandBudget::default(),
                &reply_tx,
                8,
                16,
                &mut title_stack,
                &mut tab_title,
                &mut icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                &flags,
                &mut notifications,
                &mut osc99_requests,
                &mut osc52_events,
                &mut consent_events,
            );
            // A frame applies the effects it drained, so the egui output shows them.
            for effect in effects {
                effect.apply(ui.ctx());
            }
        });
        full_output.textures_delta.clear();

        let viewport_commands = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|vp| vp.commands.clone())
            .unwrap_or_default();
        let replies = reply_rx
            .try_iter()
            .map(|event| match event {
                InputEvent::Reply(reply) => reply,
                other => panic!("expected InputEvent::Reply, got {other:?}"),
            })
            .collect();
        (viewport_commands, replies)
    }

    /// The viewport commands a window-mutating XTWINOPS operation can produce.
    /// Selecting these (rather than "everything but egui's own `SetTheme`")
    /// keeps the refusal assertions independent of whatever else egui sends
    /// on a frame.
    fn window_op_commands(commands: &[egui::ViewportCommand]) -> Vec<&egui::ViewportCommand> {
        commands
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    egui::ViewportCommand::Minimized(_)
                        | egui::ViewportCommand::OuterPosition(_)
                        | egui::ViewportCommand::InnerSize(_)
                        | egui::ViewportCommand::Maximized(_)
                        | egui::ViewportCommand::Fullscreen(_)
                )
            })
            .collect()
    }

    /// Recognises one viewport command.
    type ViewportPredicate = fn(&egui::ViewportCommand) -> bool;

    /// The mutating operations, each paired with a predicate recognising the
    /// viewport command it must produce when allowed.
    fn mutating_ops_with_expected_command() -> Vec<(WindowManipulation, ViewportPredicate)> {
        vec![
            (WindowManipulation::DeIconifyWindow, |c| {
                matches!(c, egui::ViewportCommand::Minimized(false))
            }),
            (WindowManipulation::MinimizeWindow, |c| {
                matches!(c, egui::ViewportCommand::Minimized(true))
            }),
            (WindowManipulation::MoveWindow(10, 20), |c| {
                matches!(c, egui::ViewportCommand::OuterPosition(_))
            }),
            (
                WindowManipulation::ResizeWindow {
                    height: exact(600),
                    width: exact(800),
                },
                |c| matches!(c, egui::ViewportCommand::InnerSize(_)),
            ),
            (
                WindowManipulation::ResizeWindowToLinesAndColumns {
                    rows: exact(24),
                    columns: ResizeExtent::KeepCurrent,
                },
                |c| matches!(c, egui::ViewportCommand::InnerSize(_)),
            ),
            (
                WindowManipulation::ResizeWindowToLinesAndColumns {
                    rows: exact(24),
                    columns: exact(80),
                },
                |c| matches!(c, egui::ViewportCommand::InnerSize(_)),
            ),
            (WindowManipulation::MaximizeWindow, |c| {
                matches!(c, egui::ViewportCommand::Maximized(true))
            }),
            (WindowManipulation::RestoreNonMaximizedWindow, |c| {
                matches!(c, egui::ViewportCommand::Maximized(false))
            }),
            (WindowManipulation::FullScreen, |c| {
                matches!(c, egui::ViewportCommand::Fullscreen(true))
            }),
            (WindowManipulation::NotFullScreen, |c| {
                matches!(c, egui::ViewportCommand::Fullscreen(false))
            }),
            (WindowManipulation::ToggleFullScreen, |c| {
                matches!(c, egui::ViewportCommand::Fullscreen(_))
            }),
        ]
    }

    #[test]
    fn refused_policy_drops_every_mutating_window_op() {
        for (op, _) in mutating_ops_with_expected_command() {
            let (commands, replies) =
                run_window_op_frame(vec![op.clone()], WindowOpsPolicy::Refused, None);
            assert!(
                window_op_commands(&commands).is_empty(),
                "{op:?} must not reach the window while refused: {commands:?}"
            );
            assert_eq!(replies, Vec::<GuiReply>::new());
        }
    }

    #[test]
    fn allowed_policy_applies_every_mutating_window_op() {
        for (op, expected) in mutating_ops_with_expected_command() {
            let (commands, _) =
                run_window_op_frame(vec![op.clone()], WindowOpsPolicy::Allowed, None);
            assert!(
                commands.iter().any(expected),
                "{op:?} must produce its viewport command while allowed: {commands:?}"
            );
        }
    }

    #[test]
    fn refused_policy_still_answers_report_queries() {
        let (commands, replies) = run_window_op_frame(
            vec![
                WindowManipulation::MinimizeWindow,
                WindowManipulation::ReportWindowState,
                WindowManipulation::ReportTitle,
            ],
            WindowOpsPolicy::Refused,
            None,
        );
        assert!(window_op_commands(&commands).is_empty(), "{commands:?}");
        assert_eq!(
            replies,
            vec![
                GuiReply::WindowState(WindowStateReport::Normal),
                GuiReply::WindowTitle("Freminal".to_owned()),
            ],
            "report-only operations are not gated"
        );
    }

    #[test]
    fn refused_policy_still_sets_the_title() {
        let (commands, _) = run_window_op_frame(
            vec![WindowManipulation::SetTitleBarText("hello".to_owned())],
            WindowOpsPolicy::Refused,
            None,
        );
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Title(t) if t == "hello")),
            "title set is not a gated operation: {commands:?}"
        );
    }

    #[test]
    fn allowed_oversized_resize_is_clamped_to_the_monitor() {
        let monitor = egui::Vec2::new(1920.0, 1080.0);
        let (commands, _) = run_window_op_frame(
            vec![
                WindowManipulation::ResizeWindowToLinesAndColumns {
                    rows: exact(usize::MAX),
                    columns: exact(usize::MAX),
                },
                WindowManipulation::ResizeWindow {
                    height: exact(usize::MAX),
                    width: exact(usize::MAX),
                },
            ],
            WindowOpsPolicy::Allowed,
            Some(monitor),
        );
        let sizes: Vec<egui::Vec2> = commands
            .iter()
            .filter_map(|c| match c {
                egui::ViewportCommand::InnerSize(size) => Some(*size),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, vec![monitor, monitor]);
    }

    /// The `InnerSize` requests `commands` produce under an allowed policy on
    /// a 1920x1080 monitor, with the window at [`TEST_INNER_SIZE`].
    fn allowed_resize_sizes(commands: Vec<WindowManipulation>) -> Vec<egui::Vec2> {
        let (commands, _) = run_window_op_frame(
            commands,
            WindowOpsPolicy::Allowed,
            Some(egui::Vec2::new(1920.0, 1080.0)),
        );
        commands
            .iter()
            .filter_map(|c| match c {
                egui::ViewportCommand::InnerSize(size) => Some(*size),
                _ => None,
            })
            .collect()
    }

    /// The `InnerSize` request of each command run alone, in its own frame.
    fn sizes_one_frame_each(commands: Vec<WindowManipulation>) -> Vec<egui::Vec2> {
        commands
            .into_iter()
            .flat_map(|command| allowed_resize_sizes(vec![command]))
            .collect()
    }

    /// xterm `RequestResize`: an omitted size keeps the window's current size
    /// on that axis and 0 uses the display's; `CSI 4 t` is in pixels.
    #[test]
    fn pixel_resize_keeps_omitted_sizes_and_fills_zero_ones() {
        let keep = ResizeExtent::KeepCurrent;
        let display = ResizeExtent::Display;
        let resize = |height, width| WindowManipulation::ResizeWindow { height, width };
        assert_eq!(
            sizes_one_frame_each(vec![
                resize(keep, exact(1000)),
                resize(exact(500), keep),
                resize(keep, keep),
                resize(display, display),
                resize(display, exact(700)),
            ]),
            vec![
                egui::Vec2::new(1000.0, 600.0),
                egui::Vec2::new(800.0, 500.0),
                TEST_INNER_SIZE,
                egui::Vec2::new(1920.0, 1080.0),
                egui::Vec2::new(700.0, 1080.0),
            ]
        );
    }

    /// The same rule for `CSI 8 t` and DECSLPP, in cells: the kept axis is the
    /// current window size, a zero axis the display's.
    #[test]
    fn cell_resize_keeps_omitted_sizes_and_fills_zero_ones() {
        let keep = ResizeExtent::KeepCurrent;
        let display = ResizeExtent::Display;
        let resize =
            |rows, columns| WindowManipulation::ResizeWindowToLinesAndColumns { rows, columns };
        let sizes = sizes_one_frame_each(vec![
            resize(keep, exact(80)),
            resize(exact(24), keep),
            resize(keep, keep),
            resize(display, display),
        ]);
        assert_eq!(sizes.len(), 4, "{sizes:?}");
        assert_eq!(sizes[0].y, TEST_INNER_SIZE.y, "rows kept: {sizes:?}");
        assert!(sizes[0].x >= 80.0 * 8.0, "80 columns of 8 px: {sizes:?}");
        assert_eq!(sizes[1].x, TEST_INNER_SIZE.x, "columns kept: {sizes:?}");
        assert!(sizes[1].y >= 24.0 * 16.0, "24 rows of 16 px: {sizes:?}");
        assert_eq!(sizes[2], TEST_INNER_SIZE);
        assert_eq!(sizes[3], egui::Vec2::new(1920.0, 1080.0));
    }

    /// xterm resolves an omitted axis from the geometry the previous resize
    /// left: a width-only resize then a height-only one, queued together,
    /// keep each other's axis instead of the second undoing the first.
    #[test]
    fn queued_pixel_resizes_keep_the_previous_resize() {
        let keep = ResizeExtent::KeepCurrent;
        let resize = |height, width| WindowManipulation::ResizeWindow { height, width };
        assert_eq!(
            allowed_resize_sizes(vec![resize(keep, exact(1000)), resize(exact(500), keep)]),
            vec![
                egui::Vec2::new(1000.0, 600.0),
                egui::Vec2::new(1000.0, 500.0),
            ]
        );
    }

    /// The same for queued cell resizes, and across the two kinds.
    #[test]
    fn queued_cell_resizes_keep_the_previous_resize() {
        let keep = ResizeExtent::KeepCurrent;
        let cells =
            |rows, columns| WindowManipulation::ResizeWindowToLinesAndColumns { rows, columns };
        let pixels = |height, width| WindowManipulation::ResizeWindow { height, width };
        let alone = sizes_one_frame_each(vec![cells(keep, exact(120)), cells(exact(20), keep)]);
        let sizes = allowed_resize_sizes(vec![
            cells(keep, exact(120)),
            cells(exact(20), keep),
            pixels(exact(450), keep),
        ]);
        assert_eq!(
            sizes,
            vec![
                egui::Vec2::new(alone[0].x, TEST_INNER_SIZE.y),
                egui::Vec2::new(alone[0].x, alone[1].y),
                egui::Vec2::new(alone[0].x, 450.0),
            ]
        );
    }

    /// The `InnerSize` requests and replies of one allowed frame on a window
    /// with scale factor 2.
    fn scale_2_frame(commands: Vec<WindowManipulation>) -> (Vec<egui::Vec2>, Vec<GuiReply>) {
        let (commands, replies) = run_scaled_window_op_frame(
            commands,
            WindowOpsPolicy::Allowed,
            Some(egui::Vec2::new(1920.0, 1080.0)),
            Some(2.0),
        );
        let sizes = commands
            .iter()
            .filter_map(|c| match c {
                egui::ViewportCommand::InnerSize(size) => Some(*size),
                _ => None,
            })
            .collect();
        (sizes, replies)
    }

    /// xterm ctlseqs: `CSI 4 ; height ; width t` is in pixels, the unit
    /// `CSI 14 ; 2 t` reports (physical). The windowing layer takes a logical
    /// size, so at scale factor 2 a 600x400 pixel request is 300x200 points.
    #[test]
    fn pixel_resize_is_in_physical_pixels() {
        let (sizes, _) = scale_2_frame(vec![WindowManipulation::ResizeWindow {
            height: exact(400),
            width: exact(600),
        }]);
        assert_eq!(sizes, vec![egui::Vec2::new(300.0, 200.0)]);
    }

    #[test]
    fn physical_to_points_divides_by_a_usable_scale_factor_only() {
        assert_eq!(physical_to_points(600, 2.0), 300.0);
        for unusable in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(physical_to_points(600, unusable), 600.0, "{unusable}");
        }
    }

    /// Feeding the `CSI 14 ; 2 t` report back into `CSI 4 t` requests the size
    /// the window already has.
    #[test]
    fn window_size_report_round_trips_through_pixel_resize() {
        let (_, replies) = scale_2_frame(vec![WindowManipulation::ReportWindowSizeInPixels]);
        let [GuiReply::WindowSizePixels { height, width }] = replies.as_slice() else {
            panic!("expected one window size report, got {replies:?}");
        };
        let (sizes, _) = scale_2_frame(vec![WindowManipulation::ResizeWindow {
            height: exact(*height),
            width: exact(*width),
        }]);
        assert_eq!(sizes, vec![TEST_INNER_SIZE]);
    }

    #[test]
    fn allowed_far_move_is_clamped_inside_the_monitor() {
        let monitor = egui::Vec2::new(1920.0, 1080.0);
        let (commands, _) = run_window_op_frame(
            vec![WindowManipulation::MoveWindow(usize::MAX, usize::MAX)],
            WindowOpsPolicy::Allowed,
            Some(monitor),
        );
        assert!(
            commands.iter().any(|c| matches!(
                c,
                egui::ViewportCommand::OuterPosition(p) if *p == egui::Pos2::new(1919.0, 1079.0)
            )),
            "{commands:?}"
        );
    }

    // ── Pure clamping helpers ────────────────────────────────────────

    #[test]
    fn cells_to_points_saturates_instead_of_overflowing() {
        let size = egui::Vec2::new(
            cells_to_points(usize::MAX, 8, 0.0),
            cells_to_points(usize::MAX, 16, 0.0),
        );
        assert!(size.x.is_finite() && size.y.is_finite());
        let clamped = clamp_resize_target(size.x, size.y, egui::Vec2::new(1920.0, 1080.0));
        assert_eq!(clamped, egui::Vec2::new(1920.0, 1080.0));
        // A zero font size is not a divide or a panic either.
        let zero = cells_to_points(usize::MAX, 0, 0.0);
        assert_eq!(zero, 0.0);
    }

    #[test]
    fn cells_to_points_adds_chrome_and_leaves_normal_values_alone() {
        let size = egui::Vec2::new(cells_to_points(80, 8, 10.0), cells_to_points(24, 16, 30.0));
        assert_eq!(size, egui::Vec2::new(650.0, 414.0));
        let bounds = monitor_bounds(Some(egui::Vec2::new(1920.0, 1080.0)));
        assert_eq!(clamp_resize_target(size.x, size.y, bounds), size);
    }

    #[test]
    fn clamp_resize_target_never_goes_below_one_pixel() {
        let bounds = egui::Vec2::new(1920.0, 1080.0);
        assert_eq!(
            clamp_resize_target(0.0, 0.0, bounds),
            egui::Vec2::new(1.0, 1.0)
        );
        assert_eq!(
            clamp_resize_target(-50.0, f32::NAN, bounds),
            egui::Vec2::new(1.0, 1.0)
        );
        assert_eq!(
            clamp_resize_target(f32::INFINITY, 5000.0, bounds),
            bounds,
            "an infinite request is capped, not propagated"
        );
    }

    #[test]
    fn clamp_move_target_keeps_the_origin_inside_the_monitor() {
        let bounds = egui::Vec2::new(1920.0, 1080.0);
        assert_eq!(
            clamp_move_target(0.0, 0.0, bounds),
            egui::Pos2::new(0.0, 0.0)
        );
        assert_eq!(
            clamp_move_target(100.0, 200.0, bounds),
            egui::Pos2::new(100.0, 200.0)
        );
        assert_eq!(
            clamp_move_target(1.0e9, 1.0e9, bounds),
            egui::Pos2::new(1919.0, 1079.0),
            "the origin stays strictly inside [0, monitor)"
        );
        assert_eq!(
            clamp_move_target(-5000.0, f32::NAN, bounds),
            egui::Pos2::new(0.0, 0.0)
        );
    }

    #[test]
    fn unknown_or_unusable_monitor_size_uses_the_fallback() {
        let fallback = egui::Vec2::splat(FALLBACK_MONITOR_EXTENT);
        assert_eq!(monitor_bounds(None), fallback);
        assert_eq!(monitor_bounds(Some(egui::Vec2::ZERO)), fallback);
        assert_eq!(
            monitor_bounds(Some(egui::Vec2::new(f32::NAN, f32::INFINITY))),
            fallback
        );
        // One good axis is kept; only the bad one falls back.
        assert_eq!(
            monitor_bounds(Some(egui::Vec2::new(1920.0, 0.0))),
            egui::Vec2::new(1920.0, FALLBACK_MONITOR_EXTENT)
        );
        assert_eq!(
            clamp_resize_target(1.0e9, 1.0e9, fallback),
            fallback,
            "an unknown monitor still bounds a resize"
        );
        assert_eq!(
            clamp_move_target(1.0e9, 1.0e9, fallback),
            egui::Pos2::new(FALLBACK_MONITOR_EXTENT - 1.0, FALLBACK_MONITOR_EXTENT - 1.0)
        );
    }

    // ── Window and screen size reports ──────────────

    #[test]
    fn window_inner_size_is_physical_pixels_from_the_inner_rect() {
        let inner = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 600.0));
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0));
        assert_eq!(
            window_inner_physical_size(Some(inner), viewport, 2.0),
            (1600, 1200),
            "points scale by pixels_per_point; the position does not matter"
        );
    }

    #[test]
    fn window_inner_size_falls_back_to_the_viewport_rect() {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.5, 480.0));
        assert_eq!(
            window_inner_physical_size(None, viewport, 1.0),
            (641, 480),
            "fractional points round to whole pixels"
        );
    }

    #[test]
    fn unusable_sizes_become_unknown() {
        let nan = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(f32::NAN, -5.0));
        assert_eq!(window_inner_physical_size(Some(nan), nan, 1.0), (0, 0));
    }

    #[test]
    fn screen_size_is_the_monitor_in_physical_pixels() {
        assert_eq!(
            screen_physical_size(Some(egui::vec2(1920.0, 1080.0)), 1.5, (800, 600)),
            (2880, 1620)
        );
    }

    #[test]
    fn screen_size_falls_back_to_the_window_without_a_monitor() {
        assert_eq!(screen_physical_size(None, 2.0, (800, 600)), (800, 600));
        assert_eq!(
            screen_physical_size(Some(egui::vec2(0.0, 1080.0)), 2.0, (800, 600)),
            (800, 600),
            "a monitor with a zero axis is not a usable size"
        );
    }

    #[test]
    fn screen_report_answers_the_monitor_not_the_window() {
        let (_, replies) = run_window_op_frame(
            vec![WindowManipulation::ReportRootWindowSizeInPixels],
            WindowOpsPolicy::Refused,
            Some(egui::vec2(1920.0, 1080.0)),
        );
        assert_eq!(
            replies,
            vec![GuiReply::ScreenSizePixels {
                height: 1080,
                width: 1920
            }]
        );
    }

    #[test]
    fn screen_report_without_a_monitor_matches_the_window_report() {
        let (_, replies) = run_window_op_frame(
            vec![
                WindowManipulation::ReportWindowSizeInPixels,
                WindowManipulation::ReportRootWindowSizeInPixels,
            ],
            WindowOpsPolicy::Refused,
            None,
        );
        let [
            GuiReply::WindowSizePixels {
                height: window_height,
                width: window_width,
            },
            GuiReply::ScreenSizePixels {
                height: screen_height,
                width: screen_width,
            },
        ] = replies.as_slice()
        else {
            panic!("expected a window reply then a screen reply, got {replies:?}");
        };
        assert_eq!(
            (window_width, window_height),
            (screen_width, screen_height),
            "the documented fallback is the window's physical inner size"
        );
    }

    #[test]
    fn window_report_replies_with_the_window_size_variant() {
        let (_, replies) = run_window_op_frame(
            vec![WindowManipulation::ReportWindowSizeInPixels],
            WindowOpsPolicy::Refused,
            None,
        );
        assert!(
            matches!(replies.as_slice(), [GuiReply::WindowSizePixels { .. }]),
            "{replies:?}"
        );
    }
}

#[cfg(test)]
mod gui_reply_backlog_tests {
    use super::{MAX_QUEUED_GUI_REPLIES, send_gui_reply};
    use crossbeam_channel::unbounded;
    use freminal_terminal_emulator::io::{GuiReply, InputEvent};

    /// With nobody draining the channel, replies stop being queued once it
    /// holds `MAX_QUEUED_GUI_REPLIES` messages; it resumes after a drain.
    #[test]
    fn replies_are_dropped_behind_a_full_input_queue() {
        let (tx, rx) = unbounded::<InputEvent>();

        for _ in 0..(MAX_QUEUED_GUI_REPLIES + 500) {
            send_gui_reply(&tx, GuiReply::WindowTitle(String::from("t")));
        }
        assert_eq!(tx.len(), MAX_QUEUED_GUI_REPLIES);

        // Keystrokes do not go through `send_gui_reply` and are never dropped.
        tx.send(InputEvent::Key(vec![b'a'])).expect("send key");
        assert_eq!(tx.len(), MAX_QUEUED_GUI_REPLIES + 1);

        // Still over the limit: a further reply is refused.
        send_gui_reply(&tx, GuiReply::WindowTitle(String::from("t")));
        assert_eq!(tx.len(), MAX_QUEUED_GUI_REPLIES + 1);

        // Once the PTY thread drains the channel, replies flow again.
        while rx.try_recv().is_ok() {}
        send_gui_reply(&tx, GuiReply::WindowTitle(String::from("t")));
        assert_eq!(tx.len(), 1);
    }
}

#[cfg(test)]
mod gui_completion_backlog_tests {
    use super::{MAX_QUEUED_GUI_REPLIES, send_gui_completion, send_gui_reply};
    use crossbeam_channel::unbounded;
    use freminal_common::buffer_states::kitty_clipboard::ClipboardLocation;
    use freminal_terminal_emulator::io::{
        GuiReply, InputEvent, KittyClipboardReadOutcome, KittyClipboardStatus, KittyMimeListing,
    };

    /// A reply the emulator waits for is kept behind a full queue; an ordinary
    /// reply at the same depth is still dropped.
    #[test]
    fn completions_arrive_at_the_cap_and_ordinary_replies_do_not() {
        let (tx, rx) = unbounded::<InputEvent>();
        for _ in 0..MAX_QUEUED_GUI_REPLIES {
            send_gui_reply(&tx, GuiReply::WindowTitle(String::from("t")));
        }
        assert_eq!(tx.len(), MAX_QUEUED_GUI_REPLIES);

        let completions = [
            GuiReply::KittyClipboardWrite {
                tag: None,
                status: KittyClipboardStatus::Done,
            },
            GuiReply::KittyClipboardData {
                tag: None,
                outcome: KittyClipboardReadOutcome::Error(KittyClipboardStatus::Ebusy),
            },
            GuiReply::KittyPasteEvent {
                location: ClipboardLocation::Clipboard,
                listing: KittyMimeListing::new(Vec::new()),
            },
        ];
        for (n, completion) in completions.into_iter().enumerate() {
            send_gui_completion(&tx, completion);
            assert_eq!(tx.len(), MAX_QUEUED_GUI_REPLIES + n + 1, "completion {n}");
        }
        let depth = tx.len();
        send_gui_reply(&tx, GuiReply::WindowTitle(String::from("t")));
        assert_eq!(tx.len(), depth, "an ordinary reply is dropped");
        drop(rx);
    }
}

#[cfg(test)]
mod empty_channel_tests {
    use std::sync::Arc;

    use crossbeam_channel::unbounded;
    use freminal_common::buffer_states::window_manipulation::WindowManipulation;
    use freminal_common::config::{BellMode, ClipboardWritePolicy};
    use freminal_terminal_emulator::io::{GuiReply, InputEvent, WindowCommand};
    use freminal_windowing::WindowId;

    use super::{Osc52Events, WindowManipFlags, WindowOpsPolicy, handle_window_manipulation};
    use crate::gui::frame_drain::WindowFocus;
    use crate::gui::osc99::{
        Osc99Origin, Osc99PaneContext, Osc99PaneState, PaneActivity, TabActivity, WindowMinimized,
        ZoomOcclusion,
    };
    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::pty::WindowCommandBudget;
    use crate::gui::title_stack::{DEFAULT_WINDOW_LABEL, TitleStack};
    use crate::gui::viewport_effects::{ViewportEffect, ViewportFacts};

    /// A pass that finds the channel empty does nothing, and a command that
    /// arrives after it is drained by the next pass: the early return for an
    /// empty channel loses nothing.
    #[test]
    fn a_command_arriving_after_an_empty_pass_is_drained_by_the_next_pass() {
        let (window_cmd_tx, window_cmd_rx) = unbounded::<WindowCommand>();
        let (reply_tx, reply_rx) = unbounded::<InputEvent>();
        let reply_tx = Arc::new(reply_tx);
        let budget = WindowCommandBudget::default();
        let facts = ViewportFacts::unknown();
        let flags = WindowManipFlags {
            allow_clipboard_read: false,
            clipboard_write: ClipboardWritePolicy::default(),
            is_active: true,
            window_focused: true,
            is_only_pane: true,
            window_ops: WindowOpsPolicy::Refused,
            consent_origin: crate::gui::consent::ConsentOrigin::first_for_test(),
            osc99: Osc99PaneContext {
                origin: Osc99Origin {
                    window_id: WindowId::for_test(1),
                    pane_id: PaneIdGenerator::new(0).next_id(),
                },
                pane_state: Osc99PaneState::compute(
                    WindowFocus::Focused,
                    WindowMinimized::Restored,
                    TabActivity::Active,
                    PaneActivity::Active,
                    ZoomOcclusion::NotOccluded,
                ),
            },
        };
        let mut title_stack = TitleStack::new();
        let mut tab_title = String::new();
        let mut icon_name = DEFAULT_WINDOW_LABEL.to_owned();
        let mut bell_active = false;
        let mut bell_since = None;
        let mut effects: Vec<ViewportEffect> = Vec::new();
        let mut pass = |effects: &mut Vec<ViewportEffect>,
                        title_stack: &mut TitleStack,
                        tab_title: &mut String| {
            handle_window_manipulation(
                &facts,
                effects,
                &window_cmd_rx,
                &budget,
                &reply_tx,
                8,
                16,
                title_stack,
                tab_title,
                &mut icon_name,
                &mut bell_active,
                &mut bell_since,
                BellMode::None,
                &flags,
                &mut Vec::new(),
                &mut Vec::new(),
                &mut Osc52Events::default(),
                &mut Vec::new(),
            )
        };

        let set_title = pass(&mut effects, &mut title_stack, &mut tab_title);
        assert!(!set_title, "an empty pass sets no title");
        assert!(effects.is_empty(), "an empty pass causes no effect");
        assert!(
            reply_rx.try_recv().is_err(),
            "an empty pass answers nothing"
        );

        for command in [
            WindowCommand::Viewport(WindowManipulation::SetTitleBarText("late".to_owned())),
            WindowCommand::Report(WindowManipulation::ReportTitle),
        ] {
            window_cmd_tx
                .send(command)
                .unwrap_or_else(|e| panic!("send: {e}"));
        }

        let set_title = pass(&mut effects, &mut title_stack, &mut tab_title);
        assert!(set_title, "the next pass drains the title change");
        assert_eq!(tab_title, "late");
        assert_eq!(
            effects,
            vec![ViewportEffect::Command(egui::ViewportCommand::Title(
                "late".to_owned()
            ))]
        );
        match reply_rx.try_recv() {
            Ok(InputEvent::Reply(GuiReply::WindowTitle(_))) => {}
            other => panic!("expected the title report's reply, got {other:?}"),
        }
        assert!(window_cmd_rx.is_empty(), "the next pass drained everything");
    }
}
