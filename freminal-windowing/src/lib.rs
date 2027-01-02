// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `freminal-windowing` — Platform windowing layer for Freminal.
//!
//! Provides winit + glutin + egui integration, encapsulating the event loop,
//! GL context management, and egui rendering. The `freminal` binary crate
//! implements the [`App`] trait to receive per-window update callbacks.
//!
//! A platform may withhold frames from a window the user cannot see (Wayland
//! sends no frame callback to a hidden surface). The event loop notices a
//! requested frame that does not arrive and calls [`App::on_frame_withheld`],
//! so the app can do the work that must not wait for the window to be shown.
//! [`WindowGeometry`] carries the focus and minimized state such a pass needs,
//! and [`WindowHandle::request_close`] lets it close a window the way an OS
//! close request would.

pub mod error;

mod app_reads;
mod clipboard;
mod egui_integration;
mod event_loop;
mod frame_paint;
// Per-frame GUI-thread phase timings, one `tracing::debug!` line per frame.
// Feature-gated like the rest of `frame-profiling`: a default build carries
// none of it.
#[cfg(feature = "frame-profiling")]
pub mod frame_times;
mod frame_watchdog;
mod gl_context;
// The asynchronous GPU timestamp-query foundation (bounded ring lifecycle +
// capability detection). Feature-gated identically to `frame-profiling` --
// test/measurement infrastructure with no default-build presence. The
// terminal renderer (in the `freminal` crate) drives the ring for its own
// upload/draw timing; here it is driven from `paint_frame`'s head/band/tail
// phase markers and `EguiState::run_frame`. Independent of
// `frame-profiling`: this measures actual GPU execution time via
// `GL_TIMESTAMP` queries, not CPU wall-clock phases.
#[cfg(feature = "gpu-profiling")]
pub mod gpu_profiling;
// Offscreen GL context for the pixel/readback harness. Double-gated: `gl-offscreen` keeps it out of production
// builds entirely, and `target_os = "linux"` because the Mesa + Xvfb stack it
// needs is Linux-only by design (the same precedent as `pkgs.perf` being
// `stdenv.isLinux`-gated in `flake.nix`). `--all-features` on macOS or
// Windows therefore still compiles, it just compiles nothing.
#[cfg(all(target_os = "linux", feature = "gl-offscreen"))]
pub mod gl_context_offscreen;
// An offscreen egui-level pixel harness that drives
// `frame_paint::paint_frame` itself (not just raw GL calls) against a
// pbuffer, so a test can see what egui actually painted -- the raw-GL
// harness never constructs an `egui::Context` at all and so cannot
// see this class of bug. Double-gated identically to `gl_context_offscreen`,
// the module it is built on, for the same reasons: test infrastructure only,
// needs Mesa and an X server, and `target_os = "linux"` because that stack is
// Linux-only by design.
mod frame_pacing;
#[cfg(all(target_os = "linux", feature = "gl-offscreen"))]
pub mod frame_paint_harness;
mod input_since_frame;
mod key_record;
mod keypad_route;
mod modifier_tracker;
mod monitor_placement;
mod monitor_size;
mod paste;
mod repaint_schedule;

/// Benchmark seam for the per-frame clipboard command routing.
///
/// `route_clipboard_commands` stays crate-private; this re-exposes only that
/// function so `benches/clipboard_routing_bench.rs` can time it without
/// widening the crate's real API. Not part of the supported interface, and
/// compiled only under the `test-utils` feature, which production builds never
/// enable.
#[doc(hidden)]
#[cfg(feature = "test-utils")]
pub mod clipboard_bench {
    use freminal_clipboard::SelectionKind;

    /// Takes the clipboard-owned commands out of `commands` and returns the
    /// selection writes, exactly as the frame path does before egui-winit sees
    /// the platform output.
    #[must_use]
    pub fn route_clipboard_commands(
        commands: &mut Vec<egui::OutputCommand>,
    ) -> Vec<(SelectionKind, String)> {
        crate::egui_integration::route_clipboard_commands(commands)
    }
}

pub use clipboard::SelectionAvailability;
pub use error::Error;
pub use event_loop::run;
// The cursor-motion scheduling decision, for the GUI crate's tests to drive
// the real decision rather than a copy of it. Not part of the production API.
#[cfg(feature = "test-utils")]
pub use event_loop::should_schedule_cursor_moved;
// The partial-present history, for the GUI crate's damage tests to drive the
// real bookkeeping rather than a copy of it. Not part of the production API.
#[cfg(feature = "test-utils")]
pub use frame_paint::{DamageHistory, SwapReport};
pub use freminal_clipboard::{
    BackendFailure, ClipboardContent, ClipboardError, InvalidMimeType, MAX_MIME_TYPE_BYTES,
    MAX_WRITE_TYPES, MimeSupport, MimeType, ReadOutcome, ReadToken, SelectionKind,
};
pub use key_record::{
    ClipboardEvent, EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition,
};
pub use keypad_route::KeypadKeyUse;
pub use modifier_tracker::{ModifierSide, SideModifiers};
pub use monitor_placement::{
    DesktopUnits, MonitorArea, MonitorPlacement, MonitorTarget, place_on_monitor,
};
pub use paste::{PasteKeyUse, normalize_clipboard_newlines, pasted_text};

use std::time::Duration;

/// Opaque window identifier (wraps `winit::window::WindowId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(winit::window::WindowId);

impl WindowId {
    /// Build a `WindowId` from an arbitrary number, for tests only.
    ///
    /// Distinct `n` yield distinct ids; equal `n` yield equal ids. The id
    /// does not refer to any real window. Available only under `cfg(test)`
    /// or the `test-utils` feature, which production builds never enable.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub fn for_test(n: u64) -> Self {
        Self(winit::window::WindowId::from(n))
    }
}

/// A rectangle in **physical framebuffer pixels**, origin at the
/// **bottom-left** of the surface (OpenGL / EGL convention).
///
/// Used to describe the damaged (changed) region of a frame for
/// partial-present and scissored-clear optimizations. The bottom-left
/// origin matches both `glScissor` and `eglSwapBuffersWithDamageKHR`, so
/// no coordinate flip is needed between the damage rect and either GL call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageRect {
    /// X of the lower-left corner, in physical pixels.
    pub x: i32,
    /// Y of the lower-left corner, in physical pixels (bottom-left origin).
    pub y: i32,
    /// Width in physical pixels.
    pub width: i32,
    /// Height in physical pixels.
    pub height: i32,
}

/// What the windowing layer requires the app's paint callback to redraw
/// this frame, published once per frame via [`App::present_partial_flag`].
///
/// Replaces the earlier `present_is_partial: Arc<AtomicBool>`.
/// A bare bool could only say "was the clear skipped"; it could not say
/// *which* pixels the app's own paint callback is safe to leave untouched,
/// which was unsound whenever the actual redraw region is a multi-frame
/// damage union rather than just this frame's own declared damage (see
/// `frame_paint::DamageHistory`) — a callback that scissored to its own
/// narrower rect could skip repainting a pixel the windowing layer had
/// already decided must change. Reading this enum instead of a bool means
/// a callback's scissor can never disagree with what was actually redrawn.
///
/// Per `freminal-state-representation`, this is a named domain enum, not a
/// bare `Option<DamageRect>` threaded positionally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PresentRegion {
    /// The whole surface must be redrawn (the clear happened, or the
    /// windowing layer could not prove a smaller region was safe). A
    /// callback must not scissor its draw when it reads this.
    #[default]
    Full,
    /// Only this region may change; every pixel outside it must be
    /// preserved exactly. Physical framebuffer pixels, bottom-left origin
    /// — see [`DamageRect`]'s own doc for the convention (it matches
    /// `glScissor` directly, no coordinate flip needed).
    Region(DamageRect),
}

/// Describes how much of a rendered frame actually changed, so the
/// windowing layer can decide whether it may skip the full-framebuffer
/// clear and present only the changed region.
///
/// The default is [`FrameDamage::Full`]: the whole surface changed and
/// must be cleared, redrawn, and presented. This is the conservative,
/// always-correct behavior — an app that does not opt in gets exactly the
/// pre-optimization path.
///
/// [`FrameDamage::Partial`] is a *hint*, honored only when the platform can
/// reconstruct which pixels the back buffer is missing. The windowing layer
/// tracks a short history of each recent frame's own declared damage and,
/// when `buffer_age()` reports the buffer is `n` frames stale, unions the
/// current damage with the previous `n - 1` frames' — see
/// `frame_paint::DamageHistory`. When that reconstruction is
/// unavailable (non-EGL backends, a buffer stale beyond the retained
/// history, an unqueryable age, a resize) the windowing layer falls back to
/// a full frame regardless.
///
/// [`FrameDamage::None`] is the third, stricter case: the app
/// proved that *nothing at all* changed this frame — not even a bounded
/// rect. The windowing layer still runs the egui UI pass (so scheduling,
/// platform output, and the app's own damage computation stay correct) but
/// skips the framebuffer clear, every GL primitive paint, the
/// `pre_present_notify` call, and the buffer swap entirely. A `None` frame
/// is therefore NOT a presented frame: `frame_paint::DamageHistory`, which
/// exists to reconstruct what a *swapped* back buffer is missing, must
/// never record one — see that type's doc.
#[derive(Debug, Clone, Default)]
pub enum FrameDamage {
    /// Nothing changed this frame: no clear, no primitive paint, no
    /// `pre_present_notify`, no buffer swap. The caller guarantees every
    /// pixel is identical to the previous frame's AND that no bounded
    /// region needs redrawing either — stricter than an empty
    /// [`FrameDamage::Partial`] only in that the windowing layer skips
    /// presenting entirely rather than falling back to a full present.
    None,
    /// The entire surface changed. Clear + full redraw + full present.
    #[default]
    Full,
    /// Only the listed rectangles changed since the previous frame. The
    /// caller guarantees every pixel outside these rects is identical to
    /// the previous frame's, so — when the back buffer still holds that
    /// previous frame — the clear may be skipped and the present may be
    /// restricted to these rects.
    Partial(Vec<DamageRect>),
}

/// Whether the static chrome changed on the frame just rendered.
///
/// "Chrome" is the menu bar, tab bar, pane borders, broadcast label, and all
/// overlays (modals/toasts/tooltips/popups). This is the partial-present
/// correctness input consumed by `compose_with_chrome_damage`: a frame that
/// changed chrome pixels must not be presented `Partial`, since anything
/// outside the damage rect would be left showing stale chrome.
///
/// The default is [`ChromeDamage::Changed`]: the conservative,
/// always-correct behavior. An app that does not opt in (or has not yet
/// wired up the chrome-damage signals) always reports `Changed`, so a
/// consumer of this signal never mistakenly presents a `Partial` frame over
/// changed chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChromeDamage {
    /// Chrome changed (or we can't prove it didn't) — the frame must be
    /// composed as [`FrameDamage::Full`].
    #[default]
    Changed,
    /// Chrome provably did not change this frame — the frame's own
    /// [`FrameDamage`] decision is left untouched.
    Unchanged,
}

/// Per-frame signals drained from the [`App`] immediately after
/// [`App::update`] returns, consumed by the windowing layer to decide
/// paint-order splitting and chrome replay.
#[derive(Debug, Clone)]
pub struct FrameSignals {
    /// How much of the frame changed (see [`FrameDamage`]).
    pub frame_damage: FrameDamage,
    /// The terminal band's shape-index range within this frame's
    /// `full_output.shapes` — the contiguous `[start, end)` slice
    /// painted separately from chrome. Defaults to `0..0` (empty) for an
    /// app that has not wired up the band range; in that case the whole
    /// shape list is treated as "tail" and painted in a single
    /// `paint_primitives` call, byte-identical to the
    /// single-call path taken before the band split existed.
    pub band_range: std::ops::Range<usize>,
    /// The delay the app itself requested via `ctx.request_repaint_after`
    /// during this frame's `update()`, if any. `None` when the app made no
    /// such request this frame.
    pub terminal_requested_delay: Option<std::time::Duration>,
}

/// Configuration for creating a new window.
pub struct WindowConfig {
    /// Window title.
    pub title: String,
    /// Initial inner size in logical pixels `(width, height)`.
    pub inner_size: Option<(u32, u32)>,
    /// Initial outer position in logical pixels `(x, y)`: absolute desktop
    /// coordinates, or relative to `monitor` when that is set.
    ///
    /// Silently ignored on Wayland (compositor controls placement).
    pub position: Option<(i32, i32)>,
    /// The monitor to place the window on, as a 0-based index into the
    /// platform's monitor list. When set, the window is moved there once it
    /// exists, as [`WindowHandle::place_on_monitor`] does, with `position`
    /// relative to the monitor and `inner_size` used to centre it.
    pub monitor: Option<u32>,
    /// Whether the window background should be transparent.
    pub transparent: bool,
    /// Window icon.
    pub icon: Option<egui::IconData>,
    /// Wayland `app_id` / X11 `WM_CLASS`.
    pub app_id: Option<String>,
    /// Which macOS Option keys produce the base character instead of
    /// composing one. Applied when the window is created on macOS; ignored
    /// on every other platform.
    pub option_as_alt: OptionAsAlt,
}

/// Which macOS Option keys are delivered as the base character of the key
/// pressed rather than as the composed character (Option+b giving `∫`).
///
/// Only macOS composes characters through Option, so on every other platform
/// this has no effect. On macOS it is forwarded to winit, which rewrites the
/// text of a key event to the base character while a selected Option key is
/// held; the key event's modifier state is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptionAsAlt {
    /// Option keeps its normal composing behaviour on both sides.
    #[default]
    None,
    /// Only the left Option key yields the base character.
    OnlyLeft,
    /// Only the right Option key yields the base character.
    OnlyRight,
    /// Both Option keys yield the base character.
    Both,
}

#[cfg(target_os = "macos")]
impl OptionAsAlt {
    /// The equivalent winit setting.
    pub(crate) const fn to_winit(self) -> winit::platform::macos::OptionAsAlt {
        match self {
            Self::None => winit::platform::macos::OptionAsAlt::None,
            Self::OnlyLeft => winit::platform::macos::OptionAsAlt::OnlyLeft,
            Self::OnlyRight => winit::platform::macos::OptionAsAlt::OnlyRight,
            Self::Both => winit::platform::macos::OptionAsAlt::Both,
        }
    }
}

/// Whether a window's GL context was current when
/// [`App::on_window_destroying`] ran.
///
/// Teardown is only valid in the context that created the objects. With
/// unshared contexts GL object names are per-context, so deleting "the same
/// name" in whichever context happens to be current destroys another
/// window's object. The windowing layer therefore reports a failed
/// `make_current` explicitly rather than letting teardown proceed blindly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlContextState {
    /// The window's context is current: GL deletion is valid.
    Current,
    /// `make_current` failed: no GL call may be issued for this window.
    Unavailable,
}

impl GlContextState {
    /// Classify the outcome of a `make_current` attempt.
    pub(crate) const fn from_make_current<E>(result: &Result<(), E>) -> Self {
        match result {
            Ok(()) => Self::Current,
            Err(_) => Self::Unavailable,
        }
    }

    /// Whether GL calls may be issued.
    #[must_use]
    pub const fn is_current(self) -> bool {
        matches!(self, Self::Current)
    }
}

/// The application trait that `freminal` implements.
pub trait App {
    /// Called once per window per frame, only when a redraw is needed.
    ///
    /// `handle` allows queuing window operations (title, close, repaint, etc.)
    /// that are executed after this callback returns.
    fn update(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        gl: &glow::Context,
        handle: &WindowHandle<'_>,
    );

    /// Called when a window is created.
    ///
    /// `inner_size` is the window's inner size in physical pixels at creation
    /// time. On X11 / tiling WMs this is typically the final tiled geometry.
    /// On Wayland it may be a placeholder until the first configure event.
    ///
    /// Use `handle` to obtain a [`RepaintProxy`] for cross-thread repaint
    /// requests (e.g. PTY consumer threads).
    fn on_window_created(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        handle: &WindowHandle<'_>,
        inner_size: (u32, u32),
    );

    /// Called when a window close is requested. Return `false` to cancel.
    fn on_close_requested(&mut self, window_id: WindowId) -> bool;

    /// Called when the windowing layer asked for a frame for this window and
    /// none arrived within a short interval (currently 50 ms).
    ///
    /// Some platforms withhold frames from a hidden or occluded window (on
    /// Wayland the compositor never sends the frame callback a redraw waits
    /// for), so work that only runs inside [`App::update`] stalls for as long
    /// as the window stays hidden. This hook is where the app does the work
    /// that must not wait for a frame and needs no egui pass.
    ///
    /// It is called at most once per that interval per window, and only
    /// while repaint requests keep arriving without a frame: a window that
    /// receives frames normally, or no requests at all, never sees it. The
    /// next call needs a new repaint request that goes unanswered in turn.
    ///
    /// Operations queued on `handle` are processed right after the hook
    /// returns. The interval is an implementation detail of the windowing
    /// layer and is not exported. The default does nothing.
    fn on_frame_withheld(&mut self, _window_id: WindowId, _handle: &WindowHandle<'_>) {}

    /// Called with the answer to a read started by
    /// [`WindowHandle::request_clipboard_text`],
    /// [`WindowHandle::request_clipboard_mime_list`] or
    /// [`WindowHandle::request_clipboard_mime`], on the main thread.
    ///
    /// `token` is the one the request returned and `window_id` the window it
    /// was made for. The outcome is the one the request kind produces: text,
    /// [`ReadOutcome::MimeList`] or [`ReadOutcome::Bytes`]. Each request is
    /// answered exactly once, even when the clipboard could not serve it
    /// ([`ReadOutcome::Failed`]) and even when `window_id` has been closed
    /// since. `kind` is the selection that was read. Operations queued on
    /// `handle` are processed right after the callback returns. The default
    /// ignores the answer.
    fn on_clipboard_read(
        &mut self,
        _window_id: WindowId,
        _token: ReadToken,
        _kind: SelectionKind,
        _outcome: ReadOutcome,
        _handle: &WindowHandle<'_>,
    ) {
    }

    /// Called with the result of a write started by
    /// [`WindowHandle::set_clipboard_content`], on the main thread.
    ///
    /// `token` is the one the request returned and `window_id` the window it
    /// was made for. Each request is answered exactly once, on the turn of the
    /// event loop that applied it, even when the clipboard refused the content
    /// (`result` is then the error) and even when `window_id` has been closed
    /// since. Operations queued on `handle` are processed right after the
    /// callback returns. The default ignores the result.
    fn on_clipboard_write(
        &mut self,
        _window_id: WindowId,
        _token: WriteToken,
        _kind: SelectionKind,
        _result: Result<(), ClipboardError>,
        _handle: &WindowHandle<'_>,
    ) {
    }

    /// Called once per window, with that window's GL context **current**,
    /// immediately before its egui painter is destroyed and its GL context is
    /// torn down.
    ///
    /// This is the only point at which the app can delete GL objects it
    /// created for the window (renderers, textures, buffers) while the
    /// context that owns them still exists. It fires on every path that
    /// destroys a window: an accepted [`App::on_close_requested`], an
    /// app-initiated [`WindowHandle::close_window`], a viewport `Close`
    /// command, and — for any window still open — event-loop exit. By the
    /// time it fires for a close, `on_close_requested` has already returned
    /// `true` (when it applies), so the app may already have dropped its own
    /// per-window state; the hook exists so it can still free what that state
    /// owned in GL.
    ///
    /// `gl` is the window's `glow` context, and `context` says whether it is
    /// actually safe to issue GL calls through it. When `context` is
    /// [`GlContextState::Unavailable`] the window's context could not be made
    /// current: the app must drop its handles **without** touching `gl`,
    /// because with unshared contexts the names it holds could otherwise
    /// delete another window's objects. The default does nothing.
    fn on_window_destroying(
        &mut self,
        _window_id: WindowId,
        _gl: &glow::Context,
        _context: GlContextState,
    ) {
    }

    /// The event loop is exiting, after every window's [`App::on_window_destroying`]
    /// has run and the windows are gone.
    ///
    /// This is the one place the app hears of a shutdown the platform does not
    /// return from: macOS Cmd+Q ends in `exit()` once the exit notification has been
    /// handled, so code after the event loop's `run` call never runs. It runs after
    /// the windows are torn down so that whatever that teardown produces (a final
    /// event for a recording, say) is still seen, and it is given no GL context: none
    /// is current. It may block briefly; the event loop is already stopping. The
    /// default does nothing.
    fn on_exiting(&mut self) {}

    /// GL clear color for the given window (supports transparency via alpha).
    fn clear_color(&self, window_id: WindowId) -> [f32; 4];

    /// Report how much of the frame just rendered in [`App::update`]
    /// actually changed, so the windowing layer can decide whether to skip
    /// the full-framebuffer clear and present only the damaged region.
    ///
    /// Called by the windowing layer **once per frame, immediately after
    /// [`App::update`] returns** for that window. The app should compute the
    /// answer during `update` and hand it back here (typically by draining a
    /// per-window value it set during the UI pass).
    ///
    /// The default returns [`FrameDamage::Full`] — the conservative,
    /// always-correct behavior. An app only needs to override this to opt
    /// into partial-present / skip-clear optimizations, and returning `Full`
    /// at any time is always safe.
    fn take_frame_damage(&mut self, _window_id: WindowId) -> FrameDamage {
        FrameDamage::Full
    }

    /// Drain the terminal band's shape-index range within this frame's
    /// `full_output.shapes`.
    ///
    /// The "terminal band" is the region of the frame — pane content, pane
    /// borders, and related overlays — that is rebuilt every frame and is
    /// tessellated/painted separately from the rest of the chrome (menu bar,
    /// tab bar, modals) by `run_frame`'s 3-way head/band/tail split. An app
    /// that wants to participate paints the band into the SAME egui layer as
    /// the rest of its chrome during `update()` (routing it into a dedicated
    /// layer instead trips egui's cross-layer hit-test "hidden" rule and can
    /// suppress hover/click/drag on band widgets), remembers the band's
    /// shape-index range within that layer's `PaintList`, and returns a
    /// clone of exactly that range here. This range is interpreted as an
    /// index range into `full_output.shapes` (the background layer drains
    /// first, so the two coincide) — slicing by range avoids having to
    /// clone the band's shapes.
    ///
    /// Called by the windowing layer once per frame, after [`App::update`]
    /// returns for that window, mirroring [`App::take_frame_damage`].
    /// Reset-on-read: the app leaves `0..0` behind so a stale range can
    /// never be reused by a frame that didn't recompute it.
    ///
    /// The default returns `0..0` — the conservative, always-correct
    /// behavior for an app that does not participate in this optimization
    /// (or has not yet wired it up): `run_frame` treats an empty range as
    /// "everything is tail", painting the whole frame in one call, exactly
    /// as before the band split existed.
    fn take_terminal_band_range(&mut self, _window_id: WindowId) -> std::ops::Range<usize> {
        0..0
    }

    /// Drain the delay the app itself requested via `ctx.request_repaint_after`
    /// during this frame's `update()`, for this window. Called once per
    /// frame after `update()` returns, mirroring
    /// `take_frame_damage`/`take_terminal_band_range`.
    ///
    /// The default returns `None` — the conservative, always-correct
    /// behavior. Reset-on-read: the app leaves `None` behind so a stale
    /// delay can never be reused by a frame that didn't recompute it.
    fn take_terminal_requested_delay(&mut self, _window_id: WindowId) -> Option<Duration> {
        None
    }

    /// Shared cell through which the windowing layer publishes the
    /// **authoritative** [`PresentRegion`] for each frame.
    ///
    /// Returning `Some(flag)` opts the window into damage-aware presentation.
    /// Each frame, after the windowing layer resolves the partial-present gate
    /// (the app's [`FrameDamage`], the buffer-age-driven damage union, and
    /// platform support) and **before** the paint callbacks execute, it
    /// stores the result into this cell: [`PresentRegion::Region`] when only
    /// that region is being presented (the full clear was skipped), or
    /// [`PresentRegion::Full`] for a normal full clear + present.
    ///
    /// This is the single source of truth. An app that scissors its own draws
    /// must read this same published region inside its paint callbacks —
    /// never a narrower rect it computed itself — so the scissor can never
    /// disagree with what the windowing layer actually redrew (the
    /// black-cell hazard this replaces `present_is_partial: AtomicBool`
    /// to close; see [`PresentRegion`]'s doc). Because the callbacks run on
    /// the same thread immediately after the store, an uncontended `Mutex`
    /// lock is sufficient — no atomics needed.
    ///
    /// The default returns `None`: the window is presented fully every frame
    /// and no region is published.
    fn present_partial_flag(
        &self,
        _window_id: WindowId,
    ) -> Option<std::sync::Arc<std::sync::Mutex<PresentRegion>>> {
        None
    }

    /// Whether `pos` (egui LOGICAL points, top-left origin) is over a
    /// chrome-interactive region of this window (menu bar, tab bar,
    /// split-border drag sensors) — the region-aware pointer gate. Consulted
    /// by [`App::pointer_motion_needs_repaint`]'s `chrome_interactive` term
    /// and by the app's own frame-damage staging (`pointer_over_chrome`) to
    /// decide whether pointer motion over such a region should force a full
    /// present. Default `true` (conservative: an app that hasn't wired this
    /// up treats every position as chrome-interactive).
    fn is_chrome_interactive_at(&self, _window_id: WindowId, _pos: egui::Pos2) -> bool {
        true
    }

    /// Pointer motion over static terminal content was measured at 58fps vs.
    /// 1.95fps idle, with 95% of those frames changing zero pixels: should THIS `CursorMoved` event schedule a repaint?
    ///
    /// `egui-winit` 0.35's `on_window_event` reports `repaint: true`
    /// unconditionally for `WindowEvent::CursorMoved` — the windowing layer
    /// cannot distinguish "pointer moved, something might have changed" from
    /// "pointer moved, nothing on screen changed" using egui's own signal
    /// alone. This hook lets the app answer that question using state only
    /// the app has (pane geometry, selection state, mouse-tracking mode,
    /// open overlays).
    ///
    /// Default `true` — conservative: an app that has not wired this up
    /// keeps the "every pointer motion schedules a repaint"
    /// behavior exactly. This is purely a repaint-SCHEDULING gate (whether
    /// `event_loop` calls `window.request_redraw()` for this event at all);
    /// it does not affect `is_chrome_interactive_at`'s separate
    /// chrome-damage axis, and `MouseInput`/`MouseWheel`/`CursorEntered`/
    /// `CursorLeft` are deliberately NOT gated by this — only `CursorMoved`.
    ///
    /// Takes both the previous and the current pointer
    /// position ([`PointerMotionPositions`]) rather than the current
    /// position alone. Cell-granular suppression (URL hover, selection
    /// extent, the command-block gutter) needs to know whether motion
    /// crossed a cell boundary, which is meaningless without the prior
    /// position. `previous` is `None` only for the very first `CursorMoved`
    /// this window has observed (or the first since the pointer last left
    /// the window) — see `event_loop.rs`'s `CursorMoved`/`CursorLeft`
    /// handling for exactly when it resets.
    fn pointer_motion_needs_repaint(
        &self,
        _window_id: WindowId,
        _positions: PointerMotionPositions,
    ) -> bool {
        true
    }

    /// Hook to modify raw input before egui processes it.
    ///
    /// Default implementation does nothing.
    ///
    /// An implementation must not insert, remove or reorder `raw_input.events`:
    /// the indices in every [`KeyRecord`] delivered to [`App::on_key_record`]
    /// for this frame refer to positions in that list.
    fn raw_input_hook(&mut self, _window_id: WindowId, _raw_input: &mut egui::RawInput) {}

    /// Called for keyboard keys that egui cannot deliver (keypad
    /// operators/directional, media, print/pause/menu keys).
    /// Delivered BEFORE egui-winit and only for that narrow blocked set; all
    /// other keys reach the app through egui as usual. A keypad key pressed
    /// while an egui text field has focus, or that the app claims through
    /// [`App::keypad_key_use`], reaches the app through egui as well.
    ///
    /// `event` carries the key's [`KeyRecord`], built by the same recorder as
    /// the records of forwarded keys: the physical key, location, logical key,
    /// key without modifiers, text, transition, repeat, origin and the
    /// per-side modifier state after the event. Its [`KeyRecord::emitted`] is
    /// empty (egui-winit never saw the event) and its
    /// [`KeyRecord::queued_at`] is the length of the frame's event list when
    /// the key arrived. The default implementation does nothing.
    fn on_raw_key_event(&mut self, _window_id: WindowId, _event: RawKeyEvent) {}

    /// Called with the identity of every key event forwarded to egui-winit,
    /// in order, immediately before the [`App::update`] pass whose
    /// `RawInput::events` contain the events that key produced.
    ///
    /// The record's [`EmittedEvents`] indices are positions in that pass's
    /// `RawInput::events`. A record exists for every forwarded key event,
    /// including a synthetic one and one egui-winit ignored (its
    /// `EmittedEvents` is then empty). A lone Ctrl + V (off macOS) has a
    /// record that claims both its `Event::Key` and an `Event::Paste` the
    /// windowing layer appended after it; the application may treat that paste
    /// as a by-product of the key. There is none for a key the windowing layer
    /// intercepts whole before egui-winit: the keyboard's Paste key, macOS
    /// Cmd + V and Shift + Insert when they paste (the Wayland-safe paste
    /// work-around), and the keys routed to [`App::on_raw_key_event`]. A press
    /// handed on as a key instead (one claimed through
    /// [`App::paste_key_use`], or macOS Cmd + Shift + V in the terminal) is
    /// forwarded and has a record. Later passes of the same
    /// frame receive no records, matching their empty event list. Records
    /// whose events were taken without an update are dropped.
    ///
    /// `freminal-windowing` reports what winit said and what egui-winit did
    /// and makes no policy decision about either.
    ///
    /// The default implementation does nothing.
    fn on_key_record(&mut self, _window_id: WindowId, _record: KeyRecord) {}

    /// Asked before a key press pastes into the terminal of `window_id`.
    /// Answering [`PasteKeyUse::Key`] hands the press on as a key instead.
    ///
    /// Not asked about a paste into a text field or about the keyboard's
    /// Paste key.
    fn paste_key_use(
        &self,
        _window_id: WindowId,
        _key: egui::Key,
        _modifiers: egui::Modifiers,
    ) -> PasteKeyUse {
        PasteKeyUse::Paste
    }

    /// Asked when a keypad key is pressed in `window_id` and no egui text
    /// field has focus. Answer [`KeypadKeyUse::Interface`] while something
    /// other than the terminal has the keyboard (a list, a dialog's buttons)
    /// to have the key reach egui as an ordinary digit, operator or Enter.
    ///
    /// The answer holds for the whole keystroke: the key's repeats and its
    /// release go where its press went, whatever has the keyboard by then.
    /// Not asked while a text field has focus, which always gets the key.
    ///
    /// This is asked between frames. `ctx` is the window's egui context as its
    /// last frame left it, so a menu that frame opened is open in it and one
    /// it closed is not; input still waiting for the next frame has had no
    /// effect yet.
    ///
    /// egui cannot tell the key from its main-row twin, so an app that reads
    /// the key itself (to record a shortcut, say) must answer
    /// [`KeypadKeyUse::Raw`], or it takes one key for the other.
    fn keypad_key_use(&self, _window_id: WindowId, _ctx: &egui::Context) -> KeypadKeyUse {
        KeypadKeyUse::Raw
    }

    /// Synchronous, PTY-agnostic pointer-motion observation,
    /// independent of repaint scheduling.
    ///
    /// Called from the `CursorMoved` fast path in `event_loop.rs`, on every
    /// motion event, regardless of what [`App::pointer_motion_needs_repaint`]
    /// answers for the same event — the two hooks are deliberately
    /// uncoupled axes (repaint scheduling vs. this synchronous observation),
    /// not one gating the other. This is what lets an app deliver an
    /// immediate PTY mouse-tracking report on every motion even on a frame
    /// the repaint gate suppresses (see `Documents/DESIGN_DECISIONS.md`,
    /// "Damage Model" / "Pointer motion and PTY mouse reports are
    /// separate axes"). `freminal-windowing` itself knows nothing about mouse
    /// reports, PTY encoding, or terminal modes — this hook's only job is
    /// to deliver the raw pointer position and chorded modifiers to the app
    /// synchronously; every downstream decision is the app's.
    ///
    /// The default implementation does nothing.
    fn on_pointer_moved(&mut self, _window_id: WindowId, _event: PointerMotionEvent) {}

    /// Synchronous, PTY-agnostic pointer-button press/release
    /// observation.
    ///
    /// Called from the `MouseInput` arm of the same fast path, for every
    /// button winit reports that [`PointerButton::from_winit`] can convert
    /// (Left/Right/Middle/Back/Forward — five standard pointer buttons).
    /// Only `winit::event::MouseButton::Other(_)` is silently NOT delivered
    /// here, because its mapping is genuinely unknown — the caller must not
    /// guess one (see that method's doc). This hook exists so an app can
    /// track held-button state for use by `?1002`/`?1003` mouse-tracking
    /// motion reports; it does NOT itself emit any PTY report — button
    /// press/release PTY reporting stays in the app's existing frame-time
    /// path.
    ///
    /// The default implementation does nothing.
    fn on_pointer_button(&mut self, _window_id: WindowId, _event: PointerButtonEvent) {}

    /// Synchronous, PTY-agnostic
    /// notification that pointer presence over this window was lost —
    /// either the pointer physically left the window (`CursorLeft`) or the
    /// window lost OS focus (`Focused(false)`).
    ///
    /// Neither event carries further pointer/button events until the
    /// pointer re-enters or focus returns, so any "held button" state an
    /// app derived from earlier `on_pointer_button` observations can no
    /// longer be trusted to describe a real, in-progress gesture — the
    /// matching release may never be observed (e.g. it happens over a
    /// different window, or while this window is unfocused and winit does
    /// not deliver it here). This hook lets an app reset that state so
    /// re-entry/focus-regain starts clean rather than preserving a phantom
    /// held button.
    ///
    /// The default implementation does nothing.
    fn on_pointer_presence_lost(&mut self, _window_id: WindowId, _reason: PointerPresenceLoss) {}
}

/// A pointer button explicitly named for delivery through the `App`
/// boundary, converted from `winit::event::MouseButton` via
/// [`Self::from_winit`].
///
/// Named domain enum (`freminal-state-representation`), not the winit type
/// directly, so `freminal-windowing`'s `App` trait names exactly winit's
/// five standard pointer buttons rather than exposing the winit type (whose
/// `Other(u16)` variant carries a raw, driver-specific code) directly.
/// `freminal-windowing` remains PTY-agnostic: this enum only names which
/// physical button transitioned, and carries no opinion about what (if
/// anything) a PTY mouse-report encoder does with `Back`/`Forward` — see
/// [`Self::from_winit`]'s doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    /// The primary (usually left) mouse button.
    Left,
    /// The secondary (usually right) mouse button.
    Right,
    /// The tertiary (usually middle/scroll-wheel) mouse button.
    Middle,
    /// The first "extra" button on some mice (commonly a side/thumb
    /// button, e.g. browser "Back").
    Back,
    /// The second "extra" button on some mice (commonly a side/thumb
    /// button, e.g. browser "Forward").
    Forward,
}

impl PointerButton {
    /// Convert a `winit::event::MouseButton`, explicitly. Returns `None`
    /// only for `Other(_)` — a raw, driver-specific button code with no
    /// established mapping at all, so a caller must not guess one (the
    /// "safely ignored, not guessed" requirement this method exists to
    /// satisfy). `Left`/`Right`/`Middle`/`Back`/`Forward` — winit's entire
    /// named set — all convert.
    #[must_use]
    pub const fn from_winit(button: winit::event::MouseButton) -> Option<Self> {
        match button {
            winit::event::MouseButton::Left => Some(Self::Left),
            winit::event::MouseButton::Right => Some(Self::Right),
            winit::event::MouseButton::Middle => Some(Self::Middle),
            winit::event::MouseButton::Back => Some(Self::Back),
            winit::event::MouseButton::Forward => Some(Self::Forward),
            winit::event::MouseButton::Other(_) => None,
        }
    }
}

/// Why pointer presence over a window was lost, delivered via
/// [`App::on_pointer_presence_lost`].
///
/// Named domain enum (`freminal-state-representation`), not a bare `bool`:
/// the two reasons are genuinely distinct events at the windowing layer
/// (`CursorLeft` vs. `Focused(false)`) even though an app may choose to
/// react to them identically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPresenceLoss {
    /// The pointer physically left the window (`WindowEvent::CursorLeft`).
    LeftWindow,
    /// The window lost OS focus (`WindowEvent::Focused(false)`).
    FocusLost,
}

/// Whether a pointer button transitioned to pressed or released, delivered
/// via [`App::on_pointer_button`].
///
/// Named domain enum, not a bare `bool` (`freminal-state-representation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButtonAction {
    /// The button was just pressed.
    Pressed,
    /// The button was just released.
    Released,
}

/// A pointer-motion event delivered synchronously to
/// [`App::on_pointer_moved`], independent of repaint scheduling.
#[derive(Debug, Clone, Copy, PartialEq)]
// `egui::Pos2`'s `f32` fields cannot implement `Eq` — deriving it here is
// not possible, not merely skipped.
#[allow(clippy::derive_partial_eq_without_eq)]
pub struct PointerMotionEvent {
    /// Pointer position, egui logical points, window-relative, top-left
    /// origin — the same convention [`App::pointer_motion_needs_repaint`]
    /// uses.
    pub pos: egui::Pos2,
    /// Chorded modifier state (`EguiState::modifiers()`) as of this event.
    pub modifiers: egui::Modifiers,
}

/// The previous and current pointer position for one `CursorMoved` event,
/// delivered to [`App::pointer_motion_needs_repaint`].
///
/// `previous` is captured by `event_loop.rs`'s `WindowState::pointer_history`
/// (a `PointerMotionHistory`) **before** it records the current event's
/// position — so it is genuinely the position of the immediately preceding
/// `CursorMoved` this window observed, not a recomputation of `current`. It
/// is `None` exactly when `pointer_history` had no recorded position:
/// before the first `CursorMoved` a window has ever received, or after a
/// `CursorLeft` reset it (see `event_loop.rs`'s `WindowEvent::CursorLeft`
/// arm, which calls `PointerMotionHistory::clear`) — the pointer
/// re-entering the window starts a fresh "first motion" with no known prior
/// position, even though the window itself is not new.
#[derive(Debug, Clone, Copy, PartialEq)]
// `egui::Pos2`'s `f32` fields cannot implement `Eq` — deriving it here is
// not possible, not merely skipped.
#[allow(clippy::derive_partial_eq_without_eq)]
pub struct PointerMotionPositions {
    /// The prior `CursorMoved` position, or `None` for the first motion
    /// event since window creation or since the pointer last left the
    /// window.
    pub previous: Option<egui::Pos2>,
    /// This event's position, egui logical points, window-relative,
    /// top-left origin.
    pub current: egui::Pos2,
}

/// A pointer-button press/release event delivered synchronously to
/// [`App::on_pointer_button`].
///
/// `freminal-windowing` transports `modifiers` only — it does not
/// interpret them. Any modifier-dependent behavior (e.g. a
/// Shift-held-secondary-button escape hatch) is entirely the app's
/// decision, kept out of this PTY-agnostic crate.
///
/// Unlike [`PointerMotionEvent`] (which carries `egui::Pos2` and so cannot
/// derive `Eq`), every field here — `PointerButton`, `PointerButtonAction`,
/// and `egui::Modifiers` — is itself `Eq`, so this type derives it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerButtonEvent {
    /// Which button transitioned.
    pub button: PointerButton,
    /// Pressed or released.
    pub action: PointerButtonAction,
    /// Chorded modifier state (`EguiState::modifiers()`) as of this event.
    pub modifiers: egui::Modifiers,
}

/// A keyboard event for a key egui cannot deliver, delivered via
/// [`App::on_raw_key_event`].
///
/// It is the key's [`KeyRecord`] and nothing else: the windowing layer reports
/// what winit said and makes no decision about the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawKeyEvent {
    /// The identity of the key event, built like the record of a forwarded
    /// key but with no egui events emitted.
    pub record: KeyRecord,
}

/// Last-known geometry for a window, tracked by the windowing layer.
///
/// All values are in **logical pixels** to match the units used by
/// [`WindowConfig::inner_size`] and [`WindowConfig::position`] when
/// creating a window.  This lets the app roundtrip geometry across
/// sessions without having to know the current scale factor.
///
/// On Wayland, `position` is typically `None` because the compositor does
/// not expose window position.  Either field may be `None` on a freshly
/// created window that has not yet received its first configure event.
///
/// Besides geometry proper, it carries the two window-state facts the app
/// cannot read from a frame while the window is hidden: whether the window
/// has keyboard focus and whether it is minimized. Both are
/// [`WindowFocusState::Unknown`] / [`WindowMinimizedState::Unknown`] until the
/// windowing layer has learned them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowGeometry {
    /// Inner (client-area) size in logical pixels: `(width, height)`.
    pub size: Option<(u32, u32)>,
    /// Outer (frame) position in logical pixels: `(x, y)`.
    pub position: Option<(i32, i32)>,
    /// Whether the window has keyboard focus, from the last focus event.
    pub focus: WindowFocusState,
    /// Whether the window is minimized, as last sampled from the platform.
    pub minimized: WindowMinimizedState,
}

/// Whether a window has keyboard focus, as last reported by the platform.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowFocusState {
    /// No focus event has been seen for the window yet.
    #[default]
    Unknown,
    /// The window has keyboard focus.
    Focused,
    /// The window does not have keyboard focus.
    Unfocused,
}

/// Whether a window is minimized, as last sampled from the platform.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WindowMinimizedState {
    /// The platform cannot tell (Wayland, for one) or has not been asked yet.
    #[default]
    Unknown,
    /// The window is minimized.
    Minimized,
    /// The window is not minimized.
    NotMinimized,
}

/// How strongly a window asks the user's attention (a taskbar flash, a dock
/// bounce) through [`WindowHandle::request_user_attention`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAttention {
    /// A request that is easy to ignore.
    Informational,
    /// A request that is hard to ignore.
    Critical,
    /// Cancel an earlier request.
    Reset,
}

/// Identifies one [`WindowHandle::set_clipboard_content`] request, and the
/// [`App::on_clipboard_write`] call that answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriteToken(u64);

/// Handle for requesting window operations from the [`App`].
///
/// Passed by reference during event loop callbacks. Operations are queued
/// and executed after the current callback returns.
pub struct WindowHandle<'a> {
    proxy: &'a winit::event_loop::EventLoopProxy<UserEvent>,
    pending_ops: &'a std::cell::RefCell<Vec<WindowOp>>,
    geometry: &'a std::cell::RefCell<std::collections::HashMap<WindowId, WindowGeometry>>,
    app_tokens: &'a app_reads::AppTokens,
    /// What the clipboard could use when this handle was built.
    selections: clipboard::SelectionSupport,
}

impl WindowHandle<'_> {
    /// Request that a new window be created.
    pub fn create_window(&self, config: WindowConfig) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::CreateWindow(config));
    }

    /// Move window `id` onto a monitor (see [`place_on_monitor`]).
    ///
    /// An index with no monitor behind it logs a warning and the window is
    /// moved to `placement.position` as absolute desktop coordinates instead,
    /// or left where it is when there is none. On Wayland the compositor
    /// decides placement, so the request is ignored.
    pub fn place_on_monitor(&self, id: WindowId, placement: MonitorTarget) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::PlaceOnMonitor(id, placement));
    }

    /// Request that a window be closed.
    pub fn close_window(&self, id: WindowId) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::CloseWindow(id));
    }

    /// Ask for a window to be closed the way an OS close request would be.
    ///
    /// Unlike [`WindowHandle::close_window`], which closes unconditionally,
    /// this first asks the app through [`App::on_close_requested`]: the window
    /// is closed only if that returns `true`, so the app's shutdown and save
    /// logic runs. Use it for a close the app decided on itself.
    pub fn request_close(&self, id: WindowId) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestClose(id));
    }

    /// Request an immediate repaint for a window.
    pub fn request_repaint(&self, id: WindowId) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestRepaint(id));
    }

    /// Request a frame at or after `delay` from now.
    ///
    /// This is an explicit future deadline: a frame that runs *before* it
    /// (an input-driven follow-up, say) does not satisfy it, and the request
    /// survives until a frame runs at or after the instant. Use it for work
    /// that must see a frame no sooner than a given time, such as a debounce.
    /// Requests close together collapse into the later one, and a window
    /// keeps a small bounded number of them.
    ///
    /// `delay` is floored to 16ms (the 60fps budget), like every other delayed
    /// repaint path. Contrast [`RepaintProxy::request_repaint_after`], which
    /// is a throttled "soonest frame" wake that any frame satisfies.
    pub fn request_repaint_after(&self, id: WindowId, delay: Duration) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestRepaintAfter(id, delay));
    }

    /// Ask the user's attention to a window (a taskbar flash, a dock bounce),
    /// as a window that is not in front or not visible would, or cancel an
    /// earlier request with [`UserAttention::Reset`].
    pub fn request_user_attention(&self, id: WindowId, kind: UserAttention) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestUserAttention(id, kind));
    }

    /// Set the title of a window.
    pub fn set_title(&self, id: WindowId, title: &str) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetTitle(id, title.to_owned()));
    }

    /// Change which macOS Option keys produce the base character for a
    /// window. Does nothing on other platforms.
    pub fn set_option_as_alt(&self, id: WindowId, value: OptionAsAlt) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetOptionAsAlt(id, value));
    }

    /// Set window visibility.
    pub fn set_visible(&self, id: WindowId, visible: bool) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetVisible(id, visible));
    }

    /// Set window minimized state.
    pub fn set_minimized(&self, id: WindowId, minimized: bool) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetMinimized(id, minimized));
    }

    /// Request that a window be focused (brought to front).
    pub fn focus_window(&self, id: WindowId) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::FocusWindow(id));
    }

    /// Put `text` on the system selection `kind`.
    ///
    /// Applied by the event loop after the current callback returns, through
    /// the same clipboard that egui's own copies use, so it is dispatched
    /// first and a Wayland copy carries the latest input serial. A selection
    /// the platform does not have (PRIMARY on macOS and Windows) and a copy
    /// the clipboard refuses are dropped with a `debug` log that carries no
    /// text.
    pub fn set_clipboard_text(&self, kind: SelectionKind, text: String) {
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetClipboardText(kind, text));
    }

    /// Whether the clipboard can use the selection `kind`, as of this callback.
    ///
    /// [`SelectionAvailability::Unavailable`] for PRIMARY on macOS and
    /// Windows, on a Wayland compositor that does not offer a primary
    /// selection, and for every kind before the first window exists (the
    /// clipboard is started with it). A write to a selection that is not
    /// supported is dropped, and a read of one is answered as unsupported or
    /// failed, so an application that gives a feature up where PRIMARY is
    /// missing asks here first.
    #[must_use]
    pub const fn clipboard_supports(&self, kind: SelectionKind) -> SelectionAvailability {
        self.selections.availability(kind)
    }

    /// Read the system selection `kind` on behalf of `window`, and return the
    /// token the answer will carry.
    ///
    /// The answer arrives through [`App::on_clipboard_read`] with this token,
    /// exactly once for each request: on the same turn of the event loop when
    /// the backend can answer at once, otherwise when the data has arrived
    /// (another Wayland client has to send it). A read that cannot be served
    /// is answered as [`ReadOutcome::Failed`] or [`ReadOutcome::Unsupported`],
    /// never left unanswered. If `window` is closed in the meantime the answer
    /// is still delivered, with `window`, and the application decides what it
    /// is worth.
    ///
    /// The token is allocated here, not by the caller, so it cannot collide
    /// with the tokens of the windowing layer's own paste reads or with another
    /// request's. Keep the token with whatever the answer is for.
    #[must_use]
    pub fn request_clipboard_text(&self, window: WindowId, kind: SelectionKind) -> ReadToken {
        let token = self.app_tokens.allocate();
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestClipboardText(window, kind, token));
        token
    }

    /// Read the formats the system selection `kind` is offered in, on behalf
    /// of `window`, and return the token the answer will carry.
    ///
    /// The answer is a [`ReadOutcome::MimeList`], delivered through
    /// [`App::on_clipboard_read`] exactly once, with the same timing and the
    /// same failure behaviour as [`WindowHandle::request_clipboard_text`]. A
    /// clipboard that only carries text lists at most `text/plain`.
    #[must_use]
    pub fn request_clipboard_mime_list(&self, window: WindowId, kind: SelectionKind) -> ReadToken {
        let token = self.app_tokens.allocate();
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestClipboardMimeList(window, kind, token));
        token
    }

    /// Read one format of the system selection `kind`, on behalf of `window`,
    /// and return the token the answer will carry.
    ///
    /// The answer is a [`ReadOutcome::Bytes`], or [`ReadOutcome::Empty`] when
    /// the selection holds nothing in that format, delivered through
    /// [`App::on_clipboard_read`] exactly once, with the same timing and the
    /// same failure behaviour as [`WindowHandle::request_clipboard_text`].
    #[must_use]
    pub fn request_clipboard_mime(
        &self,
        window: WindowId,
        kind: SelectionKind,
        mime: MimeType,
    ) -> ReadToken {
        let token = self.app_tokens.allocate();
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::RequestClipboardMime(window, kind, mime, token));
        token
    }

    /// Put `content`, in every format it carries, on the system selection
    /// `kind` on behalf of `window`, and return the token the result will
    /// carry.
    ///
    /// Applied by the event loop after the current callback returns, the way
    /// [`WindowHandle::set_clipboard_text`] is (dispatched first, so a Wayland
    /// copy carries the latest input serial). The result arrives through
    /// [`App::on_clipboard_write`] exactly once, on that same turn: `Ok` when
    /// the clipboard took the content, otherwise the error (for instance
    /// [`ClipboardError::NotRepresentable`] when the clipboard only carries
    /// text and the content has none). Failures are logged without the
    /// content.
    #[must_use]
    pub fn set_clipboard_content(
        &self,
        window: WindowId,
        kind: SelectionKind,
        content: ClipboardContent,
    ) -> WriteToken {
        let token = self.app_tokens.allocate_write();
        self.pending_ops
            .borrow_mut()
            .push(WindowOp::SetClipboardContent(window, kind, content, token));
        token
    }

    /// How much content the selection `kind` can carry, as of this callback:
    /// any format on the Wayland guest, X11, Windows and macOS backends, plain text
    /// only elsewhere and before the first window exists.
    #[must_use]
    pub const fn clipboard_mime_support(&self, kind: SelectionKind) -> MimeSupport {
        self.selections.mime_support(kind)
    }

    /// Get a clone of the event loop proxy for cross-thread repaint requests.
    #[must_use]
    pub fn event_loop_proxy(&self) -> RepaintProxy {
        RepaintProxy {
            proxy: self.proxy.clone(),
        }
    }

    /// Query the last-known geometry for a window.
    ///
    /// Returns `None` if the window does not exist.  Either field inside the
    /// returned `WindowGeometry` may still be `None` if the compositor has
    /// not reported that value (e.g. `position` on Wayland).
    ///
    /// Geometry is tracked from winit `Resized` / `Moved` events and is
    /// always up to date with the window's current state at the time of
    /// this call.  This is more reliable than `ctx.input().viewport()`,
    /// which only populates `inner_rect` / `outer_rect` after the first
    /// such event arrives for the target window's egui context.
    #[must_use]
    pub fn window_geometry(&self, id: WindowId) -> Option<WindowGeometry> {
        self.geometry.borrow().get(&id).copied()
    }
}

/// Thread-safe handle for requesting repaints from non-GUI threads (e.g. PTY).
#[derive(Clone)]
pub struct RepaintProxy {
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
}

impl RepaintProxy {
    /// Request a repaint for the given window.
    pub fn request_repaint(&self, id: WindowId) {
        let _ = self.proxy.send_event(UserEvent::RequestRepaint(id));
    }

    /// Request a throttled "soonest frame" wake for the given window.
    ///
    /// The wake asks for a frame `delay` after the window's last frame
    /// started, but never sooner than a few milliseconds from now: that short
    /// window lets output that follows the request be drawn by the same
    /// frame. If no frame has run yet it asks for `delay` from now. `delay` is
    /// floored to one refresh period of the monitor the window is on (60 Hz
    /// when unknown), so pass `Duration::ZERO` for "the next frame": a
    /// bursty producer then cannot drive the GUI faster than the display
    /// refreshes. A longer delay is honoured. *Any* frame that runs satisfies
    /// it, and the window takes the earliest of its pending wakes. Contrast
    /// [`WindowHandle::request_repaint_after`], an at-or-after deadline that
    /// survives earlier frames.
    pub fn request_repaint_after(&self, id: WindowId, delay: Duration) {
        let _ = self
            .proxy
            .send_event(UserEvent::RequestRepaintAfter(id, delay));
    }
}

/// Internal user events sent via `EventLoopProxy`.
#[derive(Debug)]
pub(crate) enum UserEvent {
    RequestRepaint(WindowId),
    RequestRepaintAfter(WindowId, Duration),
    /// A clipboard read finished on another thread, or the clipboard's own
    /// connection has events to dispatch. Sent by the clipboard's waker.
    ClipboardReadReady,
}

/// Internal window operations queued by [`WindowHandle`].
///
/// Variant fields are consumed by the event loop's pending-ops processor.
pub(crate) enum WindowOp {
    CreateWindow(WindowConfig),
    CloseWindow(WindowId),
    RequestClose(WindowId),
    RequestRepaint(WindowId),
    RequestRepaintAfter(WindowId, Duration),
    SetTitle(WindowId, String),
    RequestUserAttention(WindowId, UserAttention),
    SetOptionAsAlt(WindowId, OptionAsAlt),
    SetVisible(WindowId, bool),
    SetMinimized(WindowId, bool),
    FocusWindow(WindowId),
    PlaceOnMonitor(WindowId, MonitorTarget),
    SetClipboardText(SelectionKind, String),
    RequestClipboardText(WindowId, SelectionKind, ReadToken),
    RequestClipboardMimeList(WindowId, SelectionKind, ReadToken),
    RequestClipboardMime(WindowId, SelectionKind, MimeType, ReadToken),
    SetClipboardContent(WindowId, SelectionKind, ClipboardContent, WriteToken),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_make_current_allows_gl_teardown() {
        let state = GlContextState::from_make_current::<Error>(&Ok(()));
        assert_eq!(state, GlContextState::Current);
        assert!(state.is_current());
    }

    #[test]
    fn failed_make_current_forbids_gl_teardown() {
        // Unshared contexts: a delete issued without this window's context
        // current would hit another window's objects of the same name.
        let state = GlContextState::from_make_current(&Err(Error::MakeCurrent("lost".to_owned())));
        assert_eq!(state, GlContextState::Unavailable);
        assert!(!state.is_current());
    }

    #[test]
    fn window_config_defaults() {
        let config = WindowConfig {
            title: "test".to_owned(),
            inner_size: None,
            position: None,
            monitor: None,
            transparent: false,
            icon: None,
            app_id: None,
            option_as_alt: OptionAsAlt::default(),
        };
        assert_eq!(config.title, "test");
        assert_eq!(config.option_as_alt, OptionAsAlt::None);
        assert!(!config.transparent);
        assert!(config.inner_size.is_none());
        assert!(config.icon.is_none());
        assert!(config.app_id.is_none());
    }

    #[test]
    fn window_config_with_size() {
        let config = WindowConfig {
            title: "sized".to_owned(),
            inner_size: Some((800, 600)),
            position: None,
            monitor: None,
            transparent: true,
            icon: None,
            app_id: Some("test.app".to_owned()),
            option_as_alt: OptionAsAlt::Both,
        };
        assert_eq!(config.option_as_alt, OptionAsAlt::Both);
        assert_eq!(config.inner_size, Some((800, 600)));
        assert!(config.transparent);
        assert_eq!(config.app_id.as_deref(), Some("test.app"));
    }

    #[test]
    fn error_display() {
        let err = Error::EventLoopCreation("test".to_owned());
        assert!(err.to_string().contains("test"));

        let err = Error::GlContextCreation("gl fail".to_owned());
        assert!(err.to_string().contains("gl fail"));

        let err = Error::SurfaceCreation("surface fail".to_owned());
        assert!(err.to_string().contains("surface fail"));

        let err = Error::WindowCreation("window fail".to_owned());
        assert!(err.to_string().contains("window fail"));

        let err = Error::MakeCurrent("make current fail".to_owned());
        assert!(err.to_string().contains("make current fail"));

        let err = Error::SwapBuffers("swap fail".to_owned());
        assert!(err.to_string().contains("swap fail"));
    }

    /// Minimal `App` implementer that relies entirely on default method
    /// bodies, used to pin the default behavior of
    /// `App::take_terminal_band_range` — mirroring the pre-existing
    /// `take_frame_damage` default — without constructing a full
    /// `freminal::gui::FreminalGui`, which is impractical headlessly (its
    /// windows are keyed by a real winit `WindowId`).
    ///
    /// `pointer_motion_needs_repaint` and `chrome_interactive` are
    /// configurable so tests (here and in `event_loop.rs`, which has
    /// `pub(crate)` visibility onto this struct) can exercise BOTH the
    /// conservative trait defaults (`true`/`true` — `Default::default()`,
    /// matching `App::pointer_motion_needs_repaint`/`is_chrome_interactive_at`'s
    /// own bodies) and a suppressing app (`false`) against the real
    /// `event_loop.rs` dispatch function (`should_schedule_cursor_moved`)
    /// instead of re-implementing its boolean expression inline in a test.
    ///
    /// State-representation note: these are named fields set via struct-update
    /// syntax at the call site (`DummyApp { pointer_motion_needs_repaint:
    /// false, ..Default::default() }`), which reads unambiguously — the
    /// forbidden case per `freminal-state-representation` is a *positional*
    /// bool constructor (`DummyApp::new(true, false)`), not a named-field
    /// literal or a `bool` field read back by the identically-named trait
    /// method it overrides.
    pub struct DummyApp {
        /// Overrides `App::pointer_motion_needs_repaint`'s return value.
        pub pointer_motion_needs_repaint: bool,
        /// Overrides `App::is_chrome_interactive_at`'s return value.
        pub chrome_interactive: bool,
        /// Every `App::on_pointer_moved` call this instance has
        /// received, in order — lets a test prove the hook fired (and with
        /// what event) independent of whatever `pointer_motion_needs_repaint`
        /// answered for the same motion.
        pub pointer_moved_calls: Vec<PointerMotionEvent>,
        /// Every `App::on_pointer_button` call this instance
        /// has received, in order.
        pub pointer_button_calls: Vec<PointerButtonEvent>,
        /// Every `App::on_pointer_presence_lost` call this instance has
        /// received, in order.
        pub pointer_presence_loss_calls: Vec<PointerPresenceLoss>,
        /// How many times [`App::on_exiting`] ran.
        pub exiting_calls: u32,
    }

    impl Default for DummyApp {
        /// Matches the trait's own conservative defaults (`true` for both
        /// hooks) so `DummyApp::default()` (formerly a bare
        /// `DummyApp`) construction sites keep their original meaning.
        fn default() -> Self {
            Self {
                pointer_motion_needs_repaint: true,
                chrome_interactive: true,
                pointer_moved_calls: Vec::new(),
                pointer_button_calls: Vec::new(),
                pointer_presence_loss_calls: Vec::new(),
                exiting_calls: 0,
            }
        }
    }

    impl App for DummyApp {
        fn update(
            &mut self,
            _window_id: WindowId,
            _ctx: &egui::Context,
            _gl: &glow::Context,
            _handle: &WindowHandle<'_>,
        ) {
        }

        fn on_window_created(
            &mut self,
            _window_id: WindowId,
            _ctx: &egui::Context,
            _handle: &WindowHandle<'_>,
            _inner_size: (u32, u32),
        ) {
        }

        fn on_close_requested(&mut self, _window_id: WindowId) -> bool {
            true
        }

        fn clear_color(&self, _window_id: WindowId) -> [f32; 4] {
            [0.0, 0.0, 0.0, 1.0]
        }

        fn pointer_motion_needs_repaint(
            &self,
            _window_id: WindowId,
            _positions: PointerMotionPositions,
        ) -> bool {
            self.pointer_motion_needs_repaint
        }

        fn is_chrome_interactive_at(&self, _window_id: WindowId, _pos: egui::Pos2) -> bool {
            self.chrome_interactive
        }

        fn on_pointer_moved(&mut self, _window_id: WindowId, event: PointerMotionEvent) {
            self.pointer_moved_calls.push(event);
        }

        fn on_pointer_button(&mut self, _window_id: WindowId, event: PointerButtonEvent) {
            self.pointer_button_calls.push(event);
        }

        fn on_pointer_presence_lost(&mut self, _window_id: WindowId, reason: PointerPresenceLoss) {
            self.pointer_presence_loss_calls.push(reason);
        }

        fn on_exiting(&mut self) {
            self.exiting_calls += 1;
        }
    }

    #[test]
    fn take_terminal_band_range_default_is_empty_and_reset_on_read() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());

        // Empty (`0..0`) by default (no `update()` has run / default trait
        // body).
        assert_eq!(app.take_terminal_band_range(window_id), 0..0);

        // Reset-on-read: a second call still returns `0..0`, never a stale
        // or accumulated value.
        assert_eq!(app.take_terminal_band_range(window_id), 0..0);
    }

    /// Pins the default behavior of `App::take_terminal_requested_delay`,
    /// mirroring the `take_frame_damage`/`take_terminal_band_range` default
    /// discipline above, using the same `DummyApp`.
    #[test]
    fn take_terminal_requested_delay_default_is_none_and_reset_on_read() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());

        assert_eq!(app.take_terminal_requested_delay(window_id), None);
        // Reset-on-read: a second call still returns `None`.
        assert_eq!(app.take_terminal_requested_delay(window_id), None);
    }

    // ── `DummyApp`'s configurable overrides ──────────────────────────────

    #[test]
    fn dummy_app_default_matches_conservative_trait_defaults() {
        // `DummyApp::default()` must reproduce the exact behavior every
        // bare `DummyApp` construction relied on: the trait's own
        // conservative bodies at `lib.rs:332` (`is_chrome_interactive_at`)
        // and `lib.rs:355` (`pointer_motion_needs_repaint`), both `true`.
        let app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(10.0, 10.0);

        assert!(app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos
            }
        ));
        assert!(app.is_chrome_interactive_at(window_id, pos));
    }

    #[test]
    fn dummy_app_can_be_configured_to_suppress_pointer_motion() {
        let app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(10.0, 10.0);

        assert!(!app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos
            }
        ));
        // The other hook is untouched by the `..Default::default()` fill-in.
        assert!(app.is_chrome_interactive_at(window_id, pos));
    }

    #[test]
    fn dummy_app_can_be_configured_as_chrome_non_interactive() {
        let app = DummyApp {
            chrome_interactive: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(10.0, 10.0);

        assert!(!app.is_chrome_interactive_at(window_id, pos));
        // The other hook is untouched by the `..Default::default()` fill-in.
        assert!(app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos
            }
        ));
    }

    // ── `PointerButton::from_winit` ──────────────────────────────────────

    #[test]
    fn pointer_button_from_winit_converts_all_five_named_buttons() {
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Left),
            Some(PointerButton::Left)
        );
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Right),
            Some(PointerButton::Right)
        );
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Middle),
            Some(PointerButton::Middle)
        );
        // Review correction: Back/Forward must convert too, so a
        // physically-held Back/Forward button can still arm held-button
        // state and drive `?1002` motion reporting exactly as it did before
        // the hook existed (via the existing unsupported-button
        // fallback in `freminal::gui::mouse`'s encoders).
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Back),
            Some(PointerButton::Back)
        );
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Forward),
            Some(PointerButton::Forward)
        );
    }

    #[test]
    fn pointer_button_from_winit_ignores_only_other_rather_than_guessing() {
        // `Other(_)` carries a raw, driver-specific code with no
        // established mapping at all — it must convert to `None`, not be
        // guessed onto one of the five named buttons.
        assert_eq!(
            PointerButton::from_winit(winit::event::MouseButton::Other(7)),
            None
        );
    }

    // ── `App::on_pointer_moved` / `App::on_pointer_button` ───────────────
    //
    // `take_terminal_band_range_default_is_empty_and_reset_on_read` and its
    // siblings above already establish that a type relying entirely on a
    // default trait-method body compiles and behaves conservatively; these
    // two hooks' default bodies are the same "does nothing" shape (see the
    // trait doc), so no separate default-body test is added here — instead
    // these tests exercise the behavior specific to them via
    // `DummyApp`'s recording override.

    #[test]
    fn on_pointer_moved_is_recorded_independent_of_pointer_motion_needs_repaint() {
        // The two hooks are deliberately uncoupled axes: a suppressing
        // `pointer_motion_needs_repaint` answer must not prevent
        // `on_pointer_moved` from being invoked for the same event.
        let mut app = DummyApp {
            pointer_motion_needs_repaint: false,
            ..Default::default()
        };
        let window_id = WindowId(winit::window::WindowId::dummy());
        let pos = egui::Pos2::new(4.0, 4.0);

        assert!(!app.pointer_motion_needs_repaint(
            window_id,
            PointerMotionPositions {
                previous: None,
                current: pos
            }
        ));

        let event = PointerMotionEvent {
            pos,
            modifiers: egui::Modifiers::default(),
        };
        app.on_pointer_moved(window_id, event);

        assert_eq!(app.pointer_moved_calls, vec![event]);
    }

    #[test]
    fn on_pointer_button_records_the_event() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());
        let event = PointerButtonEvent {
            button: PointerButton::Left,
            action: PointerButtonAction::Pressed,
            modifiers: egui::Modifiers::default(),
        };

        app.on_pointer_button(window_id, event);

        assert_eq!(app.pointer_button_calls, vec![event]);
    }

    // ── `App::on_key_record` ─────────────────────────────────────────────

    #[test]
    fn an_app_claims_no_paste_key_by_default() {
        let app = DummyApp::default();
        let cmd = egui::Modifiers {
            mac_cmd: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(
            app.paste_key_use(
                WindowId(winit::window::WindowId::dummy()),
                egui::Key::V,
                cmd
            ),
            PasteKeyUse::Paste
        );
    }

    #[test]
    fn on_key_record_defaults_to_a_no_op() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());
        let record = KeyRecord {
            physical_key: winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::KeyA),
            location: winit::keyboard::KeyLocation::Standard,
            logical_key: winit::keyboard::Key::Character(winit::keyboard::SmolStr::new("a")),
            key_without_modifiers: winit::keyboard::Key::Character(winit::keyboard::SmolStr::new(
                "a",
            )),
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        };

        // An app that does not opt in is unaffected by the hook existing.
        app.on_key_record(window_id, record);
    }

    // ── `App::on_raw_key_event` ──────────────────────────────────────────

    #[test]
    fn on_raw_key_event_defaults_to_a_no_op() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());
        let record = KeyRecord {
            physical_key: winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::Numpad5),
            location: winit::keyboard::KeyLocation::Numpad,
            logical_key: winit::keyboard::Key::Character(winit::keyboard::SmolStr::new("5")),
            key_without_modifiers: winit::keyboard::Key::Character(winit::keyboard::SmolStr::new(
                "5",
            )),
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        };

        // An app that does not opt in is unaffected by the hook existing.
        app.on_raw_key_event(window_id, RawKeyEvent { record });
    }

    // ── `App::on_pointer_presence_lost` ──────────────────────────────────

    #[test]
    fn on_pointer_presence_lost_records_left_window() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());

        app.on_pointer_presence_lost(window_id, PointerPresenceLoss::LeftWindow);

        assert_eq!(
            app.pointer_presence_loss_calls,
            vec![PointerPresenceLoss::LeftWindow]
        );
    }

    #[test]
    fn on_pointer_presence_lost_records_focus_lost() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());

        app.on_pointer_presence_lost(window_id, PointerPresenceLoss::FocusLost);

        assert_eq!(
            app.pointer_presence_loss_calls,
            vec![PointerPresenceLoss::FocusLost]
        );
    }

    #[test]
    fn on_pointer_presence_lost_distinguishes_both_reasons_in_order() {
        let mut app = DummyApp::default();
        let window_id = WindowId(winit::window::WindowId::dummy());

        app.on_pointer_presence_lost(window_id, PointerPresenceLoss::LeftWindow);
        app.on_pointer_presence_lost(window_id, PointerPresenceLoss::FocusLost);

        assert_eq!(
            app.pointer_presence_loss_calls,
            vec![
                PointerPresenceLoss::LeftWindow,
                PointerPresenceLoss::FocusLost
            ]
        );
    }
}
