// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the Settings window's controls do while it asks about unsaved changes.

use std::any::TypeId;
use std::ops::Range;

use egui::text::CharIndex;
use egui::text_edit::TextEditState;
use egui::{Id, Response, TextBuffer, Ui};

/// Whether a control acts on keys and clicks.
///
/// It is for the lists of the Theme and Presets tabs, the editors of custom
/// themes and presets, and every button that resets or removes something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listening {
    Choosing,
    /// A prompt is asking: the focus stays where it is, and nothing is chosen,
    /// changed or removed. The prompt's Save would write what was, without the
    /// user having seen it.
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

    /// Draw the text box `id` over `text` with `add`. While held, whatever would
    /// edit the text is dropped and neither moves the cursor nor ends a
    /// selection. An arrow key or a click still does, unless an edit came in the
    /// same frame.
    pub(super) fn text_box<R>(
        self,
        ui: &mut Ui,
        id: Id,
        text: &mut String,
        add: impl FnOnce(&mut Ui, &mut dyn TextBuffer) -> R,
    ) -> R {
        if self == Self::Choosing {
            return add(ui, text);
        }
        let before = TextEditState::load(ui.ctx(), id);
        let mut held = HeldText {
            text,
            asked: EditAsked::No,
        };
        let drawn = add(ui, &mut held);
        if held.asked == EditAsked::Yes
            && let Some(before) = before
        {
            before.store(ui.ctx(), id);
        }
        drawn
    }
}

/// Whether a text box was asked to edit its text in this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditAsked {
    No,
    Yes,
}

/// A text that no edit changes, but that knows one was asked for.
///
/// The text alone does not tell: what is typed over a selection can be the very
/// text that was selected. Every edit egui makes, from whatever key or input
/// method, comes through the two methods here that change a text.
struct HeldText<'a> {
    text: &'a str,
    asked: EditAsked,
}

impl TextBuffer for HeldText<'_> {
    /// Said to be editable, so that the box looks as it did and keeps its
    /// cursor.
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, _text: &str, _at: CharIndex) -> usize {
        self.asked = EditAsked::Yes;
        0
    }

    fn delete_char_range(&mut self, _range: Range<CharIndex>) {
        self.asked = EditAsked::Yes;
    }

    fn type_id(&self) -> TypeId {
        // Without the lifetime, which a type's id cannot have.
        TypeId::of::<HeldText<'static>>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// egui deletes what is selected before it inserts, also where nothing is
    /// selected, so a window does not show that either alone is noticed.
    #[test]
    fn either_kind_of_edit_is_refused_and_noticed() {
        let edits: [fn(&mut HeldText<'_>); 2] = [
            |held| assert_eq!(held.insert_text("new", CharIndex(1)), 0),
            |held| held.delete_char_range(CharIndex(0)..CharIndex(2)),
        ];
        for edit in edits {
            let mut held = HeldText {
                text: "text",
                asked: EditAsked::No,
            };
            edit(&mut held);
            assert_eq!(held.as_str(), "text");
            assert_eq!(held.asked, EditAsked::Yes);
        }
    }
}
