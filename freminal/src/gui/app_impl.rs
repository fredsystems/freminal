// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::{Arc, Mutex, OnceLock};

use conv2::{ApproxFrom, ConvUtil, ValueFrom};
use egui::{self, CentralPanel, Panel, ViewportCommand};
use egui_glow::CallbackFn;
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::CommandBlocksConfig;
use freminal_common::geometry::Rect;
use freminal_common::keybindings::KeyCombo;
use freminal_common::term_name::{TermName, TermPlatform};
use freminal_notify::PlainSink;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::{GlContextState, KeypadKeyUse, PasteKeyUse, WindowId};
use tracing::{debug, error, trace, warn};

use super::actions::PendingClosePane;
use super::chrome_damage;
use super::chrome_paint::pane_border::{
    KeyboardAudience, PaneBorderInk, below_title_bar, broadcast_label,
};
use super::chrome_paint::pane_title_bar::{PaneStanding, title_bar};
use super::effective_theme::EffectiveTheme;
use super::follow_up_frame::FollowUpFrame;
use super::frame_damage;
use super::frame_drain::{
    CellPixels, DeadPaneOutcome, DrainedWindow, ViewportMemory, WindowFocus,
    WindowManipulationEvents, drain_command_finished_events, drain_frame_window_commands,
    drain_window_commands_without_frame, process_dead_panes,
};
use super::frame_wake::{FrameRequest, frame_wake};
use super::geometry_interop;
use super::hidden_sizing;
use super::hover_focus::{
    TitleBarPress, hover_focus_this_frame, panes_under_pointer, pointer_over_pane,
    record_active_pane_at_frame_end, shown_pane, title_bar_press,
};
use super::layout_ops::{PendingLayoutWindow, SourcedLayout};
use super::link_open::LinkRoute;
use super::menu_bar_visibility::MenuBarVisibility;
use super::osc99::WindowMinimized;
use super::pane_grid;
use super::pane_preset::previewing;
use super::pane_spawn_site::{PaneSpawnChoice, PaneSpawnSite, pane_spawn_choice};
use super::pane_surround::PaneSurrounds;
use super::pane_visibility;
use super::panes;
use super::panes::reflow_anchors::{follow_reflow, follow_reflows_in_tabs};
use super::pointer_motion::{
    self, PaneSnapshotInputs, PointerMotionInputs, PointerObservations,
    animation_in_flight_composed, pointer_motion_needs_repaint_decision,
    resolve_pane_under_pointer,
};
use super::program_status_watch::{
    WindowSight, drain_program_status_attention, refresh_program_status,
};
use super::published_frame_state::PanePointerPublication;
use super::renderer::gpu::WindowFill;
use super::renderer::{WindowPostRenderer, gl_facade::Gl};
use super::rendering;
use super::restored_session::{ClosingSave, LayoutOpening, LayoutSource, RestoredSession};
use super::session::{StartupSource, startup_source};
use super::settings_dispatch::option_as_alt_for;
use super::tabs::{Tab, TabManager};
use super::terminal::cursor_appearance::{
    CursorAppearance, CursorAppearanceInputs, CursorFocus, CursorVisibility, EchoState,
    ExtraCursorAppearances, cursor_focus, resolve_cursor_appearance,
};
use super::terminal::input::{
    BroadcastTarget, PaneFocus, ResetRefusal, broadcast_targets, egui_key_to_binding_key,
    egui_mods_to_binding_mods,
};
use super::terminal::middle_click::MiddleClickPasteRequest;
use super::terminal::primary_selection::PrimarySupport;
use super::terminal::shift_override::PressOrigin;
use super::terminal::widget::PaneShowOutcome;
use super::terminal::{FreminalTerminalWidget, PaneRenderCache, SplitBorderHover};
use super::view_state::{self, PasteGuardMode};
use super::viewport_effects::{FramelessHost, settle_frameless_effects};
use super::visual_preview::ShaderErrorRoute;
use super::window::PerWindowState;
use super::window_overlay::{
    KeyboardSamples, OverlayPresence, PaneSurface, PointerReach, TabDrag, TerminalHold,
    focus_pressed_surface, pointer_reach,
};
use super::{FreminalGui, PaneBorderDrag};

#[doc(hidden)]
pub mod window_bench;

/// Forget the press records of every pane of `tabs` that is not in `shown`,
/// the panes whose input the frame handled.
///
/// A pane's records (`reported_presses`, `override_presses`) are kept so the
/// release of a press pairs with it, and only a pane that handles the frame's
/// input sees that release. A pane on a tab that is not shown, or one a zoom
/// hides, handles none, so a release delivered elsewhere would leave its
/// record owing a report, and a later lone release in that pane would reach its
/// program. The program is sent the release of each press it was told of, at
/// the last position it was told, so it is not left with a button held down.
/// A pane whose records are already empty is left as it is.
fn forget_presses_of_unshown_panes(tabs: &mut TabManager, shown: &[(panes::PaneId, egui::Rect)]) {
    for tab in tabs.iter_mut() {
        let walked = tab.pane_tree.try_for_each_pane_mut(|pane| {
            let holds_presses = !pane.view_state.reported_presses.is_empty()
                || pane.view_state.override_presses.is_active()
                || pane.view_state.pending_drag_motion.is_some();
            if holds_presses && !shown.iter().any(|(id, _)| *id == pane.id) {
                let snap = pane.arc_swap.load();
                crate::gui::terminal::pty_mouse_report::release_forgotten_presses(
                    &mut pane.view_state,
                    &snap,
                    &pane.input_tx,
                    pane.life,
                );
                pane.view_state.override_presses.clear();
            }
            std::ops::ControlFlow::<()>::Continue(())
        });
        if let Err(err) = walked {
            debug!("a tab has no pane tree to forget presses in: {err}");
        }
    }
}

/// Close the window's dead panes, and when the window survives record which of
/// its panes are in the shown tab.
///
/// Closing the active tab makes a hidden tab the shown one. A hidden pane's
/// consumer may have published without a wake, so its pane is marked `Shown`
/// before any snapshot is loaded for drawing: either the consumer now wakes the
/// window, or the load sees what it published (see `pane_visibility`). A
/// revealed pane also owes the window a follow-up frame. The frame and the
/// frameless pass both run this, so they cannot disagree about it. A tab
/// switched later in a frame is covered by the syncs before the pane loop and at
/// the end of the frame.
pub(super) fn close_dead_panes_and_record_visibility(
    win: &mut PerWindowState,
    restored_session: &mut RestoredSession,
) -> DeadPaneOutcome {
    let outcome = process_dead_panes(win, restored_session);
    if outcome == DeadPaneOutcome::Continue {
        pane_visibility::sync_and_owe_follow_up(&win.tabs, &mut win.follow_up);
    }
    outcome
}

/// A window's focus and minimized state for a pass that has no frame to read
/// them from.
///
/// The windowing layer's `geometry` is live: a window moved to another
/// workspace lost focus with no frame to show it. Where it cannot tell
/// (`Unknown`, a platform that does not report it, or no geometry yet) the
/// value the last frame saw stands in.
fn frameless_window_state(
    geometry: Option<freminal_windowing::WindowGeometry>,
    cached_focus: WindowFocus,
    cached_minimized: Option<WindowMinimized>,
) -> (WindowFocus, WindowMinimized) {
    use freminal_windowing::{WindowFocusState, WindowMinimizedState};

    let geometry = geometry.unwrap_or_default();
    let focus = match geometry.focus {
        WindowFocusState::Focused => WindowFocus::Focused,
        WindowFocusState::Unfocused => WindowFocus::Unfocused,
        WindowFocusState::Unknown => cached_focus,
    };
    let minimized = match geometry.minimized {
        WindowMinimizedState::Minimized => WindowMinimized::Minimized,
        WindowMinimizedState::NotMinimized => WindowMinimized::Restored,
        WindowMinimizedState::Unknown => cached_minimized.unwrap_or(WindowMinimized::Restored),
    };
    (focus, minimized)
}

/// What `on_close_requested` should do about a window that may own an open
/// Settings window.
///
/// Pure decision over an already-computed boolean (rather than `WindowId`s
/// or `&FreminalGui` directly) so it is unit-testable without constructing
/// the windowing layer or a full `FreminalGui`.
///
/// There is no "already resolved, proceed normally" variant: the
/// `WindowUnsavedSettings` Force Close handler clears `settings_owner` to
/// `None` *before* re-issuing the window's close, so `is_owner` is already
/// `false` by the time `on_close_requested` runs again for the retry —
/// tracking a separate "confirmed" flag would be dead weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsOwnerCloseDecision {
    /// This window does not own the settings modal — no special handling.
    NotOwner,
    /// No unsaved settings edits (or none open) — close the settings window
    /// now, alongside this window.
    CloseNow,
    /// Unsaved settings edits — veto this window's close and surface the
    /// close-guard confirmation dialog.
    VetoWithPrompt,
}

/// Decide what `on_close_requested` should do about the settings window when
/// `window_id` (the window being closed) may own it.
///
/// `is_owner` is `self.settings_owner == Some(window_id)`. `has_unsaved` is
/// `self.settings_modal.has_unsaved_changes()`.
const fn settings_owner_close_decision(
    is_owner: bool,
    has_unsaved: bool,
) -> SettingsOwnerCloseDecision {
    if !is_owner {
        return SettingsOwnerCloseDecision::NotOwner;
    }
    if has_unsaved {
        return SettingsOwnerCloseDecision::VetoWithPrompt;
    }
    SettingsOwnerCloseDecision::CloseNow
}

/// Whether a pane's blink-style cursor needs the periodic ~500ms repaint
/// wake this frame.
///
/// A blinking cursor only needs to be re-rendered on a timer while it is
/// actually blinking on screen. The drawing side
/// (`terminal/widget.rs`'s `show`) resolves a [`CursorAppearance`] from the
/// DECTCEM state, echo-off, pane/window focus and the user's unfocused-cursor
/// preference, and only a [`CursorAppearance::Solid`] cursor with a blink
/// style in a [`CursorFocus::Focused`] pane honours its blink cycle; every
/// other appearance is steady. The repaint scheduler MUST gate the blink wake
/// on that same resolved appearance, or a full-screen TUI that hides the
/// cursor via DECTCEM (`\e[?25l`) — btop, htop, vim, less — keeps the default
/// blink *style* and makes the terminal wake ~2x/sec forever to redraw an
/// unchanged, cursor-hidden screen (a real idle-CPU drain). The same applies
/// to an inactive pane or an unfocused window, whose cursor is steady.
///
/// Returns `true` only when `appearance` is a solid blink-style cursor AND
/// `focus` is [`CursorFocus::Focused`].
const fn cursor_blink_wants_repaint(appearance: &CursorAppearance, focus: CursorFocus) -> bool {
    let CursorAppearance::Solid(style) = appearance else {
        return false;
    };
    let is_blink_style = matches!(
        style,
        freminal_common::cursor::CursorVisualStyle::BlockCursorBlink
            | freminal_common::cursor::CursorVisualStyle::UnderlineCursorBlink
            | freminal_common::cursor::CursorVisualStyle::VerticalLineCursorBlink,
    );
    is_blink_style && matches!(focus, CursorFocus::Focused)
}

/// The colour scheme the OS asks for, as reported to egui by the windowing
/// layer.
///
/// This reads egui's theme resolution (`RawInput::system_theme`, falling back
/// to egui's default until the OS has reported one) and never
/// `Visuals::dark_mode`: freminal overwrites the active visuals every frame
/// with a `dark_mode` derived from the palette background, so reading that back
/// would report the palette's lightness as an OS preference and flip
/// `os_color_scheme` whenever a dark-on-light or light-on-dark theme is chosen.
fn os_color_scheme(ctx: &egui::Context) -> ColorScheme {
    match ctx.theme() {
        egui::Theme::Dark => ColorScheme::Dark,
        egui::Theme::Light => ColorScheme::Light,
    }
}

/// Whether the cursor described by `inputs` needs the periodic blink wake.
///
/// The scheduler-side counterpart of the drawing side's appearance
/// resolution: it resolves the appearance through the same
/// [`resolve_cursor_appearance`] (so the DECTCEM / echo-off / focus rules have
/// one definition) and asks [`cursor_blink_wants_repaint`]. The caller builds
/// `inputs.focus` with the shared `cursor_focus`.
fn cursor_wants_blink_wake(inputs: &CursorAppearanceInputs) -> bool {
    cursor_blink_wants_repaint(&resolve_cursor_appearance(inputs), inputs.focus)
}

/// Whether any extra cursor of `snapshot` needs the periodic blink wake.
///
/// Resolved through [`ExtraCursorAppearances`], which ignores the main
/// cursor's DECTCEM and echo-off state, so a blinking extra keeps blinking
/// while the main cursor is hidden. A pane without extras never wants one.
fn extra_cursors_want_blink_wake(
    snapshot: &TerminalSnapshot,
    inputs: &CursorAppearanceInputs,
) -> bool {
    if snapshot.extra_cursors.runs.is_empty() {
        return false;
    }
    let appearances = ExtraCursorAppearances::resolve(inputs);
    snapshot
        .extra_cursors
        .runs
        .iter()
        .any(|run| cursor_blink_wants_repaint(appearances.of(run.shape), inputs.focus))
}

/// How often a focused, visible, blink-style cursor needs a frame.
const CURSOR_BLINK_WAKE_PERIOD: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether the cursor-blink gate held back a periodic wake this frame.
///
/// A diagnostic only (`FrameStats::blink_wake_suppressed`): it never changes
/// what is scheduled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlinkWakeGate {
    /// A blink-style cursor sat on the active pane over unchanged content,
    /// with no blinking text, but the cursor is not blinking on screen
    /// (hidden by DECTCEM or echo-off, or not focused), so the ~500 ms wake
    /// a blink *style* alone would once have scheduled was not requested.
    Suppressed,
    /// Any other frame.
    NotSuppressed,
}

/// What one pane asks of the frame scheduler after a frame drew it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaneRepaintNeed {
    /// The soonest the pane needs another frame for something that changes
    /// with time on its own: the text-blink tick, else the cursor-blink
    /// period. `None` when nothing in the pane animates by itself.
    ///
    /// A snapshot the pane has not drawn before is deliberately not a reason
    /// for a delay. The PTY thread requests a wake with every snapshot it
    /// publishes, and that wake arrives after any frame already running, so
    /// a snapshot published mid-frame is drawn by the frame that wake
    /// causes. A second frame asked for here would re-draw the snapshot the
    /// first one just drew and resolve to no damage.
    delay: Option<std::time::Duration>,
    blink_wake: BlinkWakeGate,
}

/// Observe `snapshot` for `render_cache`'s pane and decide what the pane asks
/// of the scheduler: the periodic wakes of a blinking cursor and of blinking
/// text.
///
/// Observes the snapshot's row epochs exactly once per pane per frame; only
/// the [`BlinkWakeGate`] diagnostic reads the result (whether the content is
/// new), because content changes are scheduled by the PTY thread, not here.
/// Comparing epoch values rather than the `Arc` pointer keeps a
/// byte-identical re-flatten in a fresh `Arc` (a cursor-blink repaint) from
/// counting as new.
fn pane_repaint_need(
    render_cache: &mut PaneRenderCache,
    snapshot: &TerminalSnapshot,
    cursor: &CursorAppearanceInputs,
    pane: PaneFocus,
) -> PaneRepaintNeed {
    let is_new_snapshot = render_cache.observe_row_epochs(&snapshot.row_epochs);
    let cursor_blinks =
        cursor_wants_blink_wake(cursor) || extra_cursors_want_blink_wake(snapshot, cursor);

    let delay = if snapshot.has_blinking_text {
        Some(view_state::TEXT_BLINK_TICK_DURATION)
    } else if cursor_blinks {
        Some(CURSOR_BLINK_WAKE_PERIOD)
    } else {
        None
    };

    let blink_style = matches!(
        cursor.style,
        freminal_common::cursor::CursorVisualStyle::BlockCursorBlink
            | freminal_common::cursor::CursorVisualStyle::UnderlineCursorBlink
            | freminal_common::cursor::CursorVisualStyle::VerticalLineCursorBlink,
    );
    let blink_wake = if pane == PaneFocus::Active
        && !is_new_snapshot
        && !snapshot.has_blinking_text
        && !cursor_blinks
        && blink_style
    {
        BlinkWakeGate::Suppressed
    } else {
        BlinkWakeGate::NotSuppressed
    };

    PaneRepaintNeed { delay, blink_wake }
}

/// Ask for the frame that presents the cleared chrome after the pointer left
/// the window from it. egui clears that hover one frame late, so the frame
/// that saw the pointer go still drew it.
fn request_settle_frame(ctx: &egui::Context) {
    ctx.request_repaint();
}

/// The damage `update()` decides for one frame of `win` over one pane
/// filling `central`, staged by the same [`stage_frame_damage`], with the
/// window remembering where the pointer was for the next frame. For tests
/// that drive the event-to-present path against the real bar.
#[cfg(test)]
pub(super) fn stage_pointer_frame_for_test(
    gui: &FreminalGui,
    win: &mut PerWindowState,
    ctx: &egui::Context,
    central: egui::Rect,
) -> freminal_windowing::FrameDamage {
    let active = win.tabs.active_tab().active_pane;
    let (decided, observed) = stage_frame_damage(
        win,
        ctx,
        &[(active, central)],
        active,
        &FrameDamageInputs {
            ui_overlay_open: false,
            active_pane_changed: false,
            border_drag_active: false,
        },
        &gui.toasts,
    );
    win.pointer_chrome = observed.pointer_chrome;
    decided
}

/// Whether pointer motion this frame must force a full present.
/// Motion only changes plain-egui-painter chrome pixels when over a
/// chrome-interactive region, or while a pane-border drag is latched (the
/// pointer may be off the sensor mid-drag). Pure so it is unit-testable.
const fn pointer_forces_full_present(
    pointer_moving: bool,
    pointer_over_chrome: bool,
    border_drag_active: bool,
) -> bool {
    pointer_moving && (pointer_over_chrome || border_drag_active)
}

/// Per-frame boolean signals [`stage_frame_damage`] needs from its caller,
/// computed earlier in `central_body` from state this function has no
/// access to (egui overlay bookkeeping, the previous-active-pane cache, the
/// border-drag latch). Grouped into a params struct to stay under clippy's
/// `too_many_arguments` threshold — [`rendering::WindowManipFlags`] is the
/// in-tree precedent for this pattern. Each field is an independent,
/// simultaneously-observable signal (per `freminal-state-representation`'s
/// bool-vs-enum rule this is the "independent simultaneous signals"
/// exemption, not a state machine), so grouping in a struct rather than
/// converting to enums is correct.
pub(super) struct FrameDamageInputs {
    /// Whether a menu/settings/context-menu-class overlay is open this
    /// frame (forces `Full`).
    pub(super) ui_overlay_open: bool,
    /// Whether the active pane changed this frame (the border highlight
    /// moved, forces `Full`).
    pub(super) active_pane_changed: bool,
    /// Whether a pane-border resize drag is currently latched.
    pub(super) border_drag_active: bool,
}

/// Observations [`stage_frame_damage`] computes alongside its
/// [`freminal_windowing::FrameDamage`] decision, needed by `central_body`
/// after that call returns: the frame-profiling duty-cycle
/// counters (gated in the caller, not here — see that function's doc), the
/// chrome-damage `ChromeSignals` staging (`central_body`, near
/// `publish_pending_chrome_signals`), and the frame-attribution diagnostic
/// block that immediately follows this frame's decision.
// struct_excessive_bools: each field is an independent yes/no observation
// this frame (window-post shader state, toast/overlay presence, per-pane
// overlay OR-accumulation) feeding two unrelated downstream decisions (the
// chrome-damage `ChromeSignals` staging and the frame-profiling duty-cycle counters) — not
// a state machine. `force_full`/`unresolved_pane` are additionally
// `#[cfg(feature = "frame-profiling")]`-gated (mirrors `FrameStats`'s own
// per-field gating in `window.rs`): they are read only by the caller's
// feature-gated counters, so a default build must not carry them at all.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct FrameDamageObservations {
    /// Whether a window-post shader is recompositing the whole window this
    /// frame. Reused as `ChromeSignals::shader_active`.
    shader_recomposites: bool,
    /// Whether a toast or the resize overlay is animating this frame.
    /// Reused as `ChromeSignals::toast_active` and by the caller's
    /// feature-gated duty-cycle counters.
    toast_active: bool,
    /// OR-accumulated across every rendered pane: whether any has an open
    /// overlay that paints above the terminal band. Reused as
    /// `ChromeSignals::foreground_overlay_open`.
    foreground_overlay_open: bool,
    /// The per-pane damage facts fed to `decide_frame_damage`, reused by the
    /// caller to compute `ChromeSignals::bell_active` and by its
    /// feature-gated duty-cycle counters.
    per_pane_damage: Vec<frame_damage::PaneDamageInput>,
    /// The active pane's per-frame damage class (`None` if the active pane
    /// could not be resolved this frame), reused by the frame-attribution
    /// diagnostic stats that follow in `central_body`.
    active_pane_damage: Option<crate::gui::renderer::PaneFrameDamage>,
    /// The per-pane popups (context menu, command-history palette) open after
    /// the panes were drawn, in layout order. Reused as
    /// `ChromeSignalInputs::pane_popups`.
    pane_popups: Vec<chrome_damage::OpenPopup>,
    /// Where the pointer was relative to the chrome this frame, kept as the
    /// next frame's previous.
    pointer_chrome: chrome_damage::PointerChrome,
}

/// Decide this frame's partial-present [`freminal_windowing::FrameDamage`], extracted
/// from `App::update`'s `central_body` closure.
///
/// ## Double-write contract — do not collapse
///
/// `win.pending_frame_damage` is written **twice** per frame, deliberately:
///
/// 1. **Here** (the caller assigns this function's return value) — the
///    PRE-composition value, decided from partial-present signals only.
/// 2. **Again**, unconditionally, by `frame_damage::compose_with_chrome_damage`
///    after `central_body` returns (near the end of `update()`) — which can
///    *upgrade* a `Partial` decided here to `Full` once the chrome-cache
///    decision is known. That decision is not available yet at this call
///    site: it needs the after-toast-render dismissible-presence sample,
///    which can only be taken once `central_body` returns.
///
/// This function returns the `FrameDamage` rather than assigning
/// `win.pending_frame_damage` itself, so write #1 stays visible at the call
/// site and is not confused with write #2. Merging the two writes into one
/// — or moving this decision to run after the composition step — silently
/// reintroduces the bug the second write exists to prevent (a `Partial`
/// frame presented while chrome pixels outside the cursor rect changed);
/// see `compose_with_chrome_damage`'s call site for the defect it fixed.
/// [`tests::pending_frame_damage_double_write_stays_distinct`] pins that the
/// pre- and post-composition values can differ, so a future collapse of
/// the two writes fails loudly.
///
/// ## `pointer_over_chrome` — do not use `is_chrome_interactive_at`
///
/// `win` was removed from `self.windows` at the top of `update()` for this
/// frame (see `self.windows.remove` there), so `FreminalGui::
/// is_chrome_interactive_at` would find no window for `window_id` and
/// always return `true`. This function has no access to `self` at all, so
/// that mistake cannot be made here structurally — but if `self` is ever
/// threaded into a future revision of this function, do not reach for that
/// method; hit-test `win`'s own published chrome rects directly, as below.
///
/// ## Feature-gated duty-cycle counter — NOT computed here
///
/// The `frame_damage_none_precomposition` counter reads this
/// function's returned `FrameDamage` directly (it no longer needs to
/// recompute "were all panes unchanged" by hand -- `decide_frame_damage`
/// itself now says so via [`freminal_windowing::FrameDamage::None`]) but is
/// recorded by the caller under its own `#[cfg(feature = "frame-profiling")]`
/// block, not inside this function (the contract is: return what
/// the counter needs and gate only the recording).
pub(super) fn stage_frame_damage(
    win: &PerWindowState,
    ctx: &egui::Context,
    pane_layout: &[(panes::PaneId, egui::Rect)],
    active_pane_id: panes::PaneId,
    inputs: &FrameDamageInputs,
    toasts: &std::cell::RefCell<super::toast::ToastStack>,
) -> (freminal_windowing::FrameDamage, FrameDamageObservations) {
    // A window-post shader recomposites the entire window every frame, so it
    // forces `Full`.
    let shader_recomposites = {
        let wpr = win
            .window_post
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        wpr.is_active() || wpr.pending_shader.is_some()
    };
    // The pane-border active-pane highlight, menu/tab-bar hover tints, and
    // other chrome are painted by the plain egui painter every frame —
    // outside the per-pane damage tracking. They only *change* pixels when
    // the active pane changes (border moves) or the pointer moves (hover).
    // Presenting only the cursor rect on such a frame would leave that
    // chrome stale, so both force `Full`.
    let pointer_moving = ctx.input(|i| i.pointer.is_moving());
    // Pointer motion only changes plain-egui-painter pixels
    // when it is over a chrome-interactive region (menu/tab-bar hover
    // tints, pane-border highlight) or an active pane-border drag is in
    // progress (the drag may have moved the pointer off the ±3px sensor
    // mid-drag). Motion purely over terminal content changes no
    // egui-painted chrome — the terminal band tracks its own hover effects
    // (gutter tint, URL cursor, scrollbar thumb) through explicit per-pane
    // damage signals. NB: `self.is_chrome_interactive_at` is UNUSABLE here
    // — `win` was removed from `self.windows` for this frame (see the
    // `self.windows.remove` at the top of `update`), so it would always
    // return `true`; hit-test the local `win` rects directly.
    let pointer_over_chrome = ctx
        .input(|i| i.pointer.latest_pos())
        .is_none_or(|pos| win.published.pointer_over_chrome(pos));
    // The frame that takes the pointer off the chrome clears a hover the
    // previous frame drew, but the pointer is outside the chrome rects by
    // then, so `pointer_over_chrome` cannot see it.
    let pointer_chrome =
        chrome_damage::PointerChrome::of(ctx.input(|i| i.pointer.latest_pos()), |pos| {
            win.published.pointer_over_chrome(pos)
        });
    let pointer_chrome_after = win.pointer_chrome.after(pointer_chrome);
    // The frame after the pointer left the chrome presents it again, so it
    // must come without further input.
    if pointer_chrome_after == chrome_damage::PointerChrome::Settling {
        request_settle_frame(ctx);
    }
    let force_full = inputs.ui_overlay_open
        || win.pointer_chrome.is_left_by(pointer_chrome)
        || shader_recomposites
        || inputs.active_pane_changed
        || pointer_forces_full_present(
            pointer_moving,
            pointer_over_chrome,
            inputs.border_drag_active,
        );
    // A toast being visible animates its own region each frame. The resize
    // overlay animates the same way — it fades out over its
    // linger window on the plain painter — so it must force a `Full`
    // present too, or a cursor-only `Partial` frame would leave the fading
    // overlay outside the damage rect stale/ghosted.
    let toast_active = win.published.resize_overlay().is_some()
        || toasts.try_borrow().is_ok_and(|stack| !stack.is_empty());
    // Inspect only the panes actually rendered this frame — the entries in
    // `pane_layout`. Under zoom, only the zoomed pane is rendered;
    // iterating the whole tree would read stale `last_frame_cursor_damage`
    // from non-rendered siblings and wrongly force `Full` every frame. The
    // per-pane -> `FrameDamage` decision itself (and its full
    // case-by-case rationale) is extracted into `decide_frame_damage`
    // so both this path and the future REPLAY path compute it
    // identically.
    let active_tab = win.tabs.active_tab();
    let mut unresolved_pane = false;
    // OR-accumulated across every rendered pane: does ANY of them have an
    // open overlay whose chrome this frame is NOT provably bounded — the
    // `Order::Foreground` context menu or command-history palette, the
    // `Order::Tooltip` URL-hover tooltip, or a search overlay whose safety
    // classification is `TooltipMayEscape`? This is the *unbounded*
    // foreground-overlay set, with bounded search as the named exception:
    // a normal (bounded) search frame no longer sets this
    // signal, because its highlight-row and popup-rect geometry already
    // joined `FrameDamage` directly (see `PaneDamageInput::search_overlay_rects`
    // and `build_bounded_damage`'s `EmptyBoundedDamage` handling in
    // `widget.rs`) rather than needing the coarse "paint everything" escape
    // hatch this signal represents. Every OTHER foreground overlay paints
    // as TAIL chrome outside the captured terminal-band range, so a REPLAY
    // frame (which reuses the stale cached tail) must not be permitted
    // while one is open, or it would vanish/ghost (fix — see
    // `ChromeSignals::foreground_overlay_open`). The URL tooltip is driven
    // by `render_cache.cached_hovered_url`, which is recomputed even under
    // a STATIONARY mouse when PTY output scrolls new content under the
    // cursor — i.e. it can change on a frame with no window input event,
    // exactly the frame a REPLAY would otherwise be chosen.
    let mut foreground_overlay_open = false;
    // Diagnostic: capture the active pane's per-frame damage class (reused
    // from the partial-present signal) for the frame-attribution stats flushed by the
    // caller; `None` if the active pane isn't resolved.
    let mut active_pane_damage: Option<crate::gui::renderer::PaneFrameDamage> = None;
    let mut per_pane_damage: Vec<frame_damage::PaneDamageInput> =
        Vec::with_capacity(pane_layout.len());
    let mut pane_popups: Vec<chrome_damage::OpenPopup> = Vec::new();
    // What was painted in and around the panes that no pane's own damage
    // covers.
    let mut painted_over_panes = win.pane_title_bars.damaged().to_vec();
    painted_over_panes.extend_from_slice(win.pane_surrounds.damaged());
    for (pane_id, _) in pane_layout {
        let Some(pane) = active_tab.pane_tree.find(*pane_id) else {
            // A pane in the layout we cannot resolve -> be safe. This also
            // aborts the `foreground_overlay_open` scan before every pane
            // has been inspected, so conservatively treat an unresolved
            // pane as if a foreground overlay were open — it already
            // forces `FrameDamage::Full` below, and the chrome decision
            // must be at least as conservative.
            unresolved_pane = true;
            foreground_overlay_open = true;
            break;
        };
        // Normal (bounded) search no longer sets this signal
        // -- its geometry already joined `FrameDamage` via
        // `PaneDamageInput::search_overlay_rects` below. Only a
        // tooltip-escaping search frame counts, alongside the other
        // genuinely-unbounded per-pane overlays. Extracted to
        // `chrome_damage::pane_forces_foreground_overlay_open` (a pure,
        // named-input decision) so this OR-scan is unit-testable without a
        // full pane tree.
        let context_menu_open = pane.view_state.context_menu_pos.is_some();
        let command_history_open = pane.view_state.command_history.is_open;
        let hints = PaneSurface::Hints.state(&pane.view_state);
        foreground_overlay_open |= chrome_damage::pane_forces_foreground_overlay_open(
            chrome_damage::PaneForegroundOverlayInputs {
                context_menu_open,
                command_history_open,
                hints,
                hover_tooltip_active: pane.render_cache.hover_tooltip_active(),
                search_overlay_safety: pane.render_cache.search_overlay_safety(),
            },
        );
        // Read after the pane was drawn, so a popup that closed during its own
        // draw pass is already absent; the chrome-damage snapshot diffs this
        // set against the previous frame's.
        pane_popups.extend(chrome_damage::OpenPopup::of_pane(
            *pane_id,
            &pane.view_state,
        ));
        if *pane_id == active_pane_id {
            active_pane_damage = Some(pane.render_cache.last_frame_cursor_damage.clone());
        }
        painted_over_panes.extend_from_slice(pane.render_cache.drop_prompt.changed());
        per_pane_damage.push(frame_damage::PaneDamageInput {
            bell_active: pane.view_state.bell_since.is_some(),
            cursor_damage: pane.render_cache.last_frame_cursor_damage.clone(),
            search_overlay_rects: pane.render_cache.search_overlay_damage_rects().to_vec(),
        });
    }
    let decided = frame_damage::decide_frame_damage(
        force_full || unresolved_pane,
        toast_active,
        &per_pane_damage,
    );
    let decided = if painted_over_panes.is_empty() {
        decided
    } else {
        frame_damage::add_logical_damage(
            decided,
            &painted_over_panes,
            ctx.pixels_per_point(),
            framebuffer_height(ctx),
        )
    };

    (
        decided,
        FrameDamageObservations {
            shader_recomposites,
            toast_active,
            foreground_overlay_open,
            per_pane_damage,
            active_pane_damage,
            pane_popups,
            pointer_chrome: pointer_chrome_after,
        },
    )
}

/// The framebuffer's height in physical pixels, worked out from egui's screen
/// rect as the terminal widget does for its own damage rects, so that both
/// flip the Y axis alike. Zero when egui has no screen rect.
fn framebuffer_height(ctx: &egui::Context) -> i32 {
    let screen_height = ctx.input(|i| i.raw.screen_rect.map_or(0.0, |r| r.max.y));
    (screen_height * ctx.pixels_per_point())
        .ceil()
        .approx_as_by::<i32, conv2::RoundToNearest>()
        .unwrap_or(0)
}

/// Per-frame boolean signals [`stage_chrome_signals`] needs from its
/// caller, computed earlier in `central_body` from state this function has
/// no access to (the style-cache comparison, the previous-active-pane
/// cache, the partial-present `stage_frame_damage` observations, DPI/focus/size
/// bookkeeping, and the chrome-damage warm-up counter). Grouped into a params
/// struct to stay under clippy's `too_many_arguments` threshold —
/// [`FrameDamageInputs`] (above, in this same file) is the in-tree
/// precedent for this pattern. Each field is an independent,
/// simultaneously-observable per-frame signal — the same "independent
/// simultaneous signals" exemption `chrome_damage::ChromeSignals` itself
/// documents, not a state machine — so grouping in a struct rather than
/// converting to enums is correct (`freminal-state-representation`).
///
/// Field names deliberately mirror the local variables at the
/// `stage_chrome_signals` call site (not `ChromeSignals`' own field names)
/// so the forwarding assignment inside `stage_chrome_signals` is a visible
/// rename, not a silent one.
#[allow(clippy::struct_excessive_bools)]
struct ChromeSignalInputs {
    /// Forwarded to `ChromeSignals::any_overlay_open`.
    ui_overlay_open: bool,
    /// Forwarded to `ChromeSignals::style_changed`.
    chrome_style_changed: bool,
    /// Forwarded to `ChromeSignals::active_pane_changed`.
    active_pane_changed: bool,
    /// Forwarded to `ChromeSignals::shader_active`.
    shader_recomposites: bool,
    /// Forwarded to `ChromeSignals::toast_active`.
    toast_active: bool,
    /// Forwarded to `ChromeSignals::size_changed`.
    chrome_size_changed: bool,
    /// Forwarded to `ChromeSignals::ppp_changed`.
    ppp_changed: bool,
    /// Forwarded to `ChromeSignals::focus_changed`.
    chrome_focus_changed: bool,
    /// Forwarded to `ChromeSignals::warming_up`.
    chrome_warming_up: bool,
    /// Forwarded to `ChromeSignals::foreground_overlay_open`.
    foreground_overlay_open: bool,
    /// Whether the menu bar drew an expanded dropdown this frame; part of the
    /// popup set behind `ChromeSignals::popup_presence_changed`.
    menu_dropdown: chrome_damage::MenuDropdown,
    /// Whether a popup opened from the tab bar was expanded when the bar was
    /// drawn; part of the same popup set.
    tab_bar_popup: chrome_damage::TabBarPopup,
    /// Whether the pointer was over a tab-bar widget with a tooltip when the
    /// bar was drawn; part of the same popup set, and a source of
    /// `ChromeSignals::foreground_overlay_open` like the pane URL tooltip.
    tab_bar_tooltip: chrome_damage::TabBarTooltip,
    /// Whether a tab was being dragged when the bar was drawn; part of the
    /// same popup set. The level itself reaches `any_overlay_open` through
    /// `ui_overlay_open`.
    tab_bar_drag: chrome_damage::TabBarDragState,
    /// The per-pane popups open this frame (see
    /// `FrameDamageObservations::pane_popups`); part of the popup set behind
    /// `ChromeSignals::popup_presence_changed`.
    pane_popups: Vec<chrome_damage::OpenPopup>,
    /// Whether the menu bar drew its recording dot this frame, as sampled right
    /// after the bar was drawn; diffed into
    /// `ChromeSignals::recording_dot_changed`.
    recording_dot: chrome_damage::RecordingDot,
}

/// Stage this frame's [`chrome_damage::ChromeTabSnapshot`] and the
/// [`chrome_damage::ChromeSignals`] it partly feeds, extracted from
/// `App::update`'s `central_body` closure.
///
/// Returns both values rather than assigning them: the caller is
/// responsible for committing the returned snapshot as next frame's diff
/// baseline ([`PerWindowState::commit_chrome_snapshot`]) and for handing the
/// returned `ChromeSignals` to
/// `PublishedChromeState::publish_pending_chrome_signals` — the final
/// `ChromeDamage` decision additionally needs the after-toast-render
/// dismissible-presence sample, which can only be taken once
/// `central_body` returns (the toast overlay renders after it), so this
/// function only stages the signals; it does not decide or publish
/// anything. This mirrors [`stage_frame_damage`]'s "return, don't mutate"
/// shape for the same reason: keeping both writes visible at the
/// call site.
///
/// `snapshot` arrives with its `tab_bar` and `layout` already filled and every
/// other field stale: it is the window's spare snapshot, recycled so a frame
/// allocates none of these buffers (see
/// [`PerWindowState::take_chrome_snapshot_buffers`]). This function overwrites
/// the rest in place.
///
/// Its `tab_bar` is what the tab bar showed when it was drawn this frame
/// (see [`chrome_damage::TabBarSample`]), not a fresh read of the tabs: the
/// window-command drain rewrites tab titles and bells after the bar is drawn,
/// and diffing the post-drain state would report the change on the frame that
/// still showed the old label while the frame that finally draws it reports
/// nothing. `bell_active` folds `per_pane_damage` (already a parameter, so no
/// re-evaluation risk). Its `layout` is where the bars and the terminal band
/// were laid out this frame; a difference from last frame's moves every pane,
/// so it feeds `pane_layout_changed` (see [`chrome_damage::ChromeLayoutSample`]).
fn stage_chrome_snapshot(
    win: &PerWindowState,
    mut snapshot: chrome_damage::ChromeTabSnapshot,
    pane_layout: &[(panes::PaneId, egui::Rect)],
    zoomed_pane: Option<panes::PaneId>,
    per_pane_damage: &[frame_damage::PaneDamageInput],
    inputs: &ChromeSignalInputs,
) -> (
    chrome_damage::ChromeTabSnapshot,
    chrome_damage::ChromeSignals,
) {
    snapshot.pane_ids.clear();
    snapshot
        .pane_ids
        .extend(pane_layout.iter().map(|(id, _)| *id));
    snapshot.zoomed_pane = zoomed_pane;
    snapshot.broadcast_input = win.tabs.active_tab().broadcast_input;
    snapshot.popups.refill(
        inputs.menu_dropdown,
        inputs.tab_bar_popup,
        inputs.tab_bar_tooltip,
        inputs.tab_bar_drag,
        win.renaming_tab,
        &inputs.pane_popups,
    );
    snapshot.bell_flash = bell_flash_of(per_pane_damage);
    snapshot.recording_dot = inputs.recording_dot;
    let chrome_tab_diff =
        chrome_damage::diff_tab_snapshots(&win.prev_chrome_tab_snapshot, &snapshot);

    let chrome_signals = chrome_signals_of(inputs, per_pane_damage, chrome_tab_diff);

    (snapshot, chrome_signals)
}

/// The bell-flash state a frame records: `Active` when any rendered pane still
/// has its flash set.
fn bell_flash_of(per_pane_damage: &[frame_damage::PaneDamageInput]) -> chrome_damage::BellFlash {
    if per_pane_damage.iter().any(|p| p.bell_active) {
        chrome_damage::BellFlash::Active
    } else {
        chrome_damage::BellFlash::Idle
    }
}

/// The [`chrome_damage::ChromeSignals`] of a frame: its own per-frame inputs
/// plus the rows `chrome_tab_diff` reports from the snapshot comparison.
fn chrome_signals_of(
    inputs: &ChromeSignalInputs,
    per_pane_damage: &[frame_damage::PaneDamageInput],
    chrome_tab_diff: chrome_damage::ChromeTabSnapshotDiff,
) -> chrome_damage::ChromeSignals {
    chrome_damage::ChromeSignals {
        any_overlay_open: inputs.ui_overlay_open,
        style_changed: inputs.chrome_style_changed,
        active_pane_changed: inputs.active_pane_changed,
        tab_set_changed: chrome_tab_diff.tab_set_changed,
        tab_title_changed: chrome_tab_diff.tab_title_changed,
        pane_layout_changed: chrome_tab_diff.pane_layout_changed,
        broadcast_state_changed: chrome_tab_diff.broadcast_state_changed,
        shader_active: inputs.shader_recomposites,
        bell_active: per_pane_damage.iter().any(|p| p.bell_active),
        toast_active: inputs.toast_active,
        size_changed: inputs.chrome_size_changed,
        ppp_changed: inputs.ppp_changed,
        focus_changed: inputs.chrome_focus_changed,
        warming_up: inputs.chrome_warming_up,
        // A tab-bar tooltip is unbounded chrome over the terminal band, like
        // the pane URL tooltip, so it joins the same signal.
        foreground_overlay_open: inputs.foreground_overlay_open
            || inputs.tab_bar_tooltip == chrome_damage::TabBarTooltip::MayShow,
        popup_presence_changed: chrome_tab_diff.popup_presence_changed,
        bell_flash_cleared: chrome_tab_diff.bell_flash_cleared,
        recording_dot_changed: chrome_tab_diff.recording_dot_changed,
    }
}

/// Whether everything this frame observes of the chrome, other than the tab
/// bar, equals what the previous snapshot recorded: the one comparison that
/// decides a frame can skip building, diffing and committing a snapshot.
///
/// Compares the same values [`stage_chrome_snapshot`] would write into a new
/// snapshot, field for field: the previous snapshot is destructured without a
/// `..`, so a field added to [`chrome_damage::ChromeTabSnapshot`] is a compile
/// error here until it is compared (or, like `tab_bar`, deliberately left to
/// the caller). `tab_bar` is not compared here: the caller establishes it
/// through [`chrome_damage::ChromeSnapshotStart::TabBarUnchanged`], which
/// means the live tabs equal the previous snapshot's tab-bar sample.
///
/// Every comparison is exact equality of an observed value with the recorded
/// one, so a changed value always fails it; the only effect of a mismatch is
/// that the caller takes the full path. There is deliberately no change
/// counter standing in for any of these comparisons.
fn chrome_snapshot_unchanged(
    win: &PerWindowState,
    pane_layout: &[(panes::PaneId, egui::Rect)],
    central_rect: egui::Rect,
    zoomed_pane: Option<panes::PaneId>,
    per_pane_damage: &[frame_damage::PaneDamageInput],
    inputs: &ChromeSignalInputs,
) -> bool {
    let chrome_damage::ChromeTabSnapshot {
        tab_bar: _,
        pane_ids,
        zoomed_pane: previous_zoomed_pane,
        layout,
        broadcast_input,
        popups,
        bell_flash,
        recording_dot,
    } = &win.prev_chrome_tab_snapshot;
    pane_ids
        .iter()
        .copied()
        .eq(pane_layout.iter().map(|(id, _)| *id))
        && *previous_zoomed_pane == zoomed_pane
        && layout.still_lays_out(win.published.chrome_head_rects(), central_rect, pane_layout)
        && *broadcast_input == win.tabs.active_tab().broadcast_input
        && popups.still_open(
            inputs.menu_dropdown,
            inputs.tab_bar_popup,
            inputs.tab_bar_tooltip,
            inputs.tab_bar_drag,
            win.renaming_tab,
            &inputs.pane_popups,
        )
        && *bell_flash == bell_flash_of(per_pane_damage)
        && *recording_dot == inputs.recording_dot
}

/// Stage this frame's chrome signals from the frame's start (see
/// [`chrome_damage::ChromeSnapshotStart`]) and leave the window's baseline
/// snapshot describing this frame.
///
/// When the tab bar was unchanged and [`chrome_snapshot_unchanged`] holds, the
/// new snapshot would equal the baseline: the snapshot comparison reports no
/// row, and committing it would replace the baseline with an equal one. So
/// neither is done, the spare is not touched, and the signals are the frame's
/// own inputs with an all-quiet comparison. In every other case the snapshot is
/// built, compared and committed through [`stage_chrome_snapshot`], exactly as
/// before.
fn stage_chrome_frame(
    win: &mut PerWindowState,
    start: chrome_damage::ChromeSnapshotStart,
    pane_layout: &[(panes::PaneId, egui::Rect)],
    central_rect: egui::Rect,
    zoomed_pane: Option<panes::PaneId>,
    per_pane_damage: &[frame_damage::PaneDamageInput],
    inputs: &ChromeSignalInputs,
) -> chrome_damage::ChromeSignals {
    let mut snapshot = match start {
        chrome_damage::ChromeSnapshotStart::TabBarUnchanged => {
            if chrome_snapshot_unchanged(
                win,
                pane_layout,
                central_rect,
                zoomed_pane,
                per_pane_damage,
                inputs,
            ) {
                return chrome_signals_of(
                    inputs,
                    per_pane_damage,
                    chrome_damage::ChromeTabSnapshotDiff::default(),
                );
            }
            let mut snapshot = win.take_chrome_snapshot_buffers();
            snapshot
                .tab_bar
                .clone_from(&win.prev_chrome_tab_snapshot.tab_bar);
            snapshot
        }
        chrome_damage::ChromeSnapshotStart::TabBarSampledIntoSpare => {
            win.take_chrome_snapshot_buffers()
        }
    };
    snapshot
        .layout
        .refill(win.published.chrome_head_rects(), central_rect, pane_layout);
    let (snapshot, signals) = stage_chrome_snapshot(
        win,
        snapshot,
        pane_layout,
        zoomed_pane,
        per_pane_damage,
        inputs,
    );
    win.commit_chrome_snapshot(snapshot);
    signals
}

/// [`stage_chrome_snapshot`] for a caller that has a tab-bar sample and a
/// layout sample but no recycled snapshot: the samples are placed in a fresh
/// one. Only the tests build their samples this way; `update()` fills the
/// window's spare snapshot in place instead.
#[cfg(test)]
fn stage_chrome_signals(
    win: &PerWindowState,
    drawn_tab_bar: chrome_damage::TabBarSample,
    drawn_layout: chrome_damage::ChromeLayoutSample,
    pane_layout: &[(panes::PaneId, egui::Rect)],
    zoomed_pane: Option<panes::PaneId>,
    per_pane_damage: &[frame_damage::PaneDamageInput],
    inputs: &ChromeSignalInputs,
) -> (
    chrome_damage::ChromeTabSnapshot,
    chrome_damage::ChromeSignals,
) {
    stage_chrome_snapshot(
        win,
        chrome_damage::ChromeTabSnapshot {
            tab_bar: drawn_tab_bar,
            layout: drawn_layout,
            ..chrome_damage::ChromeTabSnapshot::default()
        },
        pane_layout,
        zoomed_pane,
        per_pane_damage,
        inputs,
    )
}

/// Which pane(s), if any, in `active_tab` currently have an
/// in-progress selection drag (`ViewState::selection.is_selecting`) —
/// extracted out of [`App::pointer_motion_needs_repaint`]'s body purely to keep that method under clippy's
/// `too_many_lines` limit; it has no independent reason to be
/// unit-testable (`Tab`/`PaneTree`/`Pane` cannot be constructed headlessly
/// either way).
///
/// `PaneError::InvalidState` (empty tree) is a bug state that should never
/// happen in normal operation -- conservative `Multiple` (forces
/// unconditionally) on `Err`, mirroring the old `any_selecting`'s
/// conservative-true-on-`Err`.
fn classify_selecting_panes(active_tab: &Tab) -> pointer_motion::SelectingPanes {
    active_tab
        .pane_tree
        .iter_panes()
        .map_or(pointer_motion::SelectingPanes::Multiple, |panes| {
            let mut selecting = panes
                .iter()
                .filter(|pane| pane.view_state.selection.is_selecting);
            match (selecting.next(), selecting.next()) {
                (None, _) => pointer_motion::SelectingPanes::None,
                (Some(pane), None) => pointer_motion::SelectingPanes::One(pane.id),
                (Some(_), Some(_)) => pointer_motion::SelectingPanes::Multiple,
            }
        })
}

/// Resolve ONE pointer position to a
/// [`pointer_motion::PointerObservation`] against `active_tab`'s current
/// layout. Extracted out of [`App::pointer_motion_needs_repaint`]'s body
/// so the previous and current positions are resolved
/// by the IDENTICAL code path, called twice, rather than once per position
/// inline; also keeps that method under clippy's `too_many_lines` limit.
///
/// `central_rect`/`split_layout` are now supplied by the
/// caller rather than recomputed here — `pointer_motion_needs_repaint`
/// resolves the split/zoom layout exactly ONCE per `CursorMoved` call and
/// borrows it for both the previous and current position, rather than each
/// of the two calls to this function independently re-running
/// `PaneTree::layout`. `central_rect` being `None` (no frame has published
/// one yet) resolves to [`pointer_motion::PointerObservation::no_pane`]
/// unconditionally — the top-level `pointer_pane_unresolved` term already
/// forces conservatively for that case, so this need not distinguish it
/// further.
///
/// `command_blocks` feeds [`PaneSnapshotInputs::gutter_eligible`], computed
/// here at the pane-lookup boundary (this function has `self.config` in
/// scope via its caller) alongside `snap.active_screen`/
/// `snap.command_blocks` — neither this function nor
/// [`resolve_pane_under_pointer`] takes a `bool` for this
/// (`freminal-state-representation` forbids bool parameters outright); the
/// caller passes the config section itself, and the eligibility bool is
/// computed inline in the per-pane lookup closure below, then folded into
/// the [`PaneSnapshotInputs::gutter_eligible`] field the pure resolution
/// chain reads.
///
/// Mirrors `update()`'s own zoomed-vs-split layout choice exactly — see
/// [`resolve_pane_under_pointer`]'s doc for why getting this wrong would
/// hit-test against panes not actually rendered full-size this frame.
fn resolve_pointer_observation_for(
    win: &PerWindowState,
    active_tab: &Tab,
    command_blocks: &CommandBlocksConfig,
    central_rect: Option<egui::Rect>,
    split_layout: &[(panes::PaneId, Rect)],
    pos: egui::Pos2,
) -> pointer_motion::PointerObservation {
    let Some(central_rect) = central_rect else {
        return pointer_motion::PointerObservation::no_pane();
    };
    let point = geometry_interop::point_from_egui(pos);

    resolve_pane_under_pointer(
        point,
        geometry_interop::rect_from_egui(central_rect),
        active_tab.zoomed_pane,
        split_layout,
        |pane_id| {
            active_tab.pane_tree.find(pane_id).map(|pane| {
                let snap = pane.arc_swap.load();
                // One lookup serves both the geometry and the hover targets.
                let published = win.published.pane_pointer_publication(pane_id);
                let geometry = published
                    .and_then(PanePointerPublication::report_inputs)
                    .map(|inputs| pointer_motion::PanePositionGeometry {
                        terminal_rect: geometry_interop::rect_from_egui(inputs.terminal_rect),
                        cell_width: inputs.cell_size.x,
                        cell_height: inputs.cell_size.y,
                        scrollbar_hit_rect: inputs
                            .scrollbar_hit_rect
                            .map(geometry_interop::rect_from_egui),
                    });
                let gutter_config_active = command_blocks.enabled
                    && command_blocks.gutter != freminal_common::config::GutterPosition::Off;
                PaneSnapshotInputs {
                    has_urls: snap.has_urls,
                    gutter_eligible: gutter_config_active
                        && snap.active_screen == BufferType::Primary
                        && !snap.command_blocks.is_empty(),
                    geometry,
                    hover_targets: published.and_then(PanePointerPublication::hover_targets),
                }
            })
        },
    )
}

/// Resolve BOTH the previous and current pointer
/// position against the SAME split/zoom layout, computed exactly ONCE.
/// Extracted out of [`App::pointer_motion_needs_repaint`]'s body purely to
/// keep that method under clippy's `too_many_lines` limit — it has no
/// independent reason to be unit-testable (`PerWindowState`/`Tab` cannot be
/// constructed headlessly either way; the pure resolution chain itself is
/// [`resolve_pane_under_pointer`]).
///
/// # One layout computation, not two
///
/// Before this extraction, `resolve_pointer_observation_for` was called
/// twice — once per position — and each call independently ran
/// `PaneTree::layout`. This function computes the layout ONCE and passes
/// the same borrowed `Vec` to both resolutions.
///
/// # A layout error forces, it does not silently empty
///
/// `PaneTree::layout` returning `Err` (an empty tree — a bug state) is NOT
/// silently substituted with an empty layout, which would resolve every
/// position to the legitimately-quiet `no_pane`/Outside and could
/// therefore suppress. Instead both endpoints become
/// [`pointer_motion::PointerObservation::unresolved`] (`Unknown`), which
/// `unknown_geometry_force` turns into an unconditional force at the call
/// site.
///
/// # Named [`PointerObservations`], not a same-typed tuple
///
/// Returns [`PointerObservations`] (`previous`/`current` named fields)
/// rather than `(PointerObservation, PointerObservation)` — see that
/// type's doc for why a bare tuple of two identically-typed values is a
/// swap risk this composition site and its caller both eliminate by using
/// field names instead of positional order.
fn resolve_pointer_observations(
    win: &PerWindowState,
    active_tab: &Tab,
    command_blocks: &CommandBlocksConfig,
    positions: freminal_windowing::PointerMotionPositions,
) -> PointerObservations {
    let central_rect = win.published.cached_central_rect();
    let layout_result: Result<Vec<(panes::PaneId, Rect)>, ()> = match central_rect {
        None => Ok(Vec::new()),
        Some(_) if active_tab.zoomed_pane.is_some() => Ok(Vec::new()),
        Some(rect) => active_tab
            .pane_tree
            .layout(geometry_interop::rect_from_egui(rect))
            .map_err(|_| ()),
    };

    match layout_result {
        Err(()) => {
            let unresolved = pointer_motion::PointerObservation::unresolved();
            PointerObservations {
                previous: unresolved,
                current: unresolved,
            }
        }
        Ok(split_layout) => {
            let current = resolve_pointer_observation_for(
                win,
                active_tab,
                command_blocks,
                central_rect,
                &split_layout,
                positions.current,
            );
            let previous = positions.previous.map_or(current, |pos| {
                resolve_pointer_observation_for(
                    win,
                    active_tab,
                    command_blocks,
                    central_rect,
                    &split_layout,
                    pos,
                )
            });
            PointerObservations { previous, current }
        }
    }
}

impl freminal_windowing::App for FreminalGui {
    /// Called when a window is created.
    ///
    /// For the first window, consumes `initial_state` to get the pre-spawned
    /// tab and widget.  For subsequent windows, spawns a fresh PTY tab.
    // Window creation handles two distinct paths (first window with pre-spawned state vs
    // subsequent windows with fresh PTY) that share no logic — splitting would not reduce
    // coupling and would obscure the flow.
    #[allow(clippy::too_many_lines)]
    fn on_window_created(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
        inner_size: (u32, u32),
    ) {
        // ── Settings window ──────────────────────────────────────────────────
        if self.pending_settings_window {
            self.pending_settings_window = false;
            self.settings_window_id = Some(window_id);
            // `settings_owner` already holds the *terminal* window that
            // requested this settings window (set by the menu/keybind
            // action before `handle.create_window()` was called). Do NOT
            // overwrite it with this settings window's own id here — doing
            // so used to make `settings_owner == settings_window_id`
            // always, which broke the owning-window-close guard (the
            // guard compares `settings_owner` against a real
            // terminal window id, which could then never match) and the
            // "Test Paste" routing / os_color_scheme lookup, both of which key
            // off `settings_owner` to find the owning terminal window.
            // Don't create a PerWindowState — the settings window renders
            // only the settings UI via show_standalone().
            self.register_settings_fonts(ctx);
            return;
        }

        let os_scheme = os_color_scheme(ctx);

        if let Some(initial) = self.initial_state.take() {
            // Start the periodic session auto-save timer, bound to the first
            // window's repaint handle so it can wake the (otherwise sleeping)
            // event loop when a save is due.  Spawned exactly once, here at
            // first-window creation.
            self.spawn_session_autosave_timer(Arc::clone(&initial.repaint_handle));

            // First window — spawn the initial PTY tab now, or if a
            // startup layout/session-restore applies, delegate to the
            // layout machinery (which will build the tabs itself and
            // avoid a throwaway PTY spawn).
            if self.will_layout_or_restore_apply() {
                self.create_first_window_from_layout_or_restore(
                    window_id,
                    ctx,
                    handle,
                    inner_size,
                    os_scheme,
                    initial.repaint_handle,
                    initial.window_post,
                );
            } else {
                self.create_first_window_with_default_pty(
                    window_id,
                    ctx,
                    handle,
                    inner_size,
                    os_scheme,
                    initial.repaint_handle,
                    initial.window_post,
                );
            }
        } else {
            // Subsequent window — check if a layout window is waiting, otherwise
            // spawn a default single-pane PTY tab.
            if !self.pending_layout_windows.is_empty() {
                // The layout's panes carry the clipboard backend's answers,
                // so ask before building them, as a window with one default
                // pane does.
                self.observe_clipboard_backend(handle, None);
                if let Some(cmds) = self.build_window_from_pending_layout(
                    window_id,
                    ctx,
                    Some(handle.event_loop_proxy()),
                    inner_size,
                    os_scheme,
                    None,
                ) {
                    self.inject_layout_commands(&cmds);
                }
                return;
            }

            // Subsequent window — spawn a new PTY tab.
            let theme = self.shown_theme(os_scheme);
            rendering::set_egui_options(
                ctx,
                &theme.palette,
                self.config.ui.background_opacity,
                &self.gui_theme,
            );

            let repaint_handle = Arc::new(OnceLock::new());
            let proxy = handle.event_loop_proxy();
            let _ = repaint_handle.set((proxy, window_id));

            let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
            // A pane retired after `update()` returned must still get a
            // draining frame.
            window_post
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .wake_window_on_retire(Arc::clone(&repaint_handle));

            let terminal_widget = self.new_terminal_widget_or_exit(ctx);
            let (cell_w, cell_h) = terminal_widget.cell_size();
            let initial_size =
                Self::compute_initial_size(inner_size.0, inner_size.1, cell_w, cell_h);

            // The new pane's capabilities carry the clipboard backend's
            // answers, so ask before spawning it.
            self.observe_clipboard_backend(handle, None);

            let pane_id = self
                .pane_id_gen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .next_id();

            match super::pty::spawn_pty_tab(
                &self.args,
                self.config.scrollback.limit,
                self.pane_initial_state(theme),
                &repaint_handle,
                initial_size,
                super::pty::PtyTabConfig {
                    spawn: self.new_window_spawn_choice(),
                    cwd: None,
                    shell_override: self.pane_shell(None),
                    extra_env: None,
                    term: TermName::resolve(&self.config.shell, TermPlatform::current(), None),
                    recording_swap: self.recording_swap.clone(),
                    recording_pane_id: pane_id.raw().try_into().unwrap_or(u32::MAX),
                    term_program: super::pty::term_program_from_config(
                        &self.config.shell_integration,
                    ),
                    sudo_terminfo: super::pty::sudo_terminfo_from_config(
                        &self.config.shell_integration,
                    ),
                },
            ) {
                Ok(channels) => {
                    let pane = panes::Pane::from_channels(
                        pane_id,
                        channels,
                        Arc::clone(&window_post),
                        "Terminal".to_owned(),
                        super::pane_preset::PanePreset::default(),
                    );
                    let tab_id = super::tabs::TabId::first();
                    let tab = Tab::new(tab_id, pane);

                    // Copy shader from config if present.
                    let shader_src = self
                        .config
                        .shader
                        .path
                        .as_ref()
                        .and_then(|p| std::fs::read_to_string(p).ok());
                    if let Some(src) = shader_src
                        && let Ok(mut wpr) = window_post.lock()
                    {
                        wpr.pending_shader = Some(Some(src));
                    }

                    // Copy bg image if present.
                    let bg_path = self.config.ui.background_image.clone();
                    if bg_path.is_some()
                        && let Ok(panes_list) = tab.pane_tree.iter_panes()
                    {
                        for p in panes_list {
                            if let Ok(mut rs) = p.render_state.lock() {
                                rs.set_pending_bg_image(bg_path.clone());
                            }
                        }
                    }

                    let win = Self::new_per_window_state(
                        tab,
                        terminal_widget,
                        os_scheme,
                        window_post,
                        repaint_handle,
                    );
                    self.insert_terminal_window(window_id, win);

                    self.emit_window_create_recording(window_id, inner_size);
                }
                Err(e) => {
                    error!("Failed to spawn PTY for new window: {e:#}");
                    self.push_error_toast(
                        "Failed to open new window",
                        Some(super::spawn_error::describe_spawn_error(&e).detail),
                    );
                    // No frame follows this callback by itself.
                    self.wake_toast_displays(handle);
                }
            }
        }
    }

    /// Called when a window close is requested.
    ///
    /// Removes the window's state — its PTY threads will be dropped when
    /// the channels close. Returns `false` to veto the close: either the
    /// settings modal has unsaved edits to confirm (this window's own
    /// close, or the owning terminal window's), or the window
    /// has a running foreground command pending confirmation.
    fn on_close_requested(&mut self, window_id: WindowId) -> bool {
        // Consume this window's membership in an in-flight `QuitAll` batch,
        // if any -- unconditionally, up front, regardless of
        // which branch below ultimately resolves this call. That is what
        // makes membership self-clearing rather than sticky: a LATER,
        // independent close of this same window (e.g. after the user
        // resolves a guard dialog this very call opened) finds no entry
        // here and is judged as an ordinary single-window close.
        let in_quit_all_batch = self.quit_all_pending.remove(&window_id);

        // Settings window closed (via OS close button).
        if self.settings_window_id == Some(window_id) {
            // Consult the unsaved-changes guard.  When dirty, the modal
            // surfaces a confirm prompt on its next frame; veto the OS close
            // so the window stays open long enough for the user to decide.
            if !self.settings_modal.request_close() {
                return false;
            }
            self.settings_modal.is_open = false;
            // Veto the OS close and let the Settings window's own next
            // `update()` close it through the self-close branch, the same
            // route the owning window's `CloseNow` takes below. That branch
            // has the `WindowHandle` this function lacks, and runs
            // `end_settings_session`: with a clean draft a debounced value
            // can still differ from the committed config on screen (commit
            // A, let B settle, retype A, close), and that has to be
            // reverted.
            if let Some((proxy, _)) = self.windows.values().find_map(|w| w.repaint_handle.get()) {
                proxy.request_repaint(window_id);
                // A hidden Settings window may not get that update for a
                // while, and its owner may be asking about the edit.
                if let Some(owner) = self.settings_owner {
                    proxy.request_repaint(owner);
                }
                return false;
            }
            // No terminal window is left to wake the Settings window from.
            // Nothing remains on screen to revert, so close it directly.
            self.settings_window_id = None;
            self.settings_owner = None;
            self.persist_window_state();
            return true;
        }
        // If this window owns an open Settings window, decide what to do
        // about it before this window closes (the settings
        // window used to be orphaned — left open with its internal `is_open`
        // flag force-cleared but the actual OS window never told to close,
        // freezing it, and never counted against the "all windows closed"
        // quit check).
        match settings_owner_close_decision(
            self.settings_owner == Some(window_id),
            self.settings_modal.has_unsaved_changes(),
        ) {
            SettingsOwnerCloseDecision::NotOwner => {}
            SettingsOwnerCloseDecision::CloseNow => {
                self.settings_modal.is_open = false;
                self.settings_owner = None;
                // Nothing else will wake the settings window once its owner
                // is gone — force a repaint so its own next `update()` call
                // notices `is_open == false` and closes the OS window
                // itself via the existing self-close path (see `update()`'s
                // settings-window branch).
                if let Some(sid) = self.settings_window_id
                    && let Some((proxy, _)) = self
                        .windows
                        .get(&window_id)
                        .and_then(|w| w.repaint_handle.get())
                {
                    proxy.request_repaint(sid);
                }
            }
            SettingsOwnerCloseDecision::VetoWithPrompt => {
                if let Some(win) = self.windows.get_mut(&window_id) {
                    win.consent.open_close(super::consent::ClosePrompt {
                        scope: super::close_guard::CloseScope::WindowUnsavedSettings,
                        running: Vec::new(),
                    });
                }
                return false;
            }
        }

        // Close-on-running-command guard; see `guard_window_close`.
        let origin = if in_quit_all_batch {
            super::close_guard::WindowCloseOrigin::QuitAll
        } else {
            super::close_guard::WindowCloseOrigin::Window
        };
        if self.guard_window_close(window_id, origin)
            == super::close_guard::WindowCloseGuard::Vetoed
        {
            return false;
        }

        // Auto-save session before the last terminal window is removed.
        // We check *before* remove so we still have access to the window's tabs.
        //
        // Saving is independent of `restore_last_session` — the flag only
        // controls whether the saved session is *applied* on next launch.
        // Saving keeps `last_session.toml` fresh so users can toggle the flag
        // on at any time and get their real last session back, rather than
        // whatever stale state happened to be on disk when they last had the
        // flag enabled.
        //
        // `maybe_auto_save_session` skips the write when nothing changed since
        // the periodic timer last persisted, and skips entirely for ad-hoc
        // command launches (`freminal -- vim foo`).  In the common case the
        // periodic save already wrote the current state, so this shutdown call
        // is a no-op — by design, so we no longer depend on a write surviving
        // an abrupt teardown.
        // Skipped when a `QuitAll` is in flight: that path
        // already wrote the complete multi-window topology up front, before
        // any window was removed from `self.windows`. Without this guard,
        // this per-window check re-fires as each subsequent window in the
        // same batch reaches "I'm the last one left" against a `self.windows`
        // that has been shrinking one close at a time, overwriting the
        // correct save with a series of progressively smaller ones — the
        // exact bug `QuitAll` exists to fix. See `quit_all_windows` in
        // `close_guard.rs`.
        let remaining_terminal_windows = self
            .windows
            .keys()
            .filter(|&&wid| Some(wid) != self.settings_window_id)
            .count();
        if remaining_terminal_windows == 1
            && !in_quit_all_batch
            && self.closing_save() == ClosingSave::Write
        {
            self.maybe_auto_save_session(None);
        }

        // Capture geometry of every still-open terminal window (including
        // the one being closed) into `window_state.main_windows`, with the
        // closing window first so it seeds the primary window on next
        // launch.  Persist unconditionally — this is independent of
        // `restore_last_session`.
        self.snapshot_main_window_geometry(Some(window_id));
        self.persist_window_state();

        // Drop the window's state (its panes retire their GL renderers) but
        // keep the handles to destroy the window's remaining GL state: this
        // call has no GL context current, `on_window_destroying` will.
        // Stop the OSC 99 wake-up targeting the closing window.
        self.notify_wake.unregister(window_id);
        // Before the removal: its last layout can only be read from the map.
        self.record_window_closing(window_id);
        if let Some(win) = self.windows.remove(&window_id) {
            self.closing_window_gl
                .insert(window_id, win.into_gl_teardown());
        }

        true
    }

    /// A requested frame did not arrive: do the work that must not wait for it.
    ///
    /// A thin shim over [`FreminalGui::withheld_frame_pass`]: it adds what needs
    /// the concrete [`WindowHandle`](freminal_windowing::WindowHandle), the
    /// OSC 99 focus requests (frame-free: they switch panes and raise a window,
    /// which may request a repaint of this window, one-shot and user-initiated)
    /// and the window's live focus and minimized state, and passes the live
    /// desktop-notification destination.
    fn on_frame_withheld(
        &mut self,
        window_id: WindowId,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        // First, as `update()` does before it looks at the window.
        self.drain_osc99_focus_requests(handle);
        let geometry = handle.window_geometry(window_id);
        self.withheld_frame_pass(
            window_id,
            geometry,
            handle,
            std::time::Instant::now(),
            Self::live_system_sink,
        );
        // The pass drained OSC 52 queries without a handle to request their
        // reads with.
        self.request_withheld_clipboard_work(window_id, handle);
    }

    /// The answer to a clipboard read the GUI asked for: the reply to an OSC 52
    /// query, or a paste the user asked for. See [`super::clipboard_reads`].
    fn on_clipboard_read(
        &mut self,
        window_id: WindowId,
        token: freminal_windowing::ReadToken,
        _kind: freminal_windowing::SelectionKind,
        outcome: freminal_windowing::ReadOutcome,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        self.finish_clipboard_read(window_id, token, outcome, handle);
    }

    /// The result of a clipboard write the GUI started: the answer to a kitty
    /// clipboard write (`OSC 5522`). See [`super::kitty_clipboard`].
    fn on_clipboard_write(
        &mut self,
        window_id: WindowId,
        token: freminal_windowing::WriteToken,
        _kind: freminal_windowing::SelectionKind,
        result: Result<(), freminal_windowing::ClipboardError>,
        _handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        self.finish_clipboard_write(window_id, token, result);
    }

    /// Free this window's GL objects while its context is current.
    ///
    /// For a close that went through `on_close_requested` the window's state
    /// is already gone and its teardown handles are waiting in
    /// `closing_window_gl`. For a window still in `self.windows` (event-loop
    /// exit), the state is consumed here so its panes retire their renderers
    /// first. A window with no state (the settings window) has nothing to
    /// free.
    fn on_window_destroying(
        &mut self,
        window_id: WindowId,
        gl: &glow::Context,
        context: GlContextState,
    ) {
        if let Some(teardown) = self.retire_destroyed_window(window_id) {
            // A window whose context could not be made current must not issue
            // a single GL call: with unshared contexts the names it holds may
            // belong to another window's objects. Drop the handles instead.
            match context {
                GlContextState::Current => teardown.run(&Gl::real(gl)),
                GlContextState::Unavailable => teardown.abandon(),
            }
        }
    }

    /// Finish the recordings: on macOS Cmd+Q the process ends in `exit()` after this
    /// notification, so nothing after the event loop's `run` would get to.
    fn on_exiting(&mut self) {
        crate::recording_exit::finish_recordings_once(&self.recording_swap);
    }

    /// Override the GL framebuffer clear color.
    ///
    /// When `background_opacity < 1.0` the viewport was created with
    /// `transparent = true`, so the compositor can show the desktop through.
    /// For that to work the clear color must have alpha = 0; otherwise the
    /// opaque clear overwrites the transparent framebuffer before egui
    /// paints anything.
    ///
    /// When opacity is 1.0 the clear color matches `panel_fill` (fully
    /// opaque) — there is no visible difference from the default.
    fn clear_color(&self, window_id: WindowId) -> [f32; 4] {
        // Settings window: use a neutral opaque background.
        if self.settings_window_id == Some(window_id) {
            return [0.2, 0.2, 0.2, 1.0];
        }
        if self.config.ui.background_opacity < 1.0 {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            // Fully opaque: use the terminal background color from the theme.
            // Honor the live preview override so the window background tracks a
            // theme being previewed in Settings, not just the committed config.
            let theme = self.windows.get(&window_id).map_or_else(
                || {
                    previewing(
                        EffectiveTheme::resolve(&self.config, ColorScheme::Light),
                        self.preview_theme.as_ref(),
                        ColorScheme::Light,
                    )
                    .palette
                },
                |win| self.chrome_palette(win),
            );
            let (r, g, b) = theme.background;
            let color = egui::Color32::from_rgb(r, g, b);
            color.to_normalized_gamma_f32()
        }
    }

    fn present_partial_flag(
        &self,
        window_id: WindowId,
    ) -> Option<std::sync::Arc<std::sync::Mutex<freminal_windowing::PresentRegion>>> {
        self.windows
            .get(&window_id)
            .map(|win| std::sync::Arc::clone(&win.present_region))
    }

    fn is_chrome_interactive_at(&self, window_id: WindowId, pos: egui::Pos2) -> bool {
        // Toast rects are the most recently laid-out pills (see
        // `PublishedFrameState`'s doc for the staleness discipline), and
        // hovering one changes chrome pixels, so over a toast this is true
        // too.
        self.windows
            .get(&window_id)
            .is_none_or(|win| win.published.pointer_over_chrome(pos))
    }

    /// Pointer-motion repaint gate with cell-granular positional
    /// suppression: wires real per-window/per-pane state into [`pointer_motion_needs_repaint_decision`].
    /// See that function's doc for the exact forcing conditions, and
    /// `pointer_motion`'s module doc for the pane-wide-veto-to-positional
    /// rewrite this method's body reflects.
    ///
    /// Reuses `win.published`'s `pending_chrome_signals().any_overlay_open`/
    /// `foreground_overlay_open` — the persisted chrome-damage signals from the
    /// most recently rendered frame — for the "any overlay/popup/tooltip/
    /// context menu is open" bullet, rather than recomputing the
    /// `ui_overlay_open`/`foreground_overlay_open` scans (`update()`'s
    /// `CentralPanel` closure): this method runs OUTSIDE any frame (from
    /// `event_loop`'s `CursorMoved` handling), where that scan's inputs
    /// (menu state, dialog `Ui`s, etc.) are not in scope.
    ///
    /// `positions.previous` is resolved against the SAME frame's
    /// layout/geometry as `positions.current` — the positional
    /// forcing terms compare the two [`pointer_motion::PointerObservation`]s
    /// this produces, rather than looking at `positions.current` alone.
    ///
    /// The pane-resolution chain itself (layout ->
    /// hit-test -> snapshot lookup -> classification) lives in the pure,
    /// headlessly-testable [`resolve_pane_under_pointer`] — see that
    /// function's doc for the zoomed-vs-split mirroring requirement this
    /// paragraph used to describe inline.
    fn pointer_motion_needs_repaint(
        &self,
        window_id: WindowId,
        positions: freminal_windowing::PointerMotionPositions,
    ) -> bool {
        let Some(win) = self.windows.get(&window_id) else {
            // Unknown window -> conservative (mirrors `is_chrome_interactive_at`).
            return true;
        };

        let chrome_interactive = self.is_chrome_interactive_at(window_id, positions.current);
        // Animation-in-flight terms. The rest of this predicate is *positional*
        // ("does the pointer's current position matter?"), which is structurally
        // blind to "something is mid-animation somewhere in this window,
        // regardless of where the pointer is". Toasts and the resize-overlay HUD
        // are the two things that can animate independent of pointer position;
        // without these terms, wandering the pointer over plain terminal content
        // during one of their fades would let the `RedrawRequested` override
        // substitute the app's much longer delay for the animation's cadence,
        // making the fade visibly step instead of animate. Bounded (<=500ms)
        // rather than a freeze, but a real visual regression reachable from an
        // already-shipped feature.
        //
        // Both terms below test ANIMATION, not PRESENCE — the
        // superset-but-wasteful behaviour a presence test would have. A toast spends most of
        // its life fully settled in its steady hold; the resize HUD is fully
        // opaque for the first `RESIZE_OVERLAY_LINGER - RESIZE_OVERLAY_FADE` of
        // its life. Presence alone (the old `win.published.resize_overlay().is_some()` /
        // `!stack.is_empty()`) disabled suppression for their entire lives
        // instead of just the genuinely-animating tail.
        let resize_overlay_animating = win.published.resize_overlay().is_some_and(|overlay| {
            let elapsed = std::time::Instant::now().saturating_duration_since(overlay.last_update);
            super::window::resize_overlay_is_animating(
                elapsed,
                super::window::RESIZE_OVERLAY_LINGER,
                super::window::RESIZE_OVERLAY_FADE,
            )
        });
        // `try_borrow` failing means someone up-stack holds the `RefCell`; treat
        // that as "toasts may be animating" (conservative), never as "no
        // toasts"/"not animating".
        let toast_animating = self
            .toasts
            .try_borrow()
            .map_or(true, |stack| !stack.is_empty() && stack.is_animating());
        let animation_in_flight =
            animation_in_flight_composed(resize_overlay_animating, toast_animating);
        let overlay_open = win.published.pending_chrome_signals().any_overlay_open
            || win
                .published
                .pending_chrome_signals()
                .foreground_overlay_open
            || animation_in_flight;

        let active_tab = win.tabs.active_tab();
        let selecting_panes = classify_selecting_panes(active_tab);

        let pointer_pane_unresolved = win.published.cached_central_rect().is_none();

        // Resolve the split/zoom layout ONCE
        // for this `CursorMoved` call and hit-test BOTH endpoints against
        // the SAME borrowed layout, with a `PaneTree::layout` error forcing
        // conservatively rather than silently resolving to an empty layout
        // — see `resolve_pointer_observations`'s doc. The command-blocks
        // config section is passed directly (no `bool` parameter), and
        // named fields (`observations.previous`/`observations.current`),
        // not a same-typed tuple, eliminate the swap risk at this call
        // site.
        let observations =
            resolve_pointer_observations(win, active_tab, &self.config.command_blocks, positions);
        // First motion (no previous position at all -- see
        // `freminal_windowing::PointerMotionPositions`'s doc) is
        // conservative: there is nothing to compare `observations.current`
        // against, so this forces via `PointerMotionInputs::first_motion`
        // below regardless of what the positional terms compute for the
        // filler `observations.previous` value.
        let first_motion = positions.previous.is_none();

        let url_forced =
            pointer_motion::url_positional_force(observations.previous, observations.current);
        let gutter_forced =
            pointer_motion::gutter_positional_force(observations.previous, observations.current);
        let scrollbar_boundary_forced =
            pointer_motion::scrollbar_boundary_force(observations.previous, observations.current);
        let selection_forced = pointer_motion::selection_positional_force(
            observations.previous,
            observations.current,
            selecting_panes,
        );
        let hover_target_forced =
            pointer_motion::hover_target_force(observations.previous, observations.current);
        let unknown_geometry =
            pointer_motion::unknown_geometry_force(observations.previous, observations.current);
        // An in-progress scrollbar drag forces unconditionally,
        // regardless of where the pointer currently resolves -- see
        // `scrollbar_boundary_force`'s doc for why this cannot be tied to
        // the resolved pane's own flag alone.
        let scrollbar_drag_forced = win.published.any_pane_scrollbar_dragging();

        // Focus-follows-mouse turns pointer motion into a state change, so
        // the gate must not suppress the frame that would apply it.
        // Narrow by construction: only motion that lands on a pane other than
        // the active one qualifies, so moving around inside the focused pane
        // still suppresses exactly as before.
        let focus_change_pending = self.config.tabs.focus_follows_mouse
            && observations
                .current
                .pane
                .is_some_and(|id| id != active_tab.active_pane);

        // Diagnostic: count
        // which condition(s) actually forced a repaint for this call,
        // `saturating_add`'d into `win.frame_stats`'s counters (see
        // `FrameStats::record_pointer_motion_check`'s doc for why `Cell`
        // makes this possible through `win`'s immutable borrow). Read out,
        // logged, and reset every `FLUSH_EVERY` drawn frames from the
        // app-side flush further down in `update()`.
        #[cfg(feature = "frame-profiling")]
        {
            win.frame_stats.record_pointer_motion_check(
                super::window::PointerMotionConditionFlags {
                    first_motion,
                    focus_change_pending,
                    chrome_interactive,
                    overlay_open,
                    pointer_pane_unresolved,
                    unknown_geometry,
                    url_forced,
                    gutter_forced,
                    hover_target_forced,
                    scrollbar_forced: scrollbar_boundary_forced || scrollbar_drag_forced,
                    selection_forced,
                },
            );
        }

        pointer_motion_needs_repaint_decision(PointerMotionInputs {
            first_motion,
            focus_change_pending,
            chrome_interactive,
            overlay_open,
            pointer_pane_unresolved,
            unknown_geometry,
            url_forced,
            gutter_forced,
            hover_target_forced,
            scrollbar_boundary_forced,
            scrollbar_drag_forced,
            selection_forced,
        })
    }

    fn take_frame_damage(&mut self, window_id: WindowId) -> freminal_windowing::FrameDamage {
        // Drain the damage computed during `update()` for this window, leaving
        // `Full` behind so a stale value can never be reused on a later frame
        // that does not recompute it.
        self.windows
            .get_mut(&window_id)
            .map_or(freminal_windowing::FrameDamage::Full, |win| {
                std::mem::replace(
                    &mut win.pending_frame_damage,
                    freminal_windowing::FrameDamage::Full,
                )
            })
    }

    fn take_terminal_band_range(&mut self, window_id: WindowId) -> std::ops::Range<usize> {
        // Drain the terminal-band range captured during `update()` for this
        // window, leaving `0..0` behind so a stale frame's range can never
        // be reused by a later caller that does not recompute it.
        self.windows.get_mut(&window_id).map_or(0..0, |win| {
            std::mem::replace(&mut win.pending_terminal_band_range, 0..0)
        })
    }

    fn take_terminal_requested_delay(
        &mut self,
        window_id: WindowId,
    ) -> Option<std::time::Duration> {
        // Drain the delay `update()` itself requested via
        // `ctx.request_repaint_after` this window's most recent frame,
        // leaving `None` behind so a stale delay can never be reused by a
        // later frame that does not recompute it.
        self.windows
            .get_mut(&window_id)
            .and_then(|win| win.pending_terminal_requested_delay.take())
    }

    fn update(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        gl: &glow::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        self.update_frame(window_id, ctx, gl, handle);
        // Out here so that every return of the frame is covered, the Settings
        // window's too.
        self.finish_recording_pass(handle);
    }

    fn raw_input_hook(&mut self, _window_id: WindowId, raw_input: &mut egui::RawInput) {
        // Override egui's predicted frame time to zero.
        //
        // egui's `request_repaint_after(delay)` subtracts `predicted_dt`
        // (~16.7 ms at the default 1/60) from the requested delay to avoid
        // "overshooting" into the next frame.  With vsync disabled (see the
        // `native_options.vsync = false` below), this subtraction collapses
        // any delay ≤ 16.7 ms to zero — turning every repaint request into
        // an immediate repaint and driving the frame rate to hundreds of FPS
        // during active PTY output.
        //
        // Setting `predicted_dt = 0` disables the subtraction, so our delays
        // are honoured exactly:
        //   - 8 ms  (PTY thread after each batch)  → ~120 FPS cap
        //   - 16 ms (GUI on a content change)       → ~60 FPS cap
        //   - 500 ms (cursor blink)                 → ~2 FPS
        //   - no request (true idle, steady cursor)  → 0 FPS
        raw_input.predicted_dt = 0.0;
    }

    fn on_raw_key_event(&mut self, window_id: WindowId, event: freminal_windowing::RawKeyEvent) {
        // Queue only -- do NOT encode here. This callback fires
        // at winit-event time, outside the render/`update()` path where the
        // active pane and its snapshot are in scope. The queue is drained and
        // encoded on the render path in `update()` (see
        // `terminal::input::drain_pending_raw_keys`).
        //
        // No explicit repaint request is needed here: `event_loop.rs`'s
        // `KeyboardInput` intercept already requests the window's next frame
        // immediately after calling this method, so a repaint (and therefore
        // a drain) is already guaranteed this cycle.
        let Some(win) = self.windows.get_mut(&window_id) else {
            trace!(?window_id, "raw key event for unknown window; dropping");
            return;
        };
        win.pending_raw_keys.push(event);
    }

    /// A paste press is a key when a shortcut is being recorded or bound to
    /// it.
    fn paste_key_use(
        &self,
        window_id: WindowId,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) -> PasteKeyUse {
        let recording = self.settings_window_id == Some(window_id)
            && self.settings_modal.is_recording_shortcut();
        let bound = egui_key_to_binding_key(key).is_some_and(|key| {
            let combo = KeyCombo::new(key, egui_mods_to_binding_mods(modifiers));
            self.binding_map.lookup(&combo).is_some()
        });
        if recording || bound {
            PasteKeyUse::Key
        } else {
            PasteKeyUse::Paste
        }
    }

    /// The Settings window has no terminal, so its keypad is all its own. But
    /// not while it records a shortcut: a keypad key runs none, and egui would
    /// have it recorded as its main-row twin, a shortcut that the key pressed
    /// for it could never run. Left raw in that window, the key does nothing.
    fn keypad_key_use(&self, window_id: WindowId, ctx: &egui::Context) -> KeypadKeyUse {
        if self.settings_window_id == Some(window_id) {
            if self.settings_modal.is_recording_shortcut() {
                return KeypadKeyUse::Raw;
            }
            return KeypadKeyUse::Interface;
        }
        self.windows
            .get(&window_id)
            .map_or(KeypadKeyUse::Raw, |win| self.keypad_key_use_in(win, ctx))
    }

    fn on_key_record(&mut self, window_id: WindowId, record: freminal_windowing::KeyRecord) {
        // Queue only: the record is resolved against the frame's egui events
        // at the top of `update()` (see `KeyIdentityTable::resolve_pass`), or
        // by the Settings window's shortcut recorder. A window with no
        // `PerWindowState` (one being torn down) has no terminal input to
        // describe.
        if self.settings_window_id == Some(window_id) {
            self.settings_modal.note_key_record(record);
            return;
        }
        let Some(win) = self.windows.get_mut(&window_id) else {
            trace!(?window_id, "key record for unknown window; dropping");
            return;
        };
        win.pending_key_records.push(record);
    }

    /// Synchronous, out-of-frame pointer-motion observation.
    /// Records the pointer position window-side (so a press can be classified
    /// as over chrome or over the terminal), resolves the active pane of the
    /// active tab (mirroring the frame-time active-pane routing exactly — see
    /// `terminal::pty_mouse_report::maybe_send_immediate_motion_report`'s
    /// doc for the full gate list) and delegates the report decision/send
    /// to that function, which has no access to `FreminalGui` itself.
    fn on_pointer_moved(
        &mut self,
        window_id: WindowId,
        event: freminal_windowing::PointerMotionEvent,
    ) {
        let Some(win) = self.windows.get_mut(&window_id) else {
            return;
        };
        // Remember where the pointer is before anything can return early: a
        // press carries no position, so `on_pointer_button` classifies it
        // from this.
        win.last_pointer_pos = Some(event.pos);
        // Tell a pane the pointer has just left (the mouse-leave report). This
        // runs first and leaves the active pane's own motion report below
        // untouched.
        panes::pointer_hover::track_pointer_motion(win, event.pos, event.modifiers);
        // The held-button identity is
        // window-owned (`held_pointer_button`), not pane-owned — read it
        // here, before resolving the pane, and pass it through explicitly.
        let held_button = win.held_pointer_button;
        let pane_id = win.tabs.active_tab().active_pane;
        let report_inputs = win.published.pane_pointer_report_inputs(pane_id);
        let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(pane_id) else {
            return;
        };
        // A held pane's child has ended: motion reports are dropped, and
        // unlike keys they never close the pane.
        if !pane.life.accepts_reports() {
            return;
        }
        let snap = pane.arc_swap.load();
        crate::gui::terminal::pty_mouse_report::maybe_send_immediate_motion_report(
            &mut pane.view_state,
            &snap,
            &pane.input_tx,
            report_inputs,
            held_button,
            event,
        );
    }

    /// Synchronous, out-of-frame pointer-button observation.
    /// Updates the WINDOW-owned held-button state (see `PerWindowState::held_pointer_button`'s doc for why this is not
    /// pane-owned), used by `on_pointer_moved`'s `?1002`/`?1003`
    /// reporting; does not itself emit any PTY report.
    ///
    /// A press is classified here, at the press, as beginning over window
    /// chrome or over the terminal, using the last position
    /// `on_pointer_moved` recorded and the same chrome test the windowing
    /// layer's chrome-drag latch uses ([`Self::is_chrome_interactive_at`]).
    /// The classification cannot wait for a frame: the motion that carries the
    /// pointer from a tab label into the terminal can arrive before the next
    /// frame has seen the press, and the previous frame's published inputs
    /// know nothing of it. A press with no known position counts as a
    /// terminal press, which keeps the terminal's ordinary handling for a
    /// press the window never saw a motion for. Which pane's program saw the
    /// press is not decided here: the pane's own `reported_presses` records it.
    fn on_pointer_button(
        &mut self,
        window_id: WindowId,
        event: freminal_windowing::PointerButtonEvent,
    ) {
        let over_chrome = self
            .windows
            .get(&window_id)
            .and_then(|win| win.last_pointer_pos)
            .map(|pos| self.is_chrome_interactive_at(window_id, pos));
        let Some(win) = self.windows.get_mut(&window_id) else {
            return;
        };
        let origin = match over_chrome {
            Some(true) => PressOrigin::Chrome,
            Some(false) | None => PressOrigin::Terminal,
        };
        win.held_pointer_button = super::window::next_held_pointer_button(
            win.held_pointer_button,
            event.button,
            event.action,
            event.modifiers,
            origin,
        );
        // A release ends the drag at once, but the frame is what reports it.
        // Until then a quick re-press leaves the slot `Reported`, which would
        // let a motion in the gap pass the drag gate ahead of the new press's
        // report. Only the shown tab's panes can hold `Reported`: every other
        // pane's records are forgotten each frame.
        if event.action == freminal_windowing::PointerButtonAction::Released {
            let button = super::window::egui_button_from_windowing(event.button);
            let walked = win
                .tabs
                .active_tab_mut()
                .pane_tree
                .try_for_each_pane_mut(|pane| {
                    pane.view_state
                        .reported_presses
                        .note_release_pending(button);
                    // The gesture is over: a drag motion held for it must not
                    // be delivered for a quick re-press of the button.
                    pane.view_state.pending_drag_motion = None;
                    std::ops::ControlFlow::<()>::Continue(())
                });
            if let Err(err) = walked {
                debug!("the active tab has no pane tree to note a release in: {err}");
            }
        }
    }

    /// Reset window-owned held-button
    /// state and the active pane's immediate-report position baseline when
    /// pointer presence over this window is lost (the pointer left the
    /// window, or the window lost focus). Without this, re-entry or
    /// focus-regain could preserve a phantom held button (a `?1002` drag
    /// that visually never ended) or wrongly suppress the first `?1003`
    /// report after return by comparing it against a stale pre-loss
    /// position. The existing frame-time resets (`Event::PointerGone`,
    /// `Event::WindowFocused(false)` in `write_input_to_terminal`) are
    /// unaffected and still run — this is the out-of-frame counterpart for
    /// the state those never touched.
    ///
    /// Both `PointerPresenceLoss` reasons reset identically: once the
    /// pointer has left the window, or the window has lost focus, neither
    /// the currently-recorded held button nor its eventual release can be
    /// trusted to still describe a real, in-progress gesture (the matching
    /// release might land over a different window, or not be delivered
    /// here at all while unfocused). Matching both variants explicitly
    /// (rather than folding them into one unconditional reset) keeps this
    /// exhaustive: a future third reason that needs different handling
    /// becomes a compile error here instead of a silent gap.
    fn on_pointer_presence_lost(
        &mut self,
        window_id: WindowId,
        reason: freminal_windowing::PointerPresenceLoss,
    ) {
        let Some(win) = self.windows.get_mut(&window_id) else {
            return;
        };
        match reason {
            // The pane under the pointer is told it left, before the
            // held-button state below is reset: a leave is not reported while
            // a button is held.
            freminal_windowing::PointerPresenceLoss::LeftWindow => {
                panes::pointer_hover::report_window_leave(win);
            }
            // The pointer has not moved, so it is still over its pane: a later
            // real leave must still find the hover record.
            freminal_windowing::PointerPresenceLoss::FocusLost => {}
        }
        win.held_pointer_button = None;
        // The last position is as untrustworthy as the held press: a later
        // press must not be classified from where the pointer was before it
        // left.
        win.last_pointer_pos = None;
        let pane_id = win.tabs.active_tab().active_pane;
        if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(pane_id) {
            pane.view_state.immediate_mouse_report.reset();
        }
    }
}

impl FreminalGui {
    /// One frame of `window_id`: the body of
    /// [`App::update`](freminal_windowing::App::update).
    //
    // Inherently large: the main per-frame UI function handles menu bar, settings modal, window
    // manipulation drain, terminal widget layout, and resize detection — all in one pass over
    // the shared snapshot. Artificial sub-functions would not reduce the coupling.
    #[allow(clippy::too_many_lines)]
    fn update_frame(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        gl: &glow::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
    ) {
        trace!("Starting new frame");
        let now = std::time::Instant::now();
        // Frame-profiling harness: captured at the
        // VERY top of `update`, before either early-return branch below, so
        // its eventual `.elapsed()` (taken after `compose_with_chrome_damage`,
        // near the end of this function) covers the whole productive body of
        // `App::update` -- not just the `central_body` closure. The three
        // early-return paths below (settings-window dispatch, dead-window
        // cleanup, no-active-pane) intentionally never reach that `.elapsed()`
        // call and record nothing, consistent with `frame_stats.frames_drawn`
        // also not incrementing on those paths.
        #[cfg(feature = "frame-profiling")]
        let update_start = std::time::Instant::now();

        self.poll_recording_health(window_id);

        // Focus the panes activated OSC 99 notifications asked for, before any
        // window state is read this frame.
        self.drain_osc99_focus_requests(handle);

        // ── Settings window rendering ────────────────────────────────────────
        // If this update is for the settings window, render settings directly
        // and return — no terminal state to process.
        if self.settings_window_id == Some(window_id) {
            // OS dark/light preference (used to pick the auto-mode theme slug).
            // The settings window has no `PerWindowState`, so source it from
            // the owning terminal window's stable `os_color_scheme`. We must NOT
            // read it back from `ctx.global_style().visuals.dark_mode`, because
            // we overwrite the visuals below with a palette-derived `dark_mode`
            // — reading that back next frame would be self-referential.
            let os_scheme = self
                .settings_owner
                .and_then(|owner| self.windows.get(&owner))
                .map_or_else(|| os_color_scheme(ctx), |w| w.os_color_scheme);

            // Apply the centralized themed chrome `Visuals` to the settings
            // window's own egui context. The settings window is a separate OS
            // window with its own `ctx`, and this branch returns before the
            // per-frame style hook in the terminal render path runs — so
            // without this the settings window stays on egui's default visuals
            // and ignores the active theme + profile.
            //
            // Style from the *draft* (unsaved) theme so selecting a new theme
            // in the picker repaints the settings window live, instead of
            // staying on the committed theme until Apply + re-open.
            let theme = self.settings_modal.draft_active_theme(os_scheme);
            crate::gui::chrome_style::apply_chrome(
                ctx,
                &self.gui_theme,
                &theme,
                self.config.ui.background_opacity,
            );

            // Sync discovered layout list into the modal each frame so the
            // Startup tab always shows fresh data.
            self.settings_modal.discovered_layouts = self.discovered_layouts.clone();
            let settings_action = self.settings_modal.show_standalone(ctx);
            self.handle_settings_action(&settings_action, handle, window_id);

            // Check whether a stashed debounced-preview value -- font,
            // background image path, or shader path -- has settled. This runs every frame regardless of
            // `settings_action` because a stable draft produces no further
            // `SettingsAction::Preview` on its own -- the scheduled
            // `request_repaint_after` wake that fires once a debounce
            // interval elapses relies entirely on this call to actually
            // apply the settled value. The window's chrome fonts then follow
            // the family that settled. The time is sampled here because that
            // wake is not repeated, so one arriving a hair early must not be
            // judged by a time taken before the frame was drawn.
            self.finish_settings_frame(ctx, handle, std::time::Instant::now());

            // Track the settings window's current geometry so we can restore
            // it the next time it is opened.  We query the windowing layer
            // directly rather than `ctx.input().viewport()` because the
            // latter only populates `inner_rect` / `outer_rect` after a
            // Resized / Moved event reaches the window's egui context, which
            // is not guaranteed on the first frame of a freshly created
            // window on every platform.  The windowing layer always tracks
            // live geometry from winit events + direct window queries.
            if let Some(geom) = handle.window_geometry(window_id) {
                if let Some(size) = geom.size {
                    self.window_state.settings.size = Some(<[u32; 2]>::from(size));
                }
                if let Some(pos) = geom.position {
                    self.window_state.settings.position = Some(<[i32; 2]>::from(pos));
                }
            }

            // If the modal closed, close the OS window. Every way a
            // Settings session ends is routed through here (or, for the
            // owning window's Discard, calls the same helper), so the
            // session cleanup lives in one place: see
            // `end_settings_session`.
            if !self.settings_modal.is_open {
                self.end_settings_session(handle, None);
                self.persist_window_state();
                self.settings_window_id = None;
                handle.close_window(window_id);
            }
            // The Settings window's test buttons push to the shared toast
            // stack, which only the terminal windows draw.
            self.wake_toast_displays(handle);
            return;
        }

        // ── Periodic session auto-save ───────────────────────────────────────
        // The background timer latches `session_save_due`; drain it here so a
        // due save runs on the terminal-window update path (the settings
        // window returned above).  Cheap no-op when not due.
        self.poll_session_autosave();

        // A session file that could not be opened whole is copied, and the user
        // told where, before a save replaces it.
        self.poll_session_copy();

        // ── Focus or create settings window (deferred from menu/keybind) ─────
        if self.pending_focus_settings {
            self.pending_focus_settings = false;
            if let Some(sid) = self.settings_window_id {
                handle.focus_window(sid);
            }
        }
        if self.pending_settings_window && self.settings_window_id.is_none() {
            // Don't clear pending_settings_window here — cleared in on_window_created.
            // Seed inner_size and position from the last-known geometry so the
            // window reopens where the user left it (both within a session and
            // across sessions via window_state.toml).  Falls back to the 600x500
            // default on first open / missing state.
            let settings_geom = self.window_state.settings;
            let inner_size = settings_geom.size.map_or((600_u32, 500_u32), <_>::from);
            let position = settings_geom.position.map(<_>::from);
            handle.create_window(freminal_windowing::WindowConfig {
                title: "Freminal Settings".to_owned(),
                inner_size: Some(inner_size),
                position,
                monitor: None,
                transparent: false,
                icon: self.icon.clone(),
                app_id: Some("freminal-settings".into()),
                // The settings window's text fields must keep composing
                // characters, so Option is never remapped there.
                option_as_alt: freminal_windowing::OptionAsAlt::None,
            });
        }

        // Remove per-window state for the duration of this frame.
        // All other windows remain in the map, so shader/bg propagation
        // to "other windows" simply iterates self.windows.
        let Some(mut win) = self.windows.remove(&window_id) else {
            // This window has no PerWindowState — normally a transient state
            // during teardown, but if the only/last shell failed to spawn it
            // is permanent.  Rather than leave a blank surface, render the
            // fatal-error panel (with an Exit button) when one is set.
            if self.fatal_error.is_some() {
                self.render_fatal_error(ctx);
            }
            self.wake_toast_displays(handle);
            return;
        };

        // Translate every pane's row anchors through the reflows it has not
        // seen, before anything below reads one.
        follow_reflows_in_tabs(&mut win.tabs);

        // Resolve this pass's key records against its egui events. First, so
        // that it runs before any early return below and whether or not any
        // pane runs its input path: a modifier press or release in a frame
        // where input is suppressed is never lost, and every pane reads the
        // same table. A later pass of the frame finds an empty queue and
        // empty events.
        win.resolve_key_pass(ctx);

        // Keep the OSC 99 notification service's wake-up pointed at a window
        // that exists: this one is rendering right now.
        self.notify_wake
            .retarget(window_id, || handle.event_loop_proxy());

        // Start the notification service as soon as the config can route OSC 99
        // or a plain category (OSC 9 / 777, command-finished, error) to the
        // system leg, before any notification is routed this frame. Starting
        // here (rather than at the first desktop notification) means the
        // daemon's `GetCapabilities` answer normally arrives before an
        // application's first OSC 99 `p=?`; an answer that arrives later is
        // broadcast to the panes as a capability change.
        // Only Linux/BSD has a notification service to start.
        #[cfg(all(unix, not(target_os = "macos")))]
        self.ensure_notification_service_started();

        // ── Chrome-damage: "before" sample + warm-up counter ───
        //
        // Sampled as early as possible in `update()` — before ANY dialog's
        // `.show(ctx)` this frame (including the toast stack's, which runs
        // after `win` is reinserted at the end of this function) — so it
        // reflects presence strictly BEFORE this frame's rendering can
        // mutate it. Compared against the "after" sample taken once
        // everything dismissible has shown (see the end of this function) to
        // catch a self-dismissal that happens DURING this frame's rendering
        // (see `chrome_damage`'s module doc).
        let chrome_dismissible_before = self.sample_dismissible_presence(&win);
        // chrome-damage warm-up: force `Changed` for the first few frames after
        // window creation, while font atlas / layout / PanelState id-maps
        // are still settling.
        let chrome_warming_up = chrome_damage::is_chrome_warming_up(win.chrome_frames_rendered);
        win.chrome_frames_rendered = win.chrome_frames_rendered.saturating_add(1);

        // ── Drain shader/renderer errors stashed by last frame's PaintCallback ──
        // PaintCallbacks run on the render thread and can't access `self`, so
        // they stash compile/init errors in `WindowPostRenderer::last_error`.
        // Drained here every frame: it used to only run in the
        // subsequent-window branch of `on_window_created`, which never fires
        // for the first/only window and never re-runs after window creation.
        //
        // Where the drained error is surfaced depends on `self.shader_error_route`:
        // a committed change (Apply / Reload Config,
        // the initial config, `hot_reload`, or a preview revert) keeps the
        // original toast behaviour, but a shader path still being live-edited
        // in the Settings window routes to that window's own status message
        // instead -- a user typing a path would otherwise get a toast per
        // keystroke on every open terminal window.
        {
            let err = {
                let mut wpr = win
                    .window_post
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                wpr.last_error.take()
            };
            if let Some(msg) = err {
                match self.shader_error_route {
                    ShaderErrorRoute::SettingsStatus => {
                        self.settings_modal
                            .set_preview_status_message(format!("Shader error: {msg}"));
                        if let Some(settings_window_id) = self.settings_window_id {
                            handle.request_repaint(settings_window_id);
                        }
                    }
                    ShaderErrorRoute::Toast => {
                        self.push_error_toast("Shader error", Some(msg));
                    }
                }
            }
        }

        // ── Destroy GL objects of panes closed since last frame ─────
        // This window's GL context is current here. Renderers retire into the
        // window's queue when their pane drops -- after the previous frame's
        // paint callbacks released them -- so they are deleted at the top of
        // the next frame.
        win.drain_retired_gl(gl);

        // ── Apply pending window geometry from layout engine ─────────────────
        if let Some(geometry) = win.pending_geometry.take() {
            use conv2::ConvUtil as _;
            if let Some([w, h]) = geometry.size {
                // u32 -> f32 via approx is always Ok for window dimensions.
                let w_f: f32 = w.approx_as().unwrap_or(f32::MAX);
                let h_f: f32 = h.approx_as().unwrap_or(f32::MAX);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w_f, h_f)));
            }
            if let Some(monitor) = geometry.monitor {
                // Relative to the monitor, which only the windowing layer can
                // read; it also handles a monitor that does not exist.
                handle.place_on_monitor(
                    window_id,
                    freminal_windowing::MonitorTarget {
                        monitor,
                        position: geometry.position.map(<[i32; 2]>::into),
                        size: geometry.size.map(<[u32; 2]>::into),
                    },
                );
            } else if let Some([x, y]) = geometry.position {
                // i32 -> f32 via approx is always Ok for screen coordinates.
                let x_f: f32 = x.approx_as().unwrap_or(0.0_f32);
                let y_f: f32 = y.approx_as().unwrap_or(0.0_f32);
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x_f, y_f)));
            }
        }

        // ── Track last known window geometry (for save_layout) ───────────────
        // Query the windowing layer directly.  See the settings-window branch
        // above for why `ctx.input().viewport()` is not reliable here.
        //
        // `chrome_size_before` is captured for the "window
        // resize" chrome signal: compared against `win.last_known_size`
        // after this block updates it.
        let chrome_size_before = win.last_known_size;
        if let Some(geom) = handle.window_geometry(window_id) {
            if let Some(size) = geom.size {
                win.last_known_size = Some(<[u32; 2]>::from(size));
            }
            if let Some(pos) = geom.position {
                win.last_known_position = Some(<[i32; 2]>::from(pos));
            }
        }
        let chrome_size_changed = win.last_known_size != chrome_size_before;
        // Resize-overlay trigger: a GENUINE OS-window resize is a
        // change between two KNOWN sizes. The first observation of a new
        // window is `None -> Some(initial)`, which `chrome_size_changed`
        // (correctly, for chrome damage) treats as a change but which must NOT
        // pop the resize overlay — otherwise the HUD flashes on every app
        // launch and every `Ctrl+Shift+N`. Requiring `Some -> Some` with
        // different values suppresses that launch/spawn false-positive.
        let window_genuinely_resized = matches!(
            (chrome_size_before, win.last_known_size),
            (Some(before), Some(after)) if before != after
        );

        // ── Deferred egui font update from standalone settings window ────────
        win.terminal_widget
            .flush_egui_fonts_if_dirty(ctx, &self.config);

        // ── Detect OS dark/light preference changes ───────────────────────────
        let current_os_scheme = os_color_scheme(ctx);
        if current_os_scheme != win.os_color_scheme {
            self.follow_os_scheme_in_frame(&mut win, current_os_scheme);
        }

        // ── Shader hot-reload ─────────────────────────────────────────────────
        // When hot_reload is enabled and a shader file is configured, check the
        // file's mtime each frame and push a recompile to all panes if it changed.
        if self.config.shader.hot_reload
            && let Some(ref shader_path) = self.config.shader.path.clone()
        {
            let new_mtime = std::fs::metadata(shader_path)
                .and_then(|m| m.modified())
                .ok();
            let changed = match (new_mtime, win.shader_last_mtime) {
                (Some(new), Some(prev)) => new != prev,
                (Some(_), None) => true,
                _ => false,
            };
            if changed {
                win.shader_last_mtime = new_mtime;
                match std::fs::read_to_string(shader_path) {
                    Ok(src) => {
                        if let Ok(mut wpr) = win.window_post.lock() {
                            wpr.pending_shader = Some(Some(src.clone()));
                        }
                        // Propagate to all other windows (win is removed from map).
                        // A window handed a shader gets no frame from that alone,
                        // and its paint callback is what compiles it, so each one
                        // is woken. This window's own hand-off is covered by its
                        // follow-up frame request.
                        for (other_id, other_win) in &mut self.windows {
                            if hand_shader_to_window(
                                &other_win.window_post,
                                &mut other_win.shader_last_mtime,
                                &src,
                                new_mtime,
                            ) == ShaderHandOff::Delivered
                            {
                                handle.request_repaint(*other_id);
                            }
                        }
                    }
                    Err(e) => {
                        error!(
                            "Shader hot-reload: failed to read '{}': {e}",
                            shader_path.display()
                        );
                    }
                }
            }
        }

        // ── Drain CommandFinishedEvent from each pane ─────────────
        // See `drain_command_finished_events` for the full description;
        // extracted as a zero-egui helper. Read focus live
        // from egui rather than a per-pane cached flag: the latter is only
        // ever updated while a given pane happens to be the active one, so
        // it goes permanently stale for every other pane (regression that
        // left the visual bell overlay stuck; see `paint_bell_flash`).
        let window_focus = WindowFocus::from_bool(ctx.input(|i| i.focused));
        drain_command_finished_events(
            &mut win.tabs,
            &self.config.tab_title,
            &self.config.notifications,
            &self.config.bell,
            DrainedWindow {
                id: window_id,
                focus: window_focus,
            },
            &self.toasts,
            || {
                self.system_notify_sink(
                    &self.config.notifications,
                    super::host_capabilities::PlainNotifyEntry::Routed,
                )
            },
        );

        // ── Poll all tabs for PTY death signals ───────────────────────────────
        // See `process_dead_panes` for the full description; extracted as a
        // zero-egui, zero-`self.windows` helper. It cannot
        // itself close the window, so a `CloseWindow` outcome means the
        // caller must perform the reinsert-and-close dance that the
        // original inline code did directly.
        //
        // Closing the active tab reveals a hidden one, so the same helper records
        // which panes are shown before any snapshot is loaded for drawing (see
        // `close_dead_panes_and_record_visibility`).
        match self.close_ended_panes(window_id, &mut win) {
            DeadPaneOutcome::Continue => {}
            DeadPaneOutcome::CloseWindow => {
                // Reinserts without draining `win.lifecycle_requests`.
                // Currently safe: both writers (the menu render and
                // the deferred key-action dispatch) run later in `update()`,
                // after this point, so nothing has been requested yet this
                // frame. Any request already pending from a previous frame
                // simply survives on `win` and is drained on the next one.
                //
                // Nothing is drawn, which is only right because the next frame
                // is not sent here again if the close is refused: the refusal's
                // prompt is then drawn (see `last_pane_ended`).
                self.windows.insert(window_id, win);
                ctx.send_viewport_cmd(ViewportCommand::Close);
                self.wake_toast_displays(handle);
                return;
            }
        }

        // Load the latest snapshot from the PTY thread — no lock, single atomic load.
        let (snap, pane_scroll_offset) = {
            let Some(active_pane_ref) = win.tabs.active_tab_mut().active_pane_mut() else {
                warn!("update: active tab has no active pane; skipping render frame");
                // `win` was moved out of `self.windows` at the
                // top of this frame (`self.windows.remove(&window_id)`); every
                // early return after that point must reinsert it (see the
                // `CannotCloseLastPane` arm above, which does). Skipping the
                // reinsert here permanently orphans this window's
                // `PerWindowState` — including its chrome-damage and
                // self-dismissal settle state — leaving the window rendering a
                // blank/fatal-error surface forever. Reinsert before returning.
                //
                // This also reinserts without draining `win.lifecycle_requests`,
                // which is safe for the same reason as the
                // `CloseWindow` arm above: both writers run later in `update()`,
                // so nothing pending can be lost — it survives on `win` and is
                // drained on the next frame.
                self.windows.insert(window_id, win);
                self.wake_toast_displays(handle);
                return;
            };
            #[cfg(feature = "frame-profiling")]
            let snapshot_timer = freminal_windowing::frame_times::time(
                freminal_windowing::frame_times::AppPhase::SnapshotLoad,
            );
            let snap = active_pane_ref.arc_swap.load_full();
            #[cfg(feature = "frame-profiling")]
            drop(snapshot_timer);
            // The snapshot loaded here can be newer than the one the frame's
            // first pass saw.
            follow_reflow(
                &mut active_pane_ref.view_state,
                &snap,
                &active_pane_ref.input_tx,
            );
            (snap, active_pane_ref.view_state.scroll_offset)
        };

        // Sync the GUI's scroll offset from the snapshot.  The PTY thread owns
        // the offset: output keeps a scrolled-back view on its rows (so the
        // offset grows as lines are added), and it drops to 0 when the view
        // returns to the live bottom (typing, the alternate screen, a cleared
        // scrollback).  Adopting the snapshot's value keeps ViewState in sync.
        if pane_scroll_offset != snap.scroll_offset
            && let Some(p) = win.tabs.active_tab_mut().active_pane_mut()
        {
            p.view_state.scroll_offset = snap.scroll_offset;
        }

        // Style the chrome BEFORE any of it is drawn this frame: the menu bar
        // and tab bar are rendered immediately below, and a style applied
        // after them leaves them in the previous frame's palette until
        // something else repaints them.
        //
        // `window_fill` is what the panel fill paints beneath every pane this
        // frame: taken with the style, so a pane compares itself with the
        // colour actually there.
        let ChromeStyleFrame {
            window_fill,
            restyle,
        } = self.style_window_chrome(ctx, &mut win);
        let chrome_style_changed = restyle == ChromeRestyle::Restyled;

        // Build the root Ui, menu bar, and tab bar; `CentralPanel` reserves
        // the remaining space for `central_body` below.
        //
        // Create a root Ui covering the full available area.  Panels
        // reserve space from this Ui via `show` (the non-deprecated API;
        // `show_inside` was renamed to `show` in egui 0.35).
        let mut chrome_root_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("freminal_root"),
            egui::UiBuilder::default(),
        );

        // Menu-bar / tab-bar rects, captured for the region-aware pointer
        // chrome-gate (`is_chrome_interactive_at`).
        let mut head_rects: Vec<egui::Rect> = Vec::new();

        // Whether another dialog or editor covers the layout picker, sampled
        // before any of them draws: they clear their own state while they
        // draw (Escape closes the Save Layout prompt and the tab rename
        // editor in the frame it is pressed), and the picker must not take
        // that same Escape. The menu dropdown and the tab bar popup report
        // `Open` on the frame they close, so they need no sample.
        let picker_cover = self.picker_cover(&win);
        let preset_picker_cover = self.preset_picker_cover(&win);
        let command_palette_cover = self.command_palette_cover(&win);
        // And what had the keyboard ahead of the panes: it keeps it for the
        // frame that closes it (see `keyboard_owner`).
        let held_overlay = self.overlay_ahead_of_panes(&win);
        // And whether any overlay, a filterable list included, is open: the
        // terminals are held back for the frame that closes one (see
        // `hold_terminals`).
        let overlays_at_start = self.overlays_as_frame_begins(&win);

        // Every pane's program-status records, loaded once for the frame. The
        // tab bar's badges, the chrome sample and the attention drain below all
        // read these and load nothing themselves, so they agree with each other
        // and the frame pays one snapshot load per pane. A pane that publishes
        // after this point is read on the next frame, which its publish wakes
        // as any publish does; a tab the menu or tab bar adds this frame has no
        // records until then.
        let status_look = refresh_program_status(&mut win.tabs);

        // The password lock of the active pane, read before the menu bar draws
        // it: the chrome-damage sample records this value, so a change from
        // here on differs from the sample and is presented by a later frame.
        let password_indicator =
            chrome_damage::PasswordIndicator::from_config(self.config.security.password_indicator);
        let menu_bar_lock =
            chrome_damage::TabBarSample::lock_of(win.tabs.active_tab(), password_indicator);

        // Menu bar at the top of the window.
        let menu_bar_hidden = self.menu_bar_visibility() == MenuBarVisibility::Hidden;
        let any_menu_open = if menu_bar_hidden {
            false
        } else {
            let menu_response = Panel::top("menu_bar").show(&mut chrome_root_ui, |ui| {
                self.show_menu_bar(ui, &mut win, window_id, menu_bar_lock)
            });
            head_rects.push(menu_response.response.rect);
            let (menu_action, menu_open) = menu_response.inner;
            self.dispatch_tab_bar_action(menu_action, &mut win);
            menu_open
        };
        // What the menu bar drew, sampled right after it: the dropdown (its
        // content is gone the frame it closes) and the recording dot, which the
        // bar reads last and which a menu click can toggle during the same draw.
        let drawn_menu_dropdown = if any_menu_open {
            chrome_damage::MenuDropdown::Open
        } else {
            chrome_damage::MenuDropdown::Closed
        };
        let drawn_recording_dot = if menu_bar_hidden {
            chrome_damage::RecordingDot::Hidden
        } else {
            self.recording_dot()
        };

        // What the tab bar is about to show. The window-command drain in
        // `central_body` below rewrites tab titles and bell dots after the bar
        // is drawn, so the chrome-damage snapshot uses this sample rather than
        // a post-drain read, and a post-drain difference requests a follow-up
        // frame (see `chrome_damage::TabBarSample`).
        let tab_bar_visibility = self.tab_bar_visibility(&win);
        let chrome_snapshot = win.begin_chrome_snapshot(
            self.config.tab_title.policy,
            &self.config.tab_title.separator,
            password_indicator,
            &status_look,
            tab_bar_visibility,
            menu_bar_lock,
        );

        let show_tab_bar = tab_bar_visibility == TabBarVisibility::Shown;
        // What the tab bar drew, like `drawn_menu_dropdown`: a hidden bar has
        // no popup open.
        let mut drawn_tab_bar_popup = chrome_damage::TabBarPopup::Closed;
        let mut drawn_tab_bar_tooltip = chrome_damage::TabBarTooltip::Idle;
        let mut drawn_tab_bar_drag = chrome_damage::TabBarDragState::Idle;
        // A drag the bar cancels as it draws is not reported by it.
        let mut tab_drag_before_bar = chrome_damage::TabBarDragState::Idle;

        if show_tab_bar {
            tab_drag_before_bar = TabDrag::before_bar(&win);
            let panel = match self.config.tabs.position {
                freminal_common::config::TabBarPosition::Top => Panel::top("tab_bar"),
                freminal_common::config::TabBarPosition::Bottom => Panel::bottom("tab_bar"),
            };
            let panel = panel.frame(
                self.tab_geometry()
                    .panel_frame(&chrome_root_ui.ctx().global_style()),
            );
            let tab_response = panel.show(&mut chrome_root_ui, |ui| {
                self.show_tab_bar(&mut win, ui, &status_look, chrome_snapshot)
            });
            head_rects.push(tab_response.response.rect);
            let tab_bar = tab_response.inner;
            drawn_tab_bar_popup = tab_bar.popup;
            drawn_tab_bar_tooltip = tab_bar.tooltip;
            drawn_tab_bar_drag = tab_bar.drag;
            self.dispatch_tab_bar_action(tab_bar.action, &mut win);
        } else {
            // The inline rename editor lives in the tab bar. With the bar
            // hidden (a single tab and `show_single_tab` off) a rename could
            // be neither finished nor cancelled, yet it would keep keyboard
            // input from the terminal through `ui_overlay_open` below. It is
            // reached by the rename key, and by closing the other tabs while
            // one is being renamed.
            Self::close_editors_of_hidden_tab_bar(&mut win);
        }

        win.published.publish_chrome_head_rects(head_rects);
        win.published.publish_chrome_hover_reach(
            chrome_root_ui
                .ctx()
                .global_style()
                .interaction
                .interact_radius,
        );

        // Help menu → "Keybindings..." routes here.  Opens the Settings
        // Modal with the Keybindings tab preselected, or focuses the
        // existing settings window if one is already open.  Mirrors the
        // Settings menu item in `show_menu_bar`, but jumps to the
        // Keybindings tab instead of the default Font tab.
        if self.pending_open_keybindings {
            self.pending_open_keybindings = false;
            if self.settings_window_id.is_some() {
                self.pending_focus_settings = true;
                self.settings_modal
                    .set_active_tab(crate::gui::settings::SettingsTab::Keybindings);
            } else if !self.settings_modal.is_open && !self.pending_settings_window {
                let families = win.terminal_widget.monospace_families();
                self.settings_modal.open_to_tab(
                    &self.config,
                    families,
                    crate::gui::settings::SettingsTab::Keybindings,
                );
                self.settings_owner = Some(window_id);
                self.pending_settings_window = true;
            }
        }

        // Frame-profiling harness: `central_body` (below) hands its
        // two measured phase durations OUT through these captured locals
        // rather than writing straight into `win.frame_stats` and flushing
        // itself. The
        // `frame_damage_full`/`frame_damage_partial` counters need to be
        // recorded from the FINAL, post-`compose_with_chrome_damage` value
        // of `win.pending_frame_damage`, which is not known until after
        // `central_body` returns (on EITHER the FULL or REPLAY branch below)
        // -- so the accumulation-into-`FrameStats` and the `tracing::debug!`
        // flush both moved to a single recording point after that
        // composition, near the end of this function. `central_body` is
        // `FnMut`, invoked exactly once per frame (on whichever branch is
        // taken), so a plain `Duration` local -- mutably captured, written
        // once inside the closure, read once after it returns -- is
        // sufficient; no `Cell`/`RefCell`/extra `PerWindowState` field is
        // needed.
        #[cfg(feature = "frame-profiling")]
        let mut phase_orchestration_out = std::time::Duration::ZERO;
        #[cfg(feature = "frame-profiling")]
        let mut phase_panes_out = std::time::Duration::ZERO;

        // What `CentralPanel` below fills, its margin included.
        let panel_rect =
            geometry_interop::rect_from_egui(chrome_root_ui.available_rect_before_wrap());

        // The terminal band + chrome dialogs/overlays: the per-pane loop,
        // borders, broadcast label, band-range capture, chrome-damage
        // signal staging, and repaint scheduling, called via
        // `CentralPanel::show` below.
        let central_body = |ui: &mut egui::Ui| {
            // Frame-profiling harness: wall-clock start of this
            // whole closure. At the end of the closure this is used, minus
            // the accumulated per-pane `phase_panes_this_frame`, to derive
            // `phase_orchestration` -- freminal's own orchestration overhead as
            // distinct from time spent inside `terminal_widget.show()`.
            // Not split into narrower named sub-phases because the
            // bookkeeping this measures (window-manipulation drain, OSC
            // routing, border drag-sensor rebuild, the per-pane
            // resize-debounce/scroll-sync checks interleaved in the loop
            // below, and the post-loop focus-follows-mouse hit-testing) is
            // itself interleaved with the per-pane loop, not a single
            // contiguous block that could be timed in isolation.
            #[cfg(feature = "frame-profiling")]
            let central_body_start = std::time::Instant::now();

            // Synchronise the font with the display scale and the tab's zoom
            // *before* anything reads `cell_size()`.
            let ppp = ctx.pixels_per_point();
            let font_sync = win.sync_tab_font(self.config.font.size, ppp);
            let ppp_changed = font_sync.ppp_changed;
            let effective = font_sync.effective_size;

            // The panes' kitty clipboard capability follows the same answers,
            // so a change reaches them (this window's panes included, which
            // are out of the map for the frame).
            self.observe_clipboard_backend(handle, Some(&win));

            // Whether PRIMARY can be set is the clipboard's to say (it depends
            // on the compositor, not only the platform), so the widget takes
            // the answer fresh each frame, before any pane is shown or any
            // action that can settle a selection is applied.
            win.terminal_widget
                .set_primary_support(PrimarySupport::from(
                    handle.clipboard_supports(freminal_windowing::SelectionKind::Primary),
                ));

            // Compute char size once — shared across all panes since all panes
            // use the same font at the same size.
            // `cell_size()` returns integer pixel dimensions (physical) from swash
            // font metrics.  egui's coordinate system uses logical points, so we
            // convert with `pixels_per_point` when doing layout math.
            let (cell_w_u, cell_height_u) = win.terminal_widget.cell_size();
            let font_width = usize::value_from(cell_w_u).unwrap_or(0);
            let font_height = usize::value_from(cell_height_u).unwrap_or(0);
            let logical_char_w = f32::approx_from(cell_w_u).unwrap_or(0.0) / ppp;
            let logical_char_h = f32::approx_from(cell_height_u).unwrap_or(0.0) / ppp;

            // Command-block gutter inset, in logical points.  This is reserved
            // on the left edge of every pane's content rect when the gutter is
            // enabled.  It is subtracted from the available width BEFORE the
            // column count is computed (below) so the column count reported to
            // the PTY matches the rendered cell-grid width — the renderer
            // shifts its terminal rect right by the same inset.  Zero when the
            // feature is disabled or the gutter is set to `Off`.
            let gutter_inset_logical = if self.config.command_blocks.enabled {
                self.config.command_blocks.gutter.total_inset_px() / ppp
            } else {
                0.0
            };

            // Read live from egui rather than a per-pane cached flag: the
            // latter is only ever updated while a given pane happens to be
            // the active one, so it goes permanently stale for every other
            // pane (regression that left the visual bell overlay stuck).
            let window_focused = ui.input(|i| i.focused);
            // "Window focus change" chrome signal.
            let chrome_focus_changed = window_focused != win.prev_window_focused;
            win.prev_window_focused = window_focused;

            // Drain window commands for ALL tabs and ALL panes within each
            // tab, then route the OSC 9/777, OSC 52, and OSC 99 events that
            // drain collected. See
            // `drain_window_manipulation_commands`'s doc for the
            // active/non-active discard-rule contract this preserves.
            let mut window_manipulation_events = drain_frame_window_commands(
                ui,
                ViewportMemory {
                    last_facts: &mut win.last_viewport_facts,
                    pending: &mut win.pending_viewport_effects,
                },
                &mut win.tabs,
                CellPixels {
                    width: font_width,
                    height: font_height,
                },
                WindowFocus::from_bool(window_focused),
                window_id,
                &self.config,
            );
            // The OSC 52 queries the drain collected are answered by a clipboard
            // read, which is asynchronous: request it now, the answer comes to
            // `on_clipboard_read`.
            win.clipboard_reads
                .queue_osc52_queries(&mut window_manipulation_events.osc52_events);
            let wrote = super::clipboard_reads::request_queued(&mut win, window_id, handle);
            self.route_osc52_toasts(&wrote);
            // Protocol consent requests join this window's prompt queue, over
            // whatever tab is active.
            self.queue_consent_events(
                &mut win,
                window_id,
                std::mem::take(&mut window_manipulation_events.consent),
            );
            self.route_window_manipulation_events(
                WindowFocus::from_bool(window_focused),
                window_manipulation_events,
                || self.live_system_sink(),
            );
            self.wake_for_osc99_pending_work(&mut win.follow_up);

            // Program-status changes of every pane, watched or not. The
            // attention hint goes out as a viewport command, as the bell's
            // does, because a frame is running and the context is at hand.
            let program_status_attention = drain_program_status_attention(
                &mut win.tabs,
                &status_look,
                WindowSight {
                    window_id,
                    focus: WindowFocus::from_bool(window_focused),
                    minimized: win
                        .last_viewport_facts
                        .as_ref()
                        .map_or(WindowMinimized::Restored, |facts| facts.minimized),
                },
                &self.config.notifications,
                std::time::Instant::now(),
                &self.toasts,
                || self.live_system_sink(),
            );
            // The reset of a focus gain goes out first, then any request.
            // The tracker also sees the focus the frameless pass read, so a
            // hint raised while frames were withheld is withdrawn here.
            let attention = win.attention_focus.step(
                WindowFocus::from_bool(window_focused),
                program_status_attention,
            );
            if attention.reset == super::frame_drain::AttentionOnFocus::Clear {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Reset,
                    ));
            }
            if attention.request == super::frame_drain::AttentionRequest::Informational {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Informational,
                    ));
            }

            // The drain writes OSC 0/2 titles and background-tab bells after
            // the tab bar drew them; the next frame draws the new labels.
            if !win.chrome_tab_bar_sample(chrome_snapshot).still_shows(
                &win.tabs,
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
                chrome_damage::PasswordIndicator::from_config(
                    self.config.security.password_indicator,
                ),
                &status_look,
            ) {
                win.follow_up.request();
            }

            // The menu bar and tab bar above can switch the active tab, and
            // the loop below loads the snapshot of every pane it draws. Record
            // the new tab's panes as `Shown` first, so a publish that skipped
            // its wake while they were `Hidden` is seen by those loads.
            pane_visibility::sync_and_owe_follow_up(&win.tabs, &mut win.follow_up);

            // ── Multi-pane rendering loop ────────────────────────────
            //
            // Compute layout rects for every leaf pane in the active tab's
            // pane tree, then render each one into its allocated rect.
            // Collect deferred key actions from all panes for dispatch after
            // the loop.

            let available_rect = ui.available_rect_before_wrap();

            // cache the content rect so a later REPLAY frame can
            // reconstruct an equivalent `Ui` without rebuilding the menu
            // bar / tab bar / `CentralPanel` chrome that produced it.
            // Idempotent on a REPLAY frame itself (`available_rect` is then
            // already exactly the cached value).
            win.published.publish_cached_central_rect(available_rect);

            let active_pane_id = win.tabs.active_tab().active_pane;
            let zoomed_pane = win.tabs.active_tab().zoomed_pane;
            let has_multiple_panes = win.tabs.active_tab().pane_tree.pane_count().unwrap_or(1) > 1;

            // Re-anchor the cursor blink phase when the active pane changes —
            // by a pane switch within the tab OR a tab switch (both change the
            // "which pane is active-and-visible" key). This makes the newly
            // active pane's cursor appear immediately instead of inheriting the
            // global blink cycle's current half (the cursor-appear lag). The
            // flag is captured on that pane's next render, when the egui input
            // clock is available. Only reset on an actual change so we don't
            // re-anchor (and cause a spurious extra blink) every frame.
            let active_pane_key = (win.tabs.active_tab().id, active_pane_id);
            let active_pane_changed = win.previous_active_pane_key != Some(active_pane_key);
            if active_pane_changed {
                if let Some(pane) = win.tabs.active_tab_mut().pane_tree.find_mut(active_pane_id) {
                    pane.view_state.cursor_blink_reset_pending = true;
                }
                win.previous_active_pane_key = Some(active_pane_key);
            }

            // Broadcast input: when the active tab has broadcast
            // enabled, collect the (pane id, target) of every running leaf
            // pane up front; a target is a pane's input sender and its
            // snapshot, both cheap to clone. A held pane is not a destination:
            // it receives nothing and stays open. The active pane's render
            // call sends its keyboard input to every *other* pane in this
            // list, encoded under that pane's own modes. Empty when broadcast
            // is off (the common case).
            let broadcast_senders: Vec<(panes::PaneId, BroadcastTarget)> =
                broadcast_targets(win.tabs.active_tab());

            // When a pane is zoomed, render only that pane at full size.
            // Borders are hidden during zoom since there is only one visible pane.
            let central_rect = geometry_interop::rect_from_egui(available_rect);
            let tab_layout = pane_grid::tab_pane_layout(win.tabs.active_tab(), central_rect);
            let border_width = tab_layout.borders.width();
            // `tab_pane_layout` works in the toolkit-neutral `geometry::Rect`;
            // `pane_layout` below is consumed by many egui-painting loops
            // further down, so convert once here (eagerly) rather than at
            // each of those use sites.
            //
            // `tab_layout` itself is kept: the sizing pass below measures
            // every pane from this same layout, not a re-derived copy.
            let pane_layout: Vec<(panes::PaneId, egui::Rect)> = tab_layout
                .panes
                .iter()
                .map(|(id, r)| (*id, geometry_interop::rect_to_egui(*r)))
                .collect();
            let grid_metrics = pane_grid::PaneGridMetrics {
                logical_char_w,
                logical_char_h,
                gutter_inset_logical,
                pane_title_bar: self.config.tabs.pane_title_bar,
            };

            let mut all_deferred_actions = Vec::new();

            // ── Chrome dialogs/overlays ───────────────────────────────────
            //
            // These are all cached TAIL chrome (each uses its own
            // `egui::Window`/`Area`, a distinct layer from the terminal
            // band's `LayerId::background()`).
            // Floating "Save Layout" name-entry prompt, opened from the Layouts
            // menu or by the Save Layout action. A name confirmed here is saved
            // with the deferred actions, after the panes have been drawn.
            let confirmed_layout_name = self.show_save_layout_prompt(ctx, &win);

            // A tab drag covers the filterable lists, for the frame that ends
            // it as well.
            let tab_drag = TabDrag {
                before_bar: tab_drag_before_bar,
                drawn: drawn_tab_bar_drag,
            };

            // Preset list.  A floating overlay that yields as the layout
            // picker does, and that the layout picker yields to, so it is
            // drawn first. What it asks for is done with the deferred
            // actions, after the panes of the current tab have been drawn.
            let preset_choice = self.show_preset_picker(
                ctx,
                &mut win,
                preset_picker_cover.with_drag(tab_drag),
                drawn_menu_dropdown,
                drawn_tab_bar_popup,
            );

            // Layout picker.  A floating overlay, so it is available whether
            // or not the menu bar is shown.  It yields to every other dialog,
            // menu and popup (see `show_layout_picker`).
            self.show_layout_picker(
                ctx,
                &mut win,
                picker_cover.with_drag(tab_drag),
                drawn_menu_dropdown,
                drawn_tab_bar_popup,
            );

            // Command palette.  It yields to every other overlay, so it is
            // drawn after them; what it chooses is applied with the menu
            // actions below.
            self.show_command_palette(
                ctx,
                &mut win,
                command_palette_cover.with_drag(tab_drag),
                drawn_menu_dropdown,
                drawn_tab_bar_popup,
            );

            // Consent prompts (broadcast-input confirm, close guard, smart
            // paste guard).  The head of the window's queue is shown and a
            // resolved prompt is applied here; a pending ForceClose key
            // action resolves a queued close prompt as Force Close.
            self.run_consent_prompts(&mut win, ui, window_id, handle);

            // Floating "About Freminal" dialog.  Shown whenever the user
            // clicked "About Freminal" in the Help menu.  Self-dismissing
            // via its own Close button or title-bar X.
            self.show_about_window(ctx);

            // First-run welcome overlay.  Opened on first
            // launch or from Help -> Show Welcome; persists
            // `first_run_complete = true` on dismissal.
            self.show_welcome_overlay(ctx);

            // Drain pending menu actions (Edit menu clicks: Copy, Paste,
            // Select All, Find...).  These were queued during
            // `show_menu_bar` above, which does not have mutable access to
            // the active pane's ViewState / input_tx.  Actions local to the
            // active pane are applied directly; the others, Paste included,
            // go through the deferred-action pipeline.
            for action in std::mem::take(&mut win.pending_menu_actions) {
                Self::dispatch_menu_action(&mut win, action, &mut all_deferred_actions);
            }

            // Complete asynchronous copies for every pane of this window, not
            // just the ones drawn below: a pane in a background tab (or
            // hidden by a zoom) still has a reply on its way, and the
            // clipboard write and any "Copy failed" toast belong to the
            // moment the reply arrives or the deadline passes. Runs after the
            // menu actions above so an Edit-menu copy is registered first, and
            // before the pane loop so a reply is never seen before the
            // request it answers. `copy_text` takes a write lock on the
            // `Context`, so this stays outside any `ui.input()` closure.
            //
            // A copy that finished after a newer one for the same destination
            // (made in another pane, or another window) is dropped by
            // `admit`: no write and no toast, so it cannot replace the newer
            // text.
            for outcome in
                panes::copy_request::poll_all_panes(&mut win.tabs, std::time::Instant::now())
            {
                use panes::copy_request::{CopyDestination, CopyPoll};

                let Some(outcome) = self.published_copies.admit(outcome) else {
                    continue;
                };

                let notice = panes::copy_request::CopyNotice::from(&outcome.poll);
                match outcome.poll {
                    CopyPoll::Copied(CopyDestination::Clipboard, text) => ctx.copy_text(text),
                    CopyPoll::Copied(CopyDestination::Primary, text) => {
                        handle.set_clipboard_text(freminal_windowing::SelectionKind::Primary, text);
                    }
                    CopyPoll::TimedOut(CopyDestination::Primary) => {
                        debug!("PRIMARY selection copy got no reply from the terminal");
                    }
                    CopyPoll::TimedOut(CopyDestination::Clipboard) | CopyPoll::Quiet => {}
                }
                self.raise_copy_toast(notice, window_id, outcome.pane_id);
            }

            // Track repaint needs across all panes.
            let mut shortest_repaint_delay: Option<std::time::Duration> = None;

            // Who has the keyboard, now that every dialog has drawn. The panes'
            // search bars and command-history lists ask it, so that none of
            // them acts on a key that is another's.
            let keyboard = self.keyboard_owner(
                &win,
                KeyboardSamples {
                    held: held_overlay,
                    menu: drawn_menu_dropdown,
                    tab_popup: drawn_tab_bar_popup,
                    drag: tab_drag,
                },
            );

            // While the terminals are held back they release keyboard focus
            // and stop consuming pointer events, or keystrokes would be sent
            // to the PTY instead of to what has the keyboard. A dragged tab
            // also forces every frame of the drag to present in full.
            //
            // `hold_terminals` also holds them for a filterable list that is
            // open but hidden behind a pane's surface, and for the frame that
            // closes an overlay. The filterable lists have a
            // window extent (old and new, from egui's area rect) that is
            // knowable but not wired into chrome damage, so they are boundable
            // with work and fall back to a full present through
            // `ChromeSignals::any_overlay_open`.
            let terminal_hold = self.ready_terminals(&mut win, keyboard, overlays_at_start);
            let ui_overlay_open = terminal_hold != TerminalHold::Free;

            // ── Pane border drag-to-resize ───────────────────────────
            //
            // Before rendering panes, place invisible drag sensors on each
            // split border. This must happen before the per-pane
            // `scope_builder` calls so that pointer events on the border
            // are consumed here instead of reaching the terminal widgets.
            // Whether a split-border sensor owns the cursor icon this frame.
            // Set from the very same condition that applies the resize cursor
            // below, so the gate and the write can never disagree.
            let mut border_owns_cursor = false;
            if has_multiple_panes && zoomed_pane.is_none() && !ui_overlay_open {
                let borders = win
                    .tabs
                    .active_tab()
                    .pane_tree
                    .split_borders(
                        geometry_interop::rect_from_egui(available_rect),
                        active_pane_id,
                    )
                    .unwrap_or_default();

                // Half-width of the invisible drag sensor zone (pixels
                // on each side of the 1px border line).
                let sensor_half: f32 = 3.0;

                // split-border drag-sensor rects, rebuilt fresh every
                // frame this branch runs, for the region-aware pointer
                // chrome-gate (`is_chrome_interactive_at`).
                let mut border_rects: Vec<egui::Rect> = Vec::with_capacity(borders.len());

                for (border_idx, border) in borders.iter().enumerate() {
                    // Expand the thin 1px border rect into a wider sensor rect.
                    let sensor_rect = match border.direction {
                        panes::SplitDirection::Horizontal => {
                            // Vertical divider — expand horizontally.
                            let cx = border.rect.center().x;
                            egui::Rect::from_min_max(
                                egui::pos2(cx - sensor_half, border.rect.min.y),
                                egui::pos2(cx + sensor_half, border.rect.max.y),
                            )
                        }
                        panes::SplitDirection::Vertical => {
                            // Horizontal divider — expand vertically.
                            let cy = border.rect.center().y;
                            egui::Rect::from_min_max(
                                egui::pos2(border.rect.min.x, cy - sensor_half),
                                egui::pos2(border.rect.max.x, cy + sensor_half),
                            )
                        }
                    };

                    border_rects.push(sensor_rect);

                    let sensor_id = ui.scope_id().with("pane_border_sensor").with(border_idx);
                    let response =
                        ui.interact(sensor_rect, sensor_id, egui::Sense::click_and_drag());

                    // Change cursor when hovering or dragging a border.
                    //
                    // `dragged()` matters as much as `hovered()`: the sensor
                    // rects are built from `borders`, computed at the top of
                    // this frame and therefore one frame behind the divider
                    // that the drag is currently moving. During a drag
                    // the pointer routinely runs ahead of the stale rect, so
                    // a hover-only test would drop out intermittently and let
                    // the pane underneath reclaim the icon -- the cursor
                    // flickering between the resize arrow and the normal
                    // pointer while dragging.
                    if response.hovered() || response.dragged() {
                        let cursor = match border.direction {
                            panes::SplitDirection::Horizontal => egui::CursorIcon::ResizeHorizontal,
                            panes::SplitDirection::Vertical => egui::CursorIcon::ResizeVertical,
                        };
                        ctx.set_cursor_icon(cursor);
                        border_owns_cursor = true;
                    }

                    // On drag start, record which border we're resizing.
                    if response.drag_started() {
                        win.border_drag = win
                            .tabs
                            .active_tab()
                            .pane_tree
                            .split_members(border.split)
                            .map(|members| PaneBorderDrag {
                                members,
                                direction: border.direction,
                                parent_extent: border.parent_extent,
                            });
                    }

                    // While dragging, convert pixel delta to ratio delta.
                    if response.dragged()
                        && let Some(drag) = &win.border_drag
                    {
                        let delta_px = match drag.direction {
                            panes::SplitDirection::Horizontal => response.drag_delta().x,
                            panes::SplitDirection::Vertical => response.drag_delta().y,
                        };

                        // Convert pixel delta to ratio delta based on
                        // the dragged split parent's extent along the split axis.
                        let total_px = drag.parent_extent;

                        if total_px > 0.0 {
                            let delta_ratio = delta_px / total_px;
                            let tree = &mut win.tabs.active_tab_mut().pane_tree;
                            match drag.members.resize(tree, drag.direction, delta_ratio) {
                                Ok(panes::DragStep::Resized) => {}
                                Ok(panes::DragStep::SplitGone) => {
                                    trace!("The dragged split is gone; nothing to resize");
                                }
                                Err(e) => debug!("Border resize failed: {e}"),
                            }
                        }
                    }

                    // Clear drag state when drag ends.
                    if response.drag_stopped() {
                        // On release, focus the pane the pointer ends in (focus
                        // was frozen during the drag). Use the
                        // release pointer position; fall back to leaving focus
                        // unchanged if it isn't over any pane. A drag whose
                        // split is gone ends without focusing anything.
                        let split_stands = win.border_drag.as_ref().is_some_and(|drag| {
                            let tree = &win.tabs.active_tab().pane_tree;
                            drag.members.surviving_split(tree).is_some()
                        });
                        if split_stands
                            && let Some(pos) = ui.ctx().pointer_hover_pos()
                            && let Some(under_id) = panes::pane_at_pos(
                                &pane_layout
                                    .iter()
                                    .map(|(id, r)| (*id, geometry_interop::rect_from_egui(*r)))
                                    .collect::<Vec<_>>(),
                                geometry_interop::point_from_egui(pos),
                            )
                            && pointer_reach(ui.ctx(), Some(pos), under_id) == PointerReach::Reaches
                        {
                            win.focus_pane_in_active_tab(under_id);
                        }
                        win.border_drag = None;
                        // The divider has just moved to its final position,
                        // but this frame's sensor rects were built before that
                        // move. Force one more frame so hover is re-evaluated
                        // against the settled layout, otherwise the resize
                        // cursor drops to the default arrow on mouse-up even
                        // though the pointer is still over the divider.
                        win.follow_up.request();
                    }
                }

                win.published.publish_chrome_border_rects(border_rects);
            } else {
                // No sensors built this frame (single pane / zoomed / overlay
                // open): clear any stale rects from a since-changed layout so
                // they can't keep classifying terminal content as chrome.
                win.published.clear_chrome_border_rects();
            }

            // Defensive: a border drag can only be in progress while the primary
            // button is held. If the button is up but `border_drag` is still set,
            // the drag-sensor loop missed its `drag_stopped()` transition (e.g. an
            // overlay opened mid-drag and gated the sensor block off). Clear it so a
            // stuck value can't permanently freeze input via `border_drag_active`.
            // This runs every frame, independent of
            // `ui_overlay_open`/`has_multiple_panes`/`zoomed_pane`, so it can never
            // be gated off the same way the sensor block above can be.
            if win.border_drag.is_some() && !ui.ctx().input(|i| i.pointer.primary_down()) {
                win.border_drag = None;
            }

            // Whether a pane-border drag-to-resize is currently in progress.
            // Read into a local now (after the drag-sensor block above has
            // had a chance to start/stop it this frame) so the per-pane loop
            // below can pass it to `show()` without holding a borrow of
            // `win.border_drag` across the mutable borrow of
            // `win.terminal_widget`.
            let border_drag_active = win.border_drag.is_some();

            // Whether a split-border sensor owns the cursor icon this frame.
            //
            // Those sensors are wider than the 1px border they straddle, so
            // the pointer sits geometrically inside an adjacent pane while
            // logically over chrome. Panes must abstain from writing
            // `output.cursor_icon` there, or the resize arrow survives only in
            // the hairline gap between the two pane rects.
            //
            // Driven by the same `hovered() || dragged()` test that actually
            // applies the cursor, rather than an independent hit-test of the
            // published rects: those rects are a frame behind the divider
            // during a drag, so a separate test would disagree with the write
            // exactly when it matters. `border_drag_active` is folded in so an
            // in-flight drag keeps the cursor even on a frame where the
            // stale sensor rect has fallen behind the pointer entirely.
            let split_border_hover = if border_owns_cursor || border_drag_active {
                SplitBorderHover::Over
            } else {
                SplitBorderHover::Clear
            };

            // ── Terminal band: shape-index range capture (range exposed via
            // `App::take_terminal_band_range`) ───
            //
            // Everything from here through the broadcast label that paints
            // via `ui` — pane content (GL callbacks), pane borders, and the
            // per-pane decorations — lands in the SAME `LayerId::background()`
            // layer chrome (menu bar, tab bar) already paints into, and is
            // therefore captured in the shape-index range below. (Per-pane
            // pop-ups reached from inside this region — the context menu,
            // command-history palette, and search bar — deliberately use
            // their own `Order::Foreground` `egui::Area`s, so they live in a
            // different layer and are correctly excluded from the captured
            // background range.) An earlier version routed
            // the band into a dedicated second `Order::Background` layer
            // instead, but that
            // trips egui 0.35's cross-layer hit-test "hidden" rule
            // (`hit_test.rs:145`): a widget is hidden from hover/click/drag
            // if a later widget on a DIFFERENT layer contains its rect, and
            // two untracked same-`Order` layers tie-break by hash iteration
            // order — nondeterministically hiding every `ui.interact()`
            // widget in the band (e.g. the command-block gutter hover
            // highlight). Staying in the shared background layer keeps both
            // paint topology and hit-test topology identical to `main`; we
            // instead remember where the band's shapes start and end within
            // that single `PaintList` and hand back that `[start, end)` range
            // for `App::take_terminal_band_range`, which `run_frame` uses to
            // slice `full_output.shapes` into head/band/tail and paint each
            // separately.
            //
            // Capture point justification: nothing between `available_rect`
            // above and here paints into the background layer. The
            // intervening code only reads window-manipulation state, shows
            // dialogs (save-layout prompt, paste/broadcast/close guards,
            // about window, welcome overlay — all `egui::Window`, which is
            // backed by an `Area` with its own distinct `LayerId`, never
            // `LayerId::background()`), dispatches queued menu actions (no
            // painting), and registers pane-border drag sensors via
            // `ui.interact()` (which does not append any shape). So the
            // background layer's `PaintList` has not grown since the menu
            // bar / tab bar chrome painted (before this `CentralPanel`
            // closure began); capturing the count here bounds the range to
            // exactly the band.
            let band_shape_start = ctx.graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or(0, |list| list.all_entries().len())
            });

            // ── Prepare the window post-processing FBO ────────────
            //
            // When a user GLSL shader is active (or about to become active),
            // all panes render into a shared window FBO.  We clear it once
            // per frame here, before any pane draws into it, so stale content
            // from the previous frame does not bleed through.
            //
            // We also schedule this callback when `pending_shader` is set so
            // that the very first frame after a shader is enabled already has
            // the FBO ready for pane callbacks.  A pending shader *clear* is
            // applied here too, before the panes draw: the FBO is gone by the
            // time they run, so they render to egui's framebuffer on that
            // frame instead of into an FBO that nothing would composite.
            {
                let wpr_guard = win
                    .window_post
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let wpr_active = wpr_guard.is_active();
                let shader_activation_pending = wpr_guard.pending_shader.is_some();
                drop(wpr_guard);

                if wpr_active || shader_activation_pending {
                    let wpr_for_clear = Arc::clone(&win.window_post);
                    ui.painter().add(egui::PaintCallback {
                        rect: available_rect,
                        callback: Arc::new(CallbackFn::new(move |info, painter| {
                            let gl = &Gl::real(painter.gl());
                            let vp = info.viewport_in_pixels();
                            let mut wpr = wpr_for_clear
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            wpr.prepare_for_pane_draws(
                                gl,
                                vp.width_px,
                                vp.height_px,
                                painter.intermediate_fbo(),
                            );
                        })),
                    });
                }
            }

            // Clone the per-window partial-present flag once, before the pane
            // loop, so each pane's `show()` can pass it into its PaintCallback
            // without re-borrowing `win` while `win` is mutably borrowed in
            // the loop.
            let present_region_for_panes = std::sync::Arc::clone(&win.present_region);

            // Resize overlay: whether any pane's char grid
            // changed this frame (reported by the sizing pass below). Only a
            // trigger — the displayed dimensions are recomputed from the
            // whole window content area after the loop, where `win.tabs` is
            // no longer borrowed. Captured here rather than written straight
            // to `win.published`'s resize-overlay state because the
            // per-pane loop mutably borrows `win.tabs`.
            let mut grid_size_changed = false;

            // Frame-profiling harness: cumulative time spent this
            // frame inside `terminal_widget.show()` across every pane in
            // `pane_layout` (accumulated inside the loop below).
            #[cfg(feature = "frame-profiling")]
            let mut phase_panes_this_frame = std::time::Duration::ZERO;

            // Clear last frame's published pointer-report
            // geometry snapshot before the per-pane loop republishes one
            // entry per still-live pane below. Panes come and go
            // (split/close), so this must happen unconditionally every
            // frame rather than only on some branch — otherwise a closed
            // pane's snapshot (and the terminal-rect origin
            // `pane_terminal_origin` derives from it) would linger in
            // `win.published` forever.
            win.published.clear_pane_pointer_report_inputs();
            win.published.clear_pane_hover_targets();

            // The history loaders and the search threads wake this window
            // through its repaint handle, cloned here because the loop below
            // borrows `win.tabs`.
            let window_wake_handle = Arc::clone(&win.repaint_handle);

            // Size every pane before any is drawn: the shown tab's panes are
            // sent their live resizes, then the panes of hidden tabs are kept
            // at the size they would have if shown, from the same layout,
            // central rect, cell metrics and font size so the two cannot
            // disagree. Nothing hidden is drawn: that half only sends resizes.
            //
            // The batch of panes resizing at once is shared by every window.
            // This window was removed from the map for the frame, so the sum
            // over the map is exactly the other windows' share.
            let other_windows_in_flight: usize = self
                .windows
                .values()
                .map(|other| other.hidden_sizing.in_flight_len())
                .sum();
            let sizing = hidden_sizing::size_window_panes(
                &mut win.tabs,
                &mut win.hidden_sizing,
                &tab_layout,
                hidden_sizing::HiddenGeometry {
                    central_rect,
                    metrics: grid_metrics,
                    fonts: hidden_sizing::FontSizes {
                        base: self.config.font.size,
                        active: effective,
                    },
                },
                // A hidden tab zoomed to another size is laid out at that
                // size's cells; the font manager measures it without
                // switching to it.
                hidden_sizing::CellSizes::new((font_width, font_height), ppp, &|size_pt| {
                    let (w, h) = win.terminal_widget.cell_size_at(size_pt)?;
                    Some((usize::value_from(w).ok()?, usize::value_from(h).ok()?))
                }),
                now,
                other_windows_in_flight,
            );
            if sizing.grid == hidden_sizing::ActiveGridChange::Changed {
                grid_size_changed = true;
            }
            if let Some(wake) = sizing.wake {
                let delay = wake.saturating_duration_since(now);
                shortest_repaint_delay =
                    Some(shortest_repaint_delay.map_or(delay, |prev| prev.min(delay)));
            }

            // Whether hovering may move focus this frame: one answer for all
            // panes. `drawn_tab_bar_drag` is `Dragging` on exactly the frames
            // the tab bar owns the pointer.
            let hover_focus = hover_focus_this_frame(
                ui.ctx(),
                terminal_hold,
                drawn_tab_bar_drag.into(),
                panes_under_pointer(
                    win.active_pane_at_frame_end,
                    shown_pane(&win),
                    &win.prev_chrome_tab_snapshot,
                    &pane_layout,
                ),
            );

            // What the pane title bars show this frame, and where that differs
            // from the last one. After the window-command drain, so a new
            // title is shown on the frame that read it.
            win.pane_title_bars.refresh(
                win.tabs.active_tab(),
                &pane_layout,
                central_rect,
                tab_layout.borders,
                &grid_metrics,
            );

            win.pane_surrounds.begin();
            for (pane_id, pane_rect) in &pane_layout {
                // The interior of the pane rect once room is left for the
                // borders and any title bar: what the terminal draws into.
                let areas = pane_grid::pane_rects(
                    geometry_interop::rect_from_egui(*pane_rect),
                    central_rect,
                    tab_layout.borders,
                    &grid_metrics,
                );
                let content_rect = geometry_interop::rect_to_egui(areas.content);
                let bar_rect = areas.title_bar.map(geometry_interop::rect_to_egui);

                // Look up the pane mutably for render.
                let pane_id = *pane_id;
                let tab = win.tabs.active_tab_mut();
                let Some(pane) = tab.pane_tree.find_mut(pane_id) else {
                    // A dialog earlier in the frame (a forced close) can remove
                    // a pane after the layout was taken, so the layout may
                    // still name it.
                    debug!(
                        "Pane {pane_id} was closed after the layout was taken; not rendering it"
                    );
                    continue;
                };

                // Load this pane's snapshot and sync scroll offset.
                #[cfg(feature = "frame-profiling")]
                let snapshot_timer = freminal_windowing::frame_times::time(
                    freminal_windowing::frame_times::AppPhase::SnapshotLoad,
                );
                let pane_snap = pane.arc_swap.load();
                #[cfg(feature = "frame-profiling")]
                drop(snapshot_timer);
                follow_reflow(&mut pane.view_state, &pane_snap, &pane.input_tx);
                pane.view_state
                    .search_state
                    .set_repaint_handle(&window_wake_handle);
                if pane.view_state.scroll_offset != pane_snap.scroll_offset {
                    pane.view_state.scroll_offset = pane_snap.scroll_offset;
                }

                // OSC 1338 HISTFILE reload trigger.  When the
                // shell-integration scripts publish a new HISTFILE path
                // through `OSC 1338 ; HISTFILE=<path> ST`, the snapshot's
                // `shell_histfile` will diverge from the last value we
                // observed for this pane.  On change, spawn an
                // OSC-priority loader (`SEED_SEQ_OSC=1`) which CAS-wins
                // over the env-derived load published earlier at spawn
                // time.  The decision is factored into a pure function
                // (`classify_osc_reload`) so the comparison logic is
                // exhaustively unit-tested independently of egui.
                {
                    use crate::gui::shell_history::OscReloadDecision;
                    let decision = crate::gui::shell_history::classify_osc_reload(
                        pane.shell_program.as_deref(),
                        pane_snap.shell_histfile.as_deref(),
                        pane.shell_histfile_last_seen.as_deref(),
                    );
                    crate::gui::shell_history::log_osc_reload_decision(pane_id, &decision);
                    match decision {
                        OscReloadDecision::NoChange => {}
                        OscReloadDecision::SpawnLoad { program, path } => {
                            crate::gui::shell_history::spawn_loader_with_path(
                                program,
                                path,
                                std::sync::Arc::clone(&pane.history_seed),
                                crate::gui::shell_history::repaint_wake(Arc::clone(
                                    &window_wake_handle,
                                )),
                            );
                            pane.shell_histfile_last_seen
                                .clone_from(&pane_snap.shell_histfile);
                        }
                        OscReloadDecision::NoProgramAvailable { .. } => {
                            pane.shell_histfile_last_seen
                                .clone_from(&pane_snap.shell_histfile);
                        }
                        OscReloadDecision::Cleared => {
                            pane.shell_histfile_last_seen = None;
                        }
                    }
                }

                let is_echo_off = self.config.security.password_indicator
                    && pane.echo_off.load(std::sync::atomic::Ordering::Relaxed);
                let is_active = pane_id == active_pane_id;

                // What this pane asks the scheduler for.
                //
                // The PTY thread publishes a new `Arc<TerminalSnapshot>` only
                // when real output arrives (a few times/sec under a settled
                // full-screen TUI like btop), but this `update()` runs every
                // frame and re-reads whatever snapshot is currently published.
                // Missing a real update is impossible without any wake from
                // here: every `build_snapshot` in the PTY thread that changes
                // what is drawn is paired with its own `request_repaint_after`
                // (min-merged into the wake schedule after any frame already
                // running), so a new snapshot always gets a frame that draws
                // it. This only asks for the periodic wakes of a blinking
                // cursor or blinking text.
                let pane_focus = if is_active {
                    PaneFocus::Active
                } else {
                    PaneFocus::Inactive
                };
                let repaint_need = pane_repaint_need(
                    &mut pane.render_cache,
                    &pane_snap,
                    &CursorAppearanceInputs {
                        snapshot_visible: CursorVisibility::from_bool(pane_snap.show_cursor),
                        echo: EchoState::from_echo_off(is_echo_off),
                        focus: cursor_focus(pane_focus, WindowFocus::from_bool(window_focused)),
                        style: pane_snap.cursor_visual_style.clone(),
                        unfocused_style: self.config.cursor.unfocused_style,
                    },
                    pane_focus,
                );
                // Why a pane does or does not ask for a blink wake: a blinking
                // cursor that is hidden, unfocused or steady asks for none, and
                // the window then sleeps until something else wakes it.
                #[cfg(feature = "frame-profiling")]
                tracing::debug!(
                    target: "freminal::repaint_need",
                    pane = ?pane_id,
                    focus = ?pane_focus,
                    window_focused,
                    show_cursor = pane_snap.show_cursor,
                    style = ?pane_snap.cursor_visual_style,
                    delay = ?repaint_need.delay,
                    "pane repaint need"
                );

                // Broadcast input: only the active pane fans out its
                // keyboard input, and only to the *other* panes. Non-active
                // panes and the broadcast-off case pass an empty slice.
                let key_broadcast_targets: Vec<BroadcastTarget> = if is_active {
                    broadcast_senders
                        .iter()
                        .filter(|(id, _)| *id != pane_id)
                        .map(|(_, target)| target.clone())
                        .collect()
                } else {
                    Vec::new()
                };

                // Build a RecordingContext for this pane if recording is active.
                // Hold the Arc locally so the borrow in `RecordingContext.handle`
                // remains valid for the lifetime of `rec_ctx`.
                let rec_window_id = self.recording_window_id(window_id);
                let rec_handle = self.recording_swap.load_full();
                let rec_ctx = rec_handle.as_ref().map(|h| {
                    freminal_terminal_emulator::recording::RecordingContext {
                        handle: h,
                        window_id: rec_window_id,
                        // Saturating `u64 -> u32` for recording: pane IDs are
                        // monotonic from 0 and never approach u32::MAX.
                        pane_id: u32::try_from(pane_id.raw()).unwrap_or(u32::MAX),
                        // Raw flag (not gated on `password_indicator`): input
                        // is redacted from the recording while echo is off.
                        echo_off: &pane.echo_off,
                    }
                });

                // Render this pane into a child UI scoped to its content rect.
                // show() returns a `PaneShowOutcome`. `left_clicked` is true when a
                // primary left-click was pressed inside this pane's rect — used
                // below for click-to-focus. `copy_notice` says whether a link was
                // copied from the context menu this frame, used below to route the
                // "Copied to clipboard" toast.
                // Selection copies are completed by the per-window poll before
                // the pane loop.
                // Frame-profiling harness: time only this pane's
                // `terminal_widget.show()` call (via the `scope_builder`
                // wrapper), summed across every pane into
                // `phase_panes_this_frame`.
                #[cfg(feature = "frame-profiling")]
                let pane_show_start = std::time::Instant::now();
                let ligatures = self.pane_ligatures(pane);
                let surround = PaneSurrounds::reserve(
                    ui.painter(),
                    geometry_interop::rect_to_egui(pane_grid::pane_surround(
                        areas.content,
                        central_rect,
                        panel_rect,
                    )),
                );
                let show_result =
                    ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |pane_ui| {
                        win.terminal_widget.show(
                            pane_ui,
                            &pane_snap,
                            ligatures,
                            &mut pane.view_state,
                            &pane.render_state,
                            &mut pane.render_cache,
                            &pane.input_tx,
                            &pane.search_buffer_rx,
                            terminal_hold,
                            border_drag_active,
                            window_fill,
                            self.config.ui.background_image_opacity,
                            self.config.ui.background_image_mode,
                            &self.config.command_blocks,
                            gutter_inset_logical,
                            &self.binding_map,
                            is_echo_off,
                            is_active,
                            WindowFocus::from_bool(window_focused),
                            pane_id,
                            rec_ctx.as_ref(),
                            &key_broadcast_targets,
                            &present_region_for_panes,
                            split_border_hover,
                            &mut pane.life,
                            keyboard,
                        )
                    });
                #[cfg(feature = "frame-profiling")]
                {
                    phase_panes_this_frame += pane_show_start.elapsed();
                }
                win.pane_surrounds
                    .paint(ui.painter(), &surround, &pane.render_state);
                let mut outcome = show_result.inner;
                self.handle_pane_requests(
                    window_id,
                    pane_id,
                    &mut outcome,
                    &win.terminal_widget.links,
                    &win.repaint_handle,
                    &mut all_deferred_actions,
                );
                let PaneShowOutcome {
                    left_clicked,
                    middle_click_paste,
                    reset_refused,
                    ..
                } = outcome;
                if reset_refused == ResetRefusal::PaneHeld {
                    win.refused_resets.push(pane_id);
                }

                // Drain this pane's in-frame repaint needs
                // (bell flash, cursor trail, animated image, gutter hover,
                // scrollbar damage — folded into `pane.render_cache` by
                // `show()` rather than requested on the `Context` directly)
                // and fold the shortest into the frame-wide aggregate so the
                // need is visible to `App::take_terminal_requested_delay`.
                if let Some(delay) = pane.render_cache.take_pending_repaint_delay() {
                    shortest_repaint_delay =
                        Some(shortest_repaint_delay.map_or(delay, |prev| prev.min(delay)));
                }

                // Lift this pane's
                // pointer-report geometry snapshot — computed by `show()`
                // above and recorded into
                // `pane.render_cache.pointer_report_inputs` — into the
                // published, out-of-frame-readable type. Read directly from
                // the cache (not recomputed from `content_rect` +
                // `gutter_inset_logical`) so the published value can never
                // drift from what `show` actually drew. This is also the
                // sole source of `pane_terminal_origin`'s answer (its
                // `terminal_rect.min`) — see that getter's doc.
                win.published.publish_pane_pointer_report_inputs(
                    pane_id,
                    pane.render_cache.pointer_report_inputs,
                );
                // A drag motion that arrived before this frame recorded
                // whether the pane reported the held press was held back (see
                // `maybe_send_immediate_motion_report`); the press report is
                // queued on the pane's channel by now, so the drag goes after
                // it. A held pane's child has ended and takes no reports.
                if pane.life.accepts_reports() {
                    crate::gui::terminal::pty_mouse_report::replay_pending_drag_motion(
                        &mut pane.view_state,
                        &pane_snap,
                        &pane.input_tx,
                        Some(pane.render_cache.pointer_report_inputs),
                        win.held_pointer_button,
                    );
                } else {
                    pane.view_state.pending_drag_motion = None;
                }
                // The hover-target description `show()` resolved the cursor
                // icon against, lifted the same way for the pointer-motion
                // gate.
                win.published
                    .publish_pane_hover_targets(pane_id, &pane.render_cache.hover_targets);

                // Drain any egui-blocked raw key events queued
                // this frame (keypad operators/directional, media,
                // print/pause/menu keys) for the active pane. Each carries its
                // own key record, with the per-side modifier state of the
                // event, so nothing here reads the window's state; the drain
                // runs here because it needs this pane's snapshot and the
                // same overlay and border-drag gates `show()` used. It runs
                // after `show()`, so a raw key is sent after the pane's other
                // input of the frame.
                if is_active && !win.pending_raw_keys.is_empty() {
                    // Per-pane overlays (search, command-history palette,
                    // right-click context menu) also own keyboard input and
                    // suppress normal terminal input; queued raw keys must be
                    // gated the same way so they cannot bypass those overlays.
                    // A pane-border drag-to-resize is another suppression
                    // cause: the same "no terminal input while
                    // a border drag is active" invariant that `show()` is
                    // handed via `border_drag_active` must also apply here,
                    // or queued raw keys leak keypad/media keys to the PTY
                    // mid-resize.
                    //
                    // `show()` has already advanced the one-frame release
                    // tails, so the cache holds its decision for this frame;
                    // reading it keeps the drain and the widget on one
                    // definition, including the frame in which a dialog
                    // closes.
                    // An overlay (rename/paste/close/broadcast dialog, menu,
                    // welcome/about window, save-layout, or a per-pane
                    // search/history/context menu) owning the keyboard this
                    // frame or having just released it, and a pane-border
                    // drag in progress or just ended, hold the keys back: they
                    // are dropped instead of forwarded to the PTY, so
                    // intercepted keys cannot bypass the overlay or leak
                    // during a resize.
                    let drained = crate::gui::terminal::input::deliver_pending_raw_keys(
                        win.terminal_widget.raw_key_queue(&mut win.pending_raw_keys),
                        pane.render_cache.raw_key_suppression(&pane.view_state),
                        &pane.input_tx,
                        &pane_snap,
                        &key_broadcast_targets,
                        self.config.keyboard.macos_option_as_alt,
                        &mut pane.life,
                    );
                    // Keys typed into the pane count as the user seeing what
                    // its program reported; keys that never reached it do not.
                    if drained == crate::gui::terminal::input::RawKeyDrain::Sent {
                        pane.view_state
                            .program_status_ack
                            .acknowledge(&pane_snap.program_status);
                    }
                }

                // ── Command history palette overlay (Ctrl+Shift+M) ───
                // Rendered here (not in `widget.show`) because the palette
                // needs `Pane`-owned data — `recent_commands`,
                // `history_seed`, and the `command_texts` cache — that the
                // widget does not have access to.  The palette is an
                // `egui::Area` overlay so its render order relative to the
                // widget body does not matter; what matters is that
                // `Pane` is in scope here.
                if pane.view_state.command_history.is_open {
                    use crate::gui::command_history::PaletteAction;
                    // Hold the Arc for the duration of the palette call
                    // so the borrow into `entries` remains valid.
                    let seed_arc = pane.history_seed.load_full();
                    let seed: Option<&Vec<String>> = if seed_arc.entries.is_empty() {
                        None
                    } else {
                        Some(seed_arc.entries.as_ref())
                    };
                    let action = crate::gui::command_history::show_command_history_palette(
                        ui,
                        &mut pane.view_state.command_history,
                        content_rect,
                        pane_id,
                        keyboard.input_of(pane_id, PaneSurface::CommandHistory),
                        crate::gui::command_history::HistorySources {
                            seed,
                            recent: &pane.recent_commands,
                            texts: &pane.command_texts,
                        },
                    );
                    match action {
                        PaletteAction::None => {}
                        PaletteAction::Close => {
                            pane.view_state.command_history.close();
                            crate::gui::command_history::log_close(pane_id);
                        }
                        PaletteAction::Submit(text) => {
                            let len = text.len();
                            // A recalled command is input meant for the
                            // program: a held pane closes instead of
                            // receiving it.
                            if crate::gui::command_history::submit_command_text(pane, &text)
                                == crate::gui::command_history::CommandSubmit::SendFailed
                            {
                                crate::gui::command_history::log_submit_failure(pane_id, len);
                            }
                            pane.view_state.command_history.close();
                            crate::gui::command_history::log_close(pane_id);
                        }
                    }
                }

                // A key, drop or recalled command for a held pane's ended
                // program marked it to close above; the next frame closes it,
                // so make sure that frame runs.
                win.follow_up
                    .request_for_held_close(pane.life, &win.consent);

                // Focus transfer: a non-active pane is focused either
                // by an explicit left-click or (when focus-follows-mouse is
                // enabled) by the mouse hovering it. Following the mouse only
                // changes the *focused* (keyboard target) pane; it does not
                // retarget in-flight mouse input. Tab switching is unaffected.
                // The pointer is over at most one pane at a time, so this cannot
                // flicker between panes within a frame.
                let pointer_pos = ui.ctx().pointer_hover_pos();
                let pointer_on_pane = pointer_over_pane(pointer_pos, content_rect, bar_rect);
                // The title bar is outside what the terminal senses, so a
                // press on it is found here.
                let bar_press = title_bar_press(
                    ui.ctx(),
                    bar_rect,
                    pane_id,
                    terminal_hold,
                    win.published.chrome_border_rects(),
                );
                // A dialog, or another pane's search bar or list hanging over
                // this pane, takes the pointer: neither a click nor a hover
                // on it is meant for the pane.
                let reach = pointer_reach(ui.ctx(), pointer_pos, pane_id);
                // Freeze focus while dragging a pane divider so the active pane
                // doesn't flicker between panes as the pointer moves.
                // On release, focus is set to the pane under the
                // pointer (see the drag_stopped handler).
                //
                // The same holds while the tab bar owns the pointer: a tab
                // dragged across a split pane (or a cancelled drag whose
                // button is still down) says nothing about where the user
                // wants keyboard focus, so only the hover arm yields; a click
                // still focuses. The hover arm also yields while an overlay
                // holds the terminals back, and on a frame the pointer did not
                // move (`hover_focus`).
                let should_focus = !is_active
                    && !border_drag_active
                    && (bar_press == TitleBarPress::Pressed
                        || reach == PointerReach::Reaches
                            && crate::gui::panes::should_focus_inactive_pane(
                                left_clicked,
                                self.config.tabs.focus_follows_mouse,
                                pointer_on_pane,
                                hover_focus,
                            ));
                if should_focus {
                    // Switches the active pane (with the focus event pair)
                    // and requests the frame that draws the new border.
                    win.focus_pane_in_active_tab(pane_id);
                }

                // A press on this pane's own search bar or history list
                // focuses it too, including on a part that hangs over a
                // neighbour. The terminal does not see those presses.
                if !border_drag_active {
                    focus_pressed_surface(ui.ctx(), &mut win, pane_id);
                }

                // A middle click the terminal kept pastes the PRIMARY selection
                // into the pane that was clicked. An inactive pane is focused
                // first, as a left click does; the read finishes later and
                // stashes the paste in that pane (`finish_clipboard_read`).
                if middle_click_paste == MiddleClickPasteRequest::Requested
                    && reach == PointerReach::Reaches
                {
                    let read_policy = self.config.security.kitty_clipboard_read;
                    super::clipboard_reads::begin_middle_click_paste(
                        &mut win,
                        pane_id,
                        read_policy,
                        |read| {
                            let primary = freminal_windowing::SelectionKind::Primary;
                            match read {
                                super::paste_events::PasteRead::Text => {
                                    handle.request_clipboard_text(window_id, primary)
                                }
                                super::paste_events::PasteRead::MimeList => {
                                    handle.request_clipboard_mime_list(window_id, primary)
                                }
                            }
                        },
                    );
                }

                // Advance text blink cycle for this pane if it has blinking text.
                if pane_snap.has_blinking_text {
                    // Re-borrow after the allocate_new_ui closure.
                    let tab = win.tabs.active_tab_mut();
                    if let Some(p) = tab.pane_tree.find_mut(pane_id) {
                        p.view_state.tick_text_blink();
                    }
                }

                // Fold this pane's repaint delay into the frame's.
                //
                // A blink-style cursor only needs the periodic ~500ms wake
                // when the cursor is ACTUALLY on screen — i.e. exactly the
                // condition the drawing side gates on (the appearance resolved
                // by `resolve_cursor_appearance` in
                // `terminal/cursor_appearance.rs` from DECTCEM visibility, echo
                // state, pane/window focus, and the configured style; the
                // wake is needed only when that appearance is a blinking
                // `Solid` one). Scheduling the wake off the configured
                // cursor *style* alone (ignoring `show_cursor`) is a real
                // over-repaint bug: a full-screen TUI that hides the cursor
                // via DECTCEM (`\e[?25l`) — btop, vim, htop, less, … — keeps
                // the default blink *style*, so the terminal wakes ~2x/sec to
                // redraw an unchanged, cursor-hidden screen forever. Gating on
                // the real cursor visibility lets those idle-at-hidden-cursor
                // frames drop to zero. The same resolved appearance also stops
                // an inactive pane or unfocused window from waking: their
                // cursor is steady.
                //
                // The focus is derived by the one shared rule,
                // `terminal::cursor_appearance::cursor_focus` (an unfocused
                // window wins over an inactive pane), and the appearance by
                // the one shared `resolve_cursor_appearance`; this gate keeps
                // no copy of either. The configured `unfocused_style` is
                // passed through for fidelity with the drawing side, but the
                // wake decision never depends on it: every non-`Focused`
                // focus is steady whatever the style.
                //
                // `pane_repaint_need` applied all of that before the pane was
                // drawn; this folds its answer into the frame's delay.
                if repaint_need.blink_wake == BlinkWakeGate::Suppressed {
                    win.frame_stats.blink_wake_suppressed =
                        win.frame_stats.blink_wake_suppressed.saturating_add(1);
                }
                if let Some(delay) = repaint_need.delay {
                    shortest_repaint_delay =
                        Some(shortest_repaint_delay.map_or(delay, |prev| prev.min(delay)));
                }
            }

            win.pane_surrounds.finish();

            // A pane the loop above did not run (a tab that is not shown, a pane
            // a zoom hides) takes none of the frame's input, so the release of
            // a press it recorded cannot reach it: forget the records.
            forget_presses_of_unshown_panes(&mut win.tabs, &pane_layout);

            // Resize overlay: show a transient cols×rows HUD only
            // on a genuine OS-window resize, not the grid changes from a pane
            // close (which resets the survivors' last_sent_size to (0, 0)) or
            // a zoom toggle (which changes the grid of the panes shown), nor
            // the first geometry observation on window creation.
            // New tabs and splits do not reset it: a pane starts with its
            // spawn grid recorded as sent.
            // Split-border drags are excluded: the whole-window readout does
            // not change when an internal border moves. See `resize_is_genuine`
            // and `window_genuinely_resized`.
            //
            // `grid_size_changed` is only a TRIGGER (did any pane's char
            // grid change this frame); the displayed dimensions are the
            // WHOLE terminal content area, not one pane's — the overlay is
            // window-scoped. It is the grid of the whole central rect (which
            // the overlay centers in), counted as a pane's grid is, so it has
            // no title bar taken off it. For a single-pane window this is the
            // size the program is told; for a split layout it is an
            // approximate whole-window reading (each pane pays the gutter
            // and title bar individually), which is acceptable for a
            // transient readout.
            if self.config.notifications.show_resize_overlay
                && super::window::resize_is_genuine(grid_size_changed, window_genuinely_resized)
            {
                let window_grid = pane_grid::pane_grid(central_rect, &grid_metrics);
                win.published
                    .start_resize_overlay(super::window::ResizeOverlayState {
                        size: (window_grid.cols, window_grid.rows),
                        last_update: now,
                    });
            }

            // ── Frame-damage aggregation ───────────────────────
            //
            // Decide whether this whole frame was a pure cursor-only update,
            // so the windowing layer may skip the full-framebuffer clear and
            // present only the changed cursor region. This is deliberately
            // conservative: `Partial` is emitted ONLY when every condition
            // below positively proves nothing but the cursor blinked/moved.
            // Any doubt falls through to `Full` (a normal clear + present),
            // which is always correct. The windowing layer additionally
            // requires `buffer_age() == 1` before honoring `Partial`, so a
            // false positive here still cannot corrupt the frame on a fresh
            // or aged back buffer — but we avoid false positives regardless.
            //
            // See `stage_frame_damage`'s doc for the full decision rationale,
            // the mandatory double-write contract with
            // `compose_with_chrome_damage` (write #2, near the end of
            // `update()`), and why `pointer_over_chrome` must hit-test `win`'s
            // own chrome rects rather than call `self.is_chrome_interactive_at`.
            let (frame_damage, damage_obs) = stage_frame_damage(
                &win,
                ctx,
                &pane_layout,
                active_pane_id,
                &FrameDamageInputs {
                    ui_overlay_open,
                    active_pane_changed,
                    border_drag_active,
                },
                &self.toasts,
            );
            win.pending_frame_damage = frame_damage;
            let shader_recomposites = damage_obs.shader_recomposites;
            let toast_active = damage_obs.toast_active;
            let foreground_overlay_open = damage_obs.foreground_overlay_open;
            let per_pane_damage = damage_obs.per_pane_damage;
            let active_pane_damage = damage_obs.active_pane_damage;
            let pane_popups = damage_obs.pane_popups;
            win.pointer_chrome = damage_obs.pointer_chrome;

            // Frame-profiling harness (feature-gated).
            //
            // `frame_damage_none_precomposition` counts frames where the
            // partial-present-only decision (before `compose_with_chrome_damage` can
            // upgrade it) came out to
            // [`freminal_windowing::FrameDamage::None`] -- `decide_frame_damage` has a
            // representation for "nothing changed" distinct from "something needs a full rebuild", so this is a
            // direct read of `win.pending_frame_damage` (the value just
            // assigned above) rather than a hand-rolled recomputation of
            // the same per-pane facts `decide_frame_damage` already
            // consumed.
            //
            // Replaces the old `zero_change_presented` counter: a frame
            // counted here is now typically NOT presented at all (the
            // windowing layer skips the clear, every GL primitive paint,
            // and the swap) -- the opposite of what that name claimed. The
            // FINAL (post-composition) classification is counted
            // separately, in `frame_damage_none` near
            // `compose_with_chrome_damage`, since composition can still
            // upgrade this frame to `Full` if the chrome changed.
            #[cfg(feature = "frame-profiling")]
            {
                if matches!(
                    win.pending_frame_damage,
                    freminal_windowing::FrameDamage::None
                ) {
                    win.frame_stats.frame_damage_none_precomposition = win
                        .frame_stats
                        .frame_damage_none_precomposition
                        .saturating_add(1);
                }
            }

            // Diagnostic frame-attribution stats (reuses the partial-present damage
            // signal). One `update()` == one drawn frame; classify the active
            // pane's damage so a CPU investigation can see, without a
            // profiler, how many drawn frames were genuinely-unchanged
            // (no CPU rebuild), cursor-only patches, or full vertex rebuilds.
            {
                let stats = &mut win.frame_stats;
                stats.frames_drawn = stats.frames_drawn.saturating_add(1);
                match active_pane_damage {
                    Some(crate::gui::renderer::PaneFrameDamage::Unchanged) => {
                        stats.unchanged = stats.unchanged.saturating_add(1);
                    }
                    Some(crate::gui::renderer::PaneFrameDamage::CursorOnly(_)) => {
                        stats.cursor_only = stats.cursor_only.saturating_add(1);
                    }
                    // A `Region` frame is still a full vertex
                    // rebuild -- only its reported *damage* is bounded, per
                    // `PaneFrameDamage::Region`'s own doc -- so it counts
                    // alongside `Full` here, consistent with `stats.full`'s
                    // doc ("a `Full` frame rebuilds the visible vertex
                    // data"). Distinguishing the two is a `frame-profiling`
                    // counter that does not exist.
                    Some(
                        crate::gui::renderer::PaneFrameDamage::Full
                        | crate::gui::renderer::PaneFrameDamage::Region(_),
                    )
                    | None => {
                        stats.full = stats.full.saturating_add(1);
                    }
                }
                if stats
                    .frames_drawn
                    .is_multiple_of(super::window::FrameStats::FLUSH_EVERY)
                {
                    // `debug!`, not `info!`: this is an investigative
                    // diagnostic for chasing idle-CPU / over-repaint issues,
                    // not end-user-facing telemetry. At `info` it would write
                    // a line to the user's persistent log every ~2s of active
                    // use forever; keep it out of the default log stream.
                    tracing::debug!(
                        frames_drawn = stats.frames_drawn,
                        unchanged = stats.unchanged,
                        cursor_only = stats.cursor_only,
                        full = stats.full,
                        blink_wake_suppressed = stats.blink_wake_suppressed,
                        "frame-attribution stats (diagnostic): drawn frames split \
                         by active-pane damage class; blink_wake_suppressed = \
                         ~2Hz phantom wakes avoided by the show_cursor gate"
                    );
                }
            }

            // ── Chrome-damage signals ───────────────────
            //
            // Stage the individual signals this frame, computed from
            // values already available here (several — `ui_overlay_open`,
            // `active_pane_changed`, `shader_recomposites`, `ppp_changed`,
            // `chrome_focus_changed`, per-pane bell state — only exist inside
            // this `CentralPanel` closure). The final `ChromeDamage` decision
            // additionally needs the after-toast-render dismissible-presence
            // sample, which can only be taken once this closure returns (the
            // toast overlay renders after it) — so `win.published`'s staged
            // chrome signals are a staging value, combined into
            // `win.pending_chrome_damage` near the end of `update()`.
            let chrome_signals = stage_chrome_frame(
                &mut win,
                chrome_snapshot,
                &pane_layout,
                available_rect,
                zoomed_pane,
                &per_pane_damage,
                &ChromeSignalInputs {
                    ui_overlay_open,
                    chrome_style_changed,
                    active_pane_changed,
                    shader_recomposites,
                    toast_active,
                    chrome_size_changed,
                    ppp_changed,
                    chrome_focus_changed,
                    chrome_warming_up,
                    foreground_overlay_open,
                    menu_dropdown: drawn_menu_dropdown,
                    tab_bar_popup: drawn_tab_bar_popup,
                    tab_bar_tooltip: drawn_tab_bar_tooltip,
                    tab_bar_drag: drawn_tab_bar_drag,
                    pane_popups,
                    recording_dot: drawn_recording_dot,
                },
            );
            win.published.publish_pending_chrome_signals(chrome_signals);

            // Frame-profiling diagnostic: count which individual
            // signal(s) fired this frame, indexed identically to
            // `ChromeSignals::named_fields()`'s exhaustive destructure (see
            // that method's doc for why a future 16th field cannot be
            // silently missed here). More than one signal can fire the same
            // frame; every one that did gets counted, not just the first.
            #[cfg(feature = "frame-profiling")]
            for (i, (_, fired)) in win
                .published
                .pending_chrome_signals()
                .named_fields()
                .into_iter()
                .enumerate()
            {
                if fired {
                    win.frame_stats.chrome_signal_fired_counts[i] =
                        win.frame_stats.chrome_signal_fired_counts[i].saturating_add(1);
                }
            }

            // ── Window-level post-processing pass ────────────────────
            //
            // When a user GLSL shader is active, the window FBO now contains
            // the composited terminal content from all panes.  We draw it
            // through the user shader back to egui's framebuffer.
            //
            // A pending shader clear should never be seen here: the pre-pane
            // callback consumes it before the panes draw, and nothing queues
            // one between that callback and this one. If one does arrive,
            // `post_pass` still applies it, but the panes have already drawn
            // into the FBO it destroys, so that frame's grid would be lost.
            //
            // This callback is registered BEFORE pane borders so the borders
            // are painted on top of the shader output.
            {
                let wpr_check = win
                    .window_post
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let shader_active = wpr_check.is_active();
                let pending = wpr_check.pending_shader.is_some();
                // The paint callback below consumes `pending_shader` after
                // `update()` returns and stores a compile or init failure for
                // the next frame to drain; make sure that frame runs.
                win.follow_up.request_for_shader_hand_off(&wpr_check);
                drop(wpr_check);
                if shader_active || pending {
                    let frame_dt = ui.input(|i| i.stable_dt);
                    let wpr_for_post = Arc::clone(&win.window_post);
                    ui.painter().add(egui::PaintCallback {
                        rect: available_rect,
                        callback: Arc::new(CallbackFn::new(move |info, painter| {
                            let gl = &Gl::real(painter.gl());
                            let vp = info.viewport_in_pixels();
                            let mut wpr = wpr_for_post
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            wpr.post_pass(
                                gl,
                                vp.width_px,
                                vp.height_px,
                                frame_dt,
                                painter.intermediate_fbo(),
                            );
                        })),
                    });

                    // When the shader is active, request continuous repaints so
                    // the `u_time` uniform advances smoothly (~60 fps).
                    if shader_active {
                        let anim_delay = std::time::Duration::from_millis(16);
                        shortest_repaint_delay = Some(
                            shortest_repaint_delay.map_or(anim_delay, |prev| prev.min(anim_delay)),
                        );
                    }
                }
            }

            // ── Pane borders ─────────────────────────────────────────
            //
            // Draw "surround the active pane" highlighted borders.
            // Every edge of the active pane that is an interior divider is
            // highlighted full-length in the active color; the rest of each
            // divider is inactive. Outer window edges are never dividers, so
            // they are never highlighted. Each pane's own edges light up, so
            // stacked / nested panes stay distinguishable (a middle stacked
            // pane lights its top AND bottom; its neighbours light only the
            // shared edge).
            //
            // The one exception is a tab with EXACTLY two panes: they share a
            // single full-span divider, so surrounding either pane lights the
            // same line and the focused pane is indistinguishable. In that
            // case the divider is half-filled on the active pane's side
            // (the classic tmux behaviour).
            let keyboard_audience = if win.tabs.active_tab().broadcast_input {
                KeyboardAudience::EveryPane
            } else {
                KeyboardAudience::FocusedPane
            };
            if has_multiple_panes && zoomed_pane.is_none() {
                let painter = ui.painter();
                let ink = PaneBorderInk::of(&self.chrome_palette(&win), keyboard_audience);

                // The title bars, in the borders' colours. A tab of one pane,
                // or a zoomed one, has none.
                for (pane_id, rect, text) in win.pane_title_bars.bars() {
                    let standing = if pane_id == active_pane_id {
                        PaneStanding::Focused
                    } else {
                        PaneStanding::Unfocused
                    };
                    let id = egui::Id::unique(("pane_title_bar", pane_id));
                    let press_area = crate::gui::hover_focus::title_bar_press_area(
                        rect,
                        win.published.chrome_border_rects(),
                    );
                    title_bar(ui, id, rect, press_area, text, ink, standing);
                }

                // Rect of the currently focused pane; used to decide which
                // divider segments border it. Converted once here (rather
                // than per-border below) since `active_highlight_segment`
                // takes the toolkit-neutral `geometry::Rect`.
                let active_rect = pane_layout
                    .iter()
                    .find(|(id, _)| *id == active_pane_id)
                    .map(|(_, r)| geometry_interop::rect_from_egui(*r));

                let border_rects = win
                    .tabs
                    .active_tab()
                    .pane_tree
                    .split_borders(
                        geometry_interop::rect_from_egui(available_rect),
                        active_pane_id,
                    )
                    .unwrap_or_default();

                // Tolerance for matching a divider coordinate to a pane edge.
                let edge_epsilon: f32 = 1.0;

                // Exactly-two-pane tabs share a single divider; half-fill it
                // on the active pane's side rather than surrounding (which
                // would be ambiguous). `pane_layout` holds every leaf rect.
                let exactly_two_panes = pane_layout.len() == 2;

                let stroke = |from, to, color| {
                    painter.line_segment([from, to], egui::Stroke::new(border_width, color));
                };

                for border in &border_rects {
                    // `SplitBorder::rect` is the toolkit-neutral
                    // `geometry::Rect`; this loop paints with egui-only
                    // methods (`left_top`/`left_bottom`/`right_top`), so
                    // convert per-border here at the point of use.
                    let r = geometry_interop::rect_to_egui(border.rect);

                    if exactly_two_panes {
                        // Half-fill: the active pane's side gets the active
                        // color; the other half stays inactive.
                        // `active_subtree` is `First` when the active pane is
                        // the first child (top for a vertical line, left for
                        // a horizontal line).
                        let (first_color, second_color) = match border.active_subtree {
                            panes::ActiveSubtree::First => (ink.focused, ink.unfocused),
                            panes::ActiveSubtree::Second => (ink.unfocused, ink.focused),
                            panes::ActiveSubtree::Neither => (ink.unfocused, ink.unfocused),
                        };
                        match border.direction {
                            panes::SplitDirection::Horizontal => {
                                // Vertical line — split top/bottom.
                                let mid_y = f32::midpoint(r.min.y, r.max.y);
                                stroke(r.left_top(), egui::pos2(r.min.x, mid_y), first_color);
                                stroke(egui::pos2(r.min.x, mid_y), r.left_bottom(), second_color);
                            }
                            panes::SplitDirection::Vertical => {
                                // Horizontal line — split left/right.
                                let mid_x = f32::midpoint(r.min.x, r.max.x);
                                stroke(r.left_top(), egui::pos2(mid_x, r.min.y), first_color);
                                stroke(egui::pos2(mid_x, r.min.y), r.right_top(), second_color);
                            }
                        }
                        continue;
                    }

                    // 3+ panes: surround. The whole divider is drawn inactive
                    // first…
                    match border.direction {
                        panes::SplitDirection::Horizontal => {
                            stroke(r.left_top(), r.left_bottom(), ink.unfocused);
                        }
                        panes::SplitDirection::Vertical => {
                            stroke(r.left_top(), r.right_top(), ink.unfocused);
                        }
                    }

                    // …then the segment along the active pane's edge is
                    // redrawn full-length in the active color.
                    if let Some(seg) = active_rect
                        .and_then(|ar| panes::active_highlight_segment(border, ar, edge_epsilon))
                    {
                        let seg = geometry_interop::rect_to_egui(seg);
                        match border.direction {
                            panes::SplitDirection::Horizontal => {
                                stroke(seg.left_top(), seg.left_bottom(), ink.focused);
                            }
                            panes::SplitDirection::Vertical => {
                                stroke(seg.left_top(), seg.right_top(), ink.focused);
                            }
                        }
                    }
                }
            }

            // Broadcast label: when broadcast is active, paint a
            // small "BROADCAST" tag in the top-right corner of every visible
            // pane.  Top-right is chosen so it never collides with the
            // password-prompt lock icon (which lives in the tab/menu bar, not
            // the pane area).  Drawn for the zoomed pane too.
            if keyboard_audience == KeyboardAudience::EveryPane {
                for (pane_id, pane_rect) in &pane_layout {
                    let label_id = egui::Id::unique(("broadcast_label", *pane_id));
                    let bar = win.pane_title_bars.rect_of(*pane_id);
                    broadcast_label(ui, label_id, below_title_bar(*pane_rect, bar));
                }
            }

            // Resize overlay HUD. Its wake is folded into
            // `shortest_repaint_delay` like every other one.
            if let Some(hud_delay) =
                super::window::show_resize_overlay(ui, &mut win.published, available_rect, now)
            {
                shortest_repaint_delay =
                    Some(shortest_repaint_delay.map_or(hud_delay, |prev| prev.min(hud_delay)));
            }

            // ── Terminal band: capture the end of the shape range ──
            //
            // Read the background layer's current shape count as
            // `band_shape_end`, so `[band_shape_start, band_shape_end)` is
            // exactly the band's range within `LayerId::background()`'s
            // `PaintList`. `run_frame` slices `full_output.shapes` by this
            // range directly (the background layer drains first into
            // `full_output.shapes`), so — nothing
            // is cloned here: this is a pure read of the shape count, and
            // the real shapes are left in place in
            // `LayerId::background()`'s `PaintList` and drain into
            // `FullOutput.shapes` exactly as before. `run_frame`'s 3-way
            // split (head/band/tail, each tessellated and painted
            // separately, in that order) reconstructs the same total shape
            // set with the same paint order as the pre-single-call
            // path, so this frame renders byte-identically to before.
            //
            // Capture point justification (end): the resize overlay above is
            // the last thing the band paints into the background layer, so
            // `band_shape_end` is exactly the count after the pre-clear
            // callback through that overlay, i.e. exactly the end of the band.
            let band_shape_end = ctx.graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or(band_shape_start, |list| list.all_entries().len())
            });
            win.pending_terminal_band_range = band_shape_start..band_shape_end;

            if let Some(name) = confirmed_layout_name {
                self.save_layout_to_library(&name, &mut win);
            }
            // Handle key actions that couldn't be dispatched at the input
            // layer because they require full GUI state.
            for action in all_deferred_actions {
                self.dispatch_deferred_action(action, &mut win, window_id, handle);
            }
            self.apply_preset_choice(&mut win, preset_choice);

            // Say so, in the pane where each Reset Terminal was refused,
            // after every deferred action ran so a pane they closed gets
            // no toast.
            self.raise_held_pane_reset_toasts(&mut win, window_id);

            // Drain the active pane's pending pastes, oldest first: ones the
            // windowing layer injected as an `Event::Paste`, or ones a bound
            // `Paste` / `PasteUnsafe` asked for, whose read finished in
            // `on_clipboard_read`. Use the already-read text; do not re-read
            // the clipboard here. Each paste carries the guard mode it is to
            // run under. A flagged paste opens the paste prompt, and
            // `take_pending_paste` yields nothing while it is queued, so the
            // rest wait queued; this drain runs after the prompt is shown, so
            // the frame that resolves it resumes here.
            while let Some(pending) = win.take_pending_paste() {
                // A paste the windowing layer injected as text has not been
                // reported to the panes with paste events on yet; their
                // programs are told of it, and the text is for the rest.
                //
                // That plan is the paste's audience: the panes told of it get
                // no text, whatever their mode is by the time the text is
                // delivered (a prompt can be open for a while).
                let audience = if pending.origin == super::view_state::PasteOrigin::Injected {
                    let (text, planned) = super::paste_events::begin_injected_paste_events(
                        &mut win,
                        self.config.security.kitty_clipboard_read,
                        || {
                            handle.request_clipboard_mime_list(
                                window_id,
                                freminal_windowing::SelectionKind::Clipboard,
                            )
                        },
                    );
                    if text == super::paste_events::TextPaste::NotWanted {
                        continue;
                    }
                    planned
                } else {
                    pending.audience
                };
                match pending.guard_mode {
                    PasteGuardMode::Enforced => {
                        self.guarded_paste_text(&mut win, pending.text, audience);
                    }
                    PasteGuardMode::Bypassed if !pending.text.is_empty() => {
                        Self::send_paste_to_active_pane(&mut win, pending.text, &audience);
                    }
                    PasteGuardMode::Bypassed => {}
                }
            }

            // Handle deferred close-pane (needs `ui` for ViewportCommand::Close).
            // Routed through the close guard: a running foreground
            // command opens the confirmation dialog instead of closing.
            if win.take_pending_close_pane() == PendingClosePane::Pending {
                self.guarded_close_pane(ui, &mut win);
            }

            // Handle deferred directional focus (needs layout rects).
            if let Some(dir) = win.take_pending_focus_direction() {
                Self::focus_pane_in_direction(dir, available_rect, &mut win);
            }

            // Keep the window title bar in sync with the active tab's title.
            // This handles tab switches, OSC 0/2 title changes, and restore
            // from the title stack — all in one place.
            //
            // The window title is resolved under the configured tab-title
            // policy (`[tab_title] policy`), combining the user-assigned
            // custom name with the shell-asserted OSC title.  Under the
            // `OscWins` policy a shell title clears the custom name; under
            // every other policy the custom name persists.
            //
            // Only issue the viewport command when the title actually changed;
            // calling `send_viewport_cmd` unconditionally every frame triggers
            // an infinite repaint loop (~3 % idle CPU).
            let active_tab = win.tabs.active_tab();
            let active_title = active_tab.display_name(
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
            );
            let window_title = if active_title.is_empty() {
                "Freminal"
            } else {
                active_title.as_ref()
            };
            if window_title != win.last_window_title {
                window_title.clone_into(&mut win.last_window_title);
                ctx.send_viewport_cmd(egui::ViewportCommand::Title(win.last_window_title.clone()));
            }

            // Wake for the soonest copy deadline among all panes, shown or
            // not. The PTY thread wakes the GUI when it sends the reply, so
            // this only matters if that wake never arrives; without it a
            // lost reply would leave the copy in flight until unrelated
            // activity next produced a frame. Computed after the pane loop
            // so a copy requested this frame is covered.
            if let Some(remaining) =
                panes::copy_request::earliest_copy_deadline(&win.tabs, std::time::Instant::now())
            {
                shortest_repaint_delay =
                    Some(shortest_repaint_delay.map_or(remaining, |prev| prev.min(remaining)));
            }

            // Stash this frame's own repaint request (drained by
            // `App::take_terminal_requested_delay`): the windowing layer's
            // `effective_repaint_delay` uses it to stand in for
            // egui's own requested delay when the only thing that happened
            // since the previous frame was pointer motion the app
            // classified as needing no frame.
            win.pending_terminal_requested_delay = shortest_repaint_delay;

            // Schedule a repaint at the shortest interval needed by any pane.
            if let Some(delay) = shortest_repaint_delay {
                ctx.request_repaint_after(delay);
            }

            // Frame-profiling harness:
            // derive this frame's `phase_orchestration` as `central_body`'s
            // total elapsed time minus `phase_panes_this_frame` (the
            // per-pane `show()` contribution accumulated above), and hand
            // both durations OUT via the captured `phase_orchestration_out`/
            // `phase_panes_out` locals declared before this closure. NO
            // accumulation into `win.frame_stats` and NO `tracing::debug!`
            // flush happens here anymore -- both moved to a single recording
            // point after `compose_with_chrome_damage`, near the end of
            // `update()`, because the `frame_damage_full`/`frame_damage_partial`
            // counters can only be correctly attributed from the FINAL,
            // post-composition `win.pending_frame_damage` value, which does
            // not exist until after this closure returns (on either the FULL
            // or REPLAY branch below).
            #[cfg(feature = "frame-profiling")]
            {
                let central_body_elapsed = central_body_start.elapsed();
                phase_orchestration_out =
                    central_body_elapsed.saturating_sub(phase_panes_this_frame);
                phase_panes_out = phase_panes_this_frame;
            }
        };

        let _panel_response = CentralPanel::default().show(&mut chrome_root_ui, central_body);

        // Render the app-level toast stack as an overlay on top of all panels.
        // Toasts are shared across every window, so they appear consistently
        // regardless of which window the user is looking at. TAIL chrome.
        // `win.published`'s toast
        // rects must be written on EVERY `Full` frame reaching this
        // point, not only when the block below actually runs
        // `stack.show()` — see `PublishedFrameState`'s doc for why (an
        // emptied stack would otherwise leave stale rects behind
        // forever). Default to cleared; the inner block below
        // overwrites with fresh rects when it runs.
        win.published.clear_chrome_toast_rects();

        if let Ok(mut stack) = self.toasts.try_borrow_mut()
            && !stack.is_empty()
        {
            // Rebuild the same geometry `central_body` used to populate
            // `win.published`'s cached central rect / the pane layout —
            // `win` is a local variable here (removed from
            // `self.windows` above, reinserted below), so this cannot
            // reuse `central_body`'s own locals (`pane_layout`,
            // `available_rect`), which are scoped to that closure.
            let content_rect = win
                .published
                .cached_central_rect()
                .unwrap_or_else(|| ctx.input(egui::InputState::content_rect));
            // Pre-resolve the active tab's pane layout into owned locals so
            // the `resolve_pane_rect` closure below does not borrow `win`
            // (it only captures `Copy`/owned data) — it needs to coexist
            // with the `win.terminal_widget.font_manager_mut()` borrow
            // passed alongside it to `stack.show`.
            let active_tab = win.tabs.active_tab();
            let zoomed_pane = active_tab.zoomed_pane;
            let pane_layout: Vec<(crate::gui::panes::PaneId, egui::Rect)> = active_tab
                .pane_tree
                .layout(geometry_interop::rect_from_egui(content_rect))
                .unwrap_or_default()
                .into_iter()
                .map(|(id, r)| (id, geometry_interop::rect_to_egui(r)))
                .collect();
            let resolve_pane_rect =
                move |pane_id: crate::gui::panes::PaneId| -> Option<egui::Rect> {
                    if let Some(zoomed_id) = zoomed_pane {
                        return (zoomed_id == pane_id).then_some(content_rect);
                    }
                    pane_layout
                        .iter()
                        .find(|(id, _)| *id == pane_id)
                        .map(|(_, r)| *r)
                };
            let pixels_per_point = ctx.pixels_per_point();
            let resources = super::toast::ToastFrameResources {
                render_state: &win.toast_render_state,
                font_manager: win.terminal_widget.font_manager_mut(),
            };
            let outcome = stack.show(
                ctx,
                content_rect,
                window_id,
                resolve_pane_rect,
                resources,
                pixels_per_point,
            );

            // The laid-out
            // toast pill rects go into their own dedicated slot, not
            // `chrome_border_rects` — see `PublishedFrameState`'s doc
            // for the full staleness-discipline reasoning and why a
            // dedicated field replaced the original
            // append-to-border-rects approach.
            win.published.publish_chrome_toast_rects(outcome.rects);

            // `ToastStack::show` returns its wanted delay
            // rather than calling `ctx.request_repaint_after()` itself. This
            // runs AFTER `central_body` already published
            // `win.pending_terminal_requested_delay` (~3768 above), so it is
            // a second aggregation point — the toast stack renders outside
            // `central_body`, once per window, after the per-window local
            // aggregate has already been folded and published. Fold it into
            // that published field too (so `effective_repaint_delay`'s
            // suppressed-pointer substitution sees it) and schedule it
            // directly, since `central_body`'s own scheduling call has
            // already run and will not run again this frame.
            if let Some(delay) = outcome.repaint_delay {
                win.pending_terminal_requested_delay = Some(
                    win.pending_terminal_requested_delay
                        .map_or(delay, |prev| prev.min(delay)),
                );
                ctx.request_repaint_after(delay);
            }
        }

        // The shader mtime poll (near the top of `update()`) runs only on
        // frames. An active shader keeps a 16ms cadence, so it is polled; a
        // shader that failed to compile is not active, nothing else asks for
        // frames, and fixing the file would go unnoticed. In exactly that
        // state ask for a slow frame. Requested like the toast and OSC 99
        // delays: re-armed by every frame and replaced by the next frame's
        // own scheduling, not a persistent deadline (which every frame would
        // pile up another of), and folded into the published delay so the
        // suppressed-pointer substitution sees it.
        let shader_state = WindowShaderState::of(
            &win.window_post
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        if let Some(delay) = shader_hot_reload_poll_delay(&self.config.shader, shader_state) {
            win.pending_terminal_requested_delay = Some(
                win.pending_terminal_requested_delay
                    .map_or(delay, |prev| prev.min(delay)),
            );
            ctx.request_repaint_after(delay);
        }

        // Expire OSC 99 notifications past their `w=` deadline. Once per
        // window frame, here, because every window runs this point every
        // frame and it precedes the delivery below: the `Closed` events the
        // expiry produces are delivered in this same frame. The registry is
        // shared by all windows, so any window's frame may be the one that
        // expires an instance; each window also schedules its own wake-up
        // for the nearest remaining deadline, so an idle app still ticks.
        if let Some(delay) = self.expire_osc99_notifications() {
            win.pending_terminal_requested_delay = Some(
                win.pending_terminal_requested_delay
                    .map_or(delay, |prev| prev.min(delay)),
            );
            ctx.request_repaint_after(delay);
        }

        // Deliver the events the Linux/BSD desktop-notification service queued
        // (activation, close, failed show) to the registry. Like the toast
        // events below, every window drains the one shared channel. Only
        // Linux/BSD has a tracked system leg, so only it has these events
        // (`SystemNotifyEvent` exists only there); a twin that does nothing
        // elsewhere would exist only to hide this `cfg`.
        #[cfg(all(unix, not(target_os = "macos")))]
        self.route_osc99_system_events(&win);

        // Deliver the events keyed (OSC 99) toasts recorded this frame to the
        // registry. Outside the block above on purpose: the last toast
        // closing leaves the stack empty, and that `Closed` must still be
        // delivered.
        self.route_osc99_toast_events();
        // An activation that asked for focus queued it; the drain at the top
        // of `update()` needs a frame to run in.
        self.wake_for_osc99_pending_work(&mut win.follow_up);

        // ── Retired GL objects need one more frame ──────────
        // A pane closed during this update retired its renderer after the
        // top-of-frame drain ran. Without a further frame the objects would
        // linger on an idle window; ask for exactly one (its drain empties
        // the queue, so this cannot loop). This covers retirements that
        // already happened; one that happens after `update` returns (the
        // paint callback still held the pane's state) is covered by the
        // queue's own wake -- see `renderer::retire`, "Waking the window".
        if win.has_pending_gl_retirees() {
            win.follow_up.request();
        }

        // ── Chrome-damage: "after" sample + final decision ─────
        //
        // Taken here — after every dismissible element's `.show(ctx)` this
        // frame, including the toast stack's above — and diffed against
        // `chrome_dismissible_before` (sampled at the very top of this
        // function, before any of them showed) to catch a self-dismissal
        // that happened DURING this frame's rendering (e.g. a toast expiring in its own `.show()` and requesting no
        // further repaint because the stack is now empty). Also diffed
        // against `win.prev_dismissible_presence` (last frame's own "after"
        // sample) to catch a transition caused by something other than the
        // element's own self-dismissal (e.g. a menu action closing a
        // dialog). Either comparison finding a difference counts as a
        // transition — see `chrome_damage::dismissible_presence_transitioned`'s
        // doc for why the intra-frame comparison is the load-bearing one.
        let chrome_dismissible_after = self.sample_dismissible_presence(&win);
        let chrome_presence_transitioned = chrome_damage::dismissible_presence_transitioned(
            chrome_dismissible_before,
            chrome_dismissible_after,
        ) || chrome_damage::dismissible_presence_transitioned(
            win.prev_dismissible_presence,
            chrome_dismissible_after,
        );
        win.prev_dismissible_presence = chrome_dismissible_after;

        // The settle rule's "+ next frame FULL" half: read last frame's pending flag as
        // this frame's settle input, then reassign it to THIS frame's own
        // transition result for the next frame to read (no separate "reset"
        // step — see `decide_chrome_damage`'s doc).
        let chrome_settle_frame_pending = win.chrome_settle_pending;
        win.chrome_settle_pending = chrome_presence_transitioned;

        let staged_chrome_signals = win.published.pending_chrome_signals();
        win.pending_chrome_damage = chrome_damage::decide_chrome_damage(
            &staged_chrome_signals,
            chrome_presence_transitioned,
            chrome_settle_frame_pending,
        );

        // ── Composition of the two damage decisions: chrome change forces FrameDamage::Full ──
        //
        // The partial-present decision (`pending_frame_damage`, computed
        // in `central_body`) and the chrome-cache decision
        // (`pending_chrome_damage`, just computed) are separate but MUST
        // agree. See `frame_damage::compose_with_chrome_damage` for the full
        // rationale; in short, a frame that changed chrome pixels must not be
        // presented `Partial` (it would leave chrome outside the cursor rect
        // stale under the `buffer_age() == 1` assumption). Reconciled here,
        // after both decisions are final, via the pure helper.
        win.pending_frame_damage = frame_damage::compose_with_chrome_damage(
            std::mem::replace(
                &mut win.pending_frame_damage,
                freminal_windowing::FrameDamage::Full,
            ),
            win.pending_chrome_damage,
        );

        // Frame-profiling harness: single recording point covering
        // `phase_app_update`, `frame_damage_full`/`frame_damage_partial`
        // (counted from the FINAL value), and `window_id` on the tracing line.
        //
        // Placed here -- after `compose_with_chrome_damage` and before `win`
        // is reinserted into `self.windows` -- rather than inside
        // `central_body`, for two reasons: (1) `win.pending_frame_damage` is
        // only final as of the composition just above (`central_body` only
        // ever sees the PRE-composition value); (2) `update_start.elapsed()`
        // must be taken as late as possible in the function's productive
        // body to actually cover the menu/tab-bar construction, dead-pane
        // cleanup / session-autosave / settings dispatch, the toast stack's
        // `.show()`, and the chrome-damage after-sample + decide + compose
        // steps -- all of which run OUTSIDE `central_body` but were
        // previously (wrongly) excluded from every app-side phase
        // measurement and therefore misattributed to "egui overhead".
        #[cfg(feature = "frame-profiling")]
        {
            // Count the FINAL, post-composition frame damage kind.
            // A frame reaching the `None` arm is
            // genuinely NOT presented (no clear, no primitive paint, no
            // swap) -- distinct from `frame_damage_none_precomposition`
            // above, which is sampled BEFORE `compose_with_chrome_damage`
            // could still upgrade it to `Full`.
            match &win.pending_frame_damage {
                freminal_windowing::FrameDamage::None => {
                    win.frame_stats.frame_damage_none =
                        win.frame_stats.frame_damage_none.saturating_add(1);
                }
                freminal_windowing::FrameDamage::Full => {
                    win.frame_stats.frame_damage_full =
                        win.frame_stats.frame_damage_full.saturating_add(1);
                }
                freminal_windowing::FrameDamage::Partial(_) => {
                    win.frame_stats.frame_damage_partial =
                        win.frame_stats.frame_damage_partial.saturating_add(1);
                }
            }

            // `phase_app_update` covers the whole productive body
            // of `update()`, from `update_start` (captured at the very top
            // of this function) through this point.
            let phase_app_update_this_frame = update_start.elapsed();

            let stats = &mut win.frame_stats;
            stats.phase_orchestration_total += phase_orchestration_out;
            stats.phase_orchestration_max =
                stats.phase_orchestration_max.max(phase_orchestration_out);
            stats.phase_panes_total += phase_panes_out;
            stats.phase_panes_max = stats.phase_panes_max.max(phase_panes_out);
            stats.phase_app_update_total += phase_app_update_this_frame;
            stats.phase_app_update_max =
                stats.phase_app_update_max.max(phase_app_update_this_frame);

            if stats
                .frames_drawn
                .is_multiple_of(super::window::FrameStats::FLUSH_EVERY)
            {
                // `window_id` on the tracing line, `{:?}` -- the
                // same representation the windowing crate's own
                // `frame_profiling` line uses for its `window_id` field, so
                // the two crates' lines for the same OS window can be
                // matched by eye or by log-processing tooling.
                tracing::debug!(
                    target: "freminal::frame_profiling",
                    window_id = ?window_id,
                    frames_drawn = stats.frames_drawn,
                    frame_damage_none_precomposition = stats.frame_damage_none_precomposition,
                    frame_damage_none = stats.frame_damage_none,
                    frame_damage_full = stats.frame_damage_full,
                    frame_damage_partial = stats.frame_damage_partial,
                    phase_app_update_total_us = stats.phase_app_update_total.as_micros(),
                    phase_app_update_max_us = stats.phase_app_update_max.as_micros(),
                    phase_app_update_mean_us = super::window::FrameStats::mean_duration(
                        stats.phase_app_update_total,
                        stats.frames_drawn
                    )
                    .as_micros(),
                    phase_orchestration_total_us = stats.phase_orchestration_total.as_micros(),
                    phase_orchestration_max_us = stats.phase_orchestration_max.as_micros(),
                    phase_orchestration_mean_us = super::window::FrameStats::mean_duration(
                        stats.phase_orchestration_total,
                        stats.frames_drawn
                    )
                    .as_micros(),
                    phase_panes_total_us = stats.phase_panes_total.as_micros(),
                    phase_panes_max_us = stats.phase_panes_max.as_micros(),
                    phase_panes_mean_us = super::window::FrameStats::mean_duration(
                        stats.phase_panes_total,
                        stats.frames_drawn
                    )
                    .as_micros(),
                    // Which individual `ChromeSignals` field(s) fired,
                    // cumulative since window creation, name=count joined --
                    // only the non-zero entries (see
                    // `format_nonzero_counts`'s doc for why: 18
                    // separate structured fields would be unreadable on the
                    // common case where only 1-2 signals ever fire, e.g. an
                    // idle blinking cursor should show "none" here every
                    // flush once past warm-up).
                    chrome_signals_fired = %super::window::FrameStats::format_nonzero_counts(
                        &std::array::from_fn::<_, 18, _>(|i| {
                            (
                                chrome_damage::ChromeSignals::default().named_fields()[i].0,
                                stats.chrome_signal_fired_counts[i],
                            )
                        })
                    ),
                    // Of the `pointer_motion_needs_repaint` calls this flush
                    // window, how many total, and which of the eleven named
                    // forcing conditions fired on how many of them (non-exclusive --
                    // several can fire on the same call; each counted
                    // independently, see `record_pointer_motion_check`).
                    // WINDOWED (reset below), unlike `chrome_signals_fired`
                    // above -- see `pointer_repaint_check_total`'s field doc
                    // in `window.rs` for why.
                    pointer_repaint_checks_total = stats.pointer_repaint_check_total.get(),
                    pointer_repaint_conditions_fired =
                        %super::window::FrameStats::format_nonzero_counts(
                            &stats.pointer_condition_counts()
                        ),
                    "app-side frame-profiling stats (frame-profiling harness): \
                     frame_damage_none_precomposition (the \
                     partial-present-only decision, before compose_with_chrome_damage, \
                     resolved to FrameDamage::None -- nothing changed) vs. \
                     frame_damage_none/frame_damage_full/frame_damage_partial \
                     (the FINAL, post-composition classification -- a \
                     None frame is genuinely NOT presented at all), the \
                     freminal-owned phase_app_update/phase_orchestration/phase_panes \
                     wall-clock split (phase_app_update = the whole productive body of \
                     update(); phase_orchestration = central_body total minus the \
                     per-pane show() contribution), which individual \
                     ChromeSignals field(s) fired (chrome_signals_fired, cumulative, \
                     non-zero entries only) over frames_drawn drawn frames for this \
                     window_id, and -- the pointer-motion repaint-gate spike \
                     follow-up -- how many of the last pointer_repaint_checks_total \
                     `pointer_motion_needs_repaint` calls each of the eleven named \
                     forcing conditions fired on this flush window \
                     (pointer_repaint_conditions_fired, non-zero entries only, \
                     reset every flush window)"
                );

                // Windowed, not cumulative-since-creation (see the field
                // doc) -- clear now that this window's line has been
                // logged. `chrome_signal_fired_counts` above is NOT reset;
                // it stays cumulative like every other plain `FrameStats`
                // counter.
                stats.reset_pointer_condition_window();
            }
        }

        let elapsed = now.elapsed();
        let frame_time = if elapsed.as_millis() > 0 {
            format!("Frame time={}ms", elapsed.as_millis())
        } else {
            format!("Frame time={}μs", elapsed.as_micros())
        };

        trace!("{}", frame_time);

        // Draw what has the keyboard on top, now that every change of focus
        // and of what is open has been made.
        self.raise_keyboard_owner(
            ctx,
            &win,
            drawn_menu_dropdown,
            drawn_tab_bar_popup,
            drawn_tab_bar_drag,
        );

        // ── Window-lifecycle requests ───────────────────────────
        //
        // Both requests below are raised from two places: the Freminal menu
        // (during the menu-bar render, above) and `dispatch_deferred_action`
        // for the equivalent key binding (further down, inside the
        // `CentralPanel` closure). They are drained HERE, at the very end of
        // the frame, so that both writers are observed in the same `update()`
        // pass that raised them.
        //
        // This drain used to sit near the top of `update()`, upstream of both
        // writers above. Several statements ran in between there and here —
        // chrome-damage sampling, the chrome warm-up counter, the shader-error
        // drain, and more — but none of them write these requests, so the
        // read was still upstream of both places that could set them for the
        // current frame. That meant a request could never be observed in its
        // own frame and depended on some later event scheduling another one.
        // Clicking a menu item happens to schedule that frame (the dropdown
        // closes); an otherwise-idle key press does not. That was a real bug:
        // `QuitAll` via the menu worked, via `Ctrl+Shift+Q` it silently did
        // nothing. `NewWindow` had the identical defect, merely less visibly.
        //
        // Placement is load-bearing in the other direction too: this must stay
        // BEFORE the reinsert below, because `quit_all_windows` reads
        // `self.windows.keys()` as "every *other* window" and relies on the
        // current window still being absent from the map.
        let requests = win.lifecycle_requests.take();

        if requests.wants_new_window() {
            self.spawn_new_window(handle);
        }

        if requests.wants_quit_all() {
            debug!("QuitAll: consuming pending flag on window {window_id:?}");
            self.quit_all_windows(ctx, window_id, &win, handle);
        }

        // Record which panes are in the shown tab, now that every tab switch
        // this frame has been made: the PTY consumer threads read it to skip
        // the wake for plain output from a background tab. A tab revealed by a
        // switch after the frame's snapshot load owes a follow-up frame, whose
        // load comes after this store.
        pane_visibility::sync_and_owe_follow_up(&win.tabs, &mut win.follow_up);

        // Reinsert per-window state before returning.
        self.windows.insert(window_id, win);

        // Apply a pending layout (set from the Layouts menu).
        if let Some(resolved) = self.pending_load_layout.take() {
            let commands = self.apply_layout(&resolved, window_id, handle);
            self.inject_layout_commands(&commands);
            // The layout replaced the tabs and panes after they were drawn.
            if let Some(win) = self.windows.get_mut(&window_id) {
                win.follow_up.request();
            }
        }

        // Nothing after this moves focus. The two early returns above skip
        // it, which leaves the older record: at worst hovering is held back on
        // one more frame.
        if let Some(win) = self.windows.get_mut(&window_id) {
            record_active_pane_at_frame_end(win);
        }

        // Every step that can raise the follow-up request has run: deliver it
        // as one repaint request. The two early returns above this point
        // (a closing window, a window with no active pane) run before any
        // step that raises it, so they have nothing to deliver.
        self.flush_follow_up_frame(window_id, handle);

        // A toast pushed anywhere in this frame (including after the stack was
        // drawn) is shown by a frame in every window that displays toasts.
        self.wake_toast_displays(handle);
    }
}

/// Whether a frame had to rebuild its window's chrome style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChromeRestyle {
    Restyled,
    Unchanged,
}

/// What [`FreminalGui::style_window_chrome`] leaves the rest of a frame.
pub(super) struct ChromeStyleFrame {
    pub(super) window_fill: WindowFill,
    pub(super) restyle: ChromeRestyle,
}

/// Whether a window draws its tab bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabBarVisibility {
    /// The bar is drawn.
    Shown,
    /// The bar is not drawn.
    Hidden,
}

impl FreminalGui {
    /// Whether `win` draws its tab bar: with more than one tab, or when the
    /// config option `tabs.show_single_tab` is enabled.
    pub(super) const fn tab_bar_visibility(&self, win: &PerWindowState) -> TabBarVisibility {
        if win.tabs.tab_count() > 1 || self.config.tabs.show_single_tab {
            TabBarVisibility::Shown
        } else {
            TabBarVisibility::Hidden
        }
    }

    /// Follow an operating-system light/dark change that `win`'s frame saw.
    pub(super) fn follow_os_scheme_in_frame(&self, win: &mut PerWindowState, scheme: ColorScheme) {
        win.follow_os_color_scheme(scheme, &self.config, self.preview_theme.as_ref());
    }

    /// Bring the egui style of `win` up to the theme its chrome is drawn in,
    /// and report whether the chrome's appearance changed: its style, or the
    /// user font egui draws it with.
    /// Must run before any chrome is drawn in the frame. This is the one
    /// place that restyles an open terminal window, so the cache it gates on
    /// always describes what egui holds.
    ///
    /// Gated because `global_style_mut` clones the egui `Style` and building
    /// the visuals is not free. The theme is the window's own
    /// ([`Self::chrome_palette`]), never a pane's snapshot: a pane may have a
    /// theme of its own, which must not recolour the window as focus moves,
    /// and the snapshot may not yet carry a theme that was just sent.
    ///
    /// A new font leaves the style alone, but the chrome's text has to be
    /// presented again, which the panes' own damage does not cover.
    pub(super) fn style_window_chrome(
        &self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
    ) -> ChromeStyleFrame {
        let bg_opacity = self.config.ui.background_opacity;
        let gui_theme = self.gui_theme;
        let chrome_theme = self.chrome_palette(win);
        let window_fill = WindowFill {
            color: chrome_theme.background,
            opacity: bg_opacity,
        };
        // Sampled on every call: the next one compares against it.
        let user_font = crate::gui::fonts::loaded_user_font(ctx);
        let same_font = match (&win.chrome_user_font, &user_font) {
            (Some(was), Some(now)) => Arc::ptr_eq(was, now),
            (was, now) => was.is_none() && now.is_none(),
        };
        win.chrome_user_font = user_font;
        let changed = match &win.style_cache {
            Some((prev_theme, prev_opacity, prev_gui_theme)) => {
                *prev_theme != chrome_theme
                    || prev_opacity.to_bits() != bg_opacity.to_bits()
                    || *prev_gui_theme != gui_theme
            }
            None => true,
        };
        let restyle = if changed {
            rendering::update_egui_theme(ctx, &chrome_theme, bg_opacity, &gui_theme);
            win.style_cache = Some((chrome_theme, bg_opacity, gui_theme));
            ChromeRestyle::Restyled
        } else if same_font {
            ChromeRestyle::Unchanged
        } else {
            ChromeRestyle::Restyled
        };
        ChromeStyleFrame {
            window_fill,
            restyle,
        }
    }

    /// Build a terminal widget for a new window, sharing the app's font
    /// fallback index. A widget that cannot load its bundled fonts means the
    /// build is broken, so this logs and exits (finishing any recording first)
    /// instead of returning an error.
    pub(super) fn new_terminal_widget_or_exit(
        &self,
        ctx: &egui::Context,
    ) -> FreminalTerminalWidget {
        // Test builds skip the installed fonts, so no test depends on the host.
        #[cfg(test)]
        let build = FreminalTerminalWidget::new_for_tests;
        #[cfg(not(test))]
        let build = FreminalTerminalWidget::new;
        build(ctx, &self.config, self.fallback_index.clone()).unwrap_or_else(|e| {
            tracing::error!("fatal: failed to initialise terminal widget (font manager): {e}");
            crate::recording_exit::exit_fatally(1);
        })
    }

    /// Do what a pane's frame asks of the window: open the address hints mode
    /// gave, queue its actions on `deferred`, raise its copy toast, and say
    /// which links asked for in this window have failed to open, each on the
    /// pane that asked.
    pub(super) fn handle_pane_requests<F: FrameRequest>(
        &self,
        window_id: WindowId,
        pane_id: panes::PaneId,
        outcome: &mut PaneShowOutcome,
        links: &LinkRoute,
        repaint: &Arc<OnceLock<(F, WindowId)>>,
        deferred: &mut Vec<freminal_common::keybindings::KeyAction>,
    ) {
        if let Some(address) = outcome.open_address.take() {
            links.open(pane_id, address, frame_wake(Arc::clone(repaint)));
        }
        deferred.append(&mut outcome.deferred_actions);
        self.raise_copy_toast(outcome.copy_notice, window_id, pane_id);
        for (asked_by, failure) in links.take_failures() {
            // The address is a program's text, so it is not repeated.
            self.toasts.borrow_mut().push_positioned(
                crate::gui::toast::ToastKind::Error,
                "Link not opened",
                Some(format!("Not opened: {}.", failure.words())),
                crate::gui::toast::ToastPlacement::pane_centered_in_origin_window(
                    window_id, asked_by,
                ),
            );
        }
    }

    /// Raise the toast a copy outcome calls for, centered on the copy's pane
    /// (the toast layout falls back to the window when that pane is not on
    /// screen). Every copy outcome of a frame goes through here, so a failure
    /// and a success in the same frame each get their own toast.
    pub(super) fn raise_copy_toast(
        &self,
        notice: panes::copy_request::CopyNotice,
        window_id: WindowId,
        pane_id: panes::PaneId,
    ) {
        use panes::copy_request::CopyNotice;

        let (kind, title) = match notice {
            CopyNotice::None => return,
            CopyNotice::Copied => (crate::gui::toast::ToastKind::Info, "Copied to clipboard"),
            CopyNotice::Failed => (
                crate::gui::toast::ToastKind::Warning,
                "Copy failed: the terminal did not respond",
            ),
        };
        self.route_freminal_toast(
            freminal_common::config::FreminalToastCategory::ClipboardCopy,
            kind,
            title,
            None,
            crate::gui::toast::ToastPlacement::pane_centered(window_id, pane_id),
        );
    }

    /// Sample the presence of every dismissible chrome element.
    ///
    /// Called twice per `update()` for the window being rendered — once as
    /// early as possible (before any dialog's `.show(ctx)` this frame) and
    /// once after all of them (including the shared toast stack's `.show`,
    /// which runs against the still-local `win` before it is reinserted into
    /// `self.windows` at the end of `update()` — see the call site) — so the
    /// two samples can be diffed to catch a self-dismissal that happens
    /// DURING a `.show()` call this same frame.
    fn sample_dismissible_presence(
        &self,
        win: &PerWindowState,
    ) -> chrome_damage::DismissiblePresence {
        chrome_damage::DismissiblePresence {
            overlays: OverlayPresence::sample(|overlay| self.overlay_state(win, overlay)),
            consent_prompt: win.consent.shown_id(),
            any_toast: self
                .toasts
                .try_borrow()
                .is_ok_and(|stack| !stack.is_empty()),
        }
    }

    /// Route the OSC 9/777, OSC 52, and OSC 99 events that
    /// [`drain_window_manipulation_commands`] collected during its per-pane
    /// drain: OSC 9/777 notifications go through
    /// [`crate::gui::notifications::NotificationRouter::route`], OSC 52
    /// clipboard events surface as a toast via [`Self::route_freminal_toast`],
    /// every OSC 99 request (stateful notifications, `p=alive` / `p=close`
    /// controls, icon primings) goes through
    /// [`crate::gui::notifications::NotificationRouter::route_osc99_request`],
    /// in arrival order; controls get PTY-written responses.
    ///
    /// Called after `drain_window_manipulation_commands` returns, i.e. after
    /// its mutable borrow of the tab list has ended, so `self.config`,
    /// `self.toasts`, and the OSC 99 session maps (`self.osc99_icon_cache`,
    /// `self.osc99_registry`) are all borrowable here without conflicting with
    /// that borrow.
    ///
    /// There are three routing destinations (OSC 9/777 toasts, OSC 52 toasts,
    /// and OSC 99 requests), and each has its own block below, deliberately:
    /// they route to different destinations. The
    /// OSC 99 block installs a deferred filter change and prunes dead panes,
    /// then routes displays, controls and icon primings as ONE ordered list
    /// (in arrival order); its controls write PTY responses through the
    /// effects they return. Do not fold the blocks into one. The OSC 99 routing
    /// itself lives in `gui::osc99::glue`.
    ///
    /// `system_notifications` makes the sink OSC 9 / OSC 777 notifications take
    /// to the desktop; it is called at most once, and only when there is such a
    /// notification to route. (OSC 99 requests go through the app's live
    /// notification backends.)
    fn route_window_manipulation_events(
        &self,
        window_focus: WindowFocus,
        events: WindowManipulationEvents,
        system_notifications: impl FnOnce() -> PlainSink,
    ) {
        // Route OSC 9 / OSC 777 notifications collected above.
        // `self.config` and the toast stack are borrowable here without
        // conflicting with the drain's tab-list borrow.
        if !events.osc_notifications.is_empty()
            && let Ok(mut toasts) = self.toasts.try_borrow_mut()
        {
            let system_notifications = system_notifications();
            for req in &events.osc_notifications {
                crate::gui::notifications::NotificationRouter::route(
                    req,
                    &self.config.notifications,
                    window_focus.is_focused(),
                    &mut toasts,
                    &system_notifications,
                );
            }
        }

        // Surface OSC 52 remote-clipboard events as toasts.
        self.route_osc52_toasts(&events.osc52_events.toasts);

        // Install an `osc99_filters` change a busy registry deferred, before
        // this frame's notifications are filtered.
        super::settings_dispatch::apply_pending_osc99_filter(
            &self.osc99_registry,
            &self.pending_osc99_filter,
        );

        // Drop registry instances whose pane is gone. Every frame: the scan
        // is bounded by the registry's cap, and a busy cell only defers the
        // prune to the next frame, so it is worth a warning only when there
        // is OSC 99 work this frame.
        if self.prune_osc99_dead_panes() == super::osc99::Osc99CellAccess::Busy
            && !events.osc99_requests.is_empty()
        {
            tracing::warn!("OSC 99: notification state busy; dead panes not pruned");
        }

        // Route every OSC 99 request of the frame (displays, `p=close` /
        // `p=alive` controls, icon primings) in the order the panes emitted
        // them. The `p=?` handshake never gets here: the PTY thread answers
        // it.
        self.route_osc99_requests(window_focus, events.osc99_requests);
    }

    /// Where a plain notification (OSC 9 / OSC 777 / command-finished) goes to
    /// be shown in production: the desktop notification service, started on
    /// demand.
    ///
    /// The `system_notifications` argument of [`Self::run_frameless_pass`] in
    /// the running app; tests pass a recording sink instead.
    fn live_system_sink(&self) -> PlainSink {
        self.system_notify_sink(
            &self.config.notifications,
            super::host_capabilities::PlainNotifyEntry::Routed,
        )
    }

    /// The whole of what a withheld frame owes a window, over the live
    /// facts of the platform: [`App::on_frame_withheld`](freminal_windowing::App::on_frame_withheld)
    /// minus what needs the concrete window handle.
    ///
    /// The Settings window has nothing to do. For every other window it runs
    /// [`Self::run_frameless_pass`] and turns its outcome into a close request
    /// on `host`, which goes through [`Self::on_close_requested`] like an OS
    /// close. `geometry`, `host`, `now` and `system_notifications` are as for
    /// [`Self::run_frameless_pass`].
    pub(super) fn withheld_frame_pass(
        &mut self,
        window_id: WindowId,
        geometry: Option<freminal_windowing::WindowGeometry>,
        host: &impl FramelessHost,
        now: std::time::Instant,
        system_notifications: impl Fn(&Self) -> PlainSink,
    ) {
        // `update()` polls for every window, the Settings window included, so
        // a failed recording is noticed here before that window's early return.
        // The toast waits for a real frame: its lifetime would run out unseen
        // while every window's frames are withheld.
        self.notice_recording_failure();
        if self.settings_window_id != Some(window_id) {
            match self.run_frameless_pass(window_id, geometry, host, now, system_notifications) {
                DeadPaneOutcome::Continue => {}
                DeadPaneOutcome::CloseWindow => host.request_close(window_id),
            }
        }
        // For the Settings window too: a notification activated before this
        // pass can have changed another window's focus.
        self.record_layouts();
    }

    /// The work of a window that is asked for frames and gets none, for
    /// [`App::on_frame_withheld`](freminal_windowing::App::on_frame_withheld).
    ///
    /// A hidden window may receive no frames, and everything `update()` does
    /// for the child runs in a frame; this does the part of it that needs no
    /// egui pass, in `update()`'s order, with the window's state removed from
    /// `self.windows` and re-inserted on every return path as `update()` does:
    ///
    /// 1. window focus and minimized state from `geometry` (the windowing
    ///    layer's live facts), falling back to the window's last frame where
    ///    the platform cannot tell;
    /// 2. the command-finished drain, routed with that focus;
    /// 3. the program-status drain: every pane of the window is shown its
    ///    records, none counts as watched unless it is the active pane of the
    ///    active tab of a focused, restored window, and a notice that asks for
    ///    the user's attention is applied through `host` at once;
    /// 4. the dead-pane poll; a [`DeadPaneOutcome::CloseWindow`] ends the pass
    ///    and is returned for the caller to request the window's close;
    /// 5. the window-command drain, once the window has had a frame to read
    ///    facts from: replies and GUI-state writes happen now (replies through
    ///    the pane's own reply sender, as in a frame), and the drain answers
    ///    from the last frame's viewport facts. The egui effects it caused are
    ///    settled by [`settle_frameless_effects`]: queued on the window for its
    ///    next frame, except that the OS window title and a request for the
    ///    user's attention are also applied at once through `host`, since a
    ///    window that is not shown cannot wait for them. The title is also
    ///    folded into the remembered facts, so a later query in a pass without
    ///    a frame sees it. Before the window's first frame there are no facts
    ///    to answer from (a reply would invent a window size), so its commands
    ///    stay queued for that frame, as they were before frameless passes
    ///    existed. The events the drain collected are routed;
    /// 6. the release of hidden-pane resizes that finished or timed out, so a
    ///    window that is not drawn does not hold slots of the batch every
    ///    window shares.
    ///
    /// **This pass never requests a repaint of its own window**, with one
    /// exception it does not control: raising the window for an activated
    /// OSC 99 notification of this window, done by the caller before the pass,
    /// is one-shot and user-initiated. A repaint request for a window whose
    /// frames are withheld only re-arms the watchdog that called this, so the
    /// pass would run again every interval for no reason. A change that needs
    /// a frame (a tab title or bell the tab bar has not drawn, OSC 99 work
    /// waiting for one) is recorded in the window's [`FollowUpFrame`]. The
    /// window's first real frame re-samples the tab bar and OSC 99 state
    /// itself, so the follow-up request is a belt-and-braces extra frame, not
    /// what delivers the change. Toasts pushed by the pass wake the *other*
    /// windows: this one is out of `self.windows` while the wake runs, and
    /// draws the stack when it next gets a frame.
    ///
    /// `host` receives the wake-ups for other windows and the OS window
    /// operations; the caller's `WindowHandle` in production. `now` is the
    /// time the hidden-sizing release is judged at. `system_notifications`
    /// makes the sink system (desktop) notifications go to, for the
    /// command-finished and OSC 9 / OSC 777 routing; production passes
    /// [`Self::live_system_sink`].
    pub(super) fn run_frameless_pass(
        &mut self,
        window_id: WindowId,
        geometry: Option<freminal_windowing::WindowGeometry>,
        host: &impl FramelessHost,
        now: std::time::Instant,
        system_notifications: impl Fn(&Self) -> PlainSink,
    ) -> DeadPaneOutcome {
        let Some(mut win) = self.windows.remove(&window_id) else {
            return DeadPaneOutcome::Continue;
        };

        // A window that gets no frames still follows and acknowledges its
        // panes' reflows, or the log would drop them and the anchors be lost.
        follow_reflows_in_tabs(&mut win.tabs);

        let (window_focus, window_minimized) = frameless_window_state(
            geometry,
            WindowFocus::from_bool(win.prev_window_focused),
            win.last_viewport_facts
                .as_ref()
                .map(|facts| facts.minimized),
        );

        drain_command_finished_events(
            &mut win.tabs,
            &self.config.tab_title,
            &self.config.notifications,
            &self.config.bell,
            DrainedWindow {
                id: window_id,
                focus: window_focus,
            },
            &self.toasts,
            || system_notifications(self),
        );

        // Every pane's program-status records are loaded once, here; the
        // drain and the tab-bar check below read what this loaded.
        let status_look = refresh_program_status(&mut win.tabs);

        // A hidden window's panes report too; the user may be on another
        // workspace. The hint is applied at once, as for a bell: a window
        // that is not shown cannot wait for its next frame.
        let program_status_attention = drain_program_status_attention(
            &mut win.tabs,
            &status_look,
            WindowSight {
                window_id,
                focus: window_focus,
                minimized: window_minimized,
            },
            &self.config.notifications,
            now,
            &self.toasts,
            || system_notifications(self),
        );
        // The focus gain must be seen by whichever pass sees it first: a hint
        // raised while frames were withheld has to be withdrawn when the
        // window comes back, and the next frame would see no change.
        let attention = win
            .attention_focus
            .step(window_focus, program_status_attention);
        if attention.reset == super::frame_drain::AttentionOnFocus::Clear {
            host.request_user_attention(window_id, egui::UserAttentionType::Reset);
        }
        if attention.request == super::frame_drain::AttentionRequest::Informational {
            host.request_user_attention(window_id, egui::UserAttentionType::Informational);
        }

        let outcome = self.close_ended_panes(window_id, &mut win);
        if outcome == DeadPaneOutcome::Continue {
            if let Some(facts) = win.last_viewport_facts.as_mut() {
                let (cell_w, cell_h) = win.terminal_widget.cell_size();
                let (mut events, effects) = drain_window_commands_without_frame(
                    facts,
                    &mut win.tabs,
                    CellPixels {
                        width: usize::value_from(cell_w).unwrap_or(0),
                        height: usize::value_from(cell_h).unwrap_or(0),
                    },
                    window_focus,
                    window_minimized,
                    window_id,
                    &self.config,
                );
                settle_frameless_effects(
                    effects,
                    window_id,
                    host,
                    facts,
                    &mut win.pending_viewport_effects,
                );
                // No window handle here: the queries wait in the window for the
                // caller that has one (`on_frame_withheld`), or for the next
                // frame.
                win.clipboard_reads
                    .queue_osc52_queries(&mut events.osc52_events);
                // Queued, not answered: the prompt waits for a window that
                // shows it, and the drain already asked the OS for attention
                // if the window lacks focus.
                self.queue_consent_events(&mut win, window_id, std::mem::take(&mut events.consent));
                self.route_window_manipulation_events(window_focus, events, || {
                    system_notifications(self)
                });
            }
            self.wake_for_osc99_pending_work(&mut win.follow_up);

            // The drain writes OSC 0/2 titles and background-tab bells; the
            // tab bar the last frame drew shows the old ones.
            if !win.prev_chrome_tab_snapshot.tab_bar.still_shows(
                &win.tabs,
                self.config.tab_title.policy,
                &self.config.tab_title.separator,
                chrome_damage::PasswordIndicator::from_config(
                    self.config.security.password_indicator,
                ),
                &status_look,
            ) {
                win.follow_up.request();
            }

            win.hidden_sizing.release_finished(&win.tabs, now);
        }

        // A pane that closed takes its pending requests with it, answered by
        // nobody: the emulator that asked is gone.
        win.consent.drop_closed_pane_prompts();

        // Before the window goes back into the map, so the wake skips it.
        self.wake_toast_displays(host);
        self.windows.insert(window_id, win);
        outcome
    }

    /// What the pane of a new window opened from a running one runs, and what
    /// it does when it ends.
    ///
    /// Named so a test can pin the site: the spawn that uses it runs inside the
    /// window-creation callback, which needs a live event loop.
    fn new_window_spawn_choice(&self) -> PaneSpawnChoice<'_> {
        pane_spawn_choice(PaneSpawnSite::NewWindow, &self.args)
    }

    /// What the default pane of the first window runs, and what it does when it
    /// ends.
    ///
    /// Named so a test can pin the site: the spawn that uses it runs inside the
    /// window-creation callback, which needs a live event loop.
    fn startup_spawn_choice(&self) -> PaneSpawnChoice<'_> {
        pane_spawn_choice(PaneSpawnSite::Startup, &self.args)
    }

    /// First-window spawn path when no layout or session restore will apply.
    ///
    /// Spawns a default single-pane PTY.  PTY-spawn failures surface as a
    /// user-visible toast (the window still opens, empty) rather than
    /// aborting the application.  This mirrors the subsequent-window
    /// branch's error handling.
    #[allow(clippy::too_many_arguments)] // Helper inherits all of on_window_created's context.
    fn create_first_window_with_default_pty(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
        inner_size: (u32, u32),
        os_color_scheme: ColorScheme,
        repaint_handle: Arc<std::sync::OnceLock<(freminal_windowing::RepaintProxy, WindowId)>>,
        window_post: Arc<Mutex<WindowPostRenderer>>,
    ) {
        let proxy = handle.event_loop_proxy();
        let _ = repaint_handle.set((proxy, window_id));

        let theme = EffectiveTheme::resolve(&self.config, os_color_scheme);
        rendering::set_egui_options(
            ctx,
            &theme.palette,
            self.config.ui.background_opacity,
            &self.gui_theme,
        );

        let terminal_widget = self.new_terminal_widget_or_exit(ctx);
        let (cell_w, cell_h) = terminal_widget.cell_size();
        let initial_size = Self::compute_initial_size(inner_size.0, inner_size.1, cell_w, cell_h);

        // The new pane's capabilities carry the clipboard backend's answers,
        // so ask before spawning it.
        self.observe_clipboard_backend(handle, None);

        let pane_id = self
            .pane_id_gen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next_id();

        let first_tab_cwd = self.first_tab_cwd();

        let channels = match super::pty::spawn_pty_tab(
            &self.args,
            self.config.scrollback.limit,
            self.pane_initial_state(theme),
            &repaint_handle,
            initial_size,
            super::pty::PtyTabConfig {
                spawn: self.startup_spawn_choice(),
                cwd: first_tab_cwd.as_deref(),
                shell_override: self.pane_shell(None),
                extra_env: None,
                term: TermName::resolve(&self.config.shell, TermPlatform::current(), None),
                recording_swap: self.recording_swap.clone(),
                recording_pane_id: pane_id.raw().try_into().unwrap_or(u32::MAX),
                term_program: super::pty::term_program_from_config(&self.config.shell_integration),
                sudo_terminfo: super::pty::sudo_terminfo_from_config(
                    &self.config.shell_integration,
                ),
            },
        ) {
            Ok(channels) => channels,
            Err(e) => {
                error!("Failed to spawn initial PTY: {e:#}");
                // This is the first/only window and it has no other live
                // panes — a failed spawn here is fatal.  Record it so the
                // window renders the fatal-error panel (with an Exit button)
                // instead of a blank surface.  We deliberately do NOT close
                // the window: closing the only window would quit the app
                // before the user can read why.
                let text = super::spawn_error::describe_spawn_error(&e);
                self.set_fatal_error(text.fatal_title, text.detail);
                return;
            }
        };

        let pane = panes::Pane::from_channels(
            pane_id,
            channels,
            Arc::clone(&window_post),
            "Terminal".to_owned(),
            super::pane_preset::PanePreset::default(),
        );

        let tab = Tab::new(super::tabs::TabId::first(), pane);

        // Apply initial background image from config (if set).
        let initial_bg_path = self.config.ui.background_image.clone();
        if initial_bg_path.is_some()
            && let Ok(panes_list) = tab.pane_tree.iter_panes()
        {
            for p in panes_list {
                if let Ok(mut rs) = p.render_state.lock() {
                    rs.set_pending_bg_image(initial_bg_path.clone());
                }
            }
        }

        let win = Self::new_per_window_state(
            tab,
            terminal_widget,
            os_color_scheme,
            window_post,
            repaint_handle,
        );
        self.insert_terminal_window(window_id, win);
        self.emit_window_create_recording(window_id, inner_size);
    }

    /// Everything [`App::on_window_destroying`](freminal_windowing::App::on_window_destroying)
    /// does short of GL: what is left of the window's state is consumed, and
    /// its teardown handles returned.
    pub(super) fn retire_destroyed_window(
        &mut self,
        window_id: WindowId,
    ) -> Option<super::renderer::WindowGlTeardown> {
        // Idempotent with `on_close_requested`; this also covers a window that
        // is destroyed without a close request.
        self.notify_wake.unregister(window_id);
        self.closing_window_gl.remove(&window_id).or_else(|| {
            // Still in the map at exit: write its last layout while it is.
            self.record_window_destroyed(window_id);
            self.windows
                .remove(&window_id)
                .map(PerWindowState::into_gl_teardown)
        })
    }

    /// Add a newly created terminal window's state to `self.windows` and make
    /// the OSC 99 notification service's wake-up able to reach it.
    ///
    /// Every creation of a terminal window goes through here. The Settings
    /// window has no [`PerWindowState`] and never does, so it is never
    /// registered: a wake sent to it would drain nothing. The per-frame
    /// re-inserts in `update()` are not creations and use `self.windows`
    /// directly. The window is unregistered when it closes (`on_close_requested`
    /// and `on_window_destroying`; unregistering a window that was never
    /// registered, such as the Settings window, is harmless). Each of the
    /// window's panes is told the effective colour scheme here.
    pub(super) fn insert_terminal_window(&mut self, window_id: WindowId, win: PerWindowState) {
        // Every pane of a new window starts with the effective colour scheme.
        win.send_color_scheme(self.config.theme.mode);
        self.windows.insert(window_id, win);
        self.notify_wake.register(window_id);
    }

    /// Render the fatal-error panel for a window that has no
    /// [`PerWindowState`] because the only/last shell failed to spawn.
    ///
    /// Shows the stored title, the underlying error detail, and a single
    /// "Exit" button that quits the application.  Replaces what would
    /// otherwise be a blank, unrecoverable window.
    fn render_fatal_error(&self, ctx: &egui::Context) {
        let Some((title, detail)) = self.fatal_error.as_ref() else {
            return;
        };
        // Match the rest of the GUI: build a root Ui covering the window and
        // reserve space from it via `show` (the non-deprecated API; `show_inside`
        // was renamed to `show` in egui 0.35).
        let mut root_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("freminal_fatal_error_root"),
            egui::UiBuilder::default(),
        );
        CentralPanel::default().show(&mut root_ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.heading(title);
                ui.add_space(12.0);
                ui.label(detail);
                ui.add_space(24.0);
                if ui.button("Exit").clicked() {
                    crate::recording_exit::exit_fatally(1);
                }
            });
        });
    }

    /// Construct a `PerWindowState` with default field values for all
    /// transient UI state.  Extracted to keep
    /// `create_first_window_with_default_pty` under the line limit.
    pub(super) fn new_per_window_state(
        tab: Tab,
        terminal_widget: FreminalTerminalWidget,
        os_color_scheme: ColorScheme,
        window_post: Arc<Mutex<WindowPostRenderer>>,
        repaint_handle: Arc<std::sync::OnceLock<(freminal_windowing::RepaintProxy, WindowId)>>,
    ) -> PerWindowState {
        Self::new_per_window_state_with_tabs(
            TabManager::new(tab),
            terminal_widget,
            os_color_scheme,
            window_post,
            repaint_handle,
        )
    }

    /// [`Self::new_per_window_state`] for a window whose tabs are already
    /// built (a layout or session restore).
    pub(super) fn new_per_window_state_with_tabs(
        tabs: TabManager,
        terminal_widget: FreminalTerminalWidget,
        os_color_scheme: ColorScheme,
        window_post: Arc<Mutex<WindowPostRenderer>>,
        repaint_handle: Arc<std::sync::OnceLock<(freminal_windowing::RepaintProxy, WindowId)>>,
    ) -> PerWindowState {
        PerWindowState {
            tabs,
            terminal_widget,
            last_window_title: String::from("Freminal"),
            os_color_scheme,
            style_cache: None,
            chrome_user_font: None,
            pending_close_pane: false,
            pending_focus_direction: None,
            border_drag: None,
            held_pointer_button: None,
            last_pointer_pos: None,
            pointer_hover: panes::pointer_hover::PointerHover::default(),
            pointer_chrome: chrome_damage::PointerChrome::default(),
            published: super::published_frame_state::PublishedFrameState::new(),
            shader_last_mtime: None,
            window_post,
            toast_render_state: crate::gui::renderer::ToastRenderState::new_shared(),
            repaint_handle,
            lifecycle_requests: super::window_lifecycle::WindowLifecycleRequests::default(),
            pending_geometry: None,
            last_known_size: None,
            last_known_position: None,
            renaming_tab: None,
            group_editor: None,
            rename_buffer: String::new(),
            dragging_tab: None,
            cancelled_press: super::tab_drag::CancelledPress::default(),
            tab_strip_start: 0,
            tab_strip_buffers: super::tab_strip_entries::StripBuffers::default(),
            group_line_buffers: super::tab_geometry::GroupLineBuffers::default(),
            pending_menu_actions: Vec::new(),
            refused_resets: Vec::new(),
            layout_picker: super::layout_picker::LayoutPicker::default(),
            preset_picker: super::preset_picker::PresetPicker::default(),
            command_palette: super::command_palette::CommandPalette::default(),
            clipboard_reads: super::clipboard_reads::ClipboardReads::default(),
            consent: super::consent::ConsentQueue::default(),
            pending_force_close: false,
            pending_raw_keys: Vec::new(),
            pending_key_records: Vec::new(),
            key_side_modifiers: freminal_windowing::SideModifiers::default(),
            pending_frame_damage: freminal_windowing::FrameDamage::Full,
            pending_terminal_band_range: 0..0,
            present_region: std::sync::Arc::new(std::sync::Mutex::new(
                freminal_windowing::PresentRegion::default(),
            )),
            previous_active_pane_key: None,
            active_pane_at_frame_end: None,
            pending_chrome_damage: freminal_windowing::ChromeDamage::Changed,
            chrome_settle_pending: false,
            prev_dismissible_presence: chrome_damage::DismissiblePresence::default(),
            prev_chrome_tab_snapshot: chrome_damage::ChromeTabSnapshot::default(),
            chrome_snapshot_spare: chrome_damage::ChromeTabSnapshot::default(),
            prev_window_focused: false,
            attention_focus: super::frame_drain::AttentionFocusTracker::new(),
            chrome_frames_rendered: 0,
            pending_terminal_requested_delay: None,
            follow_up: FollowUpFrame::default(),
            frame_stats: super::window::FrameStats::default(),
            hidden_sizing: super::hidden_sizing::HiddenSizing::new(),
            pane_title_bars: super::pane_title_bar::PaneTitleBars::default(),
            pane_surrounds: PaneSurrounds::default(),
            last_viewport_facts: None,
            pending_viewport_effects: super::viewport_effects::PendingViewportEffects::default(),
        }
    }

    /// First-window spawn path when a startup layout or session restore
    /// will populate the window's tabs.
    ///
    /// Resolves the layout (from `--layout`, `startup.layout`, or
    /// `last_session.toml`), pushes every resolved window into
    /// `pending_layout_windows`, builds the first `PerWindowState` by
    /// popping the first entry, and creates OS windows for the rest.
    ///
    /// If resolution fails, pushes an error toast and falls back to
    /// spawning a default PTY so the user still gets a usable terminal.
    #[allow(clippy::too_many_arguments)] // Helper inherits all of on_window_created's context.
    fn create_first_window_from_layout_or_restore(
        &mut self,
        window_id: WindowId,
        ctx: &egui::Context,
        handle: &freminal_windowing::WindowHandle<'_>,
        inner_size: (u32, u32),
        os_color_scheme: ColorScheme,
        repaint_handle: Arc<std::sync::OnceLock<(freminal_windowing::RepaintProxy, WindowId)>>,
        window_post: Arc<Mutex<WindowPostRenderer>>,
    ) {
        let Some(resolved) = self.resolve_startup_layout_or_session() else {
            // Resolution failed and a toast was already pushed.  Fall
            // back to a default PTY so the window is still useful.
            self.create_first_window_with_default_pty(
                window_id,
                ctx,
                handle,
                inner_size,
                os_color_scheme,
                repaint_handle,
                window_post,
            );
            return;
        };

        // Queue all resolved windows.  The first is consumed below for
        // this window; subsequent ones trigger fresh
        // `on_window_created` callbacks that will pop and build their
        // own `PerWindowState`.
        for w in &resolved.layout.windows {
            self.pending_layout_windows
                .push_back(PendingLayoutWindow::new(
                    w.clone(),
                    resolved.source,
                    resolved.opening,
                ));
        }

        // The layout's panes carry the clipboard backend's answers, so ask
        // before building them, as a window with one default pane does.
        self.observe_clipboard_backend(handle, None);

        // Build this first window by popping the first queued entry.
        if let Ok(mut last) = self.last_layout_spawn_error.try_borrow_mut() {
            *last = None;
        }
        let cmds_opt = self.build_window_from_pending_layout(
            window_id,
            ctx,
            Some(handle.event_loop_proxy()),
            inner_size,
            os_color_scheme,
            Some((repaint_handle, window_post)),
        );

        // Create OS windows for any remaining pending layout windows.
        // Their sizes/positions are taken from the layout.
        let remaining: Vec<_> = self
            .pending_layout_windows
            .iter()
            .map(|pending| pending.window().clone())
            .collect();
        for extra_window in remaining {
            handle.create_window(freminal_windowing::WindowConfig {
                title: "Freminal".to_owned(),
                inner_size: extra_window.size.map(<[u32; 2]>::into),
                position: extra_window.position.map(<[i32; 2]>::into),
                monitor: extra_window.monitor,
                transparent: true,
                icon: self.icon.clone(),
                app_id: Some(self.args.window_app_id().to_owned()),
                option_as_alt: option_as_alt_for(self.config.keyboard.macos_option_as_alt),
            });
        }

        if let Some(cmds) = cmds_opt {
            self.inject_layout_commands(&cmds);
        } else if !self.has_live_window() {
            // The first window's tabs could not be built (no tab's first pane
            // spawned) and no other window holds a live pane.  Without this
            // the window would be left blank and unrecoverable.  Record a
            // fatal error so the next frame renders the Exit panel.  A more
            // specific per-pane spawn error has already been surfaced as a
            // toast by `spawn_pane_from_leaf`; this is the catch-all that
            // guarantees a visible, actionable failure state.
            self.report_startup_session_failure();
        }
    }

    /// Record the fatal "Failed to start session" panel, naming the last
    /// layout pane that failed to start when one did.
    pub(super) fn report_startup_session_failure(&mut self) {
        let last = self
            .last_layout_spawn_error
            .try_borrow_mut()
            .ok()
            .and_then(|mut last| last.take());
        self.set_fatal_error(
            "Failed to start session",
            super::spawn_error::session_failure_detail(last),
        );
    }

    /// Resolve the startup layout or session-restore source to a
    /// `ResolvedLayout`, if any applies.
    ///
    /// The source is chosen by [`startup_source`], the same decision
    /// `will_layout_or_restore_apply` uses.  In priority order:
    /// 1. `--layout`, with the trailing command-line arguments as the
    ///    layout's positionals (`$1`, `$2`)
    /// 2. `startup.layout` in config, with no positionals; skipped when a
    ///    command was given on the command line
    /// 3. `last_session.toml` when `startup.restore_last_session` is on
    ///    and neither a positional command nor `--working-directory` was
    ///    supplied.
    ///
    /// Returns `None` if no source applies or if loading/resolution
    /// fails.  On failure, pushes an error toast so the caller can fall
    /// back to a default PTY.
    pub(super) fn resolve_startup_layout_or_session(&self) -> Option<SourcedLayout> {
        let saved_session = self.saved_session_path();
        match startup_source(&self.args, &self.config.startup, saved_session.as_deref()) {
            StartupSource::ExplicitLayout { name, positionals } => {
                self.resolve_startup_layout(name, positionals)
            }
            StartupSource::ConfiguredLayout(name) => self.resolve_startup_layout(name, &[]),
            StartupSource::SessionRestore(path) => self.resolve_saved_session(path),
            StartupSource::DefaultPane => None,
        }
    }

    /// Load and resolve the startup layout `name_or_path`, passing
    /// `positionals` as its `$1`, `$2`.  `--var NAME=VALUE` overrides apply;
    /// a `--var` value without `=` is ignored.
    ///
    /// Returns `None` after pushing an error toast if the layout cannot be
    /// loaded or resolved, or defines no windows.
    fn resolve_startup_layout(
        &self,
        name_or_path: &str,
        positionals: &[String],
    ) -> Option<SourcedLayout> {
        let path = self.resolve_startup_layout_path(name_or_path);
        let var_map = self.args.layout_var_map();
        match freminal_common::layout::Layout::from_file(&path) {
            Ok(layout) => match layout.apply_variables(positionals, &var_map).resolve() {
                Ok(resolved) if resolved.windows.is_empty() => {
                    // A structurally-valid but empty layout (no windows /
                    // no panes) cannot produce a usable window.  Treat it
                    // as "no layout applies" so the caller falls back to a
                    // default shell rather than rendering a blank/fatal
                    // window.
                    error!("Layout '{}' contains no windows", path.display());
                    self.push_error_toast(
                        "Layout is empty",
                        Some(format!(
                            "{} defines no windows or panes; starting a default shell.",
                            path.display()
                        )),
                    );
                    None
                }
                Ok(mut resolved) => {
                    self.apply_cli_working_directory(&mut resolved);
                    Some(SourcedLayout {
                        layout: resolved,
                        source: self.layout_source(&path),
                        opening: LayoutOpening::Requested,
                    })
                }
                Err(e) => {
                    error!("Failed to resolve layout '{}': {e}", path.display());
                    self.note_unreadable_layout(&path);
                    self.push_error_toast(
                        "Failed to resolve layout",
                        Some(format!("{}: {e}", path.display())),
                    );
                    None
                }
            },
            Err(e) => {
                error!("Failed to load layout '{}': {e}", path.display());
                self.note_unreadable_layout(&path);
                self.push_error_toast(
                    "Failed to load layout",
                    Some(format!("{}: {e}", path.display())),
                );
                None
            }
        }
    }

    /// Load and resolve the saved session at `path`.
    ///
    /// Returns `None` after pushing an error toast if the file cannot be
    /// applied or holds no windows.
    fn resolve_saved_session(&self, path: &std::path::Path) -> Option<SourcedLayout> {
        match freminal_common::layout::Layout::from_file(path).and_then(|l| {
            l.apply_variables(&[], &std::collections::HashMap::new())
                .resolve()
        }) {
            // A blank or zero-window `last_session.toml` deserializes to a
            // structurally-valid but empty `Layout` (every field is
            // `#[serde(default)]`), so parsing *succeeds* and we land here with
            // no windows.  This is exactly the corruption case observed when a
            // previous run was killed mid-write (e.g. an aggressive reboot
            // truncated the file): without this guard the empty layout produced
            // a blank window and a fatal-error panel at startup.  Treat it like
            // a parse failure — warn the user via a non-blocking toast and fall
            // back to a default shell so the terminal still starts.
            Ok(resolved) if resolved.windows.is_empty() => {
                error!(
                    "restore_last_session: {} contains no windows (blank/corrupt session)",
                    path.display()
                );
                self.push_error_toast(
                    "Could not restore last session",
                    Some(
                        "The saved session was empty or corrupt; starting a default shell."
                            .to_owned(),
                    ),
                );
                None
            }
            Ok(resolved) => Some(SourcedLayout {
                layout: resolved,
                source: LayoutSource::LastSession,
                opening: LayoutOpening::StartupRestore,
            }),
            Err(e) => {
                error!(
                    "restore_last_session: failed to apply {}: {e}",
                    path.display()
                );
                self.request_session_copy();
                self.push_error_toast(
                    "Failed to restore last session",
                    Some(format!("{}: {e}", path.display())),
                );
                None
            }
        }
    }
}

/// How often a window whose hot-reload shader is configured but not running
/// re-checks the file. A failed compile leaves the window idle with no active
/// shader (so no 16ms cadence polls the file); one second is slow enough to be
/// negligible and fast enough that saving a fixed shader takes effect promptly.
const SHADER_HOT_RELOAD_RETRY_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// What a window's post-processing renderer is doing with its shader, as far
/// as the hot-reload poll cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowShaderState {
    /// A shader is compiled and running; its `u_time` animation already keeps
    /// the window at a 16ms frame cadence.
    Active,
    /// A shader (or its removal) is waiting for the paint callback to consume
    /// it; a follow-up frame is already owed.
    HandOffPending,
    /// No shader is running and none is on its way: it was never loaded, or
    /// the last compile or renderer init failed.
    Inactive,
}

impl WindowShaderState {
    const fn of(post: &WindowPostRenderer) -> Self {
        if post.is_active() {
            Self::Active
        } else if post.pending_shader.is_some() {
            Self::HandOffPending
        } else {
            Self::Inactive
        }
    }
}

/// Whether [`hand_shader_to_window`] reached the window's renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShaderHandOff {
    /// The shader is queued on the window's renderer; the window needs a wake
    /// to compile it.
    Delivered,
    /// The renderer's lock was poisoned, so nothing was queued.
    Skipped,
}

/// Queue `src` on another window's post-processing renderer and record the
/// file's modification time as that window's last-seen one.
///
/// Recording the time is what stops the receiving window from treating the
/// same change as new on its own next poll, which would re-read the file,
/// compile it a second time and hand it back to the window that found it.
/// The time is only recorded when the shader was actually queued, so a window
/// that could not take it still notices the change itself.
fn hand_shader_to_window(
    window_post: &Mutex<WindowPostRenderer>,
    last_mtime: &mut Option<std::time::SystemTime>,
    src: &str,
    mtime: Option<std::time::SystemTime>,
) -> ShaderHandOff {
    let Ok(mut post) = window_post.lock() else {
        return ShaderHandOff::Skipped;
    };
    post.pending_shader = Some(Some(src.to_owned()));
    *last_mtime = mtime;
    ShaderHandOff::Delivered
}

/// The delay after which a window must run a frame to re-check a hot-reload
/// shader file, or `None` when no poll is needed.
///
/// Only a configured hot-reload shader that is not running needs one: an
/// active shader is polled by its own frames, a pending hand-off by the
/// follow-up frame it already owes, and without a configured path or with
/// hot-reload off there is nothing to watch.
fn shader_hot_reload_poll_delay(
    shader: &freminal_common::config::ShaderConfig,
    state: WindowShaderState,
) -> Option<std::time::Duration> {
    (shader.hot_reload && shader.path.is_some() && state == WindowShaderState::Inactive)
        .then_some(SHADER_HOT_RELOAD_RETRY_POLL)
}

#[cfg(test)]
mod tests {
    use super::{
        SHADER_HOT_RELOAD_RETRY_POLL, SettingsOwnerCloseDecision, WindowShaderState,
        cursor_blink_wants_repaint, cursor_wants_blink_wake, os_color_scheme,
        pointer_forces_full_present, settings_owner_close_decision, shader_hot_reload_poll_delay,
    };
    use super::{ShaderHandOff, hand_shader_to_window};
    use crate::gui::frame_damage::{self, PaneDamageInput};
    use crate::gui::pane_exit::PaneExitPolicy;
    use crate::gui::pane_spawn_site::PaneSpawnChoice;
    use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage, WindowPostRenderer};
    use crate::gui::terminal::cursor_appearance::{
        CursorAppearance, CursorAppearanceInputs, CursorFocus, CursorVisibility, EchoState,
    };
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::args::Args;
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{Config, UnfocusedCursorStyle};
    use freminal_common::cursor::CursorVisualStyle;
    use freminal_terminal_emulator::io::PaneProgram;
    use std::sync::{Arc, Mutex};

    /// A [`FreminalGui`](super::FreminalGui) started with `argv`, holding no windows.
    fn gui_started_with(argv: &[&str]) -> super::FreminalGui {
        use clap::Parser as _;
        let (mut gui, _) = gui_with_windows(&Config::default(), &[]);
        gui.args = Args::parse_from(argv).with_execute_folded();
        gui
    }

    /// The first window's default pane is the one pane that runs the
    /// command-line command, and `--hold` holds it.
    #[test]
    fn the_first_window_pane_runs_the_command_and_is_held() {
        let gui = gui_started_with(&["freminal", "--hold", "btop"]);
        let command = ["btop".to_owned()];
        assert_eq!(
            gui.startup_spawn_choice(),
            PaneSpawnChoice {
                program: PaneProgram::Command(&command),
                exit_policy: PaneExitPolicy::Hold,
            }
        );
    }

    /// A window opened from a running one opens the shell and closes with its
    /// child, whatever the command line says.
    #[test]
    fn a_new_window_pane_runs_the_shell_and_closes() {
        let gui = gui_started_with(&["freminal", "--hold", "btop"]);
        assert_eq!(
            gui.new_window_spawn_choice(),
            PaneSpawnChoice {
                program: PaneProgram::Shell,
                exit_policy: PaneExitPolicy::Close,
            }
        );
    }

    /// Run one egui pass with `system_theme` reported by the OS and
    /// `palette_dark_mode` written into the active visuals the way the
    /// chrome-style pass does.
    fn run_pass(ctx: &egui::Context, system_theme: Option<egui::Theme>, palette_dark_mode: bool) {
        let raw = egui::RawInput {
            system_theme,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |_ui| {
            ctx.global_style_mut(|style| style.visuals.dark_mode = palette_dark_mode);
        });
        // No painter consumes this pass, so defuse the unapplied-textures
        // drop check.
        output.drop_without_applying_deltas();
    }

    #[test]
    fn palette_dark_mode_does_not_register_as_os_preference() {
        let ctx = egui::Context::default();
        run_pass(&ctx, Some(egui::Theme::Light), true);
        // The palette wrote `dark_mode = true`; the OS still says light.
        assert!(ctx.global_style().visuals.dark_mode);
        assert_eq!(os_color_scheme(&ctx), ColorScheme::Light);

        // Stable across frames even though the palette keeps writing dark.
        run_pass(&ctx, Some(egui::Theme::Light), true);
        assert_eq!(os_color_scheme(&ctx), ColorScheme::Light);
    }

    #[test]
    fn os_theme_change_registers() {
        let ctx = egui::Context::default();
        run_pass(&ctx, Some(egui::Theme::Dark), false);
        assert_eq!(os_color_scheme(&ctx), ColorScheme::Dark);

        run_pass(&ctx, Some(egui::Theme::Light), false);
        assert_eq!(os_color_scheme(&ctx), ColorScheme::Light);

        run_pass(&ctx, Some(egui::Theme::Dark), false);
        assert_eq!(os_color_scheme(&ctx), ColorScheme::Dark);
    }

    fn shader_config(
        path: Option<&str>,
        hot_reload: bool,
    ) -> freminal_common::config::ShaderConfig {
        freminal_common::config::ShaderConfig {
            path: path.map(std::path::PathBuf::from),
            hot_reload,
        }
    }

    #[test]
    fn a_hot_reload_shader_that_is_not_running_is_polled_at_the_bounded_cadence() {
        assert_eq!(
            shader_hot_reload_poll_delay(
                &shader_config(Some("/s.glsl"), true),
                WindowShaderState::Inactive
            ),
            Some(SHADER_HOT_RELOAD_RETRY_POLL),
            "a failed compile leaves nothing else to notice the file being fixed"
        );
        assert!(
            SHADER_HOT_RELOAD_RETRY_POLL >= std::time::Duration::from_millis(500),
            "the poll is slow: it is a retry, not an animation cadence"
        );
    }

    #[test]
    fn an_active_or_handed_off_shader_needs_no_poll() {
        let config = shader_config(Some("/s.glsl"), true);
        assert_eq!(
            shader_hot_reload_poll_delay(&config, WindowShaderState::Active),
            None,
            "the active shader's own 16ms frames poll the file"
        );
        assert_eq!(
            shader_hot_reload_poll_delay(&config, WindowShaderState::HandOffPending),
            None,
            "the hand-off already owes a follow-up frame"
        );
    }

    #[test]
    fn no_poll_without_a_configured_hot_reload_shader() {
        assert_eq!(
            shader_hot_reload_poll_delay(&shader_config(None, true), WindowShaderState::Inactive),
            None,
            "no path: nothing to watch"
        );
        assert_eq!(
            shader_hot_reload_poll_delay(
                &shader_config(Some("/s.glsl"), false),
                WindowShaderState::Inactive
            ),
            None,
            "hot reload off: the file is never re-read"
        );
    }

    #[test]
    fn handing_a_shader_to_a_window_records_the_mtime_so_it_is_not_seen_as_new() {
        let mtime = Some(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(5));
        let post = Mutex::new(WindowPostRenderer::new());
        let mut last_mtime = None;

        let outcome = hand_shader_to_window(&post, &mut last_mtime, "void main() {}", mtime);

        assert_eq!(outcome, ShaderHandOff::Delivered);
        assert_eq!(
            last_mtime, mtime,
            "the receiving window must already know this file version"
        );
        assert_eq!(
            post.lock().unwrap().pending_shader,
            Some(Some("void main() {}".to_owned()))
        );
    }

    #[test]
    fn a_window_whose_renderer_lock_is_poisoned_keeps_its_old_mtime() {
        let post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let poisoner = Arc::clone(&post);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("poison the renderer lock");
        })
        .join();
        let mut last_mtime = None;

        let outcome = hand_shader_to_window(
            &post,
            &mut last_mtime,
            "void main() {}",
            Some(std::time::SystemTime::UNIX_EPOCH),
        );

        assert_eq!(outcome, ShaderHandOff::Skipped);
        assert_eq!(
            last_mtime, None,
            "nothing was queued, so nothing is recorded"
        );
    }

    #[test]
    fn shader_state_follows_the_renderers_pending_hand_off() {
        let mut post = crate::gui::renderer::WindowPostRenderer::new();
        assert_eq!(
            WindowShaderState::of(&post),
            WindowShaderState::Inactive,
            "a fresh renderer runs no shader"
        );
        post.pending_shader = Some(Some("void main() {}".to_owned()));
        assert_eq!(
            WindowShaderState::of(&post),
            WindowShaderState::HandOffPending
        );
        post.pending_shader = Some(None);
        assert_eq!(
            WindowShaderState::of(&post),
            WindowShaderState::HandOffPending,
            "a pending clear is a hand-off too"
        );
    }

    /// Ask the scheduler gate through the same entry point the call site uses.
    fn wants_repaint(
        style: &CursorVisualStyle,
        visibility: CursorVisibility,
        echo: EchoState,
        focus: CursorFocus,
        unfocused_style: UnfocusedCursorStyle,
    ) -> bool {
        cursor_wants_blink_wake(&CursorAppearanceInputs {
            snapshot_visible: visibility,
            echo,
            focus,
            style: style.clone(),
            unfocused_style,
        })
    }

    #[test]
    fn focused_blink_cursor_wants_repaint() {
        assert!(wants_repaint(
            &CursorVisualStyle::BlockCursorBlink,
            CursorVisibility::Shown,
            EchoState::Normal,
            CursorFocus::Focused,
            UnfocusedCursorStyle::Hollow,
        ));
    }

    #[test]
    fn hidden_cursor_never_wants_repaint() {
        // DECTCEM-hidden: the btop / full-screen-TUI case. Style is still
        // blink, but the cursor is hidden, so we must not wake ~2x/sec.
        assert!(!wants_repaint(
            &CursorVisualStyle::BlockCursorBlink,
            CursorVisibility::Hidden,
            EchoState::Normal,
            CursorFocus::Focused,
            UnfocusedCursorStyle::Hollow,
        ));
    }

    #[test]
    fn echo_off_cursor_never_wants_repaint() {
        // Password echo-off hides the cursor -> no wake.
        assert!(!wants_repaint(
            &CursorVisualStyle::BlockCursorBlink,
            CursorVisibility::Shown,
            EchoState::EchoOff,
            CursorFocus::Focused,
            UnfocusedCursorStyle::Hollow,
        ));
    }

    #[test]
    fn inactive_pane_never_wants_repaint_for_any_unfocused_style() {
        for unfocused_style in [
            UnfocusedCursorStyle::Hollow,
            UnfocusedCursorStyle::Unchanged,
            UnfocusedCursorStyle::Hidden,
        ] {
            assert!(
                !wants_repaint(
                    &CursorVisualStyle::BlockCursorBlink,
                    CursorVisibility::Shown,
                    EchoState::Normal,
                    CursorFocus::InactivePane,
                    unfocused_style,
                ),
                "inactive pane with {unfocused_style:?} must not request a blink wake"
            );
        }
    }

    #[test]
    fn unfocused_window_never_wants_repaint_for_any_unfocused_style() {
        // `Unchanged` keeps the shape but forces it steady, so even that must
        // not wake: an unfocused window stops waking for blinks.
        for unfocused_style in [
            UnfocusedCursorStyle::Hollow,
            UnfocusedCursorStyle::Unchanged,
            UnfocusedCursorStyle::Hidden,
        ] {
            assert!(
                !wants_repaint(
                    &CursorVisualStyle::BlockCursorBlink,
                    CursorVisibility::Shown,
                    EchoState::Normal,
                    CursorFocus::UnfocusedWindow,
                    unfocused_style,
                ),
                "unfocused window with {unfocused_style:?} must not request a blink wake"
            );
        }
    }

    #[test]
    fn hollow_appearance_never_wants_repaint_even_if_focus_were_focused() {
        // The gate keys on the appearance, not only on focus: a hollow cursor
        // is steady.
        assert!(!cursor_blink_wants_repaint(
            &CursorAppearance::Hollow,
            CursorFocus::Focused
        ));
        assert!(!cursor_blink_wants_repaint(
            &CursorAppearance::Hidden,
            CursorFocus::Focused
        ));
    }

    #[test]
    fn non_blink_cursor_never_wants_blink_repaint() {
        // A steady (non-blink) cursor never needs the periodic wake, even
        // when fully visible and focused.
        for style in [
            CursorVisualStyle::BlockCursorSteady,
            CursorVisualStyle::UnderlineCursorSteady,
            CursorVisualStyle::VerticalLineCursorSteady,
        ] {
            assert!(
                !wants_repaint(
                    &style,
                    CursorVisibility::Shown,
                    EchoState::Normal,
                    CursorFocus::Focused,
                    UnfocusedCursorStyle::Hollow,
                ),
                "steady style {style:?} must not request a blink wake"
            );
        }
    }

    #[test]
    fn each_blink_style_variant_wants_repaint_when_focused_and_visible() {
        for style in [
            CursorVisualStyle::BlockCursorBlink,
            CursorVisualStyle::UnderlineCursorBlink,
            CursorVisualStyle::VerticalLineCursorBlink,
        ] {
            assert!(
                wants_repaint(
                    &style,
                    CursorVisibility::Shown,
                    EchoState::Normal,
                    CursorFocus::Focused,
                    UnfocusedCursorStyle::Hollow,
                ),
                "blink style {style:?} must request a wake when visible"
            );
        }
    }

    #[test]
    fn pointer_forces_full_present_truth_table() {
        // Moving + over chrome -> force Full (hover tint changed).
        assert!(pointer_forces_full_present(true, true, false));
        // Moving + border drag latched -> force Full (drag may have moved the
        // pointer off the ±3px sensor mid-drag).
        assert!(pointer_forces_full_present(true, false, true));
        // Moving over plain terminal content, no drag -> no forced Full; the
        // terminal band tracks its own hover damage separately.
        assert!(!pointer_forces_full_present(true, false, false));
        // Not moving, over chrome -> no forced Full (nothing changed).
        assert!(!pointer_forces_full_present(false, true, false));
        // Not moving, border drag latched -> no forced Full (drag state alone
        // is not motion; `border_drag_active` only matters combined with
        // actual pointer movement).
        assert!(!pointer_forces_full_present(false, false, true));
        // Not moving, neither chrome nor drag -> no forced Full.
        assert!(!pointer_forces_full_present(false, false, false));
    }

    /// Pins the `stage_frame_damage` double-write contract (see that
    /// function's doc): the partial-present pre-composition `FrameDamage` decided by
    /// `decide_frame_damage` (write #1, assigned to
    /// `win.pending_frame_damage` at the `stage_frame_damage` call site) and
    /// the chrome-damage post-composition value produced by
    /// `compose_with_chrome_damage` (write #2, applied after `central_body`
    /// returns) must be able to disagree — that disagreement is the entire
    /// reason the second write exists (a chrome-changed frame must not be
    /// presented `Partial` even if the partial-present signals alone said so). If the two
    /// writes were ever collapsed into one, this frame's pre-composition
    /// `Partial` and post-composition `Full` would silently converge and
    /// this assertion would start failing loudly instead of the bug
    /// regressing silently.
    #[test]
    fn pending_frame_damage_double_write_stays_distinct() {
        // One pane took the cursor-only fast path with a real damage rect,
        // no bell, no force-full/toast override -> `decide_frame_damage`
        // (write #1) resolves to `Partial`.
        let per_pane_damage = [PaneDamageInput {
            bell_active: false,
            cursor_damage: PaneFrameDamage::CursorOnly(Some(PaneDamageRect {
                x: 0,
                y: 0,
                width: 8,
                height: 16,
            })),
            search_overlay_rects: Vec::new(),
        }];
        let pre_composition = frame_damage::decide_frame_damage(false, false, &per_pane_damage);
        assert!(
            matches!(pre_composition, freminal_windowing::FrameDamage::Partial(_)),
            "expected write #1 (pre-composition) to be Partial, got {pre_composition:?}"
        );

        // The chrome-cache decision independently found chrome pixels
        // changed this same frame (e.g. a hover tint moved) -> write #2
        // upgrades the pre-composition `Partial` to `Full`.
        let post_composition = frame_damage::compose_with_chrome_damage(
            pre_composition,
            freminal_windowing::ChromeDamage::Changed,
        );
        assert!(
            matches!(post_composition, freminal_windowing::FrameDamage::Full),
            "expected write #2 (post-composition) to be Full, got {post_composition:?}"
        );
    }

    #[test]
    fn not_owner_ignores_other_state() {
        assert_eq!(
            settings_owner_close_decision(false, false),
            SettingsOwnerCloseDecision::NotOwner
        );
        assert_eq!(
            settings_owner_close_decision(false, true),
            SettingsOwnerCloseDecision::NotOwner,
            "a non-owner window closing must never touch the settings guard, \
             even if `has_unsaved` happens to be set for some other window"
        );
    }

    #[test]
    fn clean_owner_closes_now() {
        assert_eq!(
            settings_owner_close_decision(true, false),
            SettingsOwnerCloseDecision::CloseNow
        );
    }

    #[test]
    fn dirty_owner_is_vetoed_with_prompt() {
        assert_eq!(
            settings_owner_close_decision(true, true),
            SettingsOwnerCloseDecision::VetoWithPrompt
        );
    }

    // ── Terminal band shape-index-range extraction ──
    //
    // These tests pin the underlying mechanism `update()` uses to bound the
    // terminal band's shape-index range: paint the band into the SAME
    // `LayerId::background()` layer chrome already uses (no dedicated
    // layer), remember the shape count before ("`band_shape_start`"), and
    // read `all_entries().skip(start)` to identify exactly the range
    // appended since. Production captures `band_shape_end`
    // the same way and hands back `[band_shape_start, band_shape_end)` as a
    // range via `App::take_terminal_band_range`, rather than cloning the
    // shapes out here — but the boundary-counting primitive these tests
    // exercise is identical either way. A full `FreminalGui`/`PerWindowState`
    // cannot be constructed headlessly (`freminal_windowing::WindowId` has
    // no public constructor outside the real winit event loop), so this
    // validates the extraction primitive directly against a bare
    // `egui::Context`, independent of the app.

    #[test]
    fn band_shape_range_extraction_finds_only_shapes_painted_after_start() {
        let ctx = egui::Context::default();

        // A shape painted *before* `band_shape_start` is captured (mirrors
        // chrome — menu bar, tab bar — painting into the background layer
        // earlier in the same pass) must NOT be included in the extracted
        // range.
        let mut extracted: Vec<egui::epaint::ClippedShape> = Vec::new();
        let mut chrome_shape_count = 0usize;
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            // "Chrome" shape, painted before the band region starts.
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(5.0, 5.0)),
                0.0,
                egui::Color32::BLUE,
            );
            chrome_shape_count = ui.ctx().graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or(0, |list| list.all_entries().len())
            });

            // Capture point, exactly as production does immediately before
            // the band region.
            let band_shape_start = ui.ctx().graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or(0, |list| list.all_entries().len())
            });

            // Band shapes, painted into the same `ui` (background layer).
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(10.0, 10.0)),
                0.0,
                egui::Color32::RED,
            );
            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(30.0, 30.0), egui::vec2(10.0, 10.0)),
                0.0,
                egui::Color32::GREEN,
            );

            extracted = ui.ctx().graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or_else(Vec::new, |list| {
                        list.all_entries().skip(band_shape_start).cloned().collect()
                    })
            });
        });
        discarded_output.drop_without_applying_deltas();

        assert_eq!(
            chrome_shape_count, 1,
            "sanity: exactly one chrome shape painted before the band"
        );
        assert_eq!(
            extracted.len(),
            2,
            "expected exactly the two band shapes, none of the chrome shape painted \
             before `band_shape_start`"
        );
    }

    #[test]
    fn band_shape_range_extraction_is_a_clone_not_a_drain() {
        // Correctness requirement: extraction must NOT remove the
        // shapes from the background layer. Confirms the real shapes are
        // still present after our clone-only extraction, and that egui's
        // own `end_pass` still drains them into `FullOutput.shapes` — i.e.
        // rendering is unaffected by the extraction seam existing.
        let ctx = egui::Context::default();

        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let band_shape_start = ui.ctx().graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or(0, |list| list.all_entries().len())
            });

            ui.painter().rect_filled(
                egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.0, 10.0)),
                0.0,
                egui::Color32::RED,
            );

            // Clone-only extraction (no removal from the layer), exactly as
            // production does.
            let extracted: Vec<egui::epaint::ClippedShape> = ui.ctx().graphics(|g| {
                g.get(egui::LayerId::background())
                    .map_or_else(Vec::new, |list| {
                        list.all_entries().skip(band_shape_start).cloned().collect()
                    })
            });
            assert_ne!(extracted, []);
        });
        full_output.textures_delta.clear();

        assert!(
            !full_output.shapes.is_empty(),
            "the background layer's shapes must still drain into FullOutput.shapes \
             (byte-identical rendering) because extraction does not remove them"
        );
    }

    // ── Regression test: same-layer widgets are not cross-layer-hidden ──
    //
    // This is the blocker an earlier design hit: routing the terminal band
    // into a *second*
    // `Order::Background` layer (distinct from `LayerId::background()`,
    // which chrome — menu bar, tab bar, and the `CentralPanel`'s own root
    // widget rect — paints into) trips egui 0.35's cross-layer hit-test
    // "hidden" rule (`egui-0.35.0/src/hit_test.rs:145-148`): a widget is
    // hidden from hover/click/drag if a LATER widget on a DIFFERENT layer
    // contains its rect. `CentralPanel`'s content-area widget rect covers
    // the whole band, so once the band moved to its own layer, every
    // `ui.interact()` widget inside the band (e.g. the command-block gutter
    // hover highlight) was liable to be permanently hidden — the two
    // untracked `Order::Background` layers tie-break by `IdMap` (hash)
    // iteration order (`nohash_hasher::IntMap`), which the second test below
    // reproduces deterministically for the exact `band_layer_id` scheme the
    // first attempt used, and is NOT controlled by paint call order.
    //
    // This is a real behavioral test (not merely structural): it drives two
    // full `egui::Context::run_ui` passes with an injected
    // `Event::PointerMoved`, exactly as a real frame would, and reads
    // `Response::hovered()` — which is the same mechanism the failing
    // command-block gutter hover highlight relies on.
    #[test]
    fn same_layer_widget_is_not_hidden_by_containing_widget() {
        let big_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let small_rect = egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(20.0, 20.0));
        let pointer_pos = small_rect.center();

        let ctx = egui::Context::default();

        // Frame 1: register both widgets on the SAME layer as `ui`
        // (`LayerId::background()`) — mirroring the fixed `update()`, where
        // the band paints directly into `ui` rather than a dedicated
        // `band_layer_id`. `big` mimics `CentralPanel`'s content-area
        // widget rect (which fully contains the band); `small` mimics a
        // band-region interactive widget (e.g. the command-block gutter).
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _big = ui.interact(
                big_rect,
                egui::Id::unique("root_content_area"),
                egui::Sense::hover(),
            );
            let _small = ui.interact(
                small_rect,
                egui::Id::unique("band_widget"),
                egui::Sense::click(),
            );
        });
        discarded_output.drop_without_applying_deltas();

        // Frame 2: pointer is over `small_rect`. Hit-testing (computed at
        // the start of this frame from frame 1's registered widget rects)
        // must find `band_widget` hovered — same-layer widgets are never
        // subject to the cross-layer "hidden" rule, regardless of paint
        // order, since `hit_test.rs` only hides a widget when
        // `current.layer_id != next.layer_id`.
        let raw_input = egui::RawInput {
            events: vec![egui::Event::PointerMoved(pointer_pos)],
            ..Default::default()
        };
        let mut small_hovered = false;
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(raw_input, |ui| {
            let _big = ui.interact(
                big_rect,
                egui::Id::unique("root_content_area"),
                egui::Sense::hover(),
            );
            let small_response = ui.interact(
                small_rect,
                egui::Id::unique("band_widget"),
                egui::Sense::click(),
            );
            small_hovered = small_response.hovered();
        });
        discarded_output.drop_without_applying_deltas();

        assert!(
            small_hovered,
            "a widget fully contained by another widget on the SAME layer must \
             still be hoverable — this is the invariant the terminal band relies \
             on by staying in `LayerId::background()` rather than a dedicated layer"
        );
    }

    #[test]
    fn dedicated_background_layer_hides_contained_widget_cross_layer() {
        // Reproduces the actual blocker: the earlier design routed the
        // band into `band_layer_id` (a second `Order::Background` layer,
        // keyed by window id, exactly as constructed below) instead of
        // `LayerId::background()`. This deterministically demonstrates that
        // scheme hides a band widget behind the root content-area widget,
        // for this pinned egui/ahash version (the `IdMap` hash tie-break
        // ordering between two `Order::Background` layers is fixed for a
        // given ahash seed/version but is an internal implementation detail
        // — NOT something application code controls or should rely on,
        // which is precisely why the band must not use a second layer at
        // all, in either tie-break order).
        let big_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let small_rect = egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(20.0, 20.0));
        let pointer_pos = small_rect.center();
        let band_layer_id = egui::LayerId::new(
            egui::Order::Background,
            egui::Id::unique("freminal_terminal_band").with(egui::Id::unique("probe_window")),
        );

        let ctx = egui::Context::default();
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _big = ui.interact(
                big_rect,
                egui::Id::unique("root_content_area"),
                egui::Sense::hover(),
            );
            let band_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(big_rect)
                    .layer_id(band_layer_id),
            );
            let _small = band_ui.interact(
                small_rect,
                egui::Id::unique("band_widget"),
                egui::Sense::click(),
            );
        });
        discarded_output.drop_without_applying_deltas();

        let raw_input = egui::RawInput {
            events: vec![egui::Event::PointerMoved(pointer_pos)],
            ..Default::default()
        };
        let mut small_hovered = false;
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(raw_input, |ui| {
            let _big = ui.interact(
                big_rect,
                egui::Id::unique("root_content_area"),
                egui::Sense::hover(),
            );
            let band_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(big_rect)
                    .layer_id(band_layer_id),
            );
            let small_response = band_ui.interact(
                small_rect,
                egui::Id::unique("band_widget"),
                egui::Sense::click(),
            );
            small_hovered = small_response.hovered();
        });
        discarded_output.drop_without_applying_deltas();

        assert!(
            !small_hovered,
            "expected the dedicated-layer scheme to reproduce the cross-layer \
             hidden-widget blocker (this pins down WHY that approach was reverted)"
        );
    }
}

#[cfg(test)]
mod pane_repaint_need_tests {
    //! What a pane asks the frame scheduler for after a frame draws it.
    //!
    //! A snapshot the pane has not drawn before is never a reason for a
    //! delay: the PTY thread's own wake already pairs every published snapshot
    //! with a frame. Only a blinking cursor, blinking text, or an in-frame
    //! animation (the cursor trail among them) schedule a further frame.

    use super::{BlinkWakeGate, CURSOR_BLINK_WAKE_PERIOD, PaneRepaintNeed, pane_repaint_need};
    use crate::gui::frame_drain::WindowFocus;
    use crate::gui::terminal::PaneRenderCache;
    use crate::gui::terminal::cursor_appearance::{
        CursorAppearanceInputs, CursorVisibility, EchoState, cursor_focus,
    };
    use crate::gui::terminal::input::PaneFocus;
    use crate::gui::test_support::ShowHarness;
    use crate::gui::view_state::TEXT_BLINK_TICK_DURATION;
    use freminal_common::config::UnfocusedCursorStyle;
    use freminal_common::cursor::CursorVisualStyle;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use std::sync::Arc;
    use std::time::Duration;

    /// A snapshot whose rows carry `epochs`, with a shown cursor of `style`.
    fn snapshot(epochs: &[u64], style: CursorVisualStyle) -> TerminalSnapshot {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.row_epochs = Arc::from(epochs);
        snapshot.show_cursor = true;
        snapshot.cursor_visual_style = style;
        snapshot
    }

    /// What the scheduler gate sees for `snapshot` on a pane with `pane`
    /// focus in a focused window, as the frame builds it.
    fn cursor_for(
        snapshot: &TerminalSnapshot,
        echo: EchoState,
        pane: PaneFocus,
    ) -> CursorAppearanceInputs {
        CursorAppearanceInputs {
            snapshot_visible: CursorVisibility::from_bool(snapshot.show_cursor),
            echo,
            focus: cursor_focus(pane, WindowFocus::Focused),
            style: snapshot.cursor_visual_style.clone(),
            unfocused_style: UnfocusedCursorStyle::Hollow,
        }
    }

    /// One frame's decision for the active pane.
    fn need(cache: &mut PaneRenderCache, snapshot: &TerminalSnapshot) -> PaneRepaintNeed {
        pane_repaint_need(
            cache,
            snapshot,
            &cursor_for(snapshot, EchoState::Normal, PaneFocus::Active),
            PaneFocus::Active,
        )
    }

    /// A snapshot with one extra cursor of `shape`, DECTCEM off.
    fn hidden_main_with_extra(
        style: CursorVisualStyle,
        shape: Option<freminal_common::buffer_states::multi_cursor::ExtraCursorShape>,
    ) -> TerminalSnapshot {
        use freminal_common::buffer_states::multi_cursor::{
            ExtraCursorRun, ExtraCursors, ResolvedExtraCursorColor,
        };
        let mut drawn = snapshot(&[1, 2], style);
        drawn.show_cursor = false;
        if let Some(shape) = shape {
            drawn.extra_cursors = Arc::new(ExtraCursors {
                runs: Box::new([ExtraCursorRun {
                    row: 0,
                    left: 0,
                    right: 0,
                    shape,
                }]),
                text: ResolvedExtraCursorColor::Unset,
                cursor: ResolvedExtraCursorColor::Unset,
            });
        }
        drawn
    }

    /// A blinking extra keeps the blink wake alive while DECTCEM hides the
    /// main cursor; without extras the same pane asks for nothing.
    #[test]
    fn a_blinking_extra_wakes_the_pane_while_the_main_cursor_is_hidden() {
        use freminal_common::buffer_states::multi_cursor::ExtraCursorShape;

        let mut cache = PaneRenderCache::new();
        let with_extra = hidden_main_with_extra(
            CursorVisualStyle::BlockCursorBlink,
            Some(ExtraCursorShape::FollowMain),
        );
        assert_eq!(
            need(&mut cache, &with_extra).delay,
            Some(CURSOR_BLINK_WAKE_PERIOD)
        );

        let mut cache = PaneRenderCache::new();
        let without = hidden_main_with_extra(CursorVisualStyle::BlockCursorBlink, None);
        assert_eq!(need(&mut cache, &without).delay, None);
    }

    /// An extra blinks exactly when the main style does, so a steady main
    /// style asks for no wake even with extras present.
    #[test]
    fn steady_extras_do_not_wake_the_pane() {
        use freminal_common::buffer_states::multi_cursor::ExtraCursorShape;

        let mut cache = PaneRenderCache::new();
        let steady = hidden_main_with_extra(
            CursorVisualStyle::BlockCursorSteady,
            Some(ExtraCursorShape::Block),
        );
        assert_eq!(need(&mut cache, &steady).delay, None);
    }

    #[test]
    fn a_new_snapshot_with_nothing_animating_requests_no_delay() {
        let mut cache = PaneRenderCache::new();
        let steady = CursorVisualStyle::BlockCursorSteady;

        // The first observation, and each later one that carries different
        // row content, is a "new snapshot". None of them asks for a delay.
        for epochs in [&[1_u64, 1][..], &[1, 2], &[3, 2], &[3, 2, 9]] {
            let drawn = snapshot(epochs, steady.clone());
            let need = need(&mut cache, &drawn);
            assert_eq!(need.delay, None, "epochs {epochs:?}");
            assert_eq!(need.blink_wake, BlinkWakeGate::NotSuppressed);
        }
    }

    #[test]
    fn re_reading_an_unchanged_snapshot_requests_no_delay() {
        let mut cache = PaneRenderCache::new();
        let drawn = snapshot(&[1, 2], CursorVisualStyle::BlockCursorSteady);

        for _ in 0..3 {
            assert_eq!(need(&mut cache, &drawn).delay, None);
        }
    }

    #[test]
    fn a_focused_blinking_cursor_requests_its_period_on_every_frame() {
        let mut cache = PaneRenderCache::new();
        let blinking = snapshot(&[1, 2], CursorVisualStyle::BlockCursorBlink);

        // The first frame observes a new snapshot; the later ones re-read it.
        // The cursor's period is requested either way.
        for _ in 0..3 {
            let need = need(&mut cache, &blinking);
            assert_eq!(need.delay, Some(CURSOR_BLINK_WAKE_PERIOD));
            assert_eq!(need.blink_wake, BlinkWakeGate::NotSuppressed);
        }
        assert_eq!(CURSOR_BLINK_WAKE_PERIOD, Duration::from_millis(500));
    }

    #[test]
    fn blinking_text_requests_the_text_blink_tick_and_wins_over_the_cursor() {
        let mut cache = PaneRenderCache::new();
        for style in [
            CursorVisualStyle::BlockCursorSteady,
            CursorVisualStyle::BlockCursorBlink,
        ] {
            let mut text = snapshot(&[1, 2], style);
            text.has_blinking_text = true;

            // Once as a new snapshot and once re-read.
            for _ in 0..2 {
                assert_eq!(
                    need(&mut cache, &text).delay,
                    Some(TEXT_BLINK_TICK_DURATION)
                );
            }
        }
    }

    #[test]
    fn a_hidden_blinking_cursor_requests_nothing_and_is_counted_only_over_unchanged_content() {
        let mut cache = PaneRenderCache::new();
        let mut hidden = snapshot(&[1, 2], CursorVisualStyle::BlockCursorBlink);
        hidden.show_cursor = false;

        // New content: no delay, and the diagnostic does not count it.
        let first = need(&mut cache, &hidden);
        assert_eq!(first.delay, None);
        assert_eq!(first.blink_wake, BlinkWakeGate::NotSuppressed);

        // The same content re-read: the wake a blink style alone would have
        // scheduled is the one the gate held back.
        let again = need(&mut cache, &hidden);
        assert_eq!(again.delay, None);
        assert_eq!(again.blink_wake, BlinkWakeGate::Suppressed);
    }

    #[test]
    fn the_blink_wake_diagnostic_counts_only_the_active_pane() {
        let mut cache = PaneRenderCache::new();
        let mut hidden = snapshot(&[1, 2], CursorVisualStyle::BlockCursorBlink);
        hidden.show_cursor = false;

        for _ in 0..2 {
            let need = pane_repaint_need(
                &mut cache,
                &hidden,
                &cursor_for(&hidden, EchoState::Normal, PaneFocus::Inactive),
                PaneFocus::Inactive,
            );
            assert_eq!(need.blink_wake, BlinkWakeGate::NotSuppressed);
        }
    }

    #[test]
    fn echo_off_suppresses_the_cursor_wake_like_a_hidden_cursor() {
        let mut cache = PaneRenderCache::new();
        let blinking = snapshot(&[1, 2], CursorVisualStyle::UnderlineCursorBlink);
        let echo_off = |cache: &mut PaneRenderCache| {
            pane_repaint_need(
                cache,
                &blinking,
                &cursor_for(&blinking, EchoState::EchoOff, PaneFocus::Active),
                PaneFocus::Active,
            )
        };

        assert_eq!(echo_off(&mut cache).delay, None);
        assert_eq!(echo_off(&mut cache).blink_wake, BlinkWakeGate::Suppressed);
    }

    /// The cursor trail asks for its next frame from inside the pane's draw,
    /// not from the decision above, so a new snapshot's removal must leave it.
    #[test]
    fn a_cursor_trail_in_flight_still_requests_the_next_frame() {
        let mut harness = ShowHarness::new();
        harness.widget.set_cursor_trail_preview(true, 250);

        let first = harness.feed(b"\x1b[3;4H");
        harness.show_frame(&first, Vec::new());
        // The first frame has no earlier position to glide from.
        let _ = harness.cache.take_pending_repaint_delay();

        let moved = harness.feed(b"\x1b[9;30H");
        harness.show_frame(&moved, Vec::new());

        assert_eq!(
            harness.cache.take_pending_repaint_delay(),
            Some(Duration::from_millis(16)),
            "a gliding cursor needs a frame every 16 ms until it arrives"
        );
    }
}

#[cfg(test)]
mod key_record_hook_tests {
    //! `App::on_key_record` queues a window's key records for the next
    //! `update` pass and ignores windows without terminal state.

    use crate::gui::test_support::gui_with_windows;
    use freminal_common::config::Config;
    use freminal_windowing::{
        App as _, EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition,
        SideModifiers, WindowId,
    };
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey};

    fn record() -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::SuperLeft),
            location: KeyLocation::Left,
            logical_key: Key::Named(NamedKey::Super),
            key_without_modifiers: Key::Named(NamedKey::Super),
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    #[test]
    fn records_are_queued_per_window_in_order() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let first = WindowId::for_test(1);
        let second = WindowId::for_test(2);

        gui.on_key_record(first, record());
        gui.on_key_record(first, record());
        gui.on_key_record(second, record());

        assert_eq!(gui.windows[&first].pending_key_records.len(), 2);
        assert_eq!(gui.windows[&second].pending_key_records.len(), 1);
    }

    #[test]
    fn the_settings_window_keeps_records_only_while_recording() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let settings = WindowId::for_test(99);
        gui.settings_window_id = Some(settings);

        gui.on_key_record(settings, record());
        assert_eq!(gui.settings_modal.waiting_key_records(), 0);

        gui.settings_modal
            .start_recording(freminal_common::keybindings::KeyAction::NewTab);
        gui.on_key_record(settings, record());
        assert_eq!(gui.settings_modal.waiting_key_records(), 1);
        assert_eq!(
            gui.windows[&WindowId::for_test(1)]
                .pending_key_records
                .len(),
            0
        );

        gui.on_key_record(WindowId::for_test(1), record());
        assert_eq!(gui.settings_modal.waiting_key_records(), 1);
    }

    #[test]
    fn record_for_a_window_without_terminal_state_is_ignored() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        // A window being torn down has no `PerWindowState`.
        gui.on_key_record(WindowId::for_test(99), record());

        assert_eq!(gui.windows.len(), 1);
        assert_eq!(
            gui.windows[&WindowId::for_test(1)]
                .pending_key_records
                .len(),
            0
        );
    }
}

#[cfg(test)]
mod tab_label_damage_tests {
    //! A tab label written after the tab bar was drawn (the window-command
    //! drain applies OSC 0/2 titles and bells after the bar) must reach a
    //! frame whose chrome damage covers the tab bar, and must owe the frame
    //! that draws it. These tests run the same three steps `update()` runs
    //! (sample the bar, drain, stage the signals) in the same order.

    use super::{ChromeSignalInputs, stage_chrome_signals};
    use crate::gui::chrome_damage::{self, ChromeLayoutSample, TabBarSample, TabBellDot};
    use crate::gui::frame_damage::compose_with_chrome_damage;
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;
    use crate::gui::window_overlay::{OverlayCover, OverlayPresence};
    use freminal_common::config::{Config, TabTitlePolicy};
    use freminal_windowing::{ChromeDamage, FrameDamage, WindowId};

    const SEPARATOR: &str = ": ";

    pub(super) fn quiet_inputs() -> ChromeSignalInputs {
        ChromeSignalInputs {
            ui_overlay_open: false,
            chrome_style_changed: false,
            active_pane_changed: false,
            shader_recomposites: false,
            toast_active: false,
            chrome_size_changed: false,
            ppp_changed: false,
            chrome_focus_changed: false,
            chrome_warming_up: false,
            foreground_overlay_open: false,
            menu_dropdown: chrome_damage::MenuDropdown::Closed,
            tab_bar_popup: chrome_damage::TabBarPopup::Closed,
            tab_bar_tooltip: chrome_damage::TabBarTooltip::Idle,
            tab_bar_drag: chrome_damage::TabBarDragState::Idle,
            pane_popups: Vec::new(),
            recording_dot: chrome_damage::RecordingDot::Hidden,
        }
    }

    /// What the tab bar would show now, after a frame's refresh of the
    /// program-status records.
    fn sample(win: &mut PerWindowState) -> TabBarSample {
        let look = refresh_program_status(&mut win.tabs);
        TabBarSample::sample(
            &win.tabs,
            TabTitlePolicy::Prefix,
            SEPARATOR,
            chrome_damage::PasswordIndicator::Enabled,
            &look,
        )
    }

    /// Stage this frame's signals from the tab bar as drawn, and make the
    /// resulting snapshot next frame's baseline, exactly as `update()` does.
    fn stage_frame(win: &mut PerWindowState, drawn: TabBarSample) -> chrome_damage::ChromeSignals {
        stage_frame_laid_out(win, drawn, ChromeLayoutSample::default())
    }

    /// [`stage_frame`] with the bars and terminal band laid out as `layout`.
    fn stage_frame_laid_out(
        win: &mut PerWindowState,
        drawn: TabBarSample,
        layout: ChromeLayoutSample,
    ) -> chrome_damage::ChromeSignals {
        let (snapshot, signals) =
            stage_chrome_signals(win, drawn, layout, &[], None, &[], &quiet_inputs());
        win.prev_chrome_tab_snapshot = snapshot;
        signals
    }

    /// A frame whose bar draws exactly the current state.
    fn stage_frame_as_drawn(win: &mut PerWindowState) -> chrome_damage::ChromeSignals {
        let drawn = sample(win);
        stage_frame(win, drawn)
    }

    fn set_title(win: &mut PerWindowState, tab: usize, title: &str) {
        let pane = win
            .tabs
            .iter_mut()
            .nth(tab)
            .and_then(crate::gui::tabs::Tab::active_pane_mut)
            .expect("the tab has an active pane");
        title.clone_into(&mut pane.title);
    }

    fn window(tabs: u64) -> PerWindowState {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
        gui.windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists")
    }

    #[test]
    fn the_layout_picker_raises_modal_open_but_does_not_cover_itself() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        // A first run opens the welcome overlay; it is a modal of its own.
        let _ = gui.welcome.dismiss();
        let mut win = window(1);
        assert!(!gui.modal_open(&win));

        win.layout_picker.open();
        assert!(gui.modal_open(&win));
        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);
    }

    /// Assert that a dialog other than the picker, named `what`, is a modal
    /// that also covers the layout picker.
    fn assert_modal(gui: &crate::gui::FreminalGui, win: &PerWindowState, what: &str) {
        assert_eq!(
            gui.picker_cover(win),
            OverlayCover::Covered,
            "{what} covers the layout picker"
        );
        assert!(gui.modal_open(win), "{what} raises modal_open");
    }

    #[test]
    fn each_other_modal_is_a_modal_and_covers_the_layout_picker() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        let mut win = window(1);
        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);

        gui.pending_save_layout = Some(String::new());
        assert_modal(&gui, &win, "the save-layout prompt");
        gui.pending_save_layout = None;

        gui.about_window_open = true;
        assert_modal(&gui, &win, "the about window");
        gui.about_window_open = false;

        gui.welcome.open();
        assert_modal(&gui, &win, "the welcome overlay");
        let _ = gui.welcome.dismiss();

        win.renaming_tab = Some(win.tabs.active_tab().id);
        assert_modal(&gui, &win, "the tab rename editor");
        win.renaming_tab = None;

        win.consent.open_close(crate::gui::consent::ClosePrompt {
            scope: crate::gui::close_guard::CloseScope::Pane(crate::gui::panes::PaneId::first()),
            running: Vec::new(),
        });
        assert_modal(&gui, &win, "a consent prompt");
        win.consent = crate::gui::consent::ConsentQueue::default();

        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);
    }

    #[test]
    fn the_layout_picker_opening_and_closing_is_a_dismissible_presence_transition() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        let mut win = window(1);

        let closed = gui.sample_dismissible_presence(&win);
        assert_eq!(closed.overlays, OverlayPresence::default());

        win.layout_picker.open();
        let open = gui.sample_dismissible_presence(&win);
        assert_ne!(open.overlays, closed.overlays);
        assert!(chrome_damage::dismissible_presence_transitioned(
            closed, open
        ));

        win.layout_picker.close();
        let closed_again = gui.sample_dismissible_presence(&win);
        assert!(chrome_damage::dismissible_presence_transitioned(
            open,
            closed_again
        ));
    }

    /// One frame's snapshot work as `update()` does it: take the spare,
    /// refill the tab bar and layout, stage, commit.
    fn recycled_frame(
        win: &mut PerWindowState,
        pane_layout: &[(crate::gui::panes::PaneId, egui::Rect)],
    ) {
        let look = refresh_program_status(&mut win.tabs);
        let mut snapshot = win.take_chrome_snapshot_buffers();
        snapshot.tab_bar.refill(
            &win.tabs,
            TabTitlePolicy::Prefix,
            SEPARATOR,
            chrome_damage::PasswordIndicator::Enabled,
            &look,
            chrome_damage::TabBarSample::lock_of(
                win.tabs.active_tab(),
                chrome_damage::PasswordIndicator::Enabled,
            ),
        );
        snapshot.layout.refill(
            None,
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0)),
            pane_layout,
        );
        let (snapshot, _signals) =
            super::stage_chrome_snapshot(win, snapshot, pane_layout, None, &[], &quiet_inputs());
        win.commit_chrome_snapshot(snapshot);
    }

    #[test]
    fn a_steady_frame_reuses_the_snapshot_buffers_of_two_frames_earlier() {
        let mut win = window(2);
        set_title(&mut win, 0, "T0");
        set_title(&mut win, 1, "T1");
        let pane = win.tabs.active_tab().active_pane;
        let layout = [(
            pane,
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0)),
        )];

        // Frames one and two fill the two snapshots the window alternates
        // between (the first starts from an empty spare, the second from the
        // retired default). From the third frame on, nothing may be allocated.
        recycled_frame(&mut win, &layout);
        let first = &win.prev_chrome_tab_snapshot;
        let first_buffers = (
            first.tab_bar.tab_ids.as_ptr(),
            first.tab_bar.tab_titles.as_ptr(),
            first.tab_bar.tab_titles[0].as_ptr(),
            first.pane_ids.as_ptr(),
        );
        recycled_frame(&mut win, &layout);
        assert_ne!(
            win.prev_chrome_tab_snapshot.tab_bar.tab_ids.as_ptr(),
            first_buffers.0,
            "consecutive frames use different snapshots: the previous one is still the baseline"
        );

        // Frame one's snapshot was retired into the spare slot, still holding
        // its buffers: that is what the next frame refills. (Pointers of a
        // live snapshot cannot match by allocator coincidence.)
        let spare = &win.chrome_snapshot_spare;
        assert_eq!(
            (
                spare.tab_bar.tab_ids.as_ptr(),
                spare.tab_bar.tab_titles.as_ptr(),
                spare.tab_bar.tab_titles[0].as_ptr(),
                spare.pane_ids.as_ptr(),
            ),
            first_buffers,
            "the retired snapshot is kept as the spare"
        );

        for frame in 3..=6 {
            recycled_frame(&mut win, &layout);
            let current = &win.prev_chrome_tab_snapshot;
            let buffers = (
                current.tab_bar.tab_ids.as_ptr(),
                current.tab_bar.tab_titles.as_ptr(),
                current.tab_bar.tab_titles[0].as_ptr(),
                current.pane_ids.as_ptr(),
            );
            if frame % 2 == 1 {
                assert_eq!(
                    buffers, first_buffers,
                    "frame {frame} must refill frame one's buffers in place"
                );
            }
        }
    }

    #[test]
    fn a_title_written_after_the_bar_drew_reaches_the_frame_that_draws_it() {
        let mut win = window(1);
        set_title(&mut win, 0, "T0");
        // Settle the baseline: the frame that first drew "T0".
        stage_frame_as_drawn(&mut win);

        // Frame N: the bar draws "T0", then the drain applies OSC 0/2 "T1".
        let drawn = sample(&mut win);
        set_title(&mut win, 0, "T1");
        assert_ne!(
            sample(&mut win),
            drawn,
            "the drain changed what the bar shows, so a follow-up frame is owed"
        );
        let signals = stage_frame(&mut win, drawn);
        assert!(
            !signals.tab_title_changed,
            "frame N still drew \"T0\": it has nothing new on screen to report"
        );
        assert_eq!(
            win.prev_chrome_tab_snapshot.tab_bar.tab_titles,
            ["T0".to_owned()],
            "the baseline is what was drawn, not what the drain wrote afterwards"
        );

        // Frame N+1: the bar draws "T1"; no further drain change.
        let drawn = sample(&mut win);
        assert_eq!(
            sample(&mut win),
            drawn,
            "no follow-up is owed once it is drawn"
        );
        let signals = stage_frame(&mut win, drawn);
        assert!(signals.tab_title_changed, "the first frame drawing \"T1\"");
        let chrome = chrome_damage::decide_chrome_damage(&signals, false, false);
        assert_eq!(chrome, ChromeDamage::Changed);
        assert!(
            matches!(
                compose_with_chrome_damage(FrameDamage::None, chrome),
                FrameDamage::Full
            ),
            "an otherwise-unchanged frame is presented in full, so the bar shows \"T1\""
        );

        // Frame N+2: nothing changed; the bar is not repainted for no reason.
        let signals = stage_frame_as_drawn(&mut win);
        assert!(!signals.tab_title_changed);
        assert_eq!(
            chrome_damage::decide_chrome_damage(&signals, false, false),
            ChromeDamage::Unchanged
        );
    }

    #[test]
    fn a_bell_written_after_the_bar_drew_reaches_the_frame_that_draws_it() {
        let mut win = window(2);
        // Tab 0 is active, so tab 1 is the background tab that gets the dot.
        win.tabs.switch_to(0).expect("tab 0 exists");
        stage_frame_as_drawn(&mut win);

        // Frame N: the bar draws no dot on background tab 1, then its bell
        // rings in the drain.
        let drawn = sample(&mut win);
        if let Some(pane) = win
            .tabs
            .iter_mut()
            .nth(1)
            .and_then(crate::gui::tabs::Tab::active_pane_mut)
        {
            pane.bell_active = true;
        }
        let after_drain = sample(&mut win);
        assert_ne!(after_drain, drawn, "a follow-up frame is owed");
        assert_eq!(after_drain.tab_badges[1].bell_dot, TabBellDot::Shown);
        assert!(!stage_frame(&mut win, drawn).tab_title_changed);

        // Frame N+1 draws the dot and reports it.
        let signals = stage_frame_as_drawn(&mut win);
        assert!(signals.tab_title_changed);
    }

    fn laid_out(tab_bar_y: f32) -> ChromeLayoutSample {
        let bar =
            |y: f32| egui::Rect::from_min_max(egui::pos2(0.0, y), egui::pos2(800.0, y + 28.0));
        ChromeLayoutSample::of(
            Some(&[bar(0.0), bar(tab_bar_y)]),
            egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(800.0, 572.0)),
            &[],
        )
    }

    /// A layout-only config change (here the tab bar moving from the top to
    /// the bottom, which keeps the total chrome height and so changes no
    /// row or column count) leaves every pane `Unchanged`. It must still
    /// present the whole frame once, and only once.
    #[test]
    fn a_layout_only_change_presents_the_whole_frame_once() {
        let mut win = window(1);
        let drawn = sample(&mut win);
        stage_frame_laid_out(&mut win, drawn.clone(), laid_out(28.0));

        // The frame the bar moved: nothing else changed.
        let signals = stage_frame_laid_out(&mut win, drawn.clone(), laid_out(572.0));
        assert!(signals.pane_layout_changed);
        let chrome = chrome_damage::decide_chrome_damage(&signals, false, false);
        assert_eq!(chrome, ChromeDamage::Changed);
        assert!(
            matches!(
                compose_with_chrome_damage(FrameDamage::None, chrome),
                FrameDamage::Full
            ),
            "an otherwise-idle frame is presented in full, so the moved bar shows"
        );

        // The next frame, same layout: no idle repaint.
        let signals = stage_frame_laid_out(&mut win, drawn, laid_out(572.0));
        assert!(!signals.pane_layout_changed);
        let chrome = chrome_damage::decide_chrome_damage(&signals, false, false);
        assert_eq!(chrome, ChromeDamage::Unchanged);
        assert!(matches!(
            compose_with_chrome_damage(FrameDamage::None, chrome),
            FrameDamage::None
        ));
    }

    #[test]
    fn a_password_lock_toggle_presents_the_frame_that_draws_it() {
        let mut win = window(1);
        stage_frame_as_drawn(&mut win);

        // Frame N: the bar draws no lock, then the PTY thread drops echo.
        let drawn = sample(&mut win);
        let pane = win
            .tabs
            .active_tab()
            .active_pane()
            .expect("the active tab has a pane");
        pane.echo_off
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert_ne!(sample(&mut win), drawn, "a follow-up frame is owed");
        assert!(!stage_frame(&mut win, drawn).tab_title_changed);

        // Frame N+1 draws the lock and presents it.
        let signals = stage_frame_as_drawn(&mut win);
        assert!(signals.tab_title_changed);
        let chrome = chrome_damage::decide_chrome_damage(&signals, false, false);
        assert_eq!(chrome, ChromeDamage::Changed);
        assert!(
            matches!(
                compose_with_chrome_damage(FrameDamage::None, chrome),
                FrameDamage::Full
            ),
            "an otherwise-unchanged frame is presented in full, so the lock shows"
        );

        // Frame N+2: nothing changed; no idle repaint.
        let signals = stage_frame_as_drawn(&mut win);
        assert_eq!(
            chrome_damage::decide_chrome_damage(&signals, false, false),
            ChromeDamage::Unchanged
        );
    }

    #[test]
    fn the_active_tab_never_shows_a_bell_dot() {
        let mut win = window(2);
        if let Some(pane) = win.tabs.active_tab_mut().active_pane_mut() {
            pane.bell_active = true;
        }
        assert!(
            sample(&mut win)
                .tab_badges
                .iter()
                .all(|badges| badges.bell_dot == TabBellDot::Hidden)
        );
    }
}

#[cfg(test)]
mod popup_and_geometry_damage_tests {
    //! Decision-level tests of frames whose only visible change is something
    //! *disappearing*, *moving* or *appearing in the menu bar*, run through the
    //! real `stage_frame_damage` / `stage_chrome_signals` /
    //! `decide_chrome_damage` / `compose_with_chrome_damage` chain.
    //!
    //! The pixel harnesses cannot reach these cases: the GL harness in
    //! `renderer/pixel_harness.rs` never builds an egui context, and the egui
    //! harness in `freminal-windowing` paints hand-written UI closures, whereas
    //! the popups, dividers and menu bar here are produced inside
    //! `FreminalTerminalWidget::show`, the menu bar and `update()`, which need
    //! a live window, panes and PTY channels. A harness test with a made-up
    //! popup would only restate that `FrameDamage::None` paints nothing; the
    //! question is what freminal *decides* on these frames, which these tests
    //! answer from the real decision code.
    //!
    //! Each test checks both halves: the frame on which the pixels the previous
    //! frame put on screen must change presents, and the next idle frame
    //! returns to presenting nothing, so no idle repaint is added.

    use super::{ChromeSignalInputs, FrameDamageInputs, stage_chrome_signals, stage_frame_damage};
    use crate::gui::FreminalGui;
    use crate::gui::chrome_damage::{
        self, ChromeLayoutSample, MenuDropdown, RecordingDot, TabBarDragState, TabBarPopup,
        TabBarSample, TabBarTooltip,
    };
    use crate::gui::frame_damage::compose_with_chrome_damage;
    use crate::gui::live_window::Live;
    use crate::gui::panes::PaneId;
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::view_state::ViewState;
    use crate::gui::window::PerWindowState;
    use freminal_common::config::{Config, TabTitlePolicy};
    use freminal_windowing::{FrameDamage, WindowId};

    /// Everything one frame decides, from the state `win` is in.
    struct Frame {
        overlay_open: bool,
        menu_dropdown: MenuDropdown,
        tab_bar_popup: TabBarPopup,
        tab_bar_tooltip: TabBarTooltip,
        tab_bar_drag: TabBarDragState,
        recording_dot: RecordingDot,
        layout: Vec<(PaneId, egui::Rect)>,
    }

    fn rect(min: (f32, f32), max: (f32, f32)) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(min.0, min.1), egui::pos2(max.0, max.1))
    }

    fn window() -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let win = gui
            .windows
            .remove(&WindowId::for_test(1))
            .expect("window 1 exists");
        (gui, win)
    }

    fn view_state(win: &mut PerWindowState) -> &mut ViewState {
        let id = win.tabs.active_tab().active_pane;
        &mut win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(id)
            .expect("the active pane exists")
            .view_state
    }

    /// One frame's final damage, staged exactly as `update()` stages it, with
    /// the snapshot made next frame's baseline.
    fn composed(gui: &FreminalGui, win: &mut PerWindowState, frame: &Frame) -> FrameDamage {
        composed_in(&egui::Context::default(), gui, win, frame)
    }

    /// [`composed`] in `ctx`, so the pointer's history carries from frame to
    /// frame.
    fn composed_in(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        frame: &Frame,
    ) -> FrameDamage {
        let active = win.tabs.active_tab().active_pane;
        let (decided, observed) = stage_frame_damage(
            win,
            ctx,
            &frame.layout,
            active,
            &FrameDamageInputs {
                ui_overlay_open: frame.overlay_open,
                active_pane_changed: false,
                border_drag_active: false,
            },
            &gui.toasts,
        );
        win.pointer_chrome = observed.pointer_chrome;
        let look = refresh_program_status(&mut win.tabs);
        let (snapshot, signals) = stage_chrome_signals(
            win,
            TabBarSample::sample(
                &win.tabs,
                TabTitlePolicy::Prefix,
                ": ",
                chrome_damage::PasswordIndicator::Enabled,
                &look,
            ),
            ChromeLayoutSample::of(None, rect((0.0, 0.0), (800.0, 600.0)), &frame.layout),
            &frame.layout,
            None,
            &observed.per_pane_damage,
            &ChromeSignalInputs {
                ui_overlay_open: frame.overlay_open,
                chrome_style_changed: false,
                active_pane_changed: false,
                shader_recomposites: observed.shader_recomposites,
                toast_active: observed.toast_active,
                chrome_size_changed: false,
                ppp_changed: false,
                chrome_focus_changed: false,
                chrome_warming_up: false,
                foreground_overlay_open: observed.foreground_overlay_open,
                menu_dropdown: frame.menu_dropdown,
                tab_bar_popup: frame.tab_bar_popup,
                tab_bar_tooltip: frame.tab_bar_tooltip,
                tab_bar_drag: frame.tab_bar_drag,
                pane_popups: observed.pane_popups,
                recording_dot: frame.recording_dot,
            },
        );
        win.prev_chrome_tab_snapshot = snapshot;
        compose_with_chrome_damage(
            decided,
            chrome_damage::decide_chrome_damage(&signals, false, false),
        )
    }

    fn quiet_frame_for(pane: PaneId) -> Frame {
        Frame {
            overlay_open: false,
            menu_dropdown: MenuDropdown::Closed,
            tab_bar_popup: TabBarPopup::Closed,
            tab_bar_tooltip: TabBarTooltip::Idle,
            tab_bar_drag: TabBarDragState::Idle,
            recording_dot: RecordingDot::Hidden,
            layout: vec![(pane, rect((0.0, 0.0), (800.0, 600.0)))],
        }
    }

    fn quiet_frame(win: &PerWindowState) -> Frame {
        quiet_frame_for(win.tabs.active_tab().active_pane)
    }

    /// A window that has drawn one frame and is now idle: the next frame with
    /// nothing happening presents nothing. Every test below starts here, which
    /// also proves the harness itself adds no signal of its own.
    fn settled() -> (FreminalGui, PerWindowState) {
        let (gui, mut win) = window();
        let frame = quiet_frame(&win);
        composed(&gui, &mut win, &frame);
        assert!(
            matches!(composed(&gui, &mut win, &frame), FrameDamage::None),
            "precondition: an idle window presents nothing"
        );
        (gui, win)
    }

    /// A split window that is drawn and idle, with the pointer in the first
    /// pane of the frame's layout.
    fn idle_split() -> (Live, Frame) {
        let mut live = Live::split();
        // The clock stands still, or the cursor's blink is damage of its own.
        live.frame_seconds = 0.0;
        live.settle();
        let layout: Vec<(PaneId, egui::Rect)> = live
            .win
            .tabs
            .active_tab()
            .pane_tree
            .iter_panes()
            .expect("the tab has panes")
            .into_iter()
            .map(|pane| {
                let inputs = &pane.render_cache.pointer_report_inputs;
                (pane.id, inputs.terminal_rect)
            })
            .collect();
        let frame = Frame {
            layout,
            ..quiet_frame(&live.win)
        };
        live.frame(vec![egui::Event::PointerMoved(frame.layout[0].1.center())]);
        for _ in 0..3 {
            live.settle();
            composed_in(&live.ctx, &live.gui, &mut live.win, &frame);
        }
        (live, frame)
    }

    /// A file held over an idle pane puts a prompt on it, and taking the file
    /// away takes it off. Each of those frames presents that pane and no more
    /// of the window; the frames between present nothing.
    #[test]
    fn a_file_held_over_a_pane_presents_that_pane_once_when_it_comes_and_when_it_goes() {
        use conv2::ValueFrom as _;

        let (mut live, frame) = idle_split();
        let mut next = |held: &[egui::HoveredFile]| {
            live.held_files = held.to_vec();
            live.frame(Vec::new());
            composed_in(&live.ctx, &live.gui, &mut live.win, &frame)
        };
        assert_nothing_presented(&next(&[]), "before the file");

        let held = [egui::HoveredFile::default()];
        let came = next(&held);
        assert_nothing_presented(&next(&held), "while the file is held still");
        let gone = next(&[]);
        assert_nothing_presented(&next(&[]), "after the file");

        // Damage is in pixels, and counts its y from the window's bottom edge.
        let scale = live.ctx.pixels_per_point();
        let over = frame.layout[0].1 * scale;
        let height = live.ctx.content_rect().height() * scale;
        let pane =
            egui::Rect::from_min_size(egui::pos2(over.left(), height - over.bottom()), over.size());
        for (what, damage) in [("came", came), ("went", gone)] {
            let FrameDamage::Partial(rects) = &damage else {
                panic!("the file {what}: expected only the pane, got {damage:?}");
            };
            let [rect] = rects.as_slice() else {
                panic!("the file {what}: expected one rectangle, got {rects:?}");
            };
            let got = [rect.x, rect.y, rect.width, rect.height]
                .map(|side| f32::value_from(side).expect("a small number"));
            let got =
                egui::Rect::from_min_size(egui::pos2(got[0], got[1]), egui::vec2(got[2], got[3]));
            // Never less than the pane. Rounding outward and a pixel of
            // padding make it a little more.
            assert!(
                got.contains_rect(pane) && pane.expand(2.0).contains_rect(got),
                "the file {what}: {got:?}, expected {pane:?}"
            );
        }
    }

    fn assert_presents(damage: &FrameDamage, what: &str) {
        assert!(
            matches!(damage, FrameDamage::Full | FrameDamage::Partial(_)),
            "{what}: expected a present, got {damage:?}"
        );
    }

    fn assert_nothing_presented(damage: &FrameDamage, what: &str) {
        assert!(
            matches!(damage, FrameDamage::None),
            "{what}: expected no damage, got {damage:?}"
        );
    }

    // ── the pointer leaving the chrome ───────────────────────────────────

    /// One pointer frame at `time` seconds in `ctx`: the events, and nothing
    /// else.
    fn pointer_frame(ctx: &egui::Context, time: f64, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            time: Some(time),
            events,
            ..Default::default()
        };
        ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
    }

    /// A settled window whose tab bar is the top 30 points, and a context that
    /// has seen the pointer rest on it for two seconds with `tooltip` showing.
    fn window_with_pointer_on_the_bar(
        tooltip: TabBarTooltip,
    ) -> (FreminalGui, PerWindowState, egui::Context) {
        let (gui, mut win) = settled();
        win.published
            .publish_chrome_head_rects(vec![rect((0.0, 0.0), (800.0, 30.0))]);
        let ctx = egui::Context::default();
        let mut frame = quiet_frame(&win);
        frame.tab_bar_tooltip = tooltip;
        for step in 0..6_u8 {
            let at = egui::pos2(10.0f32.mul_add(f32::from(step), 60.0), 15.0);
            pointer_frame(
                &ctx,
                f64::from(step) * 0.016,
                vec![egui::Event::PointerMoved(at)],
            );
            composed_in(&ctx, &gui, &mut win, &frame);
        }
        pointer_frame(
            &ctx,
            0.1,
            vec![egui::Event::PointerMoved(egui::pos2(120.0, 15.0))],
        );
        assert_presents(
            &composed_in(&ctx, &gui, &mut win, &frame),
            "the pointer arrives on the bar",
        );
        // The pointer rests there for a while: no more hover to draw.
        for step in 1..=20_u8 {
            pointer_frame(&ctx, f64::from(step) * 0.1, Vec::new());
            composed_in(&ctx, &gui, &mut win, &frame);
        }
        (gui, win, ctx)
    }

    /// Take the pointer down through the bar's edge at 30 points, as a quick
    /// drag of the mouse would, and return the damage of the first frame with
    /// the pointer outside the chrome. The bar is drawn without a tooltip.
    fn leave_for_the_terminal(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
    ) -> FrameDamage {
        let frame = quiet_frame(win);
        let mut last = FrameDamage::None;
        for (step, y) in [20.0_f32, 26.0, 34.0].into_iter().enumerate() {
            let time = f64::from(u8::try_from(step).unwrap_or(0)).mul_add(0.016, 2.1);
            pointer_frame(
                ctx,
                time,
                vec![egui::Event::PointerMoved(egui::pos2(120.0, y))],
            );
            last = composed_in(ctx, gui, win, &frame);
        }
        assert!(ctx.input(|i| i.pointer.is_moving()), "setup: it is a move");
        last
    }

    #[test]
    fn the_frame_the_pointer_leaves_the_bar_for_the_terminal_presents() {
        let (gui, mut win, ctx) = window_with_pointer_on_the_bar(TabBarTooltip::Idle);
        let left = leave_for_the_terminal(&ctx, &gui, &mut win);
        assert_presents(&left, "the frame that takes the hover the bar drew away");
        let frame = quiet_frame(&win);
        pointer_frame(&ctx, 2.2, Vec::new());
        assert_nothing_presented(
            &composed_in(&ctx, &gui, &mut win, &frame),
            "the idle frame after the pointer left",
        );
    }

    #[test]
    fn the_frame_the_pointer_leaves_a_bar_whose_tooltip_was_up_for_the_terminal_presents() {
        let (gui, mut win, ctx) = window_with_pointer_on_the_bar(TabBarTooltip::MayShow);
        let left = leave_for_the_terminal(&ctx, &gui, &mut win);
        assert_presents(&left, "the frame that takes the hover and tooltip away");
    }

    /// Whether a frame's damage staging asked `ctx` for another frame.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Repaint {
        Asked,
        NotAsked,
    }

    /// The source line of the request [`request_settle_frame`] makes,
    /// learned by making it in a context of its own.
    fn settle_request_line() -> u32 {
        let probe = egui::Context::default();
        probe
            .run_ui(egui::RawInput::default(), |ui| {
                super::request_settle_frame(ui.ctx());
            })
            .drop_without_applying_deltas();
        probe
            .run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
        probe
            .repaint_causes()
            .iter()
            .find(|cause| cause.file.ends_with("app_impl.rs"))
            .map(|cause| cause.line)
            .expect("the request is reported with its call site")
    }

    /// Whether the damage staging of the frame before the last pass asked
    /// for the frame that presents the cleared chrome: egui reports the
    /// causes of a pass once the next one has begun, and egui's own requests
    /// (for input) come from other files.
    fn staging_asked_for_a_repaint(ctx: &egui::Context) -> Repaint {
        let line = settle_request_line();
        if ctx
            .repaint_causes()
            .iter()
            .any(|cause| cause.file.ends_with("app_impl.rs") && cause.line == line)
        {
            Repaint::Asked
        } else {
            Repaint::NotAsked
        }
    }

    /// The pointer goes out of the window from a bar it rested on, with and
    /// without a tooltip up. egui clears the hover of a pointer that has gone
    /// one frame late, so the frame that sees it go may still draw the hover:
    /// that frame presents, asks for another frame, and that frame presents
    /// the cleared bar with no further input; the frame after presents
    /// nothing.
    #[test]
    fn the_pointer_leaving_the_window_from_the_bar_presents_twice_and_asks_for_the_second() {
        for tooltip in [TabBarTooltip::Idle, TabBarTooltip::MayShow] {
            let (gui, mut win, ctx) = window_with_pointer_on_the_bar(tooltip);
            let frame = quiet_frame(&win);
            pointer_frame(&ctx, 2.1, vec![egui::Event::PointerGone]);
            assert_presents(
                &composed_in(&ctx, &gui, &mut win, &frame),
                "the frame that sees the pointer go",
            );
            pointer_frame(&ctx, 2.116, Vec::new());
            assert_eq!(
                staging_asked_for_a_repaint(&ctx),
                Repaint::Asked,
                "{tooltip:?}: it asks for the frame that clears the hover"
            );
            assert_presents(
                &composed_in(&ctx, &gui, &mut win, &frame),
                "the frame after, which draws the cleared bar",
            );
            pointer_frame(&ctx, 2.132, Vec::new());
            assert_eq!(
                staging_asked_for_a_repaint(&ctx),
                Repaint::NotAsked,
                "{tooltip:?}: and asks for no more"
            );
            assert_nothing_presented(
                &composed_in(&ctx, &gui, &mut win, &frame),
                "the frame after that",
            );
        }
    }

    /// A pointer that moves down to the terminal clears the hover on the
    /// frame it moves, so that frame presents and no more is asked for.
    #[test]
    fn the_pointer_leaving_the_bar_for_the_terminal_asks_for_no_more_frames() {
        let (gui, mut win, ctx) = window_with_pointer_on_the_bar(TabBarTooltip::Idle);
        let left = leave_for_the_terminal(&ctx, &gui, &mut win);
        assert_presents(&left, "the leave");
        pointer_frame(&ctx, 2.2, Vec::new());
        assert_eq!(staging_asked_for_a_repaint(&ctx), Repaint::NotAsked);
    }

    #[test]
    fn a_pointer_moving_over_the_terminal_presents_nothing() {
        let (gui, mut win) = settled();
        win.published
            .publish_chrome_head_rects(vec![rect((0.0, 0.0), (800.0, 30.0))]);
        let ctx = egui::Context::default();
        let frame = quiet_frame(&win);
        for step in 0..12_u8 {
            let at = egui::pos2(20.0f32.mul_add(f32::from(step), 100.0), 300.0);
            pointer_frame(
                &ctx,
                f64::from(step) * 0.016,
                vec![egui::Event::PointerMoved(at)],
            );
            assert_nothing_presented(
                &composed_in(&ctx, &gui, &mut win, &frame),
                "motion over the terminal",
            );
        }
    }

    // ── a popup closing ──────────────────────────────────────────────────

    #[test]
    fn the_frame_that_closes_the_context_menu_presents() {
        let (gui, mut win) = settled();

        view_state(&mut win).context_menu_pos = Some(egui::pos2(100.0, 100.0));
        let frame = quiet_frame(&win);
        assert_presents(&composed(&gui, &mut win, &frame), "menu open");

        // `render_context_menu` draws the menu, sees the click elsewhere and
        // clears the position in the same pass; the level read afterwards is
        // already false.
        view_state(&mut win).context_menu_pos = None;
        assert_presents(
            &composed(&gui, &mut win, &frame),
            "the frame that closes the context menu",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &frame),
            "the idle frame after the context menu closed",
        );
    }

    #[test]
    fn the_frame_that_closes_the_command_history_presents() {
        let (gui, mut win) = settled();

        view_state(&mut win).command_history.is_open = true;
        let frame = quiet_frame(&win);
        assert_presents(&composed(&gui, &mut win, &frame), "palette open");

        view_state(&mut win).command_history.close();
        assert_presents(
            &composed(&gui, &mut win, &frame),
            "the frame that closes the command history palette",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &frame),
            "the idle frame after the palette closed",
        );
    }

    // The labels and footer are painted by the egui painter, and no pane's
    // own damage covers them.
    #[test]
    fn the_frame_that_closes_hints_mode_presents() {
        let (gui, mut win) = settled();

        view_state(&mut win).hints.open();
        let frame = quiet_frame(&win);
        assert_presents(&composed(&gui, &mut win, &frame), "hints open");

        view_state(&mut win).hints.close();
        assert_presents(
            &composed(&gui, &mut win, &frame),
            "the frame that closes hints mode",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &frame),
            "the idle frame after hints mode closed",
        );
    }

    /// A menu-bar dropdown reaches the decision as the level `ui_overlay_open`,
    /// which is false by the time the frame that closes it is staged.
    #[test]
    fn the_frame_that_closes_a_menu_dropdown_presents() {
        let (gui, mut win) = settled();

        let mut open = quiet_frame(&win);
        open.overlay_open = true;
        open.menu_dropdown = MenuDropdown::Open;
        assert_presents(&composed(&gui, &mut win, &open), "dropdown open");

        let closed = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &closed),
            "the frame that closes a menu dropdown",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &closed),
            "the idle frame after the dropdown closed",
        );
    }

    /// A popup opened from the tab bar reaches the decision as the level
    /// `ui_overlay_open`, which is false by the time the frame that closes it
    /// is staged; the closing frame is found through the popup set.
    #[test]
    fn the_frame_that_closes_a_tab_bar_popup_presents() {
        let (gui, mut win) = settled();

        let mut open = quiet_frame(&win);
        open.overlay_open = true;
        open.tab_bar_popup = TabBarPopup::Open;
        assert_presents(&composed(&gui, &mut win, &open), "tab bar popup open");

        let closed = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &closed),
            "the frame that closes a tab bar popup",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &closed),
            "the idle frame after the tab bar popup closed",
        );
    }

    /// A tab-bar tooltip may be up from the moment the pointer rests on a
    /// label, with nothing else changing: every frame it may show presents in
    /// full, like the pane URL tooltip. The frame on which the hover ends has no
    /// level left to read, and presents through the popup set; the frame after
    /// that is idle again. A tooltip takes no input, so unlike a popup it does
    /// not raise the overlay level.
    #[test]
    fn a_tab_bar_tooltip_presents_while_it_may_show_and_on_the_frame_it_ends() {
        let (gui, mut win) = settled();

        let mut hover = quiet_frame(&win);
        hover.tab_bar_tooltip = TabBarTooltip::MayShow;
        assert!(!hover.overlay_open, "a tooltip is not a modal overlay");
        assert_presents(&composed(&gui, &mut win, &hover), "the hover starts");
        assert_presents(
            &composed(&gui, &mut win, &hover),
            "a later frame of the same hover",
        );

        let away = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &away),
            "the frame on which the hover ends",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &away),
            "the idle frame after the hover ended",
        );
    }

    /// The frames of a tab drag as the tab bar reports them. `show_tab_bar`
    /// reports `Dragging` on every frame that drew the drag, the frame of the
    /// drop included, because that frame still draws the floating tab; the
    /// frame after it draws the tabs in their slots and reports `Idle`. The
    /// drag raises `ui_overlay_open` while it is reported.
    fn drag_frame(win: &PerWindowState) -> Frame {
        let mut frame = quiet_frame(win);
        frame.overlay_open = true;
        frame.tab_bar_drag = TabBarDragState::Dragging;
        frame
    }

    /// A dragged tab moves under a pointer that may be anywhere, and the pointer
    /// may rest or leave the bar mid-drag, so no pointer-motion signal is to be
    /// relied on: every frame of the drag presents in full, as an overlay
    /// does (it also keeps the terminal from reading the release and the
    /// Escape the drag uses).
    ///
    /// A drop that reorders nothing changes no tab, so the frame after the
    /// release has no other reason to present, and it is the one that takes
    /// the floating tab off the screen. It presents through the popup set,
    /// which saw `Dragging` on the release frame and sees `Idle` on this one.
    /// The frame after that is idle again.
    #[test]
    fn a_dropped_tab_presents_every_drag_frame_and_the_frame_that_follows_the_release() {
        let (gui, mut win) = settled();

        let drag = drag_frame(&win);
        assert_presents(&composed(&gui, &mut win, &drag), "the pickup frame");
        for step in 0..3 {
            assert_presents(
                &composed(&gui, &mut win, &drag),
                &format!("frame {step} of a drag with the pointer still"),
            );
        }
        // The release frame: the bar still reports the drag.
        assert_presents(&composed(&gui, &mut win, &drag), "the release frame");

        let settled_tabs = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &settled_tabs),
            "the frame after the release, which draws the tabs in their slots",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &settled_tabs),
            "the idle frame after the drop",
        );
    }

    /// A cancelled drag draws the tabs in their slots on the frame of the
    /// cancel, but the button is still down, so the bar goes on reporting the
    /// drag (the overlay level holds, and the terminal stays out of the rest of
    /// the press). Those frames present as overlay frames; the frame on which
    /// the button comes up reports `Idle`, and presents through the popup set.
    #[test]
    fn a_cancelled_tab_drag_presents_while_its_press_is_held_and_when_it_ends() {
        let (gui, mut win) = settled();

        let drag = drag_frame(&win);
        assert_presents(&composed(&gui, &mut win, &drag), "the pickup frame");
        assert_presents(&composed(&gui, &mut win, &drag), "a drag frame");
        // The Escape frame, and the frames of the press that follow.
        for step in 0..3 {
            assert_presents(
                &composed(&gui, &mut win, &drag),
                &format!("frame {step} of the held press after the cancel"),
            );
        }

        let released = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &released),
            "the frame on which the button comes up",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &released),
            "the idle frame after the press ended",
        );
    }

    #[test]
    fn the_frame_that_closes_the_tab_rename_editor_presents() {
        let (gui, mut win) = settled();

        win.renaming_tab = Some(win.tabs.active_tab().id);
        let mut open = quiet_frame(&win);
        open.overlay_open = true;
        assert_presents(&composed(&gui, &mut win, &open), "rename editor open");

        win.renaming_tab = None;
        let closed = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &closed),
            "the frame that closes the tab rename editor",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &closed),
            "the idle frame after the rename editor closed",
        );
    }

    // ── something moving, clearing or appearing ──────────────────────────

    /// A keyboard pane resize moves the divider with no pointer motion, no
    /// drag, and no change of pane ids, zoom, window size or chrome layout.
    #[test]
    fn a_pane_divider_that_moved_presents() {
        let (gui, mut win) = settled();
        let active = win.tabs.active_tab().active_pane;
        let at = |split: f32| Frame {
            layout: vec![(active, rect((0.0, 0.0), (split, 600.0)))],
            ..quiet_frame_for(active)
        };

        assert_presents(
            &composed(&gui, &mut win, &at(300.0)),
            "divider moved from 800 to 300",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &at(300.0)),
            "the idle frame after the divider moved",
        );
    }

    /// The last frame of a focused bell flash is the one on which
    /// `paint_bell_flash` finds the fade elapsed and clears `bell_since`
    /// without painting; the damage input is read from `bell_since` after
    /// that, so the level reports no bell. The frame before it painted a
    /// faint tint that nothing else repaints.
    #[test]
    fn the_frame_that_clears_the_bell_flash_presents() {
        let (gui, mut win) = settled();

        view_state(&mut win).bell_since = Some(std::time::Instant::now());
        let frame = quiet_frame(&win);
        assert_presents(&composed(&gui, &mut win, &frame), "bell fading");

        view_state(&mut win).bell_since = None;
        assert_presents(
            &composed(&gui, &mut win, &frame),
            "the frame that clears the bell flash",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &frame),
            "the idle frame after the bell flash cleared",
        );
    }

    /// Recording toggled by the keyboard with the recording toast disabled
    /// leaves the menu bar as the only thing that changes.
    #[test]
    fn a_recording_toggle_presents_the_menu_bar_dot() {
        let (gui, mut win) = settled();

        let mut recording = quiet_frame(&win);
        recording.recording_dot = RecordingDot::Shown;
        assert_presents(
            &composed(&gui, &mut win, &recording),
            "the frame that first draws the recording dot",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &recording),
            "the idle frame while recording",
        );

        let stopped = quiet_frame(&win);
        assert_presents(
            &composed(&gui, &mut win, &stopped),
            "the frame that stops drawing the recording dot",
        );
        assert_nothing_presented(
            &composed(&gui, &mut win, &stopped),
            "the idle frame after recording stopped",
        );
    }
}

#[cfg(test)]
mod pane_title_bar_damage_tests {
    //! What one frame decides when a pane's title bar, the tab bar's
    //! visibility or the password lock changes, staged through the calls
    //! `update()` makes, in its order: the chrome snapshot begins, the
    //! window-command drain's writes land, the title bars are refreshed, the
    //! frame damage is staged, then the chrome, and the two are composed.
    //!
    //! Of the inputs `update()` derives in its own body, a display-scale change
    //! comes from the terminal widget's font metrics, as there, and a broadcast
    //! toggle from the chrome snapshot's own comparison. The active-pane and
    //! window-focus changes are compared here the way `update()` compares them,
    //! because that code is not callable on its own.

    use std::sync::atomic::Ordering;
    use std::time::Instant;

    use super::{ChromeSignalInputs, FrameDamageInputs, stage_chrome_frame, stage_frame_damage};
    use crate::gui::FreminalGui;
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::chrome_damage::{self, ChromeSignals, PasswordIndicator, TabBarSample};
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::fonts::ChromeFonts;
    use crate::gui::frame_damage::compose_with_chrome_damage;
    use crate::gui::frame_drain::WindowFocus;
    use crate::gui::geometry_interop;
    use crate::gui::pane_grid::{self, PaneGridMetrics};
    use crate::gui::panes::{Pane, PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::renderer::PaneFrameDamage;
    use crate::gui::terminal::cursor_appearance::EchoState;
    use crate::gui::test_support::{RecordingSink, feed_window_commands, gui_with_windows};
    use crate::gui::viewport_effects::ViewportFacts;
    use crate::gui::window::PerWindowState;
    use freminal_common::buffer_states::window_manipulation::WindowManipulation;
    use freminal_common::config::{Config, PaneTitleBar, TabTitlePolicy};
    use freminal_notify::PlainSink;
    use freminal_terminal_emulator::io::WindowCommand;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{DamageRect, FrameDamage, WindowId};

    /// What the frame's follow-up check, made after the drain, decided.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Check {
        Quiet,
        FollowUp,
    }

    struct Staged {
        damage: FrameDamage,
        signals: ChromeSignals,
        check: Check,
    }

    /// How many tabs a window has; with one, its tab bar is not drawn.
    #[derive(Debug, Clone, Copy)]
    enum Tabs {
        One,
        Two,
    }

    /// A window whose first tab is split side by side, the left pane active,
    /// in an 800x600 screen with the panes below y = 30.
    struct Rig {
        gui: FreminalGui,
        ctx: egui::Context,
        scale: f32,
        left: PaneId,
        right: PaneId,
        tab_bar: TabBarDraw,
        /// The `[tabs] pane_title_bar` setting a frame draws by.
        title_bars: PaneTitleBar,
        /// Whether the window is given the input focus.
        window_focus: WindowFocus,
    }

    /// Whether a rig's frame draws the tab bar, where `update()` does.
    #[derive(Clone, Copy)]
    enum TabBarDraw {
        Drawn,
        Skipped,
    }

    /// What [`Rig::derive_inputs`] found for one frame.
    struct Derived {
        ppp_changed: bool,
        chrome_focus_changed: bool,
        active: PaneId,
        active_pane_changed: bool,
    }

    const WINDOW: u64 = 1;

    const CHROME_FACE: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Bold.ttf");

    fn window_id() -> WindowId {
        WindowId::for_test(WINDOW)
    }

    impl Rig {
        fn new(config: &Config, tabs: Tabs, scale: f32) -> Self {
            let count = match tabs {
                Tabs::One => 1,
                Tabs::Two => 2,
            };
            let (mut gui, _panes) = gui_with_windows(config, &[count]);
            let win = gui.windows.get_mut(&window_id()).expect("the window");
            win.tabs.switch_to(0).expect("the first tab");
            let left = win.tabs.active_tab().active_pane;
            let right = PaneIdGenerator::new(100).next_id();
            win.tabs
                .active_tab_mut()
                .pane_tree
                .split_with_id(left, SplitDirection::Horizontal, detached_pane(right).0)
                .expect("the split succeeds");
            let mut rig = Self {
                gui,
                ctx: egui::Context::default(),
                scale,
                left,
                right,
                tab_bar: TabBarDraw::Skipped,
                title_bars: PaneTitleBar::Split,
                window_focus: WindowFocus::Focused,
            };
            rig.frame();
            rig.frame();
            let idle = rig.frame();
            assert!(
                matches!(idle.damage, FrameDamage::None),
                "setup: an idle window presents nothing, got {:?}",
                idle.damage
            );
            rig
        }

        fn win(&mut self) -> &mut PerWindowState {
            self.gui.windows.get_mut(&window_id()).expect("the window")
        }

        fn pane(&mut self, id: PaneId) -> &mut Pane {
            self.win()
                .tabs
                .active_tab_mut()
                .pane_tree
                .find_mut(id)
                .expect("the pane")
        }

        fn set_echo_off(&mut self, echo_off: bool) {
            let left = self.left;
            self.pane(left).echo_off.store(echo_off, Ordering::Relaxed);
        }

        fn set_title(&mut self, id: PaneId, title: &str) {
            title.clone_into(&mut self.pane(id).title);
        }

        fn frame(&mut self) -> Staged {
            self.frame_draining(|_| {})
        }

        /// One frame, with `drain` applied where the window-command drain
        /// writes: after the chrome snapshot began.
        fn frame_draining(&mut self, drain: impl FnOnce(&mut PerWindowState)) -> Staged {
            self.frame_with(|_| {}, drain)
        }

        /// One frame, with `between` applied after the menu bar drew and before
        /// the chrome snapshot begins.
        fn frame_after_menu_bar(&mut self, between: impl FnOnce(&PerWindowState)) -> Staged {
            self.frame_with(between, |_| {})
        }

        /// Draw the tab bar where `update()` does, if this rig draws one.
        fn draw_tab_bar(
            &self,
            win: &mut PerWindowState,
            look: &crate::gui::program_status_watch::ProgramStatusLook,
            sampled: chrome_damage::ChromeSnapshotStart,
        ) {
            if matches!(self.tab_bar, TabBarDraw::Skipped) {
                return;
            }
            self.ctx
                .run_ui(egui::RawInput::default(), |ui| {
                    egui::Panel::top("tab_bar").show(ui, |ui| {
                        self.gui.show_tab_bar(win, ui, look, sampled);
                    });
                })
                .drop_without_applying_deltas();
        }

        /// Derive the inputs `update()` derives in its own body, and remember
        /// what the next frame compares them with.
        fn derive_inputs(&self, win: &mut PerWindowState) -> Derived {
            let ppp_changed = win
                .sync_tab_font(self.gui.config.font.size, self.ctx.pixels_per_point())
                .ppp_changed;
            let focused = self.ctx.input(|i| i.focused);
            let chrome_focus_changed = focused != win.prev_window_focused;
            win.prev_window_focused = focused;
            let active = win.tabs.active_tab().active_pane;
            let active_pane_key = (win.tabs.active_tab().id, active);
            let active_pane_changed = win.previous_active_pane_key != Some(active_pane_key);
            win.previous_active_pane_key = Some(active_pane_key);
            Derived {
                ppp_changed,
                chrome_focus_changed,
                active,
                active_pane_changed,
            }
        }

        fn frame_with(
            &mut self,
            between: impl FnOnce(&PerWindowState),
            drain: impl FnOnce(&mut PerWindowState),
        ) -> Staged {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                focused: self.window_focus == WindowFocus::Focused,
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(self.scale);
            self.ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

            let mut win = self.gui.windows.remove(&window_id()).expect("the window");
            let restyle = self.gui.style_window_chrome(&self.ctx, &mut win).restyle;
            let indicator =
                PasswordIndicator::from_config(self.gui.config.security.password_indicator);
            let look = refresh_program_status(&mut win.tabs);
            let visibility = self.gui.tab_bar_visibility(&win);
            // What the menu bar draws, read as `update()` reads it.
            let menu_bar_lock = TabBarSample::lock_of(win.tabs.active_tab(), indicator);
            between(&win);
            let start = win.begin_chrome_snapshot(
                TabTitlePolicy::Prefix,
                ": ",
                indicator,
                &look,
                visibility,
                menu_bar_lock,
            );
            self.draw_tab_bar(&mut win, &look, start);
            drain(&mut win);
            let check = if win.chrome_tab_bar_sample(start).still_shows(
                &win.tabs,
                TabTitlePolicy::Prefix,
                ": ",
                indicator,
                &look,
            ) {
                Check::Quiet
            } else {
                Check::FollowUp
            };

            let central = egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(800.0, 600.0));
            let Derived {
                ppp_changed,
                chrome_focus_changed,
                active,
                active_pane_changed,
            } = self.derive_inputs(&mut win);
            let layout = refresh_bars(&mut win, central, self.title_bars);
            let (decided, observed) = stage_frame_damage(
                &win,
                &self.ctx,
                &layout,
                active,
                &FrameDamageInputs {
                    ui_overlay_open: false,
                    active_pane_changed,
                    border_drag_active: false,
                },
                &self.gui.toasts,
            );
            win.pointer_chrome = observed.pointer_chrome;
            let zoomed = win.tabs.active_tab().zoomed_pane;
            let signals = stage_chrome_frame(
                &mut win,
                start,
                &layout,
                central,
                zoomed,
                &observed.per_pane_damage,
                &ChromeSignalInputs {
                    ui_overlay_open: false,
                    chrome_style_changed: restyle == super::ChromeRestyle::Restyled,
                    active_pane_changed,
                    shader_recomposites: observed.shader_recomposites,
                    toast_active: observed.toast_active,
                    chrome_size_changed: false,
                    ppp_changed,
                    chrome_focus_changed,
                    chrome_warming_up: false,
                    foreground_overlay_open: observed.foreground_overlay_open,
                    menu_dropdown: chrome_damage::MenuDropdown::Closed,
                    tab_bar_popup: chrome_damage::TabBarPopup::Closed,
                    tab_bar_tooltip: chrome_damage::TabBarTooltip::Idle,
                    tab_bar_drag: chrome_damage::TabBarDragState::Idle,
                    pane_popups: observed.pane_popups,
                    recording_dot: chrome_damage::RecordingDot::Hidden,
                },
            );
            self.gui.windows.insert(window_id(), win);
            Staged {
                damage: compose_with_chrome_damage(
                    decided,
                    chrome_damage::decide_chrome_damage(&signals, false, false),
                ),
                signals,
                check,
            }
        }
    }

    /// Lay the active tab of `win` out in `central` and record its title
    /// bars.
    fn refresh_bars(
        win: &mut PerWindowState,
        central: egui::Rect,
        title_bars: PaneTitleBar,
    ) -> Vec<(PaneId, egui::Rect)> {
        let central_rect = geometry_interop::rect_from_egui(central);
        let tab_layout = pane_grid::tab_pane_layout(win.tabs.active_tab(), central_rect);
        let layout: Vec<(PaneId, egui::Rect)> = tab_layout
            .panes
            .iter()
            .map(|(id, r)| (*id, geometry_interop::rect_to_egui(*r)))
            .collect();
        win.pane_title_bars.refresh(
            win.tabs.active_tab(),
            &layout,
            central_rect,
            tab_layout.borders,
            &PaneGridMetrics {
                logical_char_w: 10.0,
                logical_char_h: 20.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: title_bars,
            },
        );
        layout
    }

    fn assert_none(staged: &Staged, what: &str) {
        assert!(
            matches!(staged.damage, FrameDamage::None),
            "{what}: {:?}",
            staged.damage
        );
    }

    fn assert_full(staged: &Staged, what: &str) {
        assert!(
            matches!(staged.damage, FrameDamage::Full),
            "{what}: {:?}",
            staged.damage
        );
    }

    fn assert_only(staged: &Staged, expected: DamageRect, what: &str) {
        match &staged.damage {
            FrameDamage::Partial(rects) => assert_eq!(rects, &[expected], "{what}"),
            other => panic!("{what}: expected {expected:?} alone, got {other:?}"),
        }
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> DamageRect {
        DamageRect {
            x,
            y,
            width,
            height,
        }
    }

    /// The display scales the damage is checked at, with the two bars' damage
    /// in pixels.
    ///
    /// In points the panes meet at 400 and the right one gives half a point to
    /// the 1 point border, so the bars are 0..399.5 and 400.5..800, both 30..50.
    /// Each edge is scaled, rounded outward, padded by one pixel, clamped on the
    /// left to 0, and flipped in a framebuffer 600 points high.
    ///
    /// At scale 1 the left one is 0..401 by 29..51 and the right one 399..801,
    /// both 600 - 51 = 549 from the bottom. At scale 1.25 the framebuffer is 750
    /// high, 30..50 is 37.5..62.5 and so 36..64, 686 from the bottom; 399.5 is
    /// 499.375 and so 501, 400.5 is 500.625 and so 499, and 800 is 1000 and so
    /// 1001.
    fn scales() -> [(f32, DamageRect, DamageRect); 2] {
        [
            (1.0, rect(0, 549, 401, 22), rect(399, 549, 402, 22)),
            (1.25, rect(0, 686, 501, 28), rect(499, 686, 502, 28)),
        ]
    }

    #[test]
    fn a_new_title_of_an_inactive_pane_presents_its_bar_alone() {
        for tabs in [Tabs::One, Tabs::Two] {
            for (scale, _, right_bar) in scales() {
                let mut rig = Rig::new(&Config::default(), tabs, scale);
                let right = rig.right;
                rig.set_title(right, "htop");
                let changed = rig.frame();
                assert_only(&changed, right_bar, &format!("{tabs:?} at {scale}"));
                assert_eq!(changed.signals, ChromeSignals::default(), "{tabs:?}");
                assert_eq!(changed.check, Check::Quiet, "{tabs:?}");
                assert_none(&rig.frame(), "the frame after");
            }
        }
    }

    #[test]
    fn a_new_title_of_the_active_pane_presents_its_bar_alone_without_a_tab_bar() {
        for (scale, left_bar, _) in scales() {
            let mut rig = Rig::new(&Config::default(), Tabs::One, scale);
            let left = rig.left;
            let changed = rig.frame_draining(|win| {
                let pane = win.tabs.active_tab_mut().pane_tree.find_mut(left);
                "vim".clone_into(&mut pane.expect("the pane").title);
            });
            assert_only(&changed, left_bar, &format!("at {scale}"));
            assert_eq!(changed.signals, ChromeSignals::default());
            assert_eq!(changed.check, Check::Quiet);
            assert_none(&rig.frame(), "the frame after");
        }
    }

    #[test]
    fn a_new_title_of_the_active_pane_presents_the_window_when_the_tab_bar_shows_it() {
        let mut rig = Rig::new(&Config::default(), Tabs::Two, 1.0);
        let left = rig.left;
        rig.set_title(left, "vim");
        let changed = rig.frame();
        assert!(changed.signals.tab_title_changed);
        assert_full(&changed, "the tab shows the title too");
        assert_none(&rig.frame(), "the frame after");
    }

    #[test]
    fn a_new_folder_of_a_pane_that_shows_its_folder_presents_its_bar() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let right = rig.right;
        rig.set_title(right, "Terminal");
        rig.frame();
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.cwd = Some("/srv/data".to_owned());
        rig.pane(right)
            .arc_swap
            .store(std::sync::Arc::new(snapshot));

        assert_only(&rig.frame(), scales()[0].2, "the folder");
        assert_none(&rig.frame(), "the frame after");
    }

    #[test]
    fn a_bell_or_a_full_pane_still_presents_the_window_with_a_bar_changing() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let (left, right) = (rig.left, rig.right);
        rig.set_title(right, "one");
        rig.pane(left).view_state.bell_since = Some(Instant::now());
        assert_full(&rig.frame(), "a bell");

        rig.pane(left).view_state.bell_since = None;
        rig.frame();
        rig.set_title(right, "two");
        rig.pane(left).render_cache.last_frame_cursor_damage = PaneFrameDamage::Full;
        assert_full(&rig.frame(), "a full pane");
    }

    #[test]
    fn a_tab_bar_appearing_or_going_presents_the_window_once() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let added = PaneIdGenerator::new(200).next_id();
        rig.win().tabs.add_tab(crate::gui::tabs::Tab::new(
            crate::gui::tabs::TabId::offset(7),
            detached_pane(added).0,
        ));
        rig.win().tabs.switch_to(0).expect("the first tab");
        let appeared = rig.frame();
        assert!(appeared.signals.tab_set_changed, "the bar appears");
        assert_full(&appeared, "the bar appears");
        assert_none(&rig.frame(), "the frame after it appeared");

        rig.win().tabs.close_tab(1).expect("the second tab closes");
        let gone = rig.frame();
        assert!(gone.signals.tab_set_changed, "the bar goes");
        assert_full(&gone, "the bar goes");
        assert_none(&rig.frame(), "the frame after it went");
    }

    #[test]
    fn the_menu_bar_lock_of_a_window_without_a_tab_bar_is_presented_each_way() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        for echo_off in [true, false, true] {
            rig.set_echo_off(echo_off);
            let changed = rig.frame();
            assert!(changed.signals.tab_title_changed, "echo off: {echo_off}");
            assert_full(&changed, "the lock changed");
            assert_eq!(changed.check, Check::Quiet);
            assert_none(&rig.frame(), "the frame after");
        }
    }

    /// The panes present only their own content, so a new chrome typeface has
    /// to present the chrome, the title bars with it.
    #[test]
    fn a_new_chrome_font_presents_the_whole_window_once() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let path = dir.path().join("Chosen.ttf");
        std::fs::write(&path, CHROME_FACE).expect("write temp font");

        let mut rig = Rig::new(&Config::default(), Tabs::Two, 1.0);
        let mut fonts = ChromeFonts::without_system_fonts(&rig.ctx, None);
        rig.frame();
        rig.frame();
        assert_none(&rig.frame(), "setup: steady under the default family");

        fonts.update(&rig.ctx, path.to_str());
        let changed = rig.frame();
        assert!(changed.signals.style_changed);
        assert!(!changed.signals.active_pane_changed);
        assert_full(&changed, "the typeface changed");
        assert_none(&rig.frame(), "the frame after");
    }

    /// The tab bar borrows the sample's badges to draw from them. They are the
    /// next frame's record of what was shown.
    #[test]
    fn a_steady_frame_after_the_tab_bar_drew_presents_nothing() {
        let mut rig = Rig::new(&Config::default(), Tabs::Two, 1.0);
        rig.tab_bar = TabBarDraw::Drawn;
        for echo_off in [false, true] {
            rig.set_echo_off(echo_off);
            rig.frame();
            for draw in [TabBarDraw::Drawn, TabBarDraw::Skipped, TabBarDraw::Drawn] {
                rig.tab_bar = draw;
                let steady = rig.frame();
                assert_eq!(steady.check, Check::Quiet, "echo off: {echo_off}");
                assert_none(&steady, &format!("echo off: {echo_off}"));
            }
        }
    }

    #[test]
    fn a_lock_changing_under_a_frame_asks_for_one_more_frame_only() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let left = rig.left;
        let during = rig.frame_draining(|win| {
            let pane = win.tabs.active_tab().pane_tree.find(left);
            pane.expect("the pane")
                .echo_off
                .store(true, Ordering::Relaxed);
        });
        assert_eq!(during.check, Check::FollowUp);

        let second = rig.frame();
        assert_eq!(second.check, Check::Quiet);
        assert_full(&second, "the frame that draws the lock");
        for _ in 0..3 {
            let later = rig.frame();
            assert_eq!(later.check, Check::Quiet);
            assert_none(&later, "a later frame");
        }
    }

    /// Set whether the active pane of `win` is in echo-off mode.
    fn set_active_echo_off(win: &PerWindowState, echo_off: bool) {
        let pane = win.tabs.active_tab().active_pane();
        pane.expect("the active pane")
            .echo_off
            .store(echo_off, Ordering::Relaxed);
    }

    /// The menu bar's lock as the window's last drawn frame recorded it.
    fn recorded_lock(rig: &mut Rig) -> EchoState {
        rig.win().prev_chrome_tab_snapshot.tab_bar.menu_bar_lock
    }

    /// Echo turns from `before` to its opposite after the menu bar drew and
    /// before the damage sample is taken.
    fn a_lock_changes_behind_the_menu_bar(before: EchoState) {
        let after = match before {
            EchoState::Normal => EchoState::EchoOff,
            EchoState::EchoOff => EchoState::Normal,
        };
        for tabs in [Tabs::One, Tabs::Two] {
            let what = format!("{before:?} then {after:?}, {tabs:?}");
            let mut rig = Rig::new(&Config::default(), tabs, 1.0);
            rig.set_echo_off(before == EchoState::EchoOff);
            rig.frame();
            assert_none(&rig.frame(), &what);

            let during = rig.frame_after_menu_bar(|win| {
                set_active_echo_off(win, after == EchoState::EchoOff);
            });
            let recorded = recorded_lock(&mut rig);
            let next = rig.frame();
            assert_full(&next, &format!("{what}: the frame that draws it"));
            assert_eq!(recorded, before, "{what}: what the menu bar drew");
            assert_eq!(during.check, Check::FollowUp, "{what}");
            assert_eq!(next.check, Check::Quiet, "{what}");
            assert_eq!(recorded_lock(&mut rig), after, "{what}");
            let later = rig.frame();
            assert_eq!(later.check, Check::Quiet, "{what}");
            assert_none(&later, &what);
        }
    }

    #[test]
    fn a_lock_that_appears_after_the_menu_bar_drew_is_presented_by_the_next_frame() {
        a_lock_changes_behind_the_menu_bar(EchoState::Normal);
    }

    #[test]
    fn a_lock_that_goes_after_the_menu_bar_drew_is_presented_by_the_next_frame() {
        a_lock_changes_behind_the_menu_bar(EchoState::EchoOff);
    }

    #[test]
    fn a_lock_only_the_menu_bar_saw_is_presented_and_then_removed() {
        for tabs in [Tabs::One, Tabs::Two] {
            let mut rig = Rig::new(&Config::default(), tabs, 1.0);
            rig.set_echo_off(true);
            let during = rig.frame_after_menu_bar(|win| set_active_echo_off(win, false));
            assert_full(&during, &format!("{tabs:?}: the menu bar drew the lock"));
            assert_eq!(during.check, Check::FollowUp, "{tabs:?}");
            let next = rig.frame();
            assert_full(&next, &format!("{tabs:?}: the lock goes"));
            assert_eq!(next.check, Check::Quiet, "{tabs:?}");
            assert_none(&rig.frame(), &format!("{tabs:?}: the frame after"));
        }
    }

    #[test]
    fn a_lock_that_does_not_change_presents_nothing() {
        for tabs in [Tabs::One, Tabs::Two] {
            for echo_off in [false, true] {
                let mut rig = Rig::new(&Config::default(), tabs, 1.0);
                rig.set_echo_off(echo_off);
                rig.frame();
                for _ in 0..3 {
                    let idle = rig.frame();
                    assert_eq!(idle.check, Check::Quiet, "{tabs:?} {echo_off}");
                    assert_none(&idle, &format!("{tabs:?} {echo_off}"));
                }
            }
        }
    }

    #[test]
    fn a_disabled_indicator_ignores_echo_changing_behind_the_menu_bar() {
        let mut config = Config::default();
        config.security.password_indicator = false;
        for tabs in [Tabs::One, Tabs::Two] {
            let mut rig = Rig::new(&config, tabs, 1.0);
            for echo_off in [true, false] {
                let during = rig.frame_after_menu_bar(|win| set_active_echo_off(win, echo_off));
                assert_eq!(during.check, Check::Quiet, "{tabs:?}");
                assert_eq!(during.signals, ChromeSignals::default(), "{tabs:?}");
                assert_none(&during, "no lock is drawn");
                assert_none(&rig.frame(), "the frame after");
            }
        }
    }

    #[test]
    fn a_disabled_password_indicator_reports_no_lock() {
        let mut config = Config::default();
        config.security.password_indicator = false;
        let mut rig = Rig::new(&config, Tabs::One, 1.0);
        rig.set_echo_off(true);
        let changed = rig.frame();
        assert_eq!(changed.signals, ChromeSignals::default());
        assert_eq!(changed.check, Check::Quiet);
        assert_none(&changed, "no lock is drawn");

        // A tab bar that comes and goes makes the hidden bar be sampled again.
        let added = PaneIdGenerator::new(200).next_id();
        rig.win().tabs.add_tab(crate::gui::tabs::Tab::new(
            crate::gui::tabs::TabId::offset(7),
            detached_pane(added).0,
        ));
        rig.win().tabs.switch_to(0).expect("the first tab");
        rig.frame();
        rig.win().tabs.close_tab(1).expect("the second tab closes");
        rig.frame();
        let later = rig.frame();
        assert_eq!(later.check, Check::Quiet, "no frame is asked for");
        assert_eq!(later.signals, ChromeSignals::default());
        assert_none(&later, "a later frame");
    }

    #[test]
    fn a_title_drained_while_no_frame_is_drawn_is_presented_by_the_next_one() {
        for (scale, left_bar, right_bar) in scales() {
            let mut rig = Rig::new(&Config::default(), Tabs::One, scale);
            for (pane, bar) in [(rig.right, right_bar), (rig.left, left_bar)] {
                let feed = feed_window_commands(&mut rig.gui, window_id(), pane);
                feed.send(WindowCommand::Viewport(
                    WindowManipulation::SetTitleBarText("built".to_owned()),
                ));
                rig.win().follow_up = FollowUpFrame::default();
                // The drain runs against the facts of the last frame drawn.
                rig.win().last_viewport_facts = Some(ViewportFacts::unknown());
                let sink = RecordingSink::default();
                rig.gui
                    .run_frameless_pass(window_id(), None, &sink, Instant::now(), |_| {
                        PlainSink::nowhere()
                    });
                assert_eq!(rig.pane(pane).title, "built", "setup: the pass drained it");
                assert_eq!(
                    rig.win().follow_up,
                    FollowUpFrame::default(),
                    "a hidden tab bar asks for no frame"
                );
                assert_only(&rig.frame(), bar, "the next frame");
                assert_none(&rig.frame(), "the frame after");
            }
        }
    }

    /// The bars' coming and going moves every pane's content by a row while
    /// the panes, and the snapshots they show, stay as they were.
    #[test]
    fn bars_appearing_or_going_present_their_whole_panes() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let whole = [rect(0, 0, 401, 571), rect(399, 0, 402, 571)];
        for (setting, what) in [
            (PaneTitleBar::Never, "the bars go"),
            (PaneTitleBar::Split, "the bars appear"),
        ] {
            rig.title_bars = setting;
            let changed = rig.frame();
            assert_eq!(changed.signals, ChromeSignals::default(), "{what}");
            match &changed.damage {
                FrameDamage::Partial(rects) => assert_eq!(rects, &whole, "{what}"),
                other => panic!("{what}: expected the panes, got {other:?}"),
            }
            assert_none(&rig.frame(), "the frame after");
        }
    }

    /// Each of these recolours or redraws the title bars without changing what
    /// any of them says, so the frame has to present the window for another
    /// reason. A rig of one tab, so no tab bar presents it instead.
    #[test]
    fn what_restyles_the_bars_from_outside_presents_the_window_once() {
        let mut rig = Rig::new(&Config::default(), Tabs::One, 1.0);
        let presented = |rig: &mut Rig, what: &str| {
            let changed = rig.frame();
            assert_full(&changed, what);
            assert_eq!(rig.win().pane_title_bars.bars().count(), 2, "{what}");
            assert!(rig.win().pane_title_bars.damaged().is_empty(), "{what}");
            assert_none(&rig.frame(), what);
            changed.signals
        };

        let right = rig.right;
        rig.win().tabs.active_tab_mut().active_pane = right;
        let signals = presented(&mut rig, "the focus moves to the other pane");
        assert!(signals.active_pane_changed);

        for broadcast in [true, false] {
            rig.win().tabs.active_tab_mut().broadcast_input = broadcast;
            let signals = presented(&mut rig, "broadcast is toggled");
            assert!(signals.broadcast_state_changed, "{broadcast}");
        }

        rig.scale = 1.25;
        let signals = presented(&mut rig, "the display scale changes");
        assert!(signals.ppp_changed);

        for focus in [WindowFocus::Unfocused, WindowFocus::Focused] {
            rig.window_focus = focus;
            let signals = presented(&mut rig, "the window's focus changes");
            assert!(signals.focus_changed, "{focus:?}");
        }
    }
}

#[cfg(test)]
mod chrome_font_restyle_tests {
    //! A change of the chrome's typeface has to be reported as a restyle, over
    //! passes of a real `egui::Context` with real `ChromeFonts`.

    use freminal_windowing::WindowId;

    use super::{ChromeRestyle, FreminalGui};
    use crate::gui::fonts::ChromeFonts;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;
    use freminal_common::config::Config;

    const REGULAR: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Regular.ttf");
    const BOLD: &[u8] = include_bytes!("../../../res/CaskaydiaCoveNerdFont-Bold.ttf");

    /// What a pass does to the chrome fonts before it styles the chrome.
    #[derive(Clone, Copy)]
    enum Fonts<'a> {
        /// Leaves them alone.
        Kept,
        /// Asks for this family, `None` being the bundled one.
        Set(Option<&'a str>),
    }

    struct Window {
        gui: FreminalGui,
        win: PerWindowState,
        ctx: egui::Context,
        fonts: ChromeFonts,
    }

    impl Window {
        /// A window that has styled no frame yet.
        fn unstyled() -> Self {
            let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
            let win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("the window");
            let ctx = egui::Context::default();
            let fonts = ChromeFonts::without_system_fonts(&ctx, None);
            Self {
                gui,
                win,
                ctx,
                fonts,
            }
        }

        /// A window whose first frame has been styled.
        fn new() -> Self {
            let mut window = Self::unstyled();
            assert_eq!(
                window.frame(Fonts::Kept),
                ChromeRestyle::Restyled,
                "the first"
            );
            assert_eq!(window.frame(Fonts::Kept), ChromeRestyle::Unchanged);
            window
        }

        /// One pass in `update()`'s order: the fonts are brought up to
        /// date as `fonts` says, then the chrome is styled.
        fn frame(&mut self, fonts: Fonts<'_>) -> ChromeRestyle {
            let mut restyle = None;
            self.ctx
                .run_ui(egui::RawInput::default(), |ui| {
                    if let Fonts::Set(family) = fonts {
                        self.fonts.update(ui.ctx(), family);
                    }
                    restyle = Some(
                        self.gui
                            .style_window_chrome(ui.ctx(), &mut self.win)
                            .restyle,
                    );
                })
                .drop_without_applying_deltas();
            restyle.expect("the pass ran")
        }
    }

    fn font_file(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> String {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).expect("write temp font");
        path.to_str().expect("utf-8 temp path").to_owned()
    }

    #[test]
    fn each_new_family_restyles_once_and_so_does_the_default_again() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let one = font_file(&dir, "One.ttf", REGULAR);
        let two = font_file(&dir, "Two.ttf", BOLD);
        let mut window = Window::new();

        for family in [Some(one.as_str()), Some(two.as_str()), None] {
            assert_eq!(
                window.frame(Fonts::Set(family)),
                ChromeRestyle::Restyled,
                "{family:?}"
            );
            assert_eq!(
                window.frame(Fonts::Kept),
                ChromeRestyle::Unchanged,
                "{family:?}"
            );
        }
    }

    #[test]
    fn the_same_family_again_or_a_new_size_restyles_nothing() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let one = font_file(&dir, "One.ttf", REGULAR);
        let mut window = Window::new();
        window.frame(Fonts::Set(Some(&one)));

        assert_eq!(
            window.frame(Fonts::Set(Some(&one))),
            ChromeRestyle::Unchanged
        );
        window.gui.config.font.size += 3.0;
        assert_eq!(
            window.frame(Fonts::Set(Some(&one))),
            ChromeRestyle::Unchanged
        );
    }

    #[test]
    fn a_window_that_opens_with_a_user_font_restyles_only_its_first_frame() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let one = font_file(&dir, "One.ttf", REGULAR);
        let mut window = Window::unstyled();

        assert_eq!(
            window.frame(Fonts::Set(Some(&one))),
            ChromeRestyle::Restyled
        );
        assert_eq!(window.frame(Fonts::Kept), ChromeRestyle::Unchanged);
    }

    /// The typeface is not part of the egui style, so a new one leaves the
    /// style as it is rather than building it again.
    #[test]
    fn a_new_family_alone_does_not_rebuild_the_style() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let one = font_file(&dir, "One.ttf", REGULAR);
        let mut window = Window::new();
        window
            .ctx
            .global_style_mut(|style| style.spacing.item_spacing.x = 123.0);

        assert_eq!(
            window.frame(Fonts::Set(Some(&one))),
            ChromeRestyle::Restyled
        );
        let spacing = window.ctx.global_style().spacing.item_spacing.x;
        assert!((spacing - 123.0).abs() < f32::EPSILON, "{spacing}");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_read_at_last_under_the_same_name_restyles_the_frame_that_draws_with_it() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let locked = font_file(&dir, "Locked.ttf", REGULAR);
        let allow = |mode| {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(mode))
                .expect("set the temp font's mode");
        };
        allow(0o000);
        if std::fs::read(&locked).is_ok() {
            // Running as a user for whom no file is unreadable.
            return;
        }
        let mut window = Window::new();
        // The default face stands in, so there is nothing new to present.
        assert_eq!(
            window.frame(Fonts::Set(Some(&locked))),
            ChromeRestyle::Unchanged
        );

        allow(0o644);
        assert_eq!(
            window.frame(Fonts::Set(Some(&locked))),
            ChromeRestyle::Restyled
        );
        assert_eq!(
            window.frame(Fonts::Set(Some(&locked))),
            ChromeRestyle::Unchanged
        );
    }

    /// Once text has been laid out in a pass, egui keeps the old fonts until
    /// the next one, and that is the frame to report.
    #[test]
    fn a_font_applied_at_the_next_pass_is_reported_then() {
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
        let one = font_file(&dir, "One.ttf", REGULAR);
        let mut window = Window::new();

        let mut restyle = None;
        window
            .ctx
            .run_ui(egui::RawInput::default(), |ui| {
                ui.label("laid out first");
                window.fonts.update(ui.ctx(), Some(&one));
                let held = ui
                    .ctx()
                    .fonts(|fonts| fonts.definitions().font_data.contains_key("user-primary"));
                assert!(!held, "setup: the new font waits for the next pass");
                restyle = Some(
                    window
                        .gui
                        .style_window_chrome(ui.ctx(), &mut window.win)
                        .restyle,
                );
            })
            .drop_without_applying_deltas();
        assert_eq!(restyle, Some(ChromeRestyle::Unchanged), "the earlier frame");
        assert_eq!(window.frame(Fonts::Kept), ChromeRestyle::Restyled);
        assert_eq!(window.frame(Fonts::Kept), ChromeRestyle::Unchanged);
    }
}

#[cfg(test)]
mod chrome_snapshot_shortcut_tests {
    //! A frame whose chrome observations all equal the previous snapshot skips
    //! building, diffing and committing a new one. Each test runs the
    //! production staging (`begin_chrome_snapshot` + `stage_chrome_frame`) and,
    //! on the same state, the reference staging that always samples afresh and
    //! diffs (`stage_chrome_signals`); the two must report the same signals.
    //! Every value the snapshot records is changed through the field or call
    //! that writes it in production, and each such change must take the full
    //! path and be reported.

    use super::{
        ChromeSignalInputs, FrameDamageInputs, chrome_snapshot_unchanged, stage_chrome_frame,
        stage_chrome_signals, stage_frame_damage,
    };
    use crate::gui::FreminalGui;
    use crate::gui::chrome_damage::{
        self, ChromeLayoutSample, ChromeSignals, ChromeSnapshotStart, MenuDropdown,
        PasswordIndicator, RecordingDot, TabBarDragState, TabBarPopup, TabBarSample, TabBarTooltip,
    };
    use crate::gui::panes::{PaneId, PaneIdGenerator};
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window::PerWindowState;
    use freminal_common::config::{Config, TabTitlePolicy};
    use freminal_windowing::WindowId;

    /// Which staging path a frame took.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Staging {
        /// The snapshot was left alone.
        Shortcut,
        /// A snapshot was built, diffed and committed.
        FullPath,
    }

    /// What one frame reported and how it got there.
    struct Run {
        signals: ChromeSignals,
        reference: ChromeSignals,
        staging: Staging,
    }

    /// A window plus every per-frame observation the staging reads that does
    /// not live on the window itself.
    struct Scenario {
        gui: FreminalGui,
        win: PerWindowState,
        layout: Vec<(PaneId, egui::Rect)>,
        central: egui::Rect,
        zoomed: Option<PaneId>,
        menu_dropdown: MenuDropdown,
        tab_bar_popup: TabBarPopup,
        tab_bar_tooltip: TabBarTooltip,
        tab_bar_drag: TabBarDragState,
        recording_dot: RecordingDot,
        policy: TabTitlePolicy,
        separator: String,
        indicator: PasswordIndicator,
    }

    fn rect(min: (f32, f32), max: (f32, f32)) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(min.0, min.1), egui::pos2(max.0, max.1))
    }

    impl Scenario {
        fn new(tabs: u64) -> Self {
            let (mut gui, _panes) = gui_with_windows(&Config::default(), &[tabs]);
            let win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("window 1 exists");
            let pane = win.tabs.active_tab().active_pane;
            Self {
                gui,
                win,
                layout: vec![(pane, rect((0.0, 28.0), (800.0, 600.0)))],
                central: rect((0.0, 28.0), (800.0, 600.0)),
                zoomed: None,
                menu_dropdown: MenuDropdown::Closed,
                tab_bar_popup: TabBarPopup::Closed,
                tab_bar_tooltip: TabBarTooltip::Idle,
                tab_bar_drag: TabBarDragState::Idle,
                recording_dot: RecordingDot::Hidden,
                policy: TabTitlePolicy::Prefix,
                separator: ": ".to_owned(),
                indicator: PasswordIndicator::Enabled,
            }
        }

        /// A scenario that has drawn two frames: the first builds the
        /// baseline, the second is the first steady one.
        fn settled(tabs: u64) -> Self {
            let mut scenario = Self::new(tabs);
            assert_eq!(scenario.frame().staging, Staging::FullPath);
            assert_eq!(scenario.frame().staging, Staging::Shortcut);
            scenario
        }

        /// One frame, as `update()` stages it, next to the reference.
        fn frame(&mut self) -> Run {
            let look = refresh_program_status(&mut self.win.tabs);
            let ctx = egui::Context::default();
            let active = self.win.tabs.active_tab().active_pane;
            let (_decided, observed) = stage_frame_damage(
                &self.win,
                &ctx,
                &self.layout,
                active,
                &FrameDamageInputs {
                    ui_overlay_open: false,
                    active_pane_changed: false,
                    border_drag_active: false,
                },
                &self.gui.toasts,
            );
            let inputs = ChromeSignalInputs {
                ui_overlay_open: false,
                chrome_style_changed: false,
                active_pane_changed: false,
                shader_recomposites: observed.shader_recomposites,
                toast_active: observed.toast_active,
                chrome_size_changed: false,
                ppp_changed: false,
                chrome_focus_changed: false,
                chrome_warming_up: false,
                foreground_overlay_open: observed.foreground_overlay_open,
                menu_dropdown: self.menu_dropdown,
                tab_bar_popup: self.tab_bar_popup,
                tab_bar_tooltip: self.tab_bar_tooltip,
                tab_bar_drag: self.tab_bar_drag,
                pane_popups: observed.pane_popups,
                recording_dot: self.recording_dot,
            };

            let (_snapshot, reference) = stage_chrome_signals(
                &self.win,
                TabBarSample::sample(
                    &self.win.tabs,
                    self.policy,
                    &self.separator,
                    self.indicator,
                    &look,
                ),
                ChromeLayoutSample::of(
                    self.win.published.chrome_head_rects(),
                    self.central,
                    &self.layout,
                ),
                &self.layout,
                self.zoomed,
                &observed.per_pane_damage,
                &inputs,
            );

            let menu_bar_lock = TabBarSample::lock_of(self.win.tabs.active_tab(), self.indicator);
            let start = self.win.begin_chrome_snapshot(
                self.policy,
                &self.separator,
                self.indicator,
                &look,
                super::TabBarVisibility::Shown,
                menu_bar_lock,
            );
            let staging = if matches!(start, ChromeSnapshotStart::TabBarUnchanged)
                && chrome_snapshot_unchanged(
                    &self.win,
                    &self.layout,
                    self.central,
                    self.zoomed,
                    &observed.per_pane_damage,
                    &inputs,
                ) {
                Staging::Shortcut
            } else {
                Staging::FullPath
            };
            let signals = stage_chrome_frame(
                &mut self.win,
                start,
                &self.layout,
                self.central,
                self.zoomed,
                &observed.per_pane_damage,
                &inputs,
            );
            Run {
                signals,
                reference,
                staging,
            }
        }

        fn pane_mut(&mut self, tab: usize) -> &mut crate::gui::panes::Pane {
            self.win
                .tabs
                .iter_mut()
                .nth(tab)
                .and_then(crate::gui::tabs::Tab::active_pane_mut)
                .expect("the tab has an active pane")
        }
    }

    /// Change one thing through its writer, then check the frame that observes
    /// it takes the full path and reports what the reference reports, with
    /// `expected` among it, and that the frame after (nothing further
    /// changing) is back on the shortcut and still agrees.
    fn assert_change_is_reported(
        mut scenario: Scenario,
        change: impl FnOnce(&mut Scenario),
        expected: impl Fn(&ChromeSignals) -> bool,
        what: &str,
    ) {
        change(&mut scenario);
        let changed = scenario.frame();
        assert_eq!(changed.staging, Staging::FullPath, "{what}: staging");
        assert_eq!(changed.signals, changed.reference, "{what}: signals");
        assert!(expected(&changed.signals), "{what}: expected signal fired");

        let settled = scenario.frame();
        assert_eq!(
            settled.staging,
            Staging::Shortcut,
            "{what}: settled staging"
        );
        assert_eq!(
            settled.signals, settled.reference,
            "{what}: settled signals"
        );
    }

    #[test]
    fn a_steady_frame_takes_the_shortcut_and_agrees_with_the_reference() {
        let mut scenario = Scenario::settled(3);

        let baseline_buffers = {
            let snapshot = &scenario.win.prev_chrome_tab_snapshot;
            (
                snapshot.tab_bar.tab_ids.as_ptr(),
                snapshot.pane_ids.as_ptr(),
                scenario.win.chrome_snapshot_spare.tab_bar.tab_ids.as_ptr(),
            )
        };
        for _ in 0..3 {
            let run = scenario.frame();
            assert_eq!(run.staging, Staging::Shortcut);
            assert_eq!(run.signals, run.reference);
            assert_eq!(run.signals, ChromeSignals::default());
        }
        let snapshot = &scenario.win.prev_chrome_tab_snapshot;
        assert_eq!(
            (
                snapshot.tab_bar.tab_ids.as_ptr(),
                snapshot.pane_ids.as_ptr(),
                scenario.win.chrome_snapshot_spare.tab_bar.tab_ids.as_ptr(),
            ),
            baseline_buffers,
            "a shortcut frame neither commits nor takes the spare"
        );
    }

    #[test]
    fn the_first_frame_has_no_baseline_and_takes_the_full_path() {
        let mut scenario = Scenario::new(2);

        let run = scenario.frame();

        assert_eq!(run.staging, Staging::FullPath);
        assert_eq!(run.signals, run.reference);
        assert!(run.signals.tab_set_changed && run.signals.pane_layout_changed);
    }

    #[test]
    fn a_frame_after_a_full_path_frame_is_equivalent_to_one_after_the_shortcut() {
        // The shortcut leaves the baseline in place; the full path replaces it
        // with an equal snapshot. Alternating them must never drift.
        let mut scenario = Scenario::settled(2);
        for _ in 0..4 {
            "x".clone_into(&mut scenario.pane_mut(0).title);
            let changed = scenario.frame();
            assert_eq!(changed.staging, Staging::FullPath);
            assert_eq!(changed.signals, changed.reference);
            "y".clone_into(&mut scenario.pane_mut(0).title);
            let changed = scenario.frame();
            assert_eq!(changed.staging, Staging::FullPath);
            assert_eq!(changed.signals, changed.reference);
            assert_eq!(scenario.frame().staging, Staging::Shortcut);
        }
    }

    // ── the tab bar ──────────────────────────────────────────────────────

    #[test]
    fn switching_the_active_tab_is_reported() {
        assert_change_is_reported(
            Scenario::settled(3),
            |s| s.win.tabs.switch_to(1).expect("tab 1 exists"),
            |signals| signals.tab_set_changed,
            "tab switch",
        );
    }

    #[test]
    fn closing_a_tab_is_reported() {
        assert_change_is_reported(
            Scenario::settled(3),
            |s| {
                s.win.tabs.close_tab(2).expect("tab 2 exists");
            },
            |signals| signals.tab_set_changed,
            "tab close",
        );
    }

    #[test]
    fn reordering_tabs_is_reported() {
        assert_change_is_reported(
            Scenario::settled(3),
            |s| s.win.tabs.move_tab(0, 1).expect("both tabs exist"),
            |signals| signals.tab_set_changed,
            "tab move",
        );
    }

    #[test]
    fn a_shell_title_change_is_reported() {
        assert_change_is_reported(
            Scenario::settled(2),
            |s| "renamed".clone_into(&mut s.pane_mut(1).title),
            |signals| signals.tab_title_changed,
            "shell title",
        );
    }

    #[test]
    fn a_custom_tab_name_is_reported() {
        assert_change_is_reported(
            Scenario::settled(2),
            |s| {
                s.win.tabs.active_tab_mut().custom_name = Some("mine".to_owned());
            },
            |signals| signals.tab_title_changed,
            "custom name",
        );
    }

    #[test]
    fn a_background_tab_bell_dot_is_reported() {
        // The active tab never shows a dot, so tab 0 must be the active one
        // for tab 1 to be a background tab.
        let mut scenario = Scenario::new(2);
        scenario.win.tabs.switch_to(0).expect("tab 0 exists");
        assert_eq!(scenario.frame().staging, Staging::FullPath);
        assert_eq!(scenario.frame().staging, Staging::Shortcut);
        assert_change_is_reported(
            scenario,
            |s| s.pane_mut(1).bell_active = true,
            |signals| signals.tab_title_changed,
            "bell dot",
        );
    }

    /// The active tab never draws a dot, so a bell on it changes nothing the
    /// tab bar shows: the shortcut applies, and the reference agrees.
    #[test]
    fn a_bell_on_the_active_tab_is_not_a_tab_bar_change() {
        let mut scenario = Scenario::new(2);
        scenario.win.tabs.switch_to(0).expect("tab 0 exists");
        assert_eq!(scenario.frame().staging, Staging::FullPath);
        assert_eq!(scenario.frame().staging, Staging::Shortcut);

        scenario.pane_mut(0).bell_active = true;
        let run = scenario.frame();

        assert_eq!(run.staging, Staging::Shortcut);
        assert_eq!(run.signals, run.reference);
        assert!(!run.signals.tab_title_changed);
    }

    /// Flip a pane's echo-off flag, as the PTY thread does.
    fn set_echo_off(scenario: &Scenario, tab: usize, echo_off: bool) {
        let pane = scenario
            .win
            .tabs
            .iter()
            .nth(tab)
            .and_then(crate::gui::tabs::Tab::active_pane)
            .expect("the tab has an active pane");
        pane.echo_off
            .store(echo_off, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn a_password_lock_appearing_or_disappearing_is_reported_for_any_tab() {
        for tab in [0, 1] {
            let mut scenario = Scenario::new(2);
            scenario.win.tabs.switch_to(0).expect("tab 0 exists");
            assert_eq!(scenario.frame().staging, Staging::FullPath);
            assert_eq!(scenario.frame().staging, Staging::Shortcut);

            assert_change_is_reported(
                scenario,
                |s| set_echo_off(s, tab, true),
                |signals| signals.tab_title_changed,
                "lock appeared",
            );

            let mut scenario = Scenario::new(2);
            scenario.win.tabs.switch_to(0).expect("tab 0 exists");
            set_echo_off(&scenario, tab, true);
            assert_eq!(scenario.frame().staging, Staging::FullPath);
            assert_eq!(scenario.frame().staging, Staging::Shortcut);

            assert_change_is_reported(
                scenario,
                |s| set_echo_off(s, tab, false),
                |signals| signals.tab_title_changed,
                "lock disappeared",
            );
        }
    }

    /// With the indicator off the lock is never drawn, so the pane's echo
    /// state changes nothing the tab bar shows: the shortcut applies.
    #[test]
    fn a_password_lock_is_not_a_tab_bar_change_when_the_indicator_is_off() {
        let mut scenario = Scenario::new(2);
        scenario.indicator = PasswordIndicator::Disabled;
        assert_eq!(scenario.frame().staging, Staging::FullPath);
        assert_eq!(scenario.frame().staging, Staging::Shortcut);

        set_echo_off(&scenario, 0, true);
        let run = scenario.frame();

        assert_eq!(run.staging, Staging::Shortcut);
        assert_eq!(run.signals, run.reference);
        assert!(!run.signals.tab_title_changed);
    }

    #[test]
    fn a_title_policy_or_separator_change_is_reported() {
        let titled = || {
            let mut scenario = Scenario::new(1);
            scenario.win.tabs.active_tab_mut().custom_name = Some("mine".to_owned());
            "shell".clone_into(&mut scenario.pane_mut(0).title);
            assert_eq!(scenario.frame().staging, Staging::FullPath);
            assert_eq!(scenario.frame().staging, Staging::Shortcut);
            scenario
        };
        assert_change_is_reported(
            titled(),
            |s| s.policy = TabTitlePolicy::Suffix,
            |signals| signals.tab_title_changed,
            "policy",
        );
        assert_change_is_reported(
            titled(),
            |s| " | ".clone_into(&mut s.separator),
            |signals| signals.tab_title_changed,
            "separator",
        );
    }

    // ── layout, panes and zoom ───────────────────────────────────────────

    #[test]
    fn moved_bars_the_central_rect_and_pane_rects_are_each_reported() {
        assert_change_is_reported(
            Scenario::settled(1),
            |s| {
                s.win
                    .published
                    .publish_chrome_head_rects(vec![rect((0.0, 0.0), (800.0, 28.0))]);
            },
            |signals| signals.pane_layout_changed,
            "head rects",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.central = rect((0.0, 28.0), (800.0, 572.0)),
            |signals| signals.pane_layout_changed,
            "central rect",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.layout[0].1 = rect((0.0, 28.0), (400.0, 600.0)),
            |signals| signals.pane_layout_changed,
            "pane rect",
        );
    }

    #[test]
    fn a_different_pane_set_or_zoom_is_reported() {
        assert_change_is_reported(
            Scenario::settled(1),
            |s| {
                let other = PaneIdGenerator::new(1_000).next_id();
                s.layout.push((other, rect((400.0, 28.0), (800.0, 600.0))));
            },
            |signals| signals.pane_layout_changed,
            "pane added to the layout",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.zoomed = Some(s.win.tabs.active_tab().active_pane),
            |signals| signals.pane_layout_changed,
            "zoom entered",
        );
    }

    #[test]
    fn a_broadcast_toggle_is_reported() {
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.win.tabs.active_tab_mut().broadcast_input = true,
            |signals| signals.broadcast_state_changed,
            "broadcast",
        );
    }

    // ── popups, bell, recording ──────────────────────────────────────────

    #[test]
    fn each_kind_of_popup_opening_is_reported() {
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.menu_dropdown = MenuDropdown::Open,
            |signals| signals.popup_presence_changed,
            "menu dropdown",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.tab_bar_popup = TabBarPopup::Open,
            |signals| signals.popup_presence_changed,
            "tab bar popup",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.tab_bar_tooltip = TabBarTooltip::MayShow,
            |signals| signals.popup_presence_changed && signals.foreground_overlay_open,
            "tab bar tooltip",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.tab_bar_drag = TabBarDragState::Dragging,
            |signals| signals.popup_presence_changed,
            "tab drag",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.win.renaming_tab = Some(s.win.tabs.active_tab().id),
            |signals| signals.popup_presence_changed,
            "rename editor",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.pane_mut(0).view_state.context_menu_pos = Some(egui::pos2(10.0, 10.0)),
            |signals| signals.popup_presence_changed,
            "context menu",
        );
        assert_change_is_reported(
            Scenario::settled(1),
            |s| s.pane_mut(0).view_state.command_history.is_open = true,
            |signals| signals.popup_presence_changed,
            "command history",
        );
    }

    #[test]
    fn a_bell_flash_starting_and_clearing_are_both_reported() {
        let mut scenario = Scenario::settled(1);

        scenario.pane_mut(0).view_state.bell_since = Some(std::time::Instant::now());
        let started = scenario.frame();
        assert_eq!(started.staging, Staging::FullPath);
        assert_eq!(started.signals, started.reference);
        assert!(started.signals.bell_active);

        // Still flashing: the snapshot rows are unchanged, so the shortcut
        // applies, and the level signal is still reported.
        let flashing = scenario.frame();
        assert_eq!(flashing.staging, Staging::Shortcut);
        assert_eq!(flashing.signals, flashing.reference);
        assert!(flashing.signals.bell_active);

        scenario.pane_mut(0).view_state.bell_since = None;
        let cleared = scenario.frame();
        assert_eq!(cleared.staging, Staging::FullPath);
        assert_eq!(cleared.signals, cleared.reference);
        assert!(cleared.signals.bell_flash_cleared);

        assert_eq!(scenario.frame().staging, Staging::Shortcut);
    }

    #[test]
    fn the_recording_dot_appearing_and_disappearing_are_both_reported() {
        let mut scenario = Scenario::settled(1);

        scenario.recording_dot = RecordingDot::Shown;
        let shown = scenario.frame();
        assert_eq!(shown.staging, Staging::FullPath);
        assert_eq!(shown.signals, shown.reference);
        assert!(shown.signals.recording_dot_changed);
        assert_eq!(scenario.frame().staging, Staging::Shortcut);

        scenario.recording_dot = RecordingDot::Hidden;
        let hidden = scenario.frame();
        assert_eq!(hidden.staging, Staging::FullPath);
        assert_eq!(hidden.signals, hidden.reference);
        assert!(hidden.signals.recording_dot_changed);
        assert_eq!(scenario.frame().staging, Staging::Shortcut);
    }

    /// The decision the shortcut rests on is exactly equality with the fresh
    /// sample: for every sampled value, comparing in place says the same as
    /// building the sample and comparing it.
    #[test]
    fn in_place_comparisons_agree_with_fresh_samples() {
        let head = [rect((0.0, 0.0), (800.0, 28.0))];
        let central = rect((0.0, 28.0), (800.0, 600.0));
        let mut ids = PaneIdGenerator::new(0);
        let (first, second) = (ids.next_id(), ids.next_id());
        let layout = [
            (first, rect((0.0, 28.0), (400.0, 600.0))),
            (second, rect((400.0, 28.0), (800.0, 600.0))),
        ];
        let sample = ChromeLayoutSample::of(Some(&head), central, &layout);

        assert!(sample.still_lays_out(Some(&head), central, &layout));
        assert!(!sample.still_lays_out(None, central, &layout));
        assert!(!sample.still_lays_out(Some(&head), central, &layout[..1]));
        assert!(!sample.still_lays_out(Some(&head), rect((0.0, 0.0), (800.0, 600.0)), &layout));
        let mut moved = layout;
        moved[1].1 = rect((300.0, 28.0), (800.0, 600.0));
        assert!(!sample.still_lays_out(Some(&head), central, &moved));
        // A sample taken with no head rects equals one with an empty slice.
        let bare = ChromeLayoutSample::of(None, central, &layout);
        assert!(bare.still_lays_out(Some(&[]), central, &layout));
        assert!(bare.still_lays_out(None, central, &layout));

        let tab = crate::gui::tabs::TabId::first();
        let pane_popups = [chrome_damage::OpenPopup::ContextMenu(first)];
        // Every combination of the popups, compared with every other.
        let mut combos = Vec::new();
        for menu in [MenuDropdown::Open, MenuDropdown::Closed] {
            for tab_bar in [TabBarPopup::Open, TabBarPopup::Closed] {
                for tooltip in [TabBarTooltip::MayShow, TabBarTooltip::Idle] {
                    for drag in [TabBarDragState::Dragging, TabBarDragState::Idle] {
                        for rename in [Some(tab), None] {
                            for popups in [&pane_popups[..], &[]] {
                                combos.push((menu, tab_bar, tooltip, drag, rename, popups));
                            }
                        }
                    }
                }
            }
        }
        for &(menu, tab_bar, tooltip, drag, rename, popups) in &combos {
            let sampled =
                chrome_damage::PopupPresence::sample(menu, tab_bar, tooltip, drag, rename, popups);
            for &(
                other_menu,
                other_tab_bar,
                other_tooltip,
                other_drag,
                other_rename,
                other_popups,
            ) in &combos
            {
                assert_eq!(
                    sampled.still_open(
                        other_menu,
                        other_tab_bar,
                        other_tooltip,
                        other_drag,
                        other_rename,
                        other_popups
                    ),
                    sampled
                        == chrome_damage::PopupPresence::sample(
                            other_menu,
                            other_tab_bar,
                            other_tooltip,
                            other_drag,
                            other_rename,
                            other_popups
                        )
                );
            }
        }
    }
}

#[cfg(test)]
mod pane_move_frame_tests {
    //! The frame drawn after a pane move: the move reaches the screen, the
    //! next frame does not repeat it, and every pane whose character grid
    //! changed is told its new size. Each move is
    //! applied through `apply_deferred_action`, and the frame runs the layout,
    //! sizing and chrome-damage functions `update()` runs, in its order.

    use std::time::Instant;

    use super::tab_label_damage_tests::quiet_inputs;
    use super::{frame_damage, stage_chrome_frame};
    use crate::gui::FreminalGui;
    use crate::gui::chrome_damage::TabBarSample;
    use crate::gui::chrome_damage::{self, PasswordIndicator};
    use crate::gui::geometry_interop;
    use crate::gui::hidden_sizing::{self, CellSizes, FontSizes, HiddenGeometry};
    use crate::gui::hover_focus::{
        PanesUnderPointer, panes_under_pointer, record_active_pane_at_frame_end, shown_pane,
    };
    use crate::gui::pane_grid::{self, PaneGridMetrics};
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::renderer::PaneFrameDamage;
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window::PerWindowState;
    use crossbeam_channel::Receiver;
    use freminal_common::config::{Config, TabTitlePolicy};
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{FrameDamage, WindowId};

    use SplitDirection::{Horizontal, Vertical};

    const MOVES: [KeyAction; 5] = [
        KeyAction::MovePaneLeft,
        KeyAction::MovePaneDown,
        KeyAction::MovePaneUp,
        KeyAction::MovePaneRight,
        KeyAction::StackPaneWithNeighbor,
    ];

    /// Three panes side by side: half the width, then a quarter each.
    const ROW: &[(usize, SplitDirection)] = &[(0, Horizontal), (1, Horizontal)];
    /// Three panes one above another: half the height, then a quarter each.
    const COLUMN: &[(usize, SplitDirection)] = &[(0, Vertical), (1, Vertical)];
    /// Two panes of the same size, side by side.
    const PAIR: &[(usize, SplitDirection)] = &[(0, Horizontal)];
    /// A pane beside a stack of two.
    const BESIDE_STACK: &[(usize, SplitDirection)] = &[(0, Horizontal), (1, Vertical)];

    const CELL_PX: (usize, usize) = (10, 20);

    /// A grid as `(columns, rows)`, or `None` for a pane told nothing.
    type Told = Option<(usize, usize)>;

    /// The payload of an [`InputEvent::Resize`]: columns, rows, and the cell
    /// width and height.
    type Resize = (usize, usize, usize, usize);

    /// One move on one arrangement.
    #[derive(Debug)]
    struct Case {
        splits: &'static [(usize, SplitDirection)],
        active: usize,
        action: KeyAction,
        /// What each pane, in the order the panes were made, is told after it.
        told: &'static [Told],
    }

    const CASES: &[Case] = &[
        // Swaps of unequal slots.
        Case {
            splits: ROW,
            active: 1,
            action: KeyAction::MovePaneLeft,
            told: &[Some((19, 40)), Some((39, 40)), None],
        },
        Case {
            splits: COLUMN,
            active: 1,
            action: KeyAction::MovePaneUp,
            told: &[Some((80, 9)), Some((80, 19)), None],
        },
        // Swaps of equal slots: only the order of the panes changes.
        Case {
            splits: ROW,
            active: 1,
            action: KeyAction::MovePaneRight,
            told: &[None, None, None],
        },
        Case {
            splits: COLUMN,
            active: 1,
            action: KeyAction::MovePaneDown,
            told: &[None, None, None],
        },
        Case {
            splits: PAIR,
            active: 0,
            action: KeyAction::MovePaneRight,
            told: &[None, None],
        },
        // A stack: only the rects change, not the order.
        Case {
            splits: ROW,
            active: 1,
            action: KeyAction::StackPaneWithNeighbor,
            told: &[None, Some((39, 19)), Some((39, 19))],
        },
        // Into the stack beside it, level with its lower pane.
        Case {
            splits: BESIDE_STACK,
            active: 0,
            action: KeyAction::MovePaneRight,
            told: &[Some((80, 9)), Some((80, 19)), Some((80, 9))],
        },
    ];

    struct Fixture {
        gui: FreminalGui,
        win: PerWindowState,
        /// The panes and their input channels, in the order they were made.
        panes: Vec<(PaneId, Receiver<InputEvent>)>,
    }

    /// What one frame laid out and decided.
    struct Frame {
        layout: Vec<(PaneId, egui::Rect)>,
        signals: chrome_damage::ChromeSignals,
        damage: FrameDamage,
        /// What hovering was told about the panes, before this frame's own
        /// snapshot replaced the last one.
        under_pointer: PanesUnderPointer,
    }

    impl Fixture {
        /// One tab built by splitting: each entry of `splits` splits the pane
        /// made at that index. The pane made at `active` has focus.
        fn new(splits: &[(usize, SplitDirection)], active: usize) -> Self {
            let (mut gui, mut windows) = gui_with_windows(&Config::default(), &[1]);
            let mut win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("window 1 exists");
            let mut panes = windows.remove(0);
            let mut ids = PaneIdGenerator::new(100);
            for &(target, direction) in splits {
                let id = ids.next_id();
                let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
                win.tabs
                    .active_tab_mut()
                    .pane_tree
                    .split_with_id(panes[target].0, direction, pane)
                    .expect("the split succeeds");
                panes.push((id, rx));
            }
            win.tabs.active_tab_mut().active_pane = panes[active].0;
            Self { gui, win, panes }
        }

        fn apply(&mut self, action: KeyAction) {
            self.gui
                .apply_deferred_action(action, &mut self.win, WindowId::for_test(1));
        }

        /// Draw one frame in which no pane has damage of its own.
        fn frame(&mut self) -> Frame {
            let central = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 800.0));
            let look = refresh_program_status(&mut self.win.tabs);
            let start = self.win.begin_chrome_snapshot(
                TabTitlePolicy::Prefix,
                ": ",
                PasswordIndicator::Enabled,
                &look,
                super::TabBarVisibility::Shown,
                TabBarSample::lock_of(self.win.tabs.active_tab(), PasswordIndicator::Enabled),
            );

            let central_rect = geometry_interop::rect_from_egui(central);
            let tab_layout = pane_grid::tab_pane_layout(self.win.tabs.active_tab(), central_rect);
            let layout: Vec<(PaneId, egui::Rect)> = tab_layout
                .panes
                .iter()
                .map(|(id, r)| (*id, geometry_interop::rect_to_egui(*r)))
                .collect();
            let _ = hidden_sizing::size_window_panes(
                &mut self.win.tabs,
                &mut self.win.hidden_sizing,
                &tab_layout,
                HiddenGeometry {
                    central_rect,
                    metrics: PaneGridMetrics {
                        logical_char_w: 10.0,
                        logical_char_h: 20.0,
                        gutter_inset_logical: 0.0,
                        // The expected grids are those of the moved panes
                        // alone.
                        pane_title_bar: freminal_common::config::PaneTitleBar::Never,
                    },
                    fonts: FontSizes {
                        base: 14.0,
                        active: 14.0,
                    },
                },
                CellSizes::new(CELL_PX, 1.0, &|_| None),
                Instant::now(),
                0,
            );

            let per_pane: Vec<frame_damage::PaneDamageInput> = layout
                .iter()
                .map(|_| frame_damage::PaneDamageInput {
                    bell_active: false,
                    cursor_damage: PaneFrameDamage::Unchanged,
                    search_overlay_rects: Vec::new(),
                })
                .collect();
            let zoomed = self.win.tabs.active_tab().zoomed_pane;
            let under_pointer = panes_under_pointer(
                self.win.active_pane_at_frame_end,
                shown_pane(&self.win),
                &self.win.prev_chrome_tab_snapshot,
                &layout,
            );
            let signals = stage_chrome_frame(
                &mut self.win,
                start,
                &layout,
                central,
                zoomed,
                &per_pane,
                &quiet_inputs(),
            );
            let damage = frame_damage::compose_with_chrome_damage(
                frame_damage::decide_frame_damage(false, false, &per_pane),
                chrome_damage::decide_chrome_damage(&signals, false, false),
            );
            record_active_pane_at_frame_end(&mut self.win);
            Frame {
                layout,
                signals,
                damage,
                under_pointer,
            }
        }

        /// The sizes each pane has been sent since the last call.
        fn resizes(&self) -> Vec<Vec<Resize>> {
            self.panes
                .iter()
                .map(|(_, rx)| {
                    rx.try_iter()
                        .filter_map(|event| match event {
                            InputEvent::Resize(cols, rows, w, h) => Some((cols, rows, w, h)),
                            _ => None,
                        })
                        .collect()
                })
                .collect()
        }
    }

    fn ids(frame: &Frame) -> Vec<PaneId> {
        frame.layout.iter().map(|(id, _)| *id).collect()
    }

    fn rects(frame: &Frame) -> Vec<egui::Rect> {
        frame.layout.iter().map(|(_, rect)| *rect).collect()
    }

    fn assert_unchanged(frame: &Frame, what: &str) {
        assert!(!frame.signals.pane_layout_changed, "{what}");
        assert!(
            matches!(frame.damage, FrameDamage::None),
            "{what}: {:?}",
            frame.damage
        );
    }

    #[test]
    fn the_frame_after_a_move_is_presented_in_full_once() {
        for case in CASES {
            let mut f = Fixture::new(case.splits, case.active);
            f.frame();
            let before = f.frame();
            assert_unchanged(&before, "the starting layout has settled");
            assert_eq!(before.under_pointer, PanesUnderPointer::AsLastFrame);

            f.apply(case.action);
            let after = f.frame();
            assert_ne!(after.layout, before.layout, "{case:?}");
            assert!(after.signals.pane_layout_changed, "{case:?}");
            // `Full` is what any layout change gives today, not a requirement:
            // the area a move changes is known, so a repaint bounded to it
            // would be right too.
            assert!(matches!(after.damage, FrameDamage::Full), "{case:?}");
            assert_eq!(after.under_pointer, PanesUnderPointer::Changed, "{case:?}");

            let next = f.frame();
            assert_unchanged(&next, &format!("the frame after, {case:?}"));
            assert_eq!(next.under_pointer, PanesUnderPointer::AsLastFrame);
        }
    }

    #[test]
    fn a_swap_of_equal_panes_and_a_stack_each_change_one_half_of_the_layout() {
        let mut swap = Fixture::new(PAIR, 0);
        let before = swap.frame();
        swap.apply(KeyAction::MovePaneRight);
        let after = swap.frame();
        assert_eq!(rects(&after), rects(&before));
        assert_ne!(ids(&after), ids(&before));
        assert!(after.signals.pane_layout_changed);

        let mut stack = Fixture::new(ROW, 1);
        let before = stack.frame();
        stack.apply(KeyAction::StackPaneWithNeighbor);
        let after = stack.frame();
        assert_eq!(ids(&after), ids(&before));
        assert_ne!(rects(&after), rects(&before));
        assert!(after.signals.pane_layout_changed);
    }

    #[test]
    fn a_press_that_moves_nothing_changes_no_layout() {
        let at_the_edge = [
            (ROW, 0, KeyAction::MovePaneLeft),
            (ROW, 2, KeyAction::MovePaneRight),
            (COLUMN, 0, KeyAction::MovePaneUp),
            (COLUMN, 2, KeyAction::MovePaneDown),
        ];
        for (splits, active, action) in at_the_edge {
            let mut f = Fixture::new(splits, active);
            f.frame();
            f.apply(action);
            assert_unchanged(&f.frame(), &format!("{action:?} at the edge"));
        }
        for action in MOVES {
            let mut zoomed = Fixture::new(ROW, 1);
            zoomed.win.tabs.active_tab_mut().zoomed_pane = Some(zoomed.panes[1].0);
            zoomed.frame();
            zoomed.apply(action);
            assert_unchanged(&zoomed.frame(), &format!("{action:?} while zoomed"));

            let mut lone = Fixture::new(&[], 0);
            lone.frame();
            lone.apply(action);
            assert_unchanged(&lone.frame(), &format!("{action:?} on a lone pane"));
        }
    }

    #[test]
    fn a_move_tells_each_pane_whose_grid_changed_its_new_size_once() {
        for case in CASES {
            let mut f = Fixture::new(case.splits, case.active);
            f.frame();
            assert!(
                f.resizes().iter().all(|sent| sent.len() == 1),
                "every pane is told its starting size, {case:?}"
            );

            f.apply(case.action);
            f.frame();
            let expected: Vec<Vec<Resize>> = case
                .told
                .iter()
                .map(|told| {
                    told.iter()
                        .map(|&(cols, rows)| (cols, rows, CELL_PX.0, CELL_PX.1))
                        .collect()
                })
                .collect();
            assert_eq!(f.resizes(), expected, "{case:?}");

            f.frame();
            assert!(
                f.resizes().iter().all(Vec::is_empty),
                "nothing is told twice, {case:?}"
            );
        }
    }
}

#[cfg(test)]
mod held_pane_pointer_tests {
    //! The out-of-frame pointer-motion report: a running pane's program is told
    //! about the motion, a held pane's (ended) program is not.

    use crate::gui::panes::PaneLife;
    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::config::Config;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{App as _, PointerMotionEvent, WindowId};
    use std::sync::Arc;

    /// Move the pointer over the only pane of a one-pane window whose program
    /// asked for all-motion reports, with the pane in `life`; return what the
    /// pane's PTY thread was sent.
    fn motion_over_pane(life: PaneLife) -> Vec<InputEvent> {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (pane_id, input_rx) = &panes[0][0];

        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::XtMseAny;
        snap.mouse_encoding = MouseEncoding::Sgr;
        let win = gui.windows.get_mut(&window_id).expect("window 1 exists");
        let pane = win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(*pane_id)
            .expect("the pane exists");
        pane.arc_swap.store(Arc::new(snap));
        pane.life = life;
        win.published.publish_pane_pointer_report_inputs(
            *pane_id,
            PanePointerReportInputs {
                terminal_rect: egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(100.0, 100.0),
                ),
                cell_size: egui::vec2(8.0, 16.0),
                pixels_per_point: 1.0,
                modal_or_drag: false,
                context_menu: false,
                search_overlay: false,
                command_history: false,
                scrollbar_drag: false,
                scrollbar_hit_rect: None,
            },
        );

        gui.on_pointer_moved(
            window_id,
            PointerMotionEvent {
                pos: egui::pos2(20.0, 20.0),
                modifiers: egui::Modifiers::NONE,
            },
        );

        input_rx.try_iter().collect()
    }

    #[test]
    fn motion_is_reported_to_a_running_pane() {
        let sent = motion_over_pane(PaneLife::Running);
        assert!(
            sent.iter()
                .any(|e| matches!(e, InputEvent::PointerInput(_))),
            "the motion is reported: {sent:?}"
        );
    }

    #[test]
    fn motion_is_not_reported_to_a_held_pane() {
        let sent = motion_over_pane(PaneLife::Held);
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
    }
}

#[cfg(test)]
mod mouse_leave_tests {
    //! The mouse-leave report: a pane whose program selected the SGR-pixel
    //! encoding is told when the pointer leaves it, to another pane, to window
    //! chrome, or out of the window; and never on focus loss, while a button
    //! is held, or on entering a pane.

    use super::window_bench::detached_pane;
    use crate::gui::panes::{PaneId, PaneIdGenerator, PaneLife, SplitDirection};
    use crate::gui::pointer_motion::PaneHoverTargets;
    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::test_support::{gui_with_windows, pane_mut};
    use crossbeam_channel::Receiver;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::buffer_states::modes::s8c1t::S8c1t;
    use freminal_common::config::Config;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{
        App as _, PointerButton, PointerButtonAction, PointerButtonEvent, PointerMotionEvent,
        PointerPresenceLoss, WindowId,
    };
    use std::sync::Arc;

    /// Over pane A (left half of the area below the tab bar).
    const IN_A: egui::Pos2 = egui::pos2(20.0, 60.0);
    /// Another point over pane A.
    const IN_A_AGAIN: egui::Pos2 = egui::pos2(30.0, 70.0);
    /// Over pane A's command-block gutter strip, left of its terminal area.
    const IN_A_GUTTER: egui::Pos2 = egui::pos2(5.0, 60.0);
    /// Over pane B (right half).
    const IN_B: egui::Pos2 = egui::pos2(70.0, 60.0);
    /// Over the tab bar, which belongs to no pane.
    const IN_TAB_BAR: egui::Pos2 = egui::pos2(20.0, 10.0);

    /// One window with panes A and B side by side below a 30-point tab bar.
    /// Both programs selected the SGR-pixel encoding with no tracking mode.
    struct Fixture {
        gui: crate::gui::FreminalGui,
        window_id: WindowId,
        a: PaneId,
        b: PaneId,
        rx_a: Receiver<InputEvent>,
        rx_b: Receiver<InputEvent>,
    }

    fn snapshot(encoding: &MouseEncoding) -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::NoTracking;
        snap.mouse_encoding = encoding.clone();
        snap
    }

    fn inputs(min_x: f32, max_x: f32) -> PanePointerReportInputs {
        PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_max(
                egui::pos2(min_x, 30.0),
                egui::pos2(max_x, 100.0),
            ),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        }
    }

    fn fixture() -> Fixture {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (a, rx_a) = panes[0][0].clone();
        let b = PaneIdGenerator::new(100).next_id();
        let (pane_b, rx_b) = detached_pane(b);
        let win = gui.windows.get_mut(&window_id).expect("window 1 exists");
        win.tabs
            .active_tab_mut()
            .pane_tree
            .split_with_id(a, SplitDirection::Horizontal, pane_b)
            .expect("the split succeeds");
        win.published
            .publish_pane_pointer_report_inputs(a, inputs(10.0, 50.0));
        win.published
            .publish_pane_pointer_report_inputs(b, inputs(50.0, 100.0));
        let mut targets_a = PaneHoverTargets::default();
        targets_a.refresh(
            Some(freminal_common::geometry::Rect::from_min_max(
                freminal_common::geometry::point(0.0, 30.0),
                freminal_common::geometry::point(9.0, 100.0),
            )),
            std::iter::empty(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
        );
        win.published.publish_pane_hover_targets(a, &targets_a);
        win.published
            .publish_chrome_head_rects(vec![egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(100.0, 30.0),
            )]);
        let mut f = Fixture {
            gui,
            window_id,
            a,
            b,
            rx_a,
            rx_b,
        };
        f.set_encoding(&MouseEncoding::SgrPixels);
        f
    }

    impl Fixture {
        fn set_encoding(&mut self, encoding: &MouseEncoding) {
            for id in [self.a, self.b] {
                pane_mut(&mut self.gui, self.window_id, id)
                    .arc_swap
                    .store(Arc::new(snapshot(encoding)));
            }
        }

        fn move_to(&mut self, pos: egui::Pos2) {
            self.move_to_with(pos, egui::Modifiers::NONE);
        }

        fn move_to_with(&mut self, pos: egui::Pos2, modifiers: egui::Modifiers) {
            self.gui
                .on_pointer_moved(self.window_id, PointerMotionEvent { pos, modifiers });
        }

        fn button(&mut self, action: PointerButtonAction) {
            self.gui.on_pointer_button(
                self.window_id,
                PointerButtonEvent {
                    button: PointerButton::Left,
                    action,
                    modifiers: egui::Modifiers::NONE,
                },
            );
        }

        fn presence_lost(&mut self, reason: PointerPresenceLoss) {
            self.gui.on_pointer_presence_lost(self.window_id, reason);
        }

        /// What each pane was sent since the last call, as raw key bytes.
        fn sent(&self) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
            let bytes = |rx: &Receiver<InputEvent>| {
                rx.try_iter()
                    .map(|event| match event {
                        InputEvent::PointerInput(bytes) => bytes,
                        other => panic!("expected only mouse reports, got {other:?}"),
                    })
                    .collect::<Vec<_>>()
            };
            (bytes(&self.rx_a), bytes(&self.rx_b))
        }
    }

    /// The leave report of pane A's pointer position `IN_A` (20, 60) with
    /// the pane's terminal origin at (10, 30): pixel (10, 30), one-based.
    const LEAVE_FROM_IN_A: &[u8] = b"\x1b[<288;11;31M";

    #[test]
    fn leaving_the_window_tells_the_hovered_pane_only() {
        let mut f = fixture();
        f.move_to(IN_A);
        assert_eq!(f.sent(), (vec![], vec![]), "entering sends nothing");
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn the_leave_names_the_last_position_in_the_pane() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_A_AGAIN);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        // (30, 70) from the origin (10, 30): pixel (20, 40), one-based.
        assert_eq!(f.sent(), (vec![b"\x1b[<288;21;41M".to_vec()], vec![]));
    }

    #[test]
    fn moving_from_content_into_the_same_panes_gutter_sends_nothing() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_A_GUTTER);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn leaving_the_window_from_the_gutter_names_the_last_content_position() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_A_GUTTER);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn moving_from_pane_a_s_gutter_to_pane_b_tells_a() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_A_GUTTER);
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn entering_by_the_gutter_uses_the_point_clamped_into_the_terminal_area() {
        let mut f = fixture();
        f.move_to(IN_A_GUTTER);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        // (5, 60) clamps to (10, 60): pixel (0, 30), one-based.
        assert_eq!(f.sent(), (vec![b"\x1b[<288;1;31M".to_vec()], vec![]));
    }

    #[test]
    fn leaving_the_window_twice_tells_the_pane_once() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        assert_eq!(f.sent().0.len(), 1);
    }

    #[test]
    fn moving_from_pane_a_to_pane_b_tells_a_only() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn moving_within_a_pane_sends_nothing() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_A_AGAIN);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn moving_from_a_pane_to_the_tab_bar_tells_the_pane() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to(IN_TAB_BAR);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn entering_a_pane_from_chrome_sends_nothing() {
        let mut f = fixture();
        f.move_to(IN_TAB_BAR);
        f.move_to(IN_A);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn the_leave_carries_the_modifiers_of_the_motion() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to_with(IN_B, egui::Modifiers::SHIFT);
        assert_eq!(f.sent().0, vec![b"\x1b[<292;11;31M".to_vec()]);
    }

    #[test]
    fn the_leave_onto_chrome_carries_the_modifiers_of_the_motion_onto_it() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.move_to_with(IN_TAB_BAR, egui::Modifiers::SHIFT);
        assert_eq!(f.sent().0, vec![b"\x1b[<292;11;31M".to_vec()]);
    }

    #[test]
    fn the_leave_follows_the_pane_s_s8c1t_mode() {
        let mut f = fixture();
        let mut snap = snapshot(&MouseEncoding::SgrPixels);
        snap.s8c1t = S8c1t::EightBit;
        pane_mut(&mut f.gui, f.window_id, f.a)
            .arc_swap
            .store(Arc::new(snap));
        f.move_to(IN_A);
        f.move_to(IN_B);
        assert_eq!(f.sent().0, vec![b"\x9b<288;11;31M".to_vec()]);
    }

    #[test]
    fn focus_loss_sends_nothing_and_a_later_leave_still_does() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.presence_lost(PointerPresenceLoss::FocusLost);
        assert_eq!(f.sent(), (vec![], vec![]));
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![LEAVE_FROM_IN_A.to_vec()], vec![]));
    }

    #[test]
    fn a_held_button_sends_nothing_on_a_pane_change() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    /// Both panes' programs asked for all-motion reports.
    fn track_all_motion(f: &mut Fixture) {
        let mut snap = snapshot(&MouseEncoding::Sgr);
        snap.mouse_tracking = MouseTrack::XtMseAny;
        for id in [f.a, f.b] {
            pane_mut(&mut f.gui, f.window_id, id)
                .arc_swap
                .store(Arc::new(snap.clone()));
        }
    }

    fn focus(f: &mut Fixture, pane_id: PaneId) {
        f.gui
            .windows
            .get_mut(&f.window_id)
            .expect("window exists")
            .tabs
            .active_tab_mut()
            .active_pane = pane_id;
    }

    /// The frame that handles the press has run for `pane_id`: it reported the
    /// press to that pane's program and recorded it.
    fn frame_reports_press(f: &mut Fixture, pane_id: PaneId) {
        pane_mut(&mut f.gui, f.window_id, pane_id)
            .view_state
            .reported_presses
            .note_press(
                egui::PointerButton::Primary,
                crate::gui::terminal::reported_presses::PressReport::Reported,
            );
    }

    #[test]
    fn a_drag_that_began_in_pane_a_is_not_reported_to_pane_b_once_b_is_active() {
        let mut f = fixture();
        track_all_motion(&mut f);
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        let a = f.a;
        frame_reports_press(&mut f, a);
        let _hover_before_the_focus_change = f.sent();
        // A pane-focus key moves the active pane while the button is held.
        let b = f.b;
        focus(&mut f, b);
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn a_drag_that_began_in_pane_a_is_reported_to_pane_a_while_it_is_active() {
        let mut f = fixture();
        track_all_motion(&mut f);
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        let a = f.a;
        frame_reports_press(&mut f, a);
        let _hover_before_the_drag = f.sent();
        f.move_to(IN_A_AGAIN);
        let (to_a, to_b) = f.sent();
        assert!(
            !to_a.is_empty(),
            "the program that saw the press sees the drag"
        );
        assert_eq!(to_b, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_drag_before_the_frame_has_reported_the_press_is_held_back_then_sent() {
        let mut f = fixture();
        track_all_motion(&mut f);
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        let _hover_before_the_press = f.sent();
        // Motion between the press and the frame that reports it: a drag now
        // would reach the program before its own press.
        f.move_to(IN_A_AGAIN);
        assert_eq!(f.sent(), (vec![], vec![]));
        // The frame reports the press; the next motion is the drag, at its new
        // cell.
        let a = f.a;
        frame_reports_press(&mut f, a);
        f.move_to(IN_A_AGAIN);
        let (to_a, to_b) = f.sent();
        assert_eq!(to_a.len(), 1, "one drag report: {to_a:?}");
        assert!(to_a[0].starts_with(b"\x1b[<32;"), "{to_a:?}");
        assert_eq!(to_b, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn hover_in_the_active_pane_waits_for_a_press_it_did_not_report_to_end() {
        // Pane A took the press; the active pane B did not see it. Under ?1003
        // nothing is sent to B while the button is held, not even a hover.
        let mut f = fixture();
        track_all_motion(&mut f);
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        let a = f.a;
        frame_reports_press(&mut f, a);
        let b = f.b;
        focus(&mut f, b);
        let _before = f.sent();
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![], vec![]));
        f.button(PointerButtonAction::Released);
        f.move_to(IN_B);
        let (_, to_b) = f.sent();
        assert!(!to_b.is_empty(), "hover resumes once the button is up");
    }

    #[test]
    fn hover_in_pane_b_is_reported_after_the_press_is_released() {
        let mut f = fixture();
        track_all_motion(&mut f);
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        f.button(PointerButtonAction::Released);
        let _reports_while_a_was_active = f.sent();
        let b = f.b;
        focus(&mut f, b);
        f.move_to(IN_B);
        let (to_a, to_b) = f.sent();
        assert_eq!(to_a, Vec::<Vec<u8>>::new());
        assert!(!to_b.is_empty(), "no button held: hover is reported");
    }

    #[test]
    fn a_held_button_sends_nothing_on_a_window_leave() {
        let mut f = fixture();
        f.move_to(IN_A);
        f.button(PointerButtonAction::Pressed);
        f.presence_lost(PointerPresenceLoss::LeftWindow);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn other_encodings_send_nothing() {
        for encoding in [MouseEncoding::X11, MouseEncoding::Utf8, MouseEncoding::Sgr] {
            let mut f = fixture();
            f.set_encoding(&encoding);
            f.move_to(IN_A);
            f.move_to(IN_B);
            f.presence_lost(PointerPresenceLoss::LeftWindow);
            assert_eq!(f.sent(), (vec![], vec![]), "{encoding:?}");
        }
    }

    #[test]
    fn a_pane_whose_child_has_ended_is_sent_nothing() {
        let mut f = fixture();
        pane_mut(&mut f.gui, f.window_id, f.a).life = PaneLife::Held;
        f.move_to(IN_A);
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![], vec![]));
    }

    #[test]
    fn a_pane_that_closed_is_dropped_without_a_report() {
        let mut f = fixture();
        f.move_to(IN_A);
        let win = f.gui.windows.get_mut(&f.window_id).expect("window exists");
        win.tabs
            .active_tab_mut()
            .pane_tree
            .close(f.a)
            .expect("pane A closes");
        f.move_to(IN_B);
        assert_eq!(f.sent(), (vec![], vec![]));
    }
}

/// The window's chrome, and so the fill beneath its panes, is the window's
/// theme whatever theme the focused pane has.
#[cfg(test)]
mod window_theme_tests {
    use std::sync::Arc;

    use freminal_common::config::{Config, ThemeMode};
    use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA, NORD, ThemePalette};
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{App, WindowId};

    use crate::gui::FreminalGui;
    use crate::gui::test_support::{gui_with_windows, pane_mut};

    /// A dark, opaque window whose focused pane has the Dracula theme of its
    /// own.
    fn gui_with_a_themed_focused_pane() -> FreminalGui {
        let mut config = Config::default();
        config.theme.mode = ThemeMode::Dark;
        config.ui.background_opacity = 1.0;
        let (mut gui, windows) = gui_with_windows(&config, &[1]);
        let pane = pane_mut(&mut gui, WindowId::for_test(1), windows[0][0].0);
        let mut snap = TerminalSnapshot::empty();
        snap.theme = (&DRACULA).into();
        pane.arc_swap.store(Arc::new(snap));
        gui
    }

    fn chrome_theme(gui: &FreminalGui) -> freminal_common::themes::SharedTheme {
        gui.chrome_palette(&gui.windows[&WindowId::for_test(1)])
    }

    fn cleared_to(gui: &FreminalGui, theme: &ThemePalette) -> bool {
        let expected = <[u8; 3]>::from(theme.background).map(|c| f32::from(c) / 255.0);
        let actual = gui.clear_color(WindowId::for_test(1));
        actual[..3]
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 1e-6)
    }

    #[test]
    fn a_focused_pane_theme_does_not_recolour_the_window() {
        let gui = gui_with_a_themed_focused_pane();

        assert_eq!(chrome_theme(&gui).slug, CATPPUCCIN_MOCHA.slug);
        assert!(cleared_to(&gui, &CATPPUCCIN_MOCHA));
    }

    #[test]
    fn a_previewed_theme_recolours_the_window() {
        let mut gui = gui_with_a_themed_focused_pane();
        gui.preview_theme = Some((&NORD).into());

        assert_eq!(chrome_theme(&gui).slug, NORD.slug);
        assert!(cleared_to(&gui, &NORD));
    }

    #[test]
    fn what_a_window_draws_outside_eguis_style_follows_the_profile_too() {
        use crate::gui::chrome_style;
        use freminal_common::gui_theme::StyleProfile;

        let mut gui = gui_with_a_themed_focused_pane();
        let ctx = egui::Context::default();
        let window_id = WindowId::for_test(1);
        let mut win = gui.windows.remove(&window_id).expect("the window");
        for profile in [
            StyleProfile::Retro,
            StyleProfile::Modern,
            StyleProfile::Retro,
        ] {
            gui.gui_theme = profile.defaults();
            gui.style_window_chrome(&ctx, &mut win);
            assert_eq!(chrome_style::chrome_theme(&ctx), profile.defaults());
        }
    }

    #[test]
    fn the_chrome_is_restyled_for_new_colours_and_not_for_an_equal_copy() {
        let mut gui = gui_with_a_themed_focused_pane();
        let ctx = egui::Context::default();
        let window_id = WindowId::for_test(1);
        let mut win = gui.windows.remove(&window_id).expect("the window");
        let first = gui.style_window_chrome(&ctx, &mut win);
        assert_eq!(first.restyle, crate::gui::app_impl::ChromeRestyle::Restyled);

        gui.preview_theme = Some(Arc::new(CATPPUCCIN_MOCHA).into());
        let copied = gui.style_window_chrome(&ctx, &mut win);
        assert_eq!(
            copied.restyle,
            crate::gui::app_impl::ChromeRestyle::Unchanged
        );

        let mut palette = CATPPUCCIN_MOCHA;
        palette.background = (1, 2, 3);
        gui.preview_theme = Some(Arc::new(palette).into());
        let recoloured = gui.style_window_chrome(&ctx, &mut win);
        assert_eq!(
            recoloured.restyle,
            crate::gui::app_impl::ChromeRestyle::Restyled
        );
        assert_eq!(recoloured.window_fill.color, (1, 2, 3));
    }
}

#[cfg(test)]
mod press_origin_tests {
    //! Where a press began decides whether its out-of-frame motion is reported:
    //! a press on window chrome (a tab label, the menu bar) is the chrome's
    //! gesture and must not leak PTY motion reports when the pointer crosses
    //! into the terminal before the next frame has seen the press.

    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::test_support::gui_with_windows;
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::config::Config;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{
        App as _, PointerButton, PointerButtonAction, PointerButtonEvent, PointerMotionEvent,
        PointerPresenceLoss, WindowId,
    };
    use std::sync::Arc;

    const TAB_BAR_POS: egui::Pos2 = egui::pos2(50.0, 10.0);
    const TERMINAL_POS: egui::Pos2 = egui::pos2(50.0, 60.0);
    const OTHER_TERMINAL_POS: egui::Pos2 = egui::pos2(90.0, 90.0);

    /// A one-pane window whose program asked for all-motion reports. The
    /// published chrome covers the top 30 points (the tab bar) and the
    /// pane's terminal rect is the rest of a 100x100 window.
    struct Fixture {
        gui: crate::gui::FreminalGui,
        window_id: WindowId,
        input_rx: crossbeam_channel::Receiver<InputEvent>,
    }

    fn fixture() -> Fixture {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (pane_id, input_rx) = panes[0][0].clone();

        let mut snap = TerminalSnapshot::empty();
        snap.mouse_tracking = MouseTrack::XtMseAny;
        snap.mouse_encoding = MouseEncoding::Sgr;
        let win = gui.windows.get_mut(&window_id).expect("window 1 exists");
        win.tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(pane_id)
            .expect("the pane exists")
            .arc_swap
            .store(Arc::new(snap));
        win.published
            .publish_chrome_head_rects(vec![egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(100.0, 30.0),
            )]);
        // The previous frame's inputs: no suppressor is set, which is the
        // state a frame that has not yet seen the press leaves behind.
        win.published.publish_pane_pointer_report_inputs(
            pane_id,
            PanePointerReportInputs {
                terminal_rect: egui::Rect::from_min_max(
                    egui::pos2(0.0, 30.0),
                    egui::pos2(100.0, 100.0),
                ),
                cell_size: egui::vec2(8.0, 16.0),
                pixels_per_point: 1.0,
                modal_or_drag: false,
                context_menu: false,
                search_overlay: false,
                command_history: false,
                scrollbar_drag: false,
                scrollbar_hit_rect: None,
            },
        );
        Fixture {
            gui,
            window_id,
            input_rx,
        }
    }

    impl Fixture {
        fn move_to(&mut self, pos: egui::Pos2) {
            self.gui.on_pointer_moved(
                self.window_id,
                PointerMotionEvent {
                    pos,
                    modifiers: egui::Modifiers::NONE,
                },
            );
        }

        fn button(&mut self, action: PointerButtonAction) {
            self.gui.on_pointer_button(
                self.window_id,
                PointerButtonEvent {
                    button: PointerButton::Left,
                    action,
                    modifiers: egui::Modifiers::NONE,
                },
            );
        }

        /// The reports sent to the pane since the last call.
        fn reports(&self) -> Vec<InputEvent> {
            self.input_rx.try_iter().collect()
        }

        /// The frame that handles the press has run: it reported the press to
        /// the pane's program and recorded it.
        fn frame_reports_press(&mut self) {
            let win = self
                .gui
                .windows
                .get_mut(&self.window_id)
                .expect("window exists");
            let pane_id = win.tabs.active_tab().active_pane;
            win.tabs
                .active_tab_mut()
                .pane_tree
                .find_mut(pane_id)
                .expect("the pane exists")
                .view_state
                .reported_presses
                .note_press(
                    egui::PointerButton::Primary,
                    crate::gui::terminal::reported_presses::PressReport::Reported,
                );
        }

        /// The frame that handles a release and a re-press has run: it took
        /// the release owed for the first press, then reported the second.
        fn frame_reports_release_and_press(&mut self) -> bool {
            let win = self
                .gui
                .windows
                .get_mut(&self.window_id)
                .expect("window exists");
            let pane_id = win.tabs.active_tab().active_pane;
            let slots = &mut win
                .tabs
                .active_tab_mut()
                .pane_tree
                .find_mut(pane_id)
                .expect("the pane exists")
                .view_state
                .reported_presses;
            let owed = slots.take_release(egui::PointerButton::Primary);
            slots.note_press(
                egui::PointerButton::Primary,
                crate::gui::terminal::reported_presses::PressReport::Reported,
            );
            owed == crate::gui::terminal::reported_presses::PressReport::Reported
        }
    }

    /// The mouse reports among `sent`, as bytes. Anything else sent is a
    /// failure: this fixture's pane is only ever sent mouse reports.
    fn mouse_reports(sent: &[InputEvent]) -> Vec<&[u8]> {
        sent.iter()
            .map(|event| match event {
                InputEvent::PointerInput(bytes) => bytes.as_slice(),
                other => panic!("expected only mouse reports, got {other:?}"),
            })
            .collect()
    }

    /// Whether `report` is the SGR motion report of a drag with the primary
    /// button held: `ESC [ < 32 ; col ; row M`.
    fn is_primary_drag_report(report: &[u8]) -> bool {
        report.starts_with(b"\x1b[<32;") && report.ends_with(b"M")
    }

    #[test]
    fn motion_into_the_terminal_after_a_press_on_chrome_is_not_reported() {
        let mut f = fixture();
        f.move_to(TAB_BAR_POS);
        f.button(PointerButtonAction::Pressed);
        f.move_to(TERMINAL_POS);
        f.move_to(OTHER_TERMINAL_POS);
        let sent = f.reports();
        assert!(sent.is_empty(), "nothing is sent: {sent:?}");
    }

    #[test]
    fn motion_after_a_press_in_the_terminal_is_reported() {
        let mut f = fixture();
        f.move_to(TERMINAL_POS);
        f.button(PointerButtonAction::Pressed);
        f.frame_reports_press();
        let _hover_before_the_drag = f.reports();
        f.move_to(OTHER_TERMINAL_POS);
        let sent = f.reports();
        let reports = mouse_reports(&sent);
        assert!(
            reports.last().is_some_and(|r| is_primary_drag_report(r)),
            "the primary-held drag is reported as an SGR drag report: {reports:?}"
        );
    }

    #[test]
    fn a_motion_between_a_release_and_a_re_press_is_not_a_drag_ahead_of_the_press() {
        let mut f = fixture();
        f.move_to(TERMINAL_POS);
        f.button(PointerButtonAction::Pressed);
        f.frame_reports_press();
        let _hover_and_first_press = f.reports();

        // Out of frame: release, re-press, and a motion, all before the next
        // frame reports either.
        f.button(PointerButtonAction::Released);
        f.button(PointerButtonAction::Pressed);
        f.move_to(OTHER_TERMINAL_POS);
        let sent = f.reports();
        assert!(sent.is_empty(), "no drag ahead of press 2: {sent:?}");

        // The frame reports the release, then press 2; the next motion is the
        // drag.
        assert!(
            f.frame_reports_release_and_press(),
            "the release stays owed to the program"
        );
        // The motion above was dropped, so the baseline is still where the
        // program last saw the pointer: moving away from it is the drag.
        f.move_to(OTHER_TERMINAL_POS);
        let sent = f.reports();
        let reports = mouse_reports(&sent);
        assert!(
            reports.last().is_some_and(|r| is_primary_drag_report(r)),
            "the drag is reported once press 2 is: {reports:?}"
        );
    }

    #[test]
    fn a_press_with_no_known_position_counts_as_a_terminal_press() {
        let mut f = fixture();
        f.button(PointerButtonAction::Pressed);
        f.frame_reports_press();
        f.move_to(TERMINAL_POS);
        let sent = f.reports();
        let reports = mouse_reports(&sent);
        assert!(
            reports.last().is_some_and(|r| is_primary_drag_report(r)),
            "the primary-held drag is reported as an SGR drag report: {reports:?}"
        );
    }

    #[test]
    fn reporting_resumes_after_the_chrome_press_is_released() {
        let mut f = fixture();
        f.move_to(TAB_BAR_POS);
        f.button(PointerButtonAction::Pressed);
        f.move_to(TERMINAL_POS);
        f.button(PointerButtonAction::Released);
        assert!(f.reports().is_empty());
        f.move_to(OTHER_TERMINAL_POS);
        let sent = f.reports();
        let reports = mouse_reports(&sent);
        // A hover with no button held is xterm's "no button" code 3 plus the
        // motion bit (35), and the final byte is `M`, never a release `m`.
        assert!(
            reports
                .last()
                .is_some_and(|r| r.starts_with(b"\x1b[<35;") && r.ends_with(b"M")),
            "hover is reported again as an SGR motion report: {reports:?}"
        );
    }

    #[test]
    fn losing_pointer_presence_ends_the_chrome_press_and_forgets_the_position() {
        let mut f = fixture();
        f.move_to(TAB_BAR_POS);
        f.button(PointerButtonAction::Pressed);
        f.gui
            .on_pointer_presence_lost(f.window_id, PointerPresenceLoss::LeftWindow);
        // Re-entering over the terminal and pressing with no motion seen since
        // the loss: the stale tab-bar position must not classify this press.
        f.button(PointerButtonAction::Pressed);
        f.frame_reports_press();
        f.move_to(TERMINAL_POS);
        let sent = f.reports();
        let reports = mouse_reports(&sent);
        assert!(
            reports.last().is_some_and(|r| is_primary_drag_report(r)),
            "the primary-held drag is reported as an SGR drag report: {reports:?}"
        );
    }
}

#[cfg(test)]
mod unshown_pane_press_tests {
    //! A pane the frame did not run keeps no press records: its release cannot
    //! reach it, so a record would owe the program a release that no press of
    //! this gesture pairs with.

    use super::forget_presses_of_unshown_panes;
    use super::window_bench::detached_pane;
    use crate::gui::mouse::FreminalMousePosition;
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::Tab;
    use crate::gui::terminal::reported_presses::PressReport;
    use crate::gui::test_support::{gui_with_windows, pane_mut};
    use freminal_common::buffer_states::modes::mouse::{MouseEncoding, MouseTrack};
    use freminal_common::config::Config;
    use freminal_terminal_emulator::{io::InputEvent, snapshot::TerminalSnapshot};
    use freminal_windowing::WindowId;

    const SHOWN_RECT: egui::Rect =
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));

    /// Record a reported press and an override press in `pane_id`.
    fn hold_presses(gui: &mut crate::gui::FreminalGui, window_id: WindowId, pane_id: PaneId) {
        let view_state = &mut pane_mut(gui, window_id, pane_id).view_state;
        view_state
            .reported_presses
            .note_press(egui::PointerButton::Primary, PressReport::Reported);
        view_state
            .override_presses
            .record(egui::PointerButton::Middle);
    }

    fn holds_presses(
        gui: &mut crate::gui::FreminalGui,
        window_id: WindowId,
        pane_id: PaneId,
    ) -> bool {
        let view_state = &pane_mut(gui, window_id, pane_id).view_state;
        !view_state.reported_presses.is_empty() || view_state.override_presses.is_active()
    }

    #[test]
    fn a_pane_on_a_tab_that_is_not_shown_forgets_its_presses() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (on_tab_one, _rx) = panes[0][0].clone();
        hold_presses(&mut gui, window_id, on_tab_one);

        // Tab 2 becomes the shown tab, and the release lands there.
        let on_tab_two = PaneIdGenerator::new(100).next_id();
        let (pane, _rx_two) = detached_pane(on_tab_two);
        let win = gui.windows.get_mut(&window_id).expect("window exists");
        let tab_id = win.tabs.next_tab_id();
        win.tabs.add_tab(Tab::new(tab_id, pane));
        forget_presses_of_unshown_panes(&mut win.tabs, &[(on_tab_two, SHOWN_RECT)]);

        win.tabs.switch_to(0).expect("tab 1 exists");
        let view_state = &mut pane_mut(&mut gui, window_id, on_tab_one).view_state;
        assert_eq!(
            view_state
                .reported_presses
                .take_release(egui::PointerButton::Primary),
            PressReport::NotReported,
            "a lone release in the pane owes the program nothing"
        );
        assert!(!view_state.override_presses.is_active());
    }

    /// The pointer reports a pane has sent to its program.
    fn pointer_reports(rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<Vec<u8>> {
        rx.try_iter()
            .filter_map(|event| match event {
                InputEvent::PointerInput(bytes) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_pane_that_is_not_shown_sends_its_program_the_release_it_is_owed() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (on_tab_one, rx) = panes[0][0].clone();
        {
            let pane = pane_mut(&mut gui, window_id, on_tab_one);
            let mut snap = TerminalSnapshot::empty();
            snap.mouse_tracking = MouseTrack::XtMseAny;
            snap.mouse_encoding = MouseEncoding::Sgr;
            pane.arc_swap.store(std::sync::Arc::new(snap));
            pane.view_state
                .immediate_mouse_report
                .note_sent(FreminalMousePosition::new(2, 4));
            // The pointer left the pane while the press was held: the hover
            // baseline is gone, the program's last-seen position is not.
            pane.view_state.immediate_mouse_report.reset();
        }
        hold_presses(&mut gui, window_id, on_tab_one);
        let _ = pointer_reports(&rx);

        let on_tab_two = PaneIdGenerator::new(100).next_id();
        let (pane, _rx_two) = detached_pane(on_tab_two);
        let win = gui.windows.get_mut(&window_id).expect("window exists");
        let tab_id = win.tabs.next_tab_id();
        win.tabs.add_tab(Tab::new(tab_id, pane));
        forget_presses_of_unshown_panes(&mut win.tabs, &[(on_tab_two, SHOWN_RECT)]);

        assert_eq!(pointer_reports(&rx), vec![b"\x1b[<0;3;5m".to_vec()]);

        // The real release arriving later in the pane is unpaired.
        forget_presses_of_unshown_panes(&mut win.tabs, &[(on_tab_two, SHOWN_RECT)]);
        assert_eq!(pointer_reports(&rx), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_pane_a_zoom_hides_forgets_its_presses_and_the_shown_pane_keeps_its_own() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let (shown, _rx) = panes[0][0].clone();
        let hidden = PaneIdGenerator::new(100).next_id();
        let (pane_b, _rx_b) = detached_pane(hidden);
        let win = gui.windows.get_mut(&window_id).expect("window exists");
        win.tabs
            .active_tab_mut()
            .pane_tree
            .split_with_id(shown, SplitDirection::Horizontal, pane_b)
            .expect("the split succeeds");
        hold_presses(&mut gui, window_id, shown);
        hold_presses(&mut gui, window_id, hidden);

        let win = gui.windows.get_mut(&window_id).expect("window exists");
        forget_presses_of_unshown_panes(&mut win.tabs, &[(shown, SHOWN_RECT)]);

        assert!(
            holds_presses(&mut gui, window_id, shown),
            "a pane the frame ran keeps its records: its release is still coming"
        );
        assert!(!holds_presses(&mut gui, window_id, hidden));
    }
}

#[cfg(test)]
mod frameless_pass_tests {
    //! The work a window does when it is asked for frames and gets none: every
    //! test drives [`FreminalGui::run_frameless_pass`] without an egui frame.

    use crate::gui::chrome_damage::TabBarSample;
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::frame_drain::{
        CellPixels, DeadPaneOutcome, ViewportMemory, WindowFocus, drain_frame_window_commands,
    };
    use crate::gui::osc99::WindowMinimized;
    use crate::gui::pane_visibility::{self, PaneVisibility};
    use crate::gui::panes::{PaneId, PaneLife};
    use crate::gui::program_status_watch::refresh_program_status;
    use crate::gui::pty::CommandFinishedEvent;
    use crate::gui::test_support::{
        RecordingSink, WindowCommandFeed, feed_command_events, feed_window_commands,
        gui_with_windows, pane_mut,
    };
    use crate::gui::viewport_effects::{ViewportEffect, ViewportFacts};
    use crate::gui::{FreminalGui, app_impl::frameless_window_state};
    use crossbeam_channel::Receiver;
    use egui::ViewportCommand;
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::window_manipulation::WindowManipulation;
    use freminal_common::config::{Config, NotificationsConfig};
    use freminal_notify::{PlainNotification, PlainSink};
    use freminal_terminal_emulator::io::{GuiReply, InputEvent, WindowCommand, WindowStateReport};
    use freminal_windowing::{WindowFocusState, WindowGeometry, WindowId, WindowMinimizedState};
    use std::time::{Duration, Instant, SystemTime};

    const WINDOW: u64 = 1;

    fn window_id(n: u64) -> WindowId {
        WindowId::for_test(n)
    }

    /// The replies waiting on a pane's input channel, in order.
    fn replies(input_rx: &Receiver<InputEvent>) -> Vec<GuiReply> {
        input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::Reply(reply) => Some(reply),
                _ => None,
            })
            .collect()
    }

    /// One pass of window 1 with the given geometry, judged at `Instant::now()`.
    ///
    /// System notifications go nowhere: no test reaches the desktop
    /// notification service. [`pass_recording_notifications`] observes them.
    fn pass(
        gui: &mut FreminalGui,
        geometry: Option<WindowGeometry>,
        sink: &RecordingSink,
    ) -> DeadPaneOutcome {
        gui.run_frameless_pass(window_id(WINDOW), geometry, sink, Instant::now(), |_| {
            PlainSink::nowhere()
        })
    }

    /// [`pass`], with the system notifications the pass sent returned.
    fn pass_recording_notifications(
        gui: &mut FreminalGui,
        geometry: Option<WindowGeometry>,
        sink: &RecordingSink,
    ) -> Vec<PlainNotification> {
        let (system, recorder) = PlainSink::recording();
        gui.run_frameless_pass(window_id(WINDOW), geometry, sink, Instant::now(), |_| {
            system.clone()
        });
        recorder.taken()
    }

    /// A one-window app and the feed of its only pane's window commands.
    fn one_pane(config: &Config) -> (FreminalGui, Receiver<InputEvent>, WindowCommandFeed) {
        let (mut gui, mut panes) = gui_with_windows(config, &[1]);
        let (pane_id, input_rx) = panes.remove(0).remove(0);
        let feed = feed_window_commands(&mut gui, window_id(WINDOW), pane_id);
        (gui, input_rx, feed)
    }

    /// Facts as a frame would have read them: an 800x600 window at 2x with a
    /// known title.
    fn cached_facts() -> ViewportFacts {
        ViewportFacts {
            title: Some("cached title".to_owned()),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(10.0, 20.0),
                egui::vec2(800.0, 600.0),
            )),
            pixels_per_point: 2.0,
            ..ViewportFacts::unknown()
        }
    }

    fn set_cached_facts(gui: &mut FreminalGui, facts: ViewportFacts) {
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        win.last_viewport_facts = Some(facts);
    }

    #[test]
    fn queries_are_answered_from_the_cached_facts_without_a_frame() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        for command in [
            WindowManipulation::ReportTitle,
            WindowManipulation::ReportWindowSizeInPixels,
            WindowManipulation::ReportWindowState,
            WindowManipulation::QueryClipboard(
                freminal_common::buffer_states::window_manipulation::Osc52Selection::Clipboard,
                freminal_common::buffer_states::osc_terminator::OscTerminator::St,
            ),
        ] {
            feed.send(WindowCommand::Report(command));
        }

        let outcome = pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        assert_eq!(
            replies(&input_rx),
            vec![
                GuiReply::WindowTitle("cached title".to_owned()),
                GuiReply::WindowSizePixels {
                    height: 1200,
                    width: 1600
                },
                GuiReply::WindowState(WindowStateReport::Normal),
                GuiReply::Clipboard {
                    selection: "c".into(),
                    base64_payload: String::new(),
                    terminator: freminal_common::buffer_states::osc_terminator::OscTerminator::St,
                },
            ],
            "the clipboard read policy is off, so the payload is empty"
        );
    }

    #[test]
    fn the_windowing_layer_says_minimized_before_the_cached_facts_do() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Report(WindowManipulation::ReportWindowState));
        let geometry = WindowGeometry {
            minimized: WindowMinimizedState::Minimized,
            ..WindowGeometry::default()
        };

        pass(&mut gui, Some(geometry), &RecordingSink::default());

        assert_eq!(
            replies(&input_rx),
            vec![GuiReply::WindowState(WindowStateReport::Iconified)]
        );
    }

    #[test]
    fn a_query_stays_queued_until_the_window_has_had_a_frame() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        feed.send(WindowCommand::Report(
            WindowManipulation::ReportWindowSizeInPixels,
        ));
        feed.send(WindowCommand::Report(WindowManipulation::ReportTitle));

        // No frame has run, so there are no facts to answer from: a reply
        // would invent a window of size zero.
        pass(&mut gui, None, &RecordingSink::default());
        assert_eq!(replies(&input_rx), [], "nothing is answered from nothing");

        // The window's first frame has the facts and answers both, in order.
        let ctx = egui::Context::default();
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        let config = Config::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = drain_frame_window_commands(
                ui,
                ViewportMemory {
                    last_facts: &mut win.last_viewport_facts,
                    pending: &mut win.pending_viewport_effects,
                },
                &mut win.tabs,
                CellPixels {
                    width: 8,
                    height: 16,
                },
                WindowFocus::Focused,
                window_id(WINDOW),
                &config,
            );
        });
        full_output.textures_delta.clear();
        let answered = replies(&input_rx);
        assert!(
            matches!(
                answered.as_slice(),
                [
                    GuiReply::WindowSizePixels { .. },
                    GuiReply::WindowTitle(title)
                ] if title == "Freminal"
            ),
            "the frame answers what waited for it, in order: {answered:?}"
        );
        assert!(
            win.last_viewport_facts.is_some(),
            "the frame left its facts for the passes without one that follow"
        );
    }

    #[test]
    fn a_query_is_answered_by_a_pass_without_a_frame_once_a_frame_has_left_facts() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        feed.send(WindowCommand::Report(WindowManipulation::ReportTitle));
        pass(&mut gui, None, &RecordingSink::default());
        assert_eq!(replies(&input_rx), []);

        set_cached_facts(&mut gui, cached_facts());
        pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(
            replies(&input_rx),
            vec![GuiReply::WindowTitle("cached title".to_owned())]
        );
    }

    #[test]
    fn the_other_work_of_a_pass_still_runs_before_the_first_frame() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, _rx) = panes.remove(0).remove(0);
        pane_mut(&mut gui, window_id(WINDOW), pane_id).life = PaneLife::CloseRequested;

        let outcome = pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(
            outcome,
            DeadPaneOutcome::CloseWindow,
            "a window that never had a frame still closes when its shell ends"
        );
    }

    #[test]
    fn a_title_change_updates_the_tab_at_once_and_queues_its_viewport_effect() {
        let (mut gui, _input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("hello".to_owned()),
        ));

        pass(&mut gui, None, &RecordingSink::default());

        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.tabs
                .active_tab()
                .active_pane()
                .map(|p| p.title.as_str()),
            Some("hello")
        );
        assert_eq!(
            win.pending_viewport_effects.take(),
            vec![ViewportEffect::Command(ViewportCommand::Title(
                "hello".to_owned()
            ))],
            "egui's record of the title is brought in line by a frame"
        );
    }

    #[test]
    fn a_title_set_while_hidden_reaches_the_os_window_at_once_and_is_also_queued() {
        let (mut gui, _input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("first".to_owned()),
        ));
        feed.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("second".to_owned()),
        ));
        let host = RecordingSink::default();

        pass(&mut gui, None, &host);

        assert_eq!(
            host.titles(),
            vec![(window_id(WINDOW), "second".to_owned())],
            "the OS window shows the title that won, without waiting for a frame"
        );
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.pending_viewport_effects.take(),
            vec![
                ViewportEffect::Command(ViewportCommand::Title("first".to_owned())),
                ViewportEffect::Command(ViewportCommand::Title("second".to_owned())),
            ],
            "egui's record is still brought in line by the next frame"
        );
    }

    #[test]
    fn a_title_query_after_a_title_change_in_an_earlier_pass_answers_the_new_title() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("changed while hidden".to_owned()),
        ));
        feed.send(WindowCommand::Viewport(WindowManipulation::SetIconName(
            "icon changed while hidden".to_owned(),
        )));
        pass(&mut gui, None, &RecordingSink::default());

        feed.send(WindowCommand::Report(WindowManipulation::ReportTitle));
        feed.send(WindowCommand::Report(WindowManipulation::ReportIconLabel));
        pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(
            replies(&input_rx),
            vec![
                GuiReply::WindowTitle("changed while hidden".to_owned()),
                GuiReply::IconLabel("icon changed while hidden".to_owned()),
            ],
            "what the next frame would read back, not the pre-hide labels"
        );
    }

    #[test]
    fn a_bell_while_hidden_requests_attention_at_once_and_queues_nothing() {
        let (mut gui, _input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Viewport(WindowManipulation::Bell));
        let unfocused = WindowGeometry {
            focus: WindowFocusState::Unfocused,
            ..WindowGeometry::default()
        };
        let host = RecordingSink::default();

        pass(&mut gui, Some(unfocused), &host);

        assert_eq!(
            host.attention_requests(),
            vec![(window_id(WINDOW), egui::UserAttentionType::Informational)]
        );
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.pending_viewport_effects.take(),
            vec![],
            "attention asked for when the window is shown would be useless"
        );
    }

    #[test]
    fn queued_effects_keep_arrival_order() {
        let mut config = Config::default();
        config.security.allow_window_ops = true;
        let (mut gui, _input_rx, feed) = one_pane(&config);
        set_cached_facts(&mut gui, cached_facts());
        for command in [
            WindowManipulation::SetTitleBarText("a".to_owned()),
            WindowManipulation::MinimizeWindow,
            WindowManipulation::SetTitleBarText("b".to_owned()),
            WindowManipulation::ToggleFullScreen,
        ] {
            feed.send(WindowCommand::Viewport(command));
        }

        pass(&mut gui, None, &RecordingSink::default());

        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.pending_viewport_effects.take(),
            vec![
                ViewportEffect::Command(ViewportCommand::Title("a".to_owned())),
                ViewportEffect::Command(ViewportCommand::Minimized(true)),
                ViewportEffect::Command(ViewportCommand::Title("b".to_owned())),
                ViewportEffect::ToggleFullscreen,
            ]
        );
    }

    #[test]
    fn the_pending_effects_never_grow_past_their_cap() {
        use crate::gui::viewport_effects::MAX_PENDING_VIEWPORT_EFFECTS;
        let (mut gui, _input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        // Passes without a frame, each draining a few titles, for far longer
        // than the cap allows.
        for round in 0..(MAX_PENDING_VIEWPORT_EFFECTS / 4) {
            for n in 0..8 {
                feed.send(WindowCommand::Viewport(
                    WindowManipulation::SetTitleBarText(format!("{round}-{n}")),
                ));
            }
            pass(&mut gui, None, &RecordingSink::default());
        }

        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.pending_viewport_effects.len(),
            MAX_PENDING_VIEWPORT_EFFECTS
        );
        assert!(win.pending_viewport_effects.dropped() > 0);
        let last_round = MAX_PENDING_VIEWPORT_EFFECTS / 4 - 1;
        assert_eq!(
            win.pending_viewport_effects.take().last(),
            Some(&ViewportEffect::Command(ViewportCommand::Title(format!(
                "{last_round}-7"
            )))),
            "the newest title is the one that is kept"
        );
    }

    #[test]
    fn a_dead_last_pane_asks_for_the_window_to_close() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, _rx) = panes.remove(0).remove(0);
        pane_mut(&mut gui, window_id(WINDOW), pane_id).life = PaneLife::CloseRequested;

        let outcome = pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(outcome, DeadPaneOutcome::CloseWindow);
        assert!(
            gui.windows.contains_key(&window_id(WINDOW)),
            "the state is back in the map for the close the caller requests to resolve"
        );
    }

    #[test]
    fn a_dead_pane_that_is_not_the_last_closes_without_closing_the_window() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[2]);
        let (second_pane, _rx) = panes.remove(0).remove(1);
        pane_mut(&mut gui, window_id(WINDOW), second_pane).life = PaneLife::CloseRequested;

        let outcome = pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        let Some(win) = gui.windows.get(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(win.tabs.tab_count(), 1, "the dead pane's tab is gone");
    }

    fn finished_block() -> CommandBlock {
        let executed = SystemTime::now();
        CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::ZERO,
            command_start_row: Some(RowNumber::new(0)),
            output_start_row: Some(RowNumber::new(0)),
            end_row: Some(RowNumber::new(1)),
            exit_code: Some(0),
            cwd: None,
            started_at: executed,
            executed_at: Some(executed),
            finished_at: Some(executed + Duration::from_secs(30)),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    /// A one-pane app whose default routing sends a finished command to a toast
    /// only while the window is focused, with one finished command waiting.
    fn one_finished_command() -> FreminalGui {
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                on_command_finished: true,
                command_finished_threshold_secs: 1.0,
                ..NotificationsConfig::default()
            },
            ..Config::default()
        };
        let (mut gui, mut panes) = gui_with_windows(&config, &[1]);
        let (pane_id, _rx) = panes.remove(0).remove(0);
        let tx = feed_command_events(&mut gui, window_id(WINDOW), pane_id);
        tx.send(CommandFinishedEvent {
            pane_id: 0,
            block: finished_block(),
            command_text: None,
        })
        .expect("the channel is open");
        // The last frame saw the window focused.
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        win.prev_window_focused = true;
        gui
    }

    fn toast_count(gui: &FreminalGui) -> usize {
        gui.toasts.borrow().len()
    }

    #[test]
    fn a_finished_command_routes_as_unfocused_when_the_windowing_layer_says_so() {
        let mut gui = one_finished_command();
        let unfocused = WindowGeometry {
            focus: WindowFocusState::Unfocused,
            ..WindowGeometry::default()
        };

        let system =
            pass_recording_notifications(&mut gui, Some(unfocused), &RecordingSink::default());

        assert_eq!(
            system.len(),
            1,
            "an unfocused window sends one desktop notification, although the \
             last frame saw it focused"
        );
        assert_eq!(toast_count(&gui), 0, "and shows no in-window toast");
    }

    #[test]
    fn a_finished_command_routes_as_focused_when_the_windowing_layer_says_so() {
        let mut gui = one_finished_command();
        let focused = WindowGeometry {
            focus: WindowFocusState::Focused,
            ..WindowGeometry::default()
        };

        let system =
            pass_recording_notifications(&mut gui, Some(focused), &RecordingSink::default());

        assert_eq!(toast_count(&gui), 1, "a focused window shows the toast");
        assert_eq!(system, [], "and sends no desktop notification");
    }

    #[test]
    fn unknown_focus_falls_back_to_the_last_frame() {
        let mut gui = one_finished_command();

        let system = pass_recording_notifications(&mut gui, None, &RecordingSink::default());

        assert_eq!(
            toast_count(&gui),
            1,
            "the last frame saw the window focused and nothing says otherwise"
        );
        assert_eq!(system, []);
    }

    /// A `blocked` program-status record from `cargo`.
    fn blocked_record() -> freminal_terminal_emulator::snapshot::ProgramStatusEntry {
        use freminal_common::buffer_states::program_status::{
            ProgramStatusApp, Progress, ReportedState,
        };
        let mut record = crate::gui::test_support::status_entry(
            ReportedState::Blocked {
                kind: None,
                progress: Progress::Indeterminate,
            },
            1,
        );
        record.app = ProgramStatusApp::parse(b"cargo");
        record
    }

    /// An app with `tab_counts` tabs whose notifications are enabled at their
    /// default routing, and the ids of the panes of window 1.
    fn program_status_app(tab_counts: &[u64]) -> (FreminalGui, Vec<PaneId>) {
        let config = Config {
            notifications: NotificationsConfig {
                enabled: true,
                ..NotificationsConfig::default()
            },
            ..Config::default()
        };
        let (mut gui, mut panes) = gui_with_windows(&config, tab_counts);
        let ids = panes.remove(0).into_iter().map(|(id, _rx)| id).collect();
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        win.prev_window_focused = true;
        // The last frame's attention commands saw it focused too.
        win.attention_focus.step(
            WindowFocus::Focused,
            crate::gui::program_status_watch::ProgramStatusAttentionRequest::NotNeeded,
        );
        (gui, ids)
    }

    #[test]
    fn a_frameless_pass_withdraws_the_hint_it_raised_when_focus_returns() {
        let (mut gui, ids) = program_status_app(&[1]);
        crate::gui::test_support::publish_program_status(
            pane_mut(&mut gui, window_id(WINDOW), ids[0]),
            vec![blocked_record()],
        );
        let host = RecordingSink::default();
        let unfocused = WindowGeometry {
            focus: WindowFocusState::Unfocused,
            ..WindowGeometry::default()
        };

        pass_recording_notifications(&mut gui, Some(unfocused), &host);

        assert_eq!(
            host.attention_requests(),
            vec![(window_id(WINDOW), egui::UserAttentionType::Informational)]
        );
        let Some(win) = gui.windows.get(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.attention_focus.last(),
            WindowFocus::Unfocused,
            "the loss the pass saw is recorded"
        );

        let focused = WindowGeometry {
            focus: WindowFocusState::Focused,
            ..WindowGeometry::default()
        };
        pass_recording_notifications(&mut gui, Some(focused), &host);

        assert_eq!(
            host.attention_requests(),
            vec![
                (window_id(WINDOW), egui::UserAttentionType::Informational),
                (window_id(WINDOW), egui::UserAttentionType::Reset),
            ]
        );
    }

    #[test]
    fn a_withheld_window_notifies_and_asks_for_attention_about_a_blocked_program() {
        let (mut gui, ids) = program_status_app(&[1]);
        crate::gui::test_support::publish_program_status(
            pane_mut(&mut gui, window_id(WINDOW), ids[0]),
            vec![blocked_record()],
        );
        let unfocused = WindowGeometry {
            focus: WindowFocusState::Unfocused,
            ..WindowGeometry::default()
        };
        let host = RecordingSink::default();

        let system = pass_recording_notifications(&mut gui, Some(unfocused), &host);

        assert_eq!(system.len(), 1);
        assert_eq!(system[0].summary, "cargo: waiting for you");
        assert_eq!(system[0].body, "In tab 1, pane 1");
        assert_eq!(
            host.attention_requests(),
            vec![(window_id(WINDOW), egui::UserAttentionType::Informational)]
        );
    }

    #[test]
    fn a_background_tab_of_a_focused_window_toasts_without_asking_for_attention() {
        // The fixture leaves the last tab added active, so the first tab's pane
        // is the one in the background.
        let (mut gui, ids) = program_status_app(&[2]);
        crate::gui::test_support::publish_program_status(
            pane_mut(&mut gui, window_id(WINDOW), ids[0]),
            vec![blocked_record()],
        );
        let focused = WindowGeometry {
            focus: WindowFocusState::Focused,
            ..WindowGeometry::default()
        };
        let host = RecordingSink::default();

        let system = pass_recording_notifications(&mut gui, Some(focused), &host);

        assert_eq!(system, []);
        assert_eq!(toast_count(&gui), 1);
        assert_eq!(host.attention_requests(), vec![]);
    }

    #[test]
    fn the_focused_pane_of_a_focused_window_is_left_alone() {
        let (mut gui, ids) = program_status_app(&[1]);
        crate::gui::test_support::publish_program_status(
            pane_mut(&mut gui, window_id(WINDOW), ids[0]),
            vec![blocked_record()],
        );
        let focused = WindowGeometry {
            focus: WindowFocusState::Focused,
            ..WindowGeometry::default()
        };
        let host = RecordingSink::default();

        let system = pass_recording_notifications(&mut gui, Some(focused), &host);

        assert_eq!(system, []);
        assert_eq!(toast_count(&gui), 0);
        assert_eq!(host.attention_requests(), vec![]);
    }

    use freminal_common::keybindings::KeyAction;
    use freminal_windowing::{KeypadKeyUse, PasteKeyUse};

    /// What the app wants of a paste press, under `keybindings`.
    fn paste_key_use_of(
        gui: &FreminalGui,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) -> PasteKeyUse {
        freminal_windowing::App::paste_key_use(gui, window_id(WINDOW), key, modifiers)
    }

    const CMD: egui::Modifiers = egui::Modifiers {
        mac_cmd: true,
        command: true,
        ..egui::Modifiers::NONE
    };

    const CMD_SHIFT: egui::Modifiers = egui::Modifiers { shift: true, ..CMD };

    #[test]
    fn the_app_claims_a_paste_press_only_when_something_is_bound_to_it() {
        let (gui, _input_rx, _feed) = one_pane(&Config::default());
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::V, CMD),
            PasteKeyUse::Paste
        );
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::Insert, egui::Modifiers::SHIFT),
            PasteKeyUse::Paste
        );
        // The default paste shortcut, with Cmd counting as Ctrl.
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::V, CMD_SHIFT),
            PasteKeyUse::Key
        );

        let moved = Config::from_toml_str(
            "[keybindings]\npaste = \"Ctrl+Alt+F12\"\nnew_tab = \"Ctrl+V\"\n\
             close_tab = \"Shift+Insert\"\n",
        )
        .expect("config loads");
        let (gui, _input_rx, _feed) = one_pane(&moved);
        assert_eq!(paste_key_use_of(&gui, egui::Key::V, CMD), PasteKeyUse::Key);
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::Insert, egui::Modifiers::SHIFT),
            PasteKeyUse::Key
        );
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::V, CMD_SHIFT),
            PasteKeyUse::Paste
        );
    }

    #[test]
    fn the_settings_window_claims_a_paste_press_while_it_records() {
        let (mut gui, _input_rx, _feed) = one_pane(&Config::default());
        gui.settings_modal.start_recording(KeyAction::NewTab);
        // The recording is the Settings window's, not this one's.
        assert_eq!(
            paste_key_use_of(&gui, egui::Key::V, CMD),
            PasteKeyUse::Paste
        );

        gui.settings_window_id = Some(window_id(WINDOW));
        assert_eq!(paste_key_use_of(&gui, egui::Key::V, CMD), PasteKeyUse::Key);
    }

    /// What the app wants of a keypad press in the window.
    fn keypad_key_use_of(gui: &FreminalGui) -> KeypadKeyUse {
        let ctx = egui::Context::default();
        freminal_windowing::App::keypad_key_use(gui, window_id(WINDOW), &ctx)
    }

    #[test]
    fn a_keypad_press_is_the_terminals_until_a_dialog_opens() {
        let (mut gui, _input_rx, _feed) = one_pane(&Config::default());
        let _ = gui.welcome.dismiss();
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Raw);
        gui.about_window_open = true;
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Interface);
    }

    #[test]
    fn the_settings_window_takes_the_keypad_except_while_it_records() {
        let (mut gui, _input_rx, _feed) = one_pane(&Config::default());
        let _ = gui.welcome.dismiss();
        gui.settings_modal.start_recording(KeyAction::NewTab);
        gui.settings_window_id = Some(window_id(WINDOW));
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Raw);

        // The recording is still there, but this tab neither shows nor feeds it.
        gui.settings_modal
            .set_active_tab(crate::gui::settings::SettingsTab::Font);
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Interface);

        gui.settings_modal = crate::gui::SettingsModal::new(None);
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Interface);
    }

    #[test]
    fn a_keypad_press_in_an_unknown_window_is_raw() {
        let (mut gui, _input_rx, _feed) = one_pane(&Config::default());
        gui.windows.clear();
        assert_eq!(keypad_key_use_of(&gui), KeypadKeyUse::Raw);
    }

    #[test]
    fn the_settings_window_has_nothing_to_do_when_its_frame_is_withheld() {
        let (mut gui, input_rx, feed) = one_pane(&Config::default());
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Report(WindowManipulation::ReportTitle));
        gui.settings_window_id = Some(window_id(WINDOW));
        let host = RecordingSink::default();

        gui.withheld_frame_pass(window_id(WINDOW), None, &host, Instant::now(), |_| {
            PlainSink::nowhere()
        });

        assert_eq!(replies(&input_rx), [], "its commands are not drained");
        assert_eq!(host.close_requests(), []);
    }

    #[test]
    fn a_withheld_frame_pass_asks_the_host_to_close_a_window_whose_last_pane_died() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, _rx) = panes.remove(0).remove(0);
        pane_mut(&mut gui, window_id(WINDOW), pane_id).life = PaneLife::CloseRequested;
        let host = RecordingSink::default();

        gui.withheld_frame_pass(window_id(WINDOW), None, &host, Instant::now(), |_| {
            PlainSink::nowhere()
        });

        assert_eq!(
            host.close_requests(),
            [window_id(WINDOW)],
            "a close request, so the app's close guards and auto-save run"
        );
    }

    #[test]
    fn a_withheld_frame_pass_asks_for_no_close_while_a_pane_is_alive() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let host = RecordingSink::default();

        gui.withheld_frame_pass(window_id(WINDOW), None, &host, Instant::now(), |_| {
            PlainSink::nowhere()
        });

        assert_eq!(host.close_requests(), []);
    }

    #[test]
    fn window_state_prefers_live_values_and_falls_back_to_the_cache() {
        let live = WindowGeometry {
            focus: WindowFocusState::Unfocused,
            minimized: WindowMinimizedState::NotMinimized,
            ..WindowGeometry::default()
        };
        assert_eq!(
            frameless_window_state(
                Some(live),
                WindowFocus::Focused,
                Some(WindowMinimized::Minimized)
            ),
            (WindowFocus::Unfocused, WindowMinimized::Restored)
        );
        let minimized = WindowGeometry {
            focus: WindowFocusState::Focused,
            minimized: WindowMinimizedState::Minimized,
            ..WindowGeometry::default()
        };
        assert_eq!(
            frameless_window_state(Some(minimized), WindowFocus::Unfocused, None),
            (WindowFocus::Focused, WindowMinimized::Minimized)
        );
        for geometry in [None, Some(WindowGeometry::default())] {
            assert_eq!(
                frameless_window_state(
                    geometry,
                    WindowFocus::Unfocused,
                    Some(WindowMinimized::Minimized)
                ),
                (WindowFocus::Unfocused, WindowMinimized::Minimized),
                "nothing live: the cache stands in"
            );
            assert_eq!(
                frameless_window_state(geometry, WindowFocus::Focused, None),
                (WindowFocus::Focused, WindowMinimized::Restored),
                "no cache either: focused, not minimized"
            );
        }
    }

    /// Make the tab bar the last frame drew match the window's tabs, so a pass
    /// that changes nothing owes no frame.
    fn settle_tab_bar(gui: &mut FreminalGui) {
        let policy = gui.config.tab_title.policy;
        let separator = gui.config.tab_title.separator.clone();
        let Some(win) = gui.windows.get_mut(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        let look = refresh_program_status(&mut win.tabs);
        win.prev_chrome_tab_snapshot.tab_bar = TabBarSample::sample(
            &win.tabs,
            policy,
            &separator,
            crate::gui::chrome_damage::PasswordIndicator::Enabled,
            &look,
        );
    }

    #[test]
    fn a_pass_that_changes_nothing_owes_no_frame_and_wakes_nobody() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1, 1]);
        let _ = panes.remove(0);
        settle_tab_bar(&mut gui);
        let sink = RecordingSink::default();

        for _ in 0..3 {
            pass(&mut gui, None, &sink);
        }

        assert_eq!(sink.requests(), [], "no repaint request at all");
        let Some(win) = gui.windows.get(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(win.follow_up, FollowUpFrame::NotNeeded);
    }

    /// The visibility of the first pane of tab `index` of window 1.
    fn tab_visibility(gui: &FreminalGui, index: usize) -> PaneVisibility {
        gui.windows
            .get(&window_id(WINDOW))
            .and_then(|win| win.tabs.iter().nth(index))
            .and_then(|tab| tab.active_pane())
            .map_or_else(
                || panic!("tab {index} of window {WINDOW} has a pane"),
                |pane| pane.visibility.get(),
            )
    }

    /// Closing the active tab makes a hidden tab the shown one. Its panes must
    /// be recorded `Shown` by the pass that closed the tab, not at the end of a
    /// later frame: a publish that skipped its wake while they were `Hidden`
    /// is otherwise only seen by a frame that nothing asks for.
    #[test]
    fn closing_the_active_tab_marks_the_revealed_tab_shown() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[2]);
        let window_panes = panes.remove(0);
        let [(_background_pane, _bg_rx), (active_pane, _active_rx)] = &window_panes[..] else {
            panic!("window {WINDOW} has two tabs of one pane");
        };
        // Tab 1 is the active tab, tab 0 is in the background.
        let _ = pane_visibility::sync(&gui.windows[&window_id(WINDOW)].tabs);
        assert_eq!(tab_visibility(&gui, 0), PaneVisibility::Hidden);
        assert_eq!(tab_visibility(&gui, 1), PaneVisibility::Shown);

        pane_mut(&mut gui, window_id(WINDOW), *active_pane).life = PaneLife::CloseRequested;
        let outcome = pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        assert_eq!(
            tab_visibility(&gui, 0),
            PaneVisibility::Shown,
            "the revealed tab's pane is shown before any frame loads its snapshot"
        );
    }

    #[test]
    fn a_tab_title_change_owes_a_frame_but_requests_no_repaint_of_its_own_window() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, _rx) = panes.remove(0).remove(0);
        let feed = feed_window_commands(&mut gui, window_id(WINDOW), pane_id);
        set_cached_facts(&mut gui, cached_facts());
        settle_tab_bar(&mut gui);
        feed.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("new".to_owned()),
        ));
        let sink = RecordingSink::default();

        pass(&mut gui, None, &sink);

        let Some(win) = gui.windows.get(&window_id(WINDOW)) else {
            panic!("window {WINDOW} exists");
        };
        assert_eq!(
            win.follow_up,
            FollowUpFrame::Needed,
            "the tab bar must be redrawn by the next real frame"
        );
        assert_eq!(
            sink.requests(),
            [],
            "a repaint request for a window that gets no frames would only re-arm the watchdog"
        );
    }

    #[test]
    fn a_toast_wakes_the_other_windows_once_and_never_this_one() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
        gui.push_info_toast("hello", None);
        let sink = RecordingSink::default();

        pass(&mut gui, None, &sink);
        assert_eq!(
            sink.requests(),
            [window_id(2)],
            "the window that is not withheld shows the toast; this one is not woken"
        );

        // The change was consumed: a pass that pushes nothing wakes nobody.
        pass(&mut gui, None, &sink);
        assert_eq!(sink.requests(), [window_id(2)]);
    }

    #[test]
    fn a_pass_for_a_window_that_is_gone_does_nothing() {
        let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
        let sink = RecordingSink::default();

        let outcome = gui.run_frameless_pass(window_id(9), None, &sink, Instant::now(), |_| {
            PlainSink::nowhere()
        });

        assert_eq!(outcome, DeadPaneOutcome::Continue);
        assert_eq!(sink.requests(), []);
    }

    /// A window that is hidden or minimised runs only the frameless pass. Its
    /// pane's emulator still reflows when the window resizes, so the pass must
    /// move the pane's anchors onto their text and acknowledge the reflow.
    #[test]
    fn a_window_without_frames_still_follows_its_reflows() {
        use crate::gui::view_state::{LogicalCell, SelectionState};
        use freminal_terminal_emulator::interface::TerminalEmulator;
        use freminal_terminal_emulator::io::SelectionShape;

        // 36 characters: one row at 40 columns, two at 20.
        let line = |n: usize| format!("L{n:03}abcdefghijklmnopqrstuvwxyz012345");
        let first_row_of = |emu: &TerminalEmulator,
                            snap: &freminal_terminal_emulator::snapshot::TerminalSnapshot,
                            n: usize| {
            let label = format!("L{n:03}");
            (0..snap.total_rows)
                .map(|index| snap.row_number_at(index))
                .find(|&row| {
                    emu.extract_selection_text(row, 0, row, 3, SelectionShape::Linear) == label
                })
                .unwrap_or_else(|| panic!("no row holds {label}"))
        };

        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[1]);
        let (pane_id, input_rx) = panes.remove(0).remove(0);
        let (mut emu, _pty_write_rx) = TerminalEmulator::new_headless(None);
        emu.handle_resize_event(40, 10, 8, 16);
        for n in 0..30 {
            emu.handle_incoming_data(format!("{}\r\n", line(n)).as_bytes());
        }

        // The pane holds a selection on character 30 of line 20, up to date
        // with the 40-column buffer.
        let before = emu.build_snapshot();
        let held = LogicalCell {
            row: first_row_of(&emu, &before, 20),
            col: 30,
        };
        {
            let pane = pane_mut(&mut gui, window_id(WINDOW), pane_id);
            pane.view_state.applied_reflow = before.reflow_latest;
            pane.view_state.selection = SelectionState {
                anchor: Some(held),
                end: Some(held),
                ..SelectionState::default()
            };
        }

        // The window is withheld; the pane narrows and publishes the reflow.
        emu.handle_resize_event(20, 10, 8, 16);
        let after = emu.build_snapshot();
        let latest = after.reflow_latest;
        assert!(latest > before.reflow_latest, "fixture: a reflow");
        pane_mut(&mut gui, window_id(WINDOW), pane_id)
            .arc_swap
            .store(std::sync::Arc::new(after.clone()));

        pass(&mut gui, None, &RecordingSink::default());

        // Character 30 of a 36-character line is column 10 of its second row.
        let expected = LogicalCell {
            row: first_row_of(&emu, &after, 20).saturating_add(1),
            col: 10,
        };
        let pane = pane_mut(&mut gui, window_id(WINDOW), pane_id);
        assert_eq!(pane.view_state.applied_reflow, latest);
        assert_eq!(pane.view_state.selection.anchor, Some(expected));
        assert_eq!(pane.view_state.selection.end, Some(expected));
        assert_eq!(
            emu.extract_selection_text(
                expected.row,
                expected.col,
                expected.row,
                expected.col,
                SelectionShape::Linear
            ),
            "0",
            "the selection is on the text it was made on"
        );
        let acknowledged: Vec<_> = input_rx
            .try_iter()
            .filter_map(|event| match event {
                InputEvent::ReflowApplied(generation) => Some(generation),
                _ => None,
            })
            .collect();
        assert_eq!(acknowledged, [latest]);
    }

    #[test]
    fn replies_go_to_the_pane_that_asked() {
        let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[2]);
        let first: (PaneId, Receiver<InputEvent>) = panes.remove(0).remove(0);
        let feed = feed_window_commands(&mut gui, window_id(WINDOW), first.0);
        set_cached_facts(&mut gui, cached_facts());
        feed.send(WindowCommand::Report(WindowManipulation::ReportTitle));

        pass(&mut gui, None, &RecordingSink::default());

        assert_eq!(
            replies(&first.1),
            vec![GuiReply::WindowTitle("cached title".to_owned())]
        );
    }
}
