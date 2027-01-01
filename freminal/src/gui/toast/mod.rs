// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! User-visible transient notifications.
//!
//! Toasts are short messages rendered as an overlay in the top-right corner
//! of every window.  They are used to surface non-fatal errors that used to
//! disappear into `tracing::error!` logs — PTY spawn failures, layout load
//! failures, shader compile errors, and similar.
//!
//! The stack lives at app-level on [`super::FreminalGui`] (not per-window) so
//! a failure that happens before a window exists (e.g. PTY spawn for a new
//! window) still has a place to be reported.  Every window renders the same
//! stack; a dismissal clears the toast for all windows at once.
//!
//! Toasts auto-expire after a kind-dependent duration unless the user hovers
//! over them, in which case the timer is paused.  Error toasts expire after
//! 15 seconds, warnings after 10, and info after 6.  Hovering holds a toast
//! only while it has a timer to hold: [`ToastLifetime::KindDefault`] and
//! [`ToastLifetime::Fixed`]. A toast that never expires on its own
//! ([`ToastLifetime::UntilDismissed`]) has nothing to pause, and an OSC 99
//! `w=` toast is one of those, because its deadline is enforced by the OSC 99
//! registry, not by the toast. The user can dismiss any toast immediately by
//! clicking anywhere on it (the pointer shows a hand over the whole pill); for
//! an ordinary (unkeyed) toast the "x" glyph shown at the pill's right edge
//! is a visual affordance for this, not a separate hit target.
//!
//! Pushing an unkeyed toast that says exactly what one already showing says,
//! in the same place and about the same pane, restarts that toast's timer and
//! makes it the newest instead of showing it twice.
//!
//! A toast may also carry an opaque [`ToastKey`] (see
//! [`ToastStack::push_keyed`]). Keyed toasts have a caller-chosen
//! [`ToastLifetime`] and report what happened to them as [`ToastEvent`]s
//! (drained with [`ToastStack::take_events`]): a click on the pill body is
//! `Activated` then `Closed`, a click on the "x" is `Closed`, and expiry,
//! eviction and [`ToastStack::close_keyed`] are `Closed` (`close_keyed`
//! starts an exit fade, and `Closed` follows when the fade completes).
//! Unkeyed toasts never produce events.
//!
//! Toasts are drawn by a fully-owned OpenGL pass, not egui
//! widgets: [`ToastStack::show`] measures/shapes each toast's text on the
//! main thread (`renderer::toast_text_pass::ToastTextRenderer`), lays it out
//! via [`layout_toasts`](layout::layout_toasts), and hands the resulting pill quads and text runs
//! to a single `PaintCallback` that draws pills
//! (`renderer::toast_pass::ToastRenderer`) then text on top. Hover/dismiss
//! hit-testing is done in owned code against egui's pointer state, since
//! there are no interactive egui widgets to generate `Response`s.

use std::time::{Duration, Instant};

use super::WindowId;
use super::font_manager::FontManager;
use super::icons::ChromeIcon;
use super::renderer::gl_facade::Gl;
use super::renderer::{ToastQuad, ToastRenderState, ToastTextRun};
use crate::gui::panes::PaneId;

mod buttons;
mod hit;
mod input;
mod layout;
#[cfg(test)]
mod test_support;

pub(super) use self::hit::click_area_layer;
use self::hit::{PointerOver, ToastClickPart, ToastTarget};
// The layout types `ToastStack::layout_positioned` takes and returns, for the
// layout benchmark's fixture in `gui`.
pub(super) use self::input::ToastLayoutInput;

// ---------------------------------------------------------------------------
//  Animation constants
// ---------------------------------------------------------------------------
//
// The animation model and layout function below (`Toast::anim`, `ToastAnim`,
// `layout_toasts`, and their supporting types/constants) are wired into the
// fully-owned toast `PaintCallback` by [`ToastStack::show`].

/// Duration of the entry (fade + slide + scale in) animation.
const ANIM_IN: Duration = Duration::from_millis(300);

/// Duration of the exit (fade out) animation, applied to the last slice of a
/// toast's lifetime before it expires.
const ANIM_OUT: Duration = Duration::from_millis(400);

/// Horizontal distance, in logical points, a toast slides in from on entry.
/// For the (current default) right-anchored stack this is a slide-in from
/// further off to the right; [`Toast::anim`]'s `slide_x` is always toward
/// positive X (displaced right), and the layout function decides how that
/// maps onto each anchor.
const SLIDE_IN_PTS: f32 = 24.0;

/// Scale factor a toast animates in from on entry (1.0 = full size, settled).
const SCALE_IN: f32 = 0.92;

/// The shortest a [`ToastLifetime::Fixed`] toast lives: long enough for the
/// entry animation and the exit fade to both complete.
const MIN_FIXED_LIFETIME: Duration = ANIM_IN.saturating_add(ANIM_OUT);

/// Grace window after the last hover during which a toast is held fully
/// visible (its removal timer paused). After this grace, a toast that hover
/// extended past its nominal life fades out over [`ANIM_OUT`]. Keeping this
/// small makes the toast start fading promptly once the pointer leaves.
const HOVER_HOLD: Duration = Duration::from_millis(200);

/// Longest a stack whose toasts are all settled sleeps between frames: the
/// ceiling on the wake-up delay, lowered to the next fade or hold boundary
/// when that is sooner (see [`ToastStack::settled_repaint_delay`]).
const SETTLED_POLL: Duration = Duration::from_millis(250);

/// Repaint cadence while any toast is animating (about 60 fps).
const ANIMATING_REPAINT: Duration = Duration::from_millis(16);

/// Severity of a toast.  Drives color and default duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastKind {
    /// Non-fatal error that the user should see.
    Error,
    /// Warning that does not prevent continued operation. Used by the
    /// paste-blocked toast (routed via [`ToastStack::push_positioned`]).
    Warning,
    /// Informational message.
    Info,
}

impl ToastKind {
    /// Default lifetime before auto-dismissal, when not hovered.
    pub(super) const fn default_duration(self) -> Duration {
        match self {
            Self::Error => Duration::from_secs(15),
            Self::Warning => Duration::from_secs(10),
            Self::Info => Duration::from_secs(6),
        }
    }

    /// Semantic accent color for this kind, taken directly from the active
    /// theme's palette semantic colors (error/warn/link) rather than a
    /// hard-coded hue. Used by the owned-renderer layout for the left
    /// accent-bar and icon tint ([`layout_toasts`](layout::layout_toasts) / `layout::toast_colors`).
    const fn semantic(self, visuals: &egui::Visuals) -> egui::Color32 {
        match self {
            Self::Error => visuals.error_fg_color,
            Self::Warning => visuals.warn_fg_color,
            Self::Info => visuals.hyperlink_color,
        }
    }

    /// Icon glyph shown alongside this kind's toast in the owned-renderer
    /// layout ([`layout_toasts`](layout::layout_toasts)).
    ///
    /// `Error` and `Warning` both use [`ChromeIcon::Warning`] (an exclamation
    /// triangle) — the existing bundled icon set (see `icons.rs`) has no
    /// distinct "fatal" glyph, and the two kinds are already visually
    /// distinguished by their semantic accent color. `Info` reuses
    /// [`ChromeIcon::Bell`]: there is no dedicated "information" glyph in the
    /// bundled set either, and an informational toast is conceptually a
    /// notification, which the bell glyph reads as clearly at toast size.
    /// Adding a dedicated glyph per kind is out of scope — `ChromeIcon`
    /// variants are not extended here.
    pub(super) const fn icon(self) -> ChromeIcon {
        match self {
            Self::Error | Self::Warning => ChromeIcon::Warning,
            Self::Info => ChromeIcon::Bell,
        }
    }

    /// Solid background fill for the toast pill, derived from the active
    /// theme.
    ///
    /// The pill fill is the theme's neutral,
    /// fully-opaque window fill (the same color menus and dialogs use), *not*
    /// a saturated per-kind tint. The notification kind is expressed by the
    /// left accent bar and the semantic icon color, not by the whole
    /// background — so the pill reads as native chrome that sits calmly over
    /// the terminal rather than a jarring colored bubble. The fill is fully
    /// opaque (no alpha blending over the terminal) so the message text keeps
    /// maximum contrast and legibility.
    ///
    /// `window_fill` (rather than `panel_fill`) is deliberate: `window_fill`
    /// is always opaque even when the user has set a translucent
    /// `background_opacity` (which only affects `panel_fill`), so a toast is
    /// never see-through.
    fn background(visuals: &egui::Visuals) -> egui::Color32 {
        visuals.window_fill.to_opaque()
    }

    /// Whether `bg` is light enough that dark text reads better on it.
    fn prefers_dark_text(bg: egui::Color32) -> bool {
        // Rec. 601 luma; > 0.6 → light fill → use dark text.
        let r = f32::from(bg.r()) / 255.0;
        let g = f32::from(bg.g()) / 255.0;
        let b = f32::from(bg.b()) / 255.0;
        0.299_f32.mul_add(r, 0.587_f32.mul_add(g, 0.114 * b)) > 0.6
    }

    /// Short prefix shown before the message (e.g. "Error").
    const fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Info => "Info",
        }
    }
}

/// Opaque caller-chosen identity of a keyed toast. The toast module attaches
/// no meaning to the value; it is only compared for equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ToastKey(pub u64);

/// How long a toast stays on screen (when not hovered).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastLifetime {
    /// The toast kind's default ([`ToastKind::default_duration`]). Every
    /// unkeyed toast uses this.
    KindDefault,
    /// An explicit duration, never shorter than [`MIN_FIXED_LIFETIME`]
    /// ([`ANIM_IN`] + [`ANIM_OUT`]): a shorter value is raised to it where the
    /// lifetime is evaluated (see [`Toast::total_lifetime`]), so the entry and
    /// exit animations always fit. Hovering holds the toast, like
    /// [`Self::KindDefault`].
    Fixed(Duration),
    /// Never expires on its own, so hovering has no timer to hold; only a
    /// click, eviction (last, see [`ToastStack::push_entry`]) or
    /// [`ToastStack::close_keyed`] removes it. The owner of such a toast is
    /// responsible for any deadline: OSC 99 `w=` toasts use this and the
    /// registry closes them through `CloseToast`.
    UntilDismissed,
}

/// What happened to a keyed toast. See [`ToastEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastEventKind {
    /// The user clicked the toast body (always followed by `Closed`).
    Activated,
    /// The user clicked button _n_ (1-based, in label order; always followed
    /// by `Closed`).
    Button(u8),
    /// The toast left the stack, for any reason.
    Closed,
}

/// An event produced by a keyed toast, drained with
/// [`ToastStack::take_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ToastEvent {
    /// The key the toast was pushed with.
    pub key: ToastKey,
    /// What happened.
    pub kind: ToastEventKind,
}

/// The most buttons a toast keeps. Further labels are dropped (the PTY side
/// already caps at the same number; this is a defensive second cap).
const MAX_TOAST_BUTTONS: usize = 8;

/// What a keyed toast shows: its severity, text and button labels.
///
/// Bundled so [`ToastStack::push_keyed`] and [`ToastStack::replace_keyed`]
/// stay under the `too_many_arguments` limit. Unkeyed toasts have no buttons.
#[derive(Debug, Clone)]
pub(super) struct ToastContent {
    /// The severity (colour and icon).
    pub kind: ToastKind,
    /// One-line headline.
    pub title: String,
    /// Optional detail line.
    pub detail: Option<String>,
    /// Button labels, in order. Only the first [`MAX_TOAST_BUTTONS`] are kept.
    pub buttons: Vec<String>,
    /// Icon drawn instead of the kind's own icon. `None` keeps the kind
    /// icon; the accent colour follows the kind either way.
    pub icon: Option<ChromeIcon>,
}

/// A single toast entry in the stack.
#[derive(Debug, Clone)]
pub(super) struct Toast {
    kind: ToastKind,
    /// One-line headline (bold).
    title: String,
    /// Optional multi-line detail (wrapped).
    detail: Option<String>,
    /// Button labels (keyed toasts only; at most [`MAX_TOAST_BUTTONS`]).
    buttons: Vec<String>,
    /// Icon override; `None` shows the kind's own icon (see [`Self::icon`]).
    icon: Option<ChromeIcon>,
    /// Monotonic id (from [`ToastStack::alloc_id`]) that ties a layout output
    /// and a click back to this toast: it is stable across frames and
    /// survives other toasts being removed or the list being reordered. It is
    /// not an egui widget id; the interaction areas are keyed by position in
    /// the laid-out list.
    id: u64,
    /// When the toast was created.  Drives the entry animation only; a
    /// keyed replace and a repeat keep it so the toast does not re-enter.
    created: Instant,
    /// When the toast's lifetime started: `created` for a new toast, reset by
    /// [`ToastStack::replace_keyed`] and by a repeat of the same toast (see
    /// [`ToastStack::refresh_repeat`]). Used with [`Self::lifetime`] to compute
    /// expiry and the exit fade (unless hovered).
    life_start: Instant,
    /// How long the toast lives (see [`ToastLifetime`]).
    lifetime: ToastLifetime,
    /// Caller identity for a keyed toast; `None` for ordinary toasts, which
    /// never produce [`ToastEvent`]s.
    key: Option<ToastKey>,
    /// When the toast was last hovered.  `None` if never hovered.  Used
    /// to extend the lifetime of a toast the user is reading.
    last_hovered: Option<Instant>,
    /// When [`ToastStack::close_keyed`] started this toast's exit fade, or
    /// `None` while it is open. A closing toast is non-interactive (clicks
    /// and hover are ignored), fades out over [`ANIM_OUT`], and is removed
    /// (with `Closed`) by [`ToastStack::sweep_expired`] when the fade ends.
    /// [`ToastStack::replace_keyed`] clears it.
    closing: Option<Instant>,
    /// Anchor placement (and, for a pane-centered toast, its window+pane
    /// origin). Defaults to [`ToastPlacement::TOP_RIGHT`] for toasts pushed
    /// without an explicit placement.
    placement: ToastPlacement,
}

impl Toast {
    fn new(
        kind: ToastKind,
        title: String,
        detail: Option<String>,
        id: u64,
        placement: ToastPlacement,
    ) -> Self {
        let now = Instant::now();
        Self {
            kind,
            title,
            detail,
            buttons: Vec::new(),
            icon: None,
            id,
            created: now,
            life_start: now,
            lifetime: ToastLifetime::KindDefault,
            key: None,
            last_hovered: None,
            closing: None,
            placement,
        }
    }

    /// Make this a keyed toast with the given lifetime.
    const fn keyed(mut self, key: ToastKey, lifetime: ToastLifetime) -> Self {
        self.key = Some(key);
        self.lifetime = lifetime;
        self
    }

    /// Override the icon drawn in the toast's icon slot.
    const fn with_icon(mut self, icon: Option<ChromeIcon>) -> Self {
        self.icon = icon;
        self
    }

    /// The glyph drawn in the icon slot: the override when there is one,
    /// otherwise the kind's icon. The single source for both measuring and
    /// drawing.
    const fn icon(&self) -> ChromeIcon {
        match self.icon {
            Some(icon) => icon,
            None => self.kind.icon(),
        }
    }

    /// Give this toast button labels, keeping at most [`MAX_TOAST_BUTTONS`].
    fn with_buttons(mut self, mut buttons: Vec<String>) -> Self {
        buttons.truncate(MAX_TOAST_BUTTONS);
        self.buttons = buttons;
        self
    }

    /// Total nominal lifetime, or `None` if the toast never expires on its
    /// own ([`ToastLifetime::UntilDismissed`]).
    ///
    /// A [`ToastLifetime::Fixed`] duration is raised to
    /// [`MIN_FIXED_LIFETIME`]: both [`Self::is_expired`] and [`Self::anim`]
    /// read the lifetime only through here, so they agree on the clamp and a
    /// short toast cannot be removed before its entry animation finishes or
    /// start fading before it has finished entering.
    fn total_lifetime(&self) -> Option<Duration> {
        match self.lifetime {
            ToastLifetime::KindDefault => Some(self.kind.default_duration()),
            ToastLifetime::Fixed(duration) => Some(duration.max(MIN_FIXED_LIFETIME)),
            ToastLifetime::UntilDismissed => None,
        }
    }

    /// This toast's anchor placement (see [`ToastPosition`]).
    pub(super) const fn position(&self) -> ToastPosition {
        self.placement.position
    }

    /// Which windows draw this toast (see [`ToastReach`]).
    pub(super) const fn reach(&self) -> ToastReach {
        self.placement.reach
    }

    /// This toast's origin `(WindowId, PaneId)`, if any (see the field docs).
    pub(super) const fn origin(&self) -> Option<(WindowId, PaneId)> {
        self.placement.origin
    }

    /// Returns `true` if the toast should be removed this frame.
    ///
    /// A toast is removed once it is both past its nominal lifetime AND past
    /// the trailing fade-out window. The fade-out window is anchored so it is
    /// always fully visible: for a non-hovered toast it is the last
    /// [`ANIM_OUT`] of its nominal life; for a toast whose hover extended it
    /// past nominal life, it is the [`ANIM_OUT`] following the moment hover
    /// ended (plus the [`HOVER_HOLD`] grace). Keeping this in lock-step with
    /// [`Self::anim`] guarantees a toast is never removed while `anim` still
    /// shows it fading.
    fn is_expired(&self, now: Instant) -> bool {
        // A closing toast lives exactly as long as its exit fade, whatever
        // its lifetime or hover state.
        if let Some(start) = self.closing {
            return now.saturating_duration_since(start) >= ANIM_OUT;
        }
        // An `UntilDismissed` toast never expires on its own.
        let Some(total) = self.total_lifetime() else {
            return false;
        };
        // While actively hovered (within the hold grace), never expire.
        if self.hovered_recently(now) {
            return false;
        }
        let age = now.saturating_duration_since(self.life_start);
        // Not yet past nominal life -> alive.
        if age <= total {
            return false;
        }
        // Past nominal life. If hover extended it, allow a full ANIM_OUT
        // fade after the hold grace ends before removing it.
        self.last_hovered.is_none_or(|hover| {
            now.saturating_duration_since(hover) >= HOVER_HOLD.saturating_add(ANIM_OUT)
        })
    }

    /// Whether `now` falls within the active-hover hold grace, during which
    /// the toast is held fully visible and its timer does not advance toward
    /// removal. Mirrors the condition [`Self::is_expired`] / [`Self::anim`]
    /// use to pause auto-dismissal.
    fn hovered_recently(&self, now: Instant) -> bool {
        self.last_hovered
            .is_some_and(|hover| now.saturating_duration_since(hover) < HOVER_HOLD)
    }

    /// How long from `now` until this toast next leaves a settled state, or
    /// `None` when nothing about it will change on its own.
    ///
    /// The boundaries are the ones [`Self::anim`] and [`Self::is_expired`]
    /// switch on: the end of an active hover hold, the start of the exit fade
    /// (`ANIM_OUT` before the nominal end of life), the end of a post-hover
    /// fade, and the end of a close fade. A toast already inside a fade
    /// reports `Duration::ZERO`; the caller is animating it on its own
    /// cadence then.
    fn time_to_next_boundary(&self, now: Instant) -> Option<Duration> {
        if let Some(start) = self.closing {
            return Some(ANIM_OUT.saturating_sub(now.saturating_duration_since(start)));
        }
        let total = self.total_lifetime()?;
        if let Some(hover) = self.last_hovered
            && self.hovered_recently(now)
        {
            return Some(HOVER_HOLD.saturating_sub(now.saturating_duration_since(hover)));
        }
        let age = now.saturating_duration_since(self.life_start);
        if age <= total {
            return Some(total.saturating_sub(ANIM_OUT).saturating_sub(age));
        }
        // Past nominal life: only a hover-extended toast is still here, fading
        // out until `HOVER_HOLD + ANIM_OUT` after the last hover.
        self.last_hovered.map(|hover| {
            HOVER_HOLD
                .saturating_add(ANIM_OUT)
                .saturating_sub(now.saturating_duration_since(hover))
        })
    }

    /// Compute this toast's animation phase at `now`.
    ///
    /// Phases, in order:
    /// 1. **Entry** (`age < ANIM_IN`): eases in from `(opacity=0, slide_x=
    ///    SLIDE_IN_PTS, scale=SCALE_IN)` to the settled state via an
    ///    ease-out cubic.
    /// 2. **Active hover hold** (within [`HOVER_HOLD`] of the last hover):
    ///    fully settled — the toast is being read, its exit is paused.
    /// 3. **Post-hover exit** (hovered past its nominal life, hover now
    ///    ended): fades opacity `1 -> 0` linearly over [`ANIM_OUT`] measured
    ///    from the end of the [`HOVER_HOLD`] grace. This is the case the old
    ///    model got wrong — it popped instantly.
    /// 4. **End-of-life exit** (within the last [`ANIM_OUT`] of nominal life,
    ///    never hover-extended): fades opacity `1 -> 0` over the remaining
    ///    time.
    /// 5. **Hold**: fully settled, `(opacity=1, slide_x=0, scale=1)`.
    ///
    /// A toast closed by [`ToastStack::close_keyed`] instead fades out over
    /// [`ANIM_OUT`] from the moment it was closed, whatever phase it was in.
    ///
    /// Phases 2-4 keep `anim` in lock-step with [`Self::is_expired`] so a
    /// toast is never removed mid-fade nor left visible after fading to zero.
    /// All outputs are clamped to their documented ranges.
    fn anim(&self, now: Instant) -> ToastAnim {
        let Some(start) = self.closing else {
            return self.open_anim(now);
        };
        // A closing toast fades out from wherever it was when the close
        // began (so closing it mid-entry does not pop to full opacity),
        // linearly over `ANIM_OUT`, in lock-step with `is_expired`.
        let from = self.open_anim(start);
        if ANIM_OUT.is_zero() {
            return from;
        }
        let into_fade = now.saturating_duration_since(start);
        let remaining = ANIM_OUT.saturating_sub(into_fade);
        let q = remaining.as_secs_f32() / ANIM_OUT.as_secs_f32();
        ToastAnim {
            opacity: (from.opacity * q).clamp(0.0, 1.0),
            ..from
        }
    }

    /// The animation of a toast that is not closing: phases 1-5 of
    /// [`Self::anim`].
    fn open_anim(&self, now: Instant) -> ToastAnim {
        const SETTLED: ToastAnim = ToastAnim {
            opacity: 1.0,
            slide_x: 0.0,
            scale: 1.0,
        };
        // A pure fade-out (no slide/scale) at opacity `q`.
        let fade = |q: f32| ToastAnim {
            opacity: q.clamp(0.0, 1.0),
            slide_x: 0.0,
            scale: 1.0,
        };

        // Entry progress runs from `created`; the exit timeline runs from
        // `life_start` (they differ only after a keyed replace or a repeat). `total` uses
        // the same lifetime `is_expired` does.
        let entry_age = now.saturating_duration_since(self.created);
        let age = now.saturating_duration_since(self.life_start);
        let total = self.total_lifetime();

        // Degenerate timelines (not expected in practice — every
        // `ToastKind::default_duration()` is nonzero — but guards against
        // div-by-zero if the animation durations are ever misconfigured).
        if ANIM_IN.is_zero() || ANIM_OUT.is_zero() || total.as_ref().is_some_and(Duration::is_zero)
        {
            return SETTLED;
        }

        // Phase 1: entry.
        if entry_age < ANIM_IN {
            let p = (entry_age.as_secs_f32() / ANIM_IN.as_secs_f32()).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - p).powi(3);
            return ToastAnim {
                opacity: eased.clamp(0.0, 1.0),
                slide_x: (SLIDE_IN_PTS * (1.0 - eased)).clamp(0.0, SLIDE_IN_PTS),
                scale: SCALE_IN.mul_add(1.0 - eased, eased).clamp(0.0, 1.0),
            };
        }

        // Phase 2: actively hovered — held fully visible.
        if self.hovered_recently(now) {
            return SETTLED;
        }

        // `UntilDismissed` has no exit timeline: it stays settled.
        let Some(total) = total else {
            return SETTLED;
        };

        // Phase 3: post-hover exit. If a hover extended the toast past its
        // nominal life, fade over ANIM_OUT starting when the HOVER_HOLD grace
        // ends (mirrors `is_expired`'s removal at HOVER_HOLD + ANIM_OUT after
        // the last hover).
        if age > total
            && let Some(hover) = self.last_hovered
        {
            let since_hover = now.saturating_duration_since(hover);
            let into_fade = since_hover.saturating_sub(HOVER_HOLD);
            let remaining = ANIM_OUT.saturating_sub(into_fade);
            return fade(remaining.as_secs_f32() / ANIM_OUT.as_secs_f32());
        }

        // Phase 4: end-of-life exit (never hover-extended).
        let remaining = total.saturating_sub(age);
        if remaining < ANIM_OUT {
            return fade(remaining.as_secs_f32() / ANIM_OUT.as_secs_f32());
        }

        // Phase 5: hold.
        SETTLED
    }
}

/// One toast's animation state at a point in time, as computed by
/// [`Toast::anim`]. All values are already clamped to their documented
/// ranges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ToastAnim {
    /// Overall opacity multiplier, `0..=1`.
    pub opacity: f32,
    /// Horizontal displacement in logical points. `0` when settled; positive
    /// values displace the toast toward positive X (off-screen, for a
    /// right-anchored stack).
    pub slide_x: f32,
    /// Uniform scale factor, `0..=1` (`1` = full size/settled).
    pub scale: f32,
}

/// Where the toast stack is anchored within the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ToastPosition {
    /// Stacked in the top-right corner of the window — the default placement
    /// for toasts pushed without an explicit [`ToastPlacement`] (errors,
    /// info, and OSC 9/777/99/133D notifications). See `layout::resolve_anchor`.
    #[default]
    TopRightStack,
    /// The whole stack centered within the window's content rect. Used for
    /// freminal-derived toasts that belong to the window rather than a place
    /// in it, and for pane-centered ones whose pane is not in the window
    /// currently being rendered — see
    /// `layout::resolve_anchor`.
    WindowCentered,
    /// Centered within the originating pane's rect, resolved in the toast's
    /// origin window (see [`Toast::origin`]). Falls back to
    /// [`ToastPosition::WindowCentered`] when the pane is not found in the
    /// window currently being rendered (foreign window, no origin, or the
    /// pane has since closed) — see `layout::resolve_anchor`.
    PaneCentered,
}

/// Which windows draw a toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ToastReach {
    /// Every window draws the toast. A toast anchored to a pane of another
    /// window falls back to window-centered there.
    #[default]
    EveryWindow,
    /// Only the toast's origin window draws it; every other window leaves it
    /// out. For a toast that only means something next to its own pane, where
    /// a window-centered copy elsewhere would say nothing about which pane it
    /// is about.
    OriginWindow,
}

/// Where a toast is anchored plus, for a pane-centered toast, which
/// window+pane it originates from.
///
/// Bundled so the toast push/route APIs that carry a placement stay under
/// the `too_many_arguments` limit (mirroring [`ToastMeasureSizes`] /
/// [`ToastLayoutMetrics`](input::ToastLayoutMetrics)). `origin` decides where a toast is
/// drawn only when `position` is
/// [`ToastPosition::PaneCentered`]; it is resolved to a pane rect at render
/// time in the toast's origin window and, per `reach`, either falls back to
/// window-centered in any other window (or when `None`) or is left out there.
/// A toast placed by the window can carry an origin too: it then says which
/// pane the toast is about without moving it. The whole placement is part of
/// what makes two toasts the same, so the same words about two panes are two
/// toasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ToastPlacement {
    /// The anchor placement (top-right stack, window-centered, pane-centered).
    pub position: ToastPosition,
    /// The originating `(WindowId, PaneId)`, if any. See the struct docs.
    pub origin: Option<(WindowId, PaneId)>,
    /// Which windows draw the toast. See [`ToastReach`].
    pub reach: ToastReach,
}

impl ToastPlacement {
    /// The default top-right stacked placement with no origin — used by the
    /// severity convenience pushers ([`ToastStack::error`] / [`info`]) and by
    /// any toast that does not opt into centered positioning.
    pub(super) const TOP_RIGHT: Self = Self {
        position: ToastPosition::TopRightStack,
        origin: None,
        reach: ToastReach::EveryWindow,
    };

    /// A window-centered placement with no pane origin — used by
    /// freminal-derived, app/window-level toasts (recording, layout, config
    /// reload). One that is about a pane but still belongs in the middle of
    /// the window (remote clipboard, paste-blocked) adds its pane with
    /// [`Self::with_origin`].
    pub(super) const WINDOW_CENTERED: Self = Self {
        position: ToastPosition::WindowCentered,
        origin: None,
        reach: ToastReach::EveryWindow,
    };

    /// This placement for a toast about `origin`, or about no pane. Only a
    /// pane-centered toast moves with its origin; see the struct docs.
    pub(super) const fn with_origin(self, origin: Option<(WindowId, PaneId)>) -> Self {
        Self {
            position: self.position,
            origin,
            reach: self.reach,
        }
    }

    /// A pane-centered placement originating from `(window_id, pane_id)` —
    /// used by pane-specific toasts (e.g. "Copied to clipboard") so they
    /// center within their originating pane in that window.
    pub(super) const fn pane_centered(window_id: WindowId, pane_id: PaneId) -> Self {
        Self {
            position: ToastPosition::PaneCentered,
            origin: Some((window_id, pane_id)),
            reach: ToastReach::EveryWindow,
        }
    }

    /// A pane-centered placement that only `window_id` draws — for a toast
    /// about one pane that would be ambiguous in any other window. If the pane
    /// has since closed, `window_id` still draws it, window-centered.
    pub(super) const fn pane_centered_in_origin_window(
        window_id: WindowId,
        pane_id: PaneId,
    ) -> Self {
        Self {
            position: ToastPosition::PaneCentered,
            origin: Some((window_id, pane_id)),
            reach: ToastReach::OriginWindow,
        }
    }
}

/// Whether the toast stack was changed by a producer since the end of the last
/// `update()` took the record ([`ToastStack::take_change`]).
///
/// The stack is one shared object, but each terminal window draws it in its own
/// frame, and a producer can run where no window draws it: the Settings
/// window's test buttons, or a window that is not the one being updated. The
/// stack records that a producer changed what it shows so the end of
/// `update()` can wake the windows that display it. Expiry, fades and clicks
/// are not recorded: each window's own `show` delay already schedules those.
///
/// A change wakes every displaying window whatever the toast's placement,
/// because almost every placement is drawn by every window. A top-right stack
/// and a window-centered toast are window-agnostic. A pane-centered toast is
/// centered in its origin pane in the origin window, but any other window lays
/// it out window-centered instead of leaving it out (see
/// `layout::resolve_anchor`), so a toast anchored to one window's pane still
/// appears in all of them. The exception is a [`ToastReach::OriginWindow`]
/// toast, which only its origin window draws; waking the others is a spare
/// frame, never a missed one, and keeps this rule independent of placement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ToastChange {
    /// No producer has changed the stack since it was last taken.
    #[default]
    Unchanged,
    /// A producer pushed, replaced or started closing a toast, or repeated one
    /// in a way that changes what is drawn, so every window that displays
    /// toasts needs a frame to show it.
    Changed,
}

impl ToastChange {
    /// The windows to wake for this change, out of `displaying` (every window
    /// that draws the toast stack): all of them when a producer changed the
    /// stack, none otherwise.
    pub(super) fn windows_to_wake(
        self,
        displaying: impl IntoIterator<Item = WindowId>,
    ) -> Vec<WindowId> {
        match self {
            Self::Unchanged => Vec::new(),
            Self::Changed => displaying.into_iter().collect(),
        }
    }
}

/// Whether a pushed toast repeats one the stack is already showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repeat {
    /// It does, and that toast's lifetime was restarted.
    Refreshed,
    /// It does not.
    New,
}

/// Ordered stack of active toasts, oldest first and drawn in that order from
/// the top, so the newest is at the bottom.  Capped at [`MAX_TOASTS`] entries; older entries are evicted
/// when the cap is exceeded.
#[derive(Debug, Default)]
pub(super) struct ToastStack {
    entries: Vec<Toast>,
    next_id: u64,
    /// Cached "does the pointer-motion repaint gate need to treat toasts as
    /// live" signal: `true` while any toast is
    /// mid-animation, or while the pointer is over a toast (so a hover fill
    /// or hand cursor is cleared by the motion that leaves it, not up to a
    /// settled-cadence frame later). Recomputed at the end of every
    /// [`Self::show`] call and
    /// consulted by [`Self::is_animating`]. `App::pointer_motion_needs_repaint`
    /// runs OUTSIDE any frame (from `event_loop`'s `CursorMoved` handling),
    /// where [`Self::measure_inputs`] cannot be called — this field is what
    /// lets that method see the answer without re-running the per-frame
    /// measurement. `false` on a fresh/default stack (nothing to animate).
    cached_is_animating: bool,
    /// Events produced by keyed toasts since the last
    /// [`Self::take_events`]. Unkeyed toasts never add to this.
    events: Vec<ToastEvent>,
    /// The toast part the primary button was pressed on, while it is held
    /// (see `ToastStack::track_press`). A click is acted on only if the
    /// release lands on the same part. `None` when no press is in progress, or
    /// the press began outside every toast.
    press: Option<ToastTarget>,
    /// Whether a producer changed the stack since [`Self::take_change`] last
    /// ran. Set by [`Self::push_entry`], a [`Self::refresh_repeat`] or a
    /// [`Self::replace_keyed`] that changes what is drawn, and [`Self::close_keyed`]; never by
    /// [`Self::show`] or [`Self::sweep_expired`].
    change: ToastChange,
}

/// Maximum simultaneous toasts.  Older ones are evicted (see
/// [`ToastStack::push_entry`] for which).
const MAX_TOASTS: usize = 5;

/// The font sizes (physical pixels) and `pixels_per_point` scale
/// [`ToastStack::measure_inputs`] needs, bundled into one struct so that
/// function stays under the `too_many_arguments` limit.
#[derive(Debug, Clone, Copy)]
struct ToastMeasureSizes {
    /// Physical pixel size the label is rasterized at.
    label_size_px: f32,
    /// Physical pixel size the detail line is rasterized at.
    detail_size_px: f32,
    /// Physical pixel size the icon glyph is rasterized at.
    icon_size_px: f32,
    /// `pixels_per_point`, needed to convert the logical-point pill-geometry
    /// constants into the same physical-pixel space the measured text
    /// widths live in (see `layout::text_width_budget`).
    ppp: f32,
}

/// The per-frame GL/text resources [`ToastStack::show`] needs, bundled into
/// one struct so `show` stays under the `too_many_arguments` limit (mirroring
/// [`ToastMeasureSizes`]). `render_state` is the window's toast GL state
/// (per-window, since GL resources belong to one GL context); `font_manager`
/// is the window's shared [`FontManager`] (obtained via
/// `FreminalTerminalWidget::font_manager_mut`), used only for
/// measuring/shaping — never touched from inside the `PaintCallback`.
pub(super) struct ToastFrameResources<'a> {
    /// This window's toast GL render state.
    pub render_state: &'a std::sync::Arc<std::sync::Mutex<ToastRenderState>>,
    /// This window's shared font manager, for text measure/shape only.
    pub font_manager: &'a mut FontManager,
}

/// [`ToastStack::show`]'s return value: bundles the
/// repaint delay it needs with the laid-out pill hit-rects,
/// so the caller can cache both without a second pass over the stack.
pub(super) struct ToastShowOutcome {
    /// The delay `App::update` should schedule for this window this frame
    /// — see [`ToastStack::show`]'s doc.
    pub(super) repaint_delay: Option<Duration>,
    /// Every toast's `hit_rect_logical`, converted to `egui::Rect` (logical
    /// points, window space) — see [`ToastStack::show`]'s doc for why the
    /// caller needs these.
    pub(super) rects: Vec<egui::Rect>,
}

impl ToastShowOutcome {
    /// The outcome for a stack with nothing to show: no delay requested, no
    /// rects to cache.
    const fn empty() -> Self {
        Self {
            repaint_delay: None,
            rects: Vec::new(),
        }
    }
}

impl ToastStack {
    /// Push a new error toast onto the stack (top-right stacked).
    pub(super) fn error(&mut self, title: impl Into<String>, detail: Option<String>) {
        self.push(
            ToastKind::Error,
            title.into(),
            detail,
            ToastPlacement::TOP_RIGHT,
        );
    }

    /// Push a new informational toast onto the stack (top-right stacked).
    pub(super) fn info(&mut self, title: impl Into<String>, detail: Option<String>) {
        self.push(
            ToastKind::Info,
            title.into(),
            detail,
            ToastPlacement::TOP_RIGHT,
        );
    }

    /// Push a toast with an explicit anchor placement (see [`ToastPlacement`]).
    /// Used by freminal-derived toast routing to center toasts (pane- or
    /// window-centered) rather than stacking them top-right.
    ///
    /// As with every unkeyed push, a toast that is already showing with the
    /// same kind, text and placement is kept and lives on from now, rather
    /// than being shown twice.
    pub(super) fn push_positioned(
        &mut self,
        kind: ToastKind,
        title: impl Into<String>,
        detail: Option<String>,
        placement: ToastPlacement,
    ) {
        self.push(kind, title.into(), detail, placement);
    }

    /// Number of toasts currently on the stack. Test-only helper used by the
    /// notification router tests to assert toast-leg routing decisions.
    #[cfg(test)]
    pub(super) const fn len(&self) -> usize {
        self.entries.len()
    }

    /// The kind of the last (most-recently pushed) toast, if any. Test-only
    /// accessor (also used by the notification-router tests to assert
    /// freminal-toast severity mapping).
    #[cfg(test)]
    pub(super) fn last_kind(&self) -> Option<ToastKind> {
        self.entries.last().map(|t| t.kind)
    }

    /// The title and detail of the last (most-recently pushed) toast, if any.
    /// Test-only accessor, for asserting what a toast says.
    #[cfg(test)]
    pub(super) fn last_text(&self) -> Option<(&str, Option<&str>)> {
        self.entries
            .last()
            .map(|t| (t.title.as_str(), t.detail.as_deref()))
    }

    /// The placement of the last (most-recently pushed) toast, if any.
    /// Test-only accessor, for asserting where a toast was anchored.
    #[cfg(test)]
    pub(super) fn last_placement(&self) -> Option<ToastPlacement> {
        self.entries.last().map(|t| t.placement)
    }

    /// When the lifetime of the newest toast started. Test-only accessor.
    #[cfg(test)]
    pub(super) fn last_life_start(&self) -> Option<Instant> {
        self.entries.last().map(|t| t.life_start)
    }

    /// The titles on the stack, oldest first. Test-only accessor.
    #[cfg(test)]
    pub(super) fn titles(&self) -> Vec<String> {
        self.entries.iter().map(|t| t.title.clone()).collect()
    }

    /// Whether the stack currently has no toasts. Used by the frame-damage
    /// aggregation: a visible toast animates its own region each
    /// frame, so its presence forces a full-frame present.
    pub(super) const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether any toast on the stack is currently mid-animation (entry/exit
    /// fade+slide+scale) or under the pointer (so its hover fill and cursor
    /// need a frame when the pointer leaves), as of the most recent
    /// [`Self::show`] call or [`Self::push`].
    ///
    /// Mere presence (`!is_empty()`) is NOT sufficient grounds to treat a
    /// toast as needing continuous repaints — a toast spends most of its
    /// 1-3s (up to 15s) life fully settled in its steady hold, animating
    /// only during its 300ms entry fade and 400ms exit fade. Callers that
    /// need "is a repaint needed to keep this toast's animation smooth"
    /// (as opposed to "is a toast visible at all", which has its own,
    /// deliberately presence-based, use at `app_impl.rs`'s
    /// `toast_active` — see that field's doc) must combine this with
    /// `!is_empty()` themselves.
    pub(super) const fn is_animating(&self) -> bool {
        self.cached_is_animating
    }

    /// Push a keyed toast (see [`ToastKey`]) with an explicit `lifetime`.
    ///
    /// Its [`ToastEvent`]s are collected by [`Self::take_events`]. The key is
    /// not checked for uniqueness; callers that update a toast should use
    /// [`Self::replace_keyed`].
    pub(super) fn push_keyed(
        &mut self,
        key: ToastKey,
        content: ToastContent,
        lifetime: ToastLifetime,
        placement: ToastPlacement,
    ) {
        let ToastContent {
            kind,
            title,
            detail,
            buttons,
            icon,
        } = content;
        let toast = Toast::new(kind, title, detail, self.alloc_id(), placement)
            .keyed(key, lifetime)
            .with_icon(icon)
            .with_buttons(buttons);
        self.push_entry(toast);
    }

    /// Update the toast keyed `old` in place, re-keying it to `new_key`.
    ///
    /// The toast keeps its stack slot, placement and `created` instant (so no
    /// entry animation replays), takes the new content and `lifetime`, and
    /// **its lifetime restarts**: keeping the age would make a toast updated
    /// every second expire mid-update. No event is produced for `old`. A toast
    /// that [`Self::close_keyed`] has started fading out is replaced in place
    /// too, and the replace cancels the close.
    ///
    /// If another toast already holds `new_key`, that toast is closed first
    /// (a `Closed` event for `new_key`), so a key never names two toasts.
    ///
    /// If no toast is keyed `old`, behaves as [`Self::push_keyed`] with
    /// [`ToastPlacement::TOP_RIGHT`]. (No placement parameter: with one this
    /// method would exceed the `too_many_arguments` limit, and a replaced
    /// toast always keeps its own.)
    pub(super) fn replace_keyed(
        &mut self,
        old: ToastKey,
        new_key: ToastKey,
        content: ToastContent,
        lifetime: ToastLifetime,
    ) {
        self.replace_keyed_at(Instant::now(), old, new_key, content, lifetime);
    }

    /// [`Self::replace_keyed`] with an injected `now` (the new `life_start`),
    /// so the lifetime reset is testable without sleeping.
    fn replace_keyed_at(
        &mut self,
        now: Instant,
        old: ToastKey,
        new_key: ToastKey,
        content: ToastContent,
        lifetime: ToastLifetime,
    ) {
        // Close any toast already holding `new_key`, except the one being
        // replaced (which may be re-keyed to the key it already has).
        let target_id = self
            .entries
            .iter()
            .find(|t| t.key == Some(old))
            .map(|t| t.id);
        let mut closed = Vec::new();
        self.entries.retain(|t| {
            if t.key == Some(new_key) && Some(t.id) != target_id {
                closed.push(new_key);
                false
            } else {
                true
            }
        });
        self.record_closed(closed);

        let Some(toast) = self.entries.iter_mut().find(|t| t.key == Some(old)) else {
            self.push_keyed(new_key, content, lifetime, ToastPlacement::TOP_RIGHT);
            return;
        };
        let ToastContent {
            kind,
            title,
            detail,
            mut buttons,
            icon,
        } = content;
        buttons.truncate(MAX_TOAST_BUTTONS);
        let content_changed = toast.kind != kind
            || toast.title != title
            || toast.detail != detail
            || toast.buttons != buttons
            || toast.icon != icon;
        toast.key = Some(new_key);
        toast.kind = kind;
        toast.title = title;
        toast.detail = detail;
        toast.buttons = buttons;
        toast.icon = icon;
        toast.lifetime = lifetime;
        toast.life_start = now;
        // An update revives a toast whose exit fade had begun: the replace
        // wins, the toast keeps its slot and no `Closed` is produced.
        let revived = toast.closing.take().is_some();
        if content_changed || revived {
            // A changed toast is repainted with its new text and size, and
            // the restarted lifetime can bring a fading toast back to full
            // opacity; neither is visible to the pointer-motion repaint gate
            // until the next `show`, so re-arm it now (as `push_entry` does).
            self.cached_is_animating = true;
            self.change = ToastChange::Changed;
        }
    }

    /// Start the exit fade of every toast keyed `key`.
    ///
    /// The toast is not removed here: it fades out over [`ANIM_OUT`] (from its
    /// current opacity), ignoring clicks and hover meanwhile, and
    /// [`Self::sweep_expired`] removes it and records `Closed` (exactly once)
    /// when the fade completes. The owner therefore sees `Closed` on a later
    /// frame, not synchronously. Closing a toast that is already closing is a
    /// no-op (the fade keeps its original start), as is closing an absent key
    /// (no event). [`Self::replace_keyed`] on a closing toast cancels the
    /// close.
    pub(super) fn close_keyed(&mut self, key: ToastKey) {
        self.close_keyed_at(Instant::now(), key);
    }

    /// [`Self::close_keyed`] with an injected `now` (the fade's start), so the
    /// fade is testable without sleeping.
    fn close_keyed_at(&mut self, now: Instant, key: ToastKey) {
        let mut started = false;
        for toast in &mut self.entries {
            if toast.key == Some(key) && toast.closing.is_none() {
                toast.closing = Some(now);
                started = true;
            }
        }
        if started {
            // The fade is an animation the pointer-motion repaint gate must
            // see before the next `show` recomputes the flag.
            self.cached_is_animating = true;
            self.change = ToastChange::Changed;
        }
    }

    /// Complete every closing toast's fade now: sweeps at one [`ANIM_OUT`]
    /// from the present, which expires every closing toast and no toast that
    /// is merely open (every finite lifetime is at least [`MIN_FIXED_LIFETIME`]
    /// from creation). Lets tests in other modules observe the `Closed` a
    /// `close_keyed` ends in without sleeping.
    #[cfg(test)]
    pub(super) fn finish_closing_fades(&mut self) {
        self.sweep_expired(Instant::now() + ANIM_OUT);
    }

    /// Take the record of producer changes since the last call, leaving
    /// [`ToastChange::Unchanged`] behind so a change is delivered once.
    pub(super) const fn take_change(&mut self) -> ToastChange {
        std::mem::replace(&mut self.change, ToastChange::Unchanged)
    }

    /// Drain the events recorded by keyed toasts since the last call.
    pub(super) fn take_events(&mut self) -> Vec<ToastEvent> {
        std::mem::take(&mut self.events)
    }

    /// Record a `Closed` event for each of `keys`.
    fn record_closed(&mut self, keys: impl IntoIterator<Item = ToastKey>) {
        self.events.extend(keys.into_iter().map(|key| ToastEvent {
            key,
            kind: ToastEventKind::Closed,
        }));
    }

    /// Remove every toast that has expired at `now` (including every closing
    /// toast whose exit fade has finished), recording `Closed` for each keyed
    /// one. This is the only place a closing toast is removed, so its
    /// `Closed` is recorded exactly once.
    fn sweep_expired(&mut self, now: Instant) {
        let mut closed = Vec::new();
        self.entries.retain(|t| {
            if t.is_expired(now) {
                closed.extend(t.key);
                false
            } else {
                true
            }
        });
        self.record_closed(closed);
    }

    /// Handle a primary click on toast `id` at `part`: the toast is removed,
    /// and a keyed toast records `Activated` (body) or `Button(n)` (button
    /// _n_) and then `Closed`; the dismiss square records `Closed` only.
    /// Unkeyed toasts are removed with no event, whichever part was hit. A
    /// no-op if `id` is not on the stack or is already fading out.
    fn apply_click(&mut self, id: u64, part: ToastClickPart) {
        let Some(index) = self.entries.iter().position(|t| t.id == id) else {
            return;
        };
        // A toast that is fading out is already closed; its click is ignored.
        if self.entries[index].closing.is_some() {
            return;
        }
        let toast = self.entries.remove(index);
        let Some(key) = toast.key else {
            return;
        };
        let activation = match part {
            ToastClickPart::Body => Some(ToastEventKind::Activated),
            ToastClickPart::Button(n) => Some(ToastEventKind::Button(n)),
            ToastClickPart::Dismiss => None,
        };
        self.events
            .extend(activation.map(|kind| ToastEvent { key, kind }));
        self.record_closed([key]);
    }

    /// Allocate the next monotonic toast id.
    const fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    fn push(
        &mut self,
        kind: ToastKind,
        title: String,
        detail: Option<String>,
        placement: ToastPlacement,
    ) {
        self.push_at(Instant::now(), kind, title, detail, placement);
    }

    /// [`Self::push`] with an injected `now`.
    fn push_at(
        &mut self,
        now: Instant,
        kind: ToastKind,
        title: String,
        detail: Option<String>,
        placement: ToastPlacement,
    ) {
        if self.refresh_repeat(now, kind, &title, detail.as_deref(), placement) == Repeat::Refreshed
        {
            return;
        }
        let mut toast = Toast::new(kind, title, detail, self.alloc_id(), placement);
        toast.created = now;
        toast.life_start = now;
        self.push_entry(toast);
    }

    /// Restart the lifetime of the toast that already says this at `placement`,
    /// if there is one, so that a repeat does not stack a second copy of it.
    ///
    /// The toast also becomes the newest on the stack. The stack reads oldest
    /// to newest, so after "on", "off", "on" the last line has to be "on"; and
    /// a message that keeps coming must not hold the first place, where it
    /// could keep newer ones from ever being drawn. The other side of that is
    /// that in a window without room for the whole stack, a repeat can take a
    /// toast out of view and let an older one in, as it would if it were new.
    ///
    /// The placement is compared whole, its origin included: the same words
    /// about two panes are two pieces of news. A keyed toast never matches,
    /// because its owner follows it by key and replaces it itself. Nor does one
    /// that has expired and waits for the next [`Self::show`] to remove it.
    fn refresh_repeat(
        &mut self,
        now: Instant,
        kind: ToastKind,
        title: &str,
        detail: Option<&str>,
        placement: ToastPlacement,
    ) -> Repeat {
        let Some(index) = self.entries.iter().position(|t| {
            t.key.is_none()
                && t.kind == kind
                && t.placement == placement
                && t.title == title
                && t.detail.as_deref() == detail
                && !t.is_expired(now)
        }) else {
            return Repeat::New;
        };
        let moved = index + 1 < self.entries.len();
        let mut toast = self.entries.remove(index);
        let drawn_as = toast.anim(now);
        toast.life_start = now;
        // The windows drawing the toast have to be woken when it moved, or when
        // the restarted lifetime brings it back from a fade. Otherwise it looks
        // the same as before, and a repeat must not cost every window a frame:
        // a program, or a held key, can repeat one without end.
        if moved || toast.anim(now) != drawn_as {
            self.cached_is_animating = true;
            self.change = ToastChange::Changed;
        }
        self.entries.push(toast);
        Repeat::Refreshed
    }

    /// Append `toast`, evicting entries beyond [`MAX_TOASTS`] (recording
    /// `Closed` for each evicted keyed toast).
    ///
    /// Eviction prefers the oldest toast that can expire on its own, so a
    /// burst of transient toasts never pushes out an `UntilDismissed` one (an
    /// OSC 99 notification the user has not yet answered). The toast just
    /// pushed is never the one evicted while an older entry could be: when
    /// every older toast is `UntilDismissed` the oldest of them goes, rather
    /// than the notification being dropped before it was ever shown.
    fn push_entry(&mut self, toast: Toast) {
        self.entries.push(toast);
        while self.entries.len() > MAX_TOASTS {
            let older = self.entries.len() - 1;
            let index = self.entries[..older]
                .iter()
                .position(|t| !matches!(t.lifetime, ToastLifetime::UntilDismissed))
                .unwrap_or(0);
            let evicted = self.entries.remove(index);
            self.record_closed(evicted.key);
        }
        // Eagerly mark the stack as animating. A freshly
        // pushed toast is always at the start of its entry animation (age
        // 0 < `ANIM_IN`), so this is exact, not merely conservative. It
        // closes the priming gap between this `push()` and the next
        // `show()` call (the only other place `cached_is_animating` is
        // set): without it, a pointer-motion check landing in that window
        // would read whatever the field held before the push -- `false` if
        // the stack had been empty -- and wrongly suppress a repaint the
        // entry animation's first frames need.
        self.cached_is_animating = true;
        self.change = ToastChange::Changed;
    }

    /// Font size (physical pixels, pre-`pixels_per_point` scaling) the toast
    /// label is rasterized at. See [`Self::show`].
    const LABEL_SIZE_PTS: f32 = 14.0;
    /// Font size (physical pixels, pre-`pixels_per_point` scaling) the toast
    /// detail line is rasterized at. See [`Self::show`].
    const DETAIL_SIZE_PTS: f32 = 12.0;

    /// Render the stack as a fully-owned GL overlay: measures
    /// and shapes every toast's text on the main thread, lays it out via
    /// [`layout_toasts`](layout::layout_toasts), and hands the result to a single `PaintCallback`
    /// that draws every pill, then every text run, on top of everything
    /// else in the window.
    ///
    /// `content_rect` is this window's central-panel content rect (the
    /// window minus chrome). `this_window_id` is the window currently being
    /// rendered and `resolve_pane_rect` resolves a [`PaneId`] to its rect in
    /// that window (or `None` if the pane is not there) — all feed
    /// `layout::resolve_anchor` so each toast's [`ToastPosition`] (top-right stack
    /// / window-centered / pane-centered) is resolved per-window rather than
    /// hardcoded (see [`Self::layout_positioned`]).
    ///
    /// `resources` bundles this window's toast GL state and font manager (see
    /// [`ToastFrameResources`]), used only for measuring/shaping — never
    /// touched from inside the `PaintCallback`.
    ///
    /// A toast that would extend below `content_rect` is not laid out (see
    /// `layout::layout_toasts`): it stays on the stack, undrawn and not
    /// clickable, with its lifetime still running, until older toasts leave
    /// and make room.
    ///
    /// Clears auto-expired toasts and any the user dismissed by clicking
    /// anywhere within a toast's pill (its `hit_rect_logical`, computed by
    /// `layout_toasts`). Keyed toasts record their [`ToastEvent`]s as they
    /// go (see [`Self::take_events`]).
    ///
    /// Returns a [`ToastShowOutcome`] bundling the repaint delay this call
    /// needs to keep expiry/animation going without further input (`Some(16ms)` while any toast is
    /// animating, `Some(delay)` if the stack is non-empty but settled where
    /// `delay` is the time to the next fade or hover-hold boundary capped at
    /// 250ms (see [`Self::settled_repaint_delay`]), `None` when empty) and the laid-out pill hit-rects (logical points, window
    /// space — same rects [`Self::interact`] hit-tests against). THE CALLER MUST
    /// SCHEDULE THE RETURNED DELAY AND CACHE THE RETURNED RECTS — this
    /// method deliberately does NOT call `ctx.request_repaint_after()`
    /// itself, because that would be invisible to `effective_repaint_delay`'s
    /// suppressed-pointer substitution (in `freminal-windowing`) and would be
    /// silently downgraded to the fallback interval while the mouse is
    /// moving over terminal content; and the rects are needed by
    /// `App::pointer_motion_needs_repaint`, which runs outside any frame and
    /// so cannot call this method itself.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        content_rect: egui::Rect,
        this_window_id: WindowId,
        resolve_pane_rect: impl Fn(PaneId) -> Option<egui::Rect>,
        resources: ToastFrameResources<'_>,
        pixels_per_point: f32,
    ) -> ToastShowOutcome {
        if self.entries.is_empty() {
            self.cached_is_animating = false;
            return ToastShowOutcome::empty();
        }

        let ToastFrameResources {
            render_state,
            font_manager,
        } = resources;

        let now = Instant::now();
        let ppp = pixels_per_point;
        let visuals = ctx.global_style().visuals.clone();

        let label_size_px = Self::LABEL_SIZE_PTS * ppp;
        let detail_size_px = Self::DETAIL_SIZE_PTS * ppp;
        let icon_size_px = label_size_px;
        let sizes = ToastMeasureSizes {
            label_size_px,
            detail_size_px,
            icon_size_px,
            ppp,
        };

        // Measure + shape every toast's text on the main thread; the lock is
        // held only for the duration of this call — no GL is touched.
        let (inputs, any_animating) = {
            let rs = render_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.measure_inputs(&rs, font_manager, sizes, now)
        };

        // `layout_toasts` emits window-origin-absolute physical-pixel
        // coordinates (it scales the resolved geometry's rect directly,
        // without subtracting its `min`) — see its own field docs. The
        // `PaintCallback` registered by `paint_toasts` below uses
        // `rect: ctx.content_rect()` (the full window, origin `(0,0)`), so
        // its GL viewport starts at the window's own origin and these
        // coordinates need no further translation to land in the right
        // place. Each toast's actual anchor is resolved per-window by
        // `layout_positioned` (via `resolve_anchor`) rather than hardcoded.
        let mut outputs = self.layout_positioned(
            &inputs,
            this_window_id,
            content_rect,
            &resolve_pane_rect,
            &visuals,
            ppp,
        );

        // Owned hover/dismiss hit-testing via a real interactive egui region
        // per toast (in LOGICAL points, window space). Registering an actual
        // `Sense::click()` widget — rather than passively reading pointer
        // state — is what makes egui's input arbitration *consume* a dismiss
        // click, so the terminal pane beneath the toast never also receives it
        // (which would otherwise start a selection or leak a mouse-report to
        // the running program). Clicks outside every toast rect are never
        // allocated, so they fall through to the terminal untouched. Toasts
        // are not a typing modal, so this deliberately does NOT touch the
        // `ui_overlay_open` / `suppress_input` global gate — only the exact
        // click that lands on a toast is consumed.
        //
        // `interact` also tracks the press, recolours the hovered/pressed
        // button in `outputs` (so it must run before the quads below are
        // built), and asks for the pointing hand over a toast.
        let pointer_over = self.interact(ctx, &mut outputs, now);

        let text_instances = {
            let mut rs = render_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let runs: Vec<ToastTextRun> = outputs.iter().flat_map(|o| o.runs.clone()).collect();
            rs.text.build_instances(&runs, font_manager)
        };
        // Draw order: each pill, then its buttons, then the next pill.
        let pills: Vec<ToastQuad> = outputs
            .iter()
            .flat_map(|o| std::iter::once(o.pill).chain(o.button_quads.iter().copied()))
            .collect();
        // The same hit rects `hit_test` above just tested the
        // pointer against, in the same logical-point/window-space coordinates
        // `PublishedFrameState`'s `chrome_head_rects`/`chrome_border_rects`
        // use — cached by the caller for `App::pointer_motion_needs_repaint`
        // (see this method's doc). Computed from `outputs`, which describes
        // what was ACTUALLY rendered this frame (before the dismiss/expire
        // retains below), so it matches the pills just painted rather than
        // what remains after.
        let rects: Vec<egui::Rect> = outputs
            .iter()
            .map(|o| {
                let [min_x, min_y, max_x, max_y] = o.hit_rect_logical;
                egui::Rect::from_min_max(egui::pos2(min_x, min_y), egui::pos2(max_x, max_y))
            })
            .collect();
        Self::paint_toasts(ctx, render_state, pills, text_instances);

        // Expire toasts (dismissed ones were already removed by `hit_test`).
        self.sweep_expired(now);

        // Report the delay needed so expiry/animation happens even without
        // input: a fast (16ms, ~60fps) cadence while any toast is animating
        // (entry/exit fade+slide+scale), otherwise a wake at the next fade or
        // hold boundary (at most 250ms away). The caller schedules this —
        // see this method's doc comment for why.
        //
        // Also caches `is_animating` from the SAME
        // `entries.is_empty()` / `any_animating` decision, so the two never
        // disagree. A pointer over a toast keeps the flag set (without
        // changing the delay): the toast shows a hand cursor and possibly a
        // button hover fill, and the motion that leaves it must repaint to
        // clear them.
        let repaint_delay = if self.entries.is_empty() {
            self.cached_is_animating = false;
            None
        } else if any_animating {
            self.cached_is_animating = true;
            Some(ANIMATING_REPAINT)
        } else {
            self.cached_is_animating = pointer_over == PointerOver::Toast;
            Some(self.settled_repaint_delay(Instant::now()))
        };
        ToastShowOutcome {
            repaint_delay,
            rects,
        }
    }

    /// The delay before the next frame while every toast is settled: the time
    /// to the earliest upcoming state boundary among the entries (a hover hold
    /// ending, an exit fade starting), never more than [`SETTLED_POLL`].
    ///
    /// Waking at the boundary rather than on a fixed poll means an exit fade
    /// starts at full opacity instead of being picked up partway through. The
    /// worst case is [`SETTLED_POLL`], so a settled stack wakes no more
    /// often than the fixed poll it replaces unless a boundary is sooner;
    /// each such wake is followed by the animating cadence for at most
    /// [`ANIM_OUT`].
    fn settled_repaint_delay(&self, now: Instant) -> Duration {
        self.entries
            .iter()
            .filter_map(|toast| toast.time_to_next_boundary(now))
            .fold(SETTLED_POLL, Duration::min)
            // Never ask for an immediate repaint: zero would be read as "now".
            .max(Duration::from_millis(1))
    }

    /// Register the single `PaintCallback` that draws every toast pill,
    /// then every toast text run, on top of the rest of the window. Split
    /// out of [`Self::show`] to keep it under the line-count limit.
    fn paint_toasts(
        ctx: &egui::Context,
        render_state: &std::sync::Arc<std::sync::Mutex<ToastRenderState>>,
        pills: Vec<ToastQuad>,
        text_instances: Vec<f32>,
    ) {
        let render_state_cb = std::sync::Arc::clone(render_state);
        let layer_painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("toast_overlay_gl"),
        ));
        layer_painter.add(egui::PaintCallback {
            rect: ctx.content_rect(),
            callback: std::sync::Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let gl = &Gl::real(painter.gl());
                let vp = info.viewport_in_pixels();
                let mut rs = render_state_cb
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // Failed inits are latched: logged once, not retried every
                // frame. The error is only logged -- a toast cannot report
                // that the toast renderer is broken.
                if rs.pill.should_attempt_init()
                    && let Err(e) = rs.pill.init(gl)
                {
                    tracing::error!("toast pill GL init failed: {e}");
                }
                if rs.text.should_attempt_init()
                    && let Err(e) = rs.text.init(gl)
                {
                    tracing::error!("toast text GL init failed: {e}");
                }
                if !rs.pill.initialized() || !rs.text.initialized() {
                    return;
                }
                rs.pill.draw(gl, &pills, vp.width_px, vp.height_px);
                rs.text
                    .upload_and_draw(gl, &text_instances, vp.width_px, vp.height_px);
            })),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::toast::test_support::SETTLED_ANIM;

    #[test]
    fn stack_starts_empty() {
        let s = ToastStack::default();
        assert!(s.entries.is_empty());
    }

    // ── `ToastStack::is_animating` / `cached_is_animating` ──
    //
    // `ToastStack::show` registers a GL `PaintCallback` and needs the
    // window's `FontManager` and toast render state, so it is not driven
    // end to end here. These tests instead cover the reachable half: the
    // cached flag's default and `push`'s eager-`true` write. The
    // `show()`-side half (recomputing the flag from
    // `any_animating`) is covered instead at the `measure_inputs` level by
    // `measure_inputs_leaves_a_short_toast_unchanged` /
    // `measure_inputs_truncates_long_detail_and_pill_stays_within_max_width`
    // above, which assert `any_animating` directly.

    #[test]
    fn cached_is_animating_starts_false_on_a_default_stack() {
        let s = ToastStack::default();
        assert!(!s.is_animating());
    }

    #[test]
    fn push_sets_cached_is_animating_true() {
        let mut s = ToastStack::default();
        assert!(!s.is_animating());
        s.error("something failed", None);
        // Exact, not conservative — a freshly pushed toast
        // is always at the start of its entry animation.
        assert!(s.is_animating());
    }

    #[test]
    fn push_sets_cached_is_animating_true_even_when_stack_was_already_non_empty() {
        let mut s = ToastStack::default();
        s.info("first", None);
        // Simulate a `show()` having already settled the flag back to
        // `false` (the first toast finished its entry fade).
        s.cached_is_animating = false;
        s.error("second", None);
        assert!(
            s.is_animating(),
            "a second push must re-arm the flag even if the stack was \
             already non-empty and settled"
        );
    }

    #[test]
    fn prefers_dark_text_picks_by_luminance() {
        // Near-white fill → dark text; near-black fill → light text.
        assert!(ToastKind::prefers_dark_text(egui::Color32::from_gray(240)));
        assert!(!ToastKind::prefers_dark_text(egui::Color32::from_gray(20)));
    }

    #[test]
    fn background_is_neutral_opaque_window_fill() {
        // The pill fill is the theme's neutral, fully
        // opaque `window_fill` — the same for every kind (the kind shows in
        // the accent bar / icon, not the whole background). It must NOT be a
        // saturated per-kind blend, and it must NOT be translucent even when
        // `panel_fill` (the terminal-area fill) is translucent.
        let mut v = egui::Visuals::dark();
        v.error_fg_color = egui::Color32::from_rgb(200, 0, 0);
        v.warn_fg_color = egui::Color32::from_rgb(0, 200, 0);
        v.hyperlink_color = egui::Color32::from_rgb(0, 0, 200);
        v.window_fill = egui::Color32::from_rgb(30, 32, 36);
        // A translucent panel fill must not leak into the toast background.
        v.panel_fill = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 128);

        let bg = ToastKind::background(&v);

        assert_eq!(bg.a(), 255, "toast fill must be fully opaque");
        assert_eq!(
            (bg.r(), bg.g(), bg.b()),
            (30, 32, 36),
            "toast fill is the neutral window_fill, not a per-kind tint"
        );
    }

    #[test]
    fn push_error_appears_in_stack() {
        let mut s = ToastStack::default();
        s.error("spawn failed", Some("no such file".to_owned()));
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].kind, ToastKind::Error);
        assert_eq!(s.entries[0].title, "spawn failed");
        assert_eq!(s.entries[0].detail.as_deref(), Some("no such file"));
    }

    // -----------------------------------------------------------------
    //  ToastStack::push_positioned — Warning severity
    // -----------------------------------------------------------------

    #[test]
    fn push_positioned_warning_pushes_warning_kind() {
        let mut s = ToastStack::default();
        s.push_positioned(
            ToastKind::Warning,
            "paste blocked",
            None,
            ToastPlacement::WINDOW_CENTERED,
        );
        assert_eq!(s.len(), 1);
        assert_eq!(s.last_kind(), Some(ToastKind::Warning));
    }

    #[test]
    fn push_positioned_stores_the_given_placement() {
        // Regression: the placement passed to
        // `push_positioned` must survive `push` -> `Toast::new` onto the
        // stored `Toast`. Without this assertion, silently dropping the
        // placement and always storing `TOP_RIGHT` — the exact hardcoded
        // regression this slice removes — would go undetected.
        let mut s = ToastStack::default();
        s.push_positioned(
            ToastKind::Info,
            "copied",
            None,
            ToastPlacement::WINDOW_CENTERED,
        );
        assert_eq!(s.entries[0].position(), ToastPosition::WindowCentered);
        assert_eq!(s.entries[0].origin(), None);
    }

    #[test]
    fn error_and_info_wrappers_default_to_top_right() {
        // The severity convenience pushers must remain top-right stacked
        // (unchanged pre-existing behavior for error/info/OSC toasts).
        let mut s = ToastStack::default();
        s.error("boom", None);
        s.info("fyi", None);
        assert_eq!(s.entries[0].position(), ToastPosition::TopRightStack);
        assert_eq!(s.entries[0].origin(), None);
        assert_eq!(s.entries[1].position(), ToastPosition::TopRightStack);
        assert_eq!(s.entries[1].origin(), None);
    }

    #[test]
    fn stack_evicts_oldest_past_cap() {
        let mut s = ToastStack::default();
        for i in 0..(MAX_TOASTS + 3) {
            s.error(format!("err {i}"), None);
        }
        assert_eq!(s.entries.len(), MAX_TOASTS);
        // Oldest three should have been evicted; first surviving title is "err 3".
        assert_eq!(s.entries[0].title, "err 3");
    }

    #[test]
    fn toast_ids_are_monotonic() {
        let mut s = ToastStack::default();
        s.error("a", None);
        s.error("b", None);
        s.error("c", None);
        assert!(s.entries[0].id < s.entries[1].id);
        assert!(s.entries[1].id < s.entries[2].id);
    }

    #[test]
    fn expired_toast_is_detected() {
        // Drive expiry by synthesising a `now` that is 1 minute after the
        // toast's creation time, avoiding `Instant` subtraction which
        // clippy flags as unchecked.
        let created = Instant::now();
        let toast = Toast {
            kind: ToastKind::Info,
            title: "t".to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
            id: 0,
            created,
            life_start: created,
            lifetime: ToastLifetime::KindDefault,
            key: None,
            last_hovered: None,
            closing: None,
            placement: ToastPlacement::TOP_RIGHT,
        };
        let later = created + Duration::from_mins(1);
        assert!(toast.is_expired(later));
    }

    #[test]
    fn hovered_toast_is_not_expired() {
        let created = Instant::now();
        let later = created + Duration::from_mins(1);
        let toast = Toast {
            kind: ToastKind::Info,
            title: "t".to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
            id: 0,
            created,
            life_start: created,
            lifetime: ToastLifetime::KindDefault,
            key: None,
            // Hover event coincides with `later` — within the 200 ms
            // keep-alive window.
            last_hovered: Some(later),
            closing: None,
            placement: ToastPlacement::TOP_RIGHT,
        };
        assert!(!toast.is_expired(later));
    }

    /// A toast living `lifetime`, created at `created`, hovered at
    /// `last_hovered`.
    fn timed_toast(
        created: Instant,
        lifetime: ToastLifetime,
        last_hovered: Option<Instant>,
    ) -> Toast {
        Toast {
            kind: ToastKind::Info,
            title: "t".to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
            id: 0,
            created,
            life_start: created,
            lifetime,
            key: None,
            last_hovered,
            closing: None,
            placement: ToastPlacement::TOP_RIGHT,
        }
    }

    fn stack_of(toasts: Vec<Toast>) -> ToastStack {
        ToastStack {
            entries: toasts,
            ..ToastStack::default()
        }
    }

    const FIVE_SECONDS: ToastLifetime = ToastLifetime::Fixed(Duration::from_secs(5));

    #[test]
    fn settled_stack_far_from_any_boundary_sleeps_the_poll_ceiling() {
        let t0 = Instant::now();
        let stack = stack_of(vec![timed_toast(t0, FIVE_SECONDS, None)]);

        // 1 s into a 5 s life: the fade is 3.6 s away.
        assert_eq!(
            stack.settled_repaint_delay(t0 + Duration::from_secs(1)),
            SETTLED_POLL
        );
        assert_eq!(
            ToastStack::default().settled_repaint_delay(t0),
            SETTLED_POLL,
            "an empty stack never asks for less than the ceiling"
        );
    }

    #[test]
    fn settled_stack_wakes_at_the_exit_fade_start() {
        let t0 = Instant::now();
        let stack = stack_of(vec![timed_toast(t0, FIVE_SECONDS, None)]);

        // The fade starts ANIM_OUT before the end of life, at 4.6 s.
        let fade_start = Duration::from_secs(5).saturating_sub(ANIM_OUT);
        let before = fade_start.saturating_sub(Duration::from_millis(100));
        assert_eq!(
            stack.settled_repaint_delay(t0 + before),
            Duration::from_millis(100),
            "wakes exactly when the fade begins, not on the next 250 ms poll"
        );

        // Exactly at the boundary the delay is floored, never zero.
        assert_eq!(
            stack.settled_repaint_delay(t0 + fade_start),
            Duration::from_millis(1)
        );
    }

    #[test]
    fn settled_stack_wakes_at_the_end_of_a_hover_hold() {
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(1);
        let hovered = now.checked_sub(Duration::from_millis(50)).unwrap_or(now);
        let stack = stack_of(vec![timed_toast(t0, FIVE_SECONDS, Some(hovered))]);

        // 50 ms into a 200 ms hold: 150 ms left.
        assert_eq!(
            stack.settled_repaint_delay(now),
            HOVER_HOLD.saturating_sub(Duration::from_millis(50))
        );
    }

    #[test]
    fn settled_stack_uses_the_earliest_boundary_among_entries() {
        let t0 = Instant::now();
        let near = Duration::from_secs(5)
            .saturating_sub(ANIM_OUT)
            .saturating_sub(Duration::from_millis(80));
        let stack = stack_of(vec![
            timed_toast(t0, ToastLifetime::UntilDismissed, None),
            timed_toast(t0, ToastLifetime::Fixed(Duration::from_secs(60)), None),
            timed_toast(t0, FIVE_SECONDS, None),
        ]);

        assert_eq!(
            stack.settled_repaint_delay(t0 + near),
            Duration::from_millis(80)
        );
    }

    #[test]
    fn settled_delay_never_exceeds_the_poll_ceiling() {
        let t0 = Instant::now();
        let stack = stack_of(vec![
            timed_toast(t0, ToastLifetime::UntilDismissed, None),
            timed_toast(t0, FIVE_SECONDS, None),
        ]);
        for ms in (0..6_000_u64).step_by(37) {
            let delay = stack.settled_repaint_delay(t0 + Duration::from_millis(ms));
            assert!(
                delay <= SETTLED_POLL && delay >= Duration::from_millis(1),
                "{ms} ms: {delay:?}"
            );
        }
    }

    #[test]
    fn time_to_next_boundary_covers_closing_and_post_hover_fades() {
        let t0 = Instant::now();

        let mut closing = timed_toast(t0, ToastLifetime::UntilDismissed, None);
        closing.closing = Some(t0);
        assert_eq!(
            closing.time_to_next_boundary(t0 + Duration::from_millis(100)),
            Some(ANIM_OUT.saturating_sub(Duration::from_millis(100)))
        );

        // Hovered past nominal life, hold over: fading until HOVER_HOLD +
        // ANIM_OUT after the last hover.
        let hover = t0 + Duration::from_secs(5);
        let after = hover + HOVER_HOLD + Duration::from_millis(100);
        let extended = timed_toast(t0, FIVE_SECONDS, Some(hover));
        assert_eq!(
            extended.time_to_next_boundary(after),
            Some(ANIM_OUT.saturating_sub(Duration::from_millis(100)))
        );

        let dismissible = timed_toast(t0, ToastLifetime::UntilDismissed, None);
        assert_eq!(dismissible.time_to_next_boundary(after), None);
    }

    #[test]
    fn stale_hover_does_not_preserve_toast() {
        let created = Instant::now();
        let stale_hover = created + Duration::from_secs(55);
        let later = created + Duration::from_mins(1);
        let toast = Toast {
            kind: ToastKind::Info,
            title: "t".to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
            id: 0,
            created,
            life_start: created,
            lifetime: ToastLifetime::KindDefault,
            key: None,
            // Hover was 5 s ago — well past HOVER_HOLD + ANIM_OUT.
            last_hovered: Some(stale_hover),
            closing: None,
            placement: ToastPlacement::TOP_RIGHT,
        };
        assert!(toast.is_expired(later));
    }

    // -----------------------------------------------------------------
    //  Toast::anim — entry / hold / exit phases
    // -----------------------------------------------------------------

    fn anim_test_toast(created: Instant, last_hovered: Option<Instant>) -> Toast {
        Toast {
            kind: ToastKind::Info,
            title: "t".to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
            id: 0,
            created,
            life_start: created,
            lifetime: ToastLifetime::KindDefault,
            key: None,
            last_hovered,
            closing: None,
            placement: ToastPlacement::TOP_RIGHT,
        }
    }

    #[test]
    fn anim_at_creation_is_fully_entry() {
        let created = Instant::now();
        let toast = anim_test_toast(created, None);
        let anim = toast.anim(created);
        assert!(
            anim.opacity.abs() < f32::EPSILON,
            "opacity={}",
            anim.opacity
        );
        assert!(
            (anim.slide_x - SLIDE_IN_PTS).abs() < f32::EPSILON,
            "slide_x={}",
            anim.slide_x
        );
        assert!(
            (anim.scale - SCALE_IN).abs() < f32::EPSILON,
            "scale={}",
            anim.scale
        );
    }

    #[test]
    fn anim_mid_entry_is_between_start_and_settled() {
        let created = Instant::now();
        let toast = anim_test_toast(created, None);
        let anim = toast.anim(created + Duration::from_millis(90));
        assert!(anim.opacity > 0.0 && anim.opacity < 1.0, "{}", anim.opacity);
        assert!(
            anim.slide_x > 0.0 && anim.slide_x < SLIDE_IN_PTS,
            "{}",
            anim.slide_x
        );
        assert!(anim.scale > SCALE_IN && anim.scale < 1.0, "{}", anim.scale);
    }

    #[test]
    fn anim_settled_hold_is_fully_visible_and_unslid() {
        let created = Instant::now();
        let toast = anim_test_toast(created, None);
        // Well past entry (ANIM_IN), well before the last ANIM_OUT of the
        // default duration.
        let hold_point = ANIM_IN
            + toast
                .kind
                .default_duration()
                .saturating_sub(ANIM_IN)
                .saturating_sub(ANIM_OUT)
                / 2;
        let anim = toast.anim(created + hold_point);
        assert!((anim.opacity - 1.0).abs() < f32::EPSILON);
        assert!(anim.slide_x.abs() < f32::EPSILON);
        assert!((anim.scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn anim_exit_fades_out_over_the_last_slice() {
        let created = Instant::now();
        let toast = anim_test_toast(created, None);
        // 100ms of the lifetime remaining -> inside the ANIM_OUT exit window.
        let now = created
            + toast
                .kind
                .default_duration()
                .saturating_sub(Duration::from_millis(100));
        let anim = toast.anim(now);
        // remaining (100ms) / ANIM_OUT, both in the same units.
        let expected_q = 0.100 / ANIM_OUT.as_secs_f32();
        assert!(
            (anim.opacity - expected_q).abs() < 0.01,
            "opacity={} expected~{expected_q}",
            anim.opacity
        );
        assert!(anim.slide_x.abs() < f32::EPSILON, "exit does not re-slide");
        assert!(
            (anim.scale - 1.0).abs() < f32::EPSILON,
            "exit does not re-scale"
        );
    }

    #[test]
    fn anim_hover_suppresses_exit_fade() {
        let created = Instant::now();
        // Hovered right up until `now` -> within the HOVER_HOLD grace.
        let now = created
            + ToastKind::Info
                .default_duration()
                .saturating_sub(Duration::from_millis(50));
        let toast = anim_test_toast(created, Some(now));
        let anim = toast.anim(now);
        assert!(
            (anim.opacity - 1.0).abs() < f32::EPSILON,
            "hover must keep the toast fully opaque: {}",
            anim.opacity
        );
    }

    #[test]
    fn anim_fades_out_after_hover_extends_past_nominal_life() {
        // A toast hovered past its nominal duration must
        // still fade out over ANIM_OUT once the pointer leaves — not pop.
        let created = Instant::now();
        // Last hovered well past the 6s Info life (so age > total), and the
        // hover ended long enough ago to be past HOVER_HOLD but partway into
        // the ANIM_OUT fade.
        let total = ToastKind::Info.default_duration();
        let hover_end = created + total + Duration::from_secs(5);
        let toast = anim_test_toast(created, Some(hover_end));

        // Just after HOVER_HOLD ends: nearly fully opaque, fading.
        let early = hover_end + HOVER_HOLD + Duration::from_millis(20);
        let a_early = toast.anim(early);
        assert!(
            a_early.opacity > 0.8 && a_early.opacity < 1.0,
            "fade just started: {}",
            a_early.opacity
        );
        assert!(!toast.is_expired(early), "must still be alive while fading");

        // Near the end of the fade window: nearly transparent.
        let fade_span =
            HOVER_HOLD.saturating_add(ANIM_OUT.saturating_sub(Duration::from_millis(20)));
        let late = hover_end + fade_span;
        let a_late = toast.anim(late);
        assert!(
            a_late.opacity < 0.2,
            "fade nearly complete: {}",
            a_late.opacity
        );

        // Opacity decreases monotonically as the fade progresses.
        assert!(
            a_late.opacity < a_early.opacity,
            "fade progresses: early={} late={}",
            a_early.opacity,
            a_late.opacity
        );

        // After the full fade window, it is removed.
        let done = hover_end + HOVER_HOLD + ANIM_OUT + Duration::from_millis(10);
        assert!(toast.is_expired(done), "removed only after the fade");
    }

    // -----------------------------------------------------------------
    //  ToastKind::icon / semantic
    // -----------------------------------------------------------------

    #[test]
    fn icon_maps_error_and_warning_to_warning_glyph() {
        assert_eq!(ToastKind::Error.icon(), ChromeIcon::Warning);
        assert_eq!(ToastKind::Warning.icon(), ChromeIcon::Warning);
    }

    #[test]
    fn icon_maps_info_to_bell_glyph() {
        assert_eq!(ToastKind::Info.icon(), ChromeIcon::Bell);
    }

    // -----------------------------------------------------------------
    //  Keyed toasts: lifecycle, events, lifetimes
    // -----------------------------------------------------------------

    const NO_EVENTS: [ToastEvent; 0] = [];

    fn push_keyed_info(s: &mut ToastStack, key: u64, lifetime: ToastLifetime) {
        s.push_keyed(
            ToastKey(key),
            info_content(&format!("toast {key}")),
            lifetime,
            ToastPlacement::TOP_RIGHT,
        );
    }

    fn info_content(title: &str) -> ToastContent {
        ToastContent {
            kind: ToastKind::Info,
            title: title.to_owned(),
            detail: None,
            buttons: Vec::new(),
            icon: None,
        }
    }

    fn closed(key: u64) -> ToastEvent {
        ToastEvent {
            key: ToastKey(key),
            kind: ToastEventKind::Closed,
        }
    }

    fn activated(key: u64) -> ToastEvent {
        ToastEvent {
            key: ToastKey(key),
            kind: ToastEventKind::Activated,
        }
    }

    #[test]
    fn push_keyed_then_close_keyed_emits_exactly_one_closed() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        assert_eq!(s.len(), 1);
        assert_eq!(s.take_events(), NO_EVENTS, "push itself emits nothing");

        let t0 = Instant::now();
        s.close_keyed_at(t0, ToastKey(1));
        assert_eq!(s.len(), 1, "the toast fades out rather than vanishing");
        assert_eq!(s.take_events(), NO_EVENTS, "no Closed until the fade ends");

        s.sweep_expired(t0 + ANIM_OUT);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![closed(1)]);
        s.sweep_expired(t0 + ANIM_OUT * 2);
        assert_eq!(s.take_events(), NO_EVENTS, "Closed is emitted once");
    }

    /// A settled keyed toast (past its entry), for the exit-fade tests.
    fn settled_keyed(s: &mut ToastStack, key: u64) -> Instant {
        push_keyed_info(s, key, ToastLifetime::UntilDismissed);
        s.entries[0].created + ANIM_IN * 2
    }

    #[test]
    fn close_keyed_fades_out_over_anim_out_then_expires() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        assert_eq!(s.entries[0].anim(t0), SETTLED_ANIM);

        s.close_keyed_at(t0, ToastKey(1));

        let toast = &s.entries[0];
        assert_eq!(toast.anim(t0).opacity, 1.0, "the fade starts at full");
        let half = toast.anim(t0 + ANIM_OUT / 2).opacity;
        assert!((half - 0.5).abs() < 0.01, "linear: {half}");
        assert_eq!(toast.anim(t0 + ANIM_OUT).opacity, 0.0);
        assert!(!toast.is_expired(t0 + ANIM_OUT.saturating_sub(Duration::from_millis(1))));
        assert!(toast.is_expired(t0 + ANIM_OUT));
    }

    #[test]
    fn close_keyed_starts_the_animating_flag() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        s.cached_is_animating = false;

        s.close_keyed_at(t0, ToastKey(1));

        assert!(s.is_animating(), "the fade needs frames");
    }

    #[test]
    fn close_keyed_of_an_absent_key_does_not_start_the_animating_flag() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        s.cached_is_animating = false;

        s.close_keyed_at(t0, ToastKey(2));

        assert!(!s.is_animating());
    }

    #[test]
    fn closing_a_closing_toast_keeps_the_original_fade() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        s.close_keyed_at(t0, ToastKey(1));

        s.close_keyed_at(t0 + ANIM_OUT / 2, ToastKey(1));

        assert_eq!(s.entries[0].closing, Some(t0), "the fade does not restart");
        s.sweep_expired(t0 + ANIM_OUT);
        assert_eq!(s.take_events(), vec![closed(1)], "still exactly one Closed");
    }

    #[test]
    fn a_closing_toast_ignores_clicks() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        let id = s.entries[0].id;
        s.close_keyed_at(t0, ToastKey(1));

        s.apply_click(id, ToastClickPart::Body);
        s.apply_click(id, ToastClickPart::Button(1));
        s.apply_click(id, ToastClickPart::Dismiss);

        assert_eq!(s.len(), 1, "a click does not remove a fading toast");
        assert_eq!(s.take_events(), NO_EVENTS, "and reports nothing");
    }

    #[test]
    fn hover_does_not_hold_a_closing_toast() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        s.close_keyed_at(t0, ToastKey(1));
        // A hover that predates the close (or any later one) cannot extend
        // the fade.
        s.entries[0].last_hovered = Some(t0 + ANIM_OUT);

        assert!(s.entries[0].is_expired(t0 + ANIM_OUT));
        assert_eq!(s.entries[0].anim(t0 + ANIM_OUT).opacity, 0.0);
    }

    #[test]
    fn closing_mid_entry_fades_from_the_current_opacity() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::UntilDismissed);
        let created = s.entries[0].created;
        let t0 = created + ANIM_IN / 2;
        let entering = s.entries[0].anim(t0).opacity;
        assert!(entering < 1.0);

        s.close_keyed_at(t0, ToastKey(1));

        assert!(
            (s.entries[0].anim(t0).opacity - entering).abs() < 1e-6,
            "no pop to full opacity"
        );
    }

    #[test]
    fn replace_keyed_on_a_closing_toast_replaces_in_place_and_cancels_the_close() {
        let mut s = ToastStack::default();
        let t0 = settled_keyed(&mut s, 1);
        let id = s.entries[0].id;
        s.close_keyed_at(t0, ToastKey(1));
        s.cached_is_animating = false;

        s.replace_keyed_at(
            t0 + ANIM_OUT / 2,
            ToastKey(1),
            ToastKey(2),
            info_content("revived"),
            ToastLifetime::UntilDismissed,
        );

        assert_eq!(s.len(), 1);
        assert_eq!(s.entries[0].id, id, "same slot");
        assert_eq!(s.entries[0].closing, None);
        assert_eq!(s.entries[0].title, "revived");
        assert!(s.is_animating());
        s.sweep_expired(t0 + ANIM_OUT * 4);
        assert_eq!(s.len(), 1, "the cancelled close never completes");
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn close_keyed_of_an_absent_key_is_a_no_op() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.info("unkeyed", None);
        s.close_keyed(ToastKey(99));
        assert_eq!(s.len(), 2);
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn closing_an_unkeyed_toast_never_emits() {
        let mut s = ToastStack::default();
        s.info("unkeyed", None);
        let id = s.entries[0].id;
        s.apply_click(id, ToastClickPart::Body);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn keyed_fixed_toast_expiry_records_closed_on_sweep() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 7, ToastLifetime::Fixed(Duration::from_secs(2)));
        s.info("unkeyed", None);
        let created = s.entries[0].created;

        s.sweep_expired(created + Duration::from_secs(1));
        assert_eq!(s.len(), 2, "not yet expired");
        assert_eq!(s.take_events(), NO_EVENTS);

        // Past the lifetime (and its trailing fade window is not extended,
        // since it was never hovered).
        s.sweep_expired(created + Duration::from_millis(2001));
        assert_eq!(s.len(), 1, "only the keyed Fixed(2s) toast expired");
        assert_eq!(s.take_events(), vec![closed(7)]);
    }

    #[test]
    fn until_dismissed_never_expires() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::UntilDismissed);
        let created = s.entries[0].created;
        let far = created + Duration::from_hours(24 * 365);
        assert!(!s.entries[0].is_expired(far));
        s.sweep_expired(far);
        assert_eq!(s.len(), 1);
        assert_eq!(s.take_events(), NO_EVENTS);
        // And it never fades: it is fully settled forever after its entry.
        assert_eq!(s.entries[0].anim(far), SETTLED_ANIM);
    }

    #[test]
    fn until_dismissed_still_closes_by_click_and_close_keyed() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::UntilDismissed);
        let t0 = Instant::now();
        s.close_keyed_at(t0, ToastKey(1));
        s.sweep_expired(t0 + ANIM_OUT);
        assert_eq!(s.take_events(), vec![closed(1)]);
    }

    #[test]
    fn kind_default_keyed_toast_expires_like_an_unkeyed_one() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.info("unkeyed", None);
        let total = ToastKind::Info.default_duration();
        let margin = Duration::from_millis(1);

        // Each toast is stamped by its own clock read, so each is measured
        // against its own creation time.
        for toast in &s.entries {
            let created = toast.created;
            assert!(!toast.is_expired(created + total.saturating_sub(margin)));
            assert!(toast.is_expired(created + total + margin));
        }
        // The sweep must run after the later of the two has expired.
        let latest_created = s
            .entries
            .iter()
            .map(|toast| toast.created)
            .max()
            .expect("two toasts were pushed");
        s.sweep_expired(latest_created + total + margin);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![closed(1)], "unkeyed emits nothing");
    }

    #[test]
    fn fixed_lifetime_anim_fades_in_lockstep_with_expiry() {
        // The exit fade must use the same total as `is_expired`.
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::Fixed(Duration::from_secs(60)));
        let toast = &s.entries[0];
        let created = toast.created;
        // Well inside a 60s life (an Info default would already be gone).
        let mid = created + Duration::from_secs(30);
        assert!(!toast.is_expired(mid));
        assert_eq!(toast.anim(mid), SETTLED_ANIM);
        // Last 100ms of the 60s life: fading, still alive.
        let fading = created + Duration::from_millis(59_900);
        assert!(!toast.is_expired(fading));
        assert!(toast.anim(fading).opacity < 1.0);
        assert!(toast.is_expired(created + Duration::from_millis(60_001)));
    }

    #[test]
    fn evicting_past_max_toasts_closes_only_the_first_keyed() {
        let mut s = ToastStack::default();
        for key in 0..=u64::try_from(MAX_TOASTS).unwrap() {
            push_keyed_info(&mut s, key, ToastLifetime::KindDefault);
        }
        assert_eq!(s.len(), MAX_TOASTS);
        assert_eq!(s.take_events(), vec![closed(0)]);
    }

    #[test]
    fn evicting_an_unkeyed_toast_emits_nothing() {
        let mut s = ToastStack::default();
        s.info("old unkeyed", None);
        for key in 0..u64::try_from(MAX_TOASTS).unwrap() {
            push_keyed_info(&mut s, key, ToastLifetime::KindDefault);
        }
        assert_eq!(s.len(), MAX_TOASTS);
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn replace_keyed_keeps_slot_placement_and_created_and_resets_life() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.push_keyed(
            ToastKey(2),
            info_content("second"),
            ToastLifetime::KindDefault,
            ToastPlacement::WINDOW_CENTERED,
        );
        push_keyed_info(&mut s, 3, ToastLifetime::KindDefault);
        s.take_events();
        let before = s.entries[1].clone();

        let later = before.created + Duration::from_secs(5);
        s.replace_keyed_at(
            later,
            ToastKey(2),
            ToastKey(20),
            ToastContent {
                kind: ToastKind::Error,
                title: "updated".to_owned(),
                detail: Some("d".to_owned()),
                buttons: Vec::new(),
                icon: None,
            },
            ToastLifetime::Fixed(Duration::from_secs(9)),
        );
        assert_eq!(s.len(), 3);

        let after = &s.entries[1];
        assert_eq!(after.id, before.id, "same slot");
        assert_eq!(after.placement, ToastPlacement::WINDOW_CENTERED);
        assert_eq!(after.created, before.created, "no re-entry animation");
        assert_eq!(after.life_start, later, "lifetime restarts");
        assert_eq!(after.key, Some(ToastKey(20)));
        assert_eq!(after.kind, ToastKind::Error);
        assert_eq!(after.title, "updated");
        assert_eq!(after.detail.as_deref(), Some("d"));
        assert_eq!(after.lifetime, ToastLifetime::Fixed(Duration::from_secs(9)));
        assert_eq!(
            s.take_events(),
            NO_EVENTS,
            "replace emits no event for the old key"
        );
        // The old key is gone, the new one is closable.
        s.close_keyed(ToastKey(2));
        assert_eq!(s.take_events(), NO_EVENTS);
        let t0 = Instant::now();
        s.close_keyed_at(t0, ToastKey(20));
        s.sweep_expired(t0 + ANIM_OUT);
        assert_eq!(s.take_events(), vec![closed(20)]);
    }

    #[test]
    fn replace_keyed_restarts_the_expiry_clock() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::Fixed(Duration::from_secs(10)));
        let created = s.entries[0].created;
        let replaced_at = created + Duration::from_secs(9);
        s.replace_keyed_at(
            replaced_at,
            ToastKey(1),
            ToastKey(1),
            info_content("u"),
            ToastLifetime::Fixed(Duration::from_secs(10)),
        );
        // 11s after creation would have expired the old clock.
        assert!(!s.entries[0].is_expired(created + Duration::from_secs(11)));
        assert!(s.entries[0].is_expired(replaced_at + Duration::from_millis(10_001)));
    }

    #[test]
    fn replace_keyed_with_an_absent_old_key_pushes() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.replace_keyed(
            ToastKey(99),
            ToastKey(5),
            info_content("new"),
            ToastLifetime::UntilDismissed,
        );
        assert_eq!(s.len(), 2);
        assert_eq!(s.entries[1].key, Some(ToastKey(5)));
        assert_eq!(s.entries[1].lifetime, ToastLifetime::UntilDismissed);
        assert_eq!(s.entries[1].placement, ToastPlacement::TOP_RIGHT);
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn replace_keyed_public_wrapper_updates_in_place() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        let id = s.entries[0].id;
        s.replace_keyed(
            ToastKey(1),
            ToastKey(2),
            ToastContent {
                kind: ToastKind::Warning,
                ..info_content("w")
            },
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.entries[0].id, id);
        assert_eq!(s.entries[0].key, Some(ToastKey(2)));
    }

    #[test]
    fn toast_icon_is_the_override_or_the_kind_icon() {
        let mut s = ToastStack::default();
        s.info("unkeyed", None);
        s.push_keyed(
            ToastKey(1),
            ToastContent {
                icon: Some(ChromeIcon::FileManager),
                ..info_content("override")
            },
            ToastLifetime::KindDefault,
            ToastPlacement::TOP_RIGHT,
        );
        push_keyed_info(&mut s, 2, ToastLifetime::KindDefault);
        assert_eq!(s.entries[0].icon(), ToastKind::Info.icon());
        assert_eq!(s.entries[1].icon(), ChromeIcon::FileManager);
        assert_eq!(s.entries[2].icon(), ToastKind::Info.icon());
        assert_eq!(
            s.entries[1].kind,
            ToastKind::Info,
            "the override does not change the kind (and so not the accent)"
        );
    }

    #[test]
    fn replace_keyed_swaps_and_clears_the_icon() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        let with_icon = |icon| ToastContent {
            icon,
            ..info_content("x")
        };
        s.replace_keyed(
            ToastKey(1),
            ToastKey(2),
            with_icon(Some(ChromeIcon::Help)),
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.entries[0].icon(), ChromeIcon::Help);
        s.replace_keyed(
            ToastKey(2),
            ToastKey(3),
            with_icon(None),
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.entries[0].icon(), ToastKind::Info.icon());
    }

    // -----------------------------------------------------------------
    //  Click handling: stack-level `apply_click` + pure `click_target`
    // -----------------------------------------------------------------

    #[test]
    fn unkeyed_click_removes_with_no_events_for_either_part() {
        for part in [ToastClickPart::Body, ToastClickPart::Dismiss] {
            let mut s = ToastStack::default();
            s.error("e", None);
            let id = s.entries[0].id;
            s.apply_click(id, part);
            assert!(s.is_empty());
            assert_eq!(s.take_events(), NO_EVENTS);
        }
    }

    #[test]
    fn keyed_body_click_is_activated_then_closed() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 4, ToastLifetime::KindDefault);
        let id = s.entries[0].id;
        s.apply_click(id, ToastClickPart::Body);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![activated(4), closed(4)]);
    }

    #[test]
    fn keyed_dismiss_click_is_closed_only() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 4, ToastLifetime::KindDefault);
        let id = s.entries[0].id;
        s.apply_click(id, ToastClickPart::Dismiss);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![closed(4)]);
    }

    #[test]
    fn click_on_an_absent_id_is_a_no_op() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 4, ToastLifetime::KindDefault);
        s.apply_click(12_345, ToastClickPart::Body);
        assert_eq!(s.len(), 1);
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn keyed_button_click_is_button_n_then_closed() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 4, ToastLifetime::KindDefault);
        let id = s.entries[0].id;
        s.apply_click(id, ToastClickPart::Button(2));
        assert!(s.is_empty());
        let button = ToastEvent {
            key: ToastKey(4),
            kind: ToastEventKind::Button(2),
        };
        assert_eq!(s.take_events(), vec![button, closed(4)]);
    }

    #[test]
    fn unkeyed_toast_ignores_a_button_part() {
        let mut s = ToastStack::default();
        s.info("i", None);
        let id = s.entries[0].id;
        s.apply_click(id, ToastClickPart::Button(1));
        assert!(s.is_empty());
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn more_than_eight_buttons_are_capped_to_eight() {
        let many: Vec<String> = (0..12).map(|i| format!("b{i}")).collect();
        let content = ToastContent {
            buttons: many.clone(),
            icon: None,
            ..info_content("t")
        };
        let mut s = ToastStack::default();
        s.push_keyed(
            ToastKey(1),
            content.clone(),
            ToastLifetime::KindDefault,
            ToastPlacement::TOP_RIGHT,
        );
        assert_eq!(s.entries[0].buttons, many[..8]);

        // The in-place replace caps too, and replaces the old buttons.
        s.replace_keyed(
            ToastKey(1),
            ToastKey(2),
            content,
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.entries[0].buttons.len(), 8);
        s.replace_keyed(
            ToastKey(2),
            ToastKey(3),
            info_content("no buttons"),
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.entries[0].buttons.len(), 0);
    }

    #[test]
    fn unkeyed_toasts_have_no_buttons() {
        let mut s = ToastStack::default();
        s.error("e", None);
        assert_eq!(s.entries[0].buttons.len(), 0);
    }

    // -----------------------------------------------------------------
    //  lifetime clamp, eviction order, replace edge cases
    // -----------------------------------------------------------------

    #[test]
    fn a_short_fixed_lifetime_is_raised_to_the_animation_span() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::Fixed(Duration::from_millis(50)));
        let toast = &s.entries[0];
        assert_eq!(toast.total_lifetime(), Some(MIN_FIXED_LIFETIME));
        assert_eq!(MIN_FIXED_LIFETIME, ANIM_IN + ANIM_OUT);

        let created = toast.created;
        // Past the requested 50ms but inside the entry animation: still here.
        assert!(!toast.is_expired(created + Duration::from_millis(200)));
        // Entry has finished before the exit fade starts, so the toast is
        // fully settled for an instant rather than fading in and out at once.
        assert_eq!(
            toast.anim(created + ANIM_IN),
            SETTLED_ANIM,
            "settled the moment entry ends"
        );
        // It lives exactly the clamped span, then goes.
        assert!(!toast.is_expired(created + MIN_FIXED_LIFETIME));
        assert!(toast.is_expired(created + MIN_FIXED_LIFETIME + Duration::from_millis(1)));
    }

    #[test]
    fn a_fixed_lifetime_longer_than_the_span_is_left_alone() {
        let mut s = ToastStack::default();
        let long = Duration::from_secs(9);
        push_keyed_info(&mut s, 1, ToastLifetime::Fixed(long));
        assert_eq!(s.entries[0].total_lifetime(), Some(long));
    }

    #[test]
    fn hovering_past_the_lifetime_holds_then_fades_then_closes() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 5, ToastLifetime::Fixed(Duration::from_secs(2)));
        let created = s.entries[0].created;
        // Hovered at 3s, a second past the 2s lifetime.
        let hovered_at = created + Duration::from_secs(3);
        s.entries[0].last_hovered = Some(hovered_at);

        s.sweep_expired(hovered_at + Duration::from_millis(100));
        assert_eq!(s.len(), 1, "held while the hover is recent");
        s.sweep_expired(
            hovered_at + HOVER_HOLD + ANIM_OUT.saturating_sub(Duration::from_millis(1)),
        );
        assert_eq!(s.len(), 1, "still fading");
        assert_eq!(s.take_events(), NO_EVENTS);

        s.sweep_expired(hovered_at + HOVER_HOLD + ANIM_OUT);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![closed(5)]);
    }

    #[test]
    fn eviction_prefers_the_oldest_toast_that_can_expire() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 0, ToastLifetime::UntilDismissed);
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        push_keyed_info(&mut s, 2, ToastLifetime::UntilDismissed);
        push_keyed_info(&mut s, 3, ToastLifetime::Fixed(Duration::from_secs(9)));
        push_keyed_info(&mut s, 4, ToastLifetime::UntilDismissed);
        assert_eq!(s.take_events(), NO_EVENTS);

        push_keyed_info(&mut s, 5, ToastLifetime::UntilDismissed);
        assert_eq!(s.len(), MAX_TOASTS);
        assert_eq!(
            s.take_events(),
            vec![closed(1)],
            "the oldest non-UntilDismissed toast goes, not the oldest toast"
        );
        let keys: Vec<_> = s.entries.iter().filter_map(|t| t.key).collect();
        assert_eq!(
            keys,
            [0, 2, 3, 4, 5].map(ToastKey),
            "order of the survivors is kept"
        );
    }

    #[test]
    fn eviction_with_only_until_dismissed_toasts_removes_the_oldest() {
        let mut s = ToastStack::default();
        for key in 0..=u64::try_from(MAX_TOASTS).unwrap() {
            push_keyed_info(&mut s, key, ToastLifetime::UntilDismissed);
        }
        assert_eq!(s.len(), MAX_TOASTS);
        assert_eq!(s.take_events(), vec![closed(0)]);
    }

    #[test]
    fn a_new_transient_toast_is_not_evicted_to_keep_older_until_dismissed_ones() {
        // The just-pushed toast is the only one that could expire. Evicting it
        // would drop the notification before it was ever shown, so the oldest
        // UntilDismissed toast goes instead.
        let mut s = ToastStack::default();
        for key in 0..u64::try_from(MAX_TOASTS).unwrap() {
            push_keyed_info(&mut s, key, ToastLifetime::UntilDismissed);
        }
        push_keyed_info(&mut s, 99, ToastLifetime::KindDefault);
        assert_eq!(s.take_events(), vec![closed(0)]);
        assert_eq!(s.entries.last().and_then(|t| t.key), Some(ToastKey(99)));
    }

    #[test]
    fn eviction_of_an_unkeyed_expirable_toast_emits_nothing() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 0, ToastLifetime::UntilDismissed);
        s.info("transient", None);
        for key in 1..u64::try_from(MAX_TOASTS).unwrap() {
            push_keyed_info(&mut s, key, ToastLifetime::UntilDismissed);
        }
        assert_eq!(s.len(), MAX_TOASTS);
        assert_eq!(
            s.take_events(),
            NO_EVENTS,
            "the unkeyed transient toast was the one evicted"
        );
        assert!(s.entries.iter().all(|t| t.key.is_some()));
    }

    #[test]
    fn duplicate_keys_are_both_kept_and_close_keyed_closes_both() {
        // `push_keyed` does not check for uniqueness (see its doc).
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 7, ToastLifetime::KindDefault);
        push_keyed_info(&mut s, 7, ToastLifetime::KindDefault);
        assert_eq!(s.len(), 2);
        let t0 = Instant::now();
        s.close_keyed_at(t0, ToastKey(7));
        s.sweep_expired(t0 + ANIM_OUT);
        assert!(s.is_empty());
        assert_eq!(s.take_events(), vec![closed(7), closed(7)]);
    }

    #[test]
    fn replace_keyed_closes_another_toast_holding_the_new_key() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        push_keyed_info(&mut s, 2, ToastLifetime::KindDefault);
        push_keyed_info(&mut s, 3, ToastLifetime::KindDefault);
        s.take_events();
        let replaced_id = s.entries[0].id;

        // Re-key toast 1 to 3, which toast 3 already holds.
        s.replace_keyed(
            ToastKey(1),
            ToastKey(3),
            info_content("merged"),
            ToastLifetime::KindDefault,
        );

        assert_eq!(s.take_events(), vec![closed(3)], "the old holder closes");
        assert_eq!(s.len(), 2);
        let held: Vec<_> = s
            .entries
            .iter()
            .filter(|t| t.key == Some(ToastKey(3)))
            .collect();
        assert_eq!(held.len(), 1, "the key names exactly one toast");
        assert_eq!(held[0].id, replaced_id, "and it is the replaced toast");
        assert_eq!(held[0].title, "merged");
    }

    #[test]
    fn replace_keyed_with_the_same_key_closes_nothing() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.take_events();
        s.replace_keyed(
            ToastKey(1),
            ToastKey(1),
            info_content("again"),
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.len(), 1);
        assert_eq!(s.take_events(), NO_EVENTS);
    }

    #[test]
    fn replace_keyed_with_an_absent_old_key_also_closes_a_holder_of_the_new_key() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 5, ToastLifetime::KindDefault);
        s.take_events();
        s.replace_keyed(
            ToastKey(99),
            ToastKey(5),
            info_content("fresh"),
            ToastLifetime::KindDefault,
        );
        assert_eq!(s.take_events(), vec![closed(5)]);
        assert_eq!(s.len(), 1);
        assert_eq!(s.entries[0].title, "fresh");
    }

    #[test]
    fn replace_keyed_rearms_is_animating_only_when_the_content_changes() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        s.cached_is_animating = false;

        // Identical content: nothing visible changes, so nothing is re-armed.
        let same = info_content("toast 1");
        s.replace_keyed(ToastKey(1), ToastKey(1), same, ToastLifetime::KindDefault);
        assert!(!s.is_animating());

        s.replace_keyed(
            ToastKey(1),
            ToastKey(1),
            info_content("different"),
            ToastLifetime::KindDefault,
        );
        assert!(s.is_animating(), "changed text must be repainted");

        s.cached_is_animating = false;
        s.replace_keyed(
            ToastKey(1),
            ToastKey(1),
            ToastContent {
                buttons: vec!["OK".to_owned()],
                ..info_content("different")
            },
            ToastLifetime::KindDefault,
        );
        assert!(s.is_animating(), "changed buttons must be repainted");
    }

    #[test]
    fn replacing_a_fading_toast_brings_it_back_to_full_opacity() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::Fixed(Duration::from_secs(10)));
        let created = s.entries[0].created;
        let fading = created + Duration::from_millis(9_800);
        assert!(s.entries[0].anim(fading).opacity < 1.0, "premise: fading");

        s.replace_keyed_at(
            fading,
            ToastKey(1),
            ToastKey(1),
            info_content("update"),
            ToastLifetime::Fixed(Duration::from_secs(10)),
        );

        let toast = &s.entries[0];
        assert!(!toast.is_expired(fading + Duration::from_millis(500)));
        assert_eq!(
            toast.anim(fading + Duration::from_millis(1)),
            SETTLED_ANIM,
            "no re-entry animation and no leftover fade"
        );
        assert!(toast.is_expired(fading + Duration::from_millis(10_001)));
    }

    // ---- repeats of a toast that is already showing ----

    /// Push an info toast titled `title` at `placement`.
    fn say(s: &mut ToastStack, now: Instant, title: &str, placement: ToastPlacement) {
        s.push_at(now, ToastKind::Info, title.to_owned(), None, placement);
    }

    /// A toast placement about pane `pane` of window `window`.
    fn about(window: u64, pane: PaneId) -> ToastPlacement {
        ToastPlacement::WINDOW_CENTERED.with_origin(Some((WindowId::for_test(window), pane)))
    }

    #[test]
    fn a_repeated_toast_is_shown_once_and_lives_from_the_repeat() {
        let mut s = ToastStack::default();
        let here = about(1, PaneId::first());
        let first = Instant::now();
        say(&mut s, first, "Clipboard updated", here);
        say(&mut s, first, "other", here);
        let before = s.entries[0].clone();
        let repeat = first + Duration::from_secs(2);

        say(&mut s, repeat, "Clipboard updated", here);

        assert_eq!(s.len(), 2, "the repeat adds nothing to the stack");
        let after = &s.entries[1];
        assert_eq!(after.id, before.id, "the same toast, now the newest");
        assert_eq!(after.created, before.created, "it does not enter again");
        let life = ToastKind::Info.default_duration();
        let past_the_first = first + life + Duration::from_millis(1);
        assert!(
            !after.is_expired(past_the_first),
            "it does not expire on the first push's schedule"
        );
        assert!(after.is_expired(repeat + life + Duration::from_millis(1)));
    }

    #[test]
    fn the_last_thing_said_is_the_newest_toast() {
        let mut s = ToastStack::default();
        let now = Instant::now();
        for title in ["on", "off", "on"] {
            say(&mut s, now, title, ToastPlacement::WINDOW_CENTERED);
        }
        assert_eq!(s.titles(), ["off", "on"]);
    }

    #[test]
    fn a_repeated_toast_is_not_the_first_to_be_evicted() {
        let mut s = ToastStack::default();
        let now = Instant::now();
        let others: Vec<String> = (1..MAX_TOASTS).map(|n| format!("other {n}")).collect();
        say(&mut s, now, "same", ToastPlacement::TOP_RIGHT);
        for title in &others {
            say(&mut s, now, title, ToastPlacement::TOP_RIGHT);
        }
        say(&mut s, now, "same", ToastPlacement::TOP_RIGHT);
        assert_eq!(s.len(), MAX_TOASTS, "the repeat evicts nothing");

        say(&mut s, now, "one more", ToastPlacement::TOP_RIGHT);

        let titles = s.titles();
        assert!(titles.contains(&"same".to_owned()), "{titles:?}");
        assert!(!titles.contains(&others[0]), "{titles:?}");
    }

    #[test]
    fn a_repeat_during_the_fade_after_a_hover_gives_a_whole_new_lifetime() {
        let mut s = ToastStack::default();
        let first = Instant::now();
        say(&mut s, first, "same", ToastPlacement::TOP_RIGHT);
        let life = ToastKind::Info.default_duration();
        let hover_end = first + life + Duration::from_secs(5);
        s.entries[0].last_hovered = Some(hover_end);
        let fading = hover_end + HOVER_HOLD + ANIM_OUT / 2;
        assert!(s.entries[0].anim(fading).opacity < 1.0, "it is fading");

        say(&mut s, fading, "same", ToastPlacement::TOP_RIGHT);

        assert_eq!(s.len(), 1);
        let toast = &s.entries[0];
        assert!((toast.anim(fading).opacity - 1.0).abs() < f32::EPSILON);
        assert!(!toast.is_expired(fading + life));
        assert!(toast.is_expired(fading + life + Duration::from_millis(1)));
    }

    #[test]
    fn a_toast_that_says_something_else_still_stacks() {
        let here = about(1, PaneId::first());
        let now = Instant::now();
        let mut s = ToastStack::default();
        let mut push = |kind, title: &str, detail: Option<&str>, placement| {
            s.push_at(
                now,
                kind,
                title.to_owned(),
                detail.map(str::to_owned),
                placement,
            );
            s.len()
        };
        assert_eq!(push(ToastKind::Info, "a", Some("x"), here), 1);
        assert_eq!(push(ToastKind::Info, "b", Some("x"), here), 2, "title");
        assert_eq!(push(ToastKind::Info, "a", Some("y"), here), 3, "detail");
        assert_eq!(push(ToastKind::Info, "a", None, here), 4, "no detail");
        assert_eq!(push(ToastKind::Error, "a", Some("x"), here), 5, "kind");
    }

    #[test]
    fn the_same_words_about_another_pane_or_in_another_place_still_stack() {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (one, two) = (ids.next_id(), ids.next_id());
        let now = Instant::now();
        let mut s = ToastStack::default();
        for (n, placement) in [
            about(1, one),
            about(1, two),
            about(2, one),
            ToastPlacement::WINDOW_CENTERED,
            ToastPlacement::TOP_RIGHT,
        ]
        .into_iter()
        .enumerate()
        {
            say(&mut s, now, "same", placement);
            assert_eq!(s.len(), n + 1, "{placement:?}");
        }

        // The same pane, drawn by every window or by its own only.
        let mut s = ToastStack::default();
        let window = WindowId::for_test(1);
        say(
            &mut s,
            now,
            "same",
            ToastPlacement::pane_centered(window, one),
        );
        let own_window = ToastPlacement::pane_centered_in_origin_window(window, one);
        say(&mut s, now, "same", own_window);
        assert_eq!(s.len(), 2, "which windows draw it");
    }

    #[test]
    fn a_repeat_brings_a_fading_toast_back_and_wakes_the_windows() {
        let mut s = ToastStack::default();
        let first = Instant::now();
        say(&mut s, first, "same", ToastPlacement::TOP_RIGHT);
        let fading = first
            + ToastKind::Info
                .default_duration()
                .saturating_sub(ANIM_OUT / 2);
        assert!(
            s.entries[0].anim(fading).opacity < 1.0,
            "the exit fade began"
        );
        let _ = s.take_change();
        s.cached_is_animating = false;

        say(&mut s, fading, "same", ToastPlacement::TOP_RIGHT);

        assert_eq!(s.len(), 1);
        let shown = s.entries[0].anim(fading);
        assert!((shown.opacity - 1.0).abs() < f32::EPSILON, "fully visible");
        assert_eq!(s.take_change(), ToastChange::Changed, "the fade is undone");
        assert!(s.is_animating(), "the next pointer motion may repaint");
    }

    #[test]
    fn a_repeat_wakes_the_windows_only_when_it_changes_what_they_draw() {
        let mut s = ToastStack::default();
        let first = Instant::now();
        say(&mut s, first, "on", ToastPlacement::WINDOW_CENTERED);
        say(&mut s, first, "off", ToastPlacement::WINDOW_CENTERED);
        let settled = first + Duration::from_secs(1);
        let _ = s.take_change();
        s.cached_is_animating = false;

        say(&mut s, settled, "off", ToastPlacement::WINDOW_CENTERED);
        assert_eq!(
            s.take_change(),
            ToastChange::Unchanged,
            "already the newest and fully visible: nothing looks different"
        );
        assert!(!s.is_animating());
        assert_eq!(s.last_life_start(), Some(settled), "it still lives on");

        say(&mut s, settled, "on", ToastPlacement::WINDOW_CENTERED);
        assert_eq!(s.take_change(), ToastChange::Changed, "it moved");
        assert!(s.is_animating(), "the next pointer motion may repaint");
    }

    #[test]
    fn a_toast_that_expired_but_was_not_yet_removed_is_not_reused() {
        let mut s = ToastStack::default();
        let first = Instant::now();
        say(&mut s, first, "same", ToastPlacement::TOP_RIGHT);
        let old = s.entries[0].id;
        let long_after = first + Duration::from_secs(3600);

        say(&mut s, long_after, "same", ToastPlacement::TOP_RIGHT);
        s.sweep_expired(long_after);

        assert_eq!(s.len(), 1);
        assert_ne!(s.entries[0].id, old, "a new toast, with its own entry");
        assert_eq!(s.entries[0].created, long_after);
    }

    #[test]
    fn a_keyed_toast_is_neither_reused_nor_merged() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        assert_eq!(s.len(), 2, "its owner decides what a repeat means");

        say(&mut s, Instant::now(), "toast 1", ToastPlacement::TOP_RIGHT);

        assert_eq!(s.len(), 3);
        assert_eq!(s.entries[2].key, None);
    }

    // ---- producer-change record (what wakes the displaying windows) ----

    #[test]
    fn a_new_stack_records_no_change() {
        let mut s = ToastStack::default();
        assert_eq!(s.take_change(), ToastChange::Unchanged);
    }

    #[test]
    fn every_push_path_records_a_change_and_take_clears_it() {
        let mut s = ToastStack::default();
        s.info("a", None);
        assert_eq!(s.take_change(), ToastChange::Changed, "info");
        assert_eq!(s.take_change(), ToastChange::Unchanged, "taken once");

        s.error("b", None);
        assert_eq!(s.take_change(), ToastChange::Changed, "error");

        s.push_positioned(
            ToastKind::Warning,
            "c",
            None,
            ToastPlacement::WINDOW_CENTERED,
        );
        assert_eq!(s.take_change(), ToastChange::Changed, "positioned");

        push_keyed_info(&mut s, 1, ToastLifetime::KindDefault);
        assert_eq!(s.take_change(), ToastChange::Changed, "keyed");
    }

    #[test]
    fn sweeping_an_expired_toast_records_no_change() {
        let mut s = ToastStack::default();
        s.info("a", None);
        let _ = s.take_change();
        s.sweep_expired(Instant::now() + Duration::from_secs(3600));
        assert!(s.is_empty(), "the toast expired");
        assert_eq!(
            s.take_change(),
            ToastChange::Unchanged,
            "expiry is scheduled by each window's own delay, not by a wake"
        );
    }

    #[test]
    fn a_click_records_no_change() {
        let mut s = ToastStack::default();
        s.info("a", None);
        let id = s.entries[0].id;
        let _ = s.take_change();
        s.apply_click(id, ToastClickPart::Body);
        assert_eq!(s.take_change(), ToastChange::Unchanged);
    }

    #[test]
    fn closing_a_keyed_toast_records_a_change_but_closing_an_absent_key_does_not() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::UntilDismissed);
        let _ = s.take_change();

        s.close_keyed(ToastKey(2));
        assert_eq!(s.take_change(), ToastChange::Unchanged, "absent key");

        s.close_keyed(ToastKey(1));
        assert_eq!(s.take_change(), ToastChange::Changed, "fade started");
    }

    #[test]
    fn replacing_with_identical_content_records_no_change() {
        let mut s = ToastStack::default();
        push_keyed_info(&mut s, 1, ToastLifetime::UntilDismissed);
        let _ = s.take_change();

        s.replace_keyed(
            ToastKey(1),
            ToastKey(1),
            info_content("toast 1"),
            ToastLifetime::UntilDismissed,
        );
        assert_eq!(
            s.take_change(),
            ToastChange::Unchanged,
            "nothing displayed differs, so no window needs a frame"
        );

        s.replace_keyed(
            ToastKey(1),
            ToastKey(1),
            info_content("different"),
            ToastLifetime::UntilDismissed,
        );
        assert_eq!(s.take_change(), ToastChange::Changed, "new text");
    }

    #[test]
    fn an_unchanged_stack_wakes_no_window() {
        let windows = [WindowId::for_test(1), WindowId::for_test(2)];
        assert_eq!(
            ToastChange::Unchanged.windows_to_wake(windows),
            Vec::<WindowId>::new()
        );
    }

    #[test]
    fn a_pane_anchored_toast_still_wakes_every_displaying_window() {
        // A pane-centered toast is laid out window-centered by every window
        // other than its origin, so each of them draws it and needs the frame.
        let windows = [WindowId::for_test(1), WindowId::for_test(2)];
        let mut s = ToastStack::default();
        s.push_positioned(
            ToastKind::Info,
            "Copied",
            None,
            ToastPlacement::pane_centered(windows[0], PaneId::first()),
        );

        assert_eq!(s.take_change().windows_to_wake(windows), windows.to_vec());
    }

    #[test]
    fn a_changed_stack_wakes_every_displaying_window() {
        let windows = [WindowId::for_test(1), WindowId::for_test(2)];
        assert_eq!(
            ToastChange::Changed.windows_to_wake(windows),
            windows.to_vec()
        );
        assert_eq!(
            ToastChange::Changed.windows_to_wake(std::iter::empty()),
            Vec::<WindowId>::new(),
            "no terminal window displays toasts: nothing to wake"
        );
    }
}
