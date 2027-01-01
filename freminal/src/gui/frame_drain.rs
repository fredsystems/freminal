// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-frame pane-event draining.
//!
//! Everything in this module runs once per frame and walks `win.tabs` (or a
//! `TabManager` slice of it) to drain a channel and stage the results for
//! later handling: [`drain_command_finished_events`] drains
//! `command_event_rx`, [`process_dead_panes`] drains `pty_dead_rx`, and
//! [`drain_window_manipulation_commands`] drains `window_cmd_rx`. That is
//! one coherent concept — "per-frame pane-event draining" — even though
//! each drain was extracted from `App::update` separately.
//!
//! This is a **pure move**: no logic changed, no test assertion changed,
//! and the test count is identical to before the move. See
//! `Documents/DESIGN_DECISIONS.md`, "Orchestration Extraction" /
//! "Extraction that does not relocate makes the file bigger" for the rationale that motivated it.
//!
//! [`FreminalGui::route_window_manipulation_events`] (`app_impl.rs`)
//! deliberately stays behind: it takes `&self` and touches enough
//! `FreminalGui` fields (`toasts`, `config`, `osc99_icon_cache`,
//! `osc99_registry`, plus the `route_freminal_toast` method) that converting it
//! to a free function taking explicit references would either balloon the
//! signature or require threading `&FreminalGui` through anyway, which
//! defeats the point. `WindowManipulationEvents` (the struct it reads) and
//! `drain_window_manipulation_commands` (the drain that produces it) still
//! move here, since a struct is not "trait-impl-shaped" and only their
//! *fields'* visibility needed to widen (to `pub(super)`) for the
//! cross-module read.
//!
//! ## What deliberately does NOT live here
//!
//! `stage_frame_damage` / `FrameDamageInputs` / `FrameDamageObservations`
//! and `stage_chrome_signals` / `ChromeSignalInputs`
//! stay in `app_impl.rs`. They are frame-damage/chrome-signal
//! *staging* — deciding what changed and packaging it for a downstream
//! decision — not channel draining, and they do not walk `win.tabs` to
//! drain anything. Folding them in here merely because they are also
//! per-frame `central_body` helpers would turn this module into a
//! grab-bag instead of the one real concept above.

use freminal_common::config::{BellConfig, Config, NotificationsConfig, TabTitleConfig};
use freminal_notify::PlainSink;
use freminal_terminal_emulator::io::InputEvent;
use freminal_windowing::WindowId;
use tracing::{error, trace};

use super::actions::TabCloseActivation;
use super::consent::ConsentOrigin;
use super::osc99::{
    Osc99Origin, Osc99PaneContext, Osc99PaneState, Osc99Request, PaneActivity, TabActivity,
    WindowMinimized, ZoomOcclusion,
};
use super::panes::{self, PaneId};
use super::program_status_watch::ProgramStatusAttentionRequest;
use super::pty::CommandText;
use super::restored_session::RestoredSession;
use super::tabs::TabManager;
use super::viewport_effects::{PendingViewportEffects, ViewportEffect, ViewportFacts};
use super::window::PerWindowState;
use super::{rendering, toast};

/// Whether the OS window that owns the terminal surface has input focus
/// this frame, for command-finished notification routing.
///
/// Named per `freminal-state-representation`: this value crosses the call
/// boundary into [`drain_command_finished_events`], so a bare `bool`
/// parameter is disallowed even though the value has exactly two states.
/// [`crate::gui::notifications::NotificationRouter::route`] itself still
/// takes a `bool`, so call sites inside
/// `drain_command_finished_events` and (across the module boundary)
/// `FreminalGui::route_window_manipulation_events` convert back via
/// [`Self::is_focused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowFocus {
    /// The window has input focus this frame.
    Focused,
    /// The window does not have input focus this frame.
    Unfocused,
}

impl WindowFocus {
    /// Build from the raw `bool` read off `egui::InputState::focused`.
    pub(super) const fn from_bool(focused: bool) -> Self {
        if focused {
            Self::Focused
        } else {
            Self::Unfocused
        }
    }

    /// The `bool` form expected by `NotificationRouter::route`.
    pub(super) const fn is_focused(self) -> bool {
        matches!(self, Self::Focused)
    }
}

/// Whether to withdraw the window's request for the user's attention this
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttentionOnFocus {
    /// The window just gained focus: send the reset request.
    Clear,
    /// Focus did not move from unfocused to focused: send nothing.
    Keep,
}

impl AttentionOnFocus {
    /// Decide from the previous and current frame's focus.
    ///
    /// winit's `Window::request_user_attention` documents that on X11 a
    /// request "must be manually cleared"; clearing on every focus gain,
    /// whatever raised the request, covers it. Clearing is harmless when
    /// nothing is pending: Windows stops flashing, and macOS and Wayland
    /// ignore the reset (winit documents it as having no effect there).
    pub(super) const fn on_focus_change(previous: WindowFocus, current: WindowFocus) -> Self {
        match (previous, current) {
            (WindowFocus::Unfocused, WindowFocus::Focused) => Self::Clear,
            _ => Self::Keep,
        }
    }
}

/// Whether the frame asks the window manager for the user's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttentionRequest {
    /// Ask, at the informational level.
    Informational,
    /// Ask for nothing.
    Nothing,
}

/// The attention commands one frame sends, in the order it sends them: the
/// reset first, then the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FrameAttention {
    /// Whether to withdraw the pending request first.
    pub(super) reset: AttentionOnFocus,
    /// Whether to raise a new one afterwards.
    pub(super) request: AttentionRequest,
}

impl FrameAttention {
    /// Decide from the focus of the previous and current frame and what the
    /// program-status drain asked for this frame.
    ///
    /// The drain only asks while the window is out of the user's sight
    /// (unfocused or minimised), and it runs after the focus is known, so a
    /// focused, restored window gets `NotNeeded`. A window that gains focus
    /// while still minimised can get both: the reset goes out first and the
    /// request after it, so the new request stands.
    pub(super) const fn decide(
        previous: WindowFocus,
        current: WindowFocus,
        program_status: ProgramStatusAttentionRequest,
    ) -> Self {
        Self {
            reset: AttentionOnFocus::on_focus_change(previous, current),
            request: match program_status {
                ProgramStatusAttentionRequest::Requested => AttentionRequest::Informational,
                ProgramStatusAttentionRequest::NotNeeded => AttentionRequest::Nothing,
            },
        }
    }
}

/// The focus the attention commands of a window last saw.
///
/// Both the frame and the frameless pass step it, so a focus change is seen
/// once, by whichever pass sees it first, and the reset of a gain is not
/// skipped because the other pass already recorded the loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AttentionFocusTracker {
    last: WindowFocus,
}

impl AttentionFocusTracker {
    /// A tracker that has seen the window unfocused, as before any frame.
    pub(super) const fn new() -> Self {
        Self {
            last: WindowFocus::Unfocused,
        }
    }

    /// The focus last recorded.
    #[cfg(test)]
    pub(super) const fn last(self) -> WindowFocus {
        self.last
    }

    /// Decide the commands for `current` against the recorded focus, then
    /// record `current`.
    pub(super) const fn step(
        &mut self,
        current: WindowFocus,
        program_status: ProgramStatusAttentionRequest,
    ) -> FrameAttention {
        let attention = FrameAttention::decide(self.last, current, program_status);
        self.last = current;
        attention
    }
}

/// Outcome of [`process_dead_panes`]'s PTY-death poll for one frame.
///
/// Named per `freminal-state-representation`: `process_dead_panes` has no
/// access to `self.windows` or `ctx`, so it cannot itself close the OS
/// window when a dead pane empties the window's last tab. It hands that
/// decision back to the caller as a named enum rather than a bare `bool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeadPaneOutcome {
    /// The window stays: no dead pane emptied its last tab, or one did and a
    /// question about closing the window waits for an answer. `update`
    /// continues processing the frame as normal, which draws that question.
    Continue,
    /// The last pane in the window's last tab died, and the window itself
    /// must now close. The caller owns `self.windows` and `ctx`, so it must
    /// reinsert `win` into `self.windows` and issue `ViewportCommand::Close`
    /// before returning — `process_dead_panes` touches neither.
    CloseWindow,
}

/// The window [`drain_command_finished_events`] runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DrainedWindow {
    /// Which window it is.
    pub(super) id: WindowId,
    /// Whether it has the keyboard focus.
    pub(super) focus: WindowFocus,
}

/// Drain `CommandFinishedEvent`s from every pane's `command_event_rx`,
/// append each finished block to its owning pane's `recent_commands` ring,
/// flag non-active tabs that received an event, ring the bell
/// when `[bell] on_command_finished` is set, and route any
/// resulting command-finished notifications.
///
/// Extracted from `App::update` as a zero-egui helper: the
/// only egui touch in the original inline block —
/// `ctx.input(|i| i.focused)` — is hoisted to the caller and passed in as
/// part of `window`.
///
/// `system_notifications` makes the [`PlainSink`] that says where a
/// system (desktop) notification goes to be shown. It is called at most once,
/// and only when there is a command-finished notification to route, so a frame
/// with none never touches the notification service.
///
/// The notification routing pass deliberately stays inside this function,
/// running *after* the per-tab drain loop over `tabs` and never
/// interleaved with it: `toasts` needs a mutable borrow that must not
/// overlap the loop's mutable borrow of `tabs`. Do not reorder the two
/// phases or interleave routing into the loop.
pub(super) fn drain_command_finished_events(
    tabs: &mut TabManager,
    tab_title: &TabTitleConfig,
    notifications_config: &NotificationsConfig,
    bell_config: &BellConfig,
    window: DrainedWindow,
    toasts: &std::cell::RefCell<toast::ToastStack>,
    system_notifications: impl FnOnce() -> PlainSink,
) {
    let active_tab_idx = tabs.active_index();
    let mut command_notifications: Vec<crate::gui::notifications::NotificationRequest> = Vec::new();

    for (tab_idx, tab) in tabs.iter_mut().enumerate() {
        let mut tab_received_event = false;
        // Resolve the tab display name up front: `iter_panes_mut` borrows
        // `tab` mutably, so `display_name` cannot be called inside the
        // inner loop. Used for the `{tab_name}` notification template
        // token.
        let tab_name = tab
            .display_name(tab_title.policy, &tab_title.separator)
            .into_owned();
        if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
            for pane in panes {
                while let Ok(event) = pane.command_event_rx.try_recv() {
                    // Used by the Quick Command History Palette to replay
                    // live entries. A command whose text could not be read
                    // is absent from that half of the palette.
                    // Taken out of flight here, which makes room for more.
                    let command_text = event.command_text.and_then(CommandText::into_string);
                    if let Some(text) = &command_text {
                        pane.record_command_text(event.block.id, text.clone());
                    }

                    // Build a command-finished notification request (the
                    // builder applies the enable + threshold gates) before
                    // the block is moved into the recent-commands ring.
                    if let Some(req) = crate::gui::notifications::command_finished_request(
                        &event.block,
                        command_text.as_deref().unwrap_or(""),
                        &tab_name,
                        (window.id, pane.id),
                        notifications_config,
                    ) {
                        command_notifications.push(req);
                    }

                    // Ring the bell on command completion when
                    // `[bell] on_command_finished` is set.
                    // Uses the pane's bell mode, mirroring the
                    // `WindowManipulation::Bell` path in `rendering`.
                    if bell_config.on_command_finished {
                        use freminal_common::config::BellMode;
                        let mode = pane.preset.bell_mode(bell_config.mode);
                        if matches!(mode, BellMode::Visual | BellMode::Both) {
                            pane.bell_active = true;
                            pane.view_state.bell_since = Some(std::time::Instant::now());
                        }
                        if matches!(mode, BellMode::Audio | BellMode::Both) {
                            crate::gui::platform::system_beep();
                        }
                    }

                    pane.push_recent_command(event.block);
                    tab_received_event = true;
                }
            }
        }
        if tab_received_event && tab_idx != active_tab_idx {
            tab.has_pending_event = true;
        }
    }

    // Route command-finished notifications collected above.
    if !command_notifications.is_empty()
        && let Ok(mut toasts) = toasts.try_borrow_mut()
    {
        let system_notifications = system_notifications();
        for req in &command_notifications {
            crate::gui::notifications::NotificationRouter::route(
                req,
                notifications_config,
                window.focus.is_focused(),
                &mut toasts,
                &system_notifications,
            );
        }
    }
}

/// Poll every pane in `win` for a PTY-death signal and close the dead
/// panes (and the held panes the user asked to close).
///
/// Dead `(tab_index, pane_id)` pairs are collected first, then processed
/// in reverse order so closing one does not shift the tab indices of the
/// others still pending. For each dead pane: close just the pane; if it
/// was the tab's last pane, close the tab; if that tab was the window's
/// last tab, return what [`last_pane_ended`] decides immediately and stop
/// processing further dead panes — the caller owns `self.windows` and
/// `ctx`, so it performs the reinsert-and-close dance itself.
///
/// A close prompt stops listing the panes whose program has ended, and goes
/// when it lists none.
///
/// Each pane whose program ended by itself, closed or held open, is recorded
/// in `restored_session`, which decides what a save may do.
///
/// Extracted from `App::update` as a zero-egui, zero-`self.windows`
/// helper: it never calls `ctx.send_viewport_cmd` and never
/// touches `self.windows`.
pub(super) fn process_dead_panes(
    win: &mut PerWindowState,
    restored_session: &mut RestoredSession,
) -> DeadPaneOutcome {
    // Collect (tab_index, pane_id) pairs for dead panes, then process them
    // in reverse order to avoid index shifting issues.
    let mut dead_panes: Vec<(usize, panes::PaneId)> = Vec::new();
    for (tab_idx, tab) in win.tabs.iter_mut().enumerate() {
        if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
            for pane in panes {
                // `Closed` deaths close; a `Held` death keeps the pane open
                // and marks it, and a held pane the user asked to close (by
                // sending it input) closes here too, so there is one close
                // path for both.
                let exit = pane.poll_exit();
                if let Some(input) = pane.ended {
                    restored_session.note_ended(pane.id, input);
                }
                if exit == panes::PaneExit::Close {
                    dead_panes.push((tab_idx, pane.id));
                }
            }
        }
    }

    forget_ended_in_close_prompt(win);

    for (tab_idx, pane_id) in dead_panes.into_iter().rev() {
        // Try to close just the dead pane within its tab.
        let is_active_tab = tab_idx == win.tabs.active_index();

        // Capture the originally-active tab's stable id so we can restore
        // focus to *that* tab afterwards. Restoring by index is wrong:
        // closing a tab at a lower index shifts the active tab left, and
        // the dead pane's `tab_idx` is not the user's active tab.
        let original_active_tab_id = win.tabs.active_tab().id;

        // Switch to the dead pane's tab temporarily if needed so we can
        // operate on it.
        if !is_active_tab && let Err(e) = win.tabs.switch_to_without_reveal(tab_idx) {
            error!("Failed to switch to tab {tab_idx} for dead pane cleanup: {e}");
            continue;
        }

        let tab = win.tabs.active_tab_mut();
        match tab.pane_tree.close(pane_id) {
            Ok(_closed) => {
                tab.end_zoom_that_hides_nothing();
                // Reset last_sent_size on all surviving panes so the
                // next frame's resize check fires with the new layout.
                if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
                    for pane in panes {
                        pane.view_state.forget_sent_size();
                    }
                }
                // If the active pane was the one that died, pick a new active pane
                // and notify it that it gained focus.
                let tab = win.tabs.active_tab_mut();
                if tab.active_pane == pane_id
                    && let Ok(panes) = tab.pane_tree.iter_panes()
                    && let Some(first) = panes.first()
                {
                    let new_id = first.id;
                    if let Err(e) = first.input_tx.send(InputEvent::FocusChange(true)) {
                        error!("Failed to send FocusChange(true) to pane {new_id}: {e}");
                    }
                    tab.active_pane = new_id;
                    // Only the tab in view is being looked at; a background
                    // tab's new active pane keeps what it has not been shown.
                    if is_active_tab && let Some(new_pane) = tab.pane_tree.find_mut(new_id) {
                        new_pane.acknowledge_program_status();
                    }
                }
            }
            Err(panes::PaneError::CannotCloseLastPane) => {
                // Last pane in tab — close the entire tab.
                if win.tabs.tab_count() <= 1 {
                    return last_pane_ended(win);
                }
                // A background tab was only made active above so it could be
                // operated on; the tab sliding into its slot is not shown.
                let activation = if is_active_tab {
                    TabCloseActivation::RevealSuccessor
                } else {
                    TabCloseActivation::Background
                };
                win.close_tab_with(tab_idx, activation);
            }
            Err(e) => {
                error!("Failed to close dead pane {pane_id}: {e}");
            }
        }

        // Restore the originally-active tab if we switched away. Look it
        // up by stable id rather than by index, since a tab close during
        // this iteration may have shifted indices. If the originally-active
        // tab was itself closed, leave the active index where `close_tab`
        // placed it.
        if !is_active_tab {
            let restore_idx = win.tabs.iter().position(|t| t.id == original_active_tab_id);
            if let Some(restore_idx) = restore_idx {
                let _ = win.tabs.switch_to_without_reveal(restore_idx);
            }
        }
    }

    DeadPaneOutcome::Continue
}

/// Decide what happens to a window whose last pane is to close.
///
/// The window closes with it. Whoever is asked to close it may refuse, though,
/// and ask the user first, by queuing a prompt on the window. **A refusal must
/// leave the user able to answer it.** A caller told to close the window draws
/// nothing and reads no input, so telling it that again while the prompt waits
/// would leave a blank window that neither a key nor the window manager can
/// close. So while such a prompt waits, the window is drawn as usual, with the
/// prompt in it.
///
/// The pane still wants to close, so this is decided again on every pass: the
/// window closes as soon as the prompt is confirmed, or withdrawn because its
/// reason has gone. Declining it keeps the pane (see [`hold_ended_panes`]).
fn last_pane_ended(win: &PerWindowState) -> DeadPaneOutcome {
    if win.consent.has_window_close() {
        DeadPaneOutcome::Continue
    } else {
        DeadPaneOutcome::CloseWindow
    }
}

/// Keep the panes of `win` that wait to close, after the user declined to close
/// the window: each is held open with its last output until the next key.
pub(super) fn hold_ended_panes(win: &mut PerWindowState) {
    for tab in win.tabs.iter_mut() {
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for pane in panes {
            if pane.life == panes::PaneLife::CloseRequested {
                pane.life = panes::PaneLife::Held;
            }
        }
    }
}

/// Drop from the window's close prompt every pane that has ended or gone.
fn forget_ended_in_close_prompt(win: &mut PerWindowState) {
    if !win.consent.is_open() {
        return;
    }
    let tabs = &win.tabs;
    win.consent.retain_running_in_close(|id| {
        tabs.iter()
            .find_map(|tab| tab.pane_tree.find(id))
            .is_some_and(|pane| pane.ended.is_none())
    });
}

/// OSC-derived events collected by [`drain_window_manipulation_commands`]
/// during its per-tab, per-pane `handle_window_manipulation` drain, staged
/// for routing by [`FreminalGui::route_window_manipulation_events`] once the
/// drain loop's mutable borrow of the tab list has ended.
///
/// [`FreminalGui::route_window_manipulation_events`]: super::FreminalGui::route_window_manipulation_events
pub(super) struct WindowManipulationEvents {
    /// OSC 9 / OSC 777 notifications collected from every pane this frame,
    /// routed after the drain loop.
    pub(super) osc_notifications: Vec<crate::gui::notifications::NotificationRequest>,
    /// Every OSC 99 request collected from every pane this frame, in the
    /// order the panes emitted them, routed after the
    /// drain loop in that order:
    /// - displays. Each carries a `Weak` clone of the
    ///   originating pane's `reply_tx` (so a closed pane's PTY consumer is
    ///   never kept alive by a pending notification), the pane's
    ///   [`Osc99Origin`], and its [`Osc99PaneState`] for the `o=` check;
    /// - app-to-terminal controls (`p=close` / `p=alive`);
    /// - icon bytes transmitted under a `g=` key with no text to show, which
    ///   a later display in the same list may name.
    pub(super) osc99_requests: Vec<Osc99Request>,
    /// OSC 52 clipboard events (remote write / blocked read) collected from
    /// every pane this frame, routed to a toast after the drain loop, and the
    /// permitted clipboard queries still to be answered, which the caller
    /// hands to the window's clipboard reads.
    pub(super) osc52_events: rendering::Osc52Events,
    /// Protocol consent requests and withdrawals collected from every pane
    /// this frame, in arrival order, for the caller to queue in the window.
    pub(super) consent: Vec<super::consent::ConsentWireEvent>,
}

/// The [`Osc99PaneState`] of `pane_id` within one tab, for the `o=` check.
///
/// Pure: every input is already resolved by the caller. `tab_active_pane` is
/// the tab's *own* active pane (not the window's), and a zoomed pane other
/// than `pane_id` occludes it.
pub(super) fn osc99_pane_state(
    window_focus: WindowFocus,
    window_minimized: WindowMinimized,
    tab_activity: TabActivity,
    tab_active_pane: PaneId,
    tab_zoomed_pane: Option<PaneId>,
    pane_id: PaneId,
) -> Osc99PaneState {
    let pane_activity = if pane_id == tab_active_pane {
        PaneActivity::Active
    } else {
        PaneActivity::Inactive
    };
    let zoom = match tab_zoomed_pane {
        Some(zoomed) if zoomed != pane_id => ZoomOcclusion::Occluded,
        _ => ZoomOcclusion::NotOccluded,
    };
    Osc99PaneState::compute(
        window_focus,
        window_minimized,
        tab_activity,
        pane_activity,
        zoom,
    )
}

/// The font's cell size in physical pixels, as the window-command drain needs
/// it to turn a request in character cells into a window size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CellPixels {
    /// Cell width in pixels.
    pub(super) width: usize,
    /// Cell height in pixels.
    pub(super) height: usize,
}

/// Drain pending `WindowCommand`s for every pane in every tab of `tabs`,
/// calling `rendering::handle_window_manipulation` per pane, and collect the
/// OSC 9/777, OSC 99 (notification + control), and OSC 52 events it produces
/// for [`FreminalGui::route_window_manipulation_events`] to route once this
/// function returns.
///
/// **Discard-rule contract**, preserved exactly from the pre-extraction
/// inline block: this drains ALL tabs and ALL panes, not just the active
/// one, but active and non-active panes are handled differently. The active
/// tab's active pane gets full handling (viewport commands, reports, title
/// updates, clipboard). Every other pane gets reports answered, titles
/// updated, and clipboard handled — but viewport-mutating commands (resize,
/// move, minimize, fullscreen) are discarded, since a non-active pane must
/// not alter the shared window geometry. See
/// `rendering::handle_window_manipulation`'s own doc for the full
/// per-variant breakdown (including the split-pane resize suppression via
/// `is_only_pane`). Changing this branching changes which panes may
/// resize/move/minimize the shared OS window — do not touch it casually.
///
/// Needs no egui frame: what the drain reads from egui arrives as `facts`,
/// and every egui side effect it causes is appended to `effects`, in order,
/// for the caller to apply (see [`drain_frame_window_commands`] and
/// [`drain_window_commands_without_frame`]). `window_focus` is passed in as a
/// named enum per `freminal-state-representation`, since it crosses this
/// function boundary. `window_id` is the OS window being drained; together
/// with each pane's id it forms the [`Osc99Origin`] stamped onto that pane's
/// OSC 99 requests, alongside the pane's [`Osc99PaneState`].
///
/// Takes the whole `config` rather than its `security`, `bell`, and
/// `tab_title` sections individually to stay under clippy's
/// `too_many_arguments` threshold; the config-toggle fields it reads
/// (`security.allow_clipboard_read`) are exempt from
/// `freminal-state-representation`'s bool-parameter rule per that skill's
/// "config toggles deserialised from TOML" case.
///
/// [`FreminalGui::route_window_manipulation_events`]: super::FreminalGui::route_window_manipulation_events
pub(super) fn drain_window_manipulation_commands(
    facts: &ViewportFacts,
    effects: &mut Vec<ViewportEffect>,
    tabs: &mut TabManager,
    cell: CellPixels,
    window_focus: WindowFocus,
    window_id: WindowId,
    config: &Config,
) -> WindowManipulationEvents {
    let window_minimized = facts.minimized;
    let active_idx = tabs.active_index();
    let active_pane_id_for_drain = tabs.active_tab().active_pane;

    let mut events = WindowManipulationEvents {
        osc_notifications: Vec::new(),
        osc99_requests: Vec::new(),
        osc52_events: rendering::Osc52Events::default(),
        consent: Vec::new(),
    };

    for (idx, tab) in tabs.iter_mut().enumerate() {
        let is_active_tab = idx == active_idx;
        let tab_activity = if is_active_tab {
            TabActivity::Active
        } else {
            TabActivity::Background
        };
        let tab_active_pane = tab.active_pane;
        let tab_zoomed_pane = tab.zoomed_pane;
        let is_only_pane = match tab.pane_tree.pane_count() {
            Ok(count) => count == 1,
            Err(e) => {
                trace!("pane_count error (treating as split): {e}");
                false
            }
        };
        if let Ok(panes) = tab.pane_tree.iter_panes_mut() {
            let mut tab_shell_set_title = false;
            for pane in panes {
                let is_fully_active = is_active_tab && pane.id == active_pane_id_for_drain;
                let osc99 = Osc99PaneContext {
                    origin: Osc99Origin {
                        window_id,
                        pane_id: pane.id,
                    },
                    pane_state: osc99_pane_state(
                        window_focus,
                        window_minimized,
                        tab_activity,
                        tab_active_pane,
                        tab_zoomed_pane,
                        pane.id,
                    ),
                };
                let shell_set = rendering::handle_window_manipulation(
                    facts,
                    effects,
                    &pane.window_cmd_rx,
                    &pane.window_cmd_budget,
                    &pane.reply_tx,
                    cell.width,
                    cell.height,
                    &mut pane.title_stack,
                    &mut pane.title,
                    &mut pane.icon_name,
                    &mut pane.bell_active,
                    &mut pane.view_state.bell_since,
                    pane.preset.bell_mode(config.bell.mode),
                    &rendering::WindowManipFlags {
                        allow_clipboard_read: config.security.allow_clipboard_read,
                        clipboard_write: config.security.allow_clipboard_write,
                        is_active: is_fully_active,
                        window_focused: window_focus.is_focused(),
                        is_only_pane,
                        window_ops: rendering::WindowOpsPolicy::from_security(&config.security),
                        osc99,
                        consent_origin: ConsentOrigin { pane_id: pane.id },
                    },
                    &mut events.osc_notifications,
                    &mut events.osc99_requests,
                    &mut events.osc52_events,
                    &mut events.consent,
                );
                if shell_set {
                    tab_shell_set_title = true;
                }
            }
            // The title policy decides whether a shell-asserted OSC
            // 0/2 title clears the user-pinned custom name (only
            // under `OscWins`); see `Tab::apply_osc_title_policy`.
            tab.apply_osc_title_policy(config.tab_title.policy, tab_shell_set_title);
        }
    }

    events
}

/// The two per-window values the window-command drain carries from one pass
/// to the next, borrowed from the window's state: the facts of the last frame
/// and the effects a pass without a frame left for the next one.
pub(super) struct ViewportMemory<'a> {
    /// The facts the last frame read; overwritten by every frame.
    pub(super) last_facts: &'a mut Option<ViewportFacts>,
    /// Effects queued by a pass without a frame, applied by the next frame.
    pub(super) pending: &'a mut PendingViewportEffects,
}

/// One frame's drain of every pane's window commands.
///
/// Reads the frame's [`ViewportFacts`] (one place: [`ViewportFacts::refresh_from_ui`])
/// and remembers them for a later pass without a frame, then applies to the
/// frame's egui context what [`drain_for_frame`] returns, in order. This is the
/// whole of what the frame path does around the drain, so the frame loop and
/// the drain benchmark run the same code.
pub(super) fn drain_frame_window_commands(
    ui: &egui::Ui,
    memory: ViewportMemory<'_>,
    tabs: &mut TabManager,
    cell: CellPixels,
    window_focus: WindowFocus,
    window_id: WindowId,
    config: &Config,
) -> WindowManipulationEvents {
    let ViewportMemory {
        last_facts,
        pending,
    } = memory;
    // Refreshed in place: the remembered facts are this frame's from here on.
    let facts = last_facts.get_or_insert_with(ViewportFacts::unknown);
    facts.refresh_from_ui(ui);
    let (events, effects) =
        drain_for_frame(facts, pending, tabs, cell, window_focus, window_id, config);
    let ctx = ui.ctx();
    for effect in effects {
        effect.apply(ctx);
    }
    events
}

/// The window-command drain of one frame, up to applying its effects: drains
/// every pane with the frame's `facts` and returns the events it collected with
/// the effects to apply, in order. The effects a pass without a frame left in
/// `pending` come first (taken, leaving it empty), then this drain's own, so a
/// frame never applies a newer effect before an older one.
fn drain_for_frame(
    facts: &ViewportFacts,
    pending: &mut PendingViewportEffects,
    tabs: &mut TabManager,
    cell: CellPixels,
    window_focus: WindowFocus,
    window_id: WindowId,
    config: &Config,
) -> (WindowManipulationEvents, Vec<ViewportEffect>) {
    let mut effects = pending.take();
    let events = drain_window_manipulation_commands(
        facts,
        &mut effects,
        tabs,
        cell,
        window_focus,
        window_id,
        config,
    );
    (events, effects)
}

/// A drain of every pane's window commands in a window that receives no
/// frames, answering from `facts`, the facts of the window's last frame.
///
/// The caller has no facts to give before the window's first frame, and does
/// not call this then: with nothing to answer from the replies would be
/// invented (a window of size zero), so the commands stay queued for the first
/// frame, which has the facts. The window's minimized state is replaced by
/// `window_minimized`, which the caller knows more freshly.
///
/// The replies and GUI-state writes happen at once. The egui effects are
/// returned, in order, not applied: the caller settles them with
/// [`super::viewport_effects::settle_frameless_effects`] (queue them for the
/// next frame, applying at once what cannot wait).
pub(super) fn drain_window_commands_without_frame(
    facts: &ViewportFacts,
    tabs: &mut TabManager,
    cell: CellPixels,
    window_focus: WindowFocus,
    window_minimized: WindowMinimized,
    window_id: WindowId,
    config: &Config,
) -> (WindowManipulationEvents, Vec<ViewportEffect>) {
    let facts = facts.clone().with_minimized(window_minimized);
    let mut effects = Vec::new();
    let events = drain_window_manipulation_commands(
        &facts,
        &mut effects,
        tabs,
        cell,
        window_focus,
        window_id,
        config,
    );
    (events, effects)
}

#[cfg(test)]
mod tests {
    use super::{
        CellPixels, DeadPaneOutcome, DrainedWindow, ViewportMemory, WindowFocus,
        WindowManipulationEvents, drain_command_finished_events, drain_for_frame,
        drain_frame_window_commands, drain_window_commands_without_frame,
        drain_window_manipulation_commands, osc99_pane_state,
    };
    use crate::gui::osc99::{
        Osc99Request, PaneKeyboardFocus, PaneVisibility, TabActivity, WindowMinimized,
    };
    use crate::gui::pane_preset::PanePreset;
    use crate::gui::pane_preset::test_support::{looks, with_presets};
    use crate::gui::panes::{Pane, PaneId, PaneIdGenerator};
    use crate::gui::pty::CommandFinishedEvent;
    use crate::gui::tabs::{Tab, TabId, TabManager};
    use crate::gui::test_support::RecordingSink;
    use crate::gui::viewport_effects::{
        PendingViewportEffects, ViewportEffect, ViewportFacts, settle_frameless_effects,
    };
    use freminal_common::buffer_states::command_block::{CommandBlock, CommandBlockId};
    use freminal_common::buffer_states::ftcs::MarkerKey;
    use freminal_common::buffer_states::osc::OscNotifySource;
    use freminal_common::buffer_states::osc99_notification::{
        Notification99Data, NotificationOccasion, NotificationUrgency, Osc99ActivationFocus,
        Osc99ActivationReporting, Osc99CloseReporting, Osc99Expiry, Osc99Sound,
    };
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::window_manipulation::{
        NotificationKind, WindowManipulation,
    };
    use freminal_common::config::{BellConfig, Config, NotificationsConfig, TabTitleConfig};
    use freminal_notify::PlainSink;
    use freminal_terminal_emulator::io::WindowCommand;
    use freminal_windowing::WindowId;
    use std::time::{Duration, SystemTime};

    /// One frame's window-command drain over `tabs`, as the frame path runs it:
    /// facts read from `ui`, effects applied to its egui context at once.
    fn drain_in_frame(
        ui: &egui::Ui,
        tabs: &mut TabManager,
        focus: WindowFocus,
        window_id: WindowId,
        config: &Config,
    ) -> WindowManipulationEvents {
        let mut last_facts = None;
        let mut pending = PendingViewportEffects::default();
        drain_frame_window_commands(
            ui,
            ViewportMemory {
                last_facts: &mut last_facts,
                pending: &mut pending,
            },
            tabs,
            CellPixels {
                width: 8,
                height: 16,
            },
            focus,
            window_id,
            config,
        )
    }

    // ── WindowFocus / DeadPaneOutcome ───────────────────────
    //
    // `process_dead_panes` is not tested in this module: it needs a
    // `PerWindowState`, which the shared fixtures in `test_support` build
    // (`gui_with_windows`). Its acknowledgement of the surviving pane, in a
    // visible and in a background tab, is tested in `actions.rs`
    // (`follow_up_tests`). Closing a window's last pane through it, and what
    // happens when that close is refused, is tested in `close_guard.rs`
    // (`last_pane_tests`). The recording event is not tested there. The
    // reverse-order / stable-tab-id-restore invariant it relies on is covered
    // at the `TabManager` level by `tabs.rs`'s
    // `close_tab_before_active_shifts_left` and
    // `close_tab_at_active_selects_successor`.

    #[test]
    fn attention_clears_only_when_focus_is_gained() {
        use super::AttentionOnFocus::{Clear, Keep};
        use WindowFocus::{Focused, Unfocused};
        assert_eq!(
            super::AttentionOnFocus::on_focus_change(Unfocused, Focused),
            Clear
        );
        assert_eq!(
            super::AttentionOnFocus::on_focus_change(Focused, Focused),
            Keep
        );
        assert_eq!(
            super::AttentionOnFocus::on_focus_change(Focused, Unfocused),
            Keep
        );
        assert_eq!(
            super::AttentionOnFocus::on_focus_change(Unfocused, Unfocused),
            Keep
        );
    }

    #[test]
    fn frame_attention_covers_every_combination() {
        use super::AttentionOnFocus::{Clear, Keep};
        use super::AttentionRequest::{Informational, Nothing};
        use super::ProgramStatusAttentionRequest::{NotNeeded, Requested};
        use WindowFocus::{Focused, Unfocused};

        let cases = [
            (Unfocused, Focused, Requested, Clear, Informational),
            (Unfocused, Focused, NotNeeded, Clear, Nothing),
            (Focused, Focused, Requested, Keep, Informational),
            (Focused, Focused, NotNeeded, Keep, Nothing),
            (Focused, Unfocused, Requested, Keep, Informational),
            (Focused, Unfocused, NotNeeded, Keep, Nothing),
            (Unfocused, Unfocused, Requested, Keep, Informational),
            (Unfocused, Unfocused, NotNeeded, Keep, Nothing),
        ];
        for (previous, current, drain, reset, request) in cases {
            assert_eq!(
                super::FrameAttention::decide(previous, current, drain),
                super::FrameAttention { reset, request },
                "{previous:?} -> {current:?}, drain {drain:?}"
            );
        }
    }

    #[test]
    fn tracker_withdraws_a_hint_raised_by_a_pass_that_saw_the_loss() {
        use super::AttentionFocusTracker;
        use super::AttentionOnFocus::{Clear, Keep};
        use super::AttentionRequest::{Informational, Nothing};
        use super::ProgramStatusAttentionRequest::{NotNeeded, Requested};
        use WindowFocus::{Focused, Unfocused};

        let mut tracker = AttentionFocusTracker::new();
        // A focused frame, then the window is minimised and a frameless pass
        // sees it unfocused and asks for attention, then it comes back.
        tracker.step(Focused, NotNeeded);
        let away = tracker.step(Unfocused, Requested);
        assert_eq!((away.reset, away.request), (Keep, Informational));
        let back = tracker.step(Focused, NotNeeded);
        assert_eq!((back.reset, back.request), (Clear, Nothing));
        assert_eq!(tracker.last(), Focused);
    }

    #[test]
    fn tracker_steady_focus_never_resets() {
        use super::AttentionFocusTracker;
        use super::AttentionOnFocus::Keep;
        use super::ProgramStatusAttentionRequest::NotNeeded;

        let mut tracker = AttentionFocusTracker::new();
        tracker.step(WindowFocus::Focused, NotNeeded);
        for _ in 0..3 {
            assert_eq!(tracker.step(WindowFocus::Focused, NotNeeded).reset, Keep);
        }
    }

    #[test]
    fn tracker_regain_seen_by_the_first_pass_is_not_repeated() {
        use super::AttentionFocusTracker;
        use super::AttentionOnFocus::{Clear, Keep};
        use super::ProgramStatusAttentionRequest::NotNeeded;
        use WindowFocus::{Focused, Unfocused};

        let mut tracker = AttentionFocusTracker::new();
        tracker.step(Unfocused, NotNeeded);
        // The frameless pass sees the regain and resets there.
        assert_eq!(tracker.step(Focused, NotNeeded).reset, Clear);
        // The frame that follows does not reset again.
        assert_eq!(tracker.step(Focused, NotNeeded).reset, Keep);
    }

    #[test]
    fn window_focus_round_trips_through_bool() {
        assert_eq!(WindowFocus::from_bool(true), WindowFocus::Focused);
        assert_eq!(WindowFocus::from_bool(false), WindowFocus::Unfocused);
        assert!(WindowFocus::from_bool(true).is_focused());
        assert!(!WindowFocus::from_bool(false).is_focused());
    }

    #[test]
    fn dead_pane_outcome_variants_are_distinct() {
        assert_ne!(DeadPaneOutcome::Continue, DeadPaneOutcome::CloseWindow);
    }

    /// Window 1 with `focus`.
    fn drained_window(focus: WindowFocus) -> DrainedWindow {
        DrainedWindow {
            id: WindowId::for_test(1),
            focus,
        }
    }

    // ── drain_command_finished_events ───────────────────────
    //
    // Unlike `process_dead_panes`, this function takes only `&mut
    // TabManager` plus plain config values — no `PerWindowState`, no
    // `FreminalTerminalWidget`, no `WindowId` — so a real (if minimal)
    // `TabManager`/`Tab`/`Pane` fixture can exercise it directly.

    /// Build a `Pane` with real, connected channels, given both the
    /// `CommandFinishedEvent` and `WindowCommand` receivers.
    ///
    /// Shared by [`test_pane`] and [`test_window_manip_pane`], which each
    /// supply the receiver their tests actually push events into and
    /// manufacture a throwaway sender/receiver pair for the other channel.
    /// Starts from the shared detached pane and swaps in the caller's two
    /// receivers, so the caller keeps the matching senders and can push
    /// events in.
    fn test_pane_with(
        id: PaneId,
        command_event_rx: crossbeam_channel::Receiver<CommandFinishedEvent>,
        window_cmd_rx: crossbeam_channel::Receiver<WindowCommand>,
    ) -> Pane {
        let (mut pane, _input_rx) = crate::gui::app_impl::window_bench::detached_pane(id);
        pane.title = String::new();
        pane.window_cmd_rx = window_cmd_rx;
        pane.command_event_rx = command_event_rx;
        pane
    }

    /// Build a `Pane` with real, connected channels for
    /// `drain_command_finished_events` tests.
    ///
    /// Wraps [`test_pane_with`], manufacturing a throwaway `WindowCommand`
    /// sender/receiver pair since these tests never push window commands.
    fn test_pane(
        id: PaneId,
        command_event_rx: crossbeam_channel::Receiver<CommandFinishedEvent>,
    ) -> Pane {
        let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
        test_pane_with(id, command_event_rx, window_cmd_rx)
    }

    /// A finished, successfully-executed `CommandBlock` with a known
    /// duration, mirroring `notifications.rs`'s private `finished_block`
    /// test helper (not reusable from here: it is private to that file).
    fn finished_block(exit_code: Option<i32>, dur_secs: u64) -> CommandBlock {
        let executed = SystemTime::now();
        CommandBlock {
            id: CommandBlockId::next(),
            key: MarkerKey::freminal("t"),
            prompt_start_row: RowNumber::ZERO,
            command_start_row: Some(RowNumber::new(0)),
            output_start_row: Some(RowNumber::new(0)),
            end_row: Some(RowNumber::new(1)),
            exit_code,
            cwd: None,
            started_at: executed,
            executed_at: Some(executed),
            finished_at: Some(executed + Duration::from_secs(dur_secs)),
            verdict: freminal_common::buffer_states::command_block::FinishVerdict::FromExitCode,
        }
    }

    #[test]
    fn drain_command_finished_events_flags_only_the_non_active_tab() {
        let mut ids = PaneIdGenerator::new(0);
        let (active_tx, active_rx) = crossbeam_channel::unbounded();
        let (bg_tx, bg_rx) = crossbeam_channel::unbounded();
        let active_pane = test_pane(ids.next_id(), active_rx);
        let bg_pane = test_pane(ids.next_id(), bg_rx);

        let mut tabs = TabManager::new(Tab::new(TabId::first(), active_pane));
        tabs.add_tab(Tab::new(TabId::offset(1), bg_pane));
        // `add_tab` switches to the new tab; restore tab 0 as active so the
        // second tab is the non-active one under test.
        if let Err(e) = tabs.switch_to(0) {
            panic!("switch back to tab 0: {e}");
        }

        // Only the background (non-active) tab's pane receives an event.
        if let Err(e) = bg_tx.send(CommandFinishedEvent {
            pane_id: 0,
            block: finished_block(Some(0), 1),
            command_text: None,
        }) {
            panic!("send to bg pane: {e}");
        }
        drop(active_tx); // unused; keeps the active pane's channel alive until here

        let notifications_config = NotificationsConfig::default(); // disabled: no routing side effects
        let bell_config = BellConfig::default(); // on_command_finished: false
        let toasts = std::cell::RefCell::new(crate::gui::toast::ToastStack::default());

        drain_command_finished_events(
            &mut tabs,
            &TabTitleConfig::default(),
            &notifications_config,
            &bell_config,
            drained_window(WindowFocus::Unfocused),
            &toasts,
            PlainSink::nowhere,
        );

        let Some(active_tab) = tabs.iter().next() else {
            panic!("tab 0 must exist");
        };
        assert!(
            !active_tab.has_pending_event,
            "the active tab must never be flagged, even though it's tab 0"
        );
        let Some(bg_tab) = tabs.iter().nth(1) else {
            panic!("tab 1 must exist");
        };
        assert!(
            bg_tab.has_pending_event,
            "the non-active tab that received an event must be flagged"
        );
        let Ok(bg_panes) = bg_tab.pane_tree.iter_panes() else {
            panic!("bg pane tree must resolve");
        };
        assert_eq!(
            bg_panes[0].recent_commands.len(),
            1,
            "the finished block must be appended to the receiving pane's ring"
        );
    }

    #[test]
    fn drain_command_finished_events_routes_a_toast_when_focused_and_enabled() {
        let mut ids = PaneIdGenerator::new(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let pane = test_pane(ids.next_id(), rx);
        let mut tabs = TabManager::new(Tab::new(TabId::first(), pane));

        if let Err(e) = tx.send(CommandFinishedEvent {
            pane_id: 0,
            block: finished_block(Some(0), 30),
            command_text: None,
        }) {
            panic!("send finished event: {e}");
        }

        let notifications_config = NotificationsConfig {
            enabled: true,
            on_command_finished: true,
            command_finished_threshold_secs: 1.0,
            ..NotificationsConfig::default()
        };
        let bell_config = BellConfig::default();
        let toasts = std::cell::RefCell::new(crate::gui::toast::ToastStack::default());

        // Default `routing_command_finished` is `SystemWhenUnfocused`, which
        // wants a toast only while focused — exercise that branch directly
        // rather than also overriding the routing policy.
        drain_command_finished_events(
            &mut tabs,
            &TabTitleConfig::default(),
            &notifications_config,
            &bell_config,
            drained_window(WindowFocus::Focused),
            &toasts,
            PlainSink::nowhere,
        );

        assert_eq!(
            toasts.borrow().last_kind(),
            Some(crate::gui::toast::ToastKind::Info),
            "a successful command-finished notification must land as an Info toast"
        );
    }

    #[test]
    fn the_same_command_finishing_in_two_panes_shows_two_toasts() {
        let mut ids = PaneIdGenerator::new(0);
        let (first_tx, first_rx) = crossbeam_channel::unbounded();
        let (second_tx, second_rx) = crossbeam_channel::unbounded();
        let mut tabs =
            TabManager::new(Tab::new(TabId::first(), test_pane(ids.next_id(), first_rx)));
        tabs.add_tab(Tab::new(
            TabId::offset(1),
            test_pane(ids.next_id(), second_rx),
        ));
        for tx in [&first_tx, &second_tx] {
            tx.send(CommandFinishedEvent {
                pane_id: 0,
                block: finished_block(Some(0), 30),
                command_text: None,
            })
            .expect("the pane is listening");
        }
        let toasts = std::cell::RefCell::new(crate::gui::toast::ToastStack::default());

        drain_command_finished_events(
            &mut tabs,
            &TabTitleConfig::default(),
            &NotificationsConfig {
                enabled: true,
                on_command_finished: true,
                command_finished_threshold_secs: 1.0,
                ..NotificationsConfig::default()
            },
            &BellConfig::default(),
            drained_window(WindowFocus::Focused),
            &toasts,
            PlainSink::nowhere,
        );

        assert_eq!(toasts.borrow().len(), 2, "each pane is heard");
    }

    /// Drain one finished command under `notifications_config` and return how
    /// many times the sink provider was called.
    fn sink_requests_for_one_finished_command(notifications_config: &NotificationsConfig) -> usize {
        let mut ids = PaneIdGenerator::new(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let pane = test_pane(ids.next_id(), rx);
        let mut tabs = TabManager::new(Tab::new(TabId::first(), pane));
        if let Err(e) = tx.send(CommandFinishedEvent {
            pane_id: 0,
            block: finished_block(Some(0), 30),
            command_text: None,
        }) {
            panic!("send finished event: {e}");
        }
        let toasts = std::cell::RefCell::new(crate::gui::toast::ToastStack::default());
        let requests = std::cell::Cell::new(0_usize);

        drain_command_finished_events(
            &mut tabs,
            &TabTitleConfig::default(),
            notifications_config,
            &BellConfig::default(),
            drained_window(WindowFocus::Focused),
            &toasts,
            || {
                requests.set(requests.get() + 1);
                PlainSink::nowhere()
            },
        );
        requests.get()
    }

    #[test]
    fn drain_command_finished_events_requests_no_sink_without_a_notification_to_route() {
        let disabled = NotificationsConfig::default();
        assert_eq!(sink_requests_for_one_finished_command(&disabled), 0);

        // Enabled, but the command ran for less than the threshold.
        let below_threshold = NotificationsConfig {
            enabled: true,
            on_command_finished: true,
            command_finished_threshold_secs: 3600.0,
            ..NotificationsConfig::default()
        };
        assert_eq!(sink_requests_for_one_finished_command(&below_threshold), 0);
    }

    #[test]
    fn drain_command_finished_events_requests_the_sink_once_for_a_notification() {
        let enabled = NotificationsConfig {
            enabled: true,
            on_command_finished: true,
            command_finished_threshold_secs: 1.0,
            ..NotificationsConfig::default()
        };
        assert_eq!(sink_requests_for_one_finished_command(&enabled), 1);
    }

    #[test]
    fn drain_command_finished_events_rings_visual_bell_when_configured() {
        use freminal_common::config::BellMode;

        let mut ids = PaneIdGenerator::new(0);
        let (tx, rx) = crossbeam_channel::unbounded();
        let pane = test_pane(ids.next_id(), rx);
        let mut tabs = TabManager::new(Tab::new(TabId::first(), pane));

        if let Err(e) = tx.send(CommandFinishedEvent {
            pane_id: 0,
            block: finished_block(Some(0), 1),
            command_text: None,
        }) {
            panic!("send finished event: {e}");
        }

        let notifications_config = NotificationsConfig::default();
        let bell_config = BellConfig {
            on_command_finished: true,
            mode: BellMode::Visual,
        };
        let toasts = std::cell::RefCell::new(crate::gui::toast::ToastStack::default());

        drain_command_finished_events(
            &mut tabs,
            &TabTitleConfig::default(),
            &notifications_config,
            &bell_config,
            drained_window(WindowFocus::Unfocused),
            &toasts,
            PlainSink::nowhere,
        );

        let Ok(panes) = tabs.active_tab().pane_tree.iter_panes() else {
            panic!("pane tree must resolve");
        };
        assert!(
            panes[0].bell_active,
            "on_command_finished + BellMode::Visual must set bell_active"
        );
    }

    /// Two panes in two tabs, the first opened with a preset whose bell is
    /// `preset_bell`, each with a finished command and a terminal bell
    /// waiting. Returns which panes show a bell after `drain` runs.
    fn bells_shown(
        preset_bell: freminal_common::config::BellMode,
        drain: impl FnOnce(&mut TabManager),
    ) -> [bool; 2] {
        let config = with_presets(
            Config::default(),
            &[("p", looks(None, None, Some(preset_bell)))],
        );
        let mut ids = PaneIdGenerator::new(0);
        let mut panes = (0..2).map(|_| {
            let (event_tx, event_rx) = crossbeam_channel::unbounded();
            let (command_tx, command_rx) = crossbeam_channel::unbounded();
            event_tx
                .send(CommandFinishedEvent {
                    pane_id: 0,
                    block: finished_block(Some(0), 1),
                    command_text: None,
                })
                .expect("send");
            command_tx
                .send(WindowCommand::Viewport(WindowManipulation::Bell))
                .expect("send");
            test_pane_with(ids.next_id(), event_rx, command_rx)
        });
        let mut first = panes.next().expect("two panes");
        first.preset = PanePreset::named("p", &config);
        let second = panes.next().expect("two panes");
        let mut tabs = TabManager::new(Tab::new(TabId::first(), first));
        tabs.add_tab(Tab::new(TabId::offset(1), second));

        drain(&mut tabs);

        let shown: Vec<bool> = tabs
            .iter()
            .filter_map(|tab| tab.pane_tree.iter_panes().ok())
            .flatten()
            .map(|pane| pane.bell_active)
            .collect();
        [shown[0], shown[1]]
    }

    fn command_finished_bells(
        global: freminal_common::config::BellMode,
    ) -> impl Fn(&mut TabManager) {
        move |tabs| {
            drain_command_finished_events(
                tabs,
                &TabTitleConfig::default(),
                &NotificationsConfig::default(),
                &BellConfig {
                    on_command_finished: true,
                    mode: global,
                },
                drained_window(WindowFocus::Unfocused),
                &std::cell::RefCell::default(),
                PlainSink::nowhere,
            );
        }
    }

    fn terminal_bells(global: freminal_common::config::BellMode) -> impl Fn(&mut TabManager) {
        move |tabs| {
            let mut config = Config::default();
            config.bell.mode = global;
            let _events = drain_window_manipulation_commands(
                &ViewportFacts::unknown(),
                &mut Vec::new(),
                tabs,
                CellPixels {
                    width: 8,
                    height: 16,
                },
                WindowFocus::Unfocused,
                WindowId::for_test(1),
                &config,
            );
        }
    }

    #[test]
    fn a_preset_can_silence_one_pane_on_command_completion() {
        use freminal_common::config::BellMode;
        let global = BellMode::Visual;
        let shown = bells_shown(BellMode::None, command_finished_bells(global));
        assert_eq!(shown, [false, true]);
    }

    #[test]
    fn a_preset_can_ring_one_pane_on_command_completion() {
        use freminal_common::config::BellMode;
        let global = BellMode::None;
        let shown = bells_shown(BellMode::Visual, command_finished_bells(global));
        assert_eq!(shown, [true, false]);
    }

    #[test]
    fn a_preset_can_silence_one_panes_terminal_bell() {
        use freminal_common::config::BellMode;
        let shown = bells_shown(BellMode::None, terminal_bells(BellMode::Visual));
        assert_eq!(shown, [false, true]);
    }

    #[test]
    fn a_preset_can_ring_one_panes_terminal_bell() {
        use freminal_common::config::BellMode;
        let shown = bells_shown(BellMode::Visual, terminal_bells(BellMode::None));
        assert_eq!(shown, [true, false]);
    }

    // ── drain_window_manipulation_commands ──────────────────
    //
    // Unlike `drain_command_finished_events`, this function is
    // not zero-egui: `rendering::handle_window_manipulation` needs `ui` to
    // send `ViewportCommand`s. `egui::Context::run_ui` (already used above
    // for the band-shape-range tests) supplies a real `Ui`, so the
    // active/non-active discard rule can be exercised through the actual
    // production call rather than a re-implementation of its branching.

    /// Build a `Pane` with a caller-supplied `window_cmd_rx`, for
    /// `drain_window_manipulation_commands` tests. Wraps [`test_pane_with`],
    /// manufacturing a throwaway `CommandFinishedEvent` sender/receiver
    /// pair since these tests push `WindowCommand`s in rather than
    /// `CommandFinishedEvent`s.
    fn test_window_manip_pane(
        id: PaneId,
        window_cmd_rx: crossbeam_channel::Receiver<WindowCommand>,
    ) -> Pane {
        let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();
        test_pane_with(id, command_event_rx, window_cmd_rx)
    }

    /// Build a two-tab `TabManager` (tab 0 active, tab 1 non-active) whose
    /// panes have caller-visible `WindowCommand` senders, for the
    /// discard-rule tests below.
    fn two_tab_manager_with_window_cmd_senders() -> (
        TabManager,
        crossbeam_channel::Sender<WindowCommand>,
        crossbeam_channel::Sender<WindowCommand>,
    ) {
        let mut ids = PaneIdGenerator::new(0);
        let (active_tx, active_rx) = crossbeam_channel::unbounded();
        let (bg_tx, bg_rx) = crossbeam_channel::unbounded();
        let active_pane = test_window_manip_pane(ids.next_id(), active_rx);
        let bg_pane = test_window_manip_pane(ids.next_id(), bg_rx);

        let mut tabs = TabManager::new(Tab::new(TabId::first(), active_pane));
        tabs.add_tab(Tab::new(TabId::offset(1), bg_pane));
        // `add_tab` switches to the new tab; restore tab 0 as active so tab
        // 1 is the non-active tab under test, mirroring
        // `drain_command_finished_events_flags_only_the_non_active_tab`.
        if let Err(e) = tabs.switch_to(0) {
            panic!("switch back to tab 0: {e}");
        }

        (tabs, active_tx, bg_tx)
    }

    #[test]
    fn drain_window_manipulation_commands_only_broadcasts_title_for_the_active_pane() {
        let (mut tabs, active_tx, bg_tx) = two_tab_manager_with_window_cmd_senders();

        // Every pane's own `title` field updates regardless of active
        // state (`rendering::handle_window_manipulation` always does
        // `tab_title.clone_from(&title)`) — that is NOT the discriminator.
        // What must differ is whether the shared OS window title bar is
        // asserted via `ViewportCommand::Title`, which only the active
        // tab's active pane may do.
        if let Err(e) = active_tx.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("active-title".to_owned()),
        )) {
            panic!("send to active pane: {e}");
        }
        if let Err(e) = bg_tx.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("bg-title".to_owned()),
        )) {
            panic!("send to bg pane: {e}");
        }

        let config = Config::default();
        let ctx = egui::Context::default();
        let mut events = None;
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            events = Some(drain_in_frame(
                ui,
                &mut tabs,
                WindowFocus::Focused,
                WindowId::for_test(1),
                &config,
            ));
        });
        full_output.textures_delta.clear();
        let Some(events) = events else {
            panic!("closure runs synchronously inside run_ui");
        };

        let title_commands: Vec<String> = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|vp| {
                vp.commands
                    .iter()
                    .filter_map(|c| match c {
                        egui::ViewportCommand::Title(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        assert_eq!(
            title_commands,
            vec!["active-title".to_owned()],
            "only the active tab's active pane may assert the shared OS window title"
        );

        // This scenario produces no OSC 9/99/52 events; a title-only frame
        // must not spuriously populate any of the routed vectors.
        assert!(events.osc_notifications.is_empty());
        assert!(events.osc99_requests.is_empty());
        assert_eq!(events.osc52_events.toasts, []);
    }

    fn title_effect(text: &str) -> ViewportEffect {
        ViewportEffect::Command(egui::ViewportCommand::Title(text.to_owned()))
    }

    /// What a pass without a frame queued is applied by the next frame ahead of
    /// that frame's own drain, in arrival order, and the queue is left empty.
    #[test]
    fn a_frame_applies_the_effects_a_frameless_pass_queued_before_its_own() {
        let (mut tabs, active_tx, _bg_tx) = two_tab_manager_with_window_cmd_senders();
        let config = Config::default();
        let cell = CellPixels {
            width: 8,
            height: 16,
        };
        let mut remembered = ViewportFacts::unknown();
        let mut pending = PendingViewportEffects::default();

        if let Err(e) = active_tx.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("from the hidden pass".to_owned()),
        )) {
            panic!("send: {e}");
        }
        let (_events, hidden_effects) = drain_window_commands_without_frame(
            &remembered,
            &mut tabs,
            cell,
            WindowFocus::Unfocused,
            WindowMinimized::Minimized,
            WindowId::for_test(1),
            &config,
        );
        settle_frameless_effects(
            hidden_effects,
            WindowId::for_test(1),
            &RecordingSink::default(),
            &mut remembered,
            &mut pending,
        );

        if let Err(e) = active_tx.send(WindowCommand::Viewport(
            WindowManipulation::SetTitleBarText("from the frame".to_owned()),
        )) {
            panic!("send: {e}");
        }
        let (_events, effects) = drain_for_frame(
            &ViewportFacts::unknown(),
            &mut pending,
            &mut tabs,
            cell,
            WindowFocus::Focused,
            WindowId::for_test(1),
            &config,
        );

        assert_eq!(
            effects,
            vec![
                title_effect("from the hidden pass"),
                title_effect("from the frame")
            ],
            "the older effect is applied first"
        );
        assert!(pending.is_empty(), "the frame took the queue");
    }

    /// A frame remembers the facts it read, for the pass without a frame that
    /// follows it.
    #[test]
    fn a_frame_remembers_its_facts_for_a_pass_without_a_frame() {
        let (mut tabs, _active_tx, _bg_tx) = two_tab_manager_with_window_cmd_senders();
        let config = Config::default();
        let mut last_facts = None;
        let mut pending = PendingViewportEffects::default();

        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .title = Some("title in the frame".to_owned());
        let mut full_output = ctx.run_ui(raw, |ui| {
            let _ = drain_frame_window_commands(
                ui,
                ViewportMemory {
                    last_facts: &mut last_facts,
                    pending: &mut pending,
                },
                &mut tabs,
                CellPixels {
                    width: 8,
                    height: 16,
                },
                WindowFocus::Focused,
                WindowId::for_test(1),
                &config,
            );
        });
        full_output.textures_delta.clear();

        assert_eq!(
            last_facts.and_then(|facts| facts.title),
            Some("title in the frame".to_owned())
        );
    }

    #[test]
    fn drain_window_manipulation_commands_discards_viewport_mutation_for_non_active_pane() {
        let (mut tabs, active_tx, bg_tx) = two_tab_manager_with_window_cmd_senders();

        // `MinimizeWindow` is one of the viewport-mutating commands that
        // `rendering::handle_window_manipulation` discards outright
        // (`{}`, no title/report/clipboard side effect at all) when
        // `!flags.is_active` — a non-active pane must not be able to
        // minimize the shared OS window.
        if let Err(e) = active_tx.send(WindowCommand::Viewport(WindowManipulation::MinimizeWindow))
        {
            panic!("send to active pane: {e}");
        }
        if let Err(e) = bg_tx.send(WindowCommand::Viewport(WindowManipulation::MinimizeWindow)) {
            panic!("send to bg pane: {e}");
        }

        // Window operations are refused by default; this test is about the
        // active/inactive discrimination, so opt in.
        let mut config = Config::default();
        config.security.allow_window_ops = true;
        let ctx = egui::Context::default();
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = drain_in_frame(
                ui,
                &mut tabs,
                WindowFocus::Focused,
                WindowId::for_test(1),
                &config,
            );
        });
        full_output.textures_delta.clear();

        let minimize_commands: usize = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(0, |vp| {
                vp.commands
                    .iter()
                    .filter(|c| matches!(c, egui::ViewportCommand::Minimized(true)))
                    .count()
            });

        assert_eq!(
            minimize_commands, 1,
            "exactly one Minimized(true) command must reach the OS window — from the \
             active pane only, never from the non-active tab's discarded copy"
        );
    }

    #[test]
    fn drain_window_manipulation_commands_refuses_window_ops_by_default() {
        let (mut tabs, active_tx, _bg_tx) = two_tab_manager_with_window_cmd_senders();
        if let Err(e) = active_tx.send(WindowCommand::Viewport(WindowManipulation::MinimizeWindow))
        {
            panic!("send to active pane: {e}");
        }

        // The default config leaves `[security] allow_window_ops` off.
        let config = Config::default();
        assert!(!config.security.allow_window_ops);
        let ctx = egui::Context::default();
        // No painter here: defuse the `TexturesDelta` drop-bomb (A2 in
        // EGUI_UPGRADE_ASSUMPTIONS.md).
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = drain_in_frame(
                ui,
                &mut tabs,
                WindowFocus::Focused,
                WindowId::for_test(1),
                &config,
            );
        });
        full_output.textures_delta.clear();

        let viewport_commands = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(0, |vp| {
                vp.commands
                    .iter()
                    // Only the commands a window operation can produce; egui
                    // sends others of its own (e.g. `SetTheme` on frame one).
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
                    .count()
            });
        assert_eq!(
            viewport_commands, 0,
            "a minimize request must not reach the OS window unless allow_window_ops is on"
        );
    }

    #[test]
    fn drain_window_manipulation_commands_bounds_every_panes_title_stack() {
        use crate::gui::title_stack::MAX_TITLE_STACK_DEPTH;

        let (mut tabs, active_tx, bg_tx) = two_tab_manager_with_window_cmd_senders();
        for _ in 0..5000 {
            for tx in [&active_tx, &bg_tx] {
                if let Err(e) = tx.send(WindowCommand::Viewport(
                    WindowManipulation::SaveWindowTitleToStack(
                        freminal_common::buffer_states::window_manipulation::TitleStackTarget::Both,
                    ),
                )) {
                    panic!("send save-title: {e}");
                }
            }
        }

        let config = Config::default();
        let ctx = egui::Context::default();
        // No painter here: defuse the `TexturesDelta` drop-bomb (A2 in
        // EGUI_UPGRADE_ASSUMPTIONS.md).
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = drain_in_frame(
                ui,
                &mut tabs,
                WindowFocus::Focused,
                WindowId::for_test(1),
                &config,
            );
        });
        full_output.textures_delta.clear();

        let depths: Vec<usize> = tabs
            .iter()
            .filter_map(|tab| tab.active_pane().map(|p| p.title_stack.len()))
            .collect();
        assert_eq!(depths, vec![MAX_TITLE_STACK_DEPTH, MAX_TITLE_STACK_DEPTH]);
    }

    // ── Per-pane OSC 99 state ───────────────────────────────

    fn sample_osc99_notification() -> Notification99Data {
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

    /// The display requests among a frame's OSC 99 requests, in order.
    fn osc99_displays(
        events: &super::WindowManipulationEvents,
    ) -> Vec<&crate::gui::osc99::Osc99DisplayRequest> {
        events
            .osc99_requests
            .iter()
            .filter_map(|request| match request {
                Osc99Request::Display(display) => Some(display.as_ref()),
                Osc99Request::Control(_) | Osc99Request::PrimeIcon(_) => None,
            })
            .collect()
    }

    /// Drain a frame where both the active and the background tab's pane
    /// emitted an OSC 99 notification, with the given window focus.
    fn drain_osc99_from_two_tabs(
        window_focus: WindowFocus,
    ) -> (super::WindowManipulationEvents, PaneId, PaneId) {
        drain_command_from_two_tabs(window_focus, || {
            WindowManipulation::Notification99(Box::new(sample_osc99_notification()))
        })
    }

    /// Drain a frame where both the active and the background tab's pane
    /// emitted the window command `make` builds, with the given window focus.
    fn drain_command_from_two_tabs(
        window_focus: WindowFocus,
        make: impl Fn() -> WindowManipulation,
    ) -> (super::WindowManipulationEvents, PaneId, PaneId) {
        let (mut tabs, active_tx, bg_tx) = two_tab_manager_with_window_cmd_senders();
        let tab_ids: Vec<PaneId> = tabs
            .iter()
            .map(|t| match t.pane_tree.iter_panes() {
                Ok(panes) => panes[0].id,
                Err(e) => panic!("pane tree must resolve: {e}"),
            })
            .collect();
        let (active_id, bg_id) = (tab_ids[0], tab_ids[1]);

        for tx in [&active_tx, &bg_tx] {
            if let Err(e) = tx.send(WindowCommand::Report(make())) {
                panic!("send window command: {e}");
            }
        }

        let config = Config::default();
        let ctx = egui::Context::default();
        let mut events = None;
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            events = Some(drain_in_frame(
                ui,
                &mut tabs,
                window_focus,
                WindowId::for_test(5),
                &config,
            ));
        });
        full_output.textures_delta.clear();
        let Some(events) = events else {
            panic!("closure runs synchronously inside run_ui");
        };
        (events, active_id, bg_id)
    }

    #[test]
    fn drain_computes_osc99_origin_and_state_per_pane_across_tabs() {
        let (events, active_id, bg_id) = drain_osc99_from_two_tabs(WindowFocus::Focused);

        let displays = osc99_displays(&events);
        assert_eq!(displays.len(), 2);
        let by_pane = |id: PaneId| {
            displays
                .iter()
                .copied()
                .find(|r| r.origin.pane_id == id)
                .unwrap_or_else(|| panic!("a request from pane {id:?}"))
        };

        let active = by_pane(active_id);
        assert_eq!(active.origin.window_id, WindowId::for_test(5));
        assert_eq!(active.pane_state.focus, PaneKeyboardFocus::Focused);
        assert_eq!(active.pane_state.visibility, PaneVisibility::Visible);

        let background = by_pane(bg_id);
        assert_eq!(background.origin.window_id, WindowId::for_test(5));
        assert_eq!(background.pane_state.focus, PaneKeyboardFocus::Unfocused);
        assert_eq!(background.pane_state.visibility, PaneVisibility::Hidden);
    }

    #[test]
    fn drain_marks_notifications_and_clipboard_toasts_with_their_pane() {
        let (events, active_id, bg_id) = drain_command_from_two_tabs(WindowFocus::Focused, || {
            WindowManipulation::Notification {
                kind: NotificationKind::OscText,
                source: OscNotifySource::Osc9,
                title: None,
                body: "done".to_owned(),
            }
        });
        let origins: Vec<_> = events.osc_notifications.iter().map(|r| r.origin).collect();
        let window = WindowId::for_test(5);
        assert_eq!(
            origins,
            [Some((window, active_id)), Some((window, bg_id))],
            "OSC 9"
        );

        let (events, active_id, bg_id) = drain_command_from_two_tabs(WindowFocus::Focused, || {
            WindowManipulation::ClipboardReadDenied
        });
        let origins: Vec<_> = events
            .osc52_events
            .toasts
            .iter()
            .map(|t| t.origin)
            .collect();
        assert_eq!(
            origins,
            [(window, active_id), (window, bg_id)],
            "a blocked clipboard read"
        );
    }

    #[test]
    fn drain_carries_osc99_icon_priming_from_every_pane_across_tabs() {
        let (events, _, _) = drain_command_from_two_tabs(WindowFocus::Focused, || {
            WindowManipulation::Osc99CacheIcon {
                key: "k".to_owned(),
                data: vec![1, 2, 3],
            }
        });

        assert_eq!(events.osc99_requests.len(), 2);
        for request in &events.osc99_requests {
            let Osc99Request::PrimeIcon(prime) = request else {
                panic!("expected an icon priming, got {request:?}");
            };
            assert_eq!(prime.key, "k");
            assert_eq!(prime.data, [1, 2, 3]);
        }
    }

    #[test]
    fn drain_marks_every_pane_unfocused_and_hidden_when_the_window_is_unfocused() {
        let (events, _, _) = drain_osc99_from_two_tabs(WindowFocus::Unfocused);

        let displays = osc99_displays(&events);
        assert_eq!(displays.len(), 2);
        for request in displays {
            assert_eq!(request.pane_state.focus, PaneKeyboardFocus::Unfocused);
            assert_eq!(request.pane_state.visibility, PaneVisibility::Hidden);
        }
    }

    /// Multi-pane and zoom cases are covered through the pure per-pane
    /// helper: building a split pane tree headlessly would need a real PTY
    /// per pane, and the helper is exactly what the drain loop calls.
    #[test]
    fn osc99_pane_state_distinguishes_panes_within_one_tab() {
        let mut ids = PaneIdGenerator::new(0);
        let first = ids.next_id();
        let second = ids.next_id();
        let state_of = |zoomed: Option<PaneId>, pane: PaneId| {
            osc99_pane_state(
                WindowFocus::Focused,
                WindowMinimized::Restored,
                TabActivity::Active,
                first,
                zoomed,
                pane,
            )
        };

        // No zoom: the tab's active pane is focused, the other is visible only.
        let s = state_of(None, first);
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Focused, PaneVisibility::Visible)
        );
        let s = state_of(None, second);
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Unfocused, PaneVisibility::Visible)
        );

        // The active pane zoomed: the other pane is occluded.
        let s = state_of(Some(first), first);
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Focused, PaneVisibility::Visible)
        );
        let s = state_of(Some(first), second);
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Unfocused, PaneVisibility::Hidden)
        );

        // The other pane zoomed: the (active) pane is occluded yet still the
        // tab's active pane, so it keeps keyboard focus.
        let s = state_of(Some(second), first);
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Focused, PaneVisibility::Hidden)
        );
    }

    #[test]
    fn osc99_pane_state_uses_the_tabs_own_active_pane_and_activity() {
        let mut ids = PaneIdGenerator::new(0);
        let pane = ids.next_id();
        let other = ids.next_id();

        // A background tab's active pane is not focused and not visible.
        let s = osc99_pane_state(
            WindowFocus::Focused,
            WindowMinimized::Restored,
            TabActivity::Background,
            pane,
            None,
            pane,
        );
        assert_eq!(
            (s.focus, s.visibility),
            (PaneKeyboardFocus::Unfocused, PaneVisibility::Hidden)
        );

        // A minimised window hides an otherwise-visible pane.
        let s = osc99_pane_state(
            WindowFocus::Focused,
            WindowMinimized::Minimized,
            TabActivity::Active,
            other,
            None,
            pane,
        );
        assert_eq!(s.visibility, PaneVisibility::Hidden);
    }
}
