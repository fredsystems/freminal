// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the Settings window's controls do while it asks about unsaved changes.

use std::any::TypeId;
use std::ops::Range;

use egui::text::CharIndex;
use egui::text_edit::TextEditState;
use egui::{Event, Id, Key, Response, TextBuffer, Ui};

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

    /// Draw a number box with `add`. While held, it is given the keys that move
    /// its cursor or select, and nothing else that was typed.
    ///
    /// egui draws a text box of its own in it, over a text it lets nobody see,
    /// so [`Self::text_box`] cannot be used for it.
    pub(super) fn number_box<R>(self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        if self == Self::Choosing {
            return add(ui);
        }
        let kept = ui.input(|input| {
            let events = input.events.iter();
            events
                .filter(|event| edits_nothing(event))
                .cloned()
                .collect()
        });
        let all = ui.input_mut(|input| std::mem::replace(&mut input.events, kept));
        let drawn = add(ui);
        ui.input_mut(|input| input.events = all);
        drawn
    }
}

/// Whether `event` is known to do no more in a text box than move its cursor,
/// select or copy.
const fn edits_nothing(event: &Event) -> bool {
    matches!(
        event,
        Event::Copy
            | Event::Key {
                key: Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::A,
                ..
            }
    )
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

    #[test]
    fn a_held_number_box_gets_only_what_moves_selects_or_copies() {
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        let replace = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::ReplaceSelectedText,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: Id::unique("box").accesskit_id(),
            data: Some(egui::accesskit::ActionData::Value("9".into())),
        };
        let text = || "9".to_owned();
        let harmless = [Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End, Key::A].map(key);
        for event in harmless.iter().chain([&Event::Copy]) {
            assert!(edits_nothing(event), "{event:?}");
        }
        let edits = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Enter,
            Key::Backspace,
            Key::Delete,
            Key::H,
            Key::K,
            Key::U,
            Key::W,
            Key::Y,
            Key::Z,
        ]
        .map(key);
        for event in edits.iter().chain(&[
            Event::Cut,
            Event::Text(text()),
            Event::Paste(text()),
            Event::Ime(egui::ImeEvent::Commit(text())),
            Event::AccessKitActionRequest(replace),
        ]) {
            assert!(!edits_nothing(event), "{event:?}");
        }
    }

    /// A held box looks as it did, its cursor included.
    #[test]
    fn a_text_box_looks_the_same_while_held() {
        let ctx = egui::Context::default();
        let id = Id::unique("box");
        let mut text = "text".to_owned();
        let mut draw = |listening: Listening| {
            let input = egui::RawInput {
                time: Some(1.0),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                listening.text_box(ui, id, &mut text, |ui, text| {
                    let field = ui.add(egui::TextEdit::singleline(text).id(id));
                    field.request_focus();
                });
            });
            let shapes = output.shapes.clone();
            output.drop_without_applying_deltas();
            shapes
        };
        for _ in 0..3 {
            draw(Listening::Choosing);
        }
        let choosing = draw(Listening::Choosing);
        assert_eq!(draw(Listening::Held), choosing);
    }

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
