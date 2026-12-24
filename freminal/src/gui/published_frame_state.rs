// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The published-frame-state type: the home for
//! [`PerWindowState`](super::window::PerWindowState) fields that exist
//! purely to cross the frame boundary. See [`PublishedFrameState`]'s doc
//! for the full publish/read discipline.

use super::chrome_damage::ChromeSignals;
use super::panes::PaneId;
use super::pointer_motion::PaneHoverTargets;
use super::window::ResizeOverlayState;

/// The exact geometry and input-suppression state the out-of-frame
/// immediate PTY mouse-report path
/// (`terminal::pty_mouse_report`) needs for one pane.
///
/// Published once per frame from [`super::terminal::FreminalTerminalWidget::show`]
/// via `PaneRenderCache::pointer_report_inputs`: computed once, in
/// `show()`, lifted verbatim by `app_impl` immediately after `show()`
/// returns — never recomputed here or anywhere else, so this can never
/// silently drift from what `show()` actually drew/suppressed this frame.
///
/// This is also the sole source of a pane's published terminal-rect
/// origin: `terminal_rect.min` IS that origin, so
/// [`PublishedFrameState::pane_terminal_origin`] derives from this type's
/// `terminal_rect` rather than a second, parallel map (an earlier
/// design kept a second copy, which became redundant once this type
/// existed).
///
/// Unknown/unpublished (`PublishedFrameState::pane_pointer_report_inputs`
/// returns `None`) means "no immediate report can be sent for this pane" —
/// conservative on delivery. It never suppresses repaint scheduling, which
/// is a wholly separate axis (`App::pointer_motion_needs_repaint`).
// Mirrors `InputSuppressors`'s own allow (`terminal/widget.rs`) for the
// same reason: each bool field is a separate, independently-observed
// suppressor condition, and every combination is legal and meaningful —
// the correct use of bools per `freminal-state-representation`, not a
// state machine masquerading as bools.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PanePointerReportInputs {
    /// This pane's terminal content rect (post-gutter-inset), egui logical
    /// points, top-left origin — the exact rect the frame-time
    /// `Event::PointerMoved` handler tests `contains(pos)` against.
    pub(super) terminal_rect: egui::Rect,
    /// One character cell's logical size (width, height), egui points.
    pub(super) cell_size: egui::Vec2,
    /// `ctx.pixels_per_point()` as of this frame — needed to convert a
    /// logical-point offset into the physical-pixel coordinates
    /// `MouseEncoding::SgrPixels` (`?1016`) reports.
    pub(super) pixels_per_point: f32,
    /// Mirrors `InputSuppressors::modal_or_drag`.
    pub(super) modal_or_drag: bool,
    /// Mirrors `InputSuppressors::context_menu`.
    pub(super) context_menu: bool,
    /// Mirrors `InputSuppressors::search_overlay`.
    pub(super) search_overlay: bool,
    /// Mirrors `InputSuppressors::command_history`.
    pub(super) command_history: bool,
    /// Mirrors `InputSuppressors::scrollbar_drag`.
    pub(super) scrollbar_drag: bool,
    /// The scrollbar's exact hit rect (`terminal/widget.rs`'s
    /// `scrollbar_hit_rect` helper), egui logical points, `Some` only when
    /// the thumb actually rendered this frame (`ScrollbarOutcome::hit_rect`
    /// — see that field's doc for why a not-rendered scrollbar publishes
    /// `None` rather than a rect nothing can be hovering). The
    /// out-of-frame pointer-motion predicate compares this exact rect
    /// across the previous and current pointer position to decide whether
    /// motion crossed the scrollbar's hover boundary, replacing the old
    /// pane-wide `scroll_offset > 0` veto.
    pub(super) scrollbar_hit_rect: Option<egui::Rect>,
}

impl PanePointerReportInputs {
    /// Whether ANY suppressor is active — mirrors `InputSuppressors::any()`.
    pub(super) const fn any_suppressor(self) -> bool {
        self.modal_or_drag
            || self.context_menu
            || self.search_overlay
            || self.command_history
            || self.scrollbar_drag
    }
}

impl Default for PanePointerReportInputs {
    /// The "no frame has published yet" value: an empty rect and cell
    /// size, unity pixel scale, and no suppressors active. Never read
    /// directly as "safe to report" — callers must go through
    /// [`PublishedFrameState::pane_pointer_report_inputs`], which returns
    /// `None` until a real frame publishes, rather than this default.
    fn default() -> Self {
        Self {
            terminal_rect: egui::Rect::ZERO,
            cell_size: egui::Vec2::ZERO,
            pixels_per_point: 1.0,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        }
    }
}

/// State written during one [`App::update`](freminal_windowing::App::update)
/// call and read only from **outside** any frame.
///
/// This is the home for what were seven separate
/// [`PerWindowState`](super::window::PerWindowState) fields — the cached
/// menu/tab-bar, split-border and toast-pill rects, the cached central
/// content rect and gutter inset, the staged chrome signals, and the
/// resize-overlay HUD state. They had no collective name or enforced
/// invariant before this type; see `Documents/DESIGN_DECISIONS.md`,
/// "Orchestration Extraction" for the rationale. It is a
/// **wrapper, not a redesign**: every field keeps its pre-existing type,
/// including `chrome_head_rects`'s `Option<Vec<egui::Rect>>` — that
/// `None`/`Some(vec![])` distinction is semantic (no frame has rendered
/// yet, vs. one rendered and produced no head rects) and must not be
/// conflated with its two plain-`Vec` siblings.
///
/// # Publish discipline
///
/// Each field is written **at most once per successfully-completing
/// `App::update`**, at a fixed point in that function, and from nowhere
/// else — all seven fields unconditionally once that point is reached.
///
/// Reads happen **exclusively** from two predicates on `FreminalGui`:
/// `is_chrome_interactive_at` and `pointer_motion_needs_repaint`, both in
/// `app_impl.rs`, which `freminal-windowing` calls from its `CursorMoved`
/// pointer fast path (`freminal-windowing/src/event_loop.rs`, the
/// `WindowEvent::CursorMoved` arm) — a control path fully decoupled from
/// `update()`, running between frames rather than inside one.
///
/// Anchors in this doc comment are deliberately **function and branch names,
/// not line numbers**. `app_impl.rs` changes often enough that every line number cited here
/// had already drifted. Names survive that; numbers do not.
///
/// A value published this way is therefore **one frame stale by
/// construction, even in the best case**: a read may observe the exact same
/// snapshot across arbitrarily many pointer events between two frames, since
/// nothing re-publishes between them.
///
/// # Early-return staleness
///
/// All four of `App::update`'s early-return paths — settings-window
/// dispatch, dead-window cleanup, the last-tab-closes-the-window case, and
/// the no-active-pane bail-out — leave **every** field holding whatever the
/// last fully-completing `update()` left.
///
/// The decisive detail is ordering: the two paths that actually hold a
/// `PerWindowState` (last-tab-close and no-active-pane) both `return`
/// *before* chrome construction begins, which contains the earliest write
/// in this type (`chrome_head_rects`). Every other write site is later
/// still. So on both paths the `PerWindowState` —
/// and this type inside it — is reinserted into `self.windows` completely
/// untouched, layering an early-return staleness on top of the ordinary
/// one-frame staleness above. The other two paths are vacuous: the
/// settings window has no `PerWindowState` at all, and the dead-window
/// cleanup path found none to reinsert.
///
/// # Write ordering (load-bearing — do not collapse)
///
/// The three rect-publishing writes must keep firing in this relative
/// order, because [`super::chrome_damage::point_in_chrome_rects`]'s callers
/// rely on each being either freshly written or correctly still-stale by
/// the time they read it within the same frame:
///
/// 1. `chrome_head_rects` — published early, inside the menu/tab-bar
///    construction.
/// 2. `chrome_border_rects` — published inside the `central_body` closure,
///    or cleared there when no drag sensors were built that frame.
/// 3. `chrome_toast_rects` — pre-cleared, then republished if the toast
///    stack actually rendered, **after** `central_body` returns.
///
/// A caller that read `chrome_toast_rects` mid-`central_body` (before step
/// 3) would observe a value the current frame has not yet had the chance to
/// overwrite — reintroducing exactly the staleness class this discipline
/// exists to bound. Collapsing the order (e.g. publishing toast rects
/// before the border rects are known) would have the same effect.
#[derive(Debug, Default)]
pub(super) struct PublishedFrameState {
    /// The `CentralPanel` content rect captured on the most recent frame.
    /// Read by the out-of-frame pointer-motion predicates (which have no
    /// live `available_rect` to compute it from) and by the toast-rendering
    /// block, which renders outside `central_body`.
    cached_central_rect: Option<egui::Rect>,
    /// Menu-bar + tab-bar rects, captured every frame. `None` until the
    /// first frame renders — see the type doc for why this stays
    /// `Option<Vec<_>>` rather than unifying with its two siblings below.
    chrome_head_rects: Option<Vec<egui::Rect>>,
    /// Split-border drag-sensor rects, rebuilt every frame; explicitly
    /// cleared on frames that build no sensors (single pane / zoomed /
    /// overlay open).
    chrome_border_rects: Vec<egui::Rect>,
    /// The most recently laid-out toast pill hit-rects, appended whenever
    /// the app-level toast-rendering block actually runs `ToastStack::show`.
    chrome_toast_rects: Vec<egui::Rect>,
    /// How far from a chrome rect egui still reports a widget in it as
    /// hovered: the interaction radius of the style the last frame drew with.
    /// Published with the head rects, every frame, for the out-of-frame
    /// pointer-motion gate, which has no style to read it from.
    chrome_hover_reach: f32,
    /// The individual chrome-damage signals computed during the most recent
    /// `update()`, staged here because the final chrome-damage decision
    /// also needs a post-toast-render sample only available after
    /// `central_body` returns.
    pending_chrome_signals: ChromeSignals,
    /// Active resize-overlay HUD state, or `None` when no resize is in
    /// progress / the overlay has timed out.
    resize_overlay: Option<ResizeOverlayState>,
    /// Each live pane's pointer publication as of the most recent frame: its
    /// [`PanePointerReportInputs`] (the geometry and suppressor snapshot the
    /// out-of-frame immediate PTY mouse-report path reads, and the sole source
    /// of [`Self::pane_terminal_origin`]'s answer) and its [`PaneHoverTargets`]
    /// (the description of the hover-sensitive targets the pane's cursor-icon
    /// resolution used, which the out-of-frame pointer-motion gate consults).
    ///
    /// One entry per pane holds both, so the pointer-motion check reads a pane's
    /// geometry and hover targets with a single lookup, and the two can never
    /// be published for different sets of panes. Same rebuilt-every-frame,
    /// clear-before-republish discipline as `chrome_border_rects`: cleared once
    /// before the per-pane render loop begins, then republished for each
    /// still-live pane, so a pane closed since the last frame never leaves a
    /// stale entry behind.
    pane_pointer: std::collections::HashMap<PaneId, PanePointerPublication>,
}

/// Which part of a pane's area a position is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PaneAreaPart {
    /// The pane's terminal rect.
    Terminal,
    /// Part of the pane drawn outside its terminal rect (the command-block
    /// gutter strip, the scrollbar).
    Margin,
}

/// The pane a position is over, as [`PublishedFrameState::pane_at`] answers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PaneAreaHit {
    /// The pane.
    pub(super) pane_id: PaneId,
    /// The pane's published pointer geometry.
    pub(super) inputs: PanePointerReportInputs,
    /// Which part of the pane's area the position is in.
    pub(super) part: PaneAreaPart,
}

/// What one pane published for the out-of-frame pointer paths on the most
/// recent frame that rendered it. Either half may be absent: each is published
/// and cleared independently.
#[derive(Debug, Clone, Default)]
pub(super) struct PanePointerPublication {
    /// The geometry and suppressor snapshot, or `None` if none is published.
    report_inputs: Option<PanePointerReportInputs>,
    /// The hover-target description, or `None` if none is published.
    hover_targets: Option<PaneHoverTargets>,
}

impl PanePointerPublication {
    /// The published [`PanePointerReportInputs`], if any.
    pub(super) const fn report_inputs(&self) -> Option<PanePointerReportInputs> {
        self.report_inputs
    }

    /// The published [`PaneHoverTargets`], if any.
    pub(super) const fn hover_targets(&self) -> Option<&PaneHoverTargets> {
        self.hover_targets.as_ref()
    }

    /// Whether neither half is published.
    const fn is_empty(&self) -> bool {
        self.report_inputs.is_none() && self.hover_targets.is_none()
    }
}

impl PublishedFrameState {
    /// A fresh instance, matching the values a newly created window's
    /// `PerWindowState` needs before its first frame: no cached rects, no
    /// head rects yet, empty rect lists, default (all-false) chrome
    /// signals, and no resize overlay.
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// The `CentralPanel` content rect cached on the most recent frame,
    /// or `None` before the first one has rendered.
    pub(super) const fn cached_central_rect(&self) -> Option<egui::Rect> {
        self.cached_central_rect
    }

    /// Publish this frame's `CentralPanel` content rect.
    pub(super) const fn publish_cached_central_rect(&mut self, rect: egui::Rect) {
        self.cached_central_rect = Some(rect);
    }

    /// The menu-bar + tab-bar rects from the most recent frame, or
    /// `None` if no frame has rendered yet.
    pub(super) fn chrome_head_rects(&self) -> Option<&[egui::Rect]> {
        self.chrome_head_rects.as_deref()
    }

    /// Publish this frame's menu-bar + tab-bar rects.
    pub(super) fn publish_chrome_head_rects(&mut self, rects: Vec<egui::Rect>) {
        self.chrome_head_rects = Some(rects);
    }

    /// Publish how far from a chrome rect egui still reports a hover.
    pub(super) const fn publish_chrome_hover_reach(&mut self, reach: f32) {
        self.chrome_hover_reach = reach;
    }

    /// Whether a pointer at `pos` can hover chrome: inside any chrome rect
    /// grown by egui's hover reach, or anywhere while no frame has published
    /// the rects yet. The one answer the pointer-motion gate and the frame's
    /// damage decision both use, so they cannot disagree about whether the
    /// pointer has left the chrome.
    pub(super) fn pointer_over_chrome(&self, pos: egui::Pos2) -> bool {
        super::chrome_damage::point_in_chrome_rects(
            pos,
            self.chrome_head_rects(),
            self.chrome_border_rects(),
            self.chrome_toast_rects(),
            self.chrome_hover_reach,
        )
    }

    /// The split-border drag-sensor rects from the most recent frame.
    pub(super) fn chrome_border_rects(&self) -> &[egui::Rect] {
        &self.chrome_border_rects
    }

    /// Publish this frame's split-border drag-sensor rects.
    pub(super) fn publish_chrome_border_rects(&mut self, rects: Vec<egui::Rect>) {
        self.chrome_border_rects = rects;
    }

    /// Clear the split-border drag-sensor rects (no sensors were built this
    /// frame — single pane / zoomed / overlay open).
    pub(super) fn clear_chrome_border_rects(&mut self) {
        self.chrome_border_rects.clear();
    }

    /// The toast pill hit-rects from the most recent frame that ran
    /// `ToastStack::show`.
    pub(super) fn chrome_toast_rects(&self) -> &[egui::Rect] {
        &self.chrome_toast_rects
    }

    /// Publish this frame's toast pill hit-rects.
    pub(super) fn publish_chrome_toast_rects(&mut self, rects: Vec<egui::Rect>) {
        self.chrome_toast_rects = rects;
    }

    /// Pre-clear the toast pill hit-rects before deciding whether the toast
    /// stack actually renders this frame — see the type doc's write-ordering
    /// section for why this must happen unconditionally on every frame.
    pub(super) fn clear_chrome_toast_rects(&mut self) {
        self.chrome_toast_rects.clear();
    }

    /// The staged chrome-damage chrome signals from the most recent frame.
    pub(super) const fn pending_chrome_signals(&self) -> ChromeSignals {
        self.pending_chrome_signals
    }

    /// Publish this frame's staged chrome-damage chrome signals.
    pub(super) const fn publish_pending_chrome_signals(&mut self, signals: ChromeSignals) {
        self.pending_chrome_signals = signals;
    }

    /// The active resize-overlay HUD state, or `None` when no resize is in
    /// progress / the overlay has timed out.
    pub(super) const fn resize_overlay(&self) -> Option<ResizeOverlayState> {
        self.resize_overlay
    }

    /// Start (or refresh) the resize-overlay HUD for this frame.
    pub(super) const fn start_resize_overlay(&mut self, overlay: ResizeOverlayState) {
        self.resize_overlay = Some(overlay);
    }

    /// Clear the resize-overlay HUD (its linger window elapsed).
    pub(super) const fn clear_resize_overlay(&mut self) {
        self.resize_overlay = None;
    }

    /// The terminal-rect origin published for `pane_id` on the most recent
    /// frame that rendered it, or `None` if that pane has never published
    /// one (not yet rendered, or closed and never replaced this slot).
    ///
    /// Derived from [`Self::pane_pointer_report_inputs`]'s
    /// `terminal_rect.min` rather than a second, parallel map: a dedicated
    /// `pane_terminal_origins` map was tried first, but
    /// `PanePointerReportInputs` publishes the
    /// identical `terminal_rect` (whose `.min` corner IS this origin) every
    /// frame for the same pane, so the second map had no independent
    /// reader and only risked drifting from it. This getter now reads that
    /// single source of truth, converted from `egui::Pos2` via
    /// `geometry_interop::point_from_egui` — the crate's sanctioned
    /// egui-to-toolkit-neutral crossing point.
    ///
    /// Test-only: the cell-granular suppression check reads
    /// [`Self::pane_pointer_report_inputs`] directly, so this getter never gained a production caller. It is kept, compiled for tests
    /// only, because the round-trip tests below and in `terminal/widget.rs`
    /// use it to pin that the published `terminal_rect.min` is the pane's
    /// terminal origin. If a production reader ever needs the origin alone,
    /// drop the `cfg(test)` rather than adding a parallel accessor.
    #[cfg(test)]
    pub(super) fn pane_terminal_origin(
        &self,
        pane_id: PaneId,
    ) -> Option<freminal_common::geometry::Point> {
        self.pane_pointer_report_inputs(pane_id)
            .map(|inputs| super::geometry_interop::point_from_egui(inputs.terminal_rect.min))
    }

    /// The [`PanePointerReportInputs`] published for `pane_id` on the most
    /// recent frame that rendered it, or `None` if that pane has never
    /// published one (not yet rendered, or closed and never replaced this
    /// slot) — the "no immediate report" conservative default.
    pub(super) fn pane_pointer_report_inputs(
        &self,
        pane_id: PaneId,
    ) -> Option<PanePointerReportInputs> {
        self.pane_pointer
            .get(&pane_id)
            .and_then(PanePointerPublication::report_inputs)
    }

    /// The pane whose published area contains `pos`, with that pane's
    /// [`PanePointerReportInputs`] and which part of the area `pos` is in, or
    /// `None` when `pos` is over no pane (window chrome, a split border, or a
    /// pane that has not published yet).
    ///
    /// A pane's area is its terminal rect plus the parts of the pane drawn
    /// outside it: the command-block gutter strip and the scrollbar.
    /// Terminal rects do not overlap, but a margin can reach into a
    /// neighbouring pane's terminal rect (the scrollbar's hit rect extends
    /// past the pane's right edge). A pane whose terminal rect holds `pos`
    /// therefore always wins, and margins are consulted only when none does.
    /// Two margins holding the same position is not expected; if it happens
    /// the pane whose terminal rect starts leftmost, then topmost, is chosen,
    /// so the answer never depends on map iteration order.
    pub(super) fn pane_at(&self, pos: egui::Pos2) -> Option<PaneAreaHit> {
        let published = || {
            self.pane_pointer
                .iter()
                .filter_map(|(pane_id, publication)| {
                    publication
                        .report_inputs()
                        .map(|inputs| (*pane_id, publication, inputs))
                })
        };
        let (pane_id, inputs, part) = published()
            .find(|(_, _, inputs)| inputs.terminal_rect.contains(pos))
            .map(|(pane_id, _, inputs)| (pane_id, inputs, PaneAreaPart::Terminal))
            .or_else(|| {
                published()
                    .filter(|(_, publication, inputs)| {
                        inputs.scrollbar_hit_rect.is_some_and(|r| r.contains(pos))
                            || publication
                                .hover_targets()
                                .and_then(PaneHoverTargets::gutter_strip)
                                .is_some_and(|strip| {
                                    super::geometry_interop::rect_to_egui(strip).contains(pos)
                                })
                    })
                    .min_by(|(_, _, a), (_, _, b)| {
                        a.terminal_rect
                            .min
                            .x
                            .total_cmp(&b.terminal_rect.min.x)
                            .then(a.terminal_rect.min.y.total_cmp(&b.terminal_rect.min.y))
                    })
                    .map(|(pane_id, _, inputs)| (pane_id, inputs, PaneAreaPart::Margin))
            })?;
        Some(PaneAreaHit {
            pane_id,
            inputs,
            part,
        })
    }

    /// Everything `pane_id` published for the pointer paths, from one lookup:
    /// its [`PanePointerReportInputs`] and its [`PaneHoverTargets`]. `None`
    /// if the pane has published neither.
    pub(super) fn pane_pointer_publication(
        &self,
        pane_id: PaneId,
    ) -> Option<&PanePointerPublication> {
        self.pane_pointer.get(&pane_id)
    }

    /// Whether ANY live pane's most-recently-published `scrollbar_drag`
    /// suppressor is active.
    ///
    /// The out-of-frame pointer-motion repaint predicate cannot rely on
    /// only the currently-resolved pane's own flag: `handle_scrollbar`
    /// keeps tracking `primary_down()` and updating the offset regardless
    /// of which pane the pointer currently resolves to, so a drag started
    /// in one pane can continue while the pointer strays outside that
    /// pane's rect (or over no pane at all). Checking every published
    /// pane's flag, rather than one resolved pane's, is what makes the
    /// force unconditional the way an in-progress drag needs.
    pub(super) fn any_pane_scrollbar_dragging(&self) -> bool {
        self.pane_pointer
            .values()
            .filter_map(PanePointerPublication::report_inputs)
            .any(|inputs| inputs.scrollbar_drag)
    }

    /// Publish `pane_id`'s [`PanePointerReportInputs`] for this frame, as
    /// computed by `FreminalTerminalWidget::show` and recorded into that
    /// pane's `PaneRenderCache`.
    pub(super) fn publish_pane_pointer_report_inputs(
        &mut self,
        pane_id: PaneId,
        inputs: PanePointerReportInputs,
    ) {
        self.pane_pointer.entry(pane_id).or_default().report_inputs = Some(inputs);
    }

    /// The [`PaneHoverTargets`] published for `pane_id` on the most recent
    /// frame that rendered it, or `None` if that pane has never published
    /// any (not yet rendered, or closed).
    ///
    /// Test-only: the pointer-motion check reads the targets together with the
    /// pane's geometry through [`Self::pane_pointer_publication`], so this
    /// getter has no production caller. It stays, compiled for tests only,
    /// because the publish/clear tests below pin the targets alone.
    #[cfg(test)]
    pub(super) fn pane_hover_targets(&self, pane_id: PaneId) -> Option<&PaneHoverTargets> {
        self.pane_pointer
            .get(&pane_id)
            .and_then(PanePointerPublication::hover_targets)
    }

    /// Publish `pane_id`'s [`PaneHoverTargets`] for this frame, as filled in
    /// by `FreminalTerminalWidget::show` and recorded into that pane's
    /// `PaneRenderCache`.
    pub(super) fn publish_pane_hover_targets(
        &mut self,
        pane_id: PaneId,
        targets: &PaneHoverTargets,
    ) {
        self.pane_pointer.entry(pane_id).or_default().hover_targets = Some(targets.clone());
    }

    /// Clear every published [`PaneHoverTargets`]. Called once, before the
    /// per-pane render loop begins, alongside
    /// [`Self::clear_pane_pointer_report_inputs`], so a pane closed since the
    /// last frame does not leave a stale entry behind.
    pub(super) fn clear_pane_hover_targets(&mut self) {
        for publication in self.pane_pointer.values_mut() {
            publication.hover_targets = None;
        }
        self.pane_pointer
            .retain(|_, publication| !publication.is_empty());
    }

    /// Clear every published `PanePointerReportInputs`. Called once, before
    /// the per-pane render loop begins, so a pane closed since the last
    /// frame does not leave a stale entry behind.
    pub(super) fn clear_pane_pointer_report_inputs(&mut self) {
        for publication in self.pane_pointer.values_mut() {
            publication.report_inputs = None;
        }
        self.pane_pointer
            .retain(|_, publication| !publication.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::{PaneAreaHit, PaneAreaPart, PanePointerReportInputs, PublishedFrameState};
    use crate::gui::chrome_damage::ChromeSignals;
    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::pointer_motion::PaneHoverTargets;
    use crate::gui::window::ResizeOverlayState;

    fn rect(x: f32, y: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(10.0, 10.0))
    }

    fn overlay(cols: usize, rows: usize) -> ResizeOverlayState {
        ResizeOverlayState {
            size: (cols, rows),
            last_update: std::time::Instant::now(),
        }
    }

    /// Pin 1: a fresh instance matches what all three real construction
    /// sites initialise today.
    #[test]
    fn fresh_instance_has_documented_initial_values() {
        let state = PublishedFrameState::new();
        assert_eq!(state.cached_central_rect(), None);
        assert_eq!(state.chrome_head_rects(), None);
        assert_eq!(state.chrome_border_rects(), []);
        assert_eq!(state.chrome_toast_rects(), []);
        assert_eq!(state.pending_chrome_signals(), ChromeSignals::default());
        assert!(state.resize_overlay().is_none());
    }

    /// `Default` agrees with `new()` (both are the "before the first frame"
    /// state).
    #[test]
    fn default_matches_new() {
        let default_state = PublishedFrameState::default();
        let new_state = PublishedFrameState::new();
        assert_eq!(
            default_state.cached_central_rect(),
            new_state.cached_central_rect()
        );
        assert_eq!(
            default_state.chrome_head_rects(),
            new_state.chrome_head_rects()
        );
    }

    /// Pin 2: publishing then reading returns exactly what was published.
    #[test]
    fn publish_then_read_round_trips() {
        let mut state = PublishedFrameState::new();

        let central = rect(1.0, 2.0);
        state.publish_cached_central_rect(central);
        assert_eq!(state.cached_central_rect(), Some(central));

        let head = vec![rect(0.0, 0.0), rect(0.0, 20.0)];
        state.publish_chrome_head_rects(head.clone());
        assert_eq!(state.chrome_head_rects(), Some(head.as_slice()));

        let border = vec![rect(50.0, 0.0)];
        state.publish_chrome_border_rects(border.clone());
        assert_eq!(state.chrome_border_rects(), border.as_slice());

        let toast = vec![rect(100.0, 0.0)];
        state.publish_chrome_toast_rects(toast.clone());
        assert_eq!(state.chrome_toast_rects(), toast.as_slice());

        let signals = ChromeSignals {
            any_overlay_open: true,
            bell_active: true,
            ..ChromeSignals::default()
        };
        state.publish_pending_chrome_signals(signals);
        assert_eq!(state.pending_chrome_signals(), signals);

        let hud = overlay(80, 24);
        state.start_resize_overlay(hud);
        let read_back = state
            .resize_overlay()
            .expect("resize overlay was just published");
        assert_eq!(read_back.size, hud.size);
        assert_eq!(read_back.last_update, hud.last_update);
    }

    /// Pin 3: the invariant this type exists to carry. A frame that
    /// early-returns, or completes only partially, leaves every field it
    /// did not write holding the previous frame's value for the next
    /// out-of-frame read.
    #[test]
    fn frame_that_does_not_write_a_field_leaves_the_previous_value() {
        let mut state = PublishedFrameState::new();

        // "Frame 1" fully completes and publishes real values.
        let central = rect(5.0, 5.0);
        state.publish_cached_central_rect(central);
        state.publish_chrome_head_rects(vec![rect(0.0, 0.0)]);
        state.publish_chrome_border_rects(vec![rect(10.0, 10.0)]);
        state.publish_chrome_toast_rects(vec![rect(20.0, 20.0)]);
        let signals = ChromeSignals {
            active_pane_changed: true,
            ..ChromeSignals::default()
        };
        state.publish_pending_chrome_signals(signals);
        let hud = overlay(120, 40);
        state.start_resize_overlay(hud);

        // "Frame 2" is a synthetic partial write — it does not correspond
        // to any real `update()` frame today (every field is written
        // unconditionally once chrome construction begins), but an
        // early-return path (settings-window dispatch, dead-window
        // cleanup, no-active-pane) leaves every field untouched, and this
        // is the general form of that: a frame that writes SOME fields but
        // not others must still leave the rest holding the previous
        // frame's value. This is also what makes this test falsifiable —
        // asserting after a frame that wrote nothing would hold for any
        // struct with plain getters and could not fail.
        state.publish_cached_central_rect(rect(6.0, 6.0));
        state.publish_chrome_border_rects(vec![rect(11.0, 11.0)]);

        // Frame 2's writes landed...
        assert_eq!(state.cached_central_rect(), Some(rect(6.0, 6.0)));
        assert_eq!(state.chrome_border_rects(), [rect(11.0, 11.0)].as_slice());

        // ...and every field frame 2 did NOT write still holds frame 1's
        // value, including `chrome_head_rects` — the reason it is `Option`
        // rather than a plain `Vec` (see the type's doc comment) is exactly
        // so a field that has never been written is distinguishable from
        // one written and empty.
        assert_eq!(state.chrome_head_rects(), Some([rect(0.0, 0.0)].as_slice()));
        assert_eq!(state.chrome_toast_rects(), [rect(20.0, 20.0)].as_slice());
        assert_eq!(state.pending_chrome_signals(), signals);
        let read_back = state
            .resize_overlay()
            .expect("resize overlay survives a frame that does not touch it");
        assert_eq!(read_back.size, hud.size);
    }

    /// Pin 4a: `chrome_border_rects`'s real clear-then-write pattern
    /// (the publish/clear branch pair inside `central_body`) — a write after a
    /// clear leaves exactly
    /// the written rects, not the union of both.
    #[test]
    fn chrome_border_rects_clear_then_write() {
        let mut state = PublishedFrameState::new();
        state.publish_chrome_border_rects(vec![rect(0.0, 0.0)]);

        state.clear_chrome_border_rects();
        assert_eq!(state.chrome_border_rects(), []);

        let fresh = vec![rect(30.0, 30.0)];
        state.publish_chrome_border_rects(fresh.clone());
        assert_eq!(state.chrome_border_rects(), fresh.as_slice());
    }

    /// Pin 4b: a clear with no subsequent write (the "no sensors built this
    /// frame" branch) leaves the field empty, NOT holding the previous
    /// frame's rects.
    #[test]
    fn chrome_border_rects_clear_with_no_write_stays_empty() {
        let mut state = PublishedFrameState::new();
        state.publish_chrome_border_rects(vec![rect(0.0, 0.0), rect(5.0, 5.0)]);

        state.clear_chrome_border_rects();

        assert_eq!(state.chrome_border_rects(), []);
    }

    /// Pin 4c: `chrome_toast_rects`'s real pre-clear-then-write pattern
    /// (the pre-clear before the toast pass, then the publish after it) — same
    /// shape as the border rects, kept as
    /// a separate test since it is a structurally distinct field (its own
    /// dedicated slot, not shared with `chrome_border_rects`).
    #[test]
    fn chrome_toast_rects_pre_clear_then_write() {
        let mut state = PublishedFrameState::new();
        state.publish_chrome_toast_rects(vec![rect(0.0, 0.0)]);

        state.clear_chrome_toast_rects();
        assert_eq!(state.chrome_toast_rects(), []);

        let fresh = vec![rect(40.0, 40.0)];
        state.publish_chrome_toast_rects(fresh.clone());
        assert_eq!(state.chrome_toast_rects(), fresh.as_slice());
    }

    /// Pin 4d: pre-clearing `chrome_toast_rects` with no subsequent write
    /// (the toast stack was empty this frame) leaves it empty rather than
    /// stale — this is the exact bug the type's doc references (a stale
    /// non-empty stack permanently forcing chrome-interactive over a
    /// now-vacated region).
    #[test]
    fn chrome_toast_rects_pre_clear_with_no_write_stays_empty() {
        let mut state = PublishedFrameState::new();
        state.publish_chrome_toast_rects(vec![rect(0.0, 0.0), rect(1.0, 1.0)]);

        state.clear_chrome_toast_rects();

        assert_eq!(state.chrome_toast_rects(), []);
    }

    /// Pin 5: `chrome_head_rects`'s `None` vs `Some(vec![])` distinction is
    /// preserved — these are different states (no frame yet, vs. a frame
    /// that built no head rects) and must not be conflated.
    #[test]
    fn chrome_head_rects_none_and_some_empty_are_distinct() {
        let mut state = PublishedFrameState::new();
        assert_eq!(state.chrome_head_rects(), None);

        state.publish_chrome_head_rects(Vec::new());
        assert_eq!(state.chrome_head_rects(), Some([].as_slice()));
        assert_ne!(state.chrome_head_rects(), None);
    }

    /// The resize-overlay clear path (on linger timeout).
    #[test]
    fn resize_overlay_start_then_clear() {
        let mut state = PublishedFrameState::new();
        state.start_resize_overlay(overlay(80, 24));
        assert!(state.resize_overlay().is_some());

        state.clear_resize_overlay();
        assert!(state.resize_overlay().is_none());
    }

    /// A fresh instance has no published terminal-rect origin (no pane has
    /// rendered yet, so `pane_pointer_report_inputs` has nothing to derive
    /// from).
    #[test]
    fn fresh_instance_has_no_pane_terminal_origins() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        let state = PublishedFrameState::new();
        assert_eq!(state.pane_terminal_origin(pane), None);
    }

    // ── `PanePointerReportInputs` / its publish discipline ──

    /// No suppressor active — the common case in these tests.
    fn report_inputs_clean() -> PanePointerReportInputs {
        PanePointerReportInputs {
            terminal_rect: rect(1.0, 2.0),
            cell_size: egui::vec2(8.0, 16.0),
            pixels_per_point: 1.5,
            modal_or_drag: false,
            context_menu: false,
            search_overlay: false,
            command_history: false,
            scrollbar_drag: false,
            scrollbar_hit_rect: None,
        }
    }

    /// Same geometry as [`report_inputs_clean`], but with `modal_or_drag`
    /// active — used where a test specifically needs a suppressed pane.
    fn report_inputs_with_modal_or_drag() -> PanePointerReportInputs {
        PanePointerReportInputs {
            modal_or_drag: true,
            ..report_inputs_clean()
        }
    }

    #[test]
    fn any_suppressor_is_true_iff_any_field_is_true() {
        assert!(!PanePointerReportInputs::default().any_suppressor());
        assert!(report_inputs_with_modal_or_drag().any_suppressor());
        assert!(!report_inputs_clean().any_suppressor());

        assert!(
            PanePointerReportInputs {
                scrollbar_drag: true,
                ..report_inputs_clean()
            }
            .any_suppressor()
        );
    }

    // ── `scrollbar_hit_rect` ────────────────────────────────

    #[test]
    fn scrollbar_hit_rect_defaults_to_none() {
        assert_eq!(PanePointerReportInputs::default().scrollbar_hit_rect, None);
        assert_eq!(report_inputs_clean().scrollbar_hit_rect, None);
    }

    #[test]
    fn scrollbar_hit_rect_round_trips_when_published() {
        let hit_rect = rect(90.0, 0.0);
        let inputs = PanePointerReportInputs {
            scrollbar_hit_rect: Some(hit_rect),
            ..report_inputs_clean()
        };
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        state.publish_pane_pointer_report_inputs(pane, inputs);

        assert_eq!(
            state
                .pane_pointer_report_inputs(pane)
                .and_then(|i| i.scrollbar_hit_rect),
            Some(hit_rect)
        );
    }

    // ── `pane_terminal_origin`, derived from `pane_pointer_report_inputs`
    // (formerly a parallel `pane_terminal_origins` map) ──────────────────────

    /// Publishing a pane's `PanePointerReportInputs` makes
    /// `pane_terminal_origin` return exactly `terminal_rect.min` (converted
    /// to the toolkit-neutral `Point`), and does not affect another pane's
    /// (never-published) slot.
    #[test]
    fn pane_terminal_origin_is_derived_and_keyed_per_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();

        let inputs_a = PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_size(
                egui::pos2(12.0, 34.0),
                egui::vec2(10.0, 10.0),
            ),
            ..report_inputs_clean()
        };
        state.publish_pane_pointer_report_inputs(pane_a, inputs_a);

        assert_eq!(
            state.pane_terminal_origin(pane_a),
            Some(freminal_common::geometry::point(12.0, 34.0))
        );
        assert_eq!(state.pane_terminal_origin(pane_b), None);
    }

    /// Pin: the exact per-frame lifecycle documented on
    /// `pane_pointer_report_inputs` — `clear_pane_pointer_report_inputs`
    /// (called once before the per-pane loop) followed by one
    /// `publish_pane_pointer_report_inputs` per still-live pane — must NOT
    /// leave a closed pane's stale origin behind, now that
    /// `pane_terminal_origin` derives from that same map.
    #[test]
    fn pane_terminal_origin_clear_then_republish_drops_closed_panes() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();

        // "Frame 1": both panes are live and publish an origin.
        let first_geometry_for_pane_a = PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_size(egui::pos2(1.0, 1.0), egui::vec2(10.0, 10.0)),
            ..report_inputs_clean()
        };
        let first_geometry_for_pane_b = PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_size(egui::pos2(2.0, 2.0), egui::vec2(10.0, 10.0)),
            ..report_inputs_clean()
        };
        state.publish_pane_pointer_report_inputs(pane_a, first_geometry_for_pane_a);
        state.publish_pane_pointer_report_inputs(pane_b, first_geometry_for_pane_b);
        assert!(state.pane_terminal_origin(pane_a).is_some());
        assert!(state.pane_terminal_origin(pane_b).is_some());

        // "Frame 2": pane_b was closed. The per-pane loop clears the whole
        // map first, then republishes only the panes still in that frame's
        // `pane_layout` — here, only pane_a.
        state.clear_pane_pointer_report_inputs();
        let updated_geometry_for_pane_a = PanePointerReportInputs {
            terminal_rect: egui::Rect::from_min_size(egui::pos2(9.0, 9.0), egui::vec2(10.0, 10.0)),
            ..report_inputs_clean()
        };
        state.publish_pane_pointer_report_inputs(pane_a, updated_geometry_for_pane_a);

        assert_eq!(
            state.pane_terminal_origin(pane_a),
            Some(freminal_common::geometry::point(9.0, 9.0))
        );
        assert_eq!(
            state.pane_terminal_origin(pane_b),
            None,
            "a closed pane's stale origin must not survive the clear"
        );
    }

    #[test]
    fn fresh_instance_has_no_pane_pointer_report_inputs() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        let state = PublishedFrameState::new();
        assert_eq!(state.pane_pointer_report_inputs(pane), None);
    }

    #[test]
    fn pane_pointer_report_inputs_publish_then_read_is_keyed_per_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();

        let inputs_a = report_inputs_clean();
        state.publish_pane_pointer_report_inputs(pane_a, inputs_a);

        assert_eq!(state.pane_pointer_report_inputs(pane_a), Some(inputs_a));
        assert_eq!(state.pane_pointer_report_inputs(pane_b), None);
    }

    #[test]
    fn pane_pointer_report_inputs_clear_then_republish_drops_closed_panes() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();

        state.publish_pane_pointer_report_inputs(pane_a, report_inputs_clean());
        state.publish_pane_pointer_report_inputs(pane_b, report_inputs_clean());
        assert!(state.pane_pointer_report_inputs(pane_a).is_some());
        assert!(state.pane_pointer_report_inputs(pane_b).is_some());

        state.clear_pane_pointer_report_inputs();
        let new_inputs_a = report_inputs_with_modal_or_drag();
        state.publish_pane_pointer_report_inputs(pane_a, new_inputs_a);

        assert_eq!(state.pane_pointer_report_inputs(pane_a), Some(new_inputs_a));
        assert_eq!(
            state.pane_pointer_report_inputs(pane_b),
            None,
            "a closed pane's stale pointer-report inputs must not survive the clear"
        );
    }

    #[test]
    fn pane_at_resolves_the_pane_whose_terminal_rect_holds_the_position() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        let mut inputs_a = report_inputs_clean();
        inputs_a.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(50.0, 100.0));
        let mut inputs_b = report_inputs_clean();
        inputs_b.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(50.0, 30.0), egui::pos2(100.0, 100.0));
        state.publish_pane_pointer_report_inputs(pane_a, inputs_a);
        state.publish_pane_pointer_report_inputs(pane_b, inputs_b);

        assert_eq!(
            state.pane_at(egui::pos2(10.0, 60.0)),
            Some(PaneAreaHit {
                pane_id: pane_a,
                inputs: inputs_a,
                part: PaneAreaPart::Terminal,
            })
        );
        assert_eq!(
            state.pane_at(egui::pos2(80.0, 60.0)),
            Some(PaneAreaHit {
                pane_id: pane_b,
                inputs: inputs_b,
                part: PaneAreaPart::Terminal,
            })
        );
        // Over the tab bar: no pane.
        assert_eq!(state.pane_at(egui::pos2(10.0, 10.0)), None);
    }

    #[test]
    fn pane_at_counts_the_gutter_strip_and_scrollbar_as_the_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        let mut inputs = report_inputs_clean();
        inputs.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(20.0, 30.0), egui::pos2(90.0, 100.0));
        inputs.scrollbar_hit_rect = Some(egui::Rect::from_min_max(
            egui::pos2(90.0, 30.0),
            egui::pos2(100.0, 100.0),
        ));
        state.publish_pane_pointer_report_inputs(pane, inputs);
        let mut targets = PaneHoverTargets::default();
        targets.refresh(
            Some(freminal_common::geometry::Rect::from_min_max(
                freminal_common::geometry::point(0.0, 30.0),
                freminal_common::geometry::point(19.0, 100.0),
            )),
            std::iter::empty(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
        );
        state.publish_pane_hover_targets(pane, &targets);

        let part = |x: f32| state.pane_at(egui::pos2(x, 60.0)).map(|hit| hit.part);
        assert_eq!(part(5.0), Some(PaneAreaPart::Margin), "gutter strip");
        assert_eq!(part(95.0), Some(PaneAreaPart::Margin), "scrollbar");
        assert_eq!(part(50.0), Some(PaneAreaPart::Terminal));
        assert_eq!(state.pane_at(egui::pos2(5.0, 10.0)), None, "above the pane");
    }

    #[test]
    fn pane_at_prefers_a_terminal_rect_over_another_panes_overlapping_margin() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        // A's scrollbar hit rect reaches 10 points into B's terminal rect.
        let mut inputs_a = report_inputs_clean();
        inputs_a.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(50.0, 100.0));
        inputs_a.scrollbar_hit_rect = Some(egui::Rect::from_min_max(
            egui::pos2(45.0, 30.0),
            egui::pos2(60.0, 100.0),
        ));
        let mut inputs_b = report_inputs_clean();
        inputs_b.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(50.0, 30.0), egui::pos2(100.0, 100.0));

        for b_first in [false, true] {
            let mut state = PublishedFrameState::new();
            if b_first {
                state.publish_pane_pointer_report_inputs(pane_b, inputs_b);
                state.publish_pane_pointer_report_inputs(pane_a, inputs_a);
            } else {
                state.publish_pane_pointer_report_inputs(pane_a, inputs_a);
                state.publish_pane_pointer_report_inputs(pane_b, inputs_b);
            }
            assert_eq!(
                state.pane_at(egui::pos2(55.0, 60.0)),
                Some(PaneAreaHit {
                    pane_id: pane_b,
                    inputs: inputs_b,
                    part: PaneAreaPart::Terminal,
                }),
                "b_first = {b_first}"
            );
            // Still in A's scrollbar, outside B's terminal rect.
            assert_eq!(
                state.pane_at(egui::pos2(47.0, 60.0)).map(|hit| hit.pane_id),
                Some(pane_a)
            );
        }
    }

    #[test]
    fn pane_at_resolves_two_overlapping_margins_to_the_leftmost_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut inputs_a = report_inputs_clean();
        inputs_a.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(40.0, 100.0));
        inputs_a.scrollbar_hit_rect = Some(egui::Rect::from_min_max(
            egui::pos2(40.0, 30.0),
            egui::pos2(60.0, 100.0),
        ));
        let mut inputs_b = report_inputs_clean();
        inputs_b.terminal_rect =
            egui::Rect::from_min_max(egui::pos2(70.0, 30.0), egui::pos2(100.0, 100.0));
        inputs_b.scrollbar_hit_rect = Some(egui::Rect::from_min_max(
            egui::pos2(50.0, 30.0),
            egui::pos2(70.0, 100.0),
        ));

        for b_first in [false, true] {
            let mut state = PublishedFrameState::new();
            if b_first {
                state.publish_pane_pointer_report_inputs(pane_b, inputs_b);
                state.publish_pane_pointer_report_inputs(pane_a, inputs_a);
            } else {
                state.publish_pane_pointer_report_inputs(pane_a, inputs_a);
                state.publish_pane_pointer_report_inputs(pane_b, inputs_b);
            }
            assert_eq!(
                state.pane_at(egui::pos2(55.0, 60.0)).map(|hit| hit.pane_id),
                Some(pane_a),
                "b_first = {b_first}"
            );
        }
    }

    // ── `pane_hover_targets` ────────────────────────────────

    fn hover_targets_with_strip() -> PaneHoverTargets {
        let mut targets = PaneHoverTargets::default();
        targets.refresh(
            Some(freminal_common::geometry::Rect::from_min_max(
                freminal_common::geometry::point(0.0, 0.0),
                freminal_common::geometry::point(10.0, 100.0),
            )),
            std::iter::empty(),
            freminal_common::buffer_states::pointer_shape::PointerShape::Default,
        );
        targets
    }

    #[test]
    fn fresh_instance_has_no_pane_hover_targets() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        assert_eq!(PublishedFrameState::new().pane_hover_targets(pane), None);
    }

    #[test]
    fn pane_hover_targets_publish_then_read_is_keyed_per_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        let targets = hover_targets_with_strip();
        state.publish_pane_hover_targets(pane_a, &targets);

        assert_eq!(state.pane_hover_targets(pane_a), Some(&targets));
        assert_eq!(state.pane_hover_targets(pane_b), None);
    }

    #[test]
    fn pane_hover_targets_clear_then_republish_drops_closed_panes() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        let targets = hover_targets_with_strip();
        state.publish_pane_hover_targets(pane_a, &targets);
        state.publish_pane_hover_targets(pane_b, &targets);

        state.clear_pane_hover_targets();
        state.publish_pane_hover_targets(pane_a, &PaneHoverTargets::default());

        assert_eq!(
            state.pane_hover_targets(pane_a),
            Some(&PaneHoverTargets::default())
        );
        assert_eq!(
            state.pane_hover_targets(pane_b),
            None,
            "a closed pane's stale hover targets must not survive the clear"
        );
    }

    // ── `pane_pointer_publication`: one lookup for both halves ───────────

    /// The combined lookup returns exactly what the two separate getters
    /// return, for a pane with both halves, one half, and neither.
    #[test]
    fn the_combined_lookup_agrees_with_the_separate_getters() {
        let mut id_gen = PaneIdGenerator::new(0);
        let (both, geometry_only, targets_only, neither) = (
            id_gen.next_id(),
            id_gen.next_id(),
            id_gen.next_id(),
            id_gen.next_id(),
        );
        let mut state = PublishedFrameState::new();
        let targets = hover_targets_with_strip();
        state.publish_pane_pointer_report_inputs(both, report_inputs_clean());
        state.publish_pane_hover_targets(both, &targets);
        state.publish_pane_pointer_report_inputs(geometry_only, report_inputs_clean());
        state.publish_pane_hover_targets(targets_only, &targets);

        for pane in [both, geometry_only, targets_only, neither] {
            let combined = state.pane_pointer_publication(pane);
            assert_eq!(
                combined.and_then(super::PanePointerPublication::report_inputs),
                state.pane_pointer_report_inputs(pane)
            );
            assert_eq!(
                combined.and_then(super::PanePointerPublication::hover_targets),
                state.pane_hover_targets(pane)
            );
        }
        assert!(state.pane_pointer_publication(neither).is_none());
        assert_eq!(
            state
                .pane_pointer_publication(both)
                .and_then(super::PanePointerPublication::hover_targets),
            Some(&targets)
        );
    }

    /// Clearing one half leaves the other, and a pane with neither half left
    /// has no entry, so a closed pane cannot linger.
    #[test]
    fn clearing_one_half_keeps_the_other_and_clearing_both_drops_the_pane() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        let targets = hover_targets_with_strip();
        state.publish_pane_pointer_report_inputs(pane, report_inputs_clean());
        state.publish_pane_hover_targets(pane, &targets);

        state.clear_pane_hover_targets();
        let publication = state.pane_pointer_publication(pane).expect("geometry kept");
        assert_eq!(publication.report_inputs(), Some(report_inputs_clean()));
        assert_eq!(publication.hover_targets(), None);

        state.publish_pane_hover_targets(pane, &targets);
        state.clear_pane_pointer_report_inputs();
        let publication = state.pane_pointer_publication(pane).expect("targets kept");
        assert_eq!(publication.report_inputs(), None);
        assert_eq!(publication.hover_targets(), Some(&targets));
        assert!(!state.any_pane_scrollbar_dragging());

        state.clear_pane_hover_targets();
        assert!(state.pane_pointer_publication(pane).is_none());
    }

    // ── `any_pane_scrollbar_dragging` ───────────────────────

    #[test]
    fn any_pane_scrollbar_dragging_false_when_nothing_published() {
        assert!(!PublishedFrameState::new().any_pane_scrollbar_dragging());
    }

    #[test]
    fn any_pane_scrollbar_dragging_false_when_no_pane_is_dragging() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        state.publish_pane_pointer_report_inputs(pane_a, report_inputs_clean());
        assert!(!state.any_pane_scrollbar_dragging());
    }

    #[test]
    fn any_pane_scrollbar_dragging_true_when_one_pane_is_dragging() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let pane_b = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        state.publish_pane_pointer_report_inputs(pane_a, report_inputs_clean());
        state.publish_pane_pointer_report_inputs(
            pane_b,
            PanePointerReportInputs {
                scrollbar_drag: true,
                ..report_inputs_clean()
            },
        );
        assert!(state.any_pane_scrollbar_dragging());
    }

    #[test]
    fn any_pane_scrollbar_dragging_forgets_a_closed_panes_drag_after_clear() {
        let mut id_gen = PaneIdGenerator::new(0);
        let pane_a = id_gen.next_id();
        let mut state = PublishedFrameState::new();
        state.publish_pane_pointer_report_inputs(
            pane_a,
            PanePointerReportInputs {
                scrollbar_drag: true,
                ..report_inputs_clean()
            },
        );
        assert!(state.any_pane_scrollbar_dragging());

        state.clear_pane_pointer_report_inputs();
        assert!(!state.any_pane_scrollbar_dragging());
    }
}
