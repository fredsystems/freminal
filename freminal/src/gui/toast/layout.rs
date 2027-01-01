// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Toast measurement, anchoring and layout: turns measured toasts into the
//! GPU-facing pill quads, text runs and hit rects (see [`layout_toasts`]).
//!
//! The shared input types live in [`super::input`]; the button row's own
//! geometry and fills live in [`super::buttons`].

use std::time::Instant;

use super::buttons::{
    BUTTON_PAD_X_PTS, BUTTON_TOP_GAP_PTS, ButtonPaint, ButtonTint, MAX_BUTTON_WIDTH_PTS,
    button_flow, button_row_width, layout_buttons, lighten,
};
use super::input::{ToastButtonInput, ToastLayoutInput, ToastLayoutMetrics, text_block_height};
use super::{ToastKind, ToastMeasureSizes, ToastPosition, ToastReach, ToastStack};
use crate::gui::WindowId;
use crate::gui::font_manager::FontManager;
use crate::gui::icons::ChromeIcon;
use crate::gui::panes::PaneId;
use crate::gui::renderer::{
    ToastQuad, ToastRenderState, ToastTextMetrics, ToastTextRenderer, ToastTextRun,
};

// ---------------------------------------------------------------------------
//  Owned-renderer layout model
// ---------------------------------------------------------------------------
//
// The types and function below turn a list of toasts (plus their measured
// text and per-toast animation phase) into the GPU-facing draw data for the
// fully-owned toast renderer (`super::renderer::toast_pass` /
// `toast_text_pass`): one `ToastQuad` per pill and a handful of
// `ToastTextRun`s (icon/label/detail) per toast, laid out and animated in
// the *same* pass so the pill and its text can never drift apart. Hit
// rectangles for hover/dismiss are also computed here, in logical points
// (egui's own coordinate space), so [`ToastStack::show`] can hit-test
// pointer input against them without recomputing geometry.
//
// `layout_toasts` and the geometry helpers it uses are pure and GL-free — no
// `FontManager`, no `glow::Context` — so they are unit-testable with
// synthesized `ToastTextMetrics`. The measuring half of this module
// (`fit_text`, `measure_buttons`, [`ToastStack::measure_inputs`]) is not
// pure: it shapes text through the main-thread `FontManager`, though it
// still touches no GL. [`ToastStack::show`] measures/shapes text on the
// main thread, calls `layout_toasts`, and hands the resulting
// `ToastQuad`/`ToastTextRun` data to a single `PaintCallback`.

/// Inner padding between a pill's edge and its content, logical points.
const PILL_PAD_X_PTS: f32 = 14.0;
/// Inner padding between a pill's top/bottom edge and its content, logical points.
const PILL_PAD_Y_PTS: f32 = 10.0;
/// Gap between the icon glyph and the label/detail column, logical points.
const ICON_LABEL_GAP_PTS: f32 = 8.0;
/// Gap between the label/detail column and the dismiss button, logical points.
const LABEL_CLOSE_GAP_PTS: f32 = 8.0;
/// Side length of the (square) dismiss button, logical points.
const CLOSE_SIZE_PTS: f32 = 18.0;
/// Vertical gap between successive toasts in the stack, logical points.
const TOAST_STACK_GAP_PTS: f32 = 8.0;
/// Gap between the label line and the detail line, logical points.
const DETAIL_GAP_PTS: f32 = 4.0;
/// Maximum pill width, logical points. Content wider than this clamps.
const MAX_PILL_WIDTH_PTS: f32 = 360.0;
/// The most lines an error toast's detail takes; the last ends in an ellipsis
/// if there is more. An error usually ends in what the user needs to act on (a
/// path, a reason), so it wraps rather than being cut to one line.
///
/// A program in the terminal chooses some of this text: a notification it marks
/// critical is drawn as an error. The limit is what stops such a program, or a
/// long log, from covering the window.
const MAX_ERROR_DETAIL_LINES: usize = 6;
/// The most chars of toast text measured for each line it may take.
///
/// Text is measured every frame, and a program in the terminal can send a
/// megabyte of it, so the work must not follow its length. A line is under
/// [`MAX_PILL_WIDTH_PTS`] wide, which 128 of even the narrowest letters overflow,
/// so ordinary text is never cut short of the line. Text with several combining
/// marks on every letter can be.
const MAX_MEASURED_CHARS_PER_LINE: usize = 128;
/// The most chars of the source text read for each char measured. Whitespace
/// runs collapse to one space, so an indented log needs more than one; text
/// that is nearly all whitespace is cut early.
const MAX_SCANNED_PER_MEASURED_CHAR: usize = 8;
/// Minimum pill height, logical points, regardless of content.
const MIN_PILL_HEIGHT_PTS: f32 = 40.0;
/// Floor applied to the theme's `menu_corner_radius`, logical points.
const MIN_CORNER_RADIUS_PTS: f32 = 8.0;
/// Inset from the window's right edge to the stack's right edge, logical points.
const STACK_RIGHT_INSET_PTS: f32 = 12.0;
/// Inset from the window's top edge to the stack's first toast, logical points.
const STACK_TOP_INSET_PTS: f32 = 44.0;

/// Geometry inputs to [`layout_toasts`], in LOGICAL points (egui's own
/// coordinate space — the same space `ctx.content_rect()` and pane layout
/// rects live in).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ToastGeometry {
    /// The central-panel content rect — the terminal area, i.e. the window
    /// *minus* the menu/tab chrome (it is
    /// `win.published.cached_central_rect()`). This is deliberately not the
    /// full OS-window rect: toasts anchor within the
    /// content area so they never overlap chrome, and a future
    /// [`ToastPosition::WindowCentered`] caller centers within this content
    /// rect, not the whole window.
    pub content_rect: egui::Rect,
    /// The currently-active pane's rect, if known. Consulted only by
    /// [`ToastPosition::PaneCentered`].
    pub active_pane_rect: Option<egui::Rect>,
}

/// One laid-out toast, ready to hand to the toast/toast-text GPU passes.
///
/// All fields describing GPU draw data (`pill`, `runs`) are in **physical**
/// pixels, viewport-local to the toast overlay's `PaintCallback` rect
/// (origin = top-left of the callback's clip rect) — matching [`ToastQuad`]
/// and [`ToastTextRun`]'s own documented coordinate space. The hit-test
/// rects are in **logical** points (window space) since that is the space
/// egui's own pointer/hover queries operate in.
#[derive(Debug, Clone)]
pub(in crate::gui) struct ToastLayoutOutput {
    /// Matches the source [`ToastLayoutInput::id`].
    pub id: u64,
    /// The pill background quad.
    pub pill: ToastQuad,
    /// Text runs to draw for this toast: icon, label, and (if present)
    /// detail, in that order.
    pub runs: Vec<ToastTextRun>,
    /// Interactable pill rect, logical points, window space:
    /// `[min_x, min_y, max_x, max_y]`. The whole pill is the click target —
    /// a primary click anywhere within this rect closes the toast (see
    /// `ToastStack::interact`). For an unkeyed toast the drawn "x" glyph
    /// (in `runs`) is purely a visual affordance; for a keyed toast it is a
    /// separate hit region ([`Self::dismiss_rect_logical`]) that is tested
    /// first and reports `Closed` without `Activated`.
    pub hit_rect_logical: [f32; 4],
    /// The dismiss ("x") hit square, logical points, window space, in the
    /// same `[min_x, min_y, max_x, max_y]` form as
    /// [`Self::hit_rect_logical`]: [`CLOSE_SIZE_PTS`] on a side, centred on
    /// the drawn "x" glyph and clamped to lie within `hit_rect_logical`.
    pub dismiss_rect_logical: [f32; 4],
    /// One quad per button, in label order, to draw immediately after
    /// [`Self::pill`] (physical pixels, same space as the pill).
    pub button_quads: Vec<ToastQuad>,
    /// One hit rect per button, in label order (index _i_ is button _i_ + 1),
    /// logical points, window space, clamped into [`Self::hit_rect_logical`].
    pub button_rects_logical: Vec<[f32; 4]>,
    /// Which way a button's fill moves off the pill (darker on light pills).
    /// With [`Self::pill`]'s gradient stops this is all `hit::apply_button_states`
    /// needs to recolour a button for hover/pressed.
    pub button_tint: ButtonTint,
}

/// The maximum corner radius (in logical points) among the theme's
/// `menu_corner_radius` four corners, floored at [`MIN_CORNER_RADIUS_PTS`].
fn corner_radius_pts(visuals: &egui::Visuals) -> f32 {
    let corner = visuals.menu_corner_radius;
    let max_corner = corner.nw.max(corner.ne).max(corner.sw).max(corner.se);
    f32::from(max_corner).max(MIN_CORNER_RADIUS_PTS)
}

/// Convert a straight-alpha [`egui::Color32`] to straight (non-premultiplied)
/// `[r, g, b, a]` floats in `0..=1`.
fn color32_to_rgba(color: egui::Color32) -> [f32; 4] {
    // `Color32`'s accessors (`r()`/`g()`/`b()`) return components
    // *premultiplied* by alpha (see the `ecolor::Color32` type docs) — this
    // pass's `ToastQuad`/`ToastTextRun` colors are documented as *straight*
    // RGBA, so the alpha must be un-premultiplied via `to_srgba_unmultiplied`
    // rather than reading the accessors directly.
    let straight = color.to_srgba_unmultiplied();
    [
        f32::from(straight[0]) / 255.0,
        f32::from(straight[1]) / 255.0,
        f32::from(straight[2]) / 255.0,
        f32::from(straight[3]) / 255.0,
    ]
}

/// Available width, in physical pixels, for the label/detail text portion
/// of a toast pill, given a measured `icon_width`.
///
/// This mirrors the exact non-text geometry [`settled_pill_size`] subtracts
/// from [`MAX_PILL_WIDTH_PTS`] to derive its clamped pill width. It is used
/// by [`ToastStack::measure_inputs`] to fit (truncate + ellipsize, see
/// [`fit_text`]) the label/detail strings *before* they are measured for
/// pill sizing, so `settled_pill_size` and the emitted [`ToastTextRun`]s
/// always agree on how wide the text is — the regression this fixes: the
/// pill width was clamped, but the un-truncated text was still measured
/// (and rendered) past that clamp, all the way to the window edge.
fn text_width_budget(icon_width: f32, ppp: f32) -> f32 {
    let pad_x = PILL_PAD_X_PTS * ppp;
    let icon_label_gap = ICON_LABEL_GAP_PTS * ppp;
    let label_close_gap = LABEL_CLOSE_GAP_PTS * ppp;
    let close_size = CLOSE_SIZE_PTS * ppp;
    let max_pill_width = MAX_PILL_WIDTH_PTS * ppp;
    let non_text_width = pad_x.mul_add(
        2.0,
        icon_width + icon_label_gap + label_close_gap + close_size,
    );
    max_pill_width - non_text_width
}

/// Make `raw` ready to be measured for at most `max_lines` lines: every run of
/// whitespace becomes one space, the ends are trimmed, and the text is cut,
/// with an ellipsis, after [`MAX_MEASURED_CHARS_PER_LINE`] chars per line.
///
/// Toast text runs are shaped as a single line, so a newline must never reach a
/// [`ToastTextRun`]: it would draw as a missing glyph, not a line break.
///
/// The work is bounded whatever the length of `raw`, which a program in the
/// terminal can choose and which is measured again every frame.
fn measurable_text(raw: &str, max_lines: usize) -> String {
    let limit = max_lines.saturating_mul(MAX_MEASURED_CHARS_PER_LINE);
    let mut rest = raw.chars();
    let mut text = String::new();
    let mut length = 0_usize;
    let mut after_space = false;
    for c in rest
        .by_ref()
        .take(limit.saturating_mul(MAX_SCANNED_PER_MEASURED_CHAR))
    {
        if c.is_whitespace() {
            after_space = length > 0;
            continue;
        }
        if after_space {
            text.push(' ');
            length += 1;
            after_space = false;
        }
        text.push(c);
        length += 1;
        if length >= limit {
            break;
        }
    }
    if rest.next().is_some() {
        text.push('…');
    }
    text
}

/// Fit `raw` for display as a single-line toast text run within
/// `max_width` physical pixels: normalize embedded whitespace and bound the
/// length (see [`measurable_text`]), then, if the normalized text still measures wider
/// than `max_width`, truncate it on a char boundary and append a trailing
/// ellipsis ("…") — binary-searching the longest char-prefix that still
/// fits alongside the ellipsis, since width is monotonically
/// non-decreasing in prefix length.
///
/// Returns the (possibly-truncated) string together with its own measured
/// [`ToastTextMetrics`]. Callers MUST use both the returned string (in the
/// emitted [`ToastTextRun`]) and the returned metrics (for pill sizing) —
/// never the original `raw` text — so the pill's width and the text
/// actually drawn can never disagree.
///
/// **Must be called on the main thread** — like [`ToastTextRenderer::measure`]
/// itself, it takes `&mut FontManager`.
pub(super) fn fit_text(
    renderer: &ToastTextRenderer,
    raw: &str,
    size_px: f32,
    max_width: f32,
    font_manager: &mut FontManager,
) -> (String, ToastTextMetrics) {
    let normalized = measurable_text(raw, 1);
    let metrics = renderer.measure(&normalized, size_px, font_manager);
    if metrics.width <= max_width {
        return (normalized, metrics);
    }

    let ellipsis_metrics = renderer.measure("…", size_px, font_manager);
    if ellipsis_metrics.width > max_width {
        // Nothing shorter to try — even a bare ellipsis doesn't fit. Return
        // it anyway (best effort); the caller floors `max_width` at this
        // same width for the label/detail budget it passes in, so this is
        // only reachable via a mismatched budget (e.g. a different, larger
        // font size than the one `max_width` was floored against).
        return ("…".to_owned(), ellipsis_metrics);
    }

    let chars: Vec<char> = normalized.chars().collect();
    let (_, text, metrics) =
        longest_fitting_prefix(renderer, &chars, "…", size_px, max_width, font_manager);
    (text, metrics)
}

/// The longest prefix of `chars` that, followed by `suffix`, measures at most
/// `max_width`: its length in chars, the text with the suffix, and that text's
/// metrics. The length is 0 if not even one char fits.
fn longest_fitting_prefix(
    renderer: &ToastTextRenderer,
    chars: &[char],
    suffix: &str,
    size_px: f32,
    max_width: f32,
    font_manager: &mut FontManager,
) -> (usize, String, ToastTextMetrics) {
    let mut lo = 0_usize;
    let mut hi = chars.len();
    let mut best = (
        suffix.to_owned(),
        renderer.measure(suffix, size_px, font_manager),
    );
    // `lo` always holds a length that fits, or 0, and `best` is its text.
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + suffix;
        let metrics = renderer.measure(&candidate, size_px, font_manager);
        if metrics.width <= max_width {
            best = (candidate, metrics);
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    (lo, best.0, best.1)
}

/// Fit `raw` into at most `max_lines` lines of `max_width` physical pixels.
///
/// Whitespace is normalized as in [`fit_text`]. A line ends after the last
/// space or path or name separator that fits, or mid-word if there is none.
/// Whatever does not fit on the last line is cut with an ellipsis.
///
/// Returns the lines, never empty, and the metrics of one line, with the width
/// of the widest.
pub(super) fn wrap_text(
    renderer: &ToastTextRenderer,
    raw: &str,
    size_px: f32,
    max_width: f32,
    max_lines: usize,
    font_manager: &mut FontManager,
) -> (Vec<String>, ToastTextMetrics) {
    let mut rest = measurable_text(raw, max_lines);
    let mut lines = Vec::new();
    let mut widest = 0.0_f32;
    while lines.len() + 1 < max_lines {
        let chars: Vec<char> = rest.chars().collect();
        if chars.len() <= MAX_MEASURED_CHARS_PER_LINE {
            let mut metrics = renderer.measure(&rest, size_px, font_manager);
            if metrics.width <= max_width {
                metrics.width = metrics.width.max(widest);
                lines.push(rest);
                return (lines, metrics);
            }
        }
        let line = &chars[..chars.len().min(MAX_MEASURED_CHARS_PER_LINE)];
        let (fitting, _, _) =
            longest_fitting_prefix(renderer, line, "", size_px, max_width, font_manager);
        let end = chars[..fitting]
            .iter()
            .rposition(|c| matches!(c, ' ' | '/' | '\\' | '-' | '_'))
            .map_or_else(|| fitting.max(1), |at| at + 1);
        let line: String = chars[..end].iter().collect();
        let line = line.trim_end().to_owned();
        widest = widest.max(renderer.measure(&line, size_px, font_manager).width);
        lines.push(line);
        rest = chars[end..].iter().skip_while(|c| **c == ' ').collect();
    }
    let (last, mut metrics) = fit_text(renderer, &rest, size_px, max_width, font_manager);
    lines.push(last);
    metrics.width = metrics.width.max(widest);
    (lines, metrics)
}

/// Measure and fit each of `labels` as a button label at `size_px`, so a
/// single button always fits [`MAX_BUTTON_WIDTH_PTS`].
///
/// Lives here, with [`fit_text`], rather than in `buttons`: it needs the
/// shaping half of this module, and keeping it out of `buttons` is what lets
/// `buttons` depend on `input` alone.
fn measure_buttons(
    labels: &[String],
    renderer: &ToastTextRenderer,
    size_px: f32,
    ppp: f32,
    font_manager: &mut FontManager,
) -> Vec<ToastButtonInput> {
    let budget = (2.0_f32.mul_add(-BUTTON_PAD_X_PTS, MAX_BUTTON_WIDTH_PTS) * ppp).max(1.0);
    labels
        .iter()
        .map(|raw| {
            let (label_text, label) = fit_text(renderer, raw, size_px, budget, font_manager);
            ToastButtonInput {
                label_text,
                size_px,
                label,
            }
        })
        .collect()
}

/// The settled (pre-animation) pill width/height, in physical pixels, for
/// one toast's measured content.
fn settled_pill_size(input: &ToastLayoutInput, ppp: f32) -> (f32, f32) {
    let pad_x = PILL_PAD_X_PTS * ppp;
    let pad_y = PILL_PAD_Y_PTS * ppp;
    let icon_label_gap = ICON_LABEL_GAP_PTS * ppp;
    let label_close_gap = LABEL_CLOSE_GAP_PTS * ppp;
    let close_size = CLOSE_SIZE_PTS * ppp;
    let detail_gap = DETAIL_GAP_PTS * ppp;
    let max_width = MAX_PILL_WIDTH_PTS * ppp;
    let min_height = MIN_PILL_HEIGHT_PTS * ppp;

    let text_width = input.label.width.max(input.detail.width);
    let content_width =
        input.icon.width + icon_label_gap + text_width + label_close_gap + close_size;
    let width = pad_x.mul_add(2.0, content_width).min(max_width);

    let text_height = text_block_height(input, detail_gap);
    if input.buttons.is_empty() {
        let height = pad_y.mul_add(2.0, text_height).max(min_height);
        return (width, height);
    }

    // Widen to fit the buttons on one row where they fit, up to the maximum
    // pill width; past that the rows wrap (see `button_flow`).
    let inner_max = 2.0_f32.mul_add(-pad_x, max_width);
    let row_width = button_row_width(&input.buttons, ppp).min(inner_max);
    let width = width.max(pad_x.mul_add(2.0, row_width));
    let flow = button_flow(&input.buttons, 2.0_f32.mul_add(-pad_x, width), ppp);
    let content_height = BUTTON_TOP_GAP_PTS.mul_add(ppp, text_height) + flow.height;
    let height = pad_y.mul_add(2.0, content_height).max(min_height);

    (width, height)
}

/// How many of `sizes` (oldest first, `(width, height)` per toast, physical
/// pixels) a stack at `position` can hold without extending past the bottom
/// of its rect.
///
/// A top-right stack starts [`STACK_TOP_INSET_PTS`] below the content rect's
/// top; a centered stack is centered on its rect, so it fits when its whole
/// height does. Toasts are placed oldest first, so the toasts that do not fit
/// are always the newest: they wait on the stack, undrawn, until older toasts
/// leave and make room.
///
/// The oldest toast is always placed, even if it alone is taller than the
/// rect: without that, a window too small for a tall `UntilDismissed` toast
/// would hide a toast that nothing could expire and the user could not
/// dismiss.
fn placeable_count(
    sizes: &[(f32, f32)],
    position: ToastPosition,
    geom: ToastGeometry,
    ppp: f32,
) -> usize {
    let gap = TOAST_STACK_GAP_PTS * ppp;
    let available = match position {
        ToastPosition::TopRightStack => (geom.content_rect.height() - STACK_TOP_INSET_PTS) * ppp,
        ToastPosition::WindowCentered => geom.content_rect.height() * ppp,
        ToastPosition::PaneCentered => {
            geom.active_pane_rect.unwrap_or(geom.content_rect).height() * ppp
        }
    };
    let mut used = 0.0_f32;
    let mut count = 0_usize;
    for &(_, height) in sizes {
        let next = if count == 0 {
            height
        } else {
            used + gap + height
        };
        if count > 0 && next > available {
            break;
        }
        used = next;
        count += 1;
    }
    count
}

/// Compute the settled (pre-animation) top-left origin, in physical pixels,
/// of each toast's pill, for the given anchor `position`.
///
/// `sizes[i]` is `(width, height)` for `inputs[i]`, as returned by
/// [`settled_pill_size`]. Returns one `(x, y)` pair per input, in the same
/// order.
fn settled_origins(
    sizes: &[(f32, f32)],
    position: ToastPosition,
    geom: ToastGeometry,
    ppp: f32,
) -> Vec<(f32, f32)> {
    let gap = TOAST_STACK_GAP_PTS * ppp;

    // Cumulative vertical offset of each toast's top edge, relative to the
    // stack's own top (offset 0 for the first toast).
    let mut offsets = Vec::with_capacity(sizes.len());
    let mut cumulative = 0.0;
    for &(_, height) in sizes {
        offsets.push(cumulative);
        cumulative += height + gap;
    }
    let total_height = if sizes.is_empty() {
        0.0
    } else {
        cumulative - gap
    };

    let rect_for = |rect: egui::Rect| {
        (
            rect.min.x * ppp,
            rect.min.y * ppp,
            rect.max.x * ppp,
            rect.max.y * ppp,
        )
    };

    match position {
        ToastPosition::TopRightStack => {
            let (_, win_min_y, win_max_x, _) = rect_for(geom.content_rect);
            let base_y = STACK_TOP_INSET_PTS.mul_add(ppp, win_min_y);
            let right_edge = STACK_RIGHT_INSET_PTS.mul_add(-ppp, win_max_x);
            sizes
                .iter()
                .zip(&offsets)
                .map(|(&(width, _), &offset)| (right_edge - width, base_y + offset))
                .collect()
        }
        ToastPosition::WindowCentered => {
            let (win_min_x, win_min_y, win_max_x, win_max_y) = rect_for(geom.content_rect);
            let center_x = win_min_x.midpoint(win_max_x);
            let base_y = win_min_y.midpoint(win_max_y) - total_height / 2.0;
            sizes
                .iter()
                .zip(&offsets)
                .map(|(&(width, _), &offset)| (center_x - width / 2.0, base_y + offset))
                .collect()
        }
        ToastPosition::PaneCentered => {
            let pane_rect = geom.active_pane_rect.unwrap_or(geom.content_rect);
            let (pane_min_x, pane_min_y, pane_max_x, pane_max_y) = rect_for(pane_rect);
            let center_x = pane_min_x.midpoint(pane_max_x);
            let base_y = pane_min_y.midpoint(pane_max_y) - total_height / 2.0;
            sizes
                .iter()
                .zip(&offsets)
                .map(|(&(width, _), &offset)| (center_x - width / 2.0, base_y + offset))
                .collect()
        }
    }
}

/// The pill/border/text colors for one toast, derived from the active
/// theme and its current animation opacity.
///
/// The pill fill is a neutral, solid theme
/// color (see [`ToastKind::background`]); the notification kind shows only in
/// the left accent bar and the icon tint. A neutral chrome border replaces
/// the old outer glow for separation from the terminal behind it.
struct ToastColors {
    /// Pill background, top stop (a very subtle vertical gradient is kept for
    /// depth, but both stops are near the neutral solid fill).
    color_top: [f32; 4],
    /// Pill background, bottom stop.
    color_bottom: [f32; 4],
    /// Neutral chrome border color (straight RGBA), from the theme's
    /// `window_stroke`. Alpha 0 disables the border in the shader.
    border_color: [f32; 4],
    /// Left accent-bar color (the notification kind's semantic color).
    accent: [f32; 4],
    /// Label/detail text color, contrast-picked against the pill fill.
    text_color: [f32; 4],
    /// Icon glyph color (tinted to the kind's semantic color).
    icon_color: [f32; 4],
    /// Which way button fills move off the pill, so buttons stay visible on
    /// both dark and light pills.
    button_tint: ButtonTint,
}

/// Derive [`ToastColors`] for `kind` from the active theme, at the given
/// (already-clamped-elsewhere) animation `opacity`.
///
/// The fill is the neutral solid theme
/// background, the border is the neutral `window_stroke` color, and only the
/// accent bar + icon carry the kind's semantic color.
fn toast_colors(kind: ToastKind, visuals: &egui::Visuals, opacity: f32) -> ToastColors {
    let background = ToastKind::background(visuals);
    let base_rgba = color32_to_rgba(background);
    // A whisper of vertical gradient (±3%) keeps the flat pill from looking
    // dead without reintroducing the old jarring saturated bubble.
    let color_top = lighten(base_rgba, 0.03);
    let color_bottom = lighten(base_rgba, -0.03);

    let semantic_rgba = color32_to_rgba(kind.semantic(visuals));
    let accent = [semantic_rgba[0], semantic_rgba[1], semantic_rgba[2], 1.0];

    // Neutral chrome border for separation from the terminal (replaces the
    // removed outer glow). The stroke color is already the theme's border
    // role; its width (Modern 1.0 / Retro 1.5 pt) is applied per-pill by the
    // layout via `metrics.border_width`.
    let border_color = color32_to_rgba(visuals.window_stroke.color);

    let text_alpha = opacity.clamp(0.0, 1.0);
    let text_rgb = if ToastKind::prefers_dark_text(background) {
        [0.08, 0.08, 0.08]
    } else {
        [0.96, 0.96, 0.96]
    };
    let text_color = [text_rgb[0], text_rgb[1], text_rgb[2], text_alpha];
    let icon_color = [
        semantic_rgba[0],
        semantic_rgba[1],
        semantic_rgba[2],
        text_alpha,
    ];

    ToastColors {
        color_top,
        color_bottom,
        border_color,
        accent,
        text_color,
        icon_color,
        button_tint: ButtonTint::for_background(background),
    }
}

/// Origin `(origin_x, baseline_y)`, physical pixels, of the dismiss ("x")
/// glyph run for a pill at `(x, y)` of `width`. Shared by [`build_text_runs`]
/// (to place the run) and [`layout_one_toast`] (to centre the dismiss hit
/// square on it), so the two can never disagree.
fn close_glyph_origin(
    input: &ToastLayoutInput,
    x: f32,
    y: f32,
    width: f32,
    metrics: &ToastLayoutMetrics,
) -> (f32, f32) {
    let close_right = x + width - metrics.pad_x;
    let close_left = close_right - metrics.close_size;
    let origin_x = (close_left + (metrics.close_size - input.close.width) / 2.0).max(close_left);
    // Share the label row's baseline so the "x" aligns with the title text
    // beside it (top-aligned header row), rather than centering in the full
    // pill height — which visually drops it too low, more so on a
    // two-line (detail) toast.
    let baseline_y = y + metrics.pad_y + input.label.ascent;
    (origin_x, baseline_y)
}

/// Build the icon/label/(optional detail)/dismiss [`ToastTextRun`]s for one
/// toast, anchored to the pill's already-animated top-left corner `(x, y)`
/// and sized `width` x `height` (physical pixels, post-animation scale —
/// the same rect the pill quad itself occupies, so the dismiss glyph never
/// drifts from the pill under the scale-in animation).
fn build_text_runs(
    input: &ToastLayoutInput,
    x: f32,
    y: f32,
    width: f32,
    metrics: &ToastLayoutMetrics,
    colors: &ToastColors,
) -> Vec<ToastTextRun> {
    let icon_origin_x = x + metrics.pad_x;
    let icon_baseline_y = y + metrics.pad_y + input.icon.ascent;
    let mut runs = vec![ToastTextRun {
        text: input.icon_glyph.glyph(),
        origin_x: icon_origin_x,
        baseline_y: icon_baseline_y,
        size_px: input.icon_size_px,
        color: colors.icon_color,
    }];

    let label_origin_x = icon_origin_x + input.icon.width + metrics.icon_label_gap;
    let label_baseline_y = y + metrics.pad_y + input.label.ascent;
    runs.push(ToastTextRun {
        text: input.label_text.clone(),
        origin_x: label_origin_x,
        baseline_y: label_baseline_y,
        size_px: input.label_size_px,
        color: colors.text_color,
    });

    let mut detail_baseline_y =
        y + metrics.pad_y + input.label.height + metrics.detail_gap + input.detail.ascent;
    for line in &input.detail_lines {
        runs.push(ToastTextRun {
            text: line.clone(),
            origin_x: x + metrics.pad_x,
            baseline_y: detail_baseline_y,
            size_px: input.detail_size_px,
            color: colors.text_color,
        });
        detail_baseline_y += input.detail.height;
    }

    // Dismiss ("x") glyph, drawn within the reserved close-button region at
    // the pill's right edge (physical pixels, since text runs are physical).
    let (close_origin_x, close_baseline_y) = close_glyph_origin(input, x, y, width, metrics);
    // Dimmed relative to the label/detail text so it reads as a secondary
    // affordance rather than competing with the message; still respects the
    // animation's opacity via `colors.text_color`'s alpha.
    let close_color = [
        colors.text_color[0],
        colors.text_color[1],
        colors.text_color[2],
        colors.text_color[3] * 0.7,
    ];
    runs.push(ToastTextRun {
        text: ChromeIcon::Close.glyph(),
        origin_x: close_origin_x,
        baseline_y: close_baseline_y,
        size_px: input.close_size_px,
        color: close_color,
    });

    runs
}

/// Lay out one toast: apply its animation to the settled pill rect, derive
/// its colors, and build its text runs and hit rects.
fn layout_one_toast(
    input: &ToastLayoutInput,
    width: f32,
    height: f32,
    settled_x: f32,
    settled_y: f32,
    metrics: &ToastLayoutMetrics,
    visuals: &egui::Visuals,
) -> ToastLayoutOutput {
    let anim = input.anim;

    // Scale about the settled rect's center, then apply the horizontal
    // slide (converted from logical points to physical pixels) on top.
    let scaled_width = width * anim.scale;
    let scaled_height = height * anim.scale;
    let center_x = settled_x + width / 2.0;
    let center_y = settled_y + height / 2.0;
    let x = anim
        .slide_x
        .mul_add(metrics.ppp, center_x - scaled_width / 2.0);
    let y = center_y - scaled_height / 2.0;

    let colors = toast_colors(input.kind, visuals, anim.opacity);
    // Clamp the corner radius to half the pill's smaller dimension: a large
    // theme `menu_corner_radius` on a short pill could otherwise exceed the
    // half-extent and distort the SDF into a lozenge.
    let corner_radius = metrics
        .corner_radius
        .min(scaled_width.min(scaled_height) / 2.0)
        .max(0.0);
    // Clamp the border to half the smaller dimension so a chunky border on a
    // tiny (mid-scale-in) pill can't cross the pill's center and invert.
    let border_width = metrics
        .border_width
        .min(scaled_width.min(scaled_height) / 2.0)
        .max(0.0);
    let pill = ToastQuad {
        x,
        y,
        width: scaled_width,
        height: scaled_height,
        corner_radius,
        color_top: colors.color_top,
        color_bottom: colors.color_bottom,
        border_color: colors.border_color,
        border_width,
        accent: colors.accent,
        opacity: anim.opacity.clamp(0.0, 1.0),
    };

    let mut runs = build_text_runs(input, x, y, scaled_width, metrics, &colors);

    let hit_rect_logical = [
        x / metrics.ppp,
        y / metrics.ppp,
        (x + scaled_width) / metrics.ppp,
        (y + scaled_height) / metrics.ppp,
    ];

    let buttons = layout_buttons(
        input,
        [settled_x, settled_y, width, height],
        &pill,
        hit_rect_logical,
        metrics,
        ButtonPaint {
            text_color: colors.text_color,
            tint: colors.button_tint,
        },
    );
    runs.extend(buttons.runs);

    // Dismiss hit square: centred on the drawn "x" glyph (same origin the
    // run was placed at), CLOSE_SIZE_PTS on a side, clamped into the pill's
    // hit rect so a mid-animation (scaled-down) pill never has a dismiss
    // region poking outside it.
    let (close_origin_x, close_baseline_y) = close_glyph_origin(input, x, y, scaled_width, metrics);
    let glyph_center_x = (close_origin_x + input.close.width / 2.0) / metrics.ppp;
    let glyph_center_y =
        (close_baseline_y - input.close.ascent + input.close.height / 2.0) / metrics.ppp;
    let half = CLOSE_SIZE_PTS / 2.0;
    let dismiss_rect_logical = [
        (glyph_center_x - half).max(hit_rect_logical[0]),
        (glyph_center_y - half).max(hit_rect_logical[1]),
        (glyph_center_x + half).min(hit_rect_logical[2]),
        (glyph_center_y + half).min(hit_rect_logical[3]),
    ];

    ToastLayoutOutput {
        id: input.id,
        pill,
        runs,
        hit_rect_logical,
        dismiss_rect_logical,
        button_quads: buttons.quads,
        button_rects_logical: buttons.rects_logical,
        button_tint: colors.button_tint,
    }
}

/// Turn `inputs` into GPU-facing draw data: one [`ToastQuad`] pill and a
/// handful of [`ToastTextRun`]s per toast, plus logical-point hit rects.
///
/// Pure and GL-free (no `FontManager`, no `glow::Context`) — `inputs` already
/// carries pre-measured [`ToastTextMetrics`] and each toast's animation
/// phase, so this function only does geometry and color arithmetic.
///
/// Returns one output per toast that fits: toasts that would extend below the
/// rect they are anchored in are left out (see `placeable_count`), so the
/// result may be a prefix of `inputs`. Match outputs to toasts by
/// [`ToastLayoutOutput::id`], not by position.
pub(super) fn layout_toasts(
    inputs: &[ToastLayoutInput],
    position: ToastPosition,
    geom: ToastGeometry,
    visuals: &egui::Visuals,
    pixels_per_point: f32,
) -> Vec<ToastLayoutOutput> {
    if inputs.is_empty() {
        return Vec::new();
    }

    // Guard against a pathological `pixels_per_point` of 0 from the windowing
    // layer: `ppp` is used as a divisor when deriving the logical hit rect
    // (`layout_one_toast`), so a zero would yield `Inf`/`NaN` rects that never
    // match a pointer. Floor it at a tiny epsilon.
    let ppp = pixels_per_point.max(f32::EPSILON);
    let metrics = ToastLayoutMetrics {
        ppp,
        pad_x: PILL_PAD_X_PTS * ppp,
        pad_y: PILL_PAD_Y_PTS * ppp,
        icon_label_gap: ICON_LABEL_GAP_PTS * ppp,
        close_size: CLOSE_SIZE_PTS * ppp,
        detail_gap: DETAIL_GAP_PTS * ppp,
        corner_radius: corner_radius_pts(visuals) * ppp,
        border_width: visuals.window_stroke.width * ppp,
    };

    let all_sizes: Vec<(f32, f32)> = inputs.iter().map(|i| settled_pill_size(i, ppp)).collect();
    // Toasts that would extend below the rect are not laid out (see
    // `placeable_count`); the placed ones are centered/anchored as a stack of
    // their own.
    let placed = placeable_count(&all_sizes, position, geom, ppp);
    let sizes = &all_sizes[..placed];
    let origins = settled_origins(sizes, position, geom, ppp);

    inputs
        .iter()
        .zip(sizes)
        .zip(&origins)
        .map(|((input, &(width, height)), &(settled_x, settled_y))| {
            layout_one_toast(
                input, width, height, settled_x, settled_y, &metrics, visuals,
            )
        })
        .collect()
}

/// Whether the window currently rendering a toast is the toast's origin
/// window (see [`Toast::origin`](super::Toast::origin)). See [`resolve_anchor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastOriginWindow {
    /// The toast's origin window is the window currently rendering.
    This,
    /// The toast originated in another window, or has no origin at all.
    Other,
}

/// Resolve the position + geometry a toast should actually be laid out at
/// in the window currently rendering it.
///
/// `toast_position`/`origin_pane` describe the toast's own declared anchor
/// and (for [`ToastPosition::PaneCentered`]) its origin pane;
/// `origin_window` says whether the toast's origin window is the window
/// currently rendering. Comparing `WindowId`s themselves is left to the
/// caller ([`ToastStack::layout_positioned`], which is tested with two
/// `WindowId::for_test` windows): this function takes only the comparison's
/// result, so the anchor rules stay a pure function of plain values.
///
/// - [`ToastPosition::TopRightStack`] and [`ToastPosition::WindowCentered`]
///   always resolve against `content_rect` (this window's content area);
///   `resolve_pane_rect` is not consulted.
/// - [`ToastPosition::PaneCentered`] resolves the origin pane's rect via
///   `resolve_pane_rect` only when `origin_window` is
///   [`ToastOriginWindow::This`] and `origin_pane` is `Some`; if
///   `resolve_pane_rect` returns `None` (the pane is not in this window, e.g.
///   it has since closed) it falls back to [`ToastPosition::WindowCentered`],
///   same as a foreign window or a missing origin.
fn resolve_anchor(
    toast_position: ToastPosition,
    origin_window: ToastOriginWindow,
    origin_pane: Option<PaneId>,
    content_rect: egui::Rect,
    resolve_pane_rect: &impl Fn(PaneId) -> Option<egui::Rect>,
) -> (ToastPosition, ToastGeometry) {
    let window_geom = ToastGeometry {
        content_rect,
        active_pane_rect: None,
    };
    match toast_position {
        ToastPosition::TopRightStack => (ToastPosition::TopRightStack, window_geom),
        ToastPosition::WindowCentered => (ToastPosition::WindowCentered, window_geom),
        ToastPosition::PaneCentered => {
            if origin_window == ToastOriginWindow::This
                && let Some(pane) = origin_pane
                && let Some(pane_rect) = resolve_pane_rect(pane)
            {
                (
                    ToastPosition::PaneCentered,
                    ToastGeometry {
                        content_rect,
                        active_pane_rect: Some(pane_rect),
                    },
                )
            } else {
                (ToastPosition::WindowCentered, window_geom)
            }
        }
    }
}

/// The concrete rect a resolved anchor lays its stack out against, or `None`
/// for the top-right stack (which anchors to a corner, not a center).
///
/// This is the *grouping identity* used by [`group_and_layout`]: two toasts
/// belong in the same layout group iff their `layout_key`s are equal. It
/// deliberately collapses [`ToastPosition::WindowCentered`] and
/// [`ToastPosition::PaneCentered`] onto the *same* key when they center on
/// the *same* rect — the common single-pane case, where a pane's rect equals
/// the window content rect. Without this collapse the two would form separate
/// groups laid out independently and render exactly on top of each other,
/// occluding (and, since `topmost_hit` picks the newest at a shared rect,
/// making un-dismissable) the older toast until it expires.
fn layout_key(position: ToastPosition, geom: ToastGeometry) -> Option<egui::Rect> {
    match position {
        ToastPosition::TopRightStack => None,
        ToastPosition::WindowCentered => Some(geom.content_rect),
        ToastPosition::PaneCentered => Some(geom.active_pane_rect.unwrap_or(geom.content_rect)),
    }
}

/// The canonical `(position, geometry)` to feed [`layout_toasts`] for a group
/// identified by `key` (see [`layout_key`]). A `None` key is the top-right
/// stack; a `Some(rect)` key is a centered stack, always laid out as
/// [`ToastPosition::WindowCentered`] over that rect (both centered variants
/// share identical centering math in [`settled_origins`], so collapsing them
/// onto one representative keeps coincident centered groups stacked rather
/// than overlapping).
const fn canonical_anchor(
    key: Option<egui::Rect>,
    content_rect: egui::Rect,
) -> (ToastPosition, ToastGeometry) {
    // A centered key lays out as `WindowCentered` over the keyed rect (both
    // centered variants share identical centering math); a `None` key is the
    // top-right stack over `content_rect`.
    if let Some(rect) = key {
        (
            ToastPosition::WindowCentered,
            ToastGeometry {
                content_rect: rect,
                active_pane_rect: None,
            },
        )
    } else {
        (
            ToastPosition::TopRightStack,
            ToastGeometry {
                content_rect,
                active_pane_rect: None,
            },
        )
    }
}

/// Group `inputs` by the effective anchor each was resolved to (`anchors[i]`
/// for `inputs[i]`, same length, same order — see [`resolve_anchor`]; `None`
/// for a toast this window does not draw, which is skipped), run
/// [`layout_toasts`] once per group of toasts sharing an anchor (so they
/// still stack against each other), then scatter every group's outputs back
/// into one `Vec<ToastLayoutOutput>` in the SAME order as `inputs`.
///
/// Grouping identity is [`layout_key`], NOT the raw `(position, geometry)`:
/// two centered toasts that resolve to the same rect (e.g. a pane-centered
/// toast in a single-pane window, whose pane rect equals the window content
/// rect, and a window-centered toast) share one group and stack, rather than
/// forming two independent groups that render on top of each other.
///
/// Preserving input order is required: the hit-testing in [`super::hit`]
/// relies on "newest last in the vec" meaning "drawn on top" — grouping
/// toasts by anchor must never reorder them relative to each other.
///
/// Deliberately takes no [`Toast`](super::Toast)/[`WindowId`] — only the already-resolved
/// `anchors` — so the grouping and scatter rules are testable without a
/// stack ([`ToastStack::layout_positioned`], its only caller, has its own
/// tests for the anchor resolution it adds).
///
/// Each group is laid out by [`layout_toasts`], which leaves out toasts that
/// do not fit (see `placeable_count`), so the result can be shorter than
/// `inputs`: it keeps `inputs`' relative order, and entries are matched to
/// outputs by [`ToastLayoutOutput::id`].
///
/// Groups are found via a linear scan rather than a hash map:
/// [`layout_key`] carries `f32` rects, which must never be used as a hash
/// key, and the toast count is capped at [`MAX_TOASTS`](super::MAX_TOASTS) (5), so a linear
/// scan stays cheap.
fn group_and_layout(
    inputs: &[ToastLayoutInput],
    anchors: &[Option<(ToastPosition, ToastGeometry)>],
    visuals: &egui::Visuals,
    ppp: f32,
) -> Vec<ToastLayoutOutput> {
    debug_assert_eq!(inputs.len(), anchors.len());

    // Bucket each input (by its original index) into the group of toasts
    // sharing the same layout key, preserving first-seen group order. The
    // key collapses coincident centered anchors (see `layout_key`); the
    // per-group `content_rect` is retained so `canonical_anchor` can rebuild
    // the top-right stack's geometry when the key is `None`. An input with no
    // anchor is not drawn in this window and joins no group.
    let mut groups: Vec<(Option<egui::Rect>, egui::Rect, Vec<usize>)> = Vec::new();
    for (idx, anchor) in anchors.iter().enumerate() {
        let Some((position, geom)) = *anchor else {
            continue;
        };
        let key = layout_key(position, geom);
        if let Some(group) = groups.iter_mut().find(|(gk, _, _)| *gk == key) {
            group.2.push(idx);
        } else {
            groups.push((key, geom.content_rect, vec![idx]));
        }
    }

    // Lay out each group independently (each stacks internally, per its own
    // anchor), then scatter the results back into `inputs` order.
    let mut outputs: Vec<Option<ToastLayoutOutput>> = inputs.iter().map(|_| None).collect();
    for (key, content_rect, indices) in groups {
        let (position, geom) = canonical_anchor(key, content_rect);
        let group_inputs: Vec<ToastLayoutInput> =
            indices.iter().map(|&i| inputs[i].clone()).collect();
        let group_outputs = layout_toasts(&group_inputs, position, geom, visuals, ppp);
        for (i, out) in indices.into_iter().zip(group_outputs) {
            outputs[i] = Some(out);
        }
    }

    // Every original index belonged to exactly one group; a slot is `None`
    // only when its group left that toast out for lack of room, and
    // `flatten` drops those. What is left is still in `inputs` order, which
    // `hit_test`/`topmost_hit` rely on for "last in the vec is drawn on
    // top" (they match toasts by id, so the gaps do not matter).
    outputs.into_iter().flatten().collect()
}

impl ToastStack {
    /// Resolve every entry's effective anchor in `this_window_id` (via
    /// [`resolve_anchor`]) and delegate to [`group_and_layout`] to actually
    /// lay them out.
    ///
    /// All its decision logic lives in [`resolve_anchor`] and
    /// [`group_and_layout`]; this method adds only the comparison of each
    /// toast's origin window with `this_window_id`. It is tested with two
    /// distinct `WindowId::for_test` windows.
    ///
    /// A [`ToastReach::OriginWindow`] toast is left out of every window but
    /// its origin, so the result can be shorter than `inputs` for that reason
    /// as well; callers match outputs to entries by id.
    pub(in crate::gui) fn layout_positioned(
        &self,
        inputs: &[ToastLayoutInput],
        this_window_id: WindowId,
        content_rect: egui::Rect,
        resolve_pane_rect: &impl Fn(PaneId) -> Option<egui::Rect>,
        visuals: &egui::Visuals,
        ppp: f32,
    ) -> Vec<ToastLayoutOutput> {
        debug_assert_eq!(inputs.len(), self.entries.len());

        let anchors: Vec<Option<(ToastPosition, ToastGeometry)>> = self
            .entries
            .iter()
            .map(|toast| {
                let (origin_window, origin_pane) = match toast.origin() {
                    Some((window, pane)) if window == this_window_id => {
                        (ToastOriginWindow::This, Some(pane))
                    }
                    Some((_, pane)) => (ToastOriginWindow::Other, Some(pane)),
                    None => (ToastOriginWindow::Other, None),
                };
                if toast.reach() == ToastReach::OriginWindow
                    && origin_window != ToastOriginWindow::This
                {
                    return None;
                }
                Some(resolve_anchor(
                    toast.position(),
                    origin_window,
                    origin_pane,
                    content_rect,
                    resolve_pane_rect,
                ))
            })
            .collect();

        group_and_layout(inputs, &anchors, visuals, ppp)
    }

    /// Measure and shape every active toast's text, returning the
    /// [`ToastLayoutInput`]s [`layout_toasts`] needs plus whether any toast
    /// is currently mid-animation (entry or exit). Split out of
    /// [`Self::show`] to keep it under the line-count limit.
    ///
    /// The label/detail text is fit to the available pill content width
    /// (see [`text_width_budget`] / [`fit_text`]) *before* being measured
    /// here, so the metrics stored on the returned [`ToastLayoutInput`] —
    /// and therefore both [`settled_pill_size`] and the emitted
    /// [`ToastTextRun`]s — always describe the exact same (possibly
    /// truncated + ellipsized) string.
    pub(super) fn measure_inputs(
        &self,
        rs: &ToastRenderState,
        font_manager: &mut FontManager,
        sizes: ToastMeasureSizes,
        now: Instant,
    ) -> (Vec<ToastLayoutInput>, bool) {
        let ToastMeasureSizes {
            label_size_px,
            detail_size_px,
            icon_size_px,
            ppp,
        } = sizes;
        let mut inputs = Vec::with_capacity(self.entries.len());
        let mut any_animating = false;
        for toast in &self.entries {
            let label_text = format!(
                "{}: {}",
                toast.kind.label(),
                measurable_text(&toast.title, 1)
            );
            let icon_glyph = toast.icon();
            let icon_text = icon_glyph.glyph();
            let close_text = ChromeIcon::Close.glyph();

            // Icon and close glyph are single fixed glyphs (never
            // user-controlled text), so they are measured as-is — only
            // label/detail (arbitrary, possibly very long, possibly
            // multi-line, user/program-controlled text) go through
            // `fit_text`. The icon must be measured first: its width feeds
            // `text_width_budget`.
            let icon = rs.text.measure(&icon_text, icon_size_px, font_manager);
            // Rasterized at the same size as the kind icon, for visual
            // consistency between the leading icon and the trailing "x".
            let close_size_px = icon_size_px;
            let close = rs.text.measure(&close_text, close_size_px, font_manager);

            let raw_budget = text_width_budget(icon.width, ppp);
            // Floor the budget at the width of a single ellipsis glyph
            // (measured at the label's, generally larger, font size) so a
            // pathological input (a tiny window, an oversized icon glyph)
            // still leaves `fit_text` a positive width to terminate
            // against, rather than a zero/negative budget.
            let ellipsis_floor = rs.text.measure("…", label_size_px, font_manager).width;
            let text_budget = raw_budget.max(ellipsis_floor).max(1.0);

            let (label_text, label) = fit_text(
                &rs.text,
                &label_text,
                label_size_px,
                text_budget,
                font_manager,
            );
            let max_lines = if toast.kind == ToastKind::Error {
                MAX_ERROR_DETAIL_LINES
            } else {
                1
            };
            let no_detail = ToastTextMetrics {
                width: 0.0,
                height: 0.0,
                ascent: 0.0,
            };
            let (detail_lines, detail) =
                toast
                    .detail
                    .as_deref()
                    .map_or((Vec::new(), no_detail), |raw| {
                        wrap_text(
                            &rs.text,
                            raw,
                            detail_size_px,
                            text_budget,
                            max_lines,
                            font_manager,
                        )
                    });

            let buttons =
                measure_buttons(&toast.buttons, &rs.text, detail_size_px, ppp, font_manager);

            let anim = toast.anim(now);
            if anim.opacity < 1.0 || anim.slide_x.abs() > f32::EPSILON || anim.scale < 1.0 {
                any_animating = true;
            }

            inputs.push(ToastLayoutInput {
                id: toast.id,
                kind: toast.kind,
                icon_glyph,
                label_text,
                label_size_px,
                label,
                detail_lines,
                detail_size_px,
                detail,
                icon_size_px,
                icon,
                close_size_px,
                close,
                anim,
                buttons,
            });
        }
        (inputs, any_animating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::toast::hit::rect_contains;
    use crate::gui::toast::test_support::{
        DetailLine, ENTRY_ANIM, SETTLED_ANIM, button_input, buttons_output, rect_inside,
        test_input, test_window_rect,
    };
    use crate::gui::toast::{ToastAnim, ToastPlacement};
    #[test]
    fn toast_colors_border_from_window_stroke_accent_from_semantic() {
        // The border is the neutral window_stroke color;
        // only the accent bar (and icon) carry the kind's semantic color.
        let mut v = egui::Visuals::dark();
        v.error_fg_color = egui::Color32::from_rgb(220, 40, 40);
        v.window_fill = egui::Color32::from_rgb(30, 32, 36);
        v.window_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(90, 92, 96));

        let colors = toast_colors(ToastKind::Error, &v, 1.0);

        // Border is the neutral stroke color, fully opaque.
        assert!((colors.border_color[0] - 90.0 / 255.0).abs() < 1e-3);
        assert!((colors.border_color[1] - 92.0 / 255.0).abs() < 1e-3);
        assert!((colors.border_color[2] - 96.0 / 255.0).abs() < 1e-3);
        assert!((colors.border_color[3] - 1.0).abs() < 1e-3);

        // Accent is red-dominant (the Error semantic), fully opaque.
        assert!(
            colors.accent[0] > colors.accent[1] && colors.accent[0] > colors.accent[2],
            "accent bar carries the red Error semantic"
        );
        assert!((colors.accent[3] - 1.0).abs() < 1e-3);

        // The fill's two gradient stops straddle the neutral window_fill and
        // are near-neutral (not saturated red).
        for stop in [colors.color_top, colors.color_bottom] {
            assert!(
                (stop[0] - stop[1]).abs() < 0.1 && (stop[1] - stop[2]).abs() < 0.1,
                "fill stop is near-neutral gray, not a saturated tint"
            );
        }
    }

    // -----------------------------------------------------------------
    //  measurable_text / fit_text — single-line truncation (regression: the
    //  pill's width was clamped but the label/detail text was not, so long
    //  text rendered straight past the pill's right edge; see the `fit_text`
    //  doc comment).
    // -----------------------------------------------------------------

    /// A real `FontManager`, exactly as `renderer::toast_text_pass`'s own
    /// `measure`/`build_instances` test suite constructs one — `fit_text`
    /// calls `ToastTextRenderer::measure`, which needs real shaping.
    fn test_font_manager() -> FontManager {
        FontManager::new_for_tests(&freminal_common::config::Config::default(), 1.0).unwrap()
    }

    #[test]
    fn measurable_text_collapses_embedded_newlines_and_trims() {
        // A raw multi-line shader-compile-log-shaped string, the real
        // trigger for this regression (`push_error_toast("Shader error",
        // Some(multi_line_glsl_log))`).
        let raw = "  line one\nline two\r\n\tline three  ";
        assert_eq!(measurable_text(raw, 1), "line one line two line three");
    }

    #[test]
    fn measurable_text_leaves_single_line_text_unchanged() {
        assert_eq!(measurable_text("Shader error", 1), "Shader error");
    }

    #[test]
    fn fit_text_short_text_is_returned_unchanged() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let (text, metrics) = fit_text(&renderer, "spawn failed", 14.0, 1000.0, &mut fm);
        assert_eq!(text, "spawn failed");
        assert!(!text.ends_with('…'));
        assert!(metrics.width > 0.0);
    }

    #[test]
    fn fit_text_long_text_truncates_with_ellipsis_within_budget() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let long = "x".repeat(500);
        let max_width = 100.0;
        let (text, metrics) = fit_text(&renderer, &long, 14.0, max_width, &mut fm);
        assert!(
            text.ends_with('…'),
            "truncated text must end in an ellipsis: {text:?}"
        );
        assert!(
            text.chars().count() < long.chars().count(),
            "truncated text must be shorter than the input"
        );
        assert!(
            metrics.width <= max_width,
            "truncated text ({}) must measure within the budget ({max_width})",
            metrics.width
        );
    }

    #[test]
    fn fit_text_respects_char_boundaries_for_multibyte_text() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        // "é" is 2 bytes in UTF-8; a byte-index truncation would either
        // panic or split the codepoint. Building `text` here at all (a
        // `String`) already proves it is valid UTF-8.
        let long = "é".repeat(200);
        let (text, metrics) = fit_text(&renderer, &long, 14.0, 60.0, &mut fm);
        assert!(text.ends_with('…'));
        assert!(text.chars().all(|c| c == 'é' || c == '…'));
        assert!(metrics.width <= 60.0);
    }

    #[test]
    fn fit_text_normalizes_embedded_newlines_before_truncating() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let raw = "line one\nline two\nline three";
        let (text, _metrics) = fit_text(&renderer, raw, 14.0, 10_000.0, &mut fm);
        assert!(!text.contains('\n'), "no newline should survive: {text:?}");
        assert_eq!(text, "line one line two line three");
    }

    #[test]
    fn fit_text_falls_back_to_bare_ellipsis_when_budget_only_fits_that() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let ellipsis_width = renderer.measure("…", 14.0, &mut fm).width;
        let (text, metrics) = fit_text(
            &renderer,
            "hello world, this is long",
            14.0,
            ellipsis_width,
            &mut fm,
        );
        assert_eq!(text, "…");
        assert!((metrics.width - ellipsis_width).abs() < f32::EPSILON);
    }

    #[test]
    fn measurable_text_is_cut_at_its_limit_and_not_before() {
        for lines in [1, 6] {
            let limit = lines * MAX_MEASURED_CHARS_PER_LINE;
            let whole = "é".repeat(limit);
            assert_eq!(measurable_text(&whole, lines), whole);
            let longer = format!("{whole}é");
            assert_eq!(measurable_text(&longer, lines), format!("{whole}…"));
        }
        // Mostly whitespace is read only so far, and says that it was cut.
        let blank = format!("a{}b", " ".repeat(1_000_000));
        assert_eq!(measurable_text(&blank, 1), "a…");
    }

    /// The narrowest text there is still fills a line before the limit.
    #[test]
    fn a_line_is_full_before_the_measuring_limit() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let budget = text_width_budget(0.0, 1.0);
        for c in ["i", "l", ".", "|"] {
            let text = c.repeat(MAX_MEASURED_CHARS_PER_LINE);
            let width = renderer
                .measure(&text, ToastStack::DETAIL_SIZE_PTS, &mut fm)
                .width;
            assert!(width > budget, "{c:?}: {width} fits {budget}");
        }
    }

    /// The chars measured in one frame of `stack`.
    fn chars_measured(stack: &ToastStack, fm: &mut FontManager) -> usize {
        let rs = ToastRenderState::default();
        let sizes = ToastMeasureSizes {
            label_size_px: ToastStack::LABEL_SIZE_PTS,
            detail_size_px: ToastStack::DETAIL_SIZE_PTS,
            icon_size_px: ToastStack::LABEL_SIZE_PTS,
            ppp: 1.0,
        };
        let _ = stack.measure_inputs(&rs, fm, sizes, Instant::now());
        rs.text.measured_chars()
    }

    /// A program chooses this text and it is measured every frame, so the work
    /// has a fixed maximum and does not grow with the text at all.
    #[test]
    fn the_text_measured_in_a_frame_does_not_grow_with_the_message() {
        const MAX_CHARS_PER_FRAME: usize = 10_000;
        const MEGABYTE: usize = 1 << 20;
        let mut fm = test_font_manager();
        for unit in ["i", "word ", "/", "\u{301}", "\n\t x", " "] {
            let mut measured = |size: usize| {
                let text = unit.repeat(size / unit.len());
                let mut stack = ToastStack::default();
                stack.error(text.clone(), Some(text.clone()));
                stack.info(text.clone(), Some(text));
                chars_measured(&stack, &mut fm)
            };
            let one = measured(MEGABYTE);
            assert!(one <= MAX_CHARS_PER_FRAME, "{unit:?}: {one}");
            assert_eq!(measured(2 * MEGABYTE), one, "{unit:?}");
        }
        let labels = |size: usize| vec!["x".repeat(size)];
        let mut buttons = |size: usize| {
            let renderer = ToastTextRenderer::new();
            let _ = measure_buttons(&labels(size), &renderer, 12.0, 1.0, &mut fm);
            renderer.measured_chars()
        };
        assert_eq!(buttons(2 * MEGABYTE), buttons(MEGABYTE));
    }

    /// An error whose detail fits one line is laid out as it is when details do
    /// not wrap: the same text, metrics, box height and positions.
    #[test]
    fn an_error_detail_that_fits_is_unchanged_by_wrapping() {
        let mut fm = test_font_manager();
        let rs = ToastRenderState::default();
        let sizes = ToastMeasureSizes {
            label_size_px: ToastStack::LABEL_SIZE_PTS,
            detail_size_px: ToastStack::DETAIL_SIZE_PTS,
            icon_size_px: ToastStack::LABEL_SIZE_PTS,
            ppp: 1.0,
        };
        let detail = "no such file";
        let mut stack = ToastStack::default();
        stack.error("t", Some(detail.to_owned()));
        let (mut inputs, _) = stack.measure_inputs(&rs, &mut fm, sizes, Instant::now());
        let input = inputs.remove(0);
        let (text, metrics) = fit_text(&rs.text, detail, sizes.detail_size_px, 1000.0, &mut fm);
        assert_eq!(text, detail);
        assert_eq!(input.detail_lines, [text]);
        assert_eq!(input.detail, metrics);
        // Measured once, as before: an info toast, which never wraps, with a
        // label of the same length costs the same.
        let mut info = ToastStack::default();
        info.info("t!", Some(detail.to_owned()));
        assert_eq!(
            chars_measured(&stack, &mut fm),
            chars_measured(&info, &mut fm)
        );
        let (_, height) = settled_pill_size(&input, 1.0);
        let one_line =
            PILL_PAD_Y_PTS.mul_add(2.0, input.label.height) + DETAIL_GAP_PTS + metrics.height;
        assert!((height - one_line.max(MIN_PILL_HEIGHT_PTS)).abs() < 0.01);
    }

    #[test]
    fn wrap_text_keeps_every_character_within_the_width() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        for (raw, joiner) in [
            (
                "/home/someone/.config/freminal/layouts/a-long_name.toml.bak",
                "",
            ),
            ("cannot open the file because it is a directory", " "),
            ("mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm", ""),
        ] {
            let (lines, metrics) = wrap_text(&renderer, raw, 12.0, 120.0, 20, &mut fm);
            assert!(lines.len() > 1, "{lines:?}");
            assert_eq!(lines.join(joiner), raw, "nothing is lost");
            assert!(metrics.width <= 120.0);
            for line in &lines {
                assert!(renderer.measure(line, 12.0, &mut fm).width <= metrics.width);
            }
        }
    }

    /// A width no character fits still ends, one character to a line.
    #[test]
    fn wrap_text_ends_even_when_nothing_fits() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let (lines, _) = wrap_text(&renderer, "abc", 12.0, 0.5, 6, &mut fm);
        assert!(lines.len() <= 6, "{lines:?}");
    }

    #[test]
    fn only_an_error_detail_wraps() {
        let mut fm = test_font_manager();
        let rs = ToastRenderState::default();
        let sizes = ToastMeasureSizes {
            label_size_px: ToastStack::LABEL_SIZE_PTS,
            detail_size_px: ToastStack::DETAIL_SIZE_PTS,
            icon_size_px: ToastStack::LABEL_SIZE_PTS,
            ppp: 1.0,
        };
        let long = "several words ".repeat(12);
        let mut stack = ToastStack::default();
        stack.info("info", Some(long.clone()));
        stack.error("error", Some(long));
        let (inputs, _) = stack.measure_inputs(&rs, &mut fm, sizes, Instant::now());
        assert_eq!(inputs[0].detail_lines.len(), 1);
        assert!(inputs[1].detail_lines.len() > 1);
        assert!(settled_pill_size(&inputs[1], 1.0).1 > settled_pill_size(&inputs[0], 1.0).1);
    }

    #[test]
    fn wrapped_lines_are_drawn_below_each_other_inside_the_pill() {
        let mut input = test_input(0, 100.0, DetailLine::Present, SETTLED_ANIM);
        input.detail_lines = vec!["one".to_owned(), "two".to_owned(), "three".to_owned()];
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let out = layout_toasts(
            &[input],
            ToastPosition::TopRightStack,
            geom,
            &egui::Visuals::dark(),
            1.0,
        )
        .remove(0);
        let lines = &out.runs[2..5];
        assert_eq!(lines[2].text, "three");
        for pair in lines.windows(2) {
            assert!((pair[1].baseline_y - pair[0].baseline_y - 16.0).abs() < 0.01);
        }
        assert!(lines[2].baseline_y + 4.0 <= out.pill.y + out.pill.height - PILL_PAD_Y_PTS + 0.01);
    }

    // -----------------------------------------------------------------
    //  measure_inputs — end-to-end: truncation keeps the pill within the
    //  clamp, short toasts are unaffected.
    // -----------------------------------------------------------------

    #[test]
    fn measure_inputs_leaves_a_short_toast_unchanged() {
        let mut stack = ToastStack::default();
        let rs = ToastRenderState::default();
        // `test_font_manager()` does real font loading and can take
        // meaningfully long (well over `ANIM_IN`'s 300ms) on a cold cache or
        // loaded CI runner — see the `flaky-tests-are-bugs` skill. Do it
        // BEFORE pushing the toast, so no real wall-clock time elapses
        // between `push` (which stamps `created = Instant::now()`) and the
        // `Instant::now()` passed to `measure_inputs` below, and the
        // any-animating assertion cannot flake on setup being slow.
        let mut fm = test_font_manager();
        stack.error("short", None);
        let ppp = 1.0;
        let sizes = ToastMeasureSizes {
            label_size_px: ToastStack::LABEL_SIZE_PTS * ppp,
            detail_size_px: ToastStack::DETAIL_SIZE_PTS * ppp,
            icon_size_px: ToastStack::LABEL_SIZE_PTS * ppp,
            ppp,
        };
        let (inputs, any_animating) = stack.measure_inputs(&rs, &mut fm, sizes, Instant::now());
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].label_text, "Error: short");
        assert!(!inputs[0].label_text.ends_with('…'));
        // Measured immediately after `push`, so the toast is
        // still within its entry-animation window (age 0 < `ANIM_IN`).
        assert!(
            any_animating,
            "a just-pushed toast must report as animating (entry fade in progress)"
        );
    }

    #[test]
    fn measure_inputs_truncates_long_detail_and_pill_stays_within_max_width() {
        let mut stack = ToastStack::default();
        // A raw multi-line GLSL compile log, the real trigger path
        // (`push_error_toast("Shader error", Some(msg))`) that produced the
        // overflow this fixes.
        let long_detail = "ERROR: 0:12: 'foo' : undeclared identifier\n".repeat(20);
        let rs = ToastRenderState::default();
        // See the comment in `measure_inputs_leaves_a_short_toast_unchanged`:
        // font-manager construction happens BEFORE the push so no real time
        // elapses between `push` and the `any_animating` measurement below.
        let mut fm = test_font_manager();
        stack.error("Shader error", Some(long_detail));
        let ppp = 1.0;
        let sizes = ToastMeasureSizes {
            label_size_px: ToastStack::LABEL_SIZE_PTS * ppp,
            detail_size_px: ToastStack::DETAIL_SIZE_PTS * ppp,
            icon_size_px: ToastStack::LABEL_SIZE_PTS * ppp,
            ppp,
        };
        let (inputs, any_animating) = stack.measure_inputs(&rs, &mut fm, sizes, Instant::now());
        assert_eq!(inputs.len(), 1);
        let input = &inputs[0];
        assert!(
            input.detail_lines.iter().all(|line| !line.contains('\n')),
            "no newline should survive into the emitted runs: {:?}",
            input.detail_lines
        );
        assert_eq!(input.detail_lines.len(), MAX_ERROR_DETAIL_LINES);
        assert!(input.detail_lines.last().unwrap().ends_with('…'));
        // Same reasoning as the short-toast test above.
        assert!(
            any_animating,
            "a just-pushed toast must report as animating (entry fade in progress)"
        );

        let (width, _height) = settled_pill_size(input, ppp);
        assert!(
            width <= MAX_PILL_WIDTH_PTS.mul_add(ppp, 0.01),
            "pill width ({width}) must stay within the max-width clamp"
        );
    }

    // -----------------------------------------------------------------
    //  layout_toasts — pure geometry
    // -----------------------------------------------------------------

    #[test]
    fn top_right_stack_places_second_toast_below_first() {
        let inputs = [
            test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(1, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(&inputs, ToastPosition::TopRightStack, geom, &visuals, 1.0);

        assert_eq!(out.len(), 2);
        let gap = TOAST_STACK_GAP_PTS; // ppp == 1.0
        assert!(
            (out[1].pill.y - out[0].pill.y - (out[0].pill.height + gap)).abs() < 0.01,
            "second toast must sit `height + gap` below the first: {} vs {}",
            out[1].pill.y,
            out[0].pill.y + out[0].pill.height + gap
        );

        // Both right edges align near the window's right edge.
        let right0 = out[0].pill.x + out[0].pill.width;
        let right1 = out[1].pill.x + out[1].pill.width;
        assert!((right0 - right1).abs() < 0.01);
        let expected_right = test_window_rect().max.x - STACK_RIGHT_INSET_PTS;
        assert!((right0 - expected_right).abs() < 0.01);
    }

    /// The neutral border width flows end-to-end from
    /// `visuals.window_stroke.width` (scaled by ppp) into the final
    /// [`ToastQuad.border_width`], and the border color comes from
    /// `window_stroke.color`. This is the plumbing the visual redesign adds;
    /// `toast_colors` alone (unit-tested elsewhere) doesn't prove it reaches
    /// the quad through `layout_toasts`.
    #[test]
    fn border_width_flows_from_window_stroke_into_quad() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let mut visuals = egui::Visuals::dark();
        visuals.window_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(90, 92, 96));

        let ppp = 2.0;
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            ppp,
        );

        assert_eq!(out.len(), 1);
        // window_stroke.width (1.5 pt) * ppp (2.0) = 3.0 physical px, and the
        // settled (scale 1.0) pill is far larger than 2 * 3.0, so the
        // half-dimension clamp does not bite here.
        let expected = 1.5 * ppp;
        assert!(
            (out[0].pill.border_width - expected).abs() < 0.01,
            "border_width must be window_stroke.width * ppp, got {}",
            out[0].pill.border_width
        );
        // Border color is the neutral stroke color, fully opaque.
        assert!((out[0].pill.border_color[0] - 90.0 / 255.0).abs() < 1e-3);
        assert!((out[0].pill.border_color[3] - 1.0).abs() < 1e-3);
    }

    /// The border width is clamped to half the pill's smaller (animated)
    /// dimension so a chunky border on a tiny mid-scale-in pill can't cross
    /// the pill center and invert. Force the clamp with an absurd stroke
    /// width and a small-scale entry animation.
    #[test]
    fn border_width_clamped_to_half_smaller_dimension() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let mut visuals = egui::Visuals::dark();
        // Absurdly thick stroke to force the clamp.
        visuals.window_stroke = egui::Stroke::new(1000.0, egui::Color32::from_rgb(90, 92, 96));

        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, ENTRY_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );

        assert_eq!(out.len(), 1);
        let pill = out[0].pill;
        let half_min = pill.width.min(pill.height) / 2.0;
        assert!(
            pill.border_width <= half_min + 0.01,
            "border_width {} must be clamped to <= half the smaller dimension {half_min}",
            pill.border_width
        );
        assert!(
            pill.border_width >= 0.0,
            "border_width must be non-negative"
        );
    }

    #[test]
    fn wider_label_produces_wider_pill_up_to_clamp() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();

        let narrow = layout_toasts(
            &[test_input(0, 50.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        let wide = layout_toasts(
            &[test_input(0, 200.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        assert!(wide[0].pill.width > narrow[0].pill.width);

        // An extremely long label must clamp to the max pill width.
        let huge = layout_toasts(
            &[test_input(0, 10_000.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        assert!((huge[0].pill.width - MAX_PILL_WIDTH_PTS).abs() < 0.01);
    }

    #[test]
    fn detail_line_adds_height() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();

        let without = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        let with_detail = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Present, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        assert!(with_detail[0].pill.height > without[0].pill.height);
        // Detail run must actually be emitted; every toast also gets a
        // trailing dismiss-glyph run.
        assert_eq!(
            with_detail[0].runs.len(),
            4,
            "icon + label + detail + close"
        );
        assert_eq!(without[0].runs.len(), 3, "icon + label + close only");
    }

    #[test]
    fn entry_animation_starts_transparent_and_displaced() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();

        let entry = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, ENTRY_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        let settled = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );

        assert!(entry[0].pill.opacity.abs() < f32::EPSILON);
        assert!(
            entry[0].pill.x > settled[0].pill.x,
            "entry pill (x={}) must be displaced right of the settled pill (x={})",
            entry[0].pill.x,
            settled[0].pill.x
        );
        for run in &entry[0].runs {
            assert!(
                run.color[3].abs() < f32::EPSILON,
                "entry text must be transparent"
            );
        }
        assert!(settled[0].pill.x.is_finite());
        assert!((settled[0].pill.opacity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn settled_animation_is_unslid_and_opaque() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        assert!((out[0].pill.opacity - 1.0).abs() < f32::EPSILON);
        // The icon/label/detail runs are fully opaque when settled; the
        // trailing dismiss-glyph run is intentionally dimmed to read as a
        // secondary affordance (see `build_text_runs`), so it is checked
        // separately: still visible, but strictly less opaque.
        let (close_run, primary_runs) = out[0].runs.split_last().expect("at least one run");
        for run in primary_runs {
            assert!((run.color[3] - 1.0).abs() < f32::EPSILON);
        }
        assert!(
            close_run.color[3] > 0.0,
            "close glyph must still be visible"
        );
        assert!(
            close_run.color[3] < 1.0,
            "close glyph is dimmed relative to primary text"
        );
    }

    #[test]
    fn window_centered_centers_pill_in_window_rect() {
        let window_rect = test_window_rect();
        let geom = ToastGeometry {
            content_rect: window_rect,
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::WindowCentered,
            geom,
            &visuals,
            1.0,
        );
        let pill = &out[0].pill;
        let center_x = pill.x + pill.width / 2.0;
        let center_y = pill.y + pill.height / 2.0;
        assert!((center_x - window_rect.center().x).abs() < 0.01);
        assert!((center_y - window_rect.center().y).abs() < 0.01);
    }

    #[test]
    fn pane_centered_uses_active_pane_rect() {
        let window_rect = test_window_rect();
        let pane_rect =
            egui::Rect::from_min_size(egui::pos2(400.0, 300.0), egui::vec2(400.0, 300.0));
        let geom = ToastGeometry {
            content_rect: window_rect,
            active_pane_rect: Some(pane_rect),
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::PaneCentered,
            geom,
            &visuals,
            1.0,
        );
        let pill = &out[0].pill;
        let center_x = pill.x + pill.width / 2.0;
        let center_y = pill.y + pill.height / 2.0;
        assert!((center_x - pane_rect.center().x).abs() < 0.01);
        assert!((center_y - pane_rect.center().y).abs() < 0.01);
        // Sanity: the pane center differs from the window center in this test.
        assert!((pane_rect.center().x - window_rect.center().x).abs() > 1.0);
    }

    #[test]
    fn pane_centered_falls_back_to_window_rect_when_no_active_pane() {
        let window_rect = test_window_rect();
        let geom = ToastGeometry {
            content_rect: window_rect,
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::PaneCentered,
            geom,
            &visuals,
            1.0,
        );
        let pill = &out[0].pill;
        let center_x = pill.x + pill.width / 2.0;
        let center_y = pill.y + pill.height / 2.0;
        assert!((center_x - window_rect.center().x).abs() < 0.01);
        assert!((center_y - window_rect.center().y).abs() < 0.01);
    }

    #[test]
    fn hit_rect_logical_divides_out_pixels_per_point() {
        let ppp = 2.0;
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            ppp,
        );
        let pill = &out[0].pill;
        let hit = out[0].hit_rect_logical;
        assert!((hit[0] - pill.x / ppp).abs() < 0.01);
        assert!((hit[1] - pill.y / ppp).abs() < 0.01);
        assert!((hit[2] - (pill.x + pill.width) / ppp).abs() < 0.01);
        assert!((hit[3] - (pill.y + pill.height) / ppp).abs() < 0.01);
    }

    #[test]
    fn output_id_matches_input_id() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let inputs = [
            test_input(42, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(7, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let out = layout_toasts(&inputs, ToastPosition::TopRightStack, geom, &visuals, 1.0);
        assert_eq!(out[0].id, 42);
        assert_eq!(out[1].id, 7);
    }

    #[test]
    fn close_glyph_run_sits_inside_the_pill_near_the_right_padding() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let ppp = 1.0;
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            ppp,
        );
        let pill = &out[0].pill;
        // icon + label + close, in that order (no detail on this toast).
        assert_eq!(out[0].runs.len(), 3, "icon + label + close");
        let close_run = &out[0].runs[2];
        assert_eq!(
            close_run.text,
            ChromeIcon::Close.glyph(),
            "final run is the dismiss glyph"
        );

        let pill_left = pill.x;
        let pill_right = pill.x + pill.width;
        let pill_top = pill.y;
        let pill_bottom = pill.y + pill.height;

        // The close glyph sits right of the label origin, within the pill's
        // horizontal extent, and inset from the pill's right edge (the
        // padding reserved for the dismiss button).
        let label_run = &out[0].runs[1];
        assert!(
            close_run.origin_x > label_run.origin_x,
            "close glyph is right of the label"
        );
        assert!(close_run.origin_x > pill_left, "close glyph inside pill");
        assert!(
            close_run.origin_x < pill_right,
            "close glyph inset from the pill's right edge"
        );
        assert!(close_run.baseline_y >= pill_top);
        assert!(close_run.baseline_y <= pill_bottom);
    }

    #[test]
    fn empty_input_produces_empty_output() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        assert!(layout_toasts(&[], ToastPosition::TopRightStack, geom, &visuals, 1.0).is_empty());
    }

    // -----------------------------------------------------------------
    //  resolve_anchor — per-window anchor resolution
    // -----------------------------------------------------------------
    //
    // `resolve_anchor` takes the origin-window comparison as a pre-computed
    // `ToastOriginWindow` rather than a `WindowId` pair, so the anchor
    // rules stay a pure function of plain values. The `WindowId` comparison
    // itself is in `ToastStack::layout_positioned`, tested further down with
    // two `WindowId::for_test` windows.

    #[test]
    fn resolve_anchor_top_right_stack_uses_content_rect_and_ignores_pane() {
        let content_rect = test_window_rect();
        // A resolver that would panic if ever consulted, proving
        // `TopRightStack` never calls it.
        let never_called = |_: PaneId| -> Option<egui::Rect> {
            panic!("TopRightStack must not consult resolve_pane_rect")
        };
        let (position, geom) = resolve_anchor(
            ToastPosition::TopRightStack,
            ToastOriginWindow::This,
            Some(PaneId::first()),
            content_rect,
            &never_called,
        );
        assert_eq!(position, ToastPosition::TopRightStack);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, None);
    }

    #[test]
    fn resolve_anchor_window_centered_uses_content_rect_and_ignores_pane() {
        let content_rect = test_window_rect();
        let never_called = |_: PaneId| -> Option<egui::Rect> {
            panic!("WindowCentered must not consult resolve_pane_rect")
        };
        let (position, geom) = resolve_anchor(
            ToastPosition::WindowCentered,
            ToastOriginWindow::This,
            Some(PaneId::first()),
            content_rect,
            &never_called,
        );
        assert_eq!(position, ToastPosition::WindowCentered);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, None);
    }

    #[test]
    fn resolve_anchor_pane_centered_resolves_in_origin_window() {
        let content_rect = test_window_rect();
        let pane = PaneId::first();
        let pane_rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(30.0, 40.0));
        let resolver = |p: PaneId| (p == pane).then_some(pane_rect);

        let (position, geom) = resolve_anchor(
            ToastPosition::PaneCentered,
            ToastOriginWindow::This,
            Some(pane),
            content_rect,
            &resolver,
        );
        assert_eq!(position, ToastPosition::PaneCentered);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, Some(pane_rect));
    }

    #[test]
    fn resolve_anchor_pane_centered_falls_back_when_not_origin_window() {
        let content_rect = test_window_rect();
        let pane = PaneId::first();
        let pane_rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(30.0, 40.0));
        let resolver = |p: PaneId| (p == pane).then_some(pane_rect);

        let (position, geom) = resolve_anchor(
            ToastPosition::PaneCentered,
            ToastOriginWindow::Other,
            Some(pane),
            content_rect,
            &resolver,
        );
        assert_eq!(position, ToastPosition::WindowCentered);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, None);
    }

    #[test]
    fn resolve_anchor_pane_centered_falls_back_when_no_origin_pane() {
        let content_rect = test_window_rect();
        let never_called =
            |_: PaneId| -> Option<egui::Rect> { panic!("must not be called with no origin pane") };

        let (position, geom) = resolve_anchor(
            ToastPosition::PaneCentered,
            ToastOriginWindow::This,
            None, // no origin pane at all
            content_rect,
            &never_called,
        );
        assert_eq!(position, ToastPosition::WindowCentered);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, None);
    }

    #[test]
    fn resolve_anchor_pane_centered_falls_back_when_pane_rect_unavailable() {
        let content_rect = test_window_rect();
        let pane = PaneId::first();
        // Origin window, origin pane present, but the pane no longer exists
        // in this window (e.g. it closed).
        let always_none = |_: PaneId| -> Option<egui::Rect> { None };

        let (position, geom) = resolve_anchor(
            ToastPosition::PaneCentered,
            ToastOriginWindow::This,
            Some(pane),
            content_rect,
            &always_none,
        );
        assert_eq!(position, ToastPosition::WindowCentered);
        assert_eq!(geom.content_rect, content_rect);
        assert_eq!(geom.active_pane_rect, None);
    }

    // -----------------------------------------------------------------
    //  group_and_layout — per-anchor grouping + order-preserving scatter
    // -----------------------------------------------------------------
    //
    // Deliberately free of `Toast`/`WindowId` (see its own doc comment): the
    // grouping and scatter rules are tested here without a stack.

    #[test]
    fn group_and_layout_preserves_input_order_across_mixed_anchors() {
        let content_rect = test_window_rect();
        let top_right_geom = ToastGeometry {
            content_rect,
            active_pane_rect: None,
        };
        let window_centered_geom = ToastGeometry {
            content_rect,
            active_pane_rect: None,
        };
        let inputs = [
            test_input(1, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(2, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(3, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let anchors = [
            Some((ToastPosition::TopRightStack, top_right_geom)),
            Some((ToastPosition::WindowCentered, window_centered_geom)),
            Some((ToastPosition::TopRightStack, top_right_geom)),
        ];
        let visuals = egui::Visuals::dark();
        let outputs = group_and_layout(&inputs, &anchors, &visuals, 1.0);

        // Same length (all fit), and in `inputs`' original order — required by
        // the hit-testing's "newest last is drawn on top".
        assert_eq!(outputs.len(), 3);
        assert_eq!(
            outputs.iter().map(|o| o.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[test]
    fn group_and_layout_skips_an_input_with_no_anchor_and_keeps_the_rest_in_order() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let inputs = [
            test_input(1, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(2, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(3, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let anchors = [
            Some((ToastPosition::TopRightStack, geom)),
            None,
            Some((ToastPosition::TopRightStack, geom)),
        ];
        let outputs = group_and_layout(&inputs, &anchors, &egui::Visuals::dark(), 1.0);
        let without = [inputs[0].clone(), inputs[2].clone()];
        let direct = layout_toasts(
            &without,
            ToastPosition::TopRightStack,
            geom,
            &egui::Visuals::dark(),
            1.0,
        );

        assert_eq!(ids(&outputs), vec![1, 3], "the unanchored toast is absent");
        assert_eq!(
            outputs
                .iter()
                .map(|o| o.hit_rect_logical)
                .collect::<Vec<_>>(),
            direct
                .iter()
                .map(|o| o.hit_rect_logical)
                .collect::<Vec<_>>(),
            "the others stack as if it were not there"
        );
    }

    #[test]
    fn group_and_layout_stacks_toasts_sharing_the_same_anchor() {
        // Two toasts resolved to the same `TopRightStack` anchor must still
        // stack against EACH OTHER (not just render independently at the
        // same spot) — i.e. `group_and_layout` must match calling
        // `layout_toasts` directly on the whole group.
        let content_rect = test_window_rect();
        let geom = ToastGeometry {
            content_rect,
            active_pane_rect: None,
        };
        let inputs = [
            test_input(10, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(11, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let anchors = [
            Some((ToastPosition::TopRightStack, geom)),
            Some((ToastPosition::TopRightStack, geom)),
        ];
        let visuals = egui::Visuals::dark();
        let grouped = group_and_layout(&inputs, &anchors, &visuals, 1.0);
        let direct = layout_toasts(&inputs, ToastPosition::TopRightStack, geom, &visuals, 1.0);

        assert_eq!(grouped.len(), direct.len());
        for (g, d) in grouped.iter().zip(direct.iter()) {
            assert_eq!(g.id, d.id);
            assert!((g.pill.x - d.pill.x).abs() < 0.01);
            assert!((g.pill.y - d.pill.y).abs() < 0.01);
        }
    }

    #[test]
    fn group_and_layout_separates_different_pane_centered_anchors() {
        // Two toasts both `PaneCentered`, but resolved against DIFFERENT
        // pane rects, must land in different groups (and therefore not
        // stack against each other) — grouping keys on the resolved rect,
        // not just the `ToastPosition` discriminant.
        let content_rect = test_window_rect();
        let pane_left_rect =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
        let pane_right_rect =
            egui::Rect::from_min_size(egui::pos2(400.0, 0.0), egui::vec2(200.0, 200.0));
        let geom_left = ToastGeometry {
            content_rect,
            active_pane_rect: Some(pane_left_rect),
        };
        let geom_right = ToastGeometry {
            content_rect,
            active_pane_rect: Some(pane_right_rect),
        };
        let inputs = [
            test_input(1, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(2, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let anchors = [
            Some((ToastPosition::PaneCentered, geom_left)),
            Some((ToastPosition::PaneCentered, geom_right)),
        ];
        let visuals = egui::Visuals::dark();
        let outputs = group_and_layout(&inputs, &anchors, &visuals, 1.0);

        // Each toast centers within its OWN pane rect, not a shared stack —
        // their pill centers must differ (pane A and pane B are disjoint).
        assert_eq!(outputs.len(), 2);
        assert!(
            (outputs[0].pill.x - outputs[1].pill.x).abs() > 1.0,
            "toasts centered in disjoint panes must not share an x position"
        );
    }

    #[test]
    fn group_and_layout_merges_coincident_centered_anchors() {
        // Regression: a `PaneCentered` toast
        // whose pane rect equals the window content rect (the common
        // single-pane case) and a `WindowCentered` toast center on the SAME
        // rect. They must share one group and STACK (distinct y positions),
        // not be laid out independently and rendered exactly on top of each
        // other (which would occlude — and, via `topmost_hit`, make
        // un-dismissable — the older toast until it expires).
        let content_rect = test_window_rect();
        let pane_geom = ToastGeometry {
            content_rect,
            // Pane rect == content rect: the single-pane / unsplit case.
            active_pane_rect: Some(content_rect),
        };
        let window_geom = ToastGeometry {
            content_rect,
            active_pane_rect: None,
        };
        let inputs = [
            test_input(1, 100.0, DetailLine::Absent, SETTLED_ANIM),
            test_input(2, 100.0, DetailLine::Absent, SETTLED_ANIM),
        ];
        let anchors = [
            Some((ToastPosition::PaneCentered, pane_geom)),
            Some((ToastPosition::WindowCentered, window_geom)),
        ];
        let visuals = egui::Visuals::dark();
        let outputs = group_and_layout(&inputs, &anchors, &visuals, 1.0);

        assert_eq!(outputs.len(), 2);
        // Same center column (one shared centered stack) ...
        assert!(
            (outputs[0].pill.x - outputs[1].pill.x).abs() < 0.01,
            "coincident centered toasts must share the same center x (one stack)"
        );
        // ... but stacked vertically, never overlapping.
        assert!(
            (outputs[0].pill.y - outputs[1].pill.y).abs() > 1.0,
            "coincident centered toasts must stack vertically, not overlap"
        );
    }

    #[test]
    fn layout_key_collapses_coincident_centered_but_keeps_top_right_distinct() {
        let content_rect = test_window_rect();
        let window_geom = ToastGeometry {
            content_rect,
            active_pane_rect: None,
        };
        let pane_eq_geom = ToastGeometry {
            content_rect,
            active_pane_rect: Some(content_rect),
        };
        let pane_diff_geom = ToastGeometry {
            content_rect,
            active_pane_rect: Some(egui::Rect::from_min_size(
                egui::pos2(400.0, 0.0),
                egui::vec2(200.0, 200.0),
            )),
        };
        // Window-centered and pane-centered-on-the-same-rect share a key.
        assert_eq!(
            layout_key(ToastPosition::WindowCentered, window_geom),
            layout_key(ToastPosition::PaneCentered, pane_eq_geom)
        );
        // A pane centered on a DIFFERENT rect does not.
        assert_ne!(
            layout_key(ToastPosition::WindowCentered, window_geom),
            layout_key(ToastPosition::PaneCentered, pane_diff_geom)
        );
        // Top-right is never a centered key.
        assert_eq!(layout_key(ToastPosition::TopRightStack, window_geom), None);
    }

    // -----------------------------------------------------------------
    //  Pure color helpers
    // -----------------------------------------------------------------

    #[test]
    fn color32_to_rgba_is_straight_normalized() {
        let c = egui::Color32::from_rgba_unmultiplied(255, 128, 0, 64);
        let rgba = color32_to_rgba(c);
        assert!((rgba[0] - 1.0).abs() < f32::EPSILON);
        assert!((rgba[1] - 128.0 / 255.0).abs() < f32::EPSILON);
        assert!(rgba[2].abs() < f32::EPSILON);
        assert!((rgba[3] - 64.0 / 255.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_icon_run_draws_the_input_icon_glyph() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let default_input = test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM);
        let overridden = ToastLayoutInput {
            icon_glyph: ChromeIcon::SystemMonitor,
            ..default_input.clone()
        };
        let run_text = |input: &ToastLayoutInput| {
            let out = layout_toasts(
                std::slice::from_ref(input),
                ToastPosition::TopRightStack,
                geom,
                &visuals,
                1.0,
            );
            out[0].runs[0].text.clone()
        };
        assert_eq!(run_text(&default_input), ToastKind::Info.icon().glyph());
        assert_eq!(run_text(&overridden), ChromeIcon::SystemMonitor.glyph());
    }

    fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] < b[2] - 0.01 && b[0] < a[2] - 0.01 && a[1] < b[3] - 0.01 && b[1] < a[3] - 0.01
    }

    #[test]
    fn a_button_row_grows_the_pill_to_hold_it() {
        let plain = buttons_output(Vec::new(), DetailLine::Absent, SETTLED_ANIM, 1.0);
        let with = buttons_output(
            vec![button_input("OK", 40.0)],
            DetailLine::Absent,
            SETTLED_ANIM,
            1.0,
        );
        assert!(with.pill.height > plain.pill.height);
        let last = with.button_rects_logical[0];
        assert!(
            last[3] <= with.hit_rect_logical[3] - PILL_PAD_Y_PTS + 0.01,
            "the bottom padding is kept"
        );
    }

    #[test]
    fn many_long_buttons_wrap_onto_rows_without_overlap_or_overflow() {
        for ppp in [1.0_f32, 2.0] {
            let buttons = (0..8).map(|i| button_input(&format!("long {i}"), 120.0 * ppp));
            let out = buttons_output(buttons.collect(), DetailLine::Present, SETTLED_ANIM, ppp);

            let rects = &out.button_rects_logical;
            assert_eq!(rects.len(), 8);
            let mut rows: Vec<f32> = rects.iter().map(|r| r[1]).collect();
            rows.dedup_by(|a, b| (*a - *b).abs() < 0.01);
            assert!(
                rows.len() >= 2,
                "ppp={ppp}: expected wrapping, got {rows:?}"
            );
            assert!(
                out.pill.width <= MAX_PILL_WIDTH_PTS.mul_add(ppp, 0.01),
                "ppp={ppp}: pill width {}",
                out.pill.width
            );
            for (i, rect) in rects.iter().enumerate() {
                assert!(
                    rect_inside(*rect, out.hit_rect_logical),
                    "ppp={ppp}: {rect:?}"
                );
                for other in &rects[i + 1..] {
                    assert!(
                        !rects_overlap(*rect, *other),
                        "ppp={ppp}: {rect:?} {other:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dismiss_rect_is_inside_the_pill_and_contains_the_close_glyph_centre() {
        for ppp in [1.0_f32, 2.0] {
            for detail_line in [DetailLine::Absent, DetailLine::Present] {
                let geom = ToastGeometry {
                    content_rect: test_window_rect(),
                    active_pane_rect: None,
                };
                let visuals = egui::Visuals::dark();
                let input = test_input(0, 100.0, detail_line, SETTLED_ANIM);
                let out = layout_toasts(
                    std::slice::from_ref(&input),
                    ToastPosition::TopRightStack,
                    geom,
                    &visuals,
                    ppp,
                );
                let hit = out[0].hit_rect_logical;
                let dismiss = out[0].dismiss_rect_logical;
                assert!(dismiss[0] >= hit[0] && dismiss[1] >= hit[1]);
                assert!(dismiss[2] <= hit[2] && dismiss[3] <= hit[3]);
                assert!((dismiss[2] - dismiss[0] - CLOSE_SIZE_PTS).abs() < 0.01);
                assert!((dismiss[3] - dismiss[1] - CLOSE_SIZE_PTS).abs() < 0.01);

                // The close glyph run is the last one; its centre (physical
                // px) converted to logical must be inside the dismiss rect.
                let run = out[0].runs.last().unwrap();
                assert_eq!(run.text, ChromeIcon::Close.glyph());
                let centre = egui::pos2(
                    (run.origin_x + input.close.width / 2.0) / ppp,
                    (run.baseline_y - input.close.ascent + input.close.height / 2.0) / ppp,
                );
                assert!(
                    rect_contains(dismiss, centre),
                    "ppp={ppp} detail={detail_line:?}: {centre:?} not in {dismiss:?}"
                );
            }
        }
    }

    #[test]
    fn dismiss_rect_stays_inside_hit_rect_mid_animation() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let visuals = egui::Visuals::dark();
        let out = layout_toasts(
            &[test_input(0, 100.0, DetailLine::Absent, ENTRY_ANIM)],
            ToastPosition::TopRightStack,
            geom,
            &visuals,
            1.0,
        );
        let hit = out[0].hit_rect_logical;
        let dismiss = out[0].dismiss_rect_logical;
        assert!(dismiss[0] >= hit[0] && dismiss[1] >= hit[1]);
        assert!(dismiss[2] <= hit[2] && dismiss[3] <= hit[3]);
    }

    // -----------------------------------------------------------------
    //  overflow, window-aware layout, measurement, light pills
    // -----------------------------------------------------------------

    /// A toast tall enough that a few of them overflow an ordinary window:
    /// a detail line and eight wide buttons that wrap onto four rows.
    fn tall_input(id: u64) -> ToastLayoutInput {
        let mut input = test_input(id, 100.0, DetailLine::Present, SETTLED_ANIM);
        input.buttons = (0..8)
            .map(|i| button_input(&format!("button {i}"), 120.0))
            .collect();
        input
    }

    fn rect_of_height(height: f32) -> ToastGeometry {
        ToastGeometry {
            content_rect: egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(800.0, height),
            ),
            active_pane_rect: None,
        }
    }

    fn ids(outputs: &[ToastLayoutOutput]) -> Vec<u64> {
        outputs.iter().map(|o| o.id).collect()
    }

    #[test]
    fn toasts_that_would_extend_below_the_content_rect_are_not_laid_out() {
        let inputs: Vec<_> = (0..5).map(tall_input).collect();
        let visuals = egui::Visuals::dark();
        for ppp in [1.0_f32, 2.0] {
            let geom = rect_of_height(600.0);
            let out = layout_toasts(&inputs, ToastPosition::TopRightStack, geom, &visuals, ppp);

            assert!(
                !out.is_empty() && out.len() < inputs.len(),
                "ppp={ppp}: some but not all fit, got {}",
                out.len()
            );
            // Oldest first: what waits is always the newest.
            assert_eq!(
                ids(&out),
                (0..u64::try_from(out.len()).unwrap()).collect::<Vec<_>>()
            );
            let bottom = geom.content_rect.max.y;
            for o in &out {
                assert!(
                    o.hit_rect_logical[3] <= bottom + 0.01,
                    "ppp={ppp}: toast {} ends at {} past {bottom}",
                    o.id,
                    o.hit_rect_logical[3]
                );
            }
            // One more would not have fit.
            let one_more = layout_toasts(
                &inputs[..=out.len()],
                ToastPosition::TopRightStack,
                geom,
                &visuals,
                ppp,
            );
            assert_eq!(one_more.len(), out.len(), "ppp={ppp}");
        }
    }

    #[test]
    fn a_taller_window_places_the_waiting_toasts() {
        let inputs: Vec<_> = (0..5).map(tall_input).collect();
        let visuals = egui::Visuals::dark();
        let small = layout_toasts(
            &inputs,
            ToastPosition::TopRightStack,
            rect_of_height(600.0),
            &visuals,
            1.0,
        );
        let large = layout_toasts(
            &inputs,
            ToastPosition::TopRightStack,
            rect_of_height(2000.0),
            &visuals,
            1.0,
        );
        assert!(small.len() < 5);
        assert_eq!(ids(&large), vec![0, 1, 2, 3, 4], "space freed, all placed");
        // The toasts that were placed before keep their positions.
        for (a, b) in small.iter().zip(&large) {
            assert!((a.pill.y - b.pill.y).abs() < 0.01);
        }
    }

    #[test]
    fn the_oldest_toast_is_placed_even_in_a_window_too_short_for_it() {
        let inputs: Vec<_> = (0..3).map(tall_input).collect();
        let out = layout_toasts(
            &inputs,
            ToastPosition::TopRightStack,
            rect_of_height(80.0),
            &egui::Visuals::dark(),
            1.0,
        );
        assert_eq!(
            ids(&out),
            vec![0],
            "an unexpirable toast must stay dismissable in a tiny window"
        );
    }

    #[test]
    fn a_centered_stack_that_overflows_is_trimmed_and_stays_inside_the_rect() {
        let inputs: Vec<_> = (0..5).map(tall_input).collect();
        let geom = rect_of_height(600.0);
        let out = layout_toasts(
            &inputs,
            ToastPosition::WindowCentered,
            geom,
            &egui::Visuals::dark(),
            1.0,
        );
        assert!(!out.is_empty() && out.len() < 5);
        let top = out.first().map(|o| o.hit_rect_logical[1]).unwrap();
        let bottom = out.last().map(|o| o.hit_rect_logical[3]).unwrap();
        assert!(top >= -0.01, "starts inside the rect: {top}");
        assert!(bottom <= 600.01, "ends inside the rect: {bottom}");
    }

    #[test]
    fn group_and_layout_drops_only_the_toasts_that_do_not_fit_keeping_order() {
        let content_rect = rect_of_height(600.0).content_rect;
        let top_right = (
            ToastPosition::TopRightStack,
            ToastGeometry {
                content_rect,
                active_pane_rect: None,
            },
        );
        let centered = (
            ToastPosition::WindowCentered,
            ToastGeometry {
                content_rect,
                active_pane_rect: None,
            },
        );
        let mut inputs: Vec<_> = (1..=5).map(tall_input).collect();
        inputs.push(test_input(6, 100.0, DetailLine::Absent, SETTLED_ANIM));
        let mut anchors = vec![Some(top_right); 5];
        anchors.push(Some(centered));

        let out = group_and_layout(&inputs, &anchors, &egui::Visuals::dark(), 1.0);

        assert_eq!(
            ids(&out),
            vec![1, 2, 3, 6],
            "the two newest top-right toasts wait; the centered one is unaffected"
        );
    }

    #[test]
    fn layout_positioned_places_a_pane_toast_only_in_its_origin_window() {
        let (window_a, window_b) = (WindowId::for_test(1), WindowId::for_test(2));
        let pane = PaneId::first();
        let pane_rect =
            egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(200.0, 200.0));
        let resolver = |p: PaneId| (p == pane).then_some(pane_rect);

        let mut stack = ToastStack::default();
        stack.push_positioned(
            ToastKind::Info,
            "copied",
            None,
            ToastPlacement::pane_centered(window_a, pane),
        );
        let inputs = [test_input(
            stack.entries[0].id,
            100.0,
            DetailLine::Absent,
            SETTLED_ANIM,
        )];
        let visuals = egui::Visuals::dark();
        let layout_in = |window| {
            stack.layout_positioned(
                &inputs,
                window,
                test_window_rect(),
                &resolver,
                &visuals,
                1.0,
            )
        };
        let centre = |out: &ToastLayoutOutput| {
            let [x0, y0, x1, y1] = out.hit_rect_logical;
            egui::pos2(x0.midpoint(x1), y0.midpoint(y1))
        };

        let in_a = layout_in(window_a);
        let in_b = layout_in(window_b);

        assert_eq!(in_a.len(), 1);
        assert_eq!(in_b.len(), 1);
        let pane_centre = centre(&in_a[0]);
        assert!((pane_centre.x - pane_rect.center().x).abs() < 0.01);
        assert!((pane_centre.y - pane_rect.center().y).abs() < 0.01);
        // Another window falls back to centring on its own content rect.
        let window_centre = centre(&in_b[0]);
        assert!((window_centre.x - test_window_rect().center().x).abs() < 0.01);
        assert!((window_centre.y - test_window_rect().center().y).abs() < 0.01);
    }

    #[test]
    fn layout_positioned_leaves_an_origin_window_toast_out_of_other_windows() {
        let (window_a, window_b) = (WindowId::for_test(1), WindowId::for_test(2));
        let pane = PaneId::first();
        let pane_rect =
            egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(200.0, 200.0));
        let resolver = |p: PaneId| (p == pane).then_some(pane_rect);

        let mut stack = ToastStack::default();
        stack.push_positioned(
            ToastKind::Info,
            "reset",
            None,
            ToastPlacement::pane_centered_in_origin_window(window_a, pane),
        );
        let inputs = [test_input(
            stack.entries[0].id,
            100.0,
            DetailLine::Absent,
            SETTLED_ANIM,
        )];
        let visuals = egui::Visuals::dark();
        let layout_in = |window, resolve: &dyn Fn(PaneId) -> Option<egui::Rect>| {
            stack.layout_positioned(
                &inputs,
                window,
                test_window_rect(),
                &|p| resolve(p),
                &visuals,
                1.0,
            )
        };

        let in_a = layout_in(window_a, &resolver);
        assert_eq!(in_a.len(), 1);
        let [x0, y0, x1, y1] = in_a[0].hit_rect_logical;
        assert!((x0.midpoint(x1) - pane_rect.center().x).abs() < 0.01);
        assert!((y0.midpoint(y1) - pane_rect.center().y).abs() < 0.01);

        assert!(
            layout_in(window_b, &resolver).is_empty(),
            "a foreign window must not draw an origin-window-only toast"
        );

        // In its origin window a closed pane still falls back to window-centred.
        let in_a_gone = layout_in(window_a, &|_| None);
        assert_eq!(in_a_gone.len(), 1);
        let [x0, _, x1, _] = in_a_gone[0].hit_rect_logical;
        assert!((x0.midpoint(x1) - test_window_rect().center().x).abs() < 0.01);
    }

    /// Where a toast placed at `placement` is drawn in `window`, when its
    /// origin pane (if it has one) is in `pane_rect`'s corner of the window.
    fn drawn_at(placement: ToastPlacement, window: WindowId) -> [f32; 4] {
        let pane_rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 150.0));
        let mut stack = ToastStack::default();
        stack.push_positioned(ToastKind::Info, "said", None, placement);
        let inputs = [test_input(
            stack.entries[0].id,
            100.0,
            DetailLine::Present,
            SETTLED_ANIM,
        )];
        let out = stack.layout_positioned(
            &inputs,
            window,
            test_window_rect(),
            &|_| Some(pane_rect),
            &egui::Visuals::dark(),
            1.0,
        );
        assert_eq!(out.len(), 1, "every window draws it");
        out[0].hit_rect_logical
    }

    #[test]
    fn an_origin_pane_does_not_move_a_window_placed_toast() {
        let (origin_window, other_window) = (WindowId::for_test(1), WindowId::for_test(2));
        let origin = Some((origin_window, PaneId::first()));

        for placement in [ToastPlacement::WINDOW_CENTERED, ToastPlacement::TOP_RIGHT] {
            for window in [origin_window, other_window] {
                let with_origin = ToastPlacement {
                    origin,
                    ..placement
                };
                assert_eq!(
                    drawn_at(with_origin, window).map(f32::to_bits),
                    drawn_at(placement, window).map(f32::to_bits),
                    "{placement:?} in {window:?}"
                );
            }
        }

        // The same origin does move a pane-centred toast, so the pane's rect
        // is one this test could have noticed.
        let pane = ToastPlacement::pane_centered(origin_window, PaneId::first());
        assert_ne!(
            drawn_at(pane, origin_window).map(f32::to_bits),
            drawn_at(ToastPlacement::WINDOW_CENTERED, origin_window).map(f32::to_bits)
        );
    }

    #[test]
    fn has_toast_at_matches_an_origin_window_placement_only_exactly() {
        let window = WindowId::for_test(1);
        let pane = PaneId::first();
        let narrow = ToastPlacement::pane_centered_in_origin_window(window, pane);
        let wide = ToastPlacement::pane_centered(window, pane);
        let mut stack = ToastStack::default();
        stack.push_positioned(ToastKind::Info, "reset", None, narrow);

        assert!(stack.has_toast_at(narrow, "reset"));
        assert!(!stack.has_toast_at(wide, "reset"));
    }

    #[test]
    fn layout_positioned_falls_back_when_the_origin_pane_is_gone() {
        let window = WindowId::for_test(1);
        let mut stack = ToastStack::default();
        stack.push_positioned(
            ToastKind::Info,
            "copied",
            None,
            ToastPlacement::pane_centered(window, PaneId::first()),
        );
        let inputs = [test_input(
            stack.entries[0].id,
            100.0,
            DetailLine::Absent,
            SETTLED_ANIM,
        )];
        let none = |_: PaneId| -> Option<egui::Rect> { None };
        let out = stack.layout_positioned(
            &inputs,
            window,
            test_window_rect(),
            &none,
            &egui::Visuals::dark(),
            1.0,
        );
        let [x0, _, x1, _] = out[0].hit_rect_logical;
        assert!((x0.midpoint(x1) - test_window_rect().center().x).abs() < 0.01);
    }

    #[test]
    fn layout_positioned_keeps_entry_order_across_window_dependent_anchors() {
        let (window_a, window_b) = (WindowId::for_test(1), WindowId::for_test(2));
        let pane = PaneId::first();
        let pane_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(300.0, 300.0));
        let resolver = |p: PaneId| (p == pane).then_some(pane_rect);

        let mut stack = ToastStack::default();
        stack.info("top right", None);
        stack.push_positioned(
            ToastKind::Info,
            "pane",
            None,
            ToastPlacement::pane_centered(window_a, pane),
        );
        stack.error("top right too", None);
        let inputs: Vec<_> = stack
            .entries
            .iter()
            .map(|t| test_input(t.id, 100.0, DetailLine::Absent, SETTLED_ANIM))
            .collect();
        let expected: Vec<u64> = stack.entries.iter().map(|t| t.id).collect();
        let visuals = egui::Visuals::dark();

        for window in [window_a, window_b] {
            let out = stack.layout_positioned(
                &inputs,
                window,
                test_window_rect(),
                &resolver,
                &visuals,
                1.0,
            );
            assert_eq!(ids(&out), expected);
        }
    }

    #[test]
    fn measure_buttons_fits_long_labels_within_the_button_width() {
        let renderer = ToastTextRenderer::new();
        let mut fm = test_font_manager();
        let labels = vec!["OK".to_owned(), "x".repeat(500), "two\nlines".to_owned()];
        for ppp in [1.0_f32, 2.0] {
            let buttons = measure_buttons(&labels, &renderer, 12.0 * ppp, ppp, &mut fm);
            let budget = 2.0_f32.mul_add(-BUTTON_PAD_X_PTS, MAX_BUTTON_WIDTH_PTS) * ppp;

            assert_eq!(buttons.len(), 3);
            assert_eq!(buttons[0].label_text, "OK", "a short label is untouched");
            assert!(
                buttons[1].label_text.ends_with('…') && buttons[1].label_text.chars().count() < 500,
                "ppp={ppp}: a long label is truncated with an ellipsis"
            );
            for b in &buttons {
                assert!(
                    b.label.width <= budget,
                    "ppp={ppp}: {} wide exceeds {budget}",
                    b.label.width
                );
                let expected_size = 12.0 * ppp;
                assert!((b.size_px - expected_size).abs() < f32::EPSILON);
            }
            assert_eq!(
                buttons[2].label_text, "two lines",
                "whitespace is normalised"
            );
            // A fitted button never exceeds the maximum button width.
            let widest = buttons
                .iter()
                .map(|b| b.label.width)
                .fold(0.0_f32, f32::max);
            let padded = (2.0 * BUTTON_PAD_X_PTS).mul_add(ppp, widest);
            let max_width = MAX_BUTTON_WIDTH_PTS * ppp;
            assert!(padded <= max_width + 0.01);
        }
    }

    #[test]
    fn buttons_darken_on_a_light_pill_and_lighten_on_a_dark_one() {
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let mut input = test_input(0, 100.0, DetailLine::Absent, SETTLED_ANIM);
        input.buttons = vec![button_input("OK", 40.0)];
        for (visuals, tint) in [
            (egui::Visuals::light(), ButtonTint::Darken),
            (egui::Visuals::dark(), ButtonTint::Lighten),
        ] {
            let out = layout_toasts(
                std::slice::from_ref(&input),
                ToastPosition::TopRightStack,
                geom,
                &visuals,
                1.0,
            )
            .remove(0);
            assert_eq!(out.button_tint, tint);
            let (pill, button) = (out.pill.color_top[0], out.button_quads[0].color_top[0]);
            match tint {
                ButtonTint::Darken => assert!(button < pill, "{button} not darker than {pill}"),
                ButtonTint::Lighten => assert!(button > pill, "{button} not lighter than {pill}"),
            }
        }
    }

    const MID_ANIM: ToastAnim = ToastAnim {
        opacity: 0.5,
        slide_x: 12.0,
        scale: 0.96,
    };

    #[test]
    fn buttons_stay_inside_the_pill_at_ppp_two_mid_animation() {
        for ppp in [1.0_f32, 2.0] {
            for anim in [ENTRY_ANIM, MID_ANIM, SETTLED_ANIM] {
                let buttons = (0..6).map(|i| button_input(&format!("b{i}"), 70.0 * ppp));
                let out = buttons_output(buttons.collect(), DetailLine::Present, anim, ppp);
                let pill = &out.pill;
                for (quad, rect) in out.button_quads.iter().zip(&out.button_rects_logical) {
                    assert!(
                        quad.x >= pill.x - 0.01
                            && quad.y >= pill.y - 0.01
                            && quad.x + quad.width <= pill.x + pill.width + 0.01
                            && quad.y + quad.height <= pill.y + pill.height + 0.01,
                        "ppp={ppp} {anim:?}: quad {quad:?} outside pill {pill:?}"
                    );
                    assert!(
                        rect_inside(*rect, out.hit_rect_logical),
                        "ppp={ppp} {anim:?}: {rect:?}"
                    );
                    // The hit rect is the quad in logical points.
                    let (left, top) = (rect[0] * ppp, rect[1] * ppp);
                    assert!((left - quad.x).abs() < 0.01, "ppp={ppp} {anim:?}");
                    assert!((top - quad.y).abs() < 0.01, "ppp={ppp} {anim:?}");
                }
            }
        }
    }

    #[test]
    fn the_dismiss_rect_never_overlaps_a_button_rect() {
        for ppp in [1.0_f32, 2.0] {
            for detail_line in [DetailLine::Absent, DetailLine::Present] {
                for anim in [SETTLED_ANIM, MID_ANIM, ENTRY_ANIM] {
                    for count in [1_usize, 3, 8] {
                        let buttons =
                            (0..count).map(|i| button_input(&format!("b{i}"), 60.0 * ppp));
                        let out = buttons_output(buttons.collect(), detail_line, anim, ppp);
                        for rect in &out.button_rects_logical {
                            assert!(
                                !rects_overlap(out.dismiss_rect_logical, *rect),
                                "ppp={ppp} {detail_line:?} {anim:?} n={count}: dismiss {:?} vs button {rect:?}",
                                out.dismiss_rect_logical
                            );
                        }
                    }
                }
            }
        }
    }
}
