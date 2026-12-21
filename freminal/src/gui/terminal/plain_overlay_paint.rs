// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the plain egui painter drew over a pane's cells last frame, so the
//! frame after can name what changed.
//!
//! The command-block gutter strips and duration labels are painted outside the
//! vertex buffers, and their colour or text follows the command blocks, which
//! change with no cell changing: no content signal covers them. Each type
//! here remembers the previous frame's paint and reports, as the current
//! frame paints, the rows or rectangles whose paint differs, so the pane can
//! record exactly those as damage. Both reuse their allocations from frame to
//! frame.

/// The colour the gutter painted on each screen row, last frame and this one.
#[derive(Debug, Default)]
pub(in crate::gui) struct GutterStrips {
    rows: Vec<StripPaint>,
}

/// One screen row's gutter strip across two frames.
#[derive(Debug, Default, Clone, Copy)]
struct StripPaint {
    /// What the last finished frame painted (`None`: nothing).
    shown: Option<egui::Color32>,
    /// What the frame in progress has painted so far.
    now: Option<egui::Color32>,
}

impl GutterStrips {
    /// Start a frame over `rows` screen rows with nothing painted yet.
    pub(in crate::gui) fn begin_frame(&mut self, rows: usize) {
        self.rows.resize(rows, StripPaint::default());
        for row in &mut self.rows {
            row.now = None;
        }
    }

    /// Note that the strip of screen row `row` was painted `color`.
    pub(in crate::gui) fn paint(&mut self, row: usize, color: egui::Color32) {
        if let Some(strip) = self.rows.get_mut(row) {
            strip.now = Some(color);
        }
    }

    /// Finish the frame: call `changed` with every screen row whose strip
    /// differs from the last finished frame's (painted, repainted in another
    /// colour, or gone), and make this frame the one the next compares with.
    pub(in crate::gui) fn end_frame(&mut self, mut changed: impl FnMut(usize)) {
        for (row, strip) in self.rows.iter_mut().enumerate() {
            if strip.shown != strip.now {
                changed(row);
            }
            strip.shown = strip.now;
        }
    }
}

/// The duration labels painted last frame, in painting (row) order, and how
/// many this frame has painted so far.
#[derive(Debug, Default)]
pub(in crate::gui) struct DurationLabels {
    labels: Vec<PaintedLabel>,
    painted: usize,
}

/// One painted label.
#[derive(Debug)]
struct PaintedLabel {
    text: String,
    color: egui::Color32,
    /// Everything egui painted for it: the advance box united with the ink.
    ink: egui::Rect,
}

impl DurationLabels {
    /// Start a frame with no label painted yet.
    pub(in crate::gui) const fn begin_frame(&mut self) {
        self.painted = 0;
    }

    /// Note the next label painted, and call `damage` with each rectangle its
    /// paint changes: its own when it is new, the old and new when its text,
    /// colour or place differs from the label painted at that position last
    /// frame.
    pub(in crate::gui) fn paint(
        &mut self,
        text: &str,
        color: egui::Color32,
        ink: egui::Rect,
        mut damage: impl FnMut(egui::Rect),
    ) {
        let index = self.painted;
        self.painted += 1;
        match self.labels.get_mut(index) {
            Some(label) if label.text == text && label.color == color && label.ink == ink => {}
            Some(label) => {
                damage(label.ink);
                damage(ink);
                label.text.clear();
                label.text.push_str(text);
                label.color = color;
                label.ink = ink;
            }
            None => {
                damage(ink);
                self.labels.push(PaintedLabel {
                    text: text.to_owned(),
                    color,
                    ink,
                });
            }
        }
    }

    /// Finish the frame: call `damage` with the rectangle of every label
    /// painted last frame that this one did not paint.
    pub(in crate::gui) fn end_frame(&mut self, mut damage: impl FnMut(egui::Rect)) {
        for gone in self.labels.drain(self.painted..) {
            damage(gone.ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, 0.0), egui::vec2(10.0, 10.0))
    }

    fn frame_of_labels(
        labels: &mut DurationLabels,
        painted: &[(&str, egui::Color32, egui::Rect)],
    ) -> Vec<egui::Rect> {
        let mut damaged = Vec::new();
        labels.begin_frame();
        for (text, color, ink) in painted {
            labels.paint(text, *color, *ink, |r| damaged.push(r));
        }
        labels.end_frame(|r| damaged.push(r));
        damaged
    }

    #[test]
    fn a_label_is_damaged_when_it_appears_changes_or_goes() {
        let mut labels = DurationLabels::default();
        let white = egui::Color32::WHITE;
        let red = egui::Color32::RED;
        assert_eq!(
            frame_of_labels(&mut labels, &[("1s", white, rect(0.0))]),
            [rect(0.0)]
        );
        assert_eq!(
            frame_of_labels(&mut labels, &[("1s", white, rect(0.0))]),
            []
        );
        assert_eq!(
            frame_of_labels(&mut labels, &[("2s", white, rect(5.0))]),
            [rect(0.0), rect(5.0)]
        );
        assert_eq!(
            frame_of_labels(&mut labels, &[("2s", red, rect(5.0))]),
            [rect(5.0), rect(5.0)],
            "a colour change with the same text is a change"
        );
        assert_eq!(frame_of_labels(&mut labels, &[]), [rect(5.0)]);
        assert_eq!(frame_of_labels(&mut labels, &[]), []);
    }

    #[test]
    fn a_gutter_strip_is_reported_when_it_appears_changes_or_goes() {
        let mut strips = GutterStrips::default();
        let frame = |strips: &mut GutterStrips, painted: &[(usize, egui::Color32)]| -> Vec<usize> {
            let mut rows = Vec::new();
            strips.begin_frame(4);
            for (row, color) in painted {
                strips.paint(*row, *color);
            }
            strips.end_frame(|row| rows.push(row));
            rows
        };
        let green = egui::Color32::GREEN;
        let red = egui::Color32::RED;
        assert_eq!(frame(&mut strips, &[(1, green), (2, green)]), [1, 2]);
        assert_eq!(
            frame(&mut strips, &[(1, green), (2, green)]),
            Vec::<usize>::new()
        );
        assert_eq!(frame(&mut strips, &[(1, red), (2, green)]), [1]);
        assert_eq!(frame(&mut strips, &[(1, red)]), [2]);
        assert_eq!(frame(&mut strips, &[]), [1]);
    }
}
