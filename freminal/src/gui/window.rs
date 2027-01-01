// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::{Arc, Mutex, OnceLock};

use egui;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::colors::BackgroundTransparency;
use freminal_common::config::{Config, ThemeMode};
use freminal_common::send_or_log;
use freminal_common::themes::SharedTheme;
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::{PointerButtonAction, RepaintProxy, WindowId};

use super::chrome_paint::size_readout::size_readout;
use super::effective_theme::EffectiveTheme;
use super::ligature_shaping::LigatureShaping;
use super::pane_ligatures::LigatureToggle;
use super::pane_preset::{PanePreset, ThemePush, previewing};
use super::panes::Pane;
use super::visual_preview::PreviewedTheme;
use super::{
    PaneBorderDrag,
    chrome_damage::{ChromeSnapshotStart, ChromeTabSnapshot, DismissiblePresence},
    published_frame_state::PublishedFrameState,
    renderer::{WindowGlTeardown, WindowPostRenderer, gl_facade::Gl},
    tabs::TabId,
    tabs::TabManager,
    terminal::FreminalTerminalWidget,
    terminal::key_identity::KeyIdentityTable,
    terminal::shift_override::{HeldPress, PressOrigin},
    viewport_effects::{PendingViewportEffects, ViewportFacts},
    window_lifecycle::WindowLifecycleRequests,
};

/// Window geometry a layout asks for, applied to a window that already
/// exists on its next frame.
///
/// Each field is independent; any may be `Some`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingGeometry {
    /// Inner size in logical pixels.
    pub(super) size: Option<[u32; 2]>,
    /// Outer position in logical pixels: absolute desktop coordinates, or
    /// relative to `monitor` when that is set. Typically ignored on Wayland.
    pub(super) position: Option<[i32; 2]>,
    /// The monitor to place the window on, as a 0-based index.
    pub(super) monitor: Option<u32>,
}

impl PendingGeometry {
    /// The geometry `window` asks for, or `None` when it asks for none.
    pub(super) const fn of_layout_window(
        window: &freminal_common::layout::ResolvedWindow,
    ) -> Option<Self> {
        if window.size.is_none() && window.position.is_none() && window.monitor.is_none() {
            return None;
        }
        Some(Self {
            size: window.size,
            position: window.position,
            monitor: window.monitor,
        })
    }
}

/// Transient state for the resize overlay: a passive,
/// window-centered HUD showing the terminal's new size while the user is
/// resizing the window or a split, fading out shortly after resizing stops.
#[derive(Debug, Clone, Copy)]
pub(super) struct ResizeOverlayState {
    /// The size to display, in character cells: (cols, rows).
    pub(super) size: (usize, usize),
    /// When the most recent resize event was observed. Drives the linger /
    /// fade-out timeout.
    pub(super) last_update: std::time::Instant,
}

/// How long the resize overlay lingers after the last genuine resize event
/// before disappearing entirely.
pub(super) const RESIZE_OVERLAY_LINGER: std::time::Duration = std::time::Duration::from_millis(900);

/// How long, at the tail end of [`RESIZE_OVERLAY_LINGER`], the overlay fades
/// out linearly.
pub(super) const RESIZE_OVERLAY_FADE: std::time::Duration = std::time::Duration::from_millis(250);

/// Alpha multiplier (1.0 = fully opaque, 0.0 = invisible) for the resize
/// overlay, given how long it has been since the last genuine resize event.
///
/// Fully opaque until the last `fade` window before `linger` elapses, then
/// fades linearly to 0, and is 0 at/after `linger`. Pure function so the
/// timing math is unit-testable without an egui frame.
pub(super) fn resize_overlay_alpha(
    elapsed: std::time::Duration,
    linger: std::time::Duration,
    fade: std::time::Duration,
) -> f32 {
    if elapsed >= linger {
        return 0.0;
    }
    let remaining = linger.saturating_sub(elapsed);
    if remaining >= fade || fade.is_zero() {
        1.0
    } else {
        (remaining.as_secs_f32() / fade.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// Whether the resize overlay is currently mid-fade (or past `linger`) at
/// `elapsed` since the last genuine resize event.
///
/// `false` only during the fully-opaque phase (`elapsed < linger - fade`),
/// where the overlay's painted pixels are not changing frame-to-frame, so a
/// caller may safely treat "no animation is in flight" as true for it —
/// this is the predicate `pointer_motion_needs_repaint` consults instead of
/// the old `resize_overlay.is_some()` presence test, which disabled
/// suppression for the overlay's ENTIRE 900ms life instead of just the
/// final 250ms fade.
///
/// **Returns `true` for `elapsed >= linger`, NOT `false`.** This is the
/// non-obvious part: the overlay is only ever cleared by a rendered frame
/// reaching the `clear_resize_overlay` call in
/// [`show_resize_overlay`] — nothing else clears it. If this
/// predicate went `false` again past `linger` (before that clearing frame
/// had actually run), a caller using it to gate "may I suppress waking this
/// window" would stop scheduling frames while the overlay was still
/// `Some`, and the HUD would be stranded on screen at whatever it was last
/// painted with — never reaching the frame that removes it. Treating "at or
/// past `linger`" as still-animating guarantees at least one more wake
/// reaches that clearing frame.
///
/// Pure function so the timing math is unit-testable without an egui frame,
/// mirroring [`resize_overlay_alpha`].
pub(super) fn resize_overlay_is_animating(
    elapsed: std::time::Duration,
    linger: std::time::Duration,
    fade: std::time::Duration,
) -> bool {
    elapsed >= linger.saturating_sub(fade)
}

/// The repaint delay the resize-overlay HUD should request at `elapsed`
/// since the last genuine resize event.
///
/// While still fully opaque (`elapsed < linger - fade`), the overlay's
/// pixels are not changing, so requesting an unconditional 16ms cadence
/// every frame it is alive is wasted work — a wake timed to land exactly at
/// fade-start is sufficient (and gives an equally smooth start to the fade
/// once it begins). Once fading — or at/past `linger`, mirroring
/// [`resize_overlay_is_animating`]'s boundary and its "still needs a wake"
/// reasoning — request the fast 16ms cadence so the fade (or the final
/// frame that clears the overlay) proceeds smoothly.
///
/// **MUST stay consistent with [`resize_overlay_is_animating`]'s boundary.**
/// The two are read together at two different call sites (this decides what
/// the HUD itself asks for; that decides whether pointer-motion suppression
/// may engage) — if they disagree, the HUD either janks (suppression
/// engages while this still asks for 16ms, evidence of "still animating"
/// otherwise ignored) or never sleeps (this keeps asking for 16ms while
/// suppression has already been judged safe to allow).
///
/// Pure function so the schedule is unit-testable without an egui frame.
pub(super) fn resize_overlay_repaint_delay(
    elapsed: std::time::Duration,
    linger: std::time::Duration,
    fade: std::time::Duration,
) -> std::time::Duration {
    let fade_start = linger.saturating_sub(fade);
    if elapsed < fade_start {
        fade_start.saturating_sub(elapsed)
    } else {
        std::time::Duration::from_millis(16)
    }
}

/// Draw the resize overlay in the middle of `area` as it is at `now`, or clear
/// it once its linger window has passed.
///
/// It is a passive "cols × rows" readout drawn on the plain painter: no input,
/// so no `ui_overlay_open` registration is needed.
///
/// Returns how soon it needs another frame, so that it keeps animating and
/// times out without further input; `None` when no overlay is left. The caller
/// must fold that into the frame's shortest repaint delay rather than call
/// `ctx.request_repaint_after()`: a direct call would be invisible to
/// `effective_repaint_delay`'s suppressed-pointer substitution and would be
/// silently downgraded to the fallback interval while the mouse is moving over
/// terminal content.
///
/// The delay is only what is needed (see [`resize_overlay_repaint_delay`]): an
/// unconditional 16ms would keep the window at 60fps regardless of what the
/// pointer-motion suppression allowed.
///
/// No test runs the frame that calls this, so two lints guard the call, and
/// neither looks at its arguments. `must_use` notices a dropped delay. The
/// unused-code lint notices a lost call, but only while it is the single one
/// outside tests. Before adding a second, cover both call sites with tests:
/// with two, either could be deleted and nothing would fail.
#[must_use = "fold this into the frame's shortest repaint delay, or the overlay stays on screen"]
pub(super) fn show_resize_overlay(
    ui: &egui::Ui,
    published: &mut PublishedFrameState,
    area: egui::Rect,
    now: std::time::Instant,
) -> Option<std::time::Duration> {
    let overlay = published.resize_overlay()?;
    let elapsed = now.saturating_duration_since(overlay.last_update);
    if elapsed >= RESIZE_OVERLAY_LINGER {
        published.clear_resize_overlay();
        return None;
    }
    let alpha = resize_overlay_alpha(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
    size_readout(ui, area, overlay.size, alpha);
    Some(resize_overlay_repaint_delay(
        elapsed,
        RESIZE_OVERLAY_LINGER,
        RESIZE_OVERLAY_FADE,
    ))
}

/// Whether an observed char-grid size change is a GENUINE OS-window resize,
/// rather than one a pane close or a zoom causes: a close resets
/// `last_sent_size` to `(0, 0)` to force a resend, and a zoom changes the grid
/// of the panes it shows. New windows, tabs and splits do not reset it: a pane
/// starts with the grid it was spawned at recorded as sent.
///
/// `window_resized` must be true only for a real resize between two KNOWN
/// window sizes (see `window_genuinely_resized` at the call site) — NOT for
/// the first `None -> Some` geometry observation of a freshly created window,
/// which would otherwise flash the overlay on launch / new-window spawn.
///
/// Split-border drags are deliberately excluded: the overlay reports the
/// whole-window `cols × rows`, which does not change when an internal border
/// moves, so showing a frozen number during a split drag would be
/// uninformative.
pub(super) const fn resize_is_genuine(size_changed: bool, window_resized: bool) -> bool {
    size_changed && window_resized
}

/// Convert a `freminal_windowing::PointerButton` (all five standard
/// pointer buttons) to the `egui::PointerButton` the mouse encoders in
/// `gui::mouse` — and [`PerWindowState::held_pointer_button`] — use.
///
/// Total (not `Option`-returning): every `freminal_windowing::PointerButton`
/// variant has a mapping here, unlike the winit-to-windowing conversion
/// (`freminal_windowing::PointerButton::from_winit`), which is the one that
/// ignores `Other(_)`. `Back`/`Forward` map to `Extra1`/`Extra2` — this is
/// NOT a claim that either has a native/established PTY mouse-report code;
/// `gui::mouse`'s encoders treat any `egui::PointerButton` other than
/// `Primary`/`Secondary`/`Middle` as an unsupported-button fallback
/// (currently: encode as if `Primary`, with a logged error). Mapping them
/// here — rather than dropping them at this boundary — only PRESERVES that
/// existing fallback behavior for a physically-held Back/Forward button
/// under `?1002`, matching what the frame-time path already does
/// with winit's `Back`/`Forward` (via egui's own identical `Extra1`/`Extra2`
/// mapping).
pub(super) const fn egui_button_from_windowing(
    button: freminal_windowing::PointerButton,
) -> egui::PointerButton {
    match button {
        freminal_windowing::PointerButton::Left => egui::PointerButton::Primary,
        freminal_windowing::PointerButton::Right => egui::PointerButton::Secondary,
        freminal_windowing::PointerButton::Middle => egui::PointerButton::Middle,
        freminal_windowing::PointerButton::Back => egui::PointerButton::Extra1,
        freminal_windowing::PointerButton::Forward => egui::PointerButton::Extra2,
    }
}

/// The decision behind
/// [`PerWindowState::held_pointer_button`]'s update on every observed
/// `App::on_pointer_button` event.
///
/// Two corrections over the original "just overwrite on press, clear on
/// release" shape:
///
/// - **The Shift+secondary-button context-menu escape hatch is
///   preserved.** `write_input_to_terminal`'s frame-time `shift_right_click`
///   term already treats a Shift-held secondary-button press as "open the
///   context menu, do not forward to the PTY" rather than an ordinary
///   button press. A press matching that same shape must not arm the
///   held-button state either — the frame that eventually runs and
///   publishes `PanePointerReportInputs::context_menu = true` has not run
///   yet at the instant this hook fires, so an unguarded arm would let a
///   `CursorMoved` land in that gap and emit a genuine `?1002` PTY motion
///   report for a press the user meant only to open a menu.
/// - **A release can only clear the button it actually matches.** Because
///   the escape hatch above declines to arm on a Shift+secondary press,
///   `current` may legitimately be a DIFFERENT button (or `None`) when
///   that press's matching release arrives — releasing a button that was
///   never armed must not blank out an unrelated button that IS
///   genuinely held (e.g. the user is chording left+shift-right).
///
/// `origin` is what was under the pointer at this event (chrome or the
/// terminal), classified by the caller (this function does not know where the
/// pointer is). It is recorded on a press that arms the state and ignored on a release, so a press keeps
/// the origin it began with until its matching release (or a loss of pointer
/// presence) ends it.
///
/// Pure, so directly unit-testable without any GUI/window construction.
/// `button` is the raw `freminal_windowing::PointerButton` from the
/// observed event; this converts it via
/// [`egui_button_from_windowing`] before deciding.
pub(super) fn next_held_pointer_button(
    current: Option<HeldPress>,
    button: freminal_windowing::PointerButton,
    action: PointerButtonAction,
    modifiers: egui::Modifiers,
    origin: PressOrigin,
) -> Option<HeldPress> {
    let button = egui_button_from_windowing(button);
    match action {
        PointerButtonAction::Pressed => {
            let is_shift_secondary_escape_hatch =
                matches!(button, egui::PointerButton::Secondary) && modifiers.shift;
            if is_shift_secondary_escape_hatch {
                current
            } else {
                Some(HeldPress::at_press(button, modifiers, origin))
            }
        }
        PointerButtonAction::Released => {
            if matches!(current, Some(held) if held.button == button) {
                None
            } else {
                current
            }
        }
    }
}

/// Per-window state for a single OS window.
///
/// Each window (whether it was the first or spawned later via `Ctrl+Shift+N`)
/// owns one of these. All windows are peers — there is no root/secondary
/// distinction. Shared state (config, args, binding map, settings modal)
/// lives on [`super::FreminalGui`].
// Each bool is an independent, short-lived per-frame UI intent flag
// (pending close-pane / new-window / force-close, etc.) drained at the end of
// the frame. They are unrelated and combining them into a state machine would
// couple distinct intents and obscure meaning -- same rationale as the
// `FreminalGui` aggregator's allow.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct PerWindowState {
    /// All open terminal tabs for this window.
    pub(super) tabs: TabManager,

    /// Terminal widget: owns font manager, shaping cache, glyph atlas metadata.
    /// Created lazily on the first frame when the egui context is available.
    pub(super) terminal_widget: FreminalTerminalWidget,

    /// Last title string sent to the OS window via `ViewportCommand::Title`.
    pub(super) last_window_title: String,

    /// Cached OS colour-scheme preference for this window (what
    /// `[theme] mode = "auto"` follows).
    pub(super) os_color_scheme: ColorScheme,

    /// Cached egui style inputs — prevents redundant `global_style_mut` calls.
    ///
    /// Key tuple: `(SharedTheme, background_opacity, GuiTheme)`.  A
    /// change in any element invalidates the cache and forces a full
    /// `build_visuals` rebuild.  `GuiTheme` is compared by value (it is
    /// `PartialEq` but not `Eq` because of its `f32` fields), so the comparison
    /// is done manually in `app_impl::update`.
    pub(super) style_cache: Option<(SharedTheme, f32, freminal_common::gui_theme::GuiTheme)>,

    /// The user font the last frame drew its chrome with. Holding it keeps its
    /// address from being reused, so a different address is a different font.
    pub(super) chrome_user_font: Option<std::sync::Arc<egui::FontData>>,

    /// Set to `true` by the `ClosePane` key action dispatch; consumed at the
    /// end of the frame.
    pub(super) pending_close_pane: bool,

    /// Pending directional focus change; consumed at the end of the frame.
    pub(super) pending_focus_direction: Option<freminal_common::keybindings::KeyAction>,

    /// Active pane border drag state (mouse drag-to-resize).
    pub(super) border_drag: Option<PaneBorderDrag>,

    /// The physical pointer button currently held, observed synchronously
    /// via `App::on_pointer_button`. `None` when no button
    /// is held. Feeds `?1002`/`?1003` mouse-tracking motion reports
    /// (`terminal::pty_mouse_report::maybe_send_immediate_motion_report`);
    /// button press/release PTY report emission itself stays in the
    /// frame-time `Event::PointerButton` path, unaffected by this field.
    ///
    /// Window-owned, NOT pane-owned. A press and its matching release are
    /// two physically-linked events on the SAME OS pointer device,
    /// independent of which pane is active when either happens. An
    /// earlier design stored this per-pane, on
    /// `ViewState::immediate_mouse_report` — that could leave a pane
    /// "permanently held" whenever a press on pane A was followed by a
    /// click, focus change, or tab switch to pane B before the matching
    /// release arrived, because the release then updated pane B's state
    /// instead of pane A's. Window ownership makes that sequence
    /// impossible: there is exactly one held-button slot per window,
    /// updated by [`next_held_pointer_button`] regardless of which pane is
    /// active at either the press or the release. Per-pane state
    /// (`ViewState::immediate_mouse_report`) still owns the LAST-REPORTED
    /// POSITION, since each pane's PTY stream needs its own independent
    /// report history — only the physical held-button identity moved here.
    ///
    /// It also records whether Shift was down when the press began
    /// ([`HeldPress`]). The out-of-frame motion path uses that, not the Shift
    /// state of the moment, to tell a press the Shift override will take from
    /// an ordinary drag that Shift joined later. And it records whether the
    /// press began over window chrome: a press that begins on a tab label or
    /// the menu bar is the chrome's gesture, so its motion is not reported to
    /// the application even once the pointer crosses into the terminal.
    ///
    /// Which pane's program saw the press is not recorded here: each pane's
    /// `ViewState::reported_presses` says whether it reported the press, and
    /// the motion path reports a drag only to the pane that did.
    pub(super) held_pointer_button: Option<HeldPress>,

    /// The last pointer position `App::on_pointer_moved` observed, in egui
    /// logical points, or `None` when the pointer has not moved in this window
    /// since it was created or since it last left (or the window lost focus).
    ///
    /// Out-of-frame and window-owned like [`Self::held_pointer_button`]. It
    /// exists so a press (`App::on_pointer_button`, which carries no position)
    /// can be classified as over chrome or over the terminal at the moment it
    /// happens, rather than by a frame that has not yet run. A press with no
    /// known position is treated as a terminal press.
    ///
    /// Cleared on both pointer-presence-loss reasons (the pointer left the
    /// window, and the window lost focus), whereas the windowing layer's own
    /// pointer history is cleared only when the cursor leaves. After a focus
    /// loss with no motion since, the windowing layer's chrome-drag latch can
    /// therefore still know a position (and classify by it) where
    /// [`PressOrigin`] knows none and calls the press a terminal press. That
    /// is harmless: an unknown position counts as the terminal, which is the
    /// ordinary handling.
    pub(super) last_pointer_pos: Option<egui::Pos2>,

    /// The pane under the pointer and where in it, kept by
    /// `App::on_pointer_moved` so a pane the pointer leaves (to another pane,
    /// to chrome, or out of the window) can be told, as the mouse-leave
    /// report of kitty's misc protocol requires. Window-owned: a pane change
    /// is a fact about the one pointer, seen by no single pane.
    pub(super) pointer_hover: super::panes::pointer_hover::PointerHover,

    /// Whether the pointer was over chrome when the last frame's damage was
    /// decided, so the frame that takes it off the chrome presents the
    /// cleared hover.
    pub(super) pointer_chrome: super::chrome_damage::PointerChrome,

    /// Published frame state: cached rects, staged chrome signals, and the
    /// resize-overlay HUD — everything written once per completing
    /// `App::update` and read only from `is_chrome_interactive_at` /
    /// `pointer_motion_needs_repaint`, outside any frame. See
    /// [`PublishedFrameState`] for the full publish/read discipline this
    /// replaces (formerly seven separate fields: `cached_central_rect`,
    /// `cached_gutter_inset_logical`, `chrome_head_rects`,
    /// `chrome_border_rects`, `chrome_toast_rects`,
    /// `pending_chrome_signals`, `resize_overlay`). `cached_gutter_inset_logical`
    /// no longer exists — gutter
    /// hit-testing now classifies against the exact per-pane `terminal_rect`
    /// (`PublishedFrameState::pane_pointer_report_inputs`,
    /// `pointer_motion::classify_pointer_position`) rather than an
    /// upper-bound inset approximation, so no replacement field exists.
    pub(super) published: PublishedFrameState,

    /// Last modified time of the shader file, used for hot-reload detection.
    /// `None` when no shader is configured or hot-reload is disabled.
    pub(super) shader_last_mtime: Option<std::time::SystemTime>,

    /// Per-window post-processing renderer (FBO + custom shader).
    ///
    /// Each window owns its own `WindowPostRenderer` so that pane
    /// `PaintCallback`s write into this window's FBO — not another window's.
    ///
    /// The `Arc<Mutex<…>>` wrapper is for GUI-thread interior mutability
    /// inside `PaintCallback` captures, not cross-thread synchronisation —
    /// this is only accessed on the GUI thread. See [`RenderState`]
    /// (in `gui::terminal::widget`) for the full rationale.
    pub(super) window_post: Arc<Mutex<WindowPostRenderer>>,

    /// Per-window GL renderer state for the toast overlay.
    /// `Arc<Mutex<…>>` is GUI-thread interior mutability for the
    /// `Send + Sync + 'static` `PaintCallback` capture (mirrors `window_post`),
    /// not cross-thread sync.
    pub(super) toast_render_state:
        std::sync::Arc<std::sync::Mutex<crate::gui::renderer::ToastRenderState>>,

    /// Shared repaint handle for this window's PTY threads.
    ///
    /// Each window gets its own `Arc<OnceLock<(RepaintProxy, WindowId)>>`
    /// so PTY threads repaint the correct window.
    pub(super) repaint_handle: Arc<OnceLock<(RepaintProxy, WindowId)>>,

    /// Window-lifecycle requests (new window / quit all), raised by the
    /// `NewWindow` / `QuitAll` key actions or the equivalent menu items.
    ///
    /// Drained via [`WindowLifecycleRequests::take`] at the very end of
    /// `update()` in `app_impl.rs` — immediately before `win` is reinserted
    /// into `self.windows`, where `WindowHandle` and (for `QuitAll`)
    /// `self.windows` (every other open window) are both available. That
    /// placement is load-bearing, and specifically NOT near the top of
    /// `update()` where an earlier version of this drain used to sit: both
    /// writers (the menu render and the deferred key-action dispatch) run
    /// earlier in the same `update()` pass, so the drain must be downstream
    /// of both or a request set this frame is missed. See
    /// [`WindowLifecycleRequests`]'s module doc for the full history.
    pub(super) lifecycle_requests: WindowLifecycleRequests,

    /// If set, send resize + reposition viewport commands on the next frame.
    ///
    /// Populated by the layout engine when applying a layout to an existing
    /// window.  Consumed in `update()` via `ctx.send_viewport_cmd`.
    /// Each component is independent — either or both may be `Some`.
    pub(super) pending_geometry: Option<PendingGeometry>,

    /// Last known inner size (width, height) in logical pixels, as the
    /// windowing layer reports it.
    ///
    /// Updated every frame from `WindowHandle::window_geometry`.  Used by
    /// `save_layout` to persist window geometry without needing `ctx`.
    pub(super) last_known_size: Option<[u32; 2]>,

    /// Last known outer position in logical pixels, as the windowing layer
    /// reports it.
    ///
    /// Updated every frame from `WindowHandle::window_geometry` when
    /// available.  `None` on Wayland (position is not reported) or before the first frame.
    pub(super) last_known_position: Option<[i32; 2]>,

    /// Tab currently being renamed via an inline text editor.
    ///
    /// Set by `KeyAction::RenameTab` (renames the active tab) or a
    /// double-click on a tab label.  While `Some`, the tab bar renders
    /// a `TextEdit` widget in place of the label for this tab.
    ///
    /// Cleared when the user commits (Enter) or cancels (Escape) the
    /// rename, when the target tab is closed, when the tab bar does not
    /// draw the target tab (it moved into the overflow menu), or when the
    /// tab bar is not drawn at all (a single tab with `show_single_tab` off).
    /// The editor exists only in the bar, so a rename the bar cannot show
    /// is cancelled rather than left holding keyboard input.
    pub(super) renaming_tab: Option<TabId>,

    /// Scratch buffer for the in-progress rename.
    ///
    /// Initialised from the target tab's current display name when
    /// `renaming_tab` is set, mutated by the `TextEdit`, and consumed on
    /// commit.  Cleared when rename ends.
    pub(super) rename_buffer: String,

    /// The tab group editor, while it is open. Closed when its group goes, when
    /// its chip is not drawn, or when the tab bar is not drawn.
    pub(super) group_editor: Option<super::group_editor::GroupEditor>,

    /// The tab currently being dragged along the tab bar, if any.
    ///
    /// Set when a mouse drag starts on a tab label, with the strip's run and
    /// slot geometry frozen at that moment so the slots do not move under the
    /// pointer. Cleared when the drag ends: a release drops the tab into the
    /// gap (one `TabBarAction::Reorder` when the gap is not where the tab
    /// started), and Escape or a strip that no longer matches the frozen one
    /// cancels it.
    pub(super) dragging_tab: Option<super::tab_drag::TabDrag>,

    /// Whether a drag of a tab was cancelled with the primary button still
    /// down. The tab bar keeps reporting a drag, so the terminal stays out of
    /// the rest of the press, until the button comes up.
    pub(super) cancelled_press: super::tab_drag::CancelledPress,

    /// Index of the first tab the tab strip showed on the last frame that was
    /// not mid-drag.
    ///
    /// When the tabs overflow, the strip shows a run of them. The layout takes
    /// this as the run's previous start and keeps it while the run still
    /// holds the active tab, so choosing another shown tab does not move the
    /// strip under the pointer. Frozen during a drag, like the run the drag
    /// began with.
    pub(super) tab_strip_start: usize,

    /// The lists a grouped tab strip is built in, reused across frames so that
    /// the strip allocates nothing once they have grown. Empty while the
    /// window has no groups.
    pub(super) tab_strip_buffers: super::tab_strip_entries::StripBuffers,
    /// The lists the group line is built in, kept from frame to frame.
    pub(super) group_line_buffers: super::tab_geometry::GroupLineBuffers,

    /// `KeyAction`s triggered from menu items (Edit, Help, etc.) that must
    /// run against the active pane's `ViewState` + PTY `input_tx`.
    ///
    /// The menu bar pushes here instead of dispatching while it draws.
    /// Drained each frame by `FreminalGui::dispatch_menu_action`, after the
    /// chrome dialogs are drawn and before the pane loop.
    pub(super) pending_menu_actions: Vec<freminal_common::keybindings::KeyAction>,

    /// The panes where Reset Terminal was refused because their program had
    /// exited, in the order the refusals happened.
    ///
    /// Recorded by the code that knows which pane it was (the pane loop for
    /// the bound key, the menu dispatch for the Edit menu entry), so the
    /// toast that says so is anchored to that pane whatever is active by the
    /// time it is raised. Drained once per frame by
    /// `FreminalGui::raise_held_pane_reset_toasts`, which never sends anything.
    pub(super) refused_resets: Vec<super::panes::PaneId>,

    /// The layout picker for this window.
    ///
    /// Opened by `KeyAction::LoadLayout`, rendered every frame while open as a
    /// floating overlay (so it works with the menu bar hidden), and resolved
    /// when the user loads a layout or dismisses it. A chosen layout replaces
    /// this window's tabs.
    pub(super) layout_picker: super::layout_picker::LayoutPicker,

    /// The preset list of this window.
    ///
    /// Opened by `KeyAction::NewTabWithPreset` or `KeyAction::SwitchPreset`
    /// and rendered every frame while open as a floating overlay. A chosen
    /// preset opens a tab in this window, or goes to the pane that had focus
    /// when the list opened.
    pub(super) preset_picker: super::preset_picker::PresetPicker,

    /// The command palette of this window.
    ///
    /// Opened by `KeyAction::OpenCommandPalette` and rendered every frame
    /// while open. A chosen action is queued with the menu actions.
    pub(super) command_palette: super::command_palette::CommandPalette,

    /// The clipboard reads this window asked the windowing layer for and has
    /// not been answered: OSC 52 queries, and pastes requested through the
    /// binding map (`KeyAction::Paste` / `PasteUnsafe`, the Edit menu) with the
    /// guard mode each was requested under.
    pub(super) clipboard_reads: super::clipboard_reads::ClipboardReads,

    /// The consent prompts for this window, one shown at a time, first in
    /// first out.
    ///
    /// Holds the broadcast prompt (opened by the `ToggleBroadcastInput`
    /// dispatch when `[tabs] confirm_broadcast` is set and broadcast is being
    /// turned on), the close prompt (opened by the guarded pane, tab and
    /// window closes), and the paste prompt (opened by `guarded_paste_text`
    /// when the paste guard flags a payload).
    pub(super) consent: super::consent::ConsentQueue,

    /// Set by the `ForceClose` key action; consumed in `update()` where the
    /// consent prompts are resolved.  Resolves the shown close prompt as
    /// "Force Close" without the user reaching for the mouse or Ctrl+Enter.
    pub(super) pending_force_close: bool,

    /// Raw key events for the egui-blocked key set (keypad operators/directional, media, print/pause/menu keys), queued
    /// by `App::on_raw_key_event` at winit-event time.
    ///
    /// Encoding cannot happen inside `on_raw_key_event` itself — that
    /// callback fires outside the render/`update()` path, where the active
    /// pane and its snapshot are not in scope. Instead, events are pushed here
    /// and drained once per frame on the render path — mirroring the
    /// `pending_menu_actions` / `pending_close_pane` deferred-queue precedent
    /// on this struct. Each event carries its own key record, so the per-side
    /// modifier state it is encoded under is the one the event arrived with.
    pub(super) pending_raw_keys: Vec<freminal_windowing::RawKeyEvent>,

    /// Key records queued by `App::on_key_record`, one per keyboard event
    /// forwarded to egui-winit, in order.
    ///
    /// The windowing layer delivers them immediately before the `update` pass
    /// whose events they index, so the queue is taken once at the top of that
    /// pass (see `KeyIdentityTable::resolve_pass`) and is empty again for any
    /// later pass of the same frame. It therefore cannot grow while a
    /// window's frames are not running: the windowing layer drops records
    /// whose events were never taken.
    pub(super) pending_key_records: Vec<freminal_windowing::KeyRecord>,

    /// The window's per-side modifier state as of the last resolved `update`
    /// pass, advanced from every key record whether or not the frame's input
    /// path ran for any pane. It is the single source of "is Super held":
    /// panes read it through the pass's `KeyIdentityTable`.
    pub(super) key_side_modifiers: freminal_windowing::SideModifiers,

    /// Frame-damage report for the most recent `update()` of this window,
    /// drained by `App::take_frame_damage`.
    ///
    /// Set at the end of each `update()` to one of three variants (see
    /// [`FrameDamage`]'s own doc for the full contract):
    /// [`FrameDamage::Full`] -- the conservative default, and what every
    /// window starts at before its first render -- clears, redraws, and
    /// presents the whole surface; [`FrameDamage::Partial`] with one or
    /// more bounded damage rects (cursor-only fast-path frames, and
    /// bounded pane rebuilds) when every rendered pane's damage
    /// is positively proven to fit inside those rects and nothing else in
    /// the window changed; and [`FrameDamage::None`] when
    /// every rendered pane proved it changed NOTHING at all -- not even a
    /// bounded rect -- so the windowing layer skips the clear, every GL
    /// primitive paint, `pre_present_notify`, and the buffer swap
    /// entirely. Any doubt at all falls back to `Full`, which is always
    /// correct.
    ///
    /// [`FrameDamage`]: freminal_windowing::FrameDamage
    /// [`FrameDamage::Partial`]: freminal_windowing::FrameDamage::Partial
    /// [`FrameDamage::Full`]: freminal_windowing::FrameDamage::Full
    /// [`FrameDamage::None`]: freminal_windowing::FrameDamage::None
    pub(super) pending_frame_damage: freminal_windowing::FrameDamage,

    /// Shape-index range for the "terminal band" (the pre-clear FBO
    /// callback, the per-pane render loop, the post-shader composite
    /// callback, pane border lines, and the broadcast label) within this
    /// frame's `full_output.shapes`, drained by
    /// `App::take_terminal_band_range` (a range rather than cloned
    /// shapes).
    ///
    /// Set at the end of each `update()` to `band_shape_start..band_shape_end`
    /// — the range appended to `LayerId::background()`'s `PaintList` since
    /// `band_shape_start` was captured — see the extraction comment at the
    /// `band_shape_end` binding in `update()`. The band paints
    /// into the SAME background layer chrome uses (not a dedicated layer:
    /// routing it into a second `Order::Background` layer trips egui's
    /// cross-layer hit-test "hidden" rule and suppresses band widget
    /// interaction — see the capture-point comments in `update()`). Since
    /// the background layer drains first into `FullOutput.shapes`, this
    /// range is valid as-is against `full_output.shapes` in `run_frame`.
    /// Defaults to `0..0` before the first frame.
    pub(super) pending_terminal_band_range: std::ops::Range<usize>,

    /// The `(active tab, active pane)` shown on the previous frame.
    ///
    /// Compared each frame to detect when the active pane changes — whether by
    /// a pane switch within a tab or by a tab switch (which changes the active
    /// pane too). On a change, the newly-active pane's cursor blink phase is
    /// re-anchored so its cursor appears immediately rather than inheriting the
    /// global blink cycle's current half. `None` before the first frame.
    pub(super) previous_active_pane_key: Option<(TabId, crate::gui::panes::PaneId)>,

    /// The `(active tab, active pane)` the previous frame left active, after
    /// every change that frame made itself. A difference from it when the next
    /// frame decides about hovering was made between the two, or by that frame
    /// before the decision. `None` before the first frame.
    ///
    /// Not [`Self::previous_active_pane_key`], which is sampled while a frame
    /// is under way, and so also differs on the frame after one that moved
    /// focus by hovering or by a key.
    pub(super) active_pane_at_frame_end: Option<(TabId, crate::gui::panes::PaneId)>,

    /// Authoritative published present region for this window (it replaced
    /// a boolean `present_is_partial` flag).
    ///
    /// The windowing layer stores into this each frame, **before** the pane
    /// paint callbacks run: [`freminal_windowing::PresentRegion::Region`]
    /// when it skipped the full clear and is presenting only that region,
    /// or [`freminal_windowing::PresentRegion::Full`] for a normal full
    /// clear and present. The callbacks read it (a clone is captured into
    /// each) and scissor to exactly what it says, rather than to a
    /// narrower rect they compute themselves, so a pane's redraw can never
    /// disagree with what the windowing layer actually redrew (see
    /// [`freminal_windowing::PresentRegion`]'s doc for why a bare bool plus
    /// the app's own rect was unsound). Shared via `Arc<Mutex<_>>` because
    /// the pane `PaintCallback` closures require `Send + Sync + 'static`
    /// captures; only ever touched on the GUI thread, so an uncontended
    /// lock suffices.
    pub(super) present_region: std::sync::Arc<std::sync::Mutex<freminal_windowing::PresentRegion>>,

    /// Chrome-damage decision for the most recent `update()` of this window,
    /// drained by `App::take_chrome_damage`.
    ///
    /// Set at the end of each `update()` from [`super::chrome_damage::decide_chrome_damage`].
    /// Defaults to [`freminal_windowing::ChromeDamage::Changed`] — the
    /// conservative, always-correct behavior for a window that has not yet
    /// rendered, or any frame whose computation is skipped by an early
    /// return (mirrors `pending_frame_damage`'s same risk/precedent).
    pub(super) pending_chrome_damage: freminal_windowing::ChromeDamage,

    /// Self-dismissal settle rule: `true` when a dismissible
    /// element (toast, About, Welcome, paste/broadcast/close-guard dialogs,
    /// save-layout prompt) transitioned presence on the PREVIOUS frame, which
    /// forces THIS frame `ChromeDamage::Changed` too (the "settle frame").
    /// Reassigned every frame to that frame's own transition result — see
    /// `chrome_damage::decide_chrome_damage`'s doc for why this needs no
    /// separate reset step. `false` before the first frame.
    pub(super) chrome_settle_pending: bool,

    /// Presence of every dismissible chrome element, sampled once at the end
    /// of the previous frame (after all `.show()` calls that frame,
    /// including the toast stack's).
    ///
    /// Compared against this frame's own after-`.show()` sample to catch a
    /// transition NOT caused by that element's own self-dismissal (e.g. a
    /// menu action closing a dialog) — the cross-frame half of the
    /// settle rule. The intra-frame (before-vs-after within a single frame)
    /// half, which is what catches the toast self-dismissal hazard,
    /// uses a frame-local `before`/`after` pair
    /// instead and does not need to be stored here. Defaults to
    /// all-`false` (nothing dismissible present before the first frame).
    pub(super) prev_dismissible_presence: DismissiblePresence,

    /// Previous frame's tab/pane snapshot for the tab-set / tab-title /
    /// pane-layout / broadcast-state change-detection rows. See
    /// [`super::chrome_damage::ChromeTabSnapshot`] and
    /// [`super::chrome_damage::diff_tab_snapshots`]. Defaults to empty,
    /// which naturally reports every row as "changed" on the first
    /// comparison — harmless, since the first few frames are also covered
    /// by the warm-up counter below.
    pub(super) prev_chrome_tab_snapshot: ChromeTabSnapshot,

    /// The snapshot from the frame before [`Self::prev_chrome_tab_snapshot`],
    /// kept only for its buffers.
    ///
    /// Each frame builds a new snapshot to diff against the previous one, so
    /// two snapshots are alive at once. Rather than allocating the tab-bar
    /// sample, pane ids and layout rects anew every frame, the frame takes
    /// this one ([`Self::take_chrome_snapshot_buffers`]), refills it in place,
    /// and when the frame ends the retired previous snapshot becomes the next
    /// spare ([`Self::commit_chrome_snapshot`]). Its *contents* are stale and
    /// are never read; a frame that is abandoned before committing simply
    /// leaves it empty, and the next frame allocates once.
    pub(super) chrome_snapshot_spare: ChromeTabSnapshot,

    /// Previous frame's `window_focused` value ("Window focus
    /// change" row). Compared each frame to the freshly-read value to
    /// detect focus in/out. `false` before the first frame.
    pub(super) prev_window_focused: bool,

    /// The focus the attention commands last saw, whichever pass saw it. It
    /// is separate from [`Self::prev_window_focused`], which only the frame
    /// updates, so a focus change seen by a frameless pass is not lost to
    /// the next frame.
    pub(super) attention_focus: super::frame_drain::AttentionFocusTracker,

    /// Frames rendered since this window was created, saturating at
    /// [`super::chrome_damage::WARMUP_FRAMES`]. While
    /// below that count, `ChromeSignals::warming_up` is `true`,
    /// unconditionally forcing `ChromeDamage::Changed`.
    pub(super) chrome_frames_rendered: u32,

    /// The delay `update()` itself requested via `ctx.request_repaint_after`
    /// on the most recent frame, drained by
    /// `App::take_terminal_requested_delay`.
    ///
    /// Set at the end of each `update()` from `shortest_repaint_delay` (the
    /// shortest interval any rendered pane needed — cursor blink, content
    /// update, or shader animation). Consumed by
    /// `event_loop::effective_repaint_delay`'s suppressed-pointer-motion
    /// substitution: when the only thing that happened since the
    /// previous frame was pointer motion the app classified as needing no
    /// frame, this value stands in for egui's own (zero) requested delay so
    /// the window does not busy-loop. Defaults to `None`.
    pub(super) pending_terminal_requested_delay: Option<std::time::Duration>,

    /// Whether this frame changed state after the region showing it was
    /// drawn, so the next frame must run. Set by every post-draw step of
    /// `update()` and delivered as one repaint request at its end; see
    /// [`super::follow_up_frame`].
    pub(super) follow_up: super::follow_up_frame::FollowUpFrame,

    /// Per-frame render attribution counters (diagnostic), flushed to a
    /// `debug` log line every [`FrameStats::FLUSH_EVERY`] drawn frames. Lets
    /// a CPU investigation see, without a profiler, how many frames are
    /// actually drawn and how they split across the partial-present per-frame damage
    /// classes (a genuinely-unchanged redraw costs no CPU rebuild; a `Full`
    /// frame rebuilds the visible vertex data).
    pub(super) frame_stats: FrameStats,

    /// Sizing of the panes in hidden tabs: keeps them at the size they would
    /// have if shown, so the first switch to a tab shows no reflow. See
    /// [`super::hidden_sizing`].
    pub(super) hidden_sizing: super::hidden_sizing::HiddenSizing,

    /// The pane title bars this window drew, and where they changed this
    /// frame. See [`super::pane_title_bar`].
    pub(super) pane_title_bars: super::pane_title_bar::PaneTitleBars,

    /// The colour painted around each pane's text, and where it changed this
    /// frame. See [`super::pane_surround`].
    pub(super) pane_surrounds: super::pane_surround::PaneSurrounds,

    /// What the window-command drain read from egui in this window's last
    /// frame; `None` before the first frame.
    ///
    /// Written by every frame's drain and read by the drain that runs while
    /// the window receives no frames, which answers a query from the last
    /// known viewport. See [`super::viewport_effects`].
    pub(super) last_viewport_facts: Option<ViewportFacts>,

    /// Egui side effects of window commands drained while the window received
    /// no frame, in arrival order, bounded. The next frame applies them before
    /// its own drain's effects. See [`super::viewport_effects`].
    pub(super) pending_viewport_effects: PendingViewportEffects,
}

/// Which panes a newly committed theme is sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeResend {
    /// Every pane: what a pane shows may differ from what it had.
    EveryPane,
    /// Only the panes whose own palette changed, which a preset's theme can do
    /// where the window's does not.
    ChangedPanes,
}

/// The event that gives `pane` the palette `push` means for it, or `None`
/// when the pane keeps the one it has.
///
/// Every theme sent to a running pane is built by this one helper, so the
/// preset rules are applied in one place. A new sender must call it too.
fn theme_event(pane: &Pane, push: &ThemePush) -> Option<InputEvent> {
    pane.preset
        .pushed_palette(push)
        .map(InputEvent::ThemeChange)
}

impl PerWindowState {
    /// The effective colour scheme of this window under `mode`: the mode's
    /// own scheme, or this window's last-seen OS preference for `auto`.
    pub(super) const fn color_scheme(&self, mode: ThemeMode) -> ColorScheme {
        mode.color_scheme(self.os_color_scheme)
    }

    /// The palette and colour scheme this window shows under `config`.
    pub(super) fn effective_theme(&self, config: &Config) -> EffectiveTheme {
        EffectiveTheme::resolve(config, self.os_color_scheme)
    }

    /// Send every pane in every tab the event `event` gives for it, if any.
    fn send_to_every_pane(&self, event: impl Fn(&Pane) -> Option<InputEvent>) {
        for tab in &self.tabs {
            match tab.pane_tree.iter_panes() {
                Ok(panes) => {
                    for pane in panes {
                        if let Some(event) = event(pane) {
                            send_or_log!(pane.input_tx, event, "Failed to send to pane");
                        }
                    }
                }
                Err(e) => {
                    tracing::error!("iter_panes() failed while sending to every pane: {e}");
                }
            }
        }
    }

    /// Call `change` on every pane in every tab.
    fn for_every_pane_mut(&mut self, mut change: impl FnMut(&mut Pane)) {
        for tab in self.tabs.iter_mut() {
            match tab.pane_tree.iter_panes_mut() {
                Ok(panes) => {
                    for pane in panes {
                        change(pane);
                    }
                }
                Err(e) => {
                    tracing::error!("iter_panes_mut() failed while changing every pane: {e}");
                }
            }
        }
    }

    /// Push this window's effective colour scheme under `mode` to every pane
    /// in every tab. A pane whose scheme is unchanged ignores the push.
    pub(super) fn send_color_scheme(&self, mode: ThemeMode) {
        let scheme = self.color_scheme(mode);
        self.send_to_every_pane(|_| Some(InputEvent::ColorSchemeUpdate(scheme)));
    }

    /// Push the background transparency settings to every pane in every tab,
    /// so an `OSC 21` query of a transparent colour is answered from them.
    pub(super) fn send_background_transparency(&self, transparency: BackgroundTransparency) {
        self.send_to_every_pane(|_| {
            Some(InputEvent::BackgroundTransparencyChange(Box::new(
                transparency,
            )))
        });
    }

    /// Give every pane the palette `push` means for it, so a pane's preset is
    /// honoured. See [`theme_event`] for the rule every sender follows.
    pub(super) fn send_theme(&self, push: &ThemePush) {
        self.send_to_every_pane(|pane| theme_event(pane, push));
    }

    /// Give the pane `pane_id` the preset `preset` and send it the palette it
    /// now shows, where the window's committed theme is `theme` and `preview`
    /// is the palette being previewed, if one is. Nothing else is sent, and a
    /// pane that no longer exists is left alone.
    pub(super) fn set_pane_preset(
        &mut self,
        pane_id: super::panes::PaneId,
        preset: PanePreset,
        theme: EffectiveTheme,
        preview: Option<&PreviewedTheme>,
    ) {
        let os_preference = self.os_color_scheme;
        let Some(pane) = self
            .tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(pane_id))
        else {
            return;
        };
        pane.preset = preset;
        // Choosing a preset is a choice about this pane, and replaces the one
        // made by hand.
        pane.ligature_toggle = LigatureToggle::FollowConfig;
        let push = ThemePush::Effective(previewing(theme, preview, os_preference));
        if let Some(event) = theme_event(pane, &push) {
            send_or_log!(pane.input_tx, event, "Failed to send to pane");
        }
        pane.render_cache.invalidate_theme_cache();
    }

    /// Push this window's theme under `config` to every pane: the active
    /// palette (the OS preference decides in `auto` mode) or `preview`, then
    /// the colour scheme, so an application told of a scheme change already
    /// reads the new colours.
    pub(super) fn send_effective_theme(&self, config: &Config, preview: Option<&PreviewedTheme>) {
        let effective = self.effective_theme(config);
        let scheme = effective.color_scheme;
        self.send_theme(&ThemePush::Effective(previewing(
            effective,
            preview,
            self.os_color_scheme,
        )));
        self.send_to_every_pane(|_| Some(InputEvent::ColorSchemeUpdate(scheme)));
    }

    /// Make every pane rebuild its vertex data with the new palette.
    pub(super) fn invalidate_theme_caches(&mut self) {
        self.for_every_pane_mut(|pane| pane.render_cache.invalidate_theme_cache());
    }

    /// Bring every pane from `replaced` to `config`, which takes its place:
    /// resolve the pane's preset again, end the ligature mode toggled for it
    /// if its configured mode changes, and give it this window's theme if
    /// `resend` asks for every pane or its palette changes.
    pub(super) fn commit_presets_and_theme(
        &mut self,
        config: &Config,
        replaced: &Config,
        resend: ThemeResend,
    ) {
        let before = self.effective_theme(replaced);
        let replaced_ligatures = LigatureShaping::from_config(&replaced.font);
        let after = self.effective_theme(config);
        let push = ThemePush::Effective(after.clone());
        let ligatures = LigatureShaping::from_config(&config.font);
        self.for_every_pane_mut(|pane| {
            let shown = pane.preset.palette(before.clone());
            let configured = pane.preset.ligatures(replaced_ligatures);
            pane.preset.refresh(config);
            pane.ligature_toggle
                .configured_changed(configured, pane.preset.ligatures(ligatures));
            if resend == ThemeResend::EveryPane || pane.preset.palette(after.clone()) != shown {
                if let Some(event) = theme_event(pane, &push) {
                    send_or_log!(pane.input_tx, event, "Failed to send to pane");
                }
                pane.render_cache.invalidate_theme_cache();
            }
        });
    }

    /// Record that the operating system now prefers `scheme` and bring the
    /// panes up to date: in `auto` mode, and while a preview is showing, each
    /// gets its palette, then every pane is told the effective colour scheme.
    ///
    /// Owes a frame when the palettes changed. The chrome is not touched
    /// here: each frame styles it from the window's theme.
    pub(super) fn follow_os_color_scheme(
        &mut self,
        scheme: ColorScheme,
        config: &Config,
        preview: Option<&PreviewedTheme>,
    ) {
        self.os_color_scheme = scheme;
        // What is previewed may follow the operating system where the
        // committed mode does not.
        if config.theme.mode == ThemeMode::Auto || preview.is_some() {
            let shown = previewing(self.effective_theme(config), preview, scheme);
            self.send_theme(&ThemePush::Effective(shown));
            self.invalidate_theme_caches();
            self.follow_up.request();
        }
        // In `auto` mode this changes the effective colour scheme; each pane
        // reports the change if its application asked (`?2031`). Sent after
        // the palette so an application that re-reads the colours on the
        // report sees the new ones.
        self.send_color_scheme(config.theme.mode);
    }

    /// Resolve this window's queued key records against the egui events of
    /// the current pass and install the resulting table on the window's
    /// terminal widget, for every pane shown during the pass.
    ///
    /// Runs once per `update` pass, before anything that can return early and
    /// whether or not any pane runs its input path: a modifier press or
    /// release in a frame where input is suppressed is never lost, because the
    /// queue is emptied and `key_side_modifiers` advanced regardless. A later
    /// pass of the same frame finds an empty queue and no events, and so
    /// installs an empty table.
    ///
    /// Text typed after a shortcut handed the keyboard on in the last frame
    /// is put in front of this pass's events first, so that whatever has the
    /// keyboard now reads it before anything typed since.
    pub(super) fn resolve_key_pass(&mut self, ctx: &egui::Context) {
        super::terminal::keyboard_handoff::prepend_text(
            ctx,
            self.terminal_widget.take_carried_text(),
            &mut self.pending_key_records,
            &mut self.pending_raw_keys,
        );
        let key_identities = ctx.input(|input| {
            KeyIdentityTable::resolve_pass(
                &input.raw.events,
                &mut self.pending_key_records,
                &mut self.key_side_modifiers,
            )
        });
        self.terminal_widget.set_key_identities(key_identities);
    }

    /// Begin this frame's chrome snapshot at the moment the tab bar is about
    /// to be drawn.
    ///
    /// If the live tabs still show exactly what the previous snapshot's tab-bar
    /// sample recorded ([`super::chrome_damage::TabBarSample::still_shows`],
    /// which is equivalent to resampling and comparing), a fresh sample would
    /// equal it, so nothing is sampled. Otherwise the spare snapshot's tab bar
    /// is sampled in place, as every frame once did.
    ///
    /// The tabs' program-status badges are read from the records `look` proves
    /// were loaded this frame.
    ///
    /// `visibility` says whether the bar is about to be drawn. A bar that
    /// appears or disappears is always sampled, so that it is reported.
    ///
    /// `menu_bar_lock` is the password lock of the active pane as read before
    /// the menu bar drew, and is what the sample records for it. A value the
    /// previous sample does not hold is sampled even when the live state is
    /// already back to the recorded one: the menu bar drew something else.
    pub(super) fn begin_chrome_snapshot(
        &mut self,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
        indicator: super::chrome_damage::PasswordIndicator,
        look: &super::program_status_watch::ProgramStatusLook,
        visibility: super::app_impl::TabBarVisibility,
        menu_bar_lock: super::terminal::cursor_appearance::EchoState,
    ) -> ChromeSnapshotStart {
        use super::app_impl::TabBarVisibility;

        let previous = &self.prev_chrome_tab_snapshot.tab_bar;
        if previous.visibility == visibility
            && previous.menu_bar_lock == menu_bar_lock
            && previous.still_shows(&self.tabs, title_policy, title_separator, indicator, look)
        {
            return ChromeSnapshotStart::TabBarUnchanged;
        }
        match visibility {
            TabBarVisibility::Shown => self.chrome_snapshot_spare.tab_bar.refill(
                &self.tabs,
                title_policy,
                title_separator,
                indicator,
                look,
                menu_bar_lock,
            ),
            TabBarVisibility::Hidden => self
                .chrome_snapshot_spare
                .tab_bar
                .refill_hidden(menu_bar_lock),
        }
        ChromeSnapshotStart::TabBarSampledIntoSpare
    }

    /// The tab-bar sample the frame that began with `start` is working from:
    /// the previous snapshot's when nothing was sampled, else the spare's
    /// fresh one.
    pub(super) const fn chrome_tab_bar_sample(
        &self,
        start: ChromeSnapshotStart,
    ) -> &super::chrome_damage::TabBarSample {
        match start {
            ChromeSnapshotStart::TabBarUnchanged => &self.prev_chrome_tab_snapshot.tab_bar,
            ChromeSnapshotStart::TabBarSampledIntoSpare => &self.chrome_snapshot_spare.tab_bar,
        }
    }

    /// [`Self::chrome_tab_bar_sample`] to write to: the tab bar borrows its
    /// badges while it draws.
    pub(super) const fn chrome_tab_bar_sample_mut(
        &mut self,
        start: ChromeSnapshotStart,
    ) -> &mut super::chrome_damage::TabBarSample {
        match start {
            ChromeSnapshotStart::TabBarUnchanged => &mut self.prev_chrome_tab_snapshot.tab_bar,
            ChromeSnapshotStart::TabBarSampledIntoSpare => &mut self.chrome_snapshot_spare.tab_bar,
        }
    }

    /// Take the spare snapshot whose buffers this frame fills in.
    ///
    /// Its contents are stale; the caller overwrites every field before the
    /// snapshot is read.
    pub(super) fn take_chrome_snapshot_buffers(&mut self) -> ChromeTabSnapshot {
        std::mem::take(&mut self.chrome_snapshot_spare)
    }

    /// Make `snapshot` next frame's baseline, and keep the snapshot it
    /// replaces as the spare whose buffers the next frame reuses.
    pub(super) fn commit_chrome_snapshot(&mut self, snapshot: ChromeTabSnapshot) {
        self.chrome_snapshot_spare =
            std::mem::replace(&mut self.prev_chrome_tab_snapshot, snapshot);
    }

    /// Destroy every pane renderer retired since the last frame.
    /// Returns how many were destroyed.
    ///
    /// Must be called with this window's GL context current -- i.e. from
    /// `App::update`, where `gl` is that context. A no-op (no GL calls, one
    /// uncontended lock) in the steady state, when no pane has closed.
    pub(super) fn drain_retired_gl(&self, gl: &glow::Context) -> usize {
        self.window_post
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain_retired(&Gl::real(gl))
    }

    /// Whether a pane renderer has been retired but not yet destroyed.
    ///
    /// A pane closed during this frame's `update` drops its `RenderState`
    /// after the top-of-frame drain has already run, so its renderer sits in
    /// the queue until the next frame. If nothing else schedules that frame
    /// the GL objects would linger on an otherwise idle window, so `update`
    /// asks for one repaint when this is `true` (the next frame's drain
    /// empties the queue, so this cannot loop).
    pub(super) fn has_pending_gl_retirees(&self) -> bool {
        self.window_post
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .has_pending_retirees()
    }

    /// Consume this window's state, dropping its panes (which retire their
    /// renderers into the window's queue), and hand back the handles needed
    /// to destroy the window's remaining GL state later, once its context is
    /// current again (`App::on_window_destroying`).
    pub(super) fn into_gl_teardown(self) -> WindowGlTeardown {
        let teardown = WindowGlTeardown::new(
            Arc::clone(&self.window_post),
            Arc::clone(&self.toast_render_state),
        );
        // Drop the panes now: every `RenderState` retires its renderer into
        // the queue `teardown` will drain.
        drop(self);
        teardown
    }
}

/// Diagnostic per-frame render attribution (see [`PerWindowState::frame_stats`]).
///
/// Every counted frame is one `update()` call for a window (i.e. one drawn
/// frame). `unchanged`/`cursor_only`/`full` classify the ACTIVE pane's
/// `PaneFrameDamage` that frame (the partial-present signal), and
/// `blink_wake_suppressed` counts frames where a blink-style cursor was
/// hidden (DECTCEM / inactive / echo-off) so the old ~500ms blink wake was
/// correctly NOT scheduled (validates the `cursor_blink_wants_repaint` fix —
/// each such frame is a ~2Hz phantom wake that no longer happens).
#[derive(Debug, Default)]
pub(super) struct FrameStats {
    pub(super) frames_drawn: u64,
    pub(super) unchanged: u64,
    pub(super) cursor_only: u64,
    pub(super) full: u64,
    pub(super) blink_wake_suppressed: u64,

    // ── Frame-profiling harness (feature-gated) ──────────────────
    //
    // Every field below is `#[cfg(feature = "frame-profiling")]`: a default
    // build must not carry so much as an extra counter increment in the
    // frame path, since timing calls there would perturb the very thing
    // being measured. See `agents.md` / the `freminal-bench-table` skill.
    /// The partial-present-only `FrameDamage` decision (before
    /// `compose_with_chrome_damage` can still upgrade it) was
    /// `FrameDamage::None`: every rendered pane reported
    /// `PaneFrameDamage::Unchanged`, no pane contributed search-overlay
    /// popup rects, and no bell/toast/force-full override applied.
    ///
    /// Replaces the old `zero_change_presented`, which claimed a
    /// frame counted here was still presented -- true while there was
    /// no way to say "nothing changed, present nothing", so
    /// `decide_frame_damage` fell through to `FrameDamage::Full`), false
    /// now: such a frame typically resolves to `FrameDamage::None` and is
    /// NOT presented at all (no clear, no primitive paint, no swap). See
    /// [`Self::frame_damage_none`] for the FINAL, post-composition count --
    /// composition can still upgrade this to `Full` if the chrome changed,
    /// so the two are not guaranteed equal.
    #[cfg(feature = "frame-profiling")]
    pub(super) frame_damage_none_precomposition: u64,
    /// Frames whose FINAL, post-composition `win.pending_frame_damage` was
    /// `FrameDamage::None` -- these are NOT presented at all:
    /// no clear, no GL primitive paint, no `pre_present_notify`, no buffer
    /// swap.
    #[cfg(feature = "frame-profiling")]
    pub(super) frame_damage_none: u64,
    /// Frames whose final `win.pending_frame_damage` was `FrameDamage::Full`.
    #[cfg(feature = "frame-profiling")]
    pub(super) frame_damage_full: u64,
    /// Frames whose final `win.pending_frame_damage` was
    /// `FrameDamage::Partial(_)`.
    #[cfg(feature = "frame-profiling")]
    pub(super) frame_damage_partial: u64,
    /// Cumulative wall-clock time spent in `central_body`'s own bookkeeping
    /// this session -- everything in the closure EXCEPT the per-pane
    /// `terminal_widget.show()` calls themselves (window-manipulation
    /// drain, OSC 9/52/99 routing, border drag-sensor rebuild, the
    /// resize-debounce/scroll-sync bookkeeping interleaved in the per-pane
    /// loop, and the post-loop focus-follows-mouse hit-testing / title /
    /// repaint-scheduling tail). Computed as `central_body`'s total elapsed
    /// time minus `phase_panes_total`'s contribution for that same frame,
    /// rather than instrumenting every individual sub-block, since the
    /// bookkeeping is interleaved with (not cleanly separable from) the
    /// per-pane loop -- see the comment at the `central_body` call site.
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_orchestration_total: std::time::Duration,
    /// The single largest per-frame `phase_orchestration` contribution observed
    /// this session (a mean hides the tail).
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_orchestration_max: std::time::Duration,
    /// Cumulative wall-clock time spent inside the per-pane
    /// `terminal_widget.show()` calls this session (summed across every
    /// pane rendered every frame).
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_panes_total: std::time::Duration,
    /// The single largest per-frame `phase_panes` contribution (summed
    /// across that frame's panes) observed this session.
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_panes_max: std::time::Duration,
    /// Cumulative wall-clock time spent inside the whole productive body of
    /// `App::update` this session: captured from an
    /// `update_start = Instant::now()` at the very top of `update`, through
    /// `.elapsed()` taken after `compose_with_chrome_damage` -- i.e. AFTER
    /// `central_body` returns, so it also covers the menu/tab bar
    /// construction, dead-pane cleanup / snapshot bootstrap /
    /// `poll_session_autosave` / settings-window dispatch, the toast stack's
    /// `.show()`, and the chrome-damage "after" sample + decision +
    /// composition -- all of which used to be misattributed to "egui
    /// overhead" because the old `central_body_start` timer only started
    /// once the `central_body` closure was invoked.
    ///
    /// With this field, the analyst can compute freminal's own total cost as
    /// `phase_app_update`; freminal's chrome-construction cost as
    /// `phase_app_update` minus `phase_orchestration` minus `phase_panes`;
    /// and egui's own overhead as the windowing crate's own `run_ui_total`
    /// minus this field, plus its `tessellate_total` and `paint_total`
    /// (since `run_ui` wraps the `App::update` call this field measures).
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_app_update_total: std::time::Duration,
    /// The single largest per-frame `phase_app_update` contribution observed
    /// this session (a mean hides the tail).
    #[cfg(feature = "frame-profiling")]
    pub(super) phase_app_update_max: std::time::Duration,
    /// Frame-profiling diagnostic: cumulative per-frame fired count for
    /// each of the 18 `chrome_damage::ChromeSignals` fields, indexed
    /// the SAME as `ChromeSignals::named_fields()`'s array order (see that
    /// method's doc for the exhaustiveness guarantee this indexing relies
    /// on). Incremented in `app_impl.rs` right after
    /// `win.published`'s chrome signals are published for the frame.
    #[cfg(feature = "frame-profiling")]
    pub(super) chrome_signal_fired_counts: [u64; 18],

    // ── Pointer-motion repaint-gate condition counters (diagnostic;
    // feature-gated) ────────────────────────────────────────────────────
    //
    // `Cell<u64>`, not a plain `u64` like every other counter on this
    // struct: `App::pointer_motion_needs_repaint` takes `&self` (see the
    // `freminal_windowing::App` trait) and reaches `PerWindowState` (and
    // this `FrameStats`) via `self.windows.get(&window_id)` — an
    // IMMUTABLE borrow — so these counters must be mutable through a
    // shared reference. The GUI runs single-threaded on the winit/egui
    // event-loop thread, so `Cell` (not `AtomicU64`/`Mutex`) is the
    // correct, minimal tool; there is no concurrent access to race.
    //
    // Reset every `FLUSH_EVERY`-frame flush window (see
    // `reset_pointer_condition_window`), UNLIKE `chrome_signal_fired_counts`
    // above (which is cumulative since window creation): this diagnostic
    // answers "which repaint-gate condition(s) are firing on pointer motion
    // RIGHT NOW", which only makes sense windowed — the same reasoning as
    // `egui_integration.rs`'s settle-gate value diagnostics.
    /// Total `App::pointer_motion_needs_repaint` calls observed since the
    /// last flush-window reset — the denominator for reading each
    /// per-condition count below as a percentage.
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_repaint_check_total: std::cell::Cell<u64>,
    /// `first_motion` fired count — the first `CursorMoved` since window
    /// creation or since the pointer last left the window (no `previous`
    /// position to compare against).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_first_motion: std::cell::Cell<u64>,
    /// `focus_change_pending` fired count — focus-follows-mouse is enabled
    /// and this motion lands on a non-active pane.
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_focus_change_pending: std::cell::Cell<u64>,
    /// `chrome_interactive` fired count (see
    /// `PointerMotionConditionFlags::chrome_interactive`).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_chrome_interactive: std::cell::Cell<u64>,
    /// `overlay_open` fired count.
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_overlay_open: std::cell::Cell<u64>,
    /// `pointer_pane_unresolved` fired count.
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_pointer_pane_unresolved: std::cell::Cell<u64>,
    /// `unknown_geometry` fired count (`pointer_motion::unknown_geometry_force`)
    /// — either endpoint's geometry could not be classified at all.
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_unknown_geometry: std::cell::Cell<u64>,
    /// `url_forced` fired count (`pointer_motion::url_positional_force`
    /// actually forced a repaint for this call — not merely "this pane has
    /// URLs", which was the old pane-wide meaning of this counter).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_url_forced: std::cell::Cell<u64>,
    /// `gutter_forced` fired count (`pointer_motion::gutter_positional_force`).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_gutter_forced: std::cell::Cell<u64>,
    /// `hover_target_forced` fired count (`pointer_motion::hover_target_force`)
    /// — the hover target or cursor icon under the pointer differs between
    /// the previous and current position (gutter strip, fold placeholder,
    /// per-pane OSC 22 shape).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_hover_target_forced: std::cell::Cell<u64>,
    /// `scrollbar_forced` fired count — either the exact hit-rect boundary
    /// crossed (`pointer_motion::scrollbar_boundary_force`) or a scrollbar
    /// drag is in progress somewhere in the window
    /// (`PublishedFrameState::any_pane_scrollbar_dragging`).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_scrollbar_forced: std::cell::Cell<u64>,
    /// `selection_forced` fired count (`pointer_motion::selection_positional_force`).
    #[cfg(feature = "frame-profiling")]
    pub(super) pointer_cond_selection_forced: std::cell::Cell<u64>,
}

/// Pointer-motion repaint-gate diagnostic (feature-gated): which of the
/// top-level conditions `pointer_motion_needs_repaint_decision` considers
/// actually FORCED a repaint for one call.
///
/// Diagnostic-only — never affects behavior — and only ever consumed by
/// `FrameStats::record_pointer_motion_check`. Every field here means "this
/// term forced the repaint", not "this observation happened to be true"
/// (the old `has_urls` counter used to be counted whenever a pane
/// merely CONTAINED a URL, whether or not that mattered for this motion —
/// see `pointer_motion.rs`'s module doc for the pane-wide-veto-to-positional
/// rewrite this counter set reflects). The later addition of
/// `first_motion`/`focus_change_pending`/`unknown_geometry` closed a gap
/// where this struct claimed to cover "the conditions considered" but
/// omitted three of `PointerMotionInputs`'s actual top-level fields —
/// `scrollbar_boundary_forced` and `scrollbar_drag_forced` remain
/// deliberately combined into the single `scrollbar_forced` count (both
/// are "the scrollbar" from a diagnostic-reader's perspective), and
/// `overlay_open` deliberately continues to include the animation-in-flight
/// terms folded into it before this struct ever sees them.
// struct_excessive_bools: each field is an independent yes/no observation
// of one named forcing condition in `pointer_motion_needs_repaint_decision`'s
// disjunction — not a state machine. Combining them would not express any
// real combined state and would only obscure the one-flag-per-condition
// mapping this diagnostic exists to preserve.
#[cfg(feature = "frame-profiling")]
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct PointerMotionConditionFlags {
    pub(super) first_motion: bool,
    pub(super) focus_change_pending: bool,
    pub(super) chrome_interactive: bool,
    pub(super) overlay_open: bool,
    pub(super) pointer_pane_unresolved: bool,
    pub(super) unknown_geometry: bool,
    pub(super) url_forced: bool,
    pub(super) gutter_forced: bool,
    pub(super) hover_target_forced: bool,
    pub(super) scrollbar_forced: bool,
    pub(super) selection_forced: bool,
}

impl FrameStats {
    /// Emit a `debug` summary once every this many drawn frames.
    pub(super) const FLUSH_EVERY: u64 = 120;
}

#[cfg(feature = "frame-profiling")]
impl FrameStats {
    /// Mean of a cumulative `Duration` sum over `count` samples, as a
    /// `Duration`. Returns `Duration::ZERO` for `count == 0` rather than
    /// dividing by zero. Pure so it's unit-testable in isolation.
    ///
    /// Deliberately duplicated in `freminal_windowing::egui_integration::FrameProfile`
    /// rather than shared (reviewed and accepted) -- keep the two in sync by
    /// eye if either changes.
    pub(super) fn mean_duration(total: std::time::Duration, count: u64) -> std::time::Duration {
        if count == 0 {
            return std::time::Duration::ZERO;
        }
        let count_f: f64 = conv2::ConvUtil::approx_as(count).unwrap_or(1.0);
        total.div_f64(count_f.max(1.0))
    }

    /// Format the non-zero `(name, count)` entries as a single `name=count`
    /// comma-joined string for one `tracing` field, rather than one structured
    /// field per counter (which would make the already-busy frame-profiling
    /// line unreadable on the vast majority of frames where only one or two
    /// counters are ever non-zero).
    ///
    /// Takes pre-paired entries rather than parallel `names`/`counts` slices:
    /// with parallel arrays, reordering one without the other silently
    /// mislabels every value, and nothing in the type system catches it.
    /// Callers build the pairs from a single source of truth
    /// (`ChromeSignals::named_fields`, `Self::pointer_condition_counts`).
    ///
    /// Returns the literal string `"none"` when every count is zero. Pure, so
    /// directly unit-testable.
    pub(super) fn format_nonzero_counts(entries: &[(&str, u64)]) -> String {
        let parts: Vec<String> = entries
            .iter()
            .filter(|(_, count)| *count > 0)
            .map(|(name, count)| format!("{name}={count}"))
            .collect();
        if parts.is_empty() {
            "none".to_string()
        } else {
            parts.join(",")
        }
    }

    /// Pointer-motion repaint-gate diagnostic: record one
    /// `App::pointer_motion_needs_repaint` call's condition flags into the
    /// per-condition counters plus the total, `saturating_add`. Takes
    /// `&self` (not `&mut self`): every counter it touches is a
    /// `Cell<u64>` for exactly this reason — see
    /// `pointer_repaint_check_total`'s field doc.
    pub(super) fn record_pointer_motion_check(&self, flags: PointerMotionConditionFlags) {
        self.pointer_repaint_check_total
            .set(self.pointer_repaint_check_total.get().saturating_add(1));
        Self::bump_if(&self.pointer_cond_first_motion, flags.first_motion);
        Self::bump_if(
            &self.pointer_cond_focus_change_pending,
            flags.focus_change_pending,
        );
        Self::bump_if(
            &self.pointer_cond_chrome_interactive,
            flags.chrome_interactive,
        );
        Self::bump_if(&self.pointer_cond_overlay_open, flags.overlay_open);
        Self::bump_if(
            &self.pointer_cond_pointer_pane_unresolved,
            flags.pointer_pane_unresolved,
        );
        Self::bump_if(&self.pointer_cond_unknown_geometry, flags.unknown_geometry);
        Self::bump_if(&self.pointer_cond_url_forced, flags.url_forced);
        Self::bump_if(&self.pointer_cond_gutter_forced, flags.gutter_forced);
        Self::bump_if(
            &self.pointer_cond_hover_target_forced,
            flags.hover_target_forced,
        );
        Self::bump_if(&self.pointer_cond_scrollbar_forced, flags.scrollbar_forced);
        Self::bump_if(&self.pointer_cond_selection_forced, flags.selection_forced);
    }

    /// `counter.set(counter.get().saturating_add(1))` iff `condition` —
    /// the shared increment-a-`Cell`-iff-true step every branch of
    /// `record_pointer_motion_check` needs.
    fn bump_if(counter: &std::cell::Cell<u64>, condition: bool) {
        if condition {
            counter.set(counter.get().saturating_add(1));
        }
    }

    /// The pointer-motion condition counters paired with their names, in
    /// declaration order.
    ///
    /// Exists so the names and the counter reads cannot drift apart: keeping
    /// them as two hand-maintained parallel lists at the `tracing` call site
    /// means reordering one silently mislabels every value, with nothing in the
    /// type system to catch it. Mirrors
    /// `chrome_damage::ChromeSignals::named_fields()`, which solves the same
    /// problem for the chrome signals.
    pub(super) const fn pointer_condition_counts(&self) -> [(&'static str, u64); 11] {
        [
            ("first_motion", self.pointer_cond_first_motion.get()),
            (
                "focus_change_pending",
                self.pointer_cond_focus_change_pending.get(),
            ),
            (
                "chrome_interactive",
                self.pointer_cond_chrome_interactive.get(),
            ),
            ("overlay_open", self.pointer_cond_overlay_open.get()),
            (
                "pointer_pane_unresolved",
                self.pointer_cond_pointer_pane_unresolved.get(),
            ),
            ("unknown_geometry", self.pointer_cond_unknown_geometry.get()),
            ("url_forced", self.pointer_cond_url_forced.get()),
            ("gutter_forced", self.pointer_cond_gutter_forced.get()),
            (
                "hover_target_forced",
                self.pointer_cond_hover_target_forced.get(),
            ),
            ("scrollbar_forced", self.pointer_cond_scrollbar_forced.get()),
            ("selection_forced", self.pointer_cond_selection_forced.get()),
        ]
    }

    /// Reset the pointer-motion condition counters and the total call
    /// counter (see `record_pointer_motion_check`) back to zero at the end
    /// of a flush window — see `pointer_repaint_check_total`'s field doc
    /// for why these are windowed rather than cumulative-since-creation.
    pub(super) fn reset_pointer_condition_window(&self) {
        self.pointer_repaint_check_total.set(0);
        self.pointer_cond_first_motion.set(0);
        self.pointer_cond_focus_change_pending.set(0);
        self.pointer_cond_chrome_interactive.set(0);
        self.pointer_cond_overlay_open.set(0);
        self.pointer_cond_pointer_pane_unresolved.set(0);
        self.pointer_cond_unknown_geometry.set(0);
        self.pointer_cond_url_forced.set(0);
        self.pointer_cond_gutter_forced.set(0);
        self.pointer_cond_hover_target_forced.set(0);
        self.pointer_cond_scrollbar_forced.set(0);
        self.pointer_cond_selection_forced.set(0);
    }
}

#[cfg(all(test, feature = "frame-profiling"))]
mod frame_profiling_tests {
    use super::FrameStats;
    use std::time::Duration;

    /// Zip parallel name/count fixtures into the `(name, count)` pairs
    /// `format_nonzero_counts` now takes. Test-only: production callers build
    /// their pairs from a single source of truth (`named_fields`,
    /// `pointer_condition_counts`) precisely so no parallel arrays exist there.
    fn pairs<'a, const N: usize>(names: &[&'a str; N], counts: &[u64; N]) -> [(&'a str, u64); N] {
        std::array::from_fn(|i| (names[i], counts[i]))
    }

    #[test]
    fn mean_duration_is_zero_with_no_samples() {
        assert_eq!(
            FrameStats::mean_duration(Duration::from_millis(500), 0),
            Duration::ZERO
        );
    }

    #[test]
    fn mean_duration_divides_evenly() {
        let mean = FrameStats::mean_duration(Duration::from_millis(1200), 120);
        assert_eq!(mean, Duration::from_millis(10));
    }

    #[test]
    fn mean_duration_handles_a_single_sample() {
        let mean = FrameStats::mean_duration(Duration::from_micros(250), 1);
        assert_eq!(mean, Duration::from_micros(250));
    }

    // ── `FrameStats::format_nonzero_signal_counts` ───────────────────────

    /// A representative 15-name array; the actual names don't matter to
    /// this pure formatting helper, only that names/counts are parallel.
    const NAMES: [&str; 15] = [
        "any_overlay_open",
        "style_changed",
        "active_pane_changed",
        "tab_set_changed",
        "tab_title_changed",
        "pane_layout_changed",
        "broadcast_state_changed",
        "shader_active",
        "bell_active",
        "toast_active",
        "size_changed",
        "ppp_changed",
        "focus_changed",
        "warming_up",
        "foreground_overlay_open",
    ];

    #[test]
    fn format_nonzero_counts_all_zero_is_none() {
        let counts = [0u64; 15];
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&NAMES, &counts)),
            "none"
        );
    }

    #[test]
    fn format_nonzero_counts_shows_only_the_nonzero_entries() {
        let mut counts = [0u64; 15];
        counts[1] = 3; // style_changed
        counts[13] = 120; // warming_up
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&NAMES, &counts)),
            "style_changed=3,warming_up=120"
        );
    }

    #[test]
    fn format_nonzero_counts_preserves_declaration_order() {
        let mut counts = [0u64; 15];
        counts[14] = 1; // foreground_overlay_open
        counts[0] = 1; // any_overlay_open
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&NAMES, &counts)),
            "any_overlay_open=1,foreground_overlay_open=1",
            "order must follow the array's index order, not insertion order"
        );
    }

    // ── Pointer-motion repaint-gate condition counters, counting FORCING
    // conditions, exhaustively over every top-level `PointerMotionInputs` term ────────

    /// The eleven pointer-motion condition names, in the same order
    /// `record_pointer_motion_check`/the app-side flush build their
    /// parallel `counts` array.
    const POINTER_CONDITION_NAMES: [&str; 11] = [
        "first_motion",
        "focus_change_pending",
        "chrome_interactive",
        "overlay_open",
        "pointer_pane_unresolved",
        "unknown_geometry",
        "url_forced",
        "gutter_forced",
        "hover_target_forced",
        "scrollbar_forced",
        "selection_forced",
    ];

    /// The all-clear `PointerMotionConditionFlags` (every field `false`),
    /// so each test's struct literal names only the field(s) it is about.
    fn no_conditions() -> super::PointerMotionConditionFlags {
        super::PointerMotionConditionFlags::default()
    }

    #[test]
    fn format_nonzero_pointer_condition_counts_all_zero_is_none() {
        let counts = [0u64; 11];
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&POINTER_CONDITION_NAMES, &counts)),
            "none"
        );
    }

    #[test]
    fn format_nonzero_pointer_condition_counts_shows_only_the_nonzero_entries() {
        let mut counts = [0u64; 11];
        counts[6] = 12; // url_forced
        counts[7] = 3; // gutter_forced
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&POINTER_CONDITION_NAMES, &counts)),
            "url_forced=12,gutter_forced=3"
        );
    }

    #[test]
    fn format_nonzero_pointer_condition_counts_preserves_declaration_order() {
        let mut counts = [0u64; 11];
        counts[10] = 1; // selection_forced
        counts[0] = 1; // first_motion
        assert_eq!(
            FrameStats::format_nonzero_counts(&pairs(&POINTER_CONDITION_NAMES, &counts)),
            "first_motion=1,selection_forced=1",
            "order must follow the array's index order, not insertion order"
        );
    }

    #[test]
    fn record_pointer_motion_check_increments_total_and_only_true_conditions() {
        let stats = FrameStats::default();
        stats.record_pointer_motion_check(super::PointerMotionConditionFlags {
            chrome_interactive: true,
            url_forced: true,
            ..no_conditions()
        });

        assert_eq!(stats.pointer_repaint_check_total.get(), 1);
        assert_eq!(stats.pointer_cond_first_motion.get(), 0);
        assert_eq!(stats.pointer_cond_focus_change_pending.get(), 0);
        assert_eq!(stats.pointer_cond_chrome_interactive.get(), 1);
        assert_eq!(stats.pointer_cond_overlay_open.get(), 0);
        assert_eq!(stats.pointer_cond_pointer_pane_unresolved.get(), 0);
        assert_eq!(stats.pointer_cond_unknown_geometry.get(), 0);
        assert_eq!(stats.pointer_cond_url_forced.get(), 1);
        assert_eq!(stats.pointer_cond_gutter_forced.get(), 0);
        assert_eq!(stats.pointer_cond_hover_target_forced.get(), 0);
        assert_eq!(stats.pointer_cond_scrollbar_forced.get(), 0);
        assert_eq!(stats.pointer_cond_selection_forced.get(), 0);
    }

    #[test]
    fn record_pointer_motion_check_counts_each_condition_independently() {
        // All eleven conditions true at once must all be counted -- several
        // can be true simultaneously, count each independently, do not
        // stop at the first.
        let stats = FrameStats::default();
        stats.record_pointer_motion_check(super::PointerMotionConditionFlags {
            first_motion: true,
            focus_change_pending: true,
            chrome_interactive: true,
            overlay_open: true,
            pointer_pane_unresolved: true,
            unknown_geometry: true,
            url_forced: true,
            gutter_forced: true,
            hover_target_forced: true,
            scrollbar_forced: true,
            selection_forced: true,
        });

        assert_eq!(stats.pointer_repaint_check_total.get(), 1);
        assert_eq!(stats.pointer_cond_first_motion.get(), 1);
        assert_eq!(stats.pointer_cond_focus_change_pending.get(), 1);
        assert_eq!(stats.pointer_cond_chrome_interactive.get(), 1);
        assert_eq!(stats.pointer_cond_overlay_open.get(), 1);
        assert_eq!(stats.pointer_cond_pointer_pane_unresolved.get(), 1);
        assert_eq!(stats.pointer_cond_unknown_geometry.get(), 1);
        assert_eq!(stats.pointer_cond_url_forced.get(), 1);
        assert_eq!(stats.pointer_cond_gutter_forced.get(), 1);
        assert_eq!(stats.pointer_cond_hover_target_forced.get(), 1);
        assert_eq!(stats.pointer_cond_scrollbar_forced.get(), 1);
        assert_eq!(stats.pointer_cond_selection_forced.get(), 1);
    }

    #[test]
    fn reset_pointer_condition_window_clears_every_counter() {
        let stats = FrameStats::default();
        stats.record_pointer_motion_check(super::PointerMotionConditionFlags {
            first_motion: true,
            focus_change_pending: true,
            chrome_interactive: true,
            overlay_open: true,
            pointer_pane_unresolved: true,
            unknown_geometry: true,
            url_forced: true,
            gutter_forced: true,
            hover_target_forced: true,
            scrollbar_forced: true,
            selection_forced: true,
        });

        stats.reset_pointer_condition_window();

        assert_eq!(stats.pointer_repaint_check_total.get(), 0);
        assert_eq!(stats.pointer_cond_first_motion.get(), 0);
        assert_eq!(stats.pointer_cond_focus_change_pending.get(), 0);
        assert_eq!(stats.pointer_cond_chrome_interactive.get(), 0);
        assert_eq!(stats.pointer_cond_overlay_open.get(), 0);
        assert_eq!(stats.pointer_cond_pointer_pane_unresolved.get(), 0);
        assert_eq!(stats.pointer_cond_unknown_geometry.get(), 0);
        assert_eq!(stats.pointer_cond_url_forced.get(), 0);
        assert_eq!(stats.pointer_cond_gutter_forced.get(), 0);
        assert_eq!(stats.pointer_cond_hover_target_forced.get(), 0);
        assert_eq!(stats.pointer_cond_scrollbar_forced.get(), 0);
        assert_eq!(stats.pointer_cond_selection_forced.get(), 0);
    }
}

#[cfg(test)]
mod resize_overlay_tests {
    use super::{
        PublishedFrameState, RESIZE_OVERLAY_FADE, RESIZE_OVERLAY_LINGER, ResizeOverlayState,
        resize_is_genuine, resize_overlay_alpha, resize_overlay_is_animating,
        resize_overlay_repaint_delay, show_resize_overlay,
    };
    use std::time::Duration;

    /// What a window shows `elapsed` after it was resized to 120 by 40: the
    /// text, the strongest alpha of anything drawn, the wake it asks for, and
    /// whether the overlay is still held.
    fn shown_after(elapsed: Duration) -> (Option<String>, u8, Option<Duration>, bool) {
        let start = std::time::Instant::now();
        let mut published = PublishedFrameState::new();
        published.start_resize_overlay(ResizeOverlayState {
            size: (120, 40),
            last_update: start,
        });
        let ctx = egui::Context::default();
        let mut wake = None;
        let area = egui::Rect::from_min_size(egui::pos2(30.0, 50.0), egui::vec2(400.0, 300.0));
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            wake = show_resize_overlay(ui, &mut published, area, start + elapsed);
        });
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        let text = shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => {
                let middle = text.galley.rect.translate(text.pos.to_vec2()).center();
                assert!(
                    middle.distance(area.center()) < 1.0,
                    "in the middle of {area:?}: {middle:?}"
                );
                Some(text.galley.text().to_owned())
            }
            _ => None,
        });
        let strongest = ctx
            .tessellate(shapes, 1.0)
            .into_iter()
            .filter_map(|primitive| match primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => {
                    mesh.vertices.iter().map(|vertex| vertex.color.a()).max()
                }
                _ => None,
            })
            .max()
            .unwrap_or(0);
        (text, strongest, wake, published.resize_overlay().is_some())
    }

    /// The window's own use of the readout, over the overlay's whole life: it
    /// shows the size, fades it, asks for the frames that takes, and clears it.
    #[test]
    fn a_resized_window_shows_its_size_then_fades_and_clears_it() {
        let text = || Some("120 × 40".to_owned());
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        let animating = Some(Duration::from_millis(16));

        assert_eq!(
            shown_after(Duration::ZERO),
            (text(), 255, Some(fade_start), true)
        );

        let (shown, strongest, wake, held) = shown_after(fade_start + RESIZE_OVERLAY_FADE / 2);
        assert_eq!((shown, wake, held), (text(), animating, true));
        assert!(
            (100..=155).contains(&strongest),
            "half way through the fade: {strongest}"
        );

        assert_eq!(shown_after(RESIZE_OVERLAY_LINGER), (None, 0, None, false));
    }

    #[test]
    fn alpha_is_full_at_zero_elapsed() {
        assert!(
            (resize_overlay_alpha(Duration::ZERO, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE)
                - 1.0)
                .abs()
                < f32::EPSILON
        );
    }

    #[test]
    fn alpha_is_full_just_before_fade_window_starts() {
        // linger=900ms, fade=250ms -> fade starts at elapsed=650ms.
        let elapsed = RESIZE_OVERLAY_LINGER
            .saturating_sub(RESIZE_OVERLAY_FADE)
            .checked_sub(Duration::from_millis(1))
            .unwrap_or(Duration::ZERO);
        let alpha = resize_overlay_alpha(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
        assert!((alpha - 1.0).abs() < 0.01, "alpha was {alpha}");
    }

    #[test]
    fn alpha_is_half_midway_through_fade() {
        // elapsed = linger - fade/2 -> remaining = fade/2 -> alpha = 0.5.
        let elapsed = RESIZE_OVERLAY_LINGER
            .checked_sub(RESIZE_OVERLAY_FADE / 2)
            .unwrap_or(Duration::ZERO);
        let alpha = resize_overlay_alpha(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
        assert!((alpha - 0.5).abs() < 0.01, "alpha was {alpha}");
    }

    #[test]
    fn alpha_is_zero_at_and_after_linger() {
        let at_linger = resize_overlay_alpha(
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE,
        );
        assert!(at_linger.abs() < f32::EPSILON, "alpha was {at_linger}");
        let past_linger = resize_overlay_alpha(
            RESIZE_OVERLAY_LINGER + Duration::from_secs(5),
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE,
        );
        assert!(past_linger.abs() < f32::EPSILON, "alpha was {past_linger}");
    }

    #[test]
    fn genuine_requires_size_change_and_window_resize() {
        // Truth table: size_changed, window_resized -> expected.
        assert!(!resize_is_genuine(false, false));
        assert!(!resize_is_genuine(false, true));
        // The spurious case: char-grid size
        // changed (e.g. a pane close reset last_sent_size to (0,0), a zoom
        // toggle changed a pane's grid, or the first `None -> Some` geometry
        // observation on launch) but the OS window did not genuinely resize
        // between two known sizes.
        assert!(!resize_is_genuine(true, false));
        // The only genuine case: a real OS-window resize alongside a char-grid
        // change.
        assert!(resize_is_genuine(true, true));
    }

    // ── `resize_overlay_is_animating` ────────────────────

    #[test]
    fn is_animating_false_in_the_opaque_phase() {
        // linger=900ms, fade=250ms -> fade starts at elapsed=650ms.
        let elapsed = RESIZE_OVERLAY_LINGER
            .saturating_sub(RESIZE_OVERLAY_FADE)
            .checked_sub(Duration::from_millis(1))
            .unwrap_or(Duration::ZERO);
        assert!(!resize_overlay_is_animating(
            elapsed,
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE
        ));
    }

    #[test]
    fn is_animating_true_at_the_exact_fade_start_boundary() {
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        assert!(resize_overlay_is_animating(
            fade_start,
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE
        ));
    }

    #[test]
    fn is_animating_true_through_the_fade() {
        let elapsed = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE / 2);
        assert!(resize_overlay_is_animating(
            elapsed,
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE
        ));
    }

    #[test]
    fn is_animating_true_past_linger() {
        // The load-bearing case: the overlay is only cleared by a rendered
        // frame, so this must stay `true` past `linger`, not fall back to
        // `false` — see this function's doc for what would be stranded if
        // it did not.
        assert!(resize_overlay_is_animating(
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE
        ));
        assert!(resize_overlay_is_animating(
            RESIZE_OVERLAY_LINGER + Duration::from_secs(5),
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_FADE
        ));
    }

    #[test]
    fn is_animating_with_zero_fade_flips_exactly_at_linger() {
        // fade=0 -> fade_start == linger: opaque for the entire linger
        // window, then immediately "animating" (the instantaneous snap to
        // invisible) at/after linger.
        assert!(!resize_overlay_is_animating(
            RESIZE_OVERLAY_LINGER
                .checked_sub(Duration::from_millis(1))
                .unwrap_or(Duration::ZERO),
            RESIZE_OVERLAY_LINGER,
            Duration::ZERO
        ));
        assert!(resize_overlay_is_animating(
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_LINGER,
            Duration::ZERO
        ));
    }

    #[test]
    fn is_animating_with_fade_longer_than_linger_is_always_animating() {
        // fade > linger -> `linger.saturating_sub(fade)` saturates to ZERO,
        // so every `elapsed >= 0` (i.e. always) reads as animating.
        let fade = RESIZE_OVERLAY_LINGER + Duration::from_secs(1);
        assert!(resize_overlay_is_animating(
            Duration::ZERO,
            RESIZE_OVERLAY_LINGER,
            fade
        ));
        assert!(resize_overlay_is_animating(
            RESIZE_OVERLAY_LINGER,
            RESIZE_OVERLAY_LINGER,
            fade
        ));
    }

    // ── `resize_overlay_repaint_delay` ───────────────────

    #[test]
    fn repaint_delay_in_the_opaque_phase_wakes_exactly_at_fade_start() {
        let elapsed = Duration::ZERO;
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        assert_eq!(
            resize_overlay_repaint_delay(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE),
            fade_start
        );

        // Partway through the opaque phase: delay is the remaining time to
        // fade-start, not the whole window.
        let elapsed = Duration::from_millis(100);
        assert_eq!(
            resize_overlay_repaint_delay(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE),
            fade_start.saturating_sub(elapsed)
        );
    }

    #[test]
    fn repaint_delay_once_animating_is_16ms() {
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        assert_eq!(
            resize_overlay_repaint_delay(fade_start, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE),
            Duration::from_millis(16)
        );
        assert_eq!(
            resize_overlay_repaint_delay(
                RESIZE_OVERLAY_LINGER,
                RESIZE_OVERLAY_LINGER,
                RESIZE_OVERLAY_FADE
            ),
            Duration::from_millis(16)
        );
        assert_eq!(
            resize_overlay_repaint_delay(
                RESIZE_OVERLAY_LINGER + Duration::from_secs(5),
                RESIZE_OVERLAY_LINGER,
                RESIZE_OVERLAY_FADE
            ),
            Duration::from_millis(16)
        );
    }

    #[test]
    fn repaint_delay_boundary_matches_is_animating_boundary() {
        // The two functions must agree at every boundary they share -- this
        // is the "MUST stay consistent" invariant from both docs, pinned
        // directly: wherever `resize_overlay_is_animating` is `true`, the
        // delay must be exactly 16ms; wherever it is `false` (the opaque
        // phase), the delay must be exactly the time remaining until
        // fade-start -- which can itself be arbitrarily small (e.g. 1ms
        // just before the boundary), so the two functions are compared
        // against the same formula rather than an inequality against 16ms.
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        for millis in [0, 1, 100, 649, 650, 651, 899, 900, 901, 5000] {
            let elapsed = Duration::from_millis(millis);
            let animating =
                resize_overlay_is_animating(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
            let delay =
                resize_overlay_repaint_delay(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
            if animating {
                assert_eq!(delay, Duration::from_millis(16), "elapsed={elapsed:?}");
            } else {
                assert_eq!(
                    delay,
                    fade_start.saturating_sub(elapsed),
                    "elapsed={elapsed:?} delay={delay:?}"
                );
            }
        }
    }

    #[test]
    fn repaint_delay_with_fade_longer_than_linger_is_always_16ms() {
        let fade = RESIZE_OVERLAY_LINGER + Duration::from_secs(1);
        assert_eq!(
            resize_overlay_repaint_delay(Duration::ZERO, RESIZE_OVERLAY_LINGER, fade),
            Duration::from_millis(16)
        );
    }

    // ── Pin the HUD consistency invariant ────

    #[test]
    fn resize_overlay_is_animating_and_repaint_delay_stay_consistent_across_ranges() {
        // The two functions' docs call their mutual consistency
        // "load-bearing" (disagreement either janks the HUD or never lets it
        // sleep) but share the `fade_start = linger.saturating_sub(fade)`
        // formula only by duplication -- nothing previously caught a future
        // edit to one without the other across anything but the production
        // LINGER/FADE constants (`repaint_delay_boundary_matches_is_animating_boundary`
        // above). This generalizes that check across several linger/fade
        // combinations, including the edge cases `fade == 0` and
        // `fade > linger`.
        //
        // CORRECTNESS NOTE on the invariant actually pinned here: an
        // earlier formulation of this test described the invariant as
        // `is_animating(e, l, f) == (repaint_delay(e, l, f) <= 16ms)`. That
        // formulation is subtly wrong and is deliberately NOT what is
        // asserted below. Counterexample: with `linger = 900ms`,
        // `fade = 250ms` (`fade_start = 650ms`), at `elapsed = 640ms`,
        // `resize_overlay_is_animating` is `false` (still opaque, `640 <
        // 650`) but `resize_overlay_repaint_delay` returns `10ms`, which
        // is `<= 16ms` -- the opaque-phase delay counts down toward
        // `fade_start` and is transiently small in the last <=16ms before
        // that boundary, with `is_animating` still `false` the whole time.
        // A literal `<= 16ms` comparison would therefore fail on that
        // legitimate, correctly-behaving case. The REAL, load-bearing
        // coupling -- confirmed against both functions' bodies -- is the
        // exact formula each doc already claims:
        //   - `animating`  => `repaint_delay == 16ms` (exactly, the fast
        //     cadence)
        //   - `!animating` => `repaint_delay == fade_start.saturating_sub(elapsed)`
        //     (the countdown to fade-start, which may itself be smaller
        //     than 16ms near the boundary)
        // That is what is pinned below, per-combination and per-sample.
        let combos = [
            (RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE), // production defaults
            (Duration::from_millis(900), Duration::ZERO), // fade == 0
            (Duration::from_millis(900), Duration::from_millis(900)), // fade == linger
            (Duration::from_millis(500), Duration::from_millis(900)), // fade > linger
            (Duration::ZERO, Duration::ZERO),             // degenerate: both zero
        ];

        for (linger, fade) in combos {
            let fade_start = linger.saturating_sub(fade);
            let mut samples = vec![
                Duration::ZERO,
                fade_start.saturating_sub(Duration::from_millis(1)),
                fade_start,
                fade_start + Duration::from_millis(1),
                linger.saturating_sub(Duration::from_millis(1)),
                linger,
                linger + Duration::from_millis(1),
                linger + Duration::from_secs(5),
            ];
            samples.sort();
            samples.dedup();

            for elapsed in samples {
                let animating = resize_overlay_is_animating(elapsed, linger, fade);
                let delay = resize_overlay_repaint_delay(elapsed, linger, fade);
                if animating {
                    assert_eq!(
                        delay,
                        Duration::from_millis(16),
                        "linger={linger:?} fade={fade:?} elapsed={elapsed:?}: \
                         animating must always request exactly 16ms"
                    );
                } else {
                    assert_eq!(
                        delay,
                        fade_start.saturating_sub(elapsed),
                        "linger={linger:?} fade={fade:?} elapsed={elapsed:?}: \
                         opaque phase must request exactly the countdown to fade-start"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod held_pointer_button_tests {
    //! Pure-state tests
    //! for [`next_held_pointer_button`] and [`egui_button_from_windowing`],
    //! proving the window-owned held-button model this module now uses.
    //!
    //! A live `PerWindowState` cannot be constructed headlessly (its
    //! `WindowId` has no public constructor outside the real winit event
    //! loop), so these tests exercise the pure decision function directly
    //! — exactly the "structure this as pure state tests" approach. The headline property under test —
    //! "press-before-active-pane-change plus release-after-change cannot
    //! leave either pane logically held" — is now provable STRUCTURALLY,
    //! not just behaviorally: [`next_held_pointer_button`] takes no pane
    //! identity at all, so there is no parameter through which a pane
    //! switch could even influence it. The round-trip tests below confirm
    //! the press/release bookkeeping itself is still correct now that it
    //! has exactly one (window-scoped) home instead of N per-pane ones.

    use super::{HeldPress, PressOrigin, egui_button_from_windowing, next_held_pointer_button};
    use freminal_windowing::{PointerButton, PointerButtonAction};

    /// A press of `button` that began without Shift.
    fn plain_held(button: egui::PointerButton) -> HeldPress {
        HeldPress::at_press(button, egui::Modifiers::default(), PressOrigin::Terminal)
    }

    /// No modifiers held — the ordinary case.
    fn plain_modifiers() -> egui::Modifiers {
        egui::Modifiers::default()
    }

    /// Shift held, nothing else — the context-menu escape-hatch case.
    fn shift_modifiers() -> egui::Modifiers {
        egui::Modifiers {
            shift: true,
            ..egui::Modifiers::default()
        }
    }

    // ── `egui_button_from_windowing` ─────────────────────────────────

    #[test]
    fn egui_button_from_windowing_maps_all_five_variants() {
        assert_eq!(
            egui_button_from_windowing(PointerButton::Left),
            egui::PointerButton::Primary
        );
        assert_eq!(
            egui_button_from_windowing(PointerButton::Right),
            egui::PointerButton::Secondary
        );
        assert_eq!(
            egui_button_from_windowing(PointerButton::Middle),
            egui::PointerButton::Middle
        );
        // Back/Forward map to Extra1/Extra2 -- preserving
        // the existing unsupported-button fallback in `gui::mouse`'s
        // encoders, not claiming either has a native PTY button code.
        assert_eq!(
            egui_button_from_windowing(PointerButton::Back),
            egui::PointerButton::Extra1
        );
        assert_eq!(
            egui_button_from_windowing(PointerButton::Forward),
            egui::PointerButton::Extra2
        );
    }

    // ── Plain press/release round trip (no pane concept involved at all) ─

    #[test]
    fn press_then_release_of_the_same_button_round_trips_to_none() {
        let mut held = None;
        held = next_held_pointer_button(
            held,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(held, Some(plain_held(egui::PointerButton::Primary)));

        held = next_held_pointer_button(
            held,
            PointerButton::Left,
            PointerButtonAction::Released,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            held, None,
            "a release matching the currently-held button must clear it, \
             regardless of anything that happened to the (now-removed) \
             per-pane routing in between -- this function has no pane \
             parameter for such a thing to act through"
        );
    }

    #[test]
    fn press_of_a_different_button_overwrites_the_single_slot() {
        // Single-button model, matching `PreviousMouseState`'s own
        // pre-existing assumption -- not a regression introduced here.
        let mut held = Some(plain_held(egui::PointerButton::Primary));
        held = next_held_pointer_button(
            held,
            PointerButton::Right,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(held, Some(plain_held(egui::PointerButton::Secondary)));
    }

    #[test]
    fn release_of_a_button_that_is_not_currently_held_leaves_state_untouched() {
        let held = Some(plain_held(egui::PointerButton::Middle));
        let next = next_held_pointer_button(
            held,
            PointerButton::Left,
            PointerButtonAction::Released,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            next, held,
            "releasing a button that was never armed as held must not \
             clear an unrelated button's held state"
        );
    }

    #[test]
    fn release_with_nothing_held_stays_none() {
        let next = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Released,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(next, None);
    }

    // ── How the press began ─

    #[test]
    fn a_press_records_whether_shift_was_down() {
        use crate::gui::terminal::shift_override::PressShift;
        let shifted = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            shift_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(shifted.map(|h| h.shift), Some(PressShift::Held));

        let plain = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(plain.map(|h| h.shift), Some(PressShift::NotHeld));
    }

    #[test]
    fn a_release_with_different_modifiers_does_not_rewrite_how_the_press_began() {
        use crate::gui::terminal::shift_override::PressShift;
        let held = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        // A release of another button, with Shift down, leaves the left press
        // exactly as it began.
        let held = next_held_pointer_button(
            held,
            PointerButton::Middle,
            PointerButtonAction::Released,
            shift_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(held.map(|h| h.shift), Some(PressShift::NotHeld));
    }

    // ── Shift+secondary escape hatch ─

    #[test]
    fn shift_held_secondary_press_does_not_arm() {
        let held = next_held_pointer_button(
            None,
            PointerButton::Right,
            PointerButtonAction::Pressed,
            shift_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            held, None,
            "a Shift-held secondary-button press must not arm the held-button \
             state -- it is the context-menu escape hatch, not an ordinary press"
        );
    }

    #[test]
    fn non_shift_secondary_press_arms_normally() {
        // Only the SHIFTED case is special; an ordinary secondary press
        // (e.g. right-click in a mouse-aware app with no Shift held) must
        // still arm the held state exactly like any other button.
        let held = next_held_pointer_button(
            None,
            PointerButton::Right,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(held, Some(plain_held(egui::PointerButton::Secondary)));
    }

    #[test]
    fn shift_held_secondary_release_does_not_corrupt_an_unrelated_held_button() {
        // The chording scenario the doc names: Left is genuinely held (e.g.
        // the user started a left-button drag), then Shift+Right is
        // pressed (declined -- the escape hatch) and released. The
        // Right-release must not blank out Left's still-genuine held state.
        let held_after_left_press = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            held_after_left_press,
            Some(plain_held(egui::PointerButton::Primary))
        );

        let held_after_shift_right_press = next_held_pointer_button(
            held_after_left_press,
            PointerButton::Right,
            PointerButtonAction::Pressed,
            shift_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            held_after_shift_right_press,
            Some(plain_held(egui::PointerButton::Primary)),
            "the declined Shift+secondary press must leave Left's held state untouched"
        );

        let held_after_shift_right_release = next_held_pointer_button(
            held_after_shift_right_press,
            PointerButton::Right,
            PointerButtonAction::Released,
            plain_modifiers(), // modifiers may have changed by release time
            PressOrigin::Terminal,
        );
        assert_eq!(
            held_after_shift_right_release,
            Some(plain_held(egui::PointerButton::Primary)),
            "releasing the never-armed Right button must not clear Left's \
             genuinely-held state"
        );
    }

    #[test]
    fn shift_held_secondary_press_then_matching_release_is_still_a_no_op_when_nothing_else_held() {
        let held = next_held_pointer_button(
            None,
            PointerButton::Right,
            PointerButtonAction::Pressed,
            shift_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(held, None);

        let held = next_held_pointer_button(
            held,
            PointerButton::Right,
            PointerButtonAction::Released,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(
            held, None,
            "releasing a button that the escape hatch declined to arm \
              must leave the (already-None) state untouched"
        );
    }

    // ── Where the press began ─

    #[test]
    fn a_press_keeps_the_origin_it_was_given_until_its_release() {
        for origin in [PressOrigin::Terminal, PressOrigin::Chrome] {
            let held = next_held_pointer_button(
                None,
                PointerButton::Left,
                PointerButtonAction::Pressed,
                plain_modifiers(),
                origin,
            );
            assert_eq!(held.map(|h| h.origin), Some(origin));

            // The release carries whatever is under the pointer at release
            // time; it must neither rewrite the origin of another button's
            // press nor outlive its own.
            let other_released = next_held_pointer_button(
                held,
                PointerButton::Middle,
                PointerButtonAction::Released,
                plain_modifiers(),
                PressOrigin::Terminal,
            );
            assert_eq!(other_released.map(|h| h.origin), Some(origin));

            let released = next_held_pointer_button(
                held,
                PointerButton::Left,
                PointerButtonAction::Released,
                plain_modifiers(),
                PressOrigin::Terminal,
            );
            assert_eq!(released, None, "the matching release clears the press");
        }
    }

    #[test]
    fn a_new_press_takes_the_origin_of_its_own_press() {
        let chrome = next_held_pointer_button(
            None,
            PointerButton::Left,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Chrome,
        );
        let terminal = next_held_pointer_button(
            chrome,
            PointerButton::Middle,
            PointerButtonAction::Pressed,
            plain_modifiers(),
            PressOrigin::Terminal,
        );
        assert_eq!(terminal.map(|h| h.origin), Some(PressOrigin::Terminal));
    }
}

#[cfg(test)]
mod key_pass_tests {
    //! [`PerWindowState::resolve_key_pass`] resolves a window's queued key
    //! records against the egui events of the pass and hands the table to the
    //! window's terminal widget.

    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_windowing::{
        App as _, EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition,
        ModifierSide, SideModifiers, WindowId,
    };
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey};

    /// An Up arrow press, as the windowing layer reports it with Super held,
    /// that produced the pass's event at index 0.
    fn arrow_up_with_super_held() -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::ArrowUp),
            location: KeyLocation::Standard,
            logical_key: Key::Named(NamedKey::ArrowUp),
            key_without_modifiers: Key::Named(NamedKey::ArrowUp),
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers {
                super_key: ModifierSide::Left,
                ..SideModifiers::default()
            },
            emitted: EmittedEvents {
                key: Some(EventIndex::new(0)),
                ..EmittedEvents::default()
            },
            queued_at: EventIndex::new(0),
        }
    }

    /// Run one egui pass over `events` in a headless context and return the
    /// context, so `ctx.input` reports those events as the pass's raw input.
    fn context_after_pass(events: Vec<egui::Event>) -> egui::Context {
        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            events,
            ..egui::RawInput::default()
        };
        // No painter consumes this pass, so the texture deltas it carries must
        // be defused explicitly.
        ctx.run_ui(raw_input, |_| {}).drop_without_applying_deltas();
        ctx
    }

    #[test]
    fn pass_takes_the_queue_advances_the_modifiers_and_installs_the_table() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let id = WindowId::for_test(1);
        gui.on_key_record(id, arrow_up_with_super_held());

        let ctx = context_after_pass(vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: Some(egui::Key::ArrowUp),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let window = gui.windows.get_mut(&id).expect("the fixture window exists");
        assert!(!window.key_side_modifiers.super_key.is_held());

        window.resolve_key_pass(&ctx);

        assert!(
            window.pending_key_records.is_empty(),
            "the queue is taken once per pass"
        );
        assert!(
            window.key_side_modifiers.super_key.is_held(),
            "the window's modifier state advances from the record"
        );
        let table = window.terminal_widget.key_identities();
        assert_eq!(table.len(), 1, "the table covers the pass's one event");
        assert!(
            table.identity_at(0).is_some(),
            "the record resolves to the event it produced"
        );

        // A later pass of the frame finds an empty queue and no events.
        let later = context_after_pass(Vec::new());
        window.resolve_key_pass(&later);

        assert!(window.terminal_widget.key_identities().is_empty());
        assert!(
            window.key_side_modifiers.super_key.is_held(),
            "an empty pass carries the held state forward"
        );
    }
}

#[cfg(test)]
mod color_scheme_tests {
    //! [`PerWindowState::color_scheme`] resolves the effective colour scheme,
    //! and [`PerWindowState::send_color_scheme`] pushes it to every pane.

    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{Config, ThemeMode};
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_windowing::WindowId;

    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::pane_preset::test_support::{give_preset, looks, theme_events, with_presets};
    use crate::gui::test_support::gui_with_windows;

    #[test]
    fn the_effective_scheme_is_the_mode_or_the_os_preference_in_auto() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));

        for os_scheme in [ColorScheme::Dark, ColorScheme::Light] {
            win.os_color_scheme = os_scheme;
            assert_eq!(win.color_scheme(ThemeMode::Dark), ColorScheme::Dark);
            assert_eq!(win.color_scheme(ThemeMode::Light), ColorScheme::Light);
            assert_eq!(win.color_scheme(ThemeMode::Auto), os_scheme);
        }
    }

    #[test]
    fn every_pane_of_every_tab_receives_the_scheme() {
        let (gui, panes) = gui_with_windows(&Config::default(), &[3]);
        let win = gui
            .windows
            .get(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));

        win.send_color_scheme(ThemeMode::Light);

        for (id, rx) in &panes[0] {
            let events: Vec<InputEvent> = rx.try_iter().collect();
            assert!(
                matches!(
                    events.as_slice(),
                    [InputEvent::ColorSchemeUpdate(ColorScheme::Light)]
                ),
                "pane {id} got {events:?}"
            );
        }
    }

    /// A window of three tabs under `mode`: a pane whose preset sets both
    /// themes, one with no preset, and one whose preset sets only the dark
    /// theme.
    fn three_looks(
        mode: ThemeMode,
    ) -> (
        crate::gui::FreminalGui,
        Vec<crossbeam_channel::Receiver<InputEvent>>,
    ) {
        let mut config = Config::default();
        config.theme.mode = mode;
        let config = with_presets(
            config,
            &[
                (
                    "both",
                    looks(Some("dracula"), Some("solarized-light"), None),
                ),
                ("dark-only", looks(Some("dracula"), None, None)),
            ],
        );
        let (mut gui, mut windows) = gui_with_windows(&config, &[3]);
        let panes = windows.remove(0);
        give_preset(&mut gui, WindowId::for_test(1), panes[0].0, "both");
        give_preset(&mut gui, WindowId::for_test(1), panes[2].0, "dark-only");
        (gui, panes.into_iter().map(|(_, rx)| rx).collect())
    }

    #[test]
    fn an_os_change_moves_each_pane_to_its_own_palette_then_tells_the_scheme() {
        let (mut gui, panes) = three_looks(ThemeMode::Auto);
        let config = gui.config.clone();
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));

        win.follow_os_color_scheme(ColorScheme::Dark, &config, None);

        assert_eq!(std::mem::take(&mut win.follow_up), FollowUpFrame::Needed);
        let seen: Vec<_> = panes.iter().map(theme_events).collect();
        assert_eq!(
            seen,
            [
                ["theme Dracula", "scheme Dark"],
                ["theme Catppuccin Mocha", "scheme Dark"],
                ["theme Dracula", "scheme Dark"],
            ]
        );

        win.follow_os_color_scheme(ColorScheme::Light, &config, None);

        assert_eq!(win.follow_up, FollowUpFrame::Needed);
        let seen: Vec<_> = panes.iter().map(theme_events).collect();
        assert_eq!(
            seen,
            [
                ["theme Solarized Light", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
            ]
        );
    }

    #[test]
    fn an_os_change_in_a_fixed_mode_sends_no_palette() {
        let (mut gui, panes) = three_looks(ThemeMode::Dark);
        let config = gui.config.clone();
        let win = gui
            .windows
            .get_mut(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));

        win.follow_os_color_scheme(ColorScheme::Dark, &config, None);

        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);
        assert_eq!(win.os_color_scheme, ColorScheme::Dark);
        for rx in &panes {
            assert_eq!(theme_events(rx), ["scheme Dark"]);
        }
    }

    #[test]
    fn the_effective_theme_push_of_a_loaded_layout_keeps_preset_themes() {
        let (gui, panes) = three_looks(ThemeMode::Light);
        let win = gui
            .windows
            .get(&WindowId::for_test(1))
            .unwrap_or_else(|| panic!("the fixture has window 1"));

        win.send_effective_theme(&gui.config, None);

        let seen: Vec<_> = panes.iter().map(theme_events).collect();
        assert_eq!(
            seen,
            [
                ["theme Solarized Light", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
                ["theme Catppuccin Latte", "scheme Light"],
            ]
        );
    }
}
