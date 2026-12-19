//! The broadcast-input prompt.
//!
//! When the user has set `[tabs] confirm_broadcast = true`, enabling
//! broadcast input for a tab asks first, naming how many panes the keystrokes
//! will fan out to. Disabling broadcast never prompts. `Enter` confirms.

use crate::gui::tabs::TabId;

/// The window title.
pub(super) const TITLE: &str = "Enable Broadcast Input";

/// The widest the prompt body may grow.
pub(super) const MAX_WIDTH: f32 = 420.0;

/// The label of the confirm button.
pub(super) const CONFIRM_LABEL: &str = "Enable Broadcast";

/// A pending request to turn broadcast input on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct BroadcastPrompt {
    /// The tab whose broadcast flag is turned on if confirmed.
    pub(in crate::gui) tab_id: TabId,
    /// Number of panes the broadcast would reach (for the banner text).
    pub(in crate::gui) pane_count: usize,
}

impl BroadcastPrompt {
    /// Draw the prompt's body.
    pub(super) fn body(&self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new(format!(
                "You are about to broadcast keyboard input to {} pane(s) \
                 in this tab. Continue?",
                self.pane_count
            ))
            .strong(),
        );
        ui.add_space(8.0);
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "Every keystroke will be sent to all panes at once until you \
             toggle broadcast off.",
        );
    }
}
