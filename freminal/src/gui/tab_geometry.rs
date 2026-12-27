// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The shape of the tab bar under a style profile: how far apart tabs sit,
//! how tall their frames and the bar's panel are, and how round their
//! corners are.
//!
//! The `Modern` profile draws pills: tabs sit [`PILL_GAP`] apart with no
//! divider, a frame is [`PILL_CORNER_RADIUS`] round, and the frame and the
//! panel are trimmed so the bar is shorter. The `Retro` profile keeps square
//! tabs with dividers between them. Colours are not decided here: this is the
//! geometry only, and it is the same in every state of a tab.

use freminal_common::gui_theme::StyleProfile;

use super::tab_groups::TabGroupId;

/// The gap between neighbouring pills, in points.
pub(super) const PILL_GAP: f32 = 4.0;

/// The corner radius of a pill and of a group chip beside it, in points.
pub(super) const PILL_CORNER_RADIUS: u8 = 8;

/// The vertical margin of a pill's frame, per side, in points.
const PILL_FRAME_MARGIN_Y: i8 = 2;

/// The vertical margin of a square tab's frame, per side, in points.
const SQUARE_FRAME_MARGIN_Y: i8 = 4;

/// The horizontal margin of every tab's frame, per side, in points.
const FRAME_MARGIN_X: i8 = 8;

/// The vertical padding of the bar's buttons under pills, in points: the
/// "+" and overflow buttons are no taller than a pill, so they do not set the
/// bar's height.
const PILL_BUTTON_PADDING_Y: f32 = 4.0;

/// The vertical margin of the bar's panel under pills, per side, in points.
const PILL_PANEL_MARGIN_Y: i8 = 0;

/// The width of a pill's close button, in points: the room kept for it on
/// every tab, and the width of its hit area.
pub(super) const CLOSE_HIT_WIDTH: f32 = 22.0;

/// How far a pill's close button's hit area reaches above and below the room
/// kept for it, into the frame's own margin and stroke, in points. The room
/// is an interaction row tall (18 points), so the hit area is that plus twice
/// this, 24 points, without the layout growing. Not more than the pill
/// frame's vertical margin plus its stroke.
pub(super) const CLOSE_HIT_OVERHANG_Y: f32 = 3.0;

/// The diameter of the round fill under a pill's close button while the
/// pointer is on it, in points.
pub(super) const CLOSE_CIRCLE_DIAMETER: f32 = 18.0;

/// How far each arm of a pill's close cross reaches from its centre along
/// each axis, in points.
pub(super) const CLOSE_CROSS_ARM: f32 = 3.5;

/// The stroke width of a pill's close cross, in points, before it is rounded
/// to whole physical pixels.
pub(super) const CLOSE_CROSS_STROKE: f32 = 1.5;

/// Where a pill's close cross, and the round fill behind it, are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CloseMark {
    /// The one centre of the cross and the circle, on the physical pixel grid
    /// (or half-way between lines, for an odd stroke), in points.
    pub(super) centre: egui::Pos2,
    /// The stroke width, a whole number of physical pixels, in points.
    pub(super) stroke_width: f32,
}

impl CloseMark {
    /// The mark for the close button whose room is `slot`, at
    /// `pixels_per_point`.
    ///
    /// The centre is the slot's centre (the pill's own vertical centre, and
    /// the room's horizontal one). The stroke is rounded to whole physical
    /// pixels, at least one, and the centre is snapped to the pixel grid for
    /// an even stroke width and to the middle of a pixel for an odd one, so
    /// the lines cover whole pixels and stay crisp at any scale factor. The
    /// snap moves the centre by at most half a physical pixel.
    pub(super) fn of(slot: egui::Rect, pixels_per_point: f32) -> Self {
        let pixels = (CLOSE_CROSS_STROKE * pixels_per_point).round().max(1.0);
        let odd = pixels.rem_euclid(2.0) > 0.5;
        let snap = |value: f32| {
            let on_grid = value * pixels_per_point;
            let snapped = if odd {
                (on_grid - 0.5).round() + 0.5
            } else {
                on_grid.round()
            };
            snapped / pixels_per_point
        };
        let centre = slot.center();
        Self {
            centre: egui::pos2(snap(centre.x), snap(centre.y)),
            stroke_width: pixels / pixels_per_point,
        }
    }

    /// The two segments of the cross.
    pub(super) fn arms(self) -> [[egui::Pos2; 2]; 2] {
        let arm = egui::vec2(CLOSE_CROSS_ARM, CLOSE_CROSS_ARM);
        let flipped = egui::vec2(CLOSE_CROSS_ARM, -CLOSE_CROSS_ARM);
        [
            [self.centre - arm, self.centre + arm],
            [self.centre - flipped, self.centre + flipped],
        ]
    }
}

/// How much of the tab's text colour a pill's close glyph is drawn with while
/// the pointer is not on the button.
pub(super) const CLOSE_RESTING_GLYPH_STRENGTH: f32 = 0.85;

/// The thickness of the underline that marks an unseen bell, in points.
pub(super) const BELL_UNDERLINE_THICKNESS: f32 = 2.0;

/// The gap of bar background between the bottom edge of a tab's frame and the
/// group line under it, in points.
///
/// One point is not enough: egui's anti-aliasing feathers each edge by about
/// half a physical pixel into the gap, so a 1 pt gap leaves only about 0.25
/// physical pixel of pure bar colour at a scale factor of 1.25 and the line
/// still looks like it touches the active tab's fill. A 2 pt gap leaves about
/// 1 physical pixel clear at 1.0 and 1.5 at 1.25.
pub(super) const GROUP_LINE_GAP: f32 = 2.0;

/// The thickness of the group line, in points.
pub(super) const GROUP_LINE_THICKNESS: f32 = 2.0;

/// The corner radius of the group line's ends: half its thickness.
pub(super) const GROUP_LINE_RADIUS: u8 = 1;

/// The height the bar reserves below its row of tabs for the group line and
/// its gap, in points. It is reserved whether or not the window has groups,
/// so making the first group or removing the last never moves or reflows the
/// terminal area.
pub(super) const GROUP_LINE_BAND: f32 = GROUP_LINE_GAP + GROUP_LINE_THICKNESS;

/// Whether a frame in the strip sits in its slot or floats with the pointer
/// while it is dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineFloat {
    /// The frame is in its place in the strip.
    Placed,
    /// The frame is picked up and follows the pointer.
    Floating,
}

/// The group a frame belongs to, and the colour its line is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineMember {
    /// The group.
    pub(super) group: TabGroupId,
    /// The group's colour.
    pub(super) fill: egui::Color32,
}

/// One frame the strip drew, as the group line sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LineEntry {
    /// The group the frame carries a line for: `None` for a tab outside every
    /// group and for a collapsed chip, which both break a run.
    pub(super) member: Option<LineMember>,
    /// The frame's outer rect.
    pub(super) frame: egui::Rect,
    /// Whether the frame is in its slot or floating.
    pub(super) float: LineFloat,
}

/// One drawn piece of group line: `rect` is its place, in the colour `fill`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GroupLineSegment {
    /// Where the line is, in the band under the frames.
    pub(super) rect: egui::Rect,
    /// The group's colour.
    pub(super) fill: egui::Color32,
}

/// The run of one group's frames a segment is being built from.
struct LineRun {
    member: LineMember,
    left: f32,
    right: f32,
    bottom: f32,
}

impl LineRun {
    fn start(member: LineMember, frame: egui::Rect) -> Self {
        Self {
            member,
            left: frame.left(),
            right: frame.right(),
            bottom: frame.bottom(),
        }
    }

    fn segment(&self) -> GroupLineSegment {
        let top = self.bottom + GROUP_LINE_GAP;
        GroupLineSegment {
            rect: egui::Rect::from_min_max(
                egui::pos2(self.left, top),
                egui::pos2(self.right, top + GROUP_LINE_THICKNESS),
            ),
            fill: self.member.fill,
        }
    }
}

/// Where the group line is drawn for the frames `entries` (in paint order).
///
/// There is one segment for each run of consecutive frames of one group, from
/// the left edge of the first to the right edge of the last, across the gaps
/// between them. A frame without a group, or of another group, ends the run.
/// Placed and floating frames are separate sequences: a floating frame
/// carries a segment of its own, never joined to the frames that stayed, and
/// a lifted block (a chip and its tabs) is one run among the floating ones.
///
/// The segments are written to `segments`, which is cleared first, so a
/// caller that keeps the list from frame to frame allocates nothing once it
/// has grown.
pub(super) fn group_line_segments(entries: &[LineEntry], segments: &mut Vec<GroupLineSegment>) {
    segments.clear();
    for float in [LineFloat::Placed, LineFloat::Floating] {
        let mut run: Option<LineRun> = None;
        for entry in entries.iter().filter(|entry| entry.float == float) {
            run = match (run.take(), entry.member) {
                (Some(mut held), Some(member)) if held.member.group == member.group => {
                    held.left = held.left.min(entry.frame.left());
                    held.right = held.right.max(entry.frame.right());
                    held.bottom = held.bottom.max(entry.frame.bottom());
                    Some(held)
                }
                (held, Some(member)) => {
                    segments.extend(held.as_ref().map(LineRun::segment));
                    Some(LineRun::start(member, entry.frame))
                }
                (held, None) => {
                    segments.extend(held.as_ref().map(LineRun::segment));
                    None
                }
            };
        }
        segments.extend(run.as_ref().map(LineRun::segment));
    }
}

/// The lists the group line is built in, kept from one frame to the next so
/// that a grouped bar allocates nothing for its line once they have grown.
#[derive(Debug, Clone, Default)]
pub(super) struct GroupLineBuffers {
    /// The frames the strip drew, in paint order.
    pub(super) entries: Vec<LineEntry>,
    /// The segments drawn for them.
    pub(super) segments: Vec<GroupLineSegment>,
}

/// Whether a tab's close button is drawn, or its room is only kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseButton {
    /// The button is drawn and can be clicked.
    Shown,
    /// Nothing is drawn, but the button's room is kept so the label does not
    /// move when the button appears.
    Reserved,
}

/// How tabs are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabShape {
    /// Unfilled tabs with a hover fill, a filled active tab with round
    /// corners, no dividers and a short bar.
    Pill,
    /// Outlined square tabs with a divider between them.
    Square,
}

/// The geometry of the tab bar under one style profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TabGeometry {
    /// How the tabs are drawn.
    shape: TabShape,
}

impl TabGeometry {
    /// The geometry `profile` draws the tab bar with.
    pub(super) const fn of(profile: StyleProfile) -> Self {
        Self {
            shape: match profile {
                StyleProfile::Modern => TabShape::Pill,
                StyleProfile::Retro => TabShape::Square,
            },
        }
    }

    /// How the tabs are drawn.
    pub(super) const fn shape(self) -> TabShape {
        self.shape
    }

    /// The gap between one shown tab and the next, and between the last tab
    /// and the "+" button. Square tabs have the item spacing after the tab,
    /// a divider one item-spacing wide, and the item spacing after it; pills
    /// have [`PILL_GAP`].
    pub(super) fn gap(self, ui: &egui::Ui) -> f32 {
        match self.shape {
            TabShape::Pill => PILL_GAP,
            TabShape::Square => 3.0 * ui.spacing().item_spacing.x,
        }
    }

    /// Make the spacing of `ui` agree with [`Self::gap`] and the pill height:
    /// pills are laid out [`PILL_GAP`] apart with nothing between them, and
    /// the bar's buttons are trimmed to a pill's height.
    pub(super) fn apply_spacing(self, ui: &mut egui::Ui) {
        match self.shape {
            TabShape::Pill => {
                ui.spacing_mut().item_spacing.x = PILL_GAP;
                ui.spacing_mut().button_padding.y = PILL_BUTTON_PADDING_Y;
            }
            TabShape::Square => {}
        }
    }

    /// The padding inside a tab's frame, the same in every state.
    pub(super) const fn frame_margin(self) -> egui::Margin {
        let vertical = match self.shape {
            TabShape::Pill => PILL_FRAME_MARGIN_Y,
            TabShape::Square => SQUARE_FRAME_MARGIN_Y,
        };
        egui::Margin::symmetric(FRAME_MARGIN_X, vertical)
    }

    /// The corner radius of a tab's frame: a pill's own, or the square tab's
    /// menu radius from the live visuals.
    pub(super) fn corner_radius(self, ui: &egui::Ui) -> egui::CornerRadius {
        match self.shape {
            TabShape::Pill => egui::CornerRadius::same(PILL_CORNER_RADIUS),
            TabShape::Square => ui.visuals().menu_corner_radius,
        }
    }

    /// How far the bell underline is kept in from each side of the frame, so
    /// that it stays inside round corners.
    pub(super) fn line_inset(self) -> f32 {
        match self.shape {
            TabShape::Pill => f32::from(PILL_CORNER_RADIUS),
            TabShape::Square => 0.0,
        }
    }

    /// Where the bell underline of a tab whose frame is `frame` goes: along
    /// the bottom edge inside the frame's stroke, and kept in from each side
    /// by the stroke and [`Self::line_inset`], so that it stays clear of a
    /// pill's round corners. Its thickness is [`BELL_UNDERLINE_THICKNESS`].
    pub(super) fn bell_underline(self, frame: egui::Rect, stroke_width: f32) -> egui::Rect {
        let bottom = frame.bottom() - stroke_width;
        let side = stroke_width + self.line_inset();
        egui::Rect::from_min_max(
            egui::pos2(frame.left() + side, bottom - BELL_UNDERLINE_THICKNESS),
            egui::pos2(frame.right() - side, bottom),
        )
    }

    /// The frame of the bar's panel: egui's own, with pills trimming its
    /// vertical margin.
    pub(super) fn panel_frame(self, style: &egui::Style) -> egui::Frame {
        let frame = egui::Frame::side_top_panel(style);
        match self.shape {
            TabShape::Pill => frame.inner_margin(egui::Margin {
                top: PILL_PANEL_MARGIN_Y,
                bottom: PILL_PANEL_MARGIN_Y,
                ..frame.inner_margin
            }),
            TabShape::Square => frame,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
    use freminal_common::themes::all_themes;

    /// The segments `group_line_segments` draws for `entries`.
    fn segments_of(entries: &[LineEntry]) -> Vec<GroupLineSegment> {
        let mut segments = Vec::new();
        group_line_segments(entries, &mut segments);
        segments
    }

    /// The contrast a non-text interface component needs against what it sits
    /// on.
    const COMPONENT_CONTRAST: f32 = 3.0;

    /// A colour as linear-light-free sRGB channels in `0.0..=1.0`.
    type Rgb = [f32; 3];

    fn rgb(color: egui::Color32) -> Rgb {
        [color.r(), color.g(), color.b()].map(|c| f32::from(c) / 255.0)
    }

    fn linear(c: f32) -> f32 {
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: Rgb) -> f32 {
        0.0722f32.mul_add(
            linear(c[2]),
            0.2126f32.mul_add(linear(c[0]), 0.7152 * linear(c[1])),
        )
    }

    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let (hi, lo) = (
            luminance(a).max(luminance(b)),
            luminance(a).min(luminance(b)),
        );
        (hi + 0.05) / (lo + 0.05)
    }

    /// `top` at `strength` drawn over the opaque `under`.
    fn over(top: Rgb, strength: f32, under: Rgb) -> Rgb {
        [0, 1, 2].map(|i| top[i].mul_add(strength, under[i] * (1.0 - strength)))
    }

    #[test]
    fn the_close_mark_is_whole_pixel_lines_about_the_slots_centre_at_every_scale_factor() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let slot = egui::Rect::from_min_size(egui::pos2(213.3, 3.1), egui::vec2(22.0, 20.0));
            let mark = CloseMark::of(slot, ppp);
            let half_pixel = 0.5 / ppp + 1e-3;
            assert!(
                (mark.centre.x - slot.center().x).abs() <= half_pixel,
                "{ppp}"
            );
            assert!(
                (mark.centre.y - slot.center().y).abs() <= half_pixel,
                "{ppp}"
            );
            // The stroke covers a whole number of physical pixels, and the
            // centre sits on a pixel line (even) or a pixel middle (odd).
            let pixels = mark.stroke_width * ppp;
            assert!((pixels - pixels.round()).abs() < 1e-3, "{ppp}: {pixels}");
            let odd = pixels.round().rem_euclid(2.0) > 0.5;
            for centre in [mark.centre.x, mark.centre.y] {
                let on_grid = centre * ppp;
                let fraction = on_grid - on_grid.floor();
                let want = if odd { 0.5 } else { 0.0 };
                assert!(
                    (fraction - want).abs() < 1e-3 || (fraction - 1.0 - want).abs() < 1e-3,
                    "{ppp}: {on_grid}"
                );
            }
            for arm in mark.arms() {
                let middle = (arm[0].to_vec2() + arm[1].to_vec2()) * 0.5;
                assert!((middle.x - mark.centre.x).abs() < 1e-3, "{ppp}");
                assert!((middle.y - mark.centre.y).abs() < 1e-3, "{ppp}");
            }
        }
    }

    #[test]
    fn the_close_hit_area_stays_inside_the_pill_frames_margin_and_stroke() {
        // The frame's stroke is one point wide.
        assert!(CLOSE_HIT_OVERHANG_Y <= f32::from(PILL_FRAME_MARGIN_Y) + 1.0);
    }

    /// `fill` drawn over the opaque `under` with the fill's own alpha. A
    /// `Color32` is premultiplied, so its channels are already scaled by it.
    fn composite(fill: egui::Color32, under: Rgb) -> Rgb {
        let alpha = f32::from(fill.a()) / 255.0;
        let top = rgb(fill);
        [0, 1, 2].map(|i| under[i].mul_add(1.0 - alpha, top[i]))
    }

    /// Label, close button and bell icon are legible on the fill they sit on,
    /// in every state a tab is drawn in, under both profiles and in every
    /// bundled theme, at the component floor of 3:1.
    ///
    /// A belled tab keeps the fill of its state, so the pairs are the same
    /// with and without a bell. The bell icon is drawn in the text colour. The
    /// underline in the warning colour is a supplementary colour cue and is
    /// deliberately not held to 3:1: the icon in the text colour carries the
    /// meaning.
    #[test]
    fn text_close_button_and_bell_icon_are_legible_on_every_fill_in_every_theme() {
        use crate::gui::FreminalGui;
        use crate::gui::chrome_damage::TabActivity;
        use crate::gui::menu::TabLook;

        let states = [
            ("active", TabActivity::Active, TabLook::Active),
            ("hovered", TabActivity::Background, TabLook::Hovered),
            ("resting", TabActivity::Background, TabLook::Idle),
        ];
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let gui_theme = profile.defaults();
            for theme in all_themes() {
                let v = build_visuals(&gui_theme, theme, 1.0);
                let bar = rgb(v.panel_fill);
                let ctx = egui::Context::default();
                ctx.global_style_mut(|style| {
                    style.visuals = v;
                    apply_chrome_spacing(style, &gui_theme);
                });
                let geometry = TabGeometry::of(profile);
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    for (what, activity, look) in states {
                        let text = rgb(FreminalGui::tab_text_color(ui, activity));
                        let fill = composite(FreminalGui::tab_frame(ui, geometry, look).fill, bar);
                        let name = format!("{} {profile:?} {what}", theme.slug);
                        // The label, the bell icon (the same colour), and under
                        // the pointer the close button's circle in the text
                        // colour against the fill under it (the cross in that
                        // fill against the circle is the same pair).
                        assert!(
                            contrast(text, fill) >= COMPONENT_CONTRAST,
                            "{name}: label, bell icon and hovered close button {}",
                            contrast(text, fill)
                        );
                        // The close glyph at rest, where it is drawn: pills
                        // draw the button on the active and hovered tab only,
                        // square tabs on every tab.
                        let resting = over(text, CLOSE_RESTING_GLYPH_STRENGTH, fill);
                        if profile == StyleProfile::Retro || look != TabLook::Idle {
                            assert!(
                                contrast(resting, fill) >= COMPONENT_CONTRAST,
                                "{name}: resting glyph {}",
                                contrast(resting, fill)
                            );
                        }
                    }
                });
                output.drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn the_bell_underline_is_inside_the_frame_and_clear_of_the_corners() {
        let frame = egui::Rect::from_min_size(egui::pos2(100.3, 4.1), egui::vec2(120.0, 27.0));
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let geometry = TabGeometry::of(profile);
            let line = geometry.bell_underline(frame, 1.0);
            assert!(frame.contains_rect(line), "{profile:?}");
            assert!((line.height() - BELL_UNDERLINE_THICKNESS).abs() < 1e-4);
            assert!((line.bottom() - (frame.bottom() - 1.0)).abs() < 1e-4);
            let inset = 1.0 + geometry.line_inset();
            assert!((line.left() - frame.left() - inset).abs() < 1e-4);
            assert!((frame.right() - line.right() - inset).abs() < 1e-4);
            if profile == StyleProfile::Modern {
                assert!(line.left() - frame.left() >= f32::from(PILL_CORNER_RADIUS));
            }
        }
    }

    #[test]
    fn the_bell_underline_stays_inside_the_frame_even_with_a_group_line_under_it() {
        // The group line is outside the frame, so the underline needs no
        // room made for it: it sits on the frame's bottom edge, and the
        // group line starts a whole gap below that edge.
        let frame = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 27.0));
        let geometry = TabGeometry::of(StyleProfile::Modern);
        let underline = geometry.bell_underline(frame, 1.0);
        let member = LineMember {
            group: TabGroupId::first(),
            fill: egui::Color32::RED,
        };
        let line = segments_of(&[LineEntry {
            member: Some(member),
            frame,
            float: LineFloat::Placed,
        }])[0]
            .rect;
        assert!(frame.contains_rect(underline));
        assert!(line.top() - underline.bottom() >= GROUP_LINE_GAP);
    }

    #[test]
    fn the_group_lines_rounded_ends_are_half_its_thickness() {
        assert!((f32::from(GROUP_LINE_RADIUS) - GROUP_LINE_THICKNESS / 2.0).abs() < 1e-4);
        assert!((GROUP_LINE_BAND - GROUP_LINE_GAP - GROUP_LINE_THICKNESS).abs() < 1e-4);
    }

    fn group_id(raw: u64) -> TabGroupId {
        TabGroupId::from_raw(raw)
    }

    fn member(raw: u64) -> LineMember {
        LineMember {
            group: group_id(raw),
            fill: egui::Color32::from_rgb(u8::try_from(raw).unwrap_or(0), 0, 0),
        }
    }

    /// A frame from `left` to `right`, 27 tall, at the top of the screen.
    fn entry(member: Option<LineMember>, (left, right): (f32, f32), float: LineFloat) -> LineEntry {
        LineEntry {
            member,
            frame: egui::Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(right, 27.0)),
            float,
        }
    }

    fn placed(raw: Option<u64>, span: (f32, f32)) -> LineEntry {
        entry(raw.map(member), span, LineFloat::Placed)
    }

    #[test]
    fn the_segment_list_is_cleared_and_reused_between_calls() {
        let mut segments = Vec::new();
        group_line_segments(&[placed(Some(1), (0.0, 40.0))], &mut segments);
        assert_eq!(segments.len(), 1);
        let capacity = segments.capacity();
        group_line_segments(&[placed(None, (0.0, 40.0))], &mut segments);
        assert!(segments.is_empty(), "the earlier segment is gone");
        assert_eq!(segments.capacity(), capacity, "the allocation is kept");
    }

    #[test]
    fn consecutive_frames_of_a_group_are_one_segment_across_the_gaps() {
        let segments = segments_of(&[
            placed(Some(1), (0.0, 40.0)),
            placed(Some(1), (44.0, 140.0)),
            placed(Some(1), (144.0, 240.0)),
        ]);
        assert_eq!(segments.len(), 1);
        let rect = segments[0].rect;
        assert!((rect.left() - 0.0).abs() < 1e-4);
        assert!((rect.right() - 240.0).abs() < 1e-4);
        assert!((rect.top() - (27.0 + GROUP_LINE_GAP)).abs() < 1e-4);
        assert!((rect.height() - GROUP_LINE_THICKNESS).abs() < 1e-4);
    }

    #[test]
    fn two_adjacent_groups_are_two_segments_even_when_their_frames_touch() {
        let segments = segments_of(&[
            placed(Some(1), (0.0, 100.0)),
            placed(Some(2), (100.0, 200.0)),
        ]);
        assert_eq!(segments.len(), 2);
        assert!((segments[0].rect.right() - 100.0).abs() < 1e-4);
        assert!((segments[1].rect.left() - 100.0).abs() < 1e-4);
        assert_ne!(segments[0].fill, segments[1].fill);
    }

    #[test]
    fn a_frame_without_a_group_ends_a_run_and_has_no_segment_of_its_own() {
        // A tab outside every group, and a collapsed chip, are both
        // `member: None`.
        let segments = segments_of(&[
            placed(None, (0.0, 100.0)),
            placed(Some(1), (104.0, 200.0)),
            placed(None, (204.0, 300.0)),
            placed(Some(1), (304.0, 400.0)),
        ]);
        assert_eq!(segments.len(), 2, "the same group twice, apart");
        assert!((segments[0].rect.left() - 104.0).abs() < 1e-4);
        assert!((segments[0].rect.right() - 200.0).abs() < 1e-4);
        assert!((segments[1].rect.left() - 304.0).abs() < 1e-4);
        assert_eq!(segments_of(&[placed(None, (0.0, 50.0))]), []);
        assert_eq!(segments_of(&[]), []);
    }

    #[test]
    fn a_floating_frame_carries_a_segment_of_its_own_and_the_placed_ones_join_around_it() {
        let floating = entry(Some(member(1)), (60.0, 160.0), LineFloat::Floating);
        let segments = segments_of(&[
            placed(Some(1), (0.0, 50.0)),
            placed(Some(1), (150.0, 250.0)),
            floating,
        ]);
        assert_eq!(segments.len(), 2);
        let spans: Vec<(f32, f32)> = segments
            .iter()
            .map(|segment| (segment.rect.left(), segment.rect.right()))
            .collect();
        assert!(
            spans.contains(&(0.0, 250.0)),
            "the placed ones join: {spans:?}"
        );
        assert!(
            spans.contains(&(60.0, 160.0)),
            "the floating one's own: {spans:?}"
        );
    }

    #[test]
    fn a_floating_block_is_one_segment_across_its_chip_and_tabs() {
        let segments = segments_of(&[
            placed(None, (0.0, 50.0)),
            entry(Some(member(1)), (60.0, 100.0), LineFloat::Floating),
            entry(Some(member(1)), (104.0, 200.0), LineFloat::Floating),
            entry(Some(member(1)), (204.0, 300.0), LineFloat::Floating),
        ]);
        assert_eq!(segments.len(), 1);
        assert!((segments[0].rect.left() - 60.0).abs() < 1e-4);
        assert!((segments[0].rect.right() - 300.0).abs() < 1e-4);
    }

    /// The colour of the group line against the bar's own background, which
    /// is all it sits on: it is outside every frame, and the band under the
    /// frames is the panel's fill.
    #[test]
    fn the_group_line_reaches_three_to_one_on_the_bar_in_every_theme_and_colour() {
        use freminal_common::tab_group::TabGroupColor;

        let mut failing = Vec::new();
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let gui_theme = profile.defaults();
            for theme in all_themes() {
                let bar = rgb(build_visuals(&gui_theme, theme, 1.0).panel_fill);
                for color in TabGroupColor::ALL {
                    let colors = theme.tab_group_colors(color);
                    // The palette fill is what the strip paints: the live
                    // drawn-line tests in `menu.rs` read the painted colour
                    // and pin that.
                    let fill = crate::gui::colors::rgb_to_color32(colors.fill);
                    let ratio = contrast(rgb(fill), bar);
                    if ratio < COMPONENT_CONTRAST {
                        failing.push(format!("{} {profile:?} {color:?}: {ratio:.2}", theme.slug));
                    }
                }
            }
        }
        assert!(failing.is_empty(), "below 3:1: {failing:#?}");
    }
}
