// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the Settings window's controls do while it asks about unsaved changes.

use egui::text_edit::TextEditState;
use egui::{Id, Response, Ui};

/// Whether a control acts on keys and clicks.
///
/// It is for the lists of the Theme and Presets tabs, the editors of custom
/// themes and presets, and every button that resets or removes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listening {
    Choosing,
    /// A prompt is asking, and nothing is chosen, changed or removed: the
    /// prompt's Save would write what was, without the user having seen it. The
    /// whole window is disabled then as well.
    Held,
}

impl Listening {
    /// Whether a click on `response` counts.
    pub(super) fn clicked(self, response: &Response) -> bool {
        self == Self::Choosing && response.clicked()
    }

    /// Whether a change made through `response` counts.
    pub(super) fn changed(self, response: &Response) -> bool {
        self == Self::Choosing && response.changed()
    }

    /// Draw the text box `id` over `text` with `add`. While held, what is typed
    /// is dropped and does not move the cursor or end a selection. An arrow key
    /// or a click still does.
    pub(super) fn text_box<R>(
        self,
        ui: &mut Ui,
        id: Id,
        text: &mut String,
        add: impl FnOnce(&mut Ui, &mut String) -> R,
    ) -> R {
        if self == Self::Choosing {
            return add(ui, text);
        }
        let before = TextEditState::load(ui.ctx(), id);
        let mut typed = text.clone();
        let drawn = add(ui, &mut typed);
        if typed != *text
            && let Some(before) = before
        {
            before.store(ui.ctx(), id);
        }
        drawn
    }
}
