// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Chrome-damage decision, extracted for reuse and unit testing.
//!
//! This module produces [`freminal_windowing::ChromeDamage`] — the
//! decision input for whether static chrome (menu bar, tab bar, pane
//! borders, broadcast label, and every overlay: modals/toasts/tooltips/
//! popups) changed on the frame just rendered. It implements two of the
//! three signal families that decision draws on:
//!
//! - **"app-level chrome-change signals"**: [`ChromeSignals`] bundles
//!   the individual per-frame booleans the app already computes (or can
//!   cheaply compute) for each row of the table. [`ChromeSignals::any_fired`]
//!   ORs them together.
//! - **"self-dismissal settle rule"**: a
//!   dismissible chrome element (toast, About, Welcome, paste/broadcast/
//!   close-guard dialogs, save-layout prompt) can vanish *during its own
//!   render pass* (the proven toast hazard: it draws itself, then
//!   `retain`-removes itself as expired, then requests no further repaint
//!   because the stack is now empty). Comparing this frame's post-render
//!   state to *last frame's* post-render state shows no delta and misses
//!   the transition entirely. [`DismissiblePresence`] + [`dismissible_presence_transitioned`]
//!   implement the fix: presence is sampled *before* any dismissible
//!   element's `.show(ctx)` call this frame and *after* all of them, and
//!   the two samples are diffed — catching the transition even when the
//!   cross-frame (last-frame-vs-this-frame) comparison would not.
//!
//! **NOT covered here**: egui's own `repaint_delay` and chrome-affecting
//! input events (including the region-aware pointer-motion gate) are
//! `run_frame`-side signals. The font-atlas-resize retroactive-FULL
//! fallback is likewise `run_frame`-side — it can only be detected *after*
//! the terminal band tessellates. This module produces app-level signals
//! only.
//!
//! Like [`super::frame_damage`], every function here is pure — no `self`,
//! no `egui` context, no window state — so it is directly unit-testable.

use std::ops::ControlFlow;
use std::sync::Arc;

use crate::gui::app_impl::TabBarVisibility;
use crate::gui::consent::ConsentPromptId;
use crate::gui::panes::{Pane, PaneId, TabBarPointer};
use crate::gui::program_status_badge::{
    ProgramStatusAck, ProgramStatusBadge, badge_for, shown_badge, tooltip_text,
};
use crate::gui::program_status_watch::ProgramStatusLook;
use crate::gui::tab_groups::{TabGroup, TabGroupId};
use crate::gui::tabs::{Tab, TabId, TabManager};
use crate::gui::terminal::cursor_appearance::EchoState;
use crate::gui::view_state::ViewState;
use crate::gui::window_overlay::{OverlayPresence, OverlayState};
use freminal_terminal_emulator::snapshot::ProgramStatusEntry;

/// Number of frames after window creation during which chrome is always
/// forced `Changed`. The font atlas, layout, and
/// `PanelState` id-maps settle over the first 1-2 frames; giving a small
/// margin (3) is cheap insurance against a `Partial` present being taken
/// (see `compose_with_chrome_damage`) before steady state.
pub const WARMUP_FRAMES: u32 = 3;

/// Whether a window is still in its startup warm-up window: the
/// first [`WARMUP_FRAMES`] rendered frames are always forced `Changed` while
/// the font atlas / layout / `PanelState` id-maps settle. `frames_rendered`
/// is the count of frames rendered so far for this window (0 on the very
/// first frame).
#[must_use]
pub const fn is_chrome_warming_up(frames_rendered: u32) -> bool {
    frames_rendered < WARMUP_FRAMES
}

/// Everything the app measured this frame that bears on whether static
/// chrome changed. Each field maps to a row of the table
/// that the app can compute without any `run_frame`-side state; see the
/// module doc for what is deliberately NOT here (egui-side
/// signals, font-atlas resize).
///
/// All fields independently force `Changed` when true — see
/// [`ChromeSignals::any_fired`]. Each is an unrelated, independently-sourced
/// per-frame observation (not a state machine), which is why this is a flat
/// bag of bools rather than an enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct ChromeSignals {
    /// Any menu/dropdown, modal/dialog, or tab-rename editor open
    /// (`ui_overlay_open` in `app_impl.rs`: an open menu, or any overlay
    /// `FreminalGui::modal_open` reports).
    pub any_overlay_open: bool,
    /// Theme, profile, or background-opacity change (`style_cache` miss).
    pub style_changed: bool,
    /// The active pane changed (pane switch within a tab, or a tab switch)
    /// — moves the active-pane border highlight.
    pub active_pane_changed: bool,
    /// Tab count, tab-id-list, or active-tab id changed vs. last frame.
    pub tab_set_changed: bool,
    /// Any tab's label changed vs. last frame: its resolved display name
    /// (rename, OSC title, or a `TabTitlePolicy` recombination of the two) or
    /// its bell dot. Also fires when a tab joins or leaves a group or a group
    /// is created, deleted, renamed, recoloured, collapsed or expanded.
    pub tab_title_changed: bool,
    /// The active tab's rendered pane set (split/close) or zoom state
    /// changed vs. last frame — pane borders move/appear/disappear — or the
    /// bars around the terminal band moved ([`ChromeLayoutSample`]): the
    /// menu bar or tab bar appeared, vanished or changed position, so the
    /// whole terminal band shifted.
    pub pane_layout_changed: bool,
    /// The active tab's broadcast-input flag changed vs. last frame — the
    /// broadcast label and border tint appear/disappear/retint.
    pub broadcast_state_changed: bool,
    /// A window-post-process shader is active or has a pending
    /// (re)compile (`shader_recomposites` in `app_impl.rs`) — it
    /// recomposites the whole window every frame, redrawing chrome on top.
    pub shader_active: bool,
    /// Any rendered pane has an active bell flash.
    pub bell_active: bool,
    /// Any toast is currently on the stack. Unlike the other rows, this
    /// does not by itself prove a *transition* — it is the "stays forced
    /// while visible" half; the *transition* half (added/expired) is
    /// covered separately by [`DismissiblePresence`], mirroring how
    /// `toast_active` also forces `FrameDamage::Full` every frame it is up
    /// in `decide_frame_damage` for the same reason (a toast's
    /// hover/dismiss hit-test needs live input testing, not stale cache).
    pub toast_active: bool,
    /// The window's inner size (physical pixels) changed vs. last frame.
    pub size_changed: bool,
    /// `pixels_per_point` (DPI/scale-factor) changed vs. last frame.
    pub ppp_changed: bool,
    /// The window gained or lost OS focus this frame — affects the active
    /// pane's border/cursor style.
    pub focus_changed: bool,
    /// Still within the first [`WARMUP_FRAMES`] frames since window
    /// creation — force `Changed` unconditionally until steady
    /// state.
    pub warming_up: bool,
    /// Any rendered pane has an open overlay whose chrome this frame is
    /// **not provably bounded**: the `Order::Foreground` right-click
    /// context menu or command-history palette, the `Order::Tooltip`
    /// URL-hover tooltip, OR a search overlay whose safety classification
    /// is `TooltipMayEscape`. These all paint outside the captured
    /// terminal-band range (TAIL chrome) with no known extent, so a REPLAY
    /// frame would otherwise discard their freshly-built shapes and
    /// repaint the stale cached tail from before the overlay opened —
    /// making the open overlay vanish or ghost. Context-menu/command-history
    /// and the URL tooltip are chrome that must be covered. (The name predates the tooltip addition; it covers
    /// all above-band per-pane terminal overlays with unknown extent, not
    /// only `Order::Foreground`.)
    ///
    /// **Bounded search is the named exception.** A normal
    /// search frame — no tooltip-bearing control hovered — no longer sets
    /// this signal: its highlight-row and popup-rect geometry already
    /// joins `FrameDamage` directly (`PaneDamageInput::search_overlay_rects`,
    /// consumed by `decide_frame_damage`), so escalating the whole window
    /// `Changed` for it would erase that bounded damage's benefit for no
    /// reason. See `chrome_damage::pane_forces_foreground_overlay_open`
    /// for the per-pane decision that computes this field's contribution.
    pub foreground_overlay_open: bool,
    /// A popup that is drawn over the window -- a menu-bar dropdown, the tab
    /// rename editor, the terminal context menu or the command-history
    /// palette -- opened, closed or changed, compared with the previous
    /// frame's drawn set ([`PopupPresence`]).
    ///
    /// `any_overlay_open` and `foreground_overlay_open` are levels read after
    /// the frame's widgets ran, and a popup that closes during its own draw
    /// pass has already cleared them by then, so the frame that must erase the
    /// popup would otherwise find nothing set. Diffing the drawn set against
    /// the previous frame's catches the closing frame itself.
    ///
    /// **Classification: GLOBAL**, like the other chrome overlays: these popups
    /// paint above the terminal band with no recorded extent.
    pub popup_presence_changed: bool,
    /// A bell flash that was painted last frame is gone this frame
    /// ([`BellFlash`]). The flash tints the pane; nothing else repaints that
    /// tint once `bell_since` clears, and the level `bell_active` is already
    /// false on that frame.
    ///
    /// **Classification: BOUNDABLE-WITH-WORK.** The tint covers the pane's own
    /// rect, so a pane-bounded region exists in principle, but the pane
    /// rect-to-framebuffer geometry is only available inside the terminal
    /// widget's `show`, and every frame while the flash is set is already
    /// presented in full. Bounding only the last frame would save nothing, so
    /// the clear frame is presented in full as well.
    pub bell_flash_cleared: bool,
    /// The menu bar's recording dot appeared or vanished since the previous
    /// frame ([`RecordingDot`]). Recording is toggled by a key binding or the
    /// Session menu, and nothing else repaints the menu bar for it when the
    /// recording toast is disabled. The dot is sampled as the menu bar drew it.
    ///
    /// **Classification: BOUNDABLE-WITH-WORK.** The dot sits at a known place in
    /// the menu bar, but the menu bar's rect is not turned into a bounded
    /// damage region (chrome damage is `Changed` or `Unchanged`), so the change
    /// is presented in full.
    pub recording_dot_changed: bool,
}

impl ChromeSignals {
    /// Whether any individual signal fired this frame. A `true` from
    /// any field forces the frame `Changed`; only when *every* field is
    /// `false` does this contribute nothing to the decision.
    const fn any_fired(&self) -> bool {
        self.any_overlay_open
            || self.style_changed
            || self.active_pane_changed
            || self.tab_set_changed
            || self.tab_title_changed
            || self.pane_layout_changed
            || self.broadcast_state_changed
            || self.shader_active
            || self.bell_active
            || self.toast_active
            || self.size_changed
            || self.ppp_changed
            || self.focus_changed
            || self.warming_up
            || self.foreground_overlay_open
            || self.popup_presence_changed
            || self.bell_flash_cleared
            || self.recording_dot_changed
    }
}

#[cfg(feature = "frame-profiling")]
impl ChromeSignals {
    /// Frame-profiling instrumentation: name/value pairs for all 18 signal fields, in
    /// declaration order, used solely by the (feature-gated) per-signal
    /// frame-profiling counters in `app_impl.rs`.
    ///
    /// Destructures `self` with **no `..`** — if a future field is added to
    /// `ChromeSignals`, this will fail to compile ("pattern does not
    /// mention field `whatever`") until updated here, which is exactly the
    /// exhaustiveness guarantee the harness needs: a silently-uncounted
    /// extra signal would make "which signal fired" investigations wrong
    /// forever, and this makes that impossible to forget.
    pub(crate) const fn named_fields(self) -> [(&'static str, bool); 18] {
        let Self {
            any_overlay_open,
            style_changed,
            active_pane_changed,
            tab_set_changed,
            tab_title_changed,
            pane_layout_changed,
            broadcast_state_changed,
            shader_active,
            bell_active,
            toast_active,
            size_changed,
            ppp_changed,
            focus_changed,
            warming_up,
            foreground_overlay_open,
            popup_presence_changed,
            bell_flash_cleared,
            recording_dot_changed,
        } = self;
        [
            ("any_overlay_open", any_overlay_open),
            ("style_changed", style_changed),
            ("active_pane_changed", active_pane_changed),
            ("tab_set_changed", tab_set_changed),
            ("tab_title_changed", tab_title_changed),
            ("pane_layout_changed", pane_layout_changed),
            ("broadcast_state_changed", broadcast_state_changed),
            ("shader_active", shader_active),
            ("bell_active", bell_active),
            ("toast_active", toast_active),
            ("size_changed", size_changed),
            ("ppp_changed", ppp_changed),
            ("focus_changed", focus_changed),
            ("warming_up", warming_up),
            ("foreground_overlay_open", foreground_overlay_open),
            ("popup_presence_changed", popup_presence_changed),
            ("bell_flash_cleared", bell_flash_cleared),
            ("recording_dot_changed", recording_dot_changed),
        ]
    }
}

/// Presence of each dismissible chrome element, sampled once per frame.
///
/// Field order/identity is stable frame-to-frame (it is a fixed struct, not
/// a dynamic collection), which is what makes a plain `PartialEq` diff
/// ([`dismissible_presence_transitioned`]) a correct membership-change test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DismissiblePresence {
    /// The open dialogs that have no signal of their own (see
    /// [`OverlayPresence`]).
    pub overlays: OverlayPresence,
    /// The consent prompt on screen, if any (`PerWindowState::consent`). It
    /// carries the prompt's id so a prompt replaced by its successor in one
    /// frame still counts as a presence transition.
    pub consent_prompt: Option<ConsentPromptId>,
    /// Whether the shared toast stack is non-empty (`FreminalGui::toasts`).
    pub any_toast: bool,
}

/// Self-dismissal settle rule: a
/// dismissible element transitioning present<->absent must force THIS frame
/// AND the next frame FULL, so the cache is never rebuilt from the frame that
/// still contains a vanishing element. Returns true if `prev != current`
/// (any element changed presence this frame).
///
/// The caller is responsible for calling this twice per frame and OR-ing the
/// results — once for the before-`.show()`-vs-after-`.show()` comparison
/// (which is the one that catches the toast intra-frame self-dismissal
/// hazard) and once for the after-this-frame-vs-after-last-frame comparison
/// (which catches an element opened/closed by something other than its own
/// `.show()`, e.g. a menu action). See the finding-1 test below for why the
/// intra-frame comparison is load-bearing and the cross-frame one alone is
/// not sufficient.
pub fn dismissible_presence_transitioned(
    prev: DismissiblePresence,
    current: DismissiblePresence,
) -> bool {
    prev != current
}

/// Whether a tab's bell dot is drawn in the tab bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabBellDot {
    /// The tab is in the background and its active pane rang the bell.
    Shown,
    /// No dot is drawn for this tab.
    Hidden,
}

impl TabBellDot {
    /// The dot the tab bar draws for `tab`. The active tab never shows one
    /// (the user is already looking at it). This is the single definition:
    /// the tab bar draws from it and [`TabBarSample`] diffs it.
    #[must_use]
    pub fn of(tab: &Tab, activity: TabActivity) -> Self {
        Self::of_pane(tab.active_pane(), activity)
    }

    /// [`Self::of`] for a caller that has already resolved the tab's active
    /// pane.
    #[must_use]
    pub fn of_pane(active_pane: Option<&Pane>, activity: TabActivity) -> Self {
        match activity {
            TabActivity::Active => Self::Hidden,
            TabActivity::Background => {
                if active_pane.is_some_and(|pane| pane.bell_active) {
                    Self::Shown
                } else {
                    Self::Hidden
                }
            }
        }
    }
}

/// Whether a tab is the window's active tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabActivity {
    /// The tab being shown.
    Active,
    /// Any other tab.
    Background,
}

/// Whether the `[security] password_indicator` option asks for a lock icon
/// while a pane is in echo-off mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordIndicator {
    /// The lock icon is drawn while the pane's echo is off.
    Enabled,
    /// No lock icon is ever drawn.
    Disabled,
}

impl PasswordIndicator {
    /// Build from the raw `[security] password_indicator` config toggle.
    #[must_use]
    pub const fn from_config(password_indicator: bool) -> Self {
        if password_indicator {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

/// What the tab bar shows: the tab set, which tab is active, each tab's
/// label, each tab's bell dot and password lock, which group each tab is in,
/// and each group's name, colour and collapse state.
///
/// **Classification: BOUNDABLE-WITH-WORK**, like a title change. The group
/// chips sit inside the tab strip and the group line in the band under the
/// tabs, still inside the tab bar's panel, but chrome damage has no bounded
/// form (it is `Changed` or `Unchanged`), so a group change is reported
/// through the same `tab_title_changed` row and presented in full.
///
/// Sampled at the moment the tab bar is drawn, **before** anything that can
/// change those values later in the same frame (the window-command drain that
/// writes OSC 0/2 titles and bells runs after the bar is drawn). Diffing the
/// sample against the previous frame's therefore reports what the bar
/// actually displayed, so a change the frame could not show yet is reported
/// by the first frame that draws it rather than by the frame that merely
/// observed it.
///
/// A bar that is not drawn shows nothing, so the sample of a hidden bar holds
/// no tabs, titles, badges or groups, and a change to one of them presents
/// nothing for the bar's sake. It does hold [`Self::menu_bar_lock`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarSample {
    /// Whether the bar was drawn.
    pub(super) visibility: TabBarVisibility,
    /// The password lock the **menu** bar drew for the active pane: read
    /// before it drew, and the value it was handed to draw. A menu-bar value
    /// lives in the tab bar's sample because the menu bar draws the same lock a
    /// tab does ([`Self::lock_of`]) and this sample is its only damage signal.
    ///
    /// It is never read again for the sample. The menu bar draws first, so a
    /// later read could record a lock it did not draw, and no later frame
    /// would report the difference. With the tab bar shown this can therefore
    /// differ from the active tab's badge for a frame.
    pub(super) menu_bar_lock: EchoState,
    /// Tab ids in display order — captures add/remove/reorder.
    pub tab_ids: Vec<TabId>,
    /// The active tab's id — captures a tab switch even when the id list
    /// and order are otherwise unchanged.
    pub active_tab_id: Option<TabId>,
    /// Each tab's resolved display name (under the active `TabTitlePolicy`),
    /// in the same order as `tab_ids` — captures rename / OSC-title changes.
    pub tab_titles: Vec<String>,
    /// Each tab's bell dot and password lock, in the same order as `tab_ids`.
    pub tab_badges: Vec<TabBadges>,
    /// The window's groups in creation order — captures a group's creation or
    /// deletion, a rename, a colour change and a collapse change.
    pub groups: Vec<TabGroup>,
    /// The group each tab is in, parallel to `tab_ids` — captures a tab
    /// joining or leaving a group. Empty when the window has no groups,
    /// because then no tab can be in one (`TabManager` never lets a tab name a
    /// group that does not exist). Otherwise it has one entry per tab.
    pub tab_groups: Vec<Option<TabGroupId>>,
}

impl Default for TabBarSample {
    /// The sample of a window that has drawn nothing: a shown bar with no
    /// tabs, which no window matches.
    fn default() -> Self {
        Self {
            visibility: TabBarVisibility::Shown,
            menu_bar_lock: EchoState::Normal,
            tab_ids: Vec::new(),
            active_tab_id: None,
            tab_titles: Vec::new(),
            tab_badges: Vec::new(),
            groups: Vec::new(),
            tab_groups: Vec::new(),
        }
    }
}

/// The small marks the tab bar draws on a tab besides its label.
///
/// One entry per tab, so a frame that compares the sample against the live
/// tabs reads both marks from one pane lookup and one slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabBadges {
    /// The tab's bell dot.
    pub bell_dot: TabBellDot,
    /// The tab's password lock as the bar draws it: [`EchoState::EchoOff`]
    /// only when the indicator is enabled and the tab's active pane is in
    /// echo-off mode.
    pub lock: EchoState,
    /// The badge for the tab's active pane's most urgent program-status
    /// record, drawn on every tab (the active one too) in the bell's place.
    ///
    /// **Classification: BOUNDABLE-NOW.** It is drawn inside the tab bar, which
    /// already has its own damage path: [`TabBarSample`] reports a change as a
    /// label change, and nothing here reaches terminal damage.
    pub program_status: Option<ProgramStatusBadge>,
}

impl TabBarSample {
    /// Sample what the tab bar shows for `tabs` under the given title policy,
    /// into a new sample. `update()` refills a recycled one instead; this is
    /// the plain form the tests compare it against.
    #[cfg(test)]
    #[must_use]
    pub fn sample(
        tabs: &TabManager,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
        indicator: PasswordIndicator,
        look: &ProgramStatusLook,
    ) -> Self {
        let mut sample = Self::default();
        let menu_bar_lock = Self::lock_of(tabs.active_tab(), indicator);
        sample.refill(
            tabs,
            title_policy,
            title_separator,
            indicator,
            look,
            menu_bar_lock,
        );
        sample
    }

    /// Overwrite this sample with what the tab bar shows for `tabs`, reusing
    /// the sample's buffers (and each title's `String`) so a frame whose tab
    /// set did not grow allocates nothing. The result equals a freshly built
    /// sample of the same tabs.
    ///
    /// The program-status badges are read from the records `look` proves were
    /// loaded this frame. `menu_bar_lock` is recorded as given (see
    /// [`Self::menu_bar_lock`]).
    pub fn refill(
        &mut self,
        tabs: &TabManager,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
        indicator: PasswordIndicator,
        look: &ProgramStatusLook,
        menu_bar_lock: EchoState,
    ) {
        self.visibility = TabBarVisibility::Shown;
        self.menu_bar_lock = menu_bar_lock;
        let active_index = tabs.active_index();
        self.active_tab_id = Some(tabs.active_tab().id);
        self.tab_ids.clear();
        self.tab_ids.extend(tabs.iter().map(|t| t.id));
        self.tab_titles.truncate(tabs.tab_count());
        for (index, tab) in tabs.iter().enumerate() {
            let title = tab.display_name(title_policy, title_separator);
            match self.tab_titles.get_mut(index) {
                Some(slot) => {
                    slot.clear();
                    slot.push_str(&title);
                }
                None => self.tab_titles.push(title.into_owned()),
            }
        }
        self.tab_badges.clear();
        self.tab_badges
            .extend(tabs.iter().enumerate().map(|(index, tab)| {
                Self::badges_of(tab, tab.active_pane(), index, active_index, indicator, look)
            }));
        // `TabGroup`'s derived `Clone` rebuilds every name, so each retained
        // slot is overwritten field by field to keep its `String` allocation.
        let live = tabs.groups();
        self.groups.truncate(live.len());
        for (slot, group) in self.groups.iter_mut().zip(live) {
            slot.id = group.id;
            slot.name.clone_from(&group.name);
            slot.color = group.color;
            slot.collapse = group.collapse;
        }
        let retained = self.groups.len();
        self.groups.extend_from_slice(&live[retained..]);
        self.tab_groups.clear();
        if !live.is_empty() {
            self.tab_groups.extend(tabs.iter().map(Tab::group));
        }
    }

    /// Overwrite this sample with that of a bar that is not drawn: no tabs,
    /// and `menu_bar_lock`, the lock the menu bar drew.
    pub fn refill_hidden(&mut self, menu_bar_lock: EchoState) {
        self.visibility = TabBarVisibility::Hidden;
        self.menu_bar_lock = menu_bar_lock;
        self.active_tab_id = None;
        self.tab_ids.clear();
        self.tab_titles.clear();
        self.tab_badges.clear();
        self.groups.clear();
        self.tab_groups.clear();
    }

    /// Whether the groups and each tab's membership still match this sample.
    ///
    /// Kept apart from the per-tab walk of [`Self::still_shows`] so that walk
    /// stays as small as it is without groups: a window with no groups pays
    /// one length comparison and never reaches here. The caller has already
    /// checked that the group counts agree.
    fn groups_still_shown(&self, tabs: &TabManager) -> bool {
        self.groups.as_slice() == tabs.groups()
            && self.tab_groups.len() == tabs.tab_count()
            && self
                .tab_groups
                .iter()
                .copied()
                .eq(tabs.iter().map(Tab::group))
    }

    /// The password lock of `tab`. This is the single definition: the sample
    /// records it and both bars draw the recorded value, so a lock appearing
    /// or disappearing is reported exactly when it is drawn.
    /// With the indicator disabled the lock is never drawn, so the pane's
    /// echo state is not observed at all.
    #[must_use]
    pub fn lock_of(tab: &Tab, indicator: PasswordIndicator) -> EchoState {
        Self::lock_of_pane(tab.active_pane(), indicator)
    }

    /// [`Self::lock_of`] for a caller that has already resolved the tab's
    /// active pane. With the indicator disabled the pane is not read.
    fn lock_of_pane(active_pane: Option<&Pane>, indicator: PasswordIndicator) -> EchoState {
        match indicator {
            PasswordIndicator::Disabled => EchoState::Normal,
            PasswordIndicator::Enabled => EchoState::from_echo_off(
                active_pane.is_some_and(|p| p.echo_off.load(std::sync::atomic::Ordering::Relaxed)),
            ),
        }
    }

    /// Whether `tabs` still shows exactly what this sample recorded, decided
    /// without building a second sample.
    ///
    /// Equivalent to comparing against a freshly built sample of `tabs`, but it compares each tab against the recorded values
    /// as it goes, so the common frame (nothing changed) allocates nothing. A
    /// title is only composed into a new string when a tab has both a custom
    /// name and a shell title under a combining policy.
    ///
    /// The recorded menu bar lock is compared with the live one too, so a lock
    /// that changed after the menu bar drew is not shown still. It is all a
    /// hidden bar's sample is compared on.
    #[must_use]
    pub fn still_shows(
        &self,
        tabs: &TabManager,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
        indicator: PasswordIndicator,
        look: &ProgramStatusLook,
    ) -> bool {
        if self.visibility == TabBarVisibility::Hidden {
            return self.menu_bar_lock == Self::lock_of(tabs.active_tab(), indicator);
        }
        self.groups.len() == tabs.groups().len()
            && (self.groups.is_empty() || self.groups_still_shown(tabs))
            && self.tabs_still_shown(tabs, title_policy, title_separator, indicator, look)
            // The active tab's badge was just found to hold the live lock, so
            // the menu bar's is compared with it and the pane is read once.
            && self
                .tab_badges
                .get(tabs.active_index())
                .is_some_and(|badge| badge.lock == self.menu_bar_lock)
    }

    /// The tab set, active tab, titles and badges half of [`Self::still_shows`].
    ///
    /// A function of its own so the group checks stay outside it: with them
    /// inside, the per-tab walk below stops being inlined, which costs every
    /// frame about 130 instructions (measured with callgrind on
    /// `damage_decision/stage_chrome_steady_frame`).
    fn tabs_still_shown(
        &self,
        tabs: &TabManager,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
        indicator: PasswordIndicator,
        look: &ProgramStatusLook,
    ) -> bool {
        let count = tabs.tab_count();
        if self.active_tab_id != Some(tabs.active_tab().id)
            || self.tab_ids.len() != count
            || self.tab_titles.len() != count
            || self.tab_badges.len() != count
        {
            return false;
        }
        let active_index = tabs.active_index();
        // Every recorded list was just checked to hold `count` entries, so
        // looking each up by tab position cannot miss.
        let (ids, titles, badges) = (
            self.tab_ids.as_slice(),
            self.tab_titles.as_slice(),
            self.tab_badges.as_slice(),
        );
        tabs.iter().enumerate().all(|(index, tab)| {
            // One walk of the pane tree per tab serves the title and both
            // badges.
            let pane = tab.active_pane();
            let (Some(id), Some(title), Some(badge)) =
                (ids.get(index), titles.get(index), badges.get(index))
            else {
                return false;
            };
            tab.id == *id
                && Self::badges_of(tab, pane, index, active_index, indicator, look) == *badge
                && tab
                    .display_name_for(pane, title_policy, title_separator)
                    .as_ref()
                    == title.as_str()
        })
    }

    /// The badges the bar draws for the tab at `index` whose active pane is
    /// `active_pane`, given which index is the active tab.
    #[inline]
    fn badges_of(
        tab: &Tab,
        active_pane: Option<&Pane>,
        index: usize,
        active_index: usize,
        indicator: PasswordIndicator,
        look: &ProgramStatusLook,
    ) -> TabBadges {
        TabBadges {
            bell_dot: TabBellDot::of_pane(active_pane, Self::activity_at(index, active_index)),
            lock: Self::lock_of_pane(active_pane, indicator),
            program_status: Self::program_status_of(tab, look),
        }
    }

    /// The program-status badge the bar draws for `tab`: the most urgent
    /// record across every pane of the tab, each pane's records filtered by
    /// that pane's own acknowledgement. The single definition: the bar draws
    /// from it and the sample diffs it.
    ///
    /// A higher urgency wins across panes; at equal urgency the tab's active
    /// pane wins, then the first pane in tree order. The `updated` values of
    /// different panes are not compared, because each is a clock of its own
    /// terminal. A zoomed tab considers every pane too.
    ///
    /// The records are the ones each pane's watch loaded this frame, proven by
    /// `look`; nothing is loaded from a snapshot here. A pane that was never
    /// refreshed (a new one) has no records and shows nothing.
    #[must_use]
    pub fn program_status_of(tab: &Tab, look: &ProgramStatusLook) -> Option<ProgramStatusBadge> {
        // The badge alone: nothing is held across panes but the leading
        // badge, so nothing is cloned and no record is scanned twice.
        Self::lead_across_panes(
            tab,
            |pane| {
                shown_badge(
                    pane.view_state.program_status_watch.records(look),
                    pane.view_state.program_status_ack,
                )
            },
            |badge| *badge,
        )
    }

    /// The tooltip text for the badge [`Self::program_status_of`] gives `tab`,
    /// describing the record that wins, or `None` when it has none.
    #[must_use]
    pub fn program_status_tooltip(tab: &Tab, look: &ProgramStatusLook) -> Option<String> {
        Self::with_winning_program_status(tab, look, |badge, entry| tooltip_text(entry, badge))
    }

    /// Run `read` on the badge and record that win across the panes of `tab`.
    fn with_winning_program_status<R>(
        tab: &Tab,
        look: &ProgramStatusLook,
        read: impl FnOnce(ProgramStatusBadge, &ProgramStatusEntry) -> R,
    ) -> Option<R> {
        // Each pane showing a badge hands over the loaded records its badge
        // was decided from, so the entry given to `read` comes from the very
        // list that decided the winner. A pane showing nothing hands over
        // nothing; a pane that loses gives its share back at once. This path
        // runs for a tooltip or a menu, not on every frame.
        let (_, ack, records) = Self::lead_across_panes(
            tab,
            |pane| {
                let ack = pane.view_state.program_status_ack;
                let records = pane.view_state.program_status_watch.shared_records(look)?;
                let badge = shown_badge(records, ack)?;
                Some((badge, ack, Arc::clone(records)))
            },
            |(badge, _, _): &(
                ProgramStatusBadge,
                ProgramStatusAck,
                Arc<[ProgramStatusEntry]>,
            )| *badge,
        )?;
        // The badge is taken from the held records, so it always describes
        // the entry handed to `read`, even if the pane published since.
        let (badge, entry) = badge_for(&records, ack)?;
        Some(read(badge, entry))
    }

    /// The leading candidate across the panes of `tab`, in one walk of the
    /// tree in tree order. `candidate` gives a pane's candidate, `None` when
    /// it shows nothing, and `badge_of` the badge a candidate ranks by.
    ///
    /// A candidate takes the lead when its badge outranks the leader's. At
    /// equal urgency the tab's active pane takes the lead wherever it sits,
    /// and otherwise the earlier pane keeps it. A tree that cannot be walked
    /// has no panes, so it gives `None`.
    fn lead_across_panes<T>(
        tab: &Tab,
        mut candidate: impl FnMut(&Pane) -> Option<T>,
        badge_of: impl Fn(&T) -> ProgramStatusBadge,
    ) -> Option<T> {
        let mut best: Option<T> = None;
        let _ = tab.pane_tree.try_for_each_pane(|pane| {
            if let Some(next) = candidate(pane) {
                let takes_lead = best.as_ref().is_none_or(|held| {
                    let (next_badge, held_badge) = (badge_of(&next), badge_of(held));
                    next_badge.outranks(held_badge)
                        || (pane.id == tab.active_pane && !held_badge.outranks(next_badge))
                });
                if takes_lead {
                    best = Some(next);
                }
            }
            ControlFlow::<()>::Continue(())
        });
        best
    }

    /// Whether the tab at `index` is the active one.
    const fn activity_at(index: usize, active_index: usize) -> TabActivity {
        if index == active_index {
            TabActivity::Active
        } else {
            TabActivity::Background
        }
    }
}

/// Where the chrome bars and the terminal band they frame sit on screen.
///
/// Every layout-only config change (tab bar Top/Bottom, hide menu bar, show
/// the tab bar for a single tab) moves or adds a bar without changing the tab
/// set, a pane id, the window size or any pane's content, so no other signal
/// sees it. Sampling what was actually laid out -- rather than the config
/// values that cause it -- also catches a bar whose height changes for any
/// other reason.
///
/// **Classification: GLOBAL.** A moved bar shifts the central panel and with
/// it every pane, so no smaller complete extent exists; it belongs to the
/// grouped chrome geometry category (`size_changed`, `ppp_changed`) rather
/// than being bounded.
///
/// The pane rects are sampled too, because a pane divider moved by a keyboard
/// resize changes neither the pane set, the zoom, the bars nor (when the cell
/// grid is unchanged) any pane's content: only the divider pixels move.
/// **Classification: BOUNDABLE-WITH-WORK.** The old and new divider extents
/// follow from two consecutive samples, but chrome damage has no bounded form
/// (it is `Changed` or `Unchanged`), so the change is reported through the
/// same `pane_layout_changed` row and presented in full.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChromeLayoutSample {
    /// The menu-bar and tab-bar rects, in the order they were laid out
    /// (empty when neither was drawn).
    head_rects: Vec<egui::Rect>,
    /// The rect left for the terminal band after the bars were reserved, or
    /// `None` before the first frame.
    central_rect: Option<egui::Rect>,
    /// Each laid-out pane's rect, in layout order.
    pane_rects: Vec<egui::Rect>,
}

impl ChromeLayoutSample {
    /// Sample this frame's layout into a new sample. `head_rects` is `None`
    /// only before the first frame has published any, which samples as no
    /// bars. `update()` refills a recycled sample instead; this is the plain
    /// form.
    #[cfg(test)]
    #[must_use]
    pub fn of(
        head_rects: Option<&[egui::Rect]>,
        central_rect: egui::Rect,
        pane_layout: &[(PaneId, egui::Rect)],
    ) -> Self {
        let mut sample = Self::default();
        sample.refill(head_rects, central_rect, pane_layout);
        sample
    }

    /// Overwrite this sample with this frame's layout, reusing its buffers.
    /// The result equals a freshly built sample of the same layout.
    pub fn refill(
        &mut self,
        head_rects: Option<&[egui::Rect]>,
        central_rect: egui::Rect,
        pane_layout: &[(PaneId, egui::Rect)],
    ) {
        self.head_rects.clear();
        self.head_rects.extend_from_slice(head_rects.unwrap_or(&[]));
        self.central_rect = Some(central_rect);
        self.pane_rects.clear();
        self.pane_rects
            .extend(pane_layout.iter().map(|(_, rect)| *rect));
    }

    /// Each pane's rect as the sample recorded it, in layout order.
    #[must_use]
    pub(super) fn pane_rects(&self) -> &[egui::Rect] {
        &self.pane_rects
    }

    /// Whether this sample equals a fresh sample of the given layout, decided
    /// without building one. Every field [`Self::refill`] writes is compared.
    #[must_use]
    pub fn still_lays_out(
        &self,
        head_rects: Option<&[egui::Rect]>,
        central_rect: egui::Rect,
        pane_layout: &[(PaneId, egui::Rect)],
    ) -> bool {
        self.head_rects.as_slice() == head_rects.unwrap_or(&[])
            && self.central_rect == Some(central_rect)
            && self
                .pane_rects
                .iter()
                .eq(pane_layout.iter().map(|(_, rect)| rect))
    }
}

/// A popup drawn over the window, identified so that two frames' sets can be
/// compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPopup {
    /// A menu-bar dropdown is expanded.
    MenuDropdown,
    /// A popup opened from the tab bar is expanded: the right-click menu of a
    /// tab, or the overflow menu.
    ///
    /// A chrome overlay like [`Self::MenuDropdown`]: it hangs below a top bar,
    /// or above a bottom one, over the terminal band with no recorded extent,
    /// so it reuses the existing paths. While it is open `any_overlay_open`
    /// forces a `Full` present, and a change in this set (opening, closing)
    /// registers as `popup_presence_changed`, which presents the frame that
    /// erases it.
    TabBarMenu,
    /// The pointer is over a tab-bar widget that carries a tooltip, so a
    /// tooltip may be on screen.
    ///
    /// Like the pane URL tooltip, a tab-bar tooltip is an `Order::Tooltip`
    /// overlay that paints below a top bar (above a bottom one), over the
    /// terminal band, with no recorded extent: **BOUNDABLE-WITH-WORK**, since
    /// its rect is not recorded, and it is forced `Full` instead. While the
    /// pointer is over the widget the level forces `foreground_overlay_open`;
    /// this entry makes the frame on which the hover ends a
    /// `popup_presence_changed` frame, so the tooltip is erased.
    TabBarTooltip,
    /// A tab is being dragged along the tab bar.
    ///
    /// While it holds, `any_overlay_open` forces a `Full` present: the floating
    /// tab, the slide of its neighbours and the gap it leaves all move under a
    /// pointer that may be anywhere on screen. A change in this set (the drag
    /// starting, or ending by a drop, a cancel or a release outside the
    /// window) registers as `popup_presence_changed`, which presents the frame
    /// that settles the tabs into their places.
    TabBarDrag,
    /// The inline tab rename editor replaces a tab label.
    TabRenameEditor,
    /// The right-click context menu of this pane.
    ContextMenu(PaneId),
    /// The command-history palette of this pane.
    CommandHistory(PaneId),
    /// Hints mode in this pane. Its labels and footer are painted by the egui
    /// painter and their rectangles are not recorded, so the frame that closes
    /// it is presented in full.
    Hints(PaneId),
}

impl OpenPopup {
    /// The popups that are open in the pane `id` with the state `view`.
    pub fn of_pane(id: PaneId, view: &ViewState) -> impl Iterator<Item = Self> {
        [
            view.context_menu_pos.map(|_| Self::ContextMenu(id)),
            view.command_history
                .is_open
                .then_some(Self::CommandHistory(id)),
            view.hints.is_open().then_some(Self::Hints(id)),
        ]
        .into_iter()
        .flatten()
    }
}

/// Whether a menu-bar dropdown was expanded when the menu bar was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuDropdown {
    /// A dropdown is expanded.
    Open,
    /// No dropdown is expanded, or the menu bar is hidden.
    #[default]
    Closed,
}

/// Whether a popup opened from the tab bar was expanded when the tab bar was
/// drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBarPopup {
    /// A popup the tab bar opened is expanded.
    Open,
    /// No popup from the tab bar is expanded, or the tab bar is hidden.
    #[default]
    Closed,
}

/// Whether the pointer was over a tab-bar widget that carries a tooltip when
/// the tab bar was drawn.
///
/// egui shows a tooltip once the pointer has rested on the widget for a
/// moment, a time at which no other signal has changed, so the hover itself is
/// the state to act on: while it holds a tooltip may be on screen.
///
/// **Classification: BOUNDABLE-WITH-WORK.** The tooltip's rect is not
/// recorded, so it is treated like the pane URL tooltip: global, forcing a
/// `Full` present while it may show (through `foreground_overlay_open`) and on
/// the frame it stops (through [`PopupPresence`]). It is not a modal overlay:
/// a tooltip takes no input, so it does not join `ui_overlay_open` and the
/// terminal under it stays interactive.
///
/// `MayShow` holds for the whole hover, not only while a tooltip is on
/// screen: the bar cannot tell when egui's delay has passed. A pointer resting
/// on a tab label or the overflow button therefore forces a `Full` present on
/// every frame the bar is drawn. That cost is accepted under
/// BOUNDABLE-WITH-WORK, as it is for the pane URL tooltip, until the
/// tooltip's rect is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBarTooltip {
    /// The pointer is over a widget with a tooltip.
    MayShow,
    /// It is not, or the tab bar is hidden.
    #[default]
    Idle,
}

/// Whether the tab bar drew a tab being dragged along it.
///
/// `Dragging` is reported on every frame that drew the drag, the frame of the
/// drop included (it still draws the floating tab); the frame after the drop,
/// which draws the tabs in their slots, reports `Idle`. A frame that cancelled
/// the drag before drawing drew the tabs in place and reports `Idle`.
///
/// **Classification: BOUNDABLE-WITH-WORK.** The dragged tab, the neighbours
/// that slide and the gap all stay inside the tab strip, so a present bounded
/// to the strip would do. That bound is not recorded, and the pointer may
/// leave the bar while the drag goes on (so the pointer-over-chrome signal
/// does not cover it), so until it is recorded the drag is forced `Full`. Every
/// frame of it presents in full (through `ui_overlay_open`, which also keeps
/// the terminal from reading the pointer release and the Escape that cancels
/// the drag), and the frame after it ends presents too (through
/// [`PopupPresence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBarDragState {
    /// A tab is being dragged.
    Dragging,
    /// No tab is being dragged, or the tab bar is hidden.
    #[default]
    Idle,
}

impl From<TabBarDragState> for TabBarPointer {
    /// Whether the tab bar owns the pointer on a frame that drew `drag`.
    ///
    /// `Dragging` is reported on every frame the bar owns the pointer: a live
    /// drag, and a cancelled drag whose press is still held. That is exactly
    /// when a pane under the pointer must not take focus from it.
    fn from(drag: TabBarDragState) -> Self {
        match drag {
            TabBarDragState::Dragging => Self::Owned,
            TabBarDragState::Idle => Self::Free,
        }
    }
}

impl TabBarTooltip {
    /// `MayShow` when either may show one.
    #[must_use]
    pub const fn either(self, other: Self) -> Self {
        match (self, other) {
            (Self::Idle, Self::Idle) => Self::Idle,
            _ => Self::MayShow,
        }
    }
}

impl TabBarPopup {
    /// `Open` when either is open: the bar has one state however many popups
    /// it can open.
    #[must_use]
    pub const fn either(self, other: Self) -> Self {
        match (self, other) {
            (Self::Closed, Self::Closed) => Self::Closed,
            _ => Self::Open,
        }
    }
}

/// The popups drawn over the window this frame.
///
/// Sampled once the frame's widgets have run, so it reflects what the frame
/// drew, and diffed against the previous frame's sample: a popup that closes
/// during its own draw pass is gone from the level signals by the time they are
/// read, but it is present in last frame's set, and its pixels are still on
/// screen until a frame presents. This mirrors [`DismissiblePresence`] for the
/// popups that are not dialogs.
///
/// **Classification: GLOBAL.** These popups paint above the terminal band with
/// no recorded extent (a dropdown or the context menu can extend past any pane),
/// which is the reason `foreground_overlay_open` is global too.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PopupPresence {
    /// Every open popup, in a fixed order: the dropdown, the tab bar's popup,
    /// the tab bar's tooltip, the tab drag, the rename editor, then the
    /// per-pane popups in pane layout order.
    open: Vec<OpenPopup>,
}

impl PopupPresence {
    /// The popups open this frame, as a new set. `pane_popups` are the
    /// per-pane popups in layout order. `update()` refills a recycled set
    /// instead; this is the plain form.
    #[cfg(test)]
    #[must_use]
    pub fn sample(
        menu_dropdown: MenuDropdown,
        tab_bar_popup: TabBarPopup,
        tab_bar_tooltip: TabBarTooltip,
        tab_bar_drag: TabBarDragState,
        tab_rename_editor: Option<TabId>,
        pane_popups: &[OpenPopup],
    ) -> Self {
        // A default set does not allocate: the common frame has no popup open.
        let mut sample = Self::default();
        sample.refill(
            menu_dropdown,
            tab_bar_popup,
            tab_bar_tooltip,
            tab_bar_drag,
            tab_rename_editor,
            pane_popups,
        );
        sample
    }

    /// Overwrite this set with the popups open this frame, reusing its buffer.
    /// The result equals a freshly built set of the same popups.
    pub fn refill(
        &mut self,
        menu_dropdown: MenuDropdown,
        tab_bar_popup: TabBarPopup,
        tab_bar_tooltip: TabBarTooltip,
        tab_bar_drag: TabBarDragState,
        tab_rename_editor: Option<TabId>,
        pane_popups: &[OpenPopup],
    ) {
        self.open.clear();
        if menu_dropdown == MenuDropdown::Open {
            self.open.push(OpenPopup::MenuDropdown);
        }
        if tab_bar_popup == TabBarPopup::Open {
            self.open.push(OpenPopup::TabBarMenu);
        }
        if tab_bar_tooltip == TabBarTooltip::MayShow {
            self.open.push(OpenPopup::TabBarTooltip);
        }
        if tab_bar_drag == TabBarDragState::Dragging {
            self.open.push(OpenPopup::TabBarDrag);
        }
        if tab_rename_editor.is_some() {
            self.open.push(OpenPopup::TabRenameEditor);
        }
        self.open.extend_from_slice(pane_popups);
    }

    /// Whether this set equals a fresh set of the given popups, decided
    /// without building one: the same popups in the same fixed order
    /// [`Self::refill`] writes them.
    #[must_use]
    // Inlined into the frame's chrome staging, where it runs on every drawn
    // frame; left to the compiler it was sometimes called out of line,
    // costing a steady frame about 40 instructions (measured with callgrind on
    // `damage_decision/stage_chrome_steady_frame`).
    #[inline]
    pub fn still_open(
        &self,
        menu_dropdown: MenuDropdown,
        tab_bar_popup: TabBarPopup,
        tab_bar_tooltip: TabBarTooltip,
        tab_bar_drag: TabBarDragState,
        tab_rename_editor: Option<TabId>,
        pane_popups: &[OpenPopup],
    ) -> bool {
        let dropdown = (menu_dropdown == MenuDropdown::Open).then_some(OpenPopup::MenuDropdown);
        let tab_bar_menu = (tab_bar_popup == TabBarPopup::Open).then_some(OpenPopup::TabBarMenu);
        let tab_bar_tip =
            (tab_bar_tooltip == TabBarTooltip::MayShow).then_some(OpenPopup::TabBarTooltip);
        let tab_bar_dragged =
            (tab_bar_drag == TabBarDragState::Dragging).then_some(OpenPopup::TabBarDrag);
        let rename_editor = tab_rename_editor.map(|_| OpenPopup::TabRenameEditor);
        self.open.iter().copied().eq(dropdown
            .into_iter()
            .chain(tab_bar_menu)
            .chain(tab_bar_tip)
            .chain(tab_bar_dragged)
            .chain(rename_editor)
            .chain(pane_popups.iter().copied()))
    }
}

/// Whether the menu bar drew its recording dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecordingDot {
    /// The menu bar is drawn and a recording is in progress.
    Shown,
    /// No dot is drawn.
    #[default]
    Hidden,
}

/// Whether any rendered pane painted a bell flash this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BellFlash {
    /// At least one rendered pane still has its bell flash set.
    Active,
    /// No rendered pane has a bell flash.
    #[default]
    Idle,
}

/// Per-tab/pane snapshot used to detect the "tab set changed" / "tab
/// title changed" / "pane layout changed" / "broadcast state changed" /
/// "popup presence changed" / "bell flash cleared" / "recording dot changed"
/// rows between frames. Captured once per frame from data the app already has;
/// comparing two snapshots (via [`diff_tab_snapshots`]) yields the independent
/// booleans those rows need.
///
/// The tab bar's own state is the [`TabBarSample`] taken when the bar was
/// drawn; the pane-layout fields are read when the signals are staged, after
/// the terminal band was laid out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChromeTabSnapshot {
    /// What the tab bar showed this frame.
    pub tab_bar: TabBarSample,
    /// Leaf pane ids actually laid out this frame, in layout order — the
    /// same set/order `pane_layout` produces. Captures split/close.
    pub pane_ids: Vec<PaneId>,
    /// The active tab's zoomed pane, if any — captures zoom enter/exit.
    pub zoomed_pane: Option<PaneId>,
    /// Where the bars, the terminal band and the panes were laid out this
    /// frame.
    pub layout: ChromeLayoutSample,
    /// The active tab's broadcast-input flag.
    pub broadcast_input: bool,
    /// The popups drawn this frame.
    pub popups: PopupPresence,
    /// Whether any rendered pane still had a bell flash this frame.
    pub bell_flash: BellFlash,
    /// Whether the menu bar drew its recording dot this frame.
    pub recording_dot: RecordingDot,
}

/// How a frame began its [`ChromeTabSnapshot`]: whether the tab bar needed
/// sampling at all.
///
/// A frame whose tab bar still shows exactly what the previous snapshot's
/// [`TabBarSample`] recorded would sample an equal one, so it samples nothing.
/// Which of the two it was is decided from the live tabs by
/// [`crate::gui::window::PerWindowState::begin_chrome_snapshot`], at the
/// moment the bar is drawn, the same moment the sample was always taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeSnapshotStart {
    /// The tab bar shows what the previous snapshot's [`TabBarSample`]
    /// recorded; that sample is the frame's tab-bar sample.
    TabBarUnchanged,
    /// The tab bar differs from (or there was no) previous sample: the window's
    /// spare snapshot holds a fresh tab-bar sample, taken in place, and every
    /// other field of it is stale.
    TabBarSampledIntoSpare,
}

/// Result of comparing two [`ChromeTabSnapshot`]s: one boolean per row
/// this snapshot covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
// Independent table rows, each an unrelated per-frame observation
// (not a state machine) -- same rationale as `ChromeSignals`/`DismissiblePresence`.
#[allow(clippy::struct_excessive_bools)]
pub struct ChromeTabSnapshotDiff {
    pub tab_set_changed: bool,
    pub tab_title_changed: bool,
    pub pane_layout_changed: bool,
    pub broadcast_state_changed: bool,
    pub popup_presence_changed: bool,
    pub bell_flash_cleared: bool,
    pub recording_dot_changed: bool,
}

/// Pure diff of two [`ChromeTabSnapshot`]s into the booleans it covers. See
/// [`ChromeTabSnapshotDiff`] for the field-to-row mapping.
///
/// A bell flash counts only when it *clears*: the frames while it is set are
/// forced by `ChromeSignals::bell_active`, and a flash starting is covered by
/// that same level.
pub fn diff_tab_snapshots(
    prev: &ChromeTabSnapshot,
    current: &ChromeTabSnapshot,
) -> ChromeTabSnapshotDiff {
    ChromeTabSnapshotDiff {
        tab_set_changed: prev.tab_bar.tab_ids != current.tab_bar.tab_ids
            || prev.tab_bar.active_tab_id != current.tab_bar.active_tab_id,
        tab_title_changed: prev.tab_bar.tab_titles != current.tab_bar.tab_titles
            || prev.tab_bar.tab_badges != current.tab_bar.tab_badges
            || prev.tab_bar.menu_bar_lock != current.tab_bar.menu_bar_lock
            || prev.tab_bar.groups != current.tab_bar.groups
            || prev.tab_bar.tab_groups != current.tab_bar.tab_groups,
        pane_layout_changed: prev.pane_ids != current.pane_ids
            || prev.zoomed_pane != current.zoomed_pane
            || prev.layout != current.layout,
        broadcast_state_changed: prev.broadcast_input != current.broadcast_input,
        popup_presence_changed: prev.popups != current.popups,
        bell_flash_cleared: prev.bell_flash == BellFlash::Active
            && current.bell_flash == BellFlash::Idle,
        recording_dot_changed: prev.recording_dot != current.recording_dot,
    }
}

/// Decide this frame's [`freminal_windowing::ChromeDamage`] (app-level
/// signals plus the self-dismissal settle rule). Returns
/// [`freminal_windowing::ChromeDamage::Changed`] if ANY
/// signal fired ([`ChromeSignals::any_fired`]) OR a dismissible element
/// transitioned this frame OR the previous frame flagged a pending settle
/// frame; [`freminal_windowing::ChromeDamage::Unchanged`] only when none of
/// those fired.
///
/// `presence_transitioned` is the OR of both [`dismissible_presence_transitioned`]
/// comparisons the caller is expected to make (intra-frame before/after, and
/// cross-frame after-vs-last-frame) — see that function's doc.
///
/// `settle_frame_pending` is the **other** half of the settle rule: a
/// transition forces BOTH this frame and the NEXT frame `Changed`. The
/// caller carries this by remembering "a transition happened last frame"
/// (e.g. a `chrome_settle_pending: bool` field on its per-window state,
/// simply reassigned to this frame's `presence_transitioned` value at the
/// end of every frame — no separate reset step is needed since the flag is
/// always freshly recomputed, never accumulated) and feeding it in here as
/// `settle_frame_pending` on the *next* frame.
///
/// Pure: no `self`/`egui`/window state, so directly unit-testable.
pub const fn decide_chrome_damage(
    signals: &ChromeSignals,
    presence_transitioned: bool,
    settle_frame_pending: bool,
) -> freminal_windowing::ChromeDamage {
    if signals.any_fired() || presence_transitioned || settle_frame_pending {
        freminal_windowing::ChromeDamage::Changed
    } else {
        freminal_windowing::ChromeDamage::Unchanged
    }
}

/// Is `pos` over any chrome-interactive rect? `head_rects == None`
/// means no FULL frame has captured them yet -> conservative `true`.
#[must_use]
///
/// `toast_rects` is the most
/// recently laid-out toast pill hit-rects, tested the same way as
/// `border_rects` — hovering a toast changes chrome pixels (close-button
/// highlight, hover-pauses-expiry) even though toasts are neither
/// menu/tab-bar chrome nor split-border drag sensors. Kept as an explicit
/// third parameter (rather than pre-merging into `border_rects` at the call
/// site, or duplicating this function's `rect.contains(pos)` scan at each
/// caller) so both consumers share one tested implementation.
///
/// Each rect is grown by `reach`, the distance from a widget at which egui
/// (`style.interaction.interact_radius`) still reports it hovered. A pointer
/// just outside a tab therefore still draws the tab hovered, and counts as
/// over chrome here, so the event that carries it beyond that distance is
/// the one that sees the chrome change.
pub fn point_in_chrome_rects(
    pos: egui::Pos2,
    head_rects: Option<&[egui::Rect]>,
    border_rects: &[egui::Rect],
    toast_rects: &[egui::Rect],
    reach: f32,
) -> bool {
    let Some(head) = head_rects else { return true };
    let near = |r: &egui::Rect| r.expand(reach).contains(pos);
    head.iter().any(near) || border_rects.iter().any(near) || toast_rects.iter().any(near)
}

/// Whether the pointer was over chrome the last time the frame's damage was
/// decided.
///
/// Pointer motion forces a full present while the pointer is over chrome,
/// because the hover fills the plain painter draws change under it. The frame
/// that takes the pointer *off* the chrome changes those same pixels (the
/// hover is cleared), yet the pointer is outside the chrome rects on that
/// frame, so the position alone cannot see it: the previous frame's
/// [`PointerChrome`] is what says the chrome was hovered a frame ago.
///
/// **Classification: BOUNDABLE-NOW** in principle (the cleared hover is one
/// widget's rect), but chrome pixels have no bounded present form, so the
/// leave is presented in full, exactly as the arrival is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PointerChrome {
    /// The pointer is over the terminal, outside the chrome and the reach
    /// from which egui still hovers it.
    #[default]
    Away,
    /// The pointer is over chrome (the menu bar, tab bar, pane borders or a
    /// toast), or within egui's hover reach of it. Before any frame has
    /// published the chrome rects, the pointer is conservatively over chrome
    /// wherever it is.
    Over,
    /// The pointer is not in the window.
    Gone,
    /// The pointer left the window from the chrome on the previous frame.
    /// egui clears the hover of a pointer that has gone one frame late, so
    /// that frame still drew it; this frame presents the chrome again, and a
    /// repaint is requested so it comes without more input. (A pointer that
    /// moves to the terminal clears the hover on the frame it moves.)
    Settling,
}

impl PointerChrome {
    /// Where the pointer at `pos` is, given whether a position is over the
    /// chrome. A pointer that has left the window (`None`) is [`Self::Gone`].
    #[must_use]
    pub fn of(pos: Option<egui::Pos2>, over_chrome: impl FnOnce(egui::Pos2) -> bool) -> Self {
        match pos {
            None => Self::Gone,
            Some(pos) if over_chrome(pos) => Self::Over,
            Some(_) => Self::Away,
        }
    }

    /// Whether going from `self` (the previous frame) to `now`, an
    /// observation from [`Self::of`], takes the pointer off the chrome (which
    /// clears a hover drawn on the previous frame) or follows a frame that
    /// may have drawn the hover still.
    #[must_use]
    pub const fn is_left_by(self, now: Self) -> bool {
        matches!(
            (self, now),
            (Self::Over, Self::Away | Self::Gone) | (Self::Settling, _)
        )
    }

    /// What to remember after a frame that observed `now`.
    #[must_use]
    pub const fn after(self, now: Self) -> Self {
        match (self, now) {
            (Self::Over, Self::Gone) => Self::Settling,
            (_, now) => now,
        }
    }
}

/// Per-pane inputs to the OR-accumulated `foreground_overlay_open` scan in
/// `app_impl.rs::stage_frame_damage`. Extracted as a pure,
/// named-input decision -- rather than re-implementing `stage_frame_damage`'s
/// boolean logic inline in a test -- because that scan needs a full
/// `PerWindowState`/pane-tree to exercise directly.
///
/// `search_overlay_safety` is a named enum, not a bool, per
/// `freminal-state-representation`: a *bounded* search overlay is the named
/// exception that no longer forces this signal -- its geometry already
/// joins `FrameDamage` directly (`PaneDamageInput::search_overlay_rects`,
/// `build_bounded_damage`'s `EmptyBoundedDamage` handling in `widget.rs`) --
/// while a `TooltipMayEscape` frame still does, alongside every other
/// per-pane overlay here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneForegroundOverlayInputs {
    /// `pane.view_state.context_menu_pos.is_some()`.
    pub context_menu_open: bool,
    /// `pane.view_state.command_history.is_open`.
    pub command_history_open: bool,
    /// Whether `pane.view_state.hints` is open.
    pub hints: OverlayState,
    /// `pane.render_cache.hover_tooltip_active()` -- the `Order::Tooltip`
    /// URL-hover tooltip.
    pub hover_tooltip_active: bool,
    /// `pane.render_cache.search_overlay_safety()`.
    pub search_overlay_safety: crate::gui::search::SearchOverlaySafety,
}

/// Whether one pane's per-frame state alone must set
/// `foreground_overlay_open` this frame.
#[must_use]
pub fn pane_forces_foreground_overlay_open(inputs: PaneForegroundOverlayInputs) -> bool {
    inputs.context_menu_open
        || inputs.command_history_open
        || inputs.hints == OverlayState::Open
        || inputs.hover_tooltip_active
        || inputs.search_overlay_safety == crate::gui::search::SearchOverlaySafety::TooltipMayEscape
}

#[cfg(test)]
mod tests {
    use crate::gui::consent::ConsentPromptId;

    use super::{
        BellFlash, ChromeLayoutSample, ChromeSignals, ChromeTabSnapshot, ChromeTabSnapshotDiff,
        DismissiblePresence, MenuDropdown, OpenPopup, PaneForegroundOverlayInputs,
        PasswordIndicator, PopupPresence, ProgramStatusBadge, RecordingDot, TabBadges,
        TabBarDragState, TabBarPointer, TabBarPopup, TabBarSample, TabBarTooltip, TabBellDot,
        WARMUP_FRAMES, decide_chrome_damage, diff_tab_snapshots, dismissible_presence_transitioned,
        is_chrome_warming_up, pane_forces_foreground_overlay_open, point_in_chrome_rects,
    };
    use crate::gui::panes::{PaneId, PaneIdGenerator};
    use crate::gui::program_status_watch::{refresh_program_status, refresh_tab_program_status};
    use crate::gui::search::SearchOverlaySafety;
    use crate::gui::tabs::TabId;
    use crate::gui::terminal::cursor_appearance::EchoState;
    use crate::gui::window_overlay::{OverlayPresence, OverlayState, WindowOverlay};
    use freminal_windowing::ChromeDamage;

    /// A `PaneId` distinct from [`PaneId::first`], for tests that need two
    /// different pane identities. `PaneId`'s inner field is private outside
    /// its module, so a second id must come from a generator.
    fn second_pane_id() -> PaneId {
        PaneIdGenerator::new(1).next_id()
    }

    fn bell_dots(sample: &TabBarSample) -> Vec<TabBellDot> {
        sample.tab_badges.iter().map(|b| b.bell_dot).collect()
    }

    fn locks(sample: &TabBarSample) -> Vec<EchoState> {
        sample.tab_badges.iter().map(|b| b.lock).collect()
    }

    fn badges(bell_dot: TabBellDot, lock: EchoState) -> TabBadges {
        TabBadges {
            bell_dot,
            lock,
            program_status: None,
        }
    }

    #[test]
    fn no_signals_no_transition_no_pending_is_unchanged() {
        let signals = ChromeSignals::default();
        assert_eq!(
            decide_chrome_damage(&signals, false, false),
            ChromeDamage::Unchanged
        );
    }

    /// Table test: every individual `ChromeSignals` field, set alone (all
    /// others false), forces `Changed`. Exercises every row this module
    /// covers.
    #[test]
    fn each_signal_field_alone_forces_changed() {
        type Setter = fn(&mut ChromeSignals);
        let setters: [(&str, Setter); 18] = [
            ("any_overlay_open", |s| s.any_overlay_open = true),
            ("style_changed", |s| s.style_changed = true),
            ("active_pane_changed", |s| s.active_pane_changed = true),
            ("tab_set_changed", |s| s.tab_set_changed = true),
            ("tab_title_changed", |s| s.tab_title_changed = true),
            ("pane_layout_changed", |s| s.pane_layout_changed = true),
            ("broadcast_state_changed", |s| {
                s.broadcast_state_changed = true;
            }),
            ("shader_active", |s| s.shader_active = true),
            ("bell_active", |s| s.bell_active = true),
            ("toast_active", |s| s.toast_active = true),
            ("size_changed", |s| s.size_changed = true),
            ("ppp_changed", |s| s.ppp_changed = true),
            ("focus_changed", |s| s.focus_changed = true),
            ("warming_up", |s| s.warming_up = true),
            ("foreground_overlay_open", |s| {
                s.foreground_overlay_open = true;
            }),
            ("popup_presence_changed", |s| {
                s.popup_presence_changed = true;
            }),
            ("bell_flash_cleared", |s| s.bell_flash_cleared = true),
            ("recording_dot_changed", |s| {
                s.recording_dot_changed = true;
            }),
        ];

        for (name, set) in setters {
            let mut signals = ChromeSignals::default();
            set(&mut signals);
            assert_eq!(
                decide_chrome_damage(&signals, false, false),
                ChromeDamage::Changed,
                "expected field `{name}` alone to force Changed"
            );
        }
    }

    /// Regression test: an open per-pane
    /// `Order::Foreground` overlay (context menu, in-terminal search bar, or
    /// command-history palette) must alone force `Changed`, so a REPLAY
    /// frame never discards its freshly-built shapes in favor of the stale
    /// cached tail chrome from before the overlay opened. The table test
    /// above also covers this row; this test documents the fix intent
    /// explicitly since it is a targeted regression fix rather than a
    /// generic table entry.
    #[test]
    fn foreground_overlay_open_alone_forces_changed() {
        let signals = ChromeSignals {
            foreground_overlay_open: true,
            ..ChromeSignals::default()
        };
        assert_eq!(
            decide_chrome_damage(&signals, false, false),
            ChromeDamage::Changed,
            "an open context-menu/tooltip-escaping-search/command-history overlay must force Changed"
        );
    }

    // ── pane_forces_foreground_overlay_open ──────────────

    /// The default input (nothing open, bounded search) must NOT force the
    /// signal -- the base case every other test below deviates from by
    /// exactly one field.
    fn no_overlay_inputs() -> PaneForegroundOverlayInputs {
        PaneForegroundOverlayInputs {
            context_menu_open: false,
            command_history_open: false,
            hints: OverlayState::Closed,
            hover_tooltip_active: false,
            search_overlay_safety: SearchOverlaySafety::Bounded,
        }
    }

    #[test]
    fn nothing_open_and_bounded_search_does_not_force_open() {
        assert!(!pane_forces_foreground_overlay_open(no_overlay_inputs()));
    }

    #[test]
    fn hints_mode_alone_forces_open() {
        let inputs = PaneForegroundOverlayInputs {
            hints: OverlayState::Open,
            ..no_overlay_inputs()
        };
        assert!(pane_forces_foreground_overlay_open(inputs));
    }

    /// The headline property: a *bounded* search
    /// overlay, alone, must NOT force `foreground_overlay_open` -- its
    /// geometry already joined `FrameDamage` directly, so escalating the
    /// whole window `Changed` for it would erase that bounded damage's
    /// benefit for no reason.
    #[test]
    fn bounded_search_alone_does_not_force_open() {
        let inputs = PaneForegroundOverlayInputs {
            search_overlay_safety: SearchOverlaySafety::Bounded,
            ..no_overlay_inputs()
        };
        assert!(!pane_forces_foreground_overlay_open(inputs));
    }

    /// The other half of the same property: a search frame where a
    /// tooltip-bearing control (Prev/Next/Close/case-sensitivity) is
    /// hovered DOES force the signal, because its chrome may paint outside
    /// the bounded popup rect.
    #[test]
    fn tooltip_escaping_search_alone_forces_open() {
        let inputs = PaneForegroundOverlayInputs {
            search_overlay_safety: SearchOverlaySafety::TooltipMayEscape,
            ..no_overlay_inputs()
        };
        assert!(pane_forces_foreground_overlay_open(inputs));
    }

    #[test]
    fn context_menu_alone_forces_open() {
        let inputs = PaneForegroundOverlayInputs {
            context_menu_open: true,
            ..no_overlay_inputs()
        };
        assert!(pane_forces_foreground_overlay_open(inputs));
    }

    #[test]
    fn command_history_alone_forces_open() {
        let inputs = PaneForegroundOverlayInputs {
            command_history_open: true,
            ..no_overlay_inputs()
        };
        assert!(pane_forces_foreground_overlay_open(inputs));
    }

    #[test]
    fn hover_tooltip_alone_forces_open() {
        let inputs = PaneForegroundOverlayInputs {
            hover_tooltip_active: true,
            ..no_overlay_inputs()
        };
        assert!(pane_forces_foreground_overlay_open(inputs));
    }

    /// Ties `pane_forces_foreground_overlay_open` back to the full chain a
    /// bounded-search frame actually goes through: with the pane input
    /// false, `ChromeSignals::foreground_overlay_open` is false, so
    /// `decide_chrome_damage` reports `Unchanged`, and
    /// `compose_with_chrome_damage` (`frame_damage.rs`) therefore leaves a
    /// `Partial` present untouched -- a bounded search popup/highlight no
    /// longer gets erased by chrome composition.
    #[test]
    fn bounded_search_leaves_chrome_unchanged() {
        let signals = ChromeSignals {
            foreground_overlay_open: pane_forces_foreground_overlay_open(no_overlay_inputs()),
            ..ChromeSignals::default()
        };
        assert_eq!(
            decide_chrome_damage(&signals, false, false),
            ChromeDamage::Unchanged,
            "a bounded search frame with nothing else open must leave chrome Unchanged"
        );
    }

    #[test]
    fn presence_transitioned_forces_changed_with_no_other_signals() {
        let signals = ChromeSignals::default();
        assert_eq!(
            decide_chrome_damage(&signals, true, false),
            ChromeDamage::Changed
        );
    }

    #[test]
    fn settle_frame_pending_forces_changed_with_no_other_signals() {
        // This is the "+ next frame" half of the settle rule: even
        // with nothing else happening this frame, a pending settle from a
        // transition on the PREVIOUS frame still forces Changed.
        let signals = ChromeSignals::default();
        assert_eq!(
            decide_chrome_damage(&signals, false, true),
            ChromeDamage::Changed
        );
    }

    #[test]
    fn dismissible_presence_equal_is_not_transitioned() {
        let a = DismissiblePresence::default();
        let b = DismissiblePresence::default();
        assert!(!dismissible_presence_transitioned(a, b));
    }

    /// Table test: each individual `DismissiblePresence` field, differing
    /// alone between `prev` and `current`, is detected as a transition.
    #[test]
    fn each_dismissible_field_differing_alone_is_transitioned() {
        let base = DismissiblePresence::default();
        let only_open = |opened: WindowOverlay| DismissiblePresence {
            overlays: OverlayPresence::sample(|overlay| {
                if overlay == opened {
                    OverlayState::Open
                } else {
                    OverlayState::Closed
                }
            }),
            ..base
        };

        let variants: Vec<(&str, DismissiblePresence)> = vec![
            ("about", only_open(WindowOverlay::About)),
            ("welcome", only_open(WindowOverlay::Welcome)),
            (
                "consent_prompt",
                DismissiblePresence {
                    consent_prompt: Some(ConsentPromptId::for_test(0)),
                    ..base
                },
            ),
            ("layout_picker", only_open(WindowOverlay::LayoutPicker)),
            ("preset_picker", only_open(WindowOverlay::PresetPicker)),
            ("command_palette", only_open(WindowOverlay::CommandPalette)),
            (
                "save_layout_prompt",
                only_open(WindowOverlay::SaveLayoutPrompt),
            ),
            (
                "any_toast",
                DismissiblePresence {
                    any_toast: true,
                    ..base
                },
            ),
        ];

        for (name, changed) in variants {
            assert!(
                dismissible_presence_transitioned(base, changed),
                "expected field `{name}` differing alone to be a transition"
            );
        }
    }

    /// A prompt replaced by its successor between two samples is a
    /// transition (different ids); the same prompt staying up is not.
    #[test]
    fn consent_prompt_presence_transitions_on_a_different_id_only() {
        let with = |id: u64| DismissiblePresence {
            consent_prompt: Some(ConsentPromptId::for_test(id)),
            ..DismissiblePresence::default()
        };
        assert!(dismissible_presence_transitioned(with(1), with(2)));
        assert!(!dismissible_presence_transitioned(with(1), with(1)));
    }

    /// Models the app-side state machine described in
    /// `decide_chrome_damage`'s doc: `chrome_settle_pending` is simply
    /// reassigned to this frame's `presence_transitioned` at the end of
    /// every frame (no separate "reset" call). Verifies the full sequence:
    /// a transition on frame N forces N AND N+1 `Changed`, then N+2 (with
    /// nothing else happening) is `Unchanged`.
    #[test]
    fn settle_sequence_forces_two_full_frames_after_a_transition() {
        let no_signals = ChromeSignals::default();
        let mut settle_pending = false;

        // Frame N: a presence transition happens (e.g. a dialog closes).
        let transitioned_n = true;
        let decision_n = decide_chrome_damage(&no_signals, transitioned_n, settle_pending);
        assert_eq!(decision_n, ChromeDamage::Changed, "frame N must be Changed");
        // App-side: carry this frame's transition into the next frame's
        // pending flag.
        settle_pending = transitioned_n;

        // Frame N+1: no new transition, but the settle-pending flag from N
        // alone must force Changed.
        let transitioned_n1 = false;
        let decision_n1 = decide_chrome_damage(&no_signals, transitioned_n1, settle_pending);
        assert_eq!(
            decision_n1,
            ChromeDamage::Changed,
            "frame N+1 must be Changed (settle frame)"
        );
        settle_pending = transitioned_n1;

        // Frame N+2: nothing happening at all -> Unchanged.
        let transitioned_n2 = false;
        let decision_n2 = decide_chrome_damage(&no_signals, transitioned_n2, settle_pending);
        assert_eq!(
            decision_n2,
            ChromeDamage::Unchanged,
            "frame N+2 must be Unchanged once the settle frame has passed"
        );
    }

    /// **Mandatory finding-1 test.** Reproduces the exact toast hazard:
    /// a toast is present when its `.show(ctx)`
    /// begins on frame N, expires and `retain`-removes itself DURING that
    /// same call, and — because the stack is now empty — the toast stack
    /// requests no further repaint. The PREVIOUS frame's post-`.show()`
    /// state was *already* toast-absent (nothing distinguishes frame N-1's
    /// end state from frame N's end state), so a naive comparison against
    /// only last frame's post-mutation state sees NO delta and would wrongly
    /// permit a REPLAY that keeps painting the (now-ghost) toast forever.
    ///
    /// This test asserts that the naive cross-frame comparison indeed misses
    /// it (documenting the exact bug the within-frame comparison prevents) and
    /// that the mandatory before/after-WITHIN-FRAME comparison catches it —
    /// i.e. if the before/after-within-frame diff were removed and only the
    /// cross-frame diff were fed into `decide_chrome_damage`, frame N would
    /// wrongly compute `Unchanged` instead of `Changed`.
    #[test]
    fn finding_1_toast_self_dismissal_ghost_is_caught_by_before_after_diff() {
        // Frame N: the toast is present right before its `.show(ctx)` call.
        let before = DismissiblePresence {
            any_toast: true,
            ..DismissiblePresence::default()
        };
        // ...but it expired and removed itself DURING that same `.show()`
        // call (toast.rs: draws, `retain`-removes the expired entry, then
        // only `request_repaint_after`s if the stack is still non-empty).
        let after = DismissiblePresence {
            any_toast: false,
            ..DismissiblePresence::default()
        };
        // Last frame's post-`.show()` state was ALSO toast-absent (the toast
        // was created and fully expired within frame N itself, or simply
        // frame N-1 ended with no toast visible either way).
        let prev_frame_after = DismissiblePresence {
            any_toast: false,
            ..DismissiblePresence::default()
        };

        // The BUG the within-frame comparison prevents: the naive cross-frame
        // comparison (this frame's `after` vs last frame's `after`) sees NO
        // change.
        let naive_cross_frame_transitioned =
            dismissible_presence_transitioned(prev_frame_after, after);
        assert!(
            !naive_cross_frame_transitioned,
            "naive cross-frame comparison must (wrongly) show no change here -- \
             this is exactly the ghost hazard the before/after-within-frame diff exists to catch"
        );

        // The MANDATORY before/after-within-frame diff DOES catch it.
        let intra_frame_transitioned = dismissible_presence_transitioned(before, after);
        assert!(
            intra_frame_transitioned,
            "before/after-within-frame diff must detect the toast's self-dismissal"
        );

        // Feeding the correct (intra-frame) result into the decision forces
        // THIS frame Changed. If the before/after-within-frame diff were
        // dropped and only `naive_cross_frame_transitioned` were used here,
        // this would (wrongly) compute Unchanged -- proving the intra-frame
        // diff is load-bearing, not redundant.
        let signals = ChromeSignals::default();
        let decision_n = decide_chrome_damage(&signals, intra_frame_transitioned, false);
        assert_eq!(
            decision_n,
            ChromeDamage::Changed,
            "frame N (the toast's self-dismissal frame) must be Changed"
        );

        // ...and the settle rule forces the NEXT frame Changed too,
        // even though nothing else changed and the naive cross-frame check
        // would (again) see no difference on that frame either.
        let settle_pending_next = intra_frame_transitioned;
        let decision_n_plus_1 = decide_chrome_damage(&signals, false, settle_pending_next);
        assert_eq!(
            decision_n_plus_1,
            ChromeDamage::Changed,
            "frame N+1 (the settle frame) must also be Changed"
        );
    }

    #[test]
    fn tab_snapshot_diff_all_unchanged_is_all_false() {
        let snap = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first()],
                active_tab_id: Some(TabId::first()),
                tab_titles: vec!["shell".to_owned()],
                tab_badges: vec![TabBadges {
                    bell_dot: TabBellDot::Hidden,
                    lock: EchoState::Normal,
                    program_status: None,
                }],
                groups: Vec::new(),
                tab_groups: Vec::new(),
                ..TabBarSample::default()
            },
            pane_ids: vec![PaneId::first()],
            zoomed_pane: None,
            layout: ChromeLayoutSample::default(),
            broadcast_input: false,
            popups: PopupPresence::default(),
            bell_flash: BellFlash::Idle,
            recording_dot: RecordingDot::Hidden,
        };
        let diff = diff_tab_snapshots(&snap, &snap.clone());
        assert!(!diff.tab_set_changed);
        assert!(!diff.tab_title_changed);
        assert!(!diff.pane_layout_changed);
        assert!(!diff.broadcast_state_changed);
        assert!(!diff.popup_presence_changed);
        assert!(!diff.bell_flash_cleared);
        assert!(!diff.recording_dot_changed);
    }

    #[test]
    fn tab_snapshot_diff_detects_tab_set_change() {
        let prev = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first()],
                active_tab_id: Some(TabId::first()),
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                active_tab_id: Some(TabId::first()),
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.tab_set_changed, "tab id list grew");
        assert!(!diff.tab_title_changed);
        assert!(!diff.pane_layout_changed);
        assert!(!diff.broadcast_state_changed);
    }

    #[test]
    fn tab_snapshot_diff_detects_active_tab_change_with_same_id_list() {
        let prev = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                active_tab_id: Some(TabId::first()),
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                active_tab_id: Some(TabId::offset(1)),
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.tab_set_changed, "active tab id changed");
    }

    #[test]
    fn tab_snapshot_diff_detects_tab_title_change() {
        let prev = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_titles: vec!["old".to_owned()],
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_titles: vec!["new".to_owned()],
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.tab_title_changed);
        assert!(!diff.tab_set_changed);
    }

    #[test]
    fn tab_bar_sample_reads_titles_ids_and_background_bell_dots() {
        use crate::gui::tabs::Tab;
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 2);
        tabs.switch_to(0).expect("tab 0 exists");
        for (index, tab) in tabs.iter_mut().enumerate() {
            if let Some(pane) = Tab::active_pane_mut(tab) {
                pane.title = format!("title-{index}");
                pane.bell_active = true;
            }
        }

        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(
            &tabs,
            TabTitlePolicy::Prefix,
            ": ",
            PasswordIndicator::Enabled,
            &look,
        );

        assert_eq!(sample.tab_ids.len(), 2);
        assert_eq!(sample.active_tab_id, Some(tabs.active_tab().id));
        assert_eq!(sample.tab_titles, ["title-0", "title-1"]);
        assert_eq!(
            bell_dots(&sample),
            [TabBellDot::Hidden, TabBellDot::Shown],
            "only the background tab shows its bell"
        );
    }

    #[test]
    fn tab_bar_sample_reads_each_tabs_lock_only_when_the_indicator_is_enabled() {
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 2);
        let look = refresh_program_status(&mut tabs);
        let policy = TabTitlePolicy::Prefix;
        let set_echo_off = |index: usize, echo_off: bool| {
            let pane = tabs
                .iter()
                .nth(index)
                .and_then(crate::gui::tabs::Tab::active_pane)
                .expect("the tab has an active pane");
            pane.echo_off
                .store(echo_off, std::sync::atomic::Ordering::Relaxed);
        };

        let before = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(locks(&before), [EchoState::Normal, EchoState::Normal]);

        set_echo_off(1, true);
        let after = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(locks(&after), [EchoState::Normal, EchoState::EchoOff]);
        assert_ne!(after, before, "a lock appearing changes the sample");
        assert!(
            !before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look),
            "the recorded sample no longer matches the tab bar"
        );
        assert!(after.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));

        let hidden = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Disabled, &look);
        assert_eq!(
            hidden, before,
            "with the indicator off the lock is never drawn, so it is not sampled"
        );
        assert!(hidden.still_shows(&tabs, policy, ": ", PasswordIndicator::Disabled, &look));
    }

    #[test]
    fn tab_snapshot_diff_reports_a_lock_as_a_label_change() {
        let sample = |locks: Vec<EchoState>| ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                tab_badges: locks
                    .into_iter()
                    .map(|lock| badges(TabBellDot::Hidden, lock))
                    .collect(),
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let prev = sample(vec![EchoState::Normal, EchoState::Normal]);
        let current = sample(vec![EchoState::Normal, EchoState::EchoOff]);
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.tab_title_changed, "the tab gained a lock");
        assert!(!diff.tab_set_changed);
        assert!(!diff_tab_snapshots(&prev, &prev.clone()).tab_title_changed);
    }

    fn program_statuses(sample: &TabBarSample) -> Vec<Option<ProgramStatusBadge>> {
        sample.tab_badges.iter().map(|b| b.program_status).collect()
    }

    #[test]
    fn tab_bar_sample_reads_each_tabs_program_status_including_the_active_tab() {
        use crate::gui::test_support::{publish_program_status, status_entry, window_of};
        use freminal_common::buffer_states::program_status::{Progress, ReportedState};
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 3);
        let pane_of = |index: usize| {
            tabs.iter()
                .nth(index)
                .and_then(crate::gui::tabs::Tab::active_pane)
                .expect("the tab has an active pane")
        };
        publish_program_status(
            pane_of(0),
            vec![status_entry(
                ReportedState::Working {
                    progress: Progress::Percent(40),
                },
                1,
            )],
        );
        publish_program_status(pane_of(1), vec![status_entry(ReportedState::Error, 1)]);

        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(
            &tabs,
            TabTitlePolicy::Prefix,
            ": ",
            PasswordIndicator::Enabled,
            &look,
        );
        assert_eq!(
            program_statuses(&sample),
            [
                Some(ProgramStatusBadge::Working {
                    progress: Progress::Percent(40)
                }),
                Some(ProgramStatusBadge::Error),
                None,
            ],
            "the active tab shows its badge too, unlike the bell"
        );
    }

    /// A tab of two panes, `(first, second)` in tree order, with `second`
    /// active. Each pane publishes the records given for it. The input
    /// receivers are returned so the panes' channels stay open.
    fn two_pane_tab(
        first_records: Vec<freminal_terminal_emulator::snapshot::ProgramStatusEntry>,
        second_records: Vec<freminal_terminal_emulator::snapshot::ProgramStatusEntry>,
    ) -> (
        crate::gui::tabs::Tab,
        PaneId,
        PaneId,
        Vec<crossbeam_channel::Receiver<freminal_terminal_emulator::io::InputEvent>>,
    ) {
        use crate::gui::panes::SplitDirection;
        use crate::gui::test_support::{
            pane_with_input_rx, publish_program_status, tab_with_input_rx,
        };
        use freminal_terminal_emulator::snapshot::TerminalSnapshot;

        let mut ids = PaneIdGenerator::new(0);
        let first_id = ids.next_id();
        let second_id = ids.next_id();
        let (mut tab, first_rx) = tab_with_input_rx(TabId::first(), first_id);
        let (second, second_rx) = pane_with_input_rx(second_id, TerminalSnapshot::empty());
        tab.pane_tree
            .split_with_id(first_id, SplitDirection::Horizontal, second)
            .expect("the first pane exists");
        tab.active_pane = second_id;
        for (id, records) in [(first_id, first_records), (second_id, second_records)] {
            let pane = tab.pane_tree.find(id).expect("the pane is in the tree");
            publish_program_status(pane, records);
        }
        (tab, first_id, second_id, vec![first_rx, second_rx])
    }

    fn blocked_entry(
        updated: u64,
        msg: &str,
    ) -> freminal_terminal_emulator::snapshot::ProgramStatusEntry {
        use crate::gui::test_support::status_entry;
        use freminal_common::buffer_states::program_status::{Progress, ReportedState};
        let mut entry = status_entry(
            ReportedState::Blocked {
                kind: None,
                progress: Progress::Indeterminate,
            },
            updated,
        );
        entry.msg = Some(msg.to_owned());
        entry
    }

    #[test]
    fn a_split_neighbours_blocked_record_badges_the_tab_and_fills_the_tooltip() {
        let (mut tab, _first, _second, _rx) =
            two_pane_tab(vec![blocked_entry(1, "neighbour")], vec![]);
        let look = refresh_tab_program_status(&mut tab);
        assert_eq!(
            TabBarSample::program_status_of(&tab, &look),
            Some(ProgramStatusBadge::Blocked { kind: None })
        );
        assert_eq!(
            TabBarSample::program_status_tooltip(&tab, &look).as_deref(),
            Some("Blocked\nneighbour")
        );
    }

    #[test]
    fn the_active_pane_wins_a_tie_at_equal_urgency() {
        // The first pane in tree order is a neighbour; the active pane is the
        // second, and its record has the smaller `updated`.
        let (mut tab, _first, _second, _rx) = two_pane_tab(
            vec![blocked_entry(9, "neighbour")],
            vec![blocked_entry(1, "active")],
        );
        let look = refresh_tab_program_status(&mut tab);
        assert_eq!(
            TabBarSample::program_status_tooltip(&tab, &look).as_deref(),
            Some("Blocked\nactive")
        );
    }

    #[test]
    fn the_entry_read_comes_from_the_records_that_decided_the_winner() {
        use crate::gui::test_support::publish_program_status;

        let (mut tab, first, second, _rx) = two_pane_tab(
            vec![blocked_entry(1, "neighbour")],
            vec![blocked_entry(1, "active")],
        );
        let look = refresh_tab_program_status(&mut tab);
        let neighbour = tab.pane_tree.find(first).expect("the neighbour exists");
        let winner = tab.pane_tree.find(second).expect("the active pane exists");
        // One reference here, one in the pane's own snapshot and one loaded by
        // the pane's watch.
        let held_here = std::sync::Arc::clone(&neighbour.arc_swap.load().program_status);

        let (badge, msg, neighbour_holders) =
            TabBarSample::with_winning_program_status(&tab, &look, |badge, entry| {
                // The winner publishes after the decision: the entry still
                // describes the records the decision was made from.
                publish_program_status(winner, vec![]);
                (
                    badge,
                    entry.msg.clone(),
                    std::sync::Arc::strong_count(&held_here),
                )
            })
            .expect("a blocked record wins");

        assert_eq!(badge, ProgramStatusBadge::Blocked { kind: None });
        assert_eq!(msg.as_deref(), Some("active"));
        assert_eq!(
            neighbour_holders, 3,
            "the records of a pane that does not lead are not held"
        );
    }

    #[test]
    fn the_badge_alone_agrees_with_the_badge_of_the_held_records_walk() {
        use crate::gui::test_support::status_entry;
        use freminal_common::buffer_states::program_status::ReportedState;

        let mut fixtures = [
            two_pane_tab(vec![blocked_entry(1, "n")], vec![]),
            two_pane_tab(vec![blocked_entry(9, "n")], vec![blocked_entry(1, "a")]),
            two_pane_tab(
                vec![status_entry(ReportedState::Error, 1)],
                vec![blocked_entry(5, "a")],
            ),
            two_pane_tab(vec![status_entry(ReportedState::Done, 3)], vec![]),
            two_pane_tab(vec![], vec![]),
        ];
        for (tab, _first, _second, _rx) in &mut fixtures {
            let look = refresh_tab_program_status(tab);
            assert_eq!(
                TabBarSample::program_status_of(tab, &look),
                TabBarSample::with_winning_program_status(tab, &look, |badge, _| badge)
            );
        }
    }

    #[test]
    fn the_first_pane_in_tree_order_wins_a_tie_between_neighbours() {
        let (mut tab, first, second, _rx) = two_pane_tab(
            vec![blocked_entry(1, "first")],
            vec![blocked_entry(9, "second")],
        );
        // Neither pane is active any more: a pane that is not in the tree is
        // not found, so the active pane contributes nothing.
        tab.active_pane = PaneIdGenerator::new(1000).next_id();
        assert!(tab.pane_tree.find(first).is_some() && tab.pane_tree.find(second).is_some());
        let look = refresh_tab_program_status(&mut tab);
        assert_eq!(
            TabBarSample::program_status_tooltip(&tab, &look).as_deref(),
            Some("Blocked\nfirst")
        );
    }

    #[test]
    fn a_more_urgent_neighbour_beats_a_less_urgent_active_pane() {
        use crate::gui::test_support::status_entry;
        use freminal_common::buffer_states::program_status::ReportedState;
        let (mut tab, _first, _second, _rx) = two_pane_tab(
            vec![status_entry(ReportedState::Error, 1)],
            vec![blocked_entry(5, "active")],
        );
        let look = refresh_tab_program_status(&mut tab);
        assert_eq!(
            TabBarSample::program_status_of(&tab, &look),
            Some(ProgramStatusBadge::Error)
        );
        assert_eq!(
            TabBarSample::program_status_tooltip(&tab, &look).as_deref(),
            Some("Error")
        );
    }

    #[test]
    fn a_neighbours_done_record_shows_until_that_neighbour_is_acknowledged() {
        use crate::gui::test_support::status_entry;
        use freminal_common::buffer_states::program_status::ReportedState;
        let (mut tab, first, second, _rx) =
            two_pane_tab(vec![status_entry(ReportedState::Done, 3)], vec![]);
        let look = refresh_tab_program_status(&mut tab);
        assert_eq!(
            TabBarSample::program_status_of(&tab, &look),
            Some(ProgramStatusBadge::Done)
        );

        // Acknowledging the active pane leaves the neighbour's record shown.
        tab.pane_tree
            .find_mut(second)
            .expect("the active pane exists")
            .mark_seen();
        assert_eq!(
            TabBarSample::program_status_of(&tab, &look),
            Some(ProgramStatusBadge::Done)
        );

        tab.pane_tree
            .find_mut(first)
            .expect("the neighbour exists")
            .mark_seen();
        assert_eq!(TabBarSample::program_status_of(&tab, &look), None);
        assert_eq!(TabBarSample::program_status_tooltip(&tab, &look), None);
    }

    #[test]
    fn a_neighbours_status_change_alone_changes_the_sample() {
        use crate::gui::tabs::TabManager;
        use freminal_common::config::TabTitlePolicy;

        let (tab, first, _second, _rx) = two_pane_tab(vec![], vec![]);
        let mut tabs = TabManager::new(tab);
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let before = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(program_statuses(&before), [None]);

        let neighbour = tabs
            .active_tab()
            .pane_tree
            .find(first)
            .expect("the neighbour exists");
        crate::gui::test_support::publish_program_status(
            neighbour,
            vec![blocked_entry(1, "waiting")],
        );
        // The publish is read on the refresh, not before it.
        let look = refresh_program_status(&mut tabs);
        let after = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(
            program_statuses(&after),
            [Some(ProgramStatusBadge::Blocked { kind: None })]
        );
        assert!(!before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
        assert!(after.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
    }

    #[test]
    fn a_publish_in_a_background_tab_is_shown_after_the_refresh() {
        use crate::gui::test_support::{publish_program_status, status_entry, window_of};
        use freminal_common::buffer_states::program_status::ReportedState;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 2);
        tabs.switch_to(0).expect("tab 0 exists");
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert!(sample.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));

        let background = tabs
            .iter()
            .nth(1)
            .and_then(crate::gui::tabs::Tab::active_pane)
            .expect("the background tab has an active pane");
        publish_program_status(background, vec![status_entry(ReportedState::Error, 5)]);

        let look = refresh_program_status(&mut tabs);
        assert!(
            !sample.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look),
            "the bar no longer shows what the background tab now holds"
        );
        let background_tab = tabs.iter().nth(1).expect("tab 1 exists");
        assert_eq!(
            TabBarSample::program_status_of(background_tab, &look),
            Some(ProgramStatusBadge::Error)
        );
    }

    #[test]
    fn a_publish_in_a_non_active_pane_of_the_active_tab_is_shown_after_the_refresh() {
        use crate::gui::tabs::TabManager;
        use crate::gui::test_support::{publish_program_status, status_entry};
        use freminal_common::buffer_states::program_status::ReportedState;
        use freminal_common::config::TabTitlePolicy;

        let (tab, first, second, _rx) = two_pane_tab(vec![], vec![]);
        let mut tabs = TabManager::new(tab);
        assert_eq!(tabs.active_tab().active_pane, second);
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);

        let neighbour = tabs
            .active_tab()
            .pane_tree
            .find(first)
            .expect("the neighbour exists");
        publish_program_status(neighbour, vec![status_entry(ReportedState::Done, 2)]);

        let look = refresh_program_status(&mut tabs);
        assert!(!sample.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
        assert_eq!(
            TabBarSample::program_status_of(tabs.active_tab(), &look),
            Some(ProgramStatusBadge::Done)
        );
    }

    #[test]
    fn a_program_status_change_alone_changes_the_sample_and_flags_only_the_tab_labels() {
        use crate::gui::test_support::{publish_program_status, status_entry, window_of};
        use freminal_common::buffer_states::program_status::ReportedState;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 2);
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let before = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert!(before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));

        let background = tabs
            .iter()
            .nth(1)
            .and_then(crate::gui::tabs::Tab::active_pane)
            .expect("the tab has an active pane");
        publish_program_status(background, vec![status_entry(ReportedState::Done, 3)]);

        let look = refresh_program_status(&mut tabs);
        let after = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_ne!(after, before, "a badge appearing changes the sample");
        assert_eq!(after.tab_ids, before.tab_ids);
        assert_eq!(after.tab_titles, before.tab_titles);
        assert!(!before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
        assert!(after.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));

        // Through the diff, the badge is a tab-label change and nothing else:
        // no terminal damage signal exists for it to raise.
        let diff = diff_tab_snapshots(
            &ChromeTabSnapshot {
                tab_bar: before,
                ..ChromeTabSnapshot::default()
            },
            &ChromeTabSnapshot {
                tab_bar: after,
                ..ChromeTabSnapshot::default()
            },
        );
        assert_eq!(
            diff,
            ChromeTabSnapshotDiff {
                tab_title_changed: true,
                ..ChromeTabSnapshotDiff::default()
            }
        );
    }

    #[test]
    fn acknowledging_a_pane_removes_its_done_badge_from_the_sample() {
        use crate::gui::test_support::{publish_program_status, status_entry, window_of};
        use freminal_common::buffer_states::program_status::ReportedState;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 2);
        let policy = TabTitlePolicy::Prefix;
        let pane = tabs
            .iter_mut()
            .nth(1)
            .and_then(crate::gui::tabs::Tab::active_pane_mut)
            .expect("the tab has an active pane");
        publish_program_status(pane, vec![status_entry(ReportedState::Done, 2)]);
        let look = refresh_program_status(&mut tabs);
        let shown = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(
            program_statuses(&shown),
            [None, Some(ProgramStatusBadge::Done)]
        );

        let pane = tabs
            .iter_mut()
            .nth(1)
            .and_then(crate::gui::tabs::Tab::active_pane_mut)
            .expect("the tab has an active pane");
        pane.mark_seen();
        let seen = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(program_statuses(&seen), [None, None]);
        assert!(!shown.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
    }

    #[test]
    fn still_shows_agrees_with_resampling_for_every_kind_of_change() {
        use crate::gui::tabs::{Tab, TabManager};
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 3);
        tabs.switch_to(0).expect("tab 0 exists");
        for (index, tab) in tabs.iter_mut().enumerate() {
            if let Some(pane) = Tab::active_pane_mut(tab) {
                pane.title = format!("title-{index}");
            }
        }
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);

        // Whatever `still_shows` says must be what comparing a fresh sample
        // says; it only avoids building that sample.
        let agrees = |tabs: &TabManager, expected: bool, what: &str| {
            let resampled =
                TabBarSample::sample(tabs, policy, ": ", PasswordIndicator::Enabled, &look)
                    == sample;
            assert_eq!(resampled, expected, "{what}: sample equality");
            assert_eq!(
                sample.still_shows(tabs, policy, ": ", PasswordIndicator::Enabled, &look),
                expected,
                "{what}: still_shows"
            );
        };

        agrees(&tabs, true, "nothing changed");

        // A custom name composed with the shell title is a different string.
        if let Some(tab) = tabs.iter_mut().nth(1) {
            tab.custom_name = Some("pinned".to_owned());
        }
        agrees(&tabs, false, "a custom name was added");
        if let Some(tab) = tabs.iter_mut().nth(1) {
            tab.custom_name = None;
        }
        agrees(&tabs, true, "the custom name was removed again");

        if let Some(pane) = tabs.iter_mut().nth(2).and_then(Tab::active_pane_mut) {
            pane.title = "renamed by the shell".to_owned();
        }
        agrees(&tabs, false, "a shell title changed");
        if let Some(pane) = tabs.iter_mut().nth(2).and_then(Tab::active_pane_mut) {
            pane.title = "title-2".to_owned();
        }

        if let Some(pane) = tabs.iter_mut().nth(1).and_then(Tab::active_pane_mut) {
            pane.bell_active = true;
        }
        agrees(&tabs, false, "a background tab rang the bell");
        if let Some(pane) = tabs.iter_mut().nth(1).and_then(Tab::active_pane_mut) {
            pane.bell_active = false;
        }

        // The active tab never shows a bell dot, so its bell changes nothing.
        if let Some(pane) = tabs.iter_mut().next().and_then(Tab::active_pane_mut) {
            pane.bell_active = true;
        }
        agrees(&tabs, true, "the active tab's bell is not drawn");

        tabs.switch_to(2).expect("tab 2 exists");
        agrees(&tabs, false, "the active tab changed");
        tabs.switch_to(0).expect("tab 0 exists");
        agrees(&tabs, true, "back on the sampled active tab");

        let (extra, _extra_receiver) =
            crate::gui::test_support::tab_with_input_rx(TabId::offset(3), ids.next_id());
        tabs.add_tab(extra);
        tabs.switch_to(0).expect("tab 0 exists");
        agrees(&tabs, false, "a tab was added");
    }

    #[test]
    fn refilling_a_used_sample_equals_a_fresh_sample_whatever_it_held_before() {
        use crate::gui::tabs::Tab;
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut three, _three_rx) = window_of(&mut ids, 3);
        let (mut one, _one_rx) = window_of(&mut ids, 1);
        for (index, tab) in three.iter_mut().enumerate() {
            if let Some(pane) = Tab::active_pane_mut(tab) {
                pane.title = format!("a-much-longer-title-{index}");
            }
        }
        if let Some(pane) = one.iter_mut().next().and_then(Tab::active_pane_mut) {
            pane.title = "x".to_owned();
        }
        let policy = TabTitlePolicy::Prefix;
        let look_three = refresh_program_status(&mut three);
        let look_one = refresh_program_status(&mut one);

        // Shrinking: a buffer that held three tabs is refilled for one.
        let mut sample = TabBarSample::sample(
            &three,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_three,
        );
        sample.refill(
            &one,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_one,
            EchoState::Normal,
        );
        assert_eq!(
            sample,
            TabBarSample::sample(&one, policy, ": ", PasswordIndicator::Enabled, &look_one)
        );

        // Growing: and back to three.
        sample.refill(
            &three,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_three,
            EchoState::Normal,
        );
        assert_eq!(
            sample,
            TabBarSample::sample(
                &three,
                policy,
                ": ",
                PasswordIndicator::Enabled,
                &look_three
            )
        );
    }

    /// Asserts that `change` alters what the tab bar shows: the sample of the
    /// changed window differs, `still_shows` on the old sample says so, and the
    /// diff reports a tab-label change.
    fn assert_group_change_is_seen(
        what: &str,
        change: impl FnOnce(&mut crate::gui::tabs::TabManager),
    ) {
        use crate::gui::tabs::TabManager;
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 3);
        tabs.switch_to(2).expect("tab 2 exists");
        let group = tabs.create_group_from_tab(0).expect("tab 0 exists");
        tabs.add_tab_to_group(1, group).expect("the group exists");
        let policy = TabTitlePolicy::Prefix;
        let sample =
            |tabs: &TabManager, look: &crate::gui::program_status_watch::ProgramStatusLook| {
                TabBarSample::sample(tabs, policy, ": ", PasswordIndicator::Enabled, look)
            };

        let look = refresh_program_status(&mut tabs);
        let before = sample(&tabs, &look);
        assert!(
            before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look),
            "{what}: an unchanged grouped window"
        );
        change(&mut tabs);
        let look = refresh_program_status(&mut tabs);
        let after = sample(&tabs, &look);
        assert_ne!(after, before, "{what}: sample");
        assert!(
            !before.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look),
            "{what}: still_shows"
        );
        assert!(after.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
        let diff = diff_tab_snapshots(
            &ChromeTabSnapshot {
                tab_bar: before,
                ..ChromeTabSnapshot::default()
            },
            &ChromeTabSnapshot {
                tab_bar: after,
                ..ChromeTabSnapshot::default()
            },
        );
        assert!(diff.tab_title_changed, "{what}: diff");
    }

    #[test]
    fn a_tab_joining_a_group_changes_the_sample() {
        assert_group_change_is_seen("join", |tabs| {
            let group = tabs.groups()[0].id;
            tabs.add_tab_to_group(2, group).expect("the group exists");
        });
    }

    #[test]
    fn a_tab_leaving_a_group_changes_the_sample() {
        assert_group_change_is_seen("leave", |tabs| {
            tabs.remove_tab_from_group(1).expect("tab 1 exists");
        });
    }

    #[test]
    fn a_group_rename_changes_the_sample() {
        assert_group_change_is_seen("rename", |tabs| {
            let group = tabs.groups()[0].id;
            tabs.set_group_name(group, Some("work".to_owned()))
                .expect("the group exists");
        });
    }

    #[test]
    fn a_group_colour_change_changes_the_sample() {
        use freminal_common::tab_group::TabGroupColor;

        assert_group_change_is_seen("colour", |tabs| {
            let group = tabs.groups()[0].id;
            let next = TabGroupColor::ALL
                .into_iter()
                .find(|c| *c != tabs.groups()[0].color)
                .expect("more than one colour exists");
            tabs.set_group_color(group, next).expect("the group exists");
        });
    }

    #[test]
    fn a_group_collapse_change_changes_the_sample() {
        use freminal_common::tab_group::GroupCollapse;

        // The active tab (2) is outside the group, so collapsing succeeds.
        assert_group_change_is_seen("collapse", |tabs| {
            let group = tabs.groups()[0].id;
            tabs.set_group_collapse(group, GroupCollapse::Collapsed)
                .expect("the active tab is outside the group");
        });
    }

    #[test]
    fn refilling_a_recycled_sample_with_groups_equals_a_fresh_sample() {
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut grouped, _grouped_rx) = window_of(&mut ids, 3);
        let first = grouped.create_group_from_tab(0).expect("tab 0 exists");
        grouped
            .set_group_name(first, Some("a-rather-long-group-name".to_owned()))
            .expect("the group exists");
        grouped.create_group_from_tab(2).expect("tab 2 exists");
        let (mut single, _single_rx) = window_of(&mut ids, 1);
        let only = single.create_group_from_tab(0).expect("tab 0 exists");
        single
            .set_group_name(only, Some("x".to_owned()))
            .expect("the group exists");
        let (mut plain, _plain_rx) = window_of(&mut ids, 2);
        let policy = TabTitlePolicy::Prefix;
        let look_grouped = refresh_program_status(&mut grouped);
        let look_single = refresh_program_status(&mut single);
        let look_plain = refresh_program_status(&mut plain);
        let fresh =
            |tabs, look| TabBarSample::sample(tabs, policy, ": ", PasswordIndicator::Enabled, look);

        // Two groups shrink to one, then to none, then grow back to two.
        let mut sample = fresh(&grouped, &look_grouped);
        sample.refill(
            &single,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_single,
            EchoState::Normal,
        );
        assert_eq!(sample, fresh(&single, &look_single));
        sample.refill(
            &plain,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_plain,
            EchoState::Normal,
        );
        assert_eq!(sample, fresh(&plain, &look_plain));
        sample.refill(
            &grouped,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look_grouped,
            EchoState::Normal,
        );
        assert_eq!(sample, fresh(&grouped, &look_grouped));
        assert_eq!(sample.groups.len(), 2);
    }

    #[test]
    fn a_window_with_no_groups_samples_no_group_membership() {
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 3);
        let look = refresh_program_status(&mut tabs);
        let sample = TabBarSample::sample(
            &tabs,
            TabTitlePolicy::Prefix,
            ": ",
            PasswordIndicator::Enabled,
            &look,
        );
        assert_eq!(sample.groups.len(), 0);
        assert_eq!(sample.tab_groups.len(), 0);
    }

    #[test]
    fn removing_the_last_group_is_seen_and_empties_the_membership() {
        use crate::gui::test_support::window_of;
        use freminal_common::config::TabTitlePolicy;

        let mut ids = PaneIdGenerator::new(0);
        let (mut tabs, _receivers) = window_of(&mut ids, 3);
        let group = tabs.create_group_from_tab(0).expect("tab 0 exists");
        let policy = TabTitlePolicy::Prefix;
        let look = refresh_program_status(&mut tabs);
        let mut sample =
            TabBarSample::sample(&tabs, policy, ": ", PasswordIndicator::Enabled, &look);
        assert_eq!(sample.tab_groups, [Some(group), None, None]);

        tabs.ungroup(group).expect("the group exists");
        let look = refresh_program_status(&mut tabs);
        assert!(!sample.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
        sample.refill(
            &tabs,
            policy,
            ": ",
            PasswordIndicator::Enabled,
            &look,
            EchoState::Normal,
        );
        assert_eq!(sample.groups.len(), 0);
        assert_eq!(sample.tab_groups.len(), 0);
        assert!(sample.still_shows(&tabs, policy, ": ", PasswordIndicator::Enabled, &look));
    }

    #[test]
    fn refilling_layout_and_popups_equals_fresh_samples_whatever_they_held_before() {
        let rect = |x: f32| egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(10.0, 10.0));
        let head = [rect(1.0), rect(2.0)];
        let panes = [(PaneId::first(), rect(3.0)), (second_pane_id(), rect(4.0))];

        let mut layout = ChromeLayoutSample::of(Some(&head), rect(5.0), &panes);
        layout.refill(None, rect(6.0), &panes[..1]);
        assert_eq!(layout, ChromeLayoutSample::of(None, rect(6.0), &panes[..1]));

        let mut popups = PopupPresence::sample(
            MenuDropdown::Open,
            TabBarPopup::Open,
            TabBarTooltip::MayShow,
            TabBarDragState::Dragging,
            Some(TabId::first()),
            &[OpenPopup::ContextMenu(PaneId::first())],
        );
        popups.refill(
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[],
        );
        assert_eq!(
            popups,
            PopupPresence::sample(
                MenuDropdown::Closed,
                TabBarPopup::Closed,
                TabBarTooltip::Idle,
                TabBarDragState::Idle,
                None,
                &[]
            )
        );
    }

    #[test]
    fn tab_snapshot_diff_reports_a_bell_dot_as_a_label_change() {
        let prev = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                tab_badges: vec![
                    badges(TabBellDot::Hidden, EchoState::Normal),
                    badges(TabBellDot::Hidden, EchoState::Normal),
                ],
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                tab_badges: vec![
                    badges(TabBellDot::Hidden, EchoState::Normal),
                    badges(TabBellDot::Shown, EchoState::Normal),
                ],
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.tab_title_changed, "the background tab gained a dot");
        assert!(!diff.tab_set_changed);
    }

    #[test]
    fn tab_snapshot_diff_detects_pane_layout_change_via_pane_ids() {
        let prev = ChromeTabSnapshot {
            pane_ids: vec![PaneId::first()],
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            pane_ids: vec![PaneId::first(), second_pane_id()],
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.pane_layout_changed, "a split added a pane");
        assert!(!diff.tab_set_changed);
    }

    #[test]
    fn tab_snapshot_diff_detects_pane_layout_change_via_zoom() {
        let prev = ChromeTabSnapshot {
            pane_ids: vec![PaneId::first()],
            zoomed_pane: None,
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            pane_ids: vec![PaneId::first()],
            zoomed_pane: Some(PaneId::first()),
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.pane_layout_changed, "zoom entered");
    }

    #[test]
    fn tab_snapshot_diff_detects_broadcast_state_change() {
        let prev = ChromeTabSnapshot {
            broadcast_input: false,
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            broadcast_input: true,
            ..ChromeTabSnapshot::default()
        };
        let diff = diff_tab_snapshots(&prev, &current);
        assert!(diff.broadcast_state_changed);
        assert!(!diff.tab_set_changed);
        assert!(!diff.tab_title_changed);
        assert!(!diff.pane_layout_changed);
    }

    // ── chrome layout ─────────────────────────────────────────

    fn rect(min: (f32, f32), max: (f32, f32)) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(min.0, min.1), egui::pos2(max.0, max.1))
    }

    /// Menu bar on top, tab bar directly beneath it, the band below both.
    fn bars_on_top() -> ChromeLayoutSample {
        ChromeLayoutSample::of(
            Some(&[
                rect((0.0, 0.0), (800.0, 24.0)),
                rect((0.0, 24.0), (800.0, 52.0)),
            ]),
            rect((0.0, 52.0), (800.0, 600.0)),
            &[],
        )
    }

    /// The same two bars, with the tab bar moved to the bottom edge. The total
    /// height of chrome is unchanged, so no row or column count changes.
    fn tab_bar_at_bottom() -> ChromeLayoutSample {
        ChromeLayoutSample::of(
            Some(&[
                rect((0.0, 0.0), (800.0, 24.0)),
                rect((0.0, 572.0), (800.0, 600.0)),
            ]),
            rect((0.0, 24.0), (800.0, 572.0)),
            &[],
        )
    }

    fn snapshot_with(layout: ChromeLayoutSample) -> ChromeTabSnapshot {
        ChromeTabSnapshot {
            layout,
            ..ChromeTabSnapshot::default()
        }
    }

    #[test]
    fn an_unchanged_layout_reports_no_pane_layout_change() {
        let diff = diff_tab_snapshots(&snapshot_with(bars_on_top()), &snapshot_with(bars_on_top()));
        assert!(!diff.pane_layout_changed);
    }

    #[test]
    fn moving_the_tab_bar_is_reported_even_though_total_chrome_height_is_unchanged() {
        let diff = diff_tab_snapshots(
            &snapshot_with(bars_on_top()),
            &snapshot_with(tab_bar_at_bottom()),
        );
        assert!(diff.pane_layout_changed);
        assert!(!diff.tab_set_changed);
        assert!(!diff.tab_title_changed);
    }

    #[test]
    fn hiding_the_menu_bar_is_reported() {
        let no_menu_bar = ChromeLayoutSample::of(
            Some(&[rect((0.0, 0.0), (800.0, 28.0))]),
            rect((0.0, 28.0), (800.0, 600.0)),
            &[],
        );
        let diff = diff_tab_snapshots(&snapshot_with(bars_on_top()), &snapshot_with(no_menu_bar));
        assert!(diff.pane_layout_changed);
    }

    #[test]
    fn showing_the_tab_bar_for_a_single_tab_is_reported() {
        let menu_bar_only = ChromeLayoutSample::of(
            Some(&[rect((0.0, 0.0), (800.0, 24.0))]),
            rect((0.0, 24.0), (800.0, 600.0)),
            &[],
        );
        let diff = diff_tab_snapshots(&snapshot_with(menu_bar_only), &snapshot_with(bars_on_top()));
        assert!(diff.pane_layout_changed);
    }

    #[test]
    fn a_central_rect_that_moved_alone_is_reported() {
        let head = [rect((0.0, 0.0), (800.0, 24.0))];
        let diff = diff_tab_snapshots(
            &snapshot_with(ChromeLayoutSample::of(
                Some(&head),
                rect((0.0, 24.0), (800.0, 600.0)),
                &[],
            )),
            &snapshot_with(ChromeLayoutSample::of(
                Some(&head),
                rect((0.0, 30.0), (800.0, 600.0)),
                &[],
            )),
        );
        assert!(diff.pane_layout_changed);
    }

    // ── popups, bell flash, recording dot, pane rects ─────────

    fn popups(menu: MenuDropdown, rename: Option<TabId>, panes: &[OpenPopup]) -> PopupPresence {
        PopupPresence::sample(
            menu,
            TabBarPopup::Closed,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            rename,
            panes,
        )
    }

    fn tab_bar_popups(tab_bar: TabBarPopup) -> PopupPresence {
        PopupPresence::sample(
            MenuDropdown::Closed,
            tab_bar,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[],
        )
    }

    fn tab_bar_tooltips(tooltip: TabBarTooltip) -> PopupPresence {
        PopupPresence::sample(
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            tooltip,
            TabBarDragState::Idle,
            None,
            &[],
        )
    }

    fn tab_bar_drags(drag: TabBarDragState) -> PopupPresence {
        PopupPresence::sample(
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            TabBarTooltip::Idle,
            drag,
            None,
            &[],
        )
    }

    fn snapshot_with_popups(popups: PopupPresence) -> ChromeTabSnapshot {
        ChromeTabSnapshot {
            popups,
            ..ChromeTabSnapshot::default()
        }
    }

    #[test]
    fn an_unchanged_popup_set_is_not_reported() {
        let open = popups(
            MenuDropdown::Open,
            None,
            &[OpenPopup::ContextMenu(PaneId::first())],
        );
        let diff = diff_tab_snapshots(
            &snapshot_with_popups(open.clone()),
            &snapshot_with_popups(open),
        );
        assert!(!diff.popup_presence_changed);
    }

    /// Each popup, present last frame and gone this frame, is reported: the
    /// closing frame is the one that must erase it.
    #[test]
    fn each_popup_closing_is_reported() {
        let pane = PaneId::first();
        let cases = [
            ("dropdown", popups(MenuDropdown::Open, None, &[])),
            ("tab bar popup", tab_bar_popups(TabBarPopup::Open)),
            ("tab bar tooltip", tab_bar_tooltips(TabBarTooltip::MayShow)),
            ("tab drag", tab_bar_drags(TabBarDragState::Dragging)),
            (
                "rename editor",
                popups(MenuDropdown::Closed, Some(TabId::first()), &[]),
            ),
            (
                "context menu",
                popups(MenuDropdown::Closed, None, &[OpenPopup::ContextMenu(pane)]),
            ),
            (
                "command history",
                popups(
                    MenuDropdown::Closed,
                    None,
                    &[OpenPopup::CommandHistory(pane)],
                ),
            ),
        ];
        for (name, was_open) in cases {
            let diff = diff_tab_snapshots(
                &snapshot_with_popups(was_open),
                &snapshot_with_popups(PopupPresence::default()),
            );
            assert!(diff.popup_presence_changed, "closing the {name}");
        }
    }

    #[test]
    fn a_tab_bar_popup_opening_is_reported() {
        let diff = diff_tab_snapshots(
            &snapshot_with_popups(tab_bar_popups(TabBarPopup::Closed)),
            &snapshot_with_popups(tab_bar_popups(TabBarPopup::Open)),
        );
        assert!(diff.popup_presence_changed);
    }

    /// The tooltip appearing is reported, and so is the frame on which it
    /// stops, which is the one that must erase it; a steady hover is not.
    #[test]
    fn a_tab_bar_tooltip_starting_and_stopping_is_reported() {
        let diff = |was, now| {
            diff_tab_snapshots(
                &snapshot_with_popups(tab_bar_tooltips(was)),
                &snapshot_with_popups(tab_bar_tooltips(now)),
            )
            .popup_presence_changed
        };
        assert!(diff(TabBarTooltip::Idle, TabBarTooltip::MayShow), "starts");
        assert!(diff(TabBarTooltip::MayShow, TabBarTooltip::Idle), "stops");
        assert!(!diff(TabBarTooltip::MayShow, TabBarTooltip::MayShow));
        assert!(!diff(TabBarTooltip::Idle, TabBarTooltip::Idle));
    }

    /// A tab drag starting is reported, and so is the frame on which it ends
    /// (a drop, a cancel or a release outside the window), which is the one
    /// that must settle the tabs into their slots; a steady drag is not.
    #[test]
    fn a_tab_drag_starting_and_ending_is_reported() {
        use TabBarDragState::{Dragging, Idle};
        let diff = |was, now| {
            diff_tab_snapshots(
                &snapshot_with_popups(tab_bar_drags(was)),
                &snapshot_with_popups(tab_bar_drags(now)),
            )
            .popup_presence_changed
        };
        assert!(diff(Idle, Dragging), "starts");
        assert!(diff(Dragging, Idle), "ends");
        assert!(!diff(Dragging, Dragging));
        assert!(!diff(Idle, Idle));
    }

    #[test]
    fn a_tab_drag_is_neither_a_tab_bar_popup_nor_a_tooltip() {
        let drag = tab_bar_drags(TabBarDragState::Dragging);
        assert_ne!(drag, tab_bar_popups(TabBarPopup::Open));
        assert_ne!(drag, tab_bar_tooltips(TabBarTooltip::MayShow));
        assert!(drag.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            TabBarTooltip::Idle,
            TabBarDragState::Dragging,
            None,
            &[]
        ));
        assert!(!drag.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Open,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[]
        ));
    }

    #[test]
    fn a_tab_bar_tooltip_is_not_a_tab_bar_popup() {
        let tip = tab_bar_tooltips(TabBarTooltip::MayShow);
        let popup = tab_bar_popups(TabBarPopup::Open);
        assert_ne!(tip, popup);
        assert!(tip.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Closed,
            TabBarTooltip::MayShow,
            TabBarDragState::Idle,
            None,
            &[]
        ));
        assert!(!tip.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Open,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[]
        ));
    }

    #[test]
    fn a_tab_bar_tooltip_is_shown_when_any_of_its_sources_may_show_one() {
        use TabBarTooltip::{Idle, MayShow};
        assert_eq!(Idle.either(Idle), Idle);
        assert_eq!(MayShow.either(Idle), MayShow);
        assert_eq!(Idle.either(MayShow), MayShow);
        assert_eq!(MayShow.either(MayShow), MayShow);
    }

    #[test]
    fn a_tab_bar_popup_and_a_menu_dropdown_are_different_popups() {
        let dropdown = popups(MenuDropdown::Open, None, &[]);
        let tab_bar = tab_bar_popups(TabBarPopup::Open);
        assert_ne!(dropdown, tab_bar);
        assert!(!dropdown.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Open,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[]
        ));
        assert!(tab_bar.still_open(
            MenuDropdown::Closed,
            TabBarPopup::Open,
            TabBarTooltip::Idle,
            TabBarDragState::Idle,
            None,
            &[]
        ));
    }

    #[test]
    fn a_tab_bar_popup_is_open_when_any_of_its_sources_is() {
        use TabBarPopup::{Closed, Open};
        assert_eq!(Closed.either(Closed), Closed);
        assert_eq!(Open.either(Closed), Open);
        assert_eq!(Closed.either(Open), Open);
        assert_eq!(Open.either(Open), Open);
    }

    #[test]
    fn a_popup_opening_or_moving_to_another_pane_is_reported() {
        let first = PaneId::first();
        let second = second_pane_id();
        let none = PopupPresence::default();
        let on_first = popups(MenuDropdown::Closed, None, &[OpenPopup::ContextMenu(first)]);
        let on_second = popups(
            MenuDropdown::Closed,
            None,
            &[OpenPopup::ContextMenu(second)],
        );
        assert!(
            diff_tab_snapshots(
                &snapshot_with_popups(none),
                &snapshot_with_popups(on_first.clone())
            )
            .popup_presence_changed
        );
        assert!(
            diff_tab_snapshots(
                &snapshot_with_popups(on_first),
                &snapshot_with_popups(on_second)
            )
            .popup_presence_changed
        );
    }

    #[test]
    fn a_bell_flash_is_reported_only_on_the_frame_it_clears() {
        let with = |bell_flash| ChromeTabSnapshot {
            bell_flash,
            ..ChromeTabSnapshot::default()
        };
        let diff =
            |prev, current| diff_tab_snapshots(&with(prev), &with(current)).bell_flash_cleared;
        assert!(diff(BellFlash::Active, BellFlash::Idle), "the clear frame");
        assert!(
            !diff(BellFlash::Active, BellFlash::Active),
            "still flashing"
        );
        assert!(
            !diff(BellFlash::Idle, BellFlash::Active),
            "starting is a level"
        );
        assert!(!diff(BellFlash::Idle, BellFlash::Idle), "idle");
    }

    #[test]
    fn the_recording_dot_appearing_or_vanishing_is_reported() {
        let with = |recording_dot| ChromeTabSnapshot {
            recording_dot,
            ..ChromeTabSnapshot::default()
        };
        let diff =
            |prev, current| diff_tab_snapshots(&with(prev), &with(current)).recording_dot_changed;
        assert!(diff(RecordingDot::Hidden, RecordingDot::Shown));
        assert!(diff(RecordingDot::Shown, RecordingDot::Hidden));
        assert!(!diff(RecordingDot::Shown, RecordingDot::Shown));
        assert!(!diff(RecordingDot::Hidden, RecordingDot::Hidden));
    }

    /// The recording dot, with nothing else changing, forces chrome `Changed`
    /// through the signal it feeds.
    #[test]
    fn a_recording_dot_change_alone_forces_changed() {
        let signals = ChromeSignals {
            recording_dot_changed: diff_tab_snapshots(
                &ChromeTabSnapshot::default(),
                &ChromeTabSnapshot {
                    recording_dot: RecordingDot::Shown,
                    ..ChromeTabSnapshot::default()
                },
            )
            .recording_dot_changed,
            ..ChromeSignals::default()
        };
        assert_eq!(
            decide_chrome_damage(&signals, false, false),
            ChromeDamage::Changed
        );
    }

    #[test]
    fn a_pane_divider_moving_with_the_same_panes_is_reported() {
        let first = PaneId::first();
        let second = second_pane_id();
        let central = rect((0.0, 0.0), (800.0, 600.0));
        let split_at = |x: f32| {
            snapshot_with(ChromeLayoutSample::of(
                None,
                central,
                &[
                    (first, rect((0.0, 0.0), (x, 600.0))),
                    (second, rect((x, 0.0), (800.0, 600.0))),
                ],
            ))
        };
        assert!(diff_tab_snapshots(&split_at(400.0), &split_at(300.0)).pane_layout_changed);
        assert!(!diff_tab_snapshots(&split_at(400.0), &split_at(400.0)).pane_layout_changed);
    }

    // ── warm-up ───────────────────────────────────────────────

    #[test]
    fn warming_up_covers_exactly_the_first_warmup_frames() {
        // Frames 0..WARMUP_FRAMES are warming up; WARMUP_FRAMES onward are not.
        for frames_rendered in 0..WARMUP_FRAMES {
            assert!(
                is_chrome_warming_up(frames_rendered),
                "frame {frames_rendered} (< {WARMUP_FRAMES}) must still be warming up"
            );
        }
        for frames_rendered in WARMUP_FRAMES..(WARMUP_FRAMES + 3) {
            assert!(
                !is_chrome_warming_up(frames_rendered),
                "frame {frames_rendered} (>= {WARMUP_FRAMES}) must be past warm-up"
            );
        }
    }

    #[test]
    fn warming_up_forces_chrome_damage_changed() {
        // The warm-up signal, alone, must force Changed (so the first frames
        // are never REPLAYed before steady state).
        let signals = ChromeSignals {
            warming_up: true,
            ..ChromeSignals::default()
        };
        assert_eq!(
            decide_chrome_damage(&signals, false, false),
            ChromeDamage::Changed
        );
    }

    // ── region-aware pointer gate ─────────────────────────────────

    #[test]
    fn point_in_chrome_rects_none_head_is_conservative_true() {
        // No FULL frame has captured head rects yet -> unknown -> true.
        assert!(point_in_chrome_rects(
            egui::pos2(10.0, 10.0),
            None,
            &[],
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_empty_rects_is_false() {
        // A FULL frame captured (empty) head rects (e.g. hidden menu bar, no
        // tab bar) and there are no border sensors or toast rects: nothing
        // is chrome.
        assert!(!point_in_chrome_rects(
            egui::pos2(10.0, 10.0),
            Some(&[]),
            &[],
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_grows_every_kind_of_rect_by_the_hover_reach() {
        let rect =
            |x0, y0, x1, y1| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        let head = [rect(0.0, 0.0, 100.0, 20.0)];
        let border = [rect(200.0, 0.0, 206.0, 100.0)];
        let toast = [rect(300.0, 50.0, 400.0, 80.0)];
        let over = |pos, reach| point_in_chrome_rects(pos, Some(&head), &border, &toast, reach);

        // Just beyond each rect's edge: out with no reach, in within it, out
        // again past it.
        for (just_beyond, far) in [
            (egui::pos2(50.0, 24.0), egui::pos2(50.0, 30.0)),
            (egui::pos2(210.0, 50.0), egui::pos2(220.0, 50.0)),
            (egui::pos2(350.0, 84.0), egui::pos2(350.0, 95.0)),
        ] {
            assert!(!over(just_beyond, 0.0), "{just_beyond:?}");
            assert!(over(just_beyond, 5.0), "{just_beyond:?}");
            assert!(!over(far, 5.0), "{far:?}");
        }
    }

    #[test]
    fn pointer_chrome_follows_the_position_it_is_given() {
        use super::PointerChrome;
        let over = |pos: egui::Pos2| pos.y < 10.0;
        assert_eq!(PointerChrome::of(None, over), PointerChrome::Gone);
        assert_eq!(
            PointerChrome::of(Some(egui::pos2(0.0, 5.0)), over),
            PointerChrome::Over
        );
        assert_eq!(
            PointerChrome::of(Some(egui::pos2(0.0, 15.0)), over),
            PointerChrome::Away
        );
    }

    #[test]
    fn point_in_chrome_rects_inside_head_rect_is_true() {
        let head = [egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 20.0),
        )];
        assert!(point_in_chrome_rects(
            egui::pos2(50.0, 10.0),
            Some(&head),
            &[],
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_outside_head_rect_is_false() {
        let head = [egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 20.0),
        )];
        assert!(!point_in_chrome_rects(
            egui::pos2(50.0, 100.0),
            Some(&head),
            &[],
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_inside_border_rect_is_true() {
        let border = [egui::Rect::from_min_max(
            egui::pos2(97.0, 0.0),
            egui::pos2(103.0, 200.0),
        )];
        assert!(point_in_chrome_rects(
            egui::pos2(100.0, 50.0),
            Some(&[]),
            &border,
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_outside_border_rect_is_false() {
        let border = [egui::Rect::from_min_max(
            egui::pos2(97.0, 0.0),
            egui::pos2(103.0, 200.0),
        )];
        assert!(!point_in_chrome_rects(
            egui::pos2(300.0, 50.0),
            Some(&[]),
            &border,
            &[],
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_inside_neither_is_false() {
        let head = [egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 20.0),
        )];
        let border = [egui::Rect::from_min_max(
            egui::pos2(97.0, 0.0),
            egui::pos2(103.0, 200.0),
        )];
        assert!(!point_in_chrome_rects(
            egui::pos2(500.0, 500.0),
            Some(&head),
            &border,
            &[],
            0.0
        ));
    }

    // ── the dedicated `toast_rects` param ──

    #[test]
    fn point_in_chrome_rects_inside_toast_rect_is_true() {
        // A toast rect alone (no head/border overlap) must still register as
        // chrome-interactive -- this is the whole point of giving toasts
        // their own parameter instead of silently dropping them.
        let toast = [egui::Rect::from_min_max(
            egui::pos2(200.0, 200.0),
            egui::pos2(300.0, 240.0),
        )];
        assert!(point_in_chrome_rects(
            egui::pos2(250.0, 220.0),
            Some(&[]),
            &[],
            &toast,
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_outside_toast_rect_is_false() {
        let toast = [egui::Rect::from_min_max(
            egui::pos2(200.0, 200.0),
            egui::pos2(300.0, 240.0),
        )];
        assert!(!point_in_chrome_rects(
            egui::pos2(10.0, 10.0),
            Some(&[]),
            &[],
            &toast,
            0.0
        ));
    }

    #[test]
    fn point_in_chrome_rects_inside_none_of_head_border_toast_is_false() {
        let head = [egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 20.0),
        )];
        let border = [egui::Rect::from_min_max(
            egui::pos2(97.0, 0.0),
            egui::pos2(103.0, 200.0),
        )];
        let toast = [egui::Rect::from_min_max(
            egui::pos2(200.0, 200.0),
            egui::pos2(300.0, 240.0),
        )];
        assert!(!point_in_chrome_rects(
            egui::pos2(500.0, 500.0),
            Some(&head),
            &border,
            &toast,
            0.0
        ));
    }

    // ── `TabBarDragState` -> `TabBarPointer` ──

    #[test]
    fn a_tab_bar_that_drew_a_drag_owns_the_pointer() {
        // `Dragging` covers a live drag and a cancelled one whose press is
        // still held: in both the bar, not the pane under the pointer, owns it.
        assert_eq!(
            TabBarPointer::from(TabBarDragState::Dragging),
            TabBarPointer::Owned
        );
    }

    #[test]
    fn a_tab_bar_that_drew_no_drag_leaves_the_pointer_free() {
        assert_eq!(
            TabBarPointer::from(TabBarDragState::Idle),
            TabBarPointer::Free
        );
    }

    // ── `is_chrome_interactive_at` wrapper decision ──
    //
    // `FreminalGui::is_chrome_interactive_at` (app_impl.rs) is
    //   `self.windows.get(&window_id).is_none_or(|win|
    //        point_in_chrome_rects(pos, win.published.chrome_head_rects(),
    //            win.published.chrome_border_rects(),
    //            win.published.chrome_toast_rects(), 0.0))`
    // (The three rect fields live on `PublishedFrameState`, reached via
    // `win.published`.)
    // The point-in-rects half is pinned exhaustively above. The distinct
    // behavior the wrapper adds is the `is_none_or` fallback: an UNKNOWN
    // `window_id` (no `PerWindowState` entry) is conservatively chrome-
    // interactive (`true`), same discipline as `None` head rects. A full
    // wrapper test needs a `FreminalGui` (no headless constructor — see the
    // `app_impl.rs` test-module doc comment), so we
    // model the composed `is_none_or` decision here with a local closure that
    // mirrors the wrapper exactly, guarding against a regression in that
    // composition (e.g. flipping the unknown-window default to `false`, which
    // would silently starve a chrome interaction of repaints on a window whose
    // state is mid-teardown).
    /// Test-only alias for the mirrored `is_chrome_interactive_at` closure's
    /// "known window" state below: `(head_rects, border_rects, toast_rects)`.
    /// Named purely to satisfy `clippy::type_complexity` -- has no
    /// production counterpart.
    type WindowRectsFixture<'a> = (Option<&'a [egui::Rect]>, &'a [egui::Rect], &'a [egui::Rect]);

    #[test]
    fn is_chrome_interactive_at_unknown_window_is_conservative_true() {
        // Mirror of the wrapper: `None` window => true, else delegate.
        let decide = |window_present: Option<WindowRectsFixture<'_>>, pos: egui::Pos2| -> bool {
            window_present.is_none_or(|(head, border, toast)| {
                point_in_chrome_rects(pos, head, border, toast, 0.0)
            })
        };

        // Unknown window (None) -> true regardless of position.
        assert!(decide(None, egui::pos2(500.0, 500.0)));

        // Known window, point over terminal content, captured (empty) rects
        // -> false (delegates to point_in_chrome_rects, which is false).
        assert!(!decide(
            Some((Some(&[]), &[], &[])),
            egui::pos2(500.0, 500.0)
        ));

        // Known window, point inside a captured head rect -> true.
        let head = [egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(100.0, 20.0),
        )];
        assert!(decide(
            Some((Some(&head), &[], &[])),
            egui::pos2(50.0, 10.0)
        ));

        // Known window, head rects not yet captured (None) -> conservative true.
        assert!(decide(Some((None, &[], &[])), egui::pos2(50.0, 10.0)));

        // Known window, point inside a captured toast rect -> true (toasts
        // have their own field/param, not folded into `border_rects`).
        let toast = [egui::Rect::from_min_max(
            egui::pos2(200.0, 200.0),
            egui::pos2(300.0, 240.0),
        )];
        assert!(decide(
            Some((Some(&[]), &[], &toast)),
            egui::pos2(250.0, 220.0)
        ));
    }
}

#[cfg(all(test, feature = "frame-profiling"))]
mod named_fields_tests {
    use super::ChromeSignals;

    /// The 18 names `named_fields` must produce, in declaration order --
    /// pinned so a reordering (harmless for correctness, since consumers
    /// zip name with value pairwise) is at least a visible test diff.
    const EXPECTED_NAMES: [&str; 18] = [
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
        "popup_presence_changed",
        "bell_flash_cleared",
        "recording_dot_changed",
    ];

    #[test]
    fn named_fields_all_false_on_default() {
        let fields = ChromeSignals::default().named_fields();
        for (name, fired) in fields {
            assert!(!fired, "expected `{name}` false on Default::default()");
        }
    }

    #[test]
    fn named_fields_names_match_declaration_order() {
        let fields = ChromeSignals::default().named_fields();
        let names: Vec<&str> = fields.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, EXPECTED_NAMES);
    }

    /// Table test mirroring `each_signal_field_alone_forces_changed`: every
    /// individual field, set alone, is reported `true` at exactly its own
    /// position and `false` everywhere else.
    #[test]
    fn named_fields_reports_exactly_the_field_that_fired() {
        type Setter = fn(&mut ChromeSignals);
        let setters: [(&str, Setter); 18] = [
            ("any_overlay_open", |s| s.any_overlay_open = true),
            ("style_changed", |s| s.style_changed = true),
            ("active_pane_changed", |s| s.active_pane_changed = true),
            ("tab_set_changed", |s| s.tab_set_changed = true),
            ("tab_title_changed", |s| s.tab_title_changed = true),
            ("pane_layout_changed", |s| s.pane_layout_changed = true),
            ("broadcast_state_changed", |s| {
                s.broadcast_state_changed = true;
            }),
            ("shader_active", |s| s.shader_active = true),
            ("bell_active", |s| s.bell_active = true),
            ("toast_active", |s| s.toast_active = true),
            ("size_changed", |s| s.size_changed = true),
            ("ppp_changed", |s| s.ppp_changed = true),
            ("focus_changed", |s| s.focus_changed = true),
            ("warming_up", |s| s.warming_up = true),
            ("foreground_overlay_open", |s| {
                s.foreground_overlay_open = true;
            }),
            ("popup_presence_changed", |s| {
                s.popup_presence_changed = true;
            }),
            ("bell_flash_cleared", |s| s.bell_flash_cleared = true),
            ("recording_dot_changed", |s| {
                s.recording_dot_changed = true;
            }),
        ];

        for (name, set) in setters {
            let mut signals = ChromeSignals::default();
            set(&mut signals);
            for (field_name, fired) in signals.named_fields() {
                assert_eq!(
                    fired,
                    field_name == name,
                    "with only `{name}` set, expected `{field_name}` fired == {}",
                    field_name == name
                );
            }
        }
    }
}
