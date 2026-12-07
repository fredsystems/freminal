// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the window-command drain reads from egui and what it asks egui to do.
//!
//! The drain that answers an application's window queries (`CSI t` reports,
//! title and clipboard operations) used to take an `egui::Ui`, so it could only
//! run inside a frame. Everything it needs from egui is now one value,
//! [`ViewportFacts`], read in one place ([`ViewportFacts::refresh_from_ui`]); every
//! egui side effect it causes is one value, [`ViewportEffect`], appended to a
//! list. With both separated out the drain itself is egui-free, so it can run
//! from a window that receives no frames, using the facts of the last frame
//! that did, and leave its effects queued ([`PendingViewportEffects`]) for the
//! next frame to apply. What a window that is not shown cannot wait for (its
//! OS title, a request for the user's attention) is applied at once through a
//! [`FramelessHost`] ([`settle_frameless_effects`]).
//!
//! Invariants:
//! * Facts are a snapshot. A drain that runs outside a frame sees the facts of
//!   the last frame, so a query after a queued effect sees the state from
//!   before that effect, exactly as a query after a viewport command inside a
//!   frame does (egui applies viewport commands after the pass).
//! * Effects keep arrival order, in a frame and across a frameless pass.
//! * The queue of effects waiting for a frame is bounded
//!   ([`MAX_PENDING_VIEWPORT_EFFECTS`]).

use std::collections::VecDeque;

use egui::{Rect, Vec2, ViewportCommand};
use freminal_windowing::{UserAttention, WindowHandle, WindowId};

use super::follow_up_frame::RepaintSink;
use super::osc99::WindowMinimized;

/// Everything the window-command drain reads from egui.
///
/// An `Option` is an `Option` because egui gives one (a Wayland compositor may
/// not tell the window its outer rectangle, for one): the drain's fallbacks for
/// the missing value apply unchanged.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ViewportFacts {
    /// Whether the window is minimized.
    pub(super) minimized: WindowMinimized,
    /// The window's outer rectangle, if egui knows it.
    pub(super) outer_rect: Option<Rect>,
    /// The window's inner rectangle, if egui knows it.
    pub(super) inner_rect: Option<Rect>,
    /// The full area available to egui (`Context::viewport_rect`).
    pub(super) viewport_rect: Rect,
    /// The area safe for content (`InputState::content_rect`): the window
    /// content rectangle the chrome size is measured against.
    pub(super) content_rect: Rect,
    /// The size still available to the ui the drain runs in, in points.
    pub(super) available_size: Vec2,
    /// Physical pixels per point of the window.
    pub(super) pixels_per_point: f32,
    /// Physical pixels per point of the monitor, if egui knows it.
    pub(super) native_pixels_per_point: Option<f32>,
    /// The monitor's size in points, if egui knows it.
    pub(super) monitor_size: Option<Vec2>,
    /// The window title egui was given, if any.
    pub(super) title: Option<String>,
}

impl ViewportFacts {
    /// The facts of the frame `ui` belongs to, as a new value (for tests; the
    /// frame loop refreshes its remembered facts with [`Self::refresh_from_ui`]).
    #[cfg(test)]
    pub(super) fn from_ui(ui: &egui::Ui) -> Self {
        let mut facts = Self::unknown();
        facts.refresh_from_ui(ui);
        facts
    }

    /// Overwrite these facts with the ones of the frame `ui` belongs to.
    ///
    /// This is the one place the drain's inputs are read from egui. Read under
    /// a single lock of the egui context and written in place, so the title's
    /// buffer is reused rather than reallocated: the frame loop does this once
    /// per frame.
    pub(super) fn refresh_from_ui(&mut self, ui: &egui::Ui) {
        use egui::emath::GuiRounding as _;

        self.available_size = ui.available_size();
        ui.ctx().input(|i| {
            let viewport = i.viewport();
            self.minimized = WindowMinimized::from_bool(viewport.minimized.unwrap_or(false));
            self.outer_rect = viewport.outer_rect;
            self.inner_rect = viewport.inner_rect;
            self.monitor_size = viewport.monitor_size;
            self.native_pixels_per_point = viewport.native_pixels_per_point;
            // `Option::clone_from` reuses the existing `String`'s buffer.
            self.title.clone_from(&viewport.title);
            // `Context::viewport_rect` is the input's rectangle rounded to the
            // ui grid; the same rounding is applied here.
            self.viewport_rect = i.viewport_rect().round_ui();
            self.content_rect = i.content_rect();
            self.pixels_per_point = i.pixels_per_point;
        });
    }

    /// Facts with every optional value absent: the value a window's remembered
    /// facts start as, to be overwritten by [`Self::refresh_from_ui`] before
    /// any drain reads them, and the base from which tests build the facts
    /// that exercise the drain's fallbacks.
    pub(super) const fn unknown() -> Self {
        Self {
            minimized: WindowMinimized::Restored,
            outer_rect: None,
            inner_rect: None,
            viewport_rect: Rect::ZERO,
            content_rect: Rect::ZERO,
            available_size: Vec2::ZERO,
            pixels_per_point: 1.0,
            native_pixels_per_point: None,
            monitor_size: None,
            title: None,
        }
    }

    /// These facts with the window's minimized state replaced by one that is
    /// fresher than the facts themselves.
    pub(super) const fn with_minimized(mut self, minimized: WindowMinimized) -> Self {
        self.minimized = minimized;
        self
    }
}

/// One egui side effect the window-command drain causes.
///
/// The drain produces these in the order it handles the commands; they are
/// applied in that order, by the frame that drained them or, when the drain ran
/// without a frame, by the next frame.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ViewportEffect {
    /// A command for the window: move, resize, minimize or restore, maximize,
    /// fullscreen, title, user attention.
    Command(ViewportCommand),
    /// Put this text on the system clipboard (OSC 52 write).
    CopyText(String),
    /// Switch fullscreen on or off, resolved against the fullscreen state at
    /// the time the effect is applied.
    ToggleFullscreen,
}

/// What a later effect of the same kind makes redundant.
///
/// Used when the queue of pending effects is full: the oldest effect in the
/// same slot is dropped first, since the newer one overrides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffectSlot {
    Title,
    OuterPosition,
    InnerSize,
    Minimized,
    Maximized,
    Fullscreen,
    Clipboard,
}

impl ViewportEffect {
    /// Apply the effect to the window `ctx` belongs to.
    pub(super) fn apply(self, ctx: &egui::Context) {
        match self {
            Self::Command(command) => ctx.send_viewport_cmd(command),
            Self::CopyText(text) => ctx.copy_text(text),
            Self::ToggleFullscreen => {
                let current = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!current));
            }
        }
    }

    /// The slot a later effect of the same kind overrides, if this effect
    /// overrides an earlier one at all. A toggle does not: it composes with
    /// whatever fullscreen state precedes it.
    const fn slot(&self) -> Option<EffectSlot> {
        match self {
            Self::Command(ViewportCommand::Title(_)) => Some(EffectSlot::Title),
            Self::Command(ViewportCommand::OuterPosition(_)) => Some(EffectSlot::OuterPosition),
            Self::Command(ViewportCommand::InnerSize(_)) => Some(EffectSlot::InnerSize),
            Self::Command(ViewportCommand::Minimized(_)) => Some(EffectSlot::Minimized),
            Self::Command(ViewportCommand::Maximized(_)) => Some(EffectSlot::Maximized),
            Self::Command(ViewportCommand::Fullscreen(_)) => Some(EffectSlot::Fullscreen),
            Self::CopyText(_) => Some(EffectSlot::Clipboard),
            Self::Command(_) | Self::ToggleFullscreen => None,
        }
    }
}

/// The most effects a window holds while waiting for a frame.
///
/// Effects only accumulate from commands the panes' window-command budgets
/// already cap, but a window that stays hidden for hours drains every pane
/// every 50 ms, and a shell sets its title at every prompt. The cap bounds what
/// such a window holds.
pub(super) const MAX_PENDING_VIEWPORT_EFFECTS: usize = 256;

/// The effects a drain outside a frame caused, waiting for the next frame to
/// apply them.
///
/// Arrival order is kept. The queue is bounded by
/// [`MAX_PENDING_VIEWPORT_EFFECTS`]: when it is full, pushing drops the oldest
/// queued effect that the new one overrides (an earlier title, move, resize,
/// minimize, maximize, fullscreen or clipboard write), or, when the new effect
/// overrides nothing queued, the oldest effect of all. The final state a frame
/// applies is the same as without the cap whenever the dropped effect was
/// overridden; it differs only for a flood of effects that override nothing
/// (user-attention requests, fullscreen toggles), where the oldest are lost.
/// Each drop is counted and logged at debug.
#[derive(Debug, Default)]
pub(super) struct PendingViewportEffects {
    queue: VecDeque<ViewportEffect>,
    dropped: u64,
}

impl PendingViewportEffects {
    /// Queue `effect` after every effect already queued.
    pub(super) fn push(&mut self, effect: ViewportEffect) {
        if self.queue.len() >= MAX_PENDING_VIEWPORT_EFFECTS {
            let overridden = effect.slot().and_then(|slot| {
                self.queue
                    .iter()
                    .position(|queued| queued.slot() == Some(slot))
            });
            // Dropping the oldest of the same slot keeps the newest of it; with
            // none to override, the oldest effect overall goes.
            let victim = overridden.unwrap_or(0);
            self.queue.remove(victim);
            self.dropped = self.dropped.saturating_add(1);
            tracing::debug!(
                dropped = self.dropped,
                "pending viewport effects full; dropped one"
            );
        }
        self.queue.push_back(effect);
    }

    /// Take every queued effect, in arrival order.
    pub(super) fn take(&mut self) -> Vec<ViewportEffect> {
        self.queue.drain(..).collect()
    }

    /// Whether no effect is waiting.
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Number of effects waiting.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.queue.len()
    }

    /// How many effects the cap has dropped since this was created.
    #[cfg(test)]
    pub(super) const fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// What a pass without a frame does outside the window's own state: wake other
/// windows, change the OS window, close it.
///
/// A trait so the pass is driven in tests without an event loop:
/// [`WindowHandle`] is the live implementation, and tests use a recording one.
/// Every operation is for a window that gets no frames, so each must take
/// effect without one.
pub(super) trait FramelessHost: RepaintSink {
    /// Set the OS window's title now.
    fn set_title(&self, window_id: WindowId, title: &str);

    /// Ask for the user's attention to the window now: after the window is
    /// shown the request would be pointless.
    fn request_user_attention(&self, window_id: WindowId, kind: egui::UserAttentionType);

    /// Ask for the window to be closed the way an OS close request would be.
    fn request_close(&self, window_id: WindowId);
}

impl FramelessHost for WindowHandle<'_> {
    fn set_title(&self, window_id: WindowId, title: &str) {
        // Inherent method of the same name: this delegates, it does not recurse.
        Self::set_title(self, window_id, title);
    }

    fn request_user_attention(&self, window_id: WindowId, kind: egui::UserAttentionType) {
        let kind = match kind {
            egui::UserAttentionType::Informational => UserAttention::Informational,
            egui::UserAttentionType::Critical => UserAttention::Critical,
            egui::UserAttentionType::Reset => UserAttention::Reset,
        };
        Self::request_user_attention(self, window_id, kind);
    }

    fn request_close(&self, window_id: WindowId) {
        Self::request_close(self, window_id);
    }
}

/// Settle the effects one drain without a frame produced: apply at once what a
/// window that is not shown cannot wait for, queue the rest for its next frame.
///
/// * The last [`ViewportCommand::Title`] is applied to the OS window at once
///   through `host`, so a hidden window's title (shown by a taskbar or a
///   workspace overview) follows the shell. It is queued as well: egui keeps
///   its own record of the title, and the next frame must bring it in line with
///   the OS window's. Earlier titles of the same drain are overridden and only
///   queued.
/// * The same title is folded into `facts`, the facts the next pass without a
///   frame answers from. Only the title: it is what the next frame would read
///   back from egui once the queued title is applied, so a `ReportTitle`,
///   `ReportIconLabel` or `SaveWindowTitleToStack` after a title change sees
///   the new one. Every other fact can only be read by a frame and stays the
///   last frame's.
/// * The last [`ViewportCommand::RequestUserAttention`] is applied at once
///   through `host` and is **not** queued: attention asked for when the window
///   is finally shown is useless.
/// * Every other effect is queued, in arrival order.
pub(super) fn settle_frameless_effects(
    effects: Vec<ViewportEffect>,
    window_id: WindowId,
    host: &impl FramelessHost,
    facts: &mut ViewportFacts,
    pending: &mut PendingViewportEffects,
) {
    let last_title = effects
        .iter()
        .rposition(|effect| matches!(effect, ViewportEffect::Command(ViewportCommand::Title(_))));
    let last_attention = effects.iter().rposition(|effect| {
        matches!(
            effect,
            ViewportEffect::Command(ViewportCommand::RequestUserAttention(_))
        )
    });
    for (index, effect) in effects.into_iter().enumerate() {
        match effect {
            ViewportEffect::Command(ViewportCommand::RequestUserAttention(kind)) => {
                if Some(index) == last_attention {
                    host.request_user_attention(window_id, kind);
                }
            }
            ViewportEffect::Command(ViewportCommand::Title(title)) => {
                if Some(index) == last_title {
                    host.set_title(window_id, &title);
                    match &mut facts.title {
                        Some(remembered) => remembered.clone_from(&title),
                        none => *none = Some(title.clone()),
                    }
                }
                pending.push(ViewportEffect::Command(ViewportCommand::Title(title)));
            }
            other => pending.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::RecordingSink;

    fn title(text: &str) -> ViewportEffect {
        ViewportEffect::Command(ViewportCommand::Title(text.to_owned()))
    }

    #[test]
    fn effects_keep_arrival_order() {
        let mut pending = PendingViewportEffects::default();
        let first = title("a");
        let second = ViewportEffect::CopyText("clip".to_owned());
        let third = ViewportEffect::Command(ViewportCommand::Minimized(true));
        pending.push(first.clone());
        pending.push(second.clone());
        pending.push(third.clone());

        assert_eq!(pending.take(), vec![first, second, third]);
        assert!(pending.is_empty(), "taking empties the queue");
    }

    #[test]
    fn a_full_queue_drops_the_oldest_effect_the_new_one_overrides() {
        let mut pending = PendingViewportEffects::default();
        pending.push(ViewportEffect::Command(ViewportCommand::Minimized(true)));
        pending.push(title("old"));
        pending.push(title("middle"));
        for n in 0..(MAX_PENDING_VIEWPORT_EFFECTS - 3) {
            pending.push(ViewportEffect::Command(ViewportCommand::OuterPosition(
                egui::pos2(f32::from(u16::try_from(n).unwrap_or(0)), 0.0),
            )));
        }
        assert_eq!(pending.len(), MAX_PENDING_VIEWPORT_EFFECTS);

        pending.push(title("new"));

        assert_eq!(pending.len(), MAX_PENDING_VIEWPORT_EFFECTS, "the cap holds");
        assert_eq!(pending.dropped(), 1);
        let kept = pending.take();
        assert!(!kept.contains(&title("old")), "the oldest title went");
        assert!(kept.contains(&title("middle")), "a newer title stays");
        assert_eq!(kept.last(), Some(&title("new")), "the new effect is last");
        assert_eq!(
            kept.first(),
            Some(&ViewportEffect::Command(ViewportCommand::Minimized(true))),
            "an effect of another kind keeps its place"
        );
    }

    #[test]
    fn a_full_queue_with_nothing_to_override_drops_the_oldest_effect() {
        let mut pending = PendingViewportEffects::default();
        let attention = || {
            ViewportEffect::Command(ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ))
        };
        pending.push(ViewportEffect::CopyText("first".to_owned()));
        for _ in 1..MAX_PENDING_VIEWPORT_EFFECTS {
            pending.push(attention());
        }

        // A toggle overrides nothing, so the oldest effect overall is dropped.
        pending.push(ViewportEffect::ToggleFullscreen);

        assert_eq!(pending.len(), MAX_PENDING_VIEWPORT_EFFECTS);
        assert_eq!(pending.dropped(), 1);
        let kept = pending.take();
        assert!(!kept.contains(&ViewportEffect::CopyText("first".to_owned())));
        assert_eq!(kept.last(), Some(&ViewportEffect::ToggleFullscreen));
    }

    #[test]
    fn the_cap_holds_however_many_effects_arrive() {
        let mut pending = PendingViewportEffects::default();
        for n in 0..(MAX_PENDING_VIEWPORT_EFFECTS * 4) {
            pending.push(title(&n.to_string()));
        }

        assert_eq!(pending.len(), MAX_PENDING_VIEWPORT_EFFECTS);
        let kept = pending.take();
        assert_eq!(
            kept.last(),
            Some(&title(&(MAX_PENDING_VIEWPORT_EFFECTS * 4 - 1).to_string())),
            "the newest title always survives"
        );
    }

    #[test]
    fn unknown_facts_have_no_optional_values() {
        let facts = ViewportFacts::unknown();
        assert_eq!(facts.minimized, WindowMinimized::Restored);
        assert!(facts.outer_rect.is_none());
        assert!(facts.inner_rect.is_none());
        assert!(facts.monitor_size.is_none());
        assert!(facts.title.is_none());
    }

    #[test]
    fn with_minimized_replaces_only_the_minimized_state() {
        let facts = ViewportFacts::unknown().with_minimized(WindowMinimized::Minimized);
        assert_eq!(
            facts,
            ViewportFacts {
                minimized: WindowMinimized::Minimized,
                ..ViewportFacts::unknown()
            },
            "everything else is untouched"
        );
    }

    #[test]
    fn from_ui_reads_the_facts_of_the_frame() {
        let mut raw = egui::RawInput::default();
        let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.monitor_size = Some(egui::vec2(1920.0, 1080.0));
        viewport.minimized = Some(true);
        viewport.title = Some("hello".to_owned());
        viewport.native_pixels_per_point = Some(1.5);
        viewport.inner_rect = Some(Rect::from_min_size(
            egui::pos2(10.0, 20.0),
            egui::vec2(800.0, 600.0),
        ));

        let ctx = egui::Context::default();
        let mut facts = None;
        let mut full_output = ctx.run_ui(raw, |ui| {
            facts = Some(ViewportFacts::from_ui(ui));
        });
        full_output.textures_delta.clear();

        let facts = facts.expect("the pass ran");
        assert_eq!(facts.minimized, WindowMinimized::Minimized);
        assert_eq!(facts.monitor_size, Some(egui::vec2(1920.0, 1080.0)));
        assert_eq!(facts.title.as_deref(), Some("hello"));
        assert_eq!(facts.native_pixels_per_point, Some(1.5));
        assert_eq!(
            facts.inner_rect.map(|r| r.size()),
            Some(egui::vec2(800.0, 600.0))
        );
    }

    /// Refreshing remembered facts overwrites every value with the frame's,
    /// including values the frame no longer has.
    #[test]
    fn refresh_from_ui_overwrites_every_remembered_value() {
        let mut facts = ViewportFacts::unknown();
        facts.title = Some("stale title".to_owned());
        facts.minimized = WindowMinimized::Minimized;
        facts.monitor_size = Some(egui::vec2(1.0, 1.0));

        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            facts.refresh_from_ui(ui);
        });
        full_output.textures_delta.clear();

        assert_eq!(facts.title, None, "the frame has no title");
        assert_eq!(facts.minimized, WindowMinimized::Restored);
        assert_eq!(facts.monitor_size, None);
    }

    fn attention(kind: egui::UserAttentionType) -> ViewportEffect {
        ViewportEffect::Command(ViewportCommand::RequestUserAttention(kind))
    }

    const HIDDEN: u64 = 7;

    fn settle(
        effects: Vec<ViewportEffect>,
        facts: &mut ViewportFacts,
    ) -> (RecordingSink, PendingViewportEffects) {
        let host = RecordingSink::default();
        let mut pending = PendingViewportEffects::default();
        settle_frameless_effects(
            effects,
            WindowId::for_test(HIDDEN),
            &host,
            facts,
            &mut pending,
        );
        (host, pending)
    }

    #[test]
    fn a_title_is_applied_to_the_os_window_at_once_and_also_queued() {
        let mut facts = ViewportFacts::unknown();

        let (host, mut pending) = settle(vec![title("first"), title("last")], &mut facts);

        assert_eq!(
            host.titles(),
            vec![(WindowId::for_test(HIDDEN), "last".to_owned())],
            "only the title that overrides the others is set"
        );
        assert_eq!(
            pending.take(),
            vec![title("first"), title("last")],
            "egui's own record of the title is brought in line by the next frame"
        );
    }

    #[test]
    fn the_last_title_is_remembered_in_the_facts() {
        let mut facts = ViewportFacts {
            title: Some("old".to_owned()),
            ..ViewportFacts::unknown()
        };

        let _ = settle(vec![title("new")], &mut facts);
        assert_eq!(facts.title.as_deref(), Some("new"));

        let mut untitled = ViewportFacts::unknown();
        let _ = settle(vec![title("first")], &mut untitled);
        assert_eq!(untitled.title.as_deref(), Some("first"));
    }

    #[test]
    fn user_attention_is_applied_at_once_and_not_queued() {
        let mut facts = ViewportFacts::unknown();
        let minimize = ViewportEffect::Command(ViewportCommand::Minimized(true));

        let (host, mut pending) = settle(
            vec![
                attention(egui::UserAttentionType::Informational),
                minimize.clone(),
                attention(egui::UserAttentionType::Critical),
            ],
            &mut facts,
        );

        assert_eq!(
            host.attention_requests(),
            vec![(
                WindowId::for_test(HIDDEN),
                egui::UserAttentionType::Critical
            )],
            "a later request replaces an earlier one"
        );
        assert_eq!(
            pending.take(),
            vec![minimize],
            "attention asked for when the window is finally shown is useless"
        );
    }

    #[test]
    fn effects_without_an_immediate_form_are_only_queued_in_order() {
        let mut facts = ViewportFacts::unknown();
        let effects = vec![
            ViewportEffect::Command(ViewportCommand::Maximized(true)),
            ViewportEffect::CopyText("clip".to_owned()),
            ViewportEffect::ToggleFullscreen,
        ];

        let (host, mut pending) = settle(effects.clone(), &mut facts);

        assert_eq!(pending.take(), effects);
        assert_eq!(host.titles(), []);
        assert_eq!(host.attention_requests(), []);
        assert_eq!(facts, ViewportFacts::unknown(), "no title, no change");
    }

    #[test]
    fn apply_sends_a_command_and_resolves_a_toggle_when_applied() {
        let ctx = egui::Context::default();
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ViewportEffect::Command(ViewportCommand::Maximized(true)).apply(ui.ctx());
            ViewportEffect::ToggleFullscreen.apply(ui.ctx());
            ViewportEffect::CopyText("clip".to_owned()).apply(ui.ctx());
        });
        full_output.textures_delta.clear();

        let commands = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|vp| vp.commands.clone())
            .unwrap_or_default();
        assert!(commands.contains(&ViewportCommand::Maximized(true)));
        assert!(
            commands.contains(&ViewportCommand::Fullscreen(true)),
            "not fullscreen when applied, so the toggle turns it on: {commands:?}"
        );
        assert!(
            full_output
                .platform_output
                .commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "clip"))
        );
    }
}
