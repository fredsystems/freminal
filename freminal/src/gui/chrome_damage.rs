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

use crate::gui::panes::PaneId;
use crate::gui::tabs::{Tab, TabId, TabManager};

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
    /// (`ui_overlay_open` in `app_impl.rs`, itself `any_menu_open ||
    /// pending_save_layout.is_some() || about_window_open ||
    /// welcome.is_open() || renaming_tab.is_some() || paste_dialog.is_open()
    /// || broadcast_dialog.is_open() || close_dialog.is_open()`).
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
    /// its bell dot.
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
    }
}

#[cfg(feature = "frame-profiling")]
impl ChromeSignals {
    /// Frame-profiling instrumentation: name/value pairs for all 15 signal fields, in
    /// declaration order, used solely by the (feature-gated) per-signal
    /// frame-profiling counters in `app_impl.rs`.
    ///
    /// Destructures `self` with **no `..`** — if a future field is added to
    /// `ChromeSignals`, this will fail to compile ("pattern does not
    /// mention field `whatever`") until updated here, which is exactly the
    /// exhaustiveness guarantee the harness needs: a silently-uncounted
    /// 16th signal would make "which signal fired" investigations wrong
    /// forever, and this makes that impossible to forget.
    pub(crate) const fn named_fields(self) -> [(&'static str, bool); 15] {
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
        ]
    }
}

/// Presence of each dismissible chrome element, sampled once per frame.
///
/// Field order/identity is stable frame-to-frame (it is a fixed struct, not
/// a dynamic collection), which is what makes a plain `PartialEq` diff
/// ([`dismissible_presence_transitioned`]) a correct membership-change test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct DismissiblePresence {
    /// The "About Freminal" dialog (`FreminalGui::about_window_open`).
    pub about: bool,
    /// The first-run welcome overlay (`FreminalGui::welcome`).
    pub welcome: bool,
    /// The smart-paste-guard confirmation dialog (`PerWindowState::paste_dialog`).
    pub paste_dialog: bool,
    /// The broadcast-input confirmation dialog (`PerWindowState::broadcast_dialog`).
    pub broadcast_dialog: bool,
    /// The close-on-running-command guard dialog (`PerWindowState::close_dialog`).
    pub close_dialog: bool,
    /// The floating "Save Layout" name-entry prompt (`FreminalGui::pending_save_layout`).
    pub save_layout_prompt: bool,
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
        match activity {
            TabActivity::Active => Self::Hidden,
            TabActivity::Background => {
                if tab.active_pane().is_some_and(|pane| pane.bell_active) {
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

/// What the tab bar shows: the tab set, which tab is active, each tab's
/// label and each tab's bell dot.
///
/// Sampled at the moment the tab bar is drawn, **before** anything that can
/// change those values later in the same frame (the window-command drain that
/// writes OSC 0/2 titles and bells runs after the bar is drawn). Diffing the
/// sample against the previous frame's therefore reports what the bar
/// actually displayed, so a change the frame could not show yet is reported
/// by the first frame that draws it rather than by the frame that merely
/// observed it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TabBarSample {
    /// Tab ids in display order — captures add/remove/reorder.
    pub tab_ids: Vec<TabId>,
    /// The active tab's id — captures a tab switch even when the id list
    /// and order are otherwise unchanged.
    pub active_tab_id: Option<TabId>,
    /// Each tab's resolved display name (under the active `TabTitlePolicy`),
    /// in the same order as `tab_ids` — captures rename / OSC-title changes.
    pub tab_titles: Vec<String>,
    /// Each tab's bell dot, in the same order as `tab_ids`.
    pub tab_bell_dots: Vec<TabBellDot>,
}

impl TabBarSample {
    /// Sample what the tab bar shows for `tabs` under the given title policy.
    #[must_use]
    pub fn sample(
        tabs: &TabManager,
        title_policy: freminal_common::config::TabTitlePolicy,
        title_separator: &str,
    ) -> Self {
        let active_index = tabs.active_index();
        Self {
            tab_ids: tabs.iter().map(|t| t.id).collect(),
            active_tab_id: Some(tabs.active_tab().id),
            tab_titles: tabs
                .iter()
                .map(|t| t.display_name(title_policy, title_separator).into_owned())
                .collect(),
            tab_bell_dots: tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| {
                    TabBellDot::of(
                        tab,
                        if index == active_index {
                            TabActivity::Active
                        } else {
                            TabActivity::Background
                        },
                    )
                })
                .collect(),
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChromeLayoutSample {
    /// The menu-bar and tab-bar rects, in the order they were laid out
    /// (empty when neither was drawn).
    head_rects: Vec<egui::Rect>,
    /// The rect left for the terminal band after the bars were reserved, or
    /// `None` before the first frame.
    central_rect: Option<egui::Rect>,
}

impl ChromeLayoutSample {
    /// Sample this frame's layout. `head_rects` is `None` only before the
    /// first frame has published any, which samples as no bars.
    #[must_use]
    pub fn of(head_rects: Option<&[egui::Rect]>, central_rect: egui::Rect) -> Self {
        Self {
            head_rects: head_rects.map(<[egui::Rect]>::to_vec).unwrap_or_default(),
            central_rect: Some(central_rect),
        }
    }
}

/// Per-tab/pane snapshot used to detect the "tab set changed" / "tab
/// title changed" / "pane layout changed" / "broadcast state changed" rows
/// between frames. Captured once per frame from data the app already has;
/// comparing two snapshots (via [`diff_tab_snapshots`]) yields the four
/// independent booleans those rows need.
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
    /// Where the bars and the terminal band were laid out this frame.
    pub layout: ChromeLayoutSample,
    /// The active tab's broadcast-input flag.
    pub broadcast_input: bool,
}

/// Result of comparing two [`ChromeTabSnapshot`]s: one boolean per row
/// this snapshot covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
// Four independent table rows, each an unrelated per-frame observation
// (not a state machine) -- same rationale as `ChromeSignals`/`DismissiblePresence`.
#[allow(clippy::struct_excessive_bools)]
pub struct ChromeTabSnapshotDiff {
    pub tab_set_changed: bool,
    pub tab_title_changed: bool,
    pub pane_layout_changed: bool,
    pub broadcast_state_changed: bool,
}

/// Pure diff of two [`ChromeTabSnapshot`]s into the four booleans it
/// covers. See [`ChromeTabSnapshotDiff`] for the field-to-row mapping.
pub fn diff_tab_snapshots(
    prev: &ChromeTabSnapshot,
    current: &ChromeTabSnapshot,
) -> ChromeTabSnapshotDiff {
    ChromeTabSnapshotDiff {
        tab_set_changed: prev.tab_bar.tab_ids != current.tab_bar.tab_ids
            || prev.tab_bar.active_tab_id != current.tab_bar.active_tab_id,
        tab_title_changed: prev.tab_bar.tab_titles != current.tab_bar.tab_titles
            || prev.tab_bar.tab_bell_dots != current.tab_bar.tab_bell_dots,
        pane_layout_changed: prev.pane_ids != current.pane_ids
            || prev.zoomed_pane != current.zoomed_pane
            || prev.layout != current.layout,
        broadcast_state_changed: prev.broadcast_input != current.broadcast_input,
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
pub fn point_in_chrome_rects(
    pos: egui::Pos2,
    head_rects: Option<&[egui::Rect]>,
    border_rects: &[egui::Rect],
    toast_rects: &[egui::Rect],
) -> bool {
    let Some(head) = head_rects else { return true };
    head.iter().any(|r| r.contains(pos))
        || border_rects.iter().any(|r| r.contains(pos))
        || toast_rects.iter().any(|r| r.contains(pos))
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
        || inputs.hover_tooltip_active
        || inputs.search_overlay_safety == crate::gui::search::SearchOverlaySafety::TooltipMayEscape
}

#[cfg(test)]
mod tests {
    use super::{
        ChromeLayoutSample, ChromeSignals, ChromeTabSnapshot, DismissiblePresence,
        PaneForegroundOverlayInputs, TabBarSample, TabBellDot, WARMUP_FRAMES, decide_chrome_damage,
        diff_tab_snapshots, dismissible_presence_transitioned, is_chrome_warming_up,
        pane_forces_foreground_overlay_open, point_in_chrome_rects,
    };
    use crate::gui::panes::{PaneId, PaneIdGenerator};
    use crate::gui::search::SearchOverlaySafety;
    use crate::gui::tabs::TabId;
    use freminal_windowing::ChromeDamage;

    /// A `PaneId` distinct from [`PaneId::first`], for tests that need two
    /// different pane identities. `PaneId`'s inner field is private outside
    /// its module, so a second id must come from a generator.
    fn second_pane_id() -> PaneId {
        PaneIdGenerator::new(1).next_id()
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
        let setters: [(&str, Setter); 15] = [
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
            hover_tooltip_active: false,
            search_overlay_safety: SearchOverlaySafety::Bounded,
        }
    }

    #[test]
    fn nothing_open_and_bounded_search_does_not_force_open() {
        assert!(!pane_forces_foreground_overlay_open(no_overlay_inputs()));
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

        let variants: Vec<(&str, DismissiblePresence)> = vec![
            (
                "about",
                DismissiblePresence {
                    about: true,
                    ..base
                },
            ),
            (
                "welcome",
                DismissiblePresence {
                    welcome: true,
                    ..base
                },
            ),
            (
                "paste_dialog",
                DismissiblePresence {
                    paste_dialog: true,
                    ..base
                },
            ),
            (
                "broadcast_dialog",
                DismissiblePresence {
                    broadcast_dialog: true,
                    ..base
                },
            ),
            (
                "close_dialog",
                DismissiblePresence {
                    close_dialog: true,
                    ..base
                },
            ),
            (
                "save_layout_prompt",
                DismissiblePresence {
                    save_layout_prompt: true,
                    ..base
                },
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
                tab_bell_dots: vec![TabBellDot::Hidden],
            },
            pane_ids: vec![PaneId::first()],
            zoomed_pane: None,
            layout: ChromeLayoutSample::default(),
            broadcast_input: false,
        };
        let diff = diff_tab_snapshots(&snap, &snap.clone());
        assert!(!diff.tab_set_changed);
        assert!(!diff.tab_title_changed);
        assert!(!diff.pane_layout_changed);
        assert!(!diff.broadcast_state_changed);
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

        let sample = TabBarSample::sample(&tabs, TabTitlePolicy::Prefix, ": ");

        assert_eq!(sample.tab_ids.len(), 2);
        assert_eq!(sample.active_tab_id, Some(tabs.active_tab().id));
        assert_eq!(sample.tab_titles, ["title-0", "title-1"]);
        assert_eq!(
            sample.tab_bell_dots,
            [TabBellDot::Hidden, TabBellDot::Shown],
            "only the background tab shows its bell"
        );
    }

    #[test]
    fn tab_snapshot_diff_reports_a_bell_dot_as_a_label_change() {
        let prev = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                tab_bell_dots: vec![TabBellDot::Hidden, TabBellDot::Hidden],
                ..TabBarSample::default()
            },
            ..ChromeTabSnapshot::default()
        };
        let current = ChromeTabSnapshot {
            tab_bar: TabBarSample {
                tab_ids: vec![TabId::first(), TabId::offset(1)],
                tab_bell_dots: vec![TabBellDot::Hidden, TabBellDot::Shown],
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
        );
        let diff = diff_tab_snapshots(&snapshot_with(bars_on_top()), &snapshot_with(no_menu_bar));
        assert!(diff.pane_layout_changed);
    }

    #[test]
    fn showing_the_tab_bar_for_a_single_tab_is_reported() {
        let menu_bar_only = ChromeLayoutSample::of(
            Some(&[rect((0.0, 0.0), (800.0, 24.0))]),
            rect((0.0, 24.0), (800.0, 600.0)),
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
            )),
            &snapshot_with(ChromeLayoutSample::of(
                Some(&head),
                rect((0.0, 30.0), (800.0, 600.0)),
            )),
        );
        assert!(diff.pane_layout_changed);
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
        ));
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
        ));
    }

    // ── `is_chrome_interactive_at` wrapper decision ──
    //
    // `FreminalGui::is_chrome_interactive_at` (app_impl.rs) is
    //   `self.windows.get(&window_id).is_none_or(|win|
    //        point_in_chrome_rects(pos, win.published.chrome_head_rects(),
    //            win.published.chrome_border_rects(),
    //            win.published.chrome_toast_rects()))`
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
            window_present
                .is_none_or(|(head, border, toast)| point_in_chrome_rects(pos, head, border, toast))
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

    /// The 15 names `named_fields` must produce, in declaration order --
    /// pinned so a reordering (harmless for correctness, since consumers
    /// zip name with value pairwise) is at least a visible test diff.
    const EXPECTED_NAMES: [&str; 15] = [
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
        let setters: [(&str, Setter); 15] = [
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
