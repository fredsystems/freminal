//! The paste-guard prompt.
//!
//! When the smart paste guard flags a payload, the paste waits behind this
//! prompt. It shows why the paste was flagged and the payload, and offers
//! Cancel, Paste Anyway and Edit and Paste. `Escape` cancels; the
//! platform's command modifier with `Enter` pastes the current content
//! (the edited text once editing).

use std::fmt::Write as _;

use crate::gui::paste_guard::{PasteAnalysis, PasteTarget};
use crate::gui::view_state::PasteAudience;

/// The window title.
pub(super) const TITLE: &str = "Confirm Paste";

/// The widest the prompt body may grow.
pub(super) const MAX_WIDTH: f32 = 560.0;

/// The label of the confirm button.
pub(super) const CONFIRM_LABEL: &str = "Paste Anyway";

/// How the prompt shows the payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PasteEditMode {
    /// A read-only preview of the original payload.
    Preview,
    /// An editable copy of the payload; confirming pastes the edited text.
    Editing,
}

/// A flagged paste awaiting confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::gui) struct PastePrompt {
    /// The raw, unwrapped paste payload as analysed.
    payload: String,
    /// Why the paste was flagged (drives the banner).
    analysis: PasteAnalysis,
    /// Whether the content area is a preview or an editor.
    mode: PasteEditMode,
    /// Scratch buffer for the edit mode, initialised from `payload`.
    edit_buffer: String,
    /// The pane the paste was destined for when the prompt opened. A confirmed
    /// paste routes there, whatever pane is active by then.
    target: PasteTarget,
    /// The panes the confirmed text is for, as planned when the paste began.
    audience: PasteAudience,
}

impl PastePrompt {
    /// A prompt for `payload`, flagged by `analysis`, destined for `target`.
    ///
    /// `None` for a `Safe` analysis: only flagged pastes are asked about.
    pub(in crate::gui) fn new(
        payload: String,
        analysis: PasteAnalysis,
        target: PasteTarget,
    ) -> Option<Self> {
        if analysis.is_safe() {
            return None;
        }
        Some(Self {
            edit_buffer: payload.clone(),
            payload,
            analysis,
            mode: PasteEditMode::Preview,
            target,
            audience: PasteAudience::everyone(),
        })
    }

    /// This prompt with the panes its confirmed text is for.
    #[must_use]
    pub(in crate::gui) fn with_audience(mut self, audience: PasteAudience) -> Self {
        self.audience = audience;
        self
    }

    /// The panes the confirmed text is for.
    pub(in crate::gui) const fn audience(&self) -> &PasteAudience {
        &self.audience
    }

    /// The pane the paste was destined for.
    pub(in crate::gui) const fn target(&self) -> PasteTarget {
        self.target
    }

    /// The text a confirmed paste sends: the edited buffer while editing,
    /// otherwise the original payload.
    pub(in crate::gui) fn confirmed_payload(&self) -> String {
        match self.mode {
            PasteEditMode::Editing => self.edit_buffer.clone(),
            PasteEditMode::Preview => self.payload.clone(),
        }
    }

    /// Replace the editor's content, as typing would.
    #[cfg(test)]
    pub(super) fn set_edit_buffer_for_test(&mut self, text: &str) {
        text.clone_into(&mut self.edit_buffer);
    }

    /// Switch to editing. Does not resolve the prompt.
    pub(super) const fn start_editing(&mut self) {
        self.mode = PasteEditMode::Editing;
    }

    /// Draw the banner and the preview or editor.
    pub(super) fn body(&mut self, ui: &mut egui::Ui) {
        // Trigger banner — a paste-risk warning, so it uses the
        // palette warning color.
        let warn = ui.visuals().warn_fg_color;
        ui.label(
            egui::RichText::new(banner_text(&self.analysis))
                .strong()
                .color(warn),
        );
        ui.add_space(6.0);

        // Content area: read-only preview, or editable buffer.
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .auto_shrink([false, true])
            .show(ui, |ui| match self.mode {
                PasteEditMode::Editing => {
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut self.edit_buffer)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(10)
                            // Hold focus so Tab and clicks inside the
                            // prompt do not bounce focus back to the
                            // terminal.
                            .lock_focus(true),
                    );
                    // Pull focus every frame the editor lacks it — same
                    // pattern as the search and command-history
                    // overlays. Requesting only once on entry is not
                    // enough; egui can hand focus back to the terminal's
                    // focus-lock interactable otherwise.
                    if !response.has_focus() {
                        response.request_focus();
                    }
                }
                PasteEditMode::Preview => {
                    // Read-only: a disabled multiline TextEdit keeps the
                    // monospace + selectable behaviour without allowing
                    // edits.
                    let mut view = self.payload.as_str();
                    ui.add_enabled(
                        false,
                        egui::TextEdit::multiline(&mut view)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(10),
                    );
                }
            });
    }

    /// Draw the "Edit and Paste" button after the confirm button, while not
    /// yet editing. Clicking it switches to edit mode and leaves the prompt
    /// open.
    pub(super) fn extra_button(&mut self, ui: &mut egui::Ui) {
        if self.mode == PasteEditMode::Preview && ui.button("Edit and Paste").clicked() {
            self.start_editing();
        }
    }
}

/// A one-line, human-readable explanation of why the paste was flagged,
/// shown in the prompt banner.
///
/// Pure and unit-tested; the prompt renderer only formats this string.
fn banner_text(analysis: &PasteAnalysis) -> String {
    match analysis {
        // `Safe` never reaches the prompt, but give a sane string rather than
        // panicking if it somehow does.
        PasteAnalysis::Safe => "Paste".to_owned(),
        PasteAnalysis::Multiline {
            line_count,
            byte_count,
        } => {
            format!("Multi-line paste — {line_count} lines, {byte_count} bytes")
        }
        PasteAnalysis::ControlChars { chars } => {
            let rendered = chars
                .iter()
                .map(|c| format!("U+{:04X}", u32::from(*c)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("Control characters detected: {rendered}")
        }
        PasteAnalysis::Patterns { matched } => {
            format!("Dangerous patterns detected: {}", matched.join(", "))
        }
        PasteAnalysis::Multiple { triggers } => {
            let parts = triggers
                .iter()
                .map(banner_text)
                .collect::<Vec<_>>()
                .join("; ");
            let mut out = String::from("Multiple triggers — ");
            // `write!` into a String is infallible; ignore the Result without
            // an `unwrap` to satisfy the panic-free policy.
            let _ = write!(out, "{parts}");
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::PaneId;
    use crate::gui::tabs::TabId;

    fn target() -> PasteTarget {
        PasteTarget {
            tab_id: TabId::first(),
            pane_id: PaneId::first(),
        }
    }

    fn flagged() -> PasteAnalysis {
        PasteAnalysis::Patterns {
            matched: vec![r"\bsudo\b".to_owned()],
        }
    }

    #[test]
    fn a_flagged_analysis_makes_a_prompt() {
        assert!(PastePrompt::new("sudo rm -rf /".to_owned(), flagged(), target()).is_some());
    }

    #[test]
    fn a_safe_analysis_makes_no_prompt() {
        assert!(PastePrompt::new("harmless".to_owned(), PasteAnalysis::Safe, target()).is_none());
    }

    #[test]
    fn the_target_is_captured_at_open() {
        // The destination pane is captured at open time so a confirmed paste
        // routes to the originating pane even if focus moved (e.g.
        // focus-follows-mouse onto the prompt buttons).
        let prompt = PastePrompt::new("x".to_owned(), flagged(), target());
        assert_eq!(prompt.map(|p| p.target()), Some(target()));
    }

    #[test]
    fn a_preview_confirms_the_original_payload() {
        let Some(prompt) = PastePrompt::new("orig".to_owned(), flagged(), target()) else {
            panic!("flagged");
        };
        assert_eq!(prompt.confirmed_payload(), "orig");
    }

    #[test]
    fn editing_confirms_the_edited_buffer() {
        let Some(mut prompt) = PastePrompt::new("orig".to_owned(), flagged(), target()) else {
            panic!("flagged");
        };
        prompt.start_editing();
        prompt.edit_buffer = "edited".to_owned();
        assert_eq!(prompt.mode, PasteEditMode::Editing);
        assert_eq!(prompt.confirmed_payload(), "edited");
    }

    #[test]
    fn banner_text_for_each_variant() {
        assert_eq!(
            banner_text(&PasteAnalysis::Multiline {
                line_count: 17,
                byte_count: 420,
            }),
            "Multi-line paste — 17 lines, 420 bytes"
        );
        assert_eq!(
            banner_text(&PasteAnalysis::ControlChars {
                chars: vec!['\x1b', '\x07'],
            }),
            "Control characters detected: U+001B, U+0007"
        );
        assert_eq!(
            banner_text(&PasteAnalysis::Patterns {
                matched: vec![r"\bsudo\b".to_owned(), r"\brm\s+-rf?\b".to_owned()],
            }),
            r"Dangerous patterns detected: \bsudo\b, \brm\s+-rf?\b"
        );
        assert_eq!(banner_text(&PasteAnalysis::Safe), "Paste");
    }

    #[test]
    fn banner_text_flattens_multiple() {
        let banner = banner_text(&PasteAnalysis::Multiple {
            triggers: vec![
                PasteAnalysis::Multiline {
                    line_count: 2,
                    byte_count: 8,
                },
                PasteAnalysis::Patterns {
                    matched: vec![r"\bsudo\b".to_owned()],
                },
            ],
        });
        assert_eq!(
            banner,
            r"Multiple triggers — Multi-line paste — 2 lines, 8 bytes; Dangerous patterns detected: \bsudo\b"
        );
    }
}
