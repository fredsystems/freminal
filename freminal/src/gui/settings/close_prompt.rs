// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The question the Settings window asks when it is closed with unsaved
//! changes, and what holds the rest of the window still meanwhile.
//!
//! Whatever changed behind the question would be written by its Save without
//! the user having seen it. So the whole window is covered in one place,
//! [`ClosePrompt::cover`], and a control does not have to know of the question.

use egui::text::CCursorRange;
use egui::text_edit::TextEditState;
use egui::{Context, Event, Id, Key, Modifiers, Popup, Ui};

/// What the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Save,
    Discard,
    Cancel,
}

/// What had the keyboard focus before the question.
#[derive(Debug, Clone, Copy)]
pub(super) struct Focus {
    id: Id,
    /// What was selected in it, if it is a text box: egui keeps only the cursor
    /// of one that loses the focus.
    selection: Option<CCursorRange>,
}

impl Focus {
    /// Leave nothing with the focus, and return what had it.
    fn take(ctx: &Context) -> Option<Self> {
        let id = ctx.memory(egui::Memory::focused)?;
        ctx.memory_mut(|memory| memory.surrender_focus(id));
        let selection = TextEditState::load(ctx, id).and_then(|state| state.cursor.char_range());
        Some(Self { id, selection })
    }

    fn give_back(self, ctx: &Context) {
        if let Some(mut state) = TextEditState::load(ctx, self.id) {
            state.cursor.set_char_range(self.selection);
            state.store(ctx, self.id);
        }
        ctx.memory_mut(|memory| memory.request_focus(self.id));
    }
}

/// Whether the window is asking about unsaved changes.
#[derive(Debug, Clone, Copy)]
pub(super) enum ClosePrompt {
    /// It is not.
    Closed,
    /// Closing was asked for, and no frame has begun since. `focus` is what was
    /// still to be given back from the last time.
    Requested { focus: Option<Focus> },
    /// It is asking. `focus` is what had the keyboard focus before.
    Asking { focus: Option<Focus> },
    /// It was answered and the window stays open: `focus` is still to be given
    /// back.
    Answered { focus: Option<Focus> },
}

/// The events of a frame, kept from what is behind the question.
#[derive(Debug)]
#[must_use = "the question gets no events until they are released"]
pub(super) struct HeldEvents(Vec<Event>);

impl HeldEvents {
    /// Give the events to what is drawn from here on.
    pub(super) fn release(self, ctx: &Context) {
        ctx.input_mut(|input| input.events = self.0);
    }
}

impl ClosePrompt {
    /// Ask, from the next frame on.
    pub(super) const fn request(&mut self) {
        match *self {
            Self::Closed => *self = Self::Requested { focus: None },
            Self::Answered { focus } => *self = Self::Requested { focus },
            Self::Requested { .. } | Self::Asking { .. } => {}
        }
    }

    pub(super) const fn is_asking(self) -> bool {
        matches!(self, Self::Requested { .. } | Self::Asking { .. })
    }

    /// Begin a frame of the window whose every control is drawn in `ui`.
    ///
    /// While the question is asked, nothing in `ui` acts: it is disabled, which
    /// stops the pointer and the keyboard focus, and the frame's events are kept
    /// from it, because egui sets the value of a disabled number box when
    /// assistive technology asks for it. A list that was open is closed, as it
    /// is not drawn in `ui`. For the same reason, a dialog a control opens over
    /// the window must not be drawn while `ui` is disabled.
    pub(super) fn cover(&mut self, ui: &mut Ui) -> Option<HeldEvents> {
        let ctx = ui.ctx().clone();
        let mut shown = Vec::new();
        match *self {
            Self::Closed => return None,
            Self::Answered { focus } => {
                self.give_back(&ctx, focus);
                return None;
            }
            Self::Requested { focus } => {
                let focus = Focus::take(&ctx).or(focus);
                *self = Self::Asking { focus };
                // A slider goes on following the pointer that holds it, also
                // while it is disabled.
                ctx.stop_dragging();
                // A number box that loses the focus takes the rounded number it
                // shows, unless it sees Escape.
                shown.push(Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            Self::Asking { .. } => {}
        }
        Popup::close_all(&ctx);
        ui.disable();
        Some(HeldEvents(ctx.input_mut(|input| {
            std::mem::replace(&mut input.events, shown)
        })))
    }

    /// Give the focus back, unless the key that answered is still down: its
    /// repeats would press what gets the focus.
    fn give_back(&mut self, ctx: &Context, focus: Option<Focus>) {
        if ctx.input(|input| input.key_down(Key::Enter) || input.key_down(Key::Space)) {
            return;
        }
        *self = Self::Closed;
        // The user may have moved it in the meantime.
        if let (Some(focus), None) = (focus, ctx.memory(egui::Memory::focused)) {
            focus.give_back(ctx);
        }
    }

    /// Draw the question, if it is asked, and return the answer.
    ///
    /// No button has the focus at first, so that a key meant for what had it
    /// answers nothing. Tab goes to the first button, as the rest of the window
    /// is disabled.
    pub(super) fn show(&mut self, ctx: &Context) -> Option<Answer> {
        let focus = match *self {
            Self::Closed | Self::Answered { .. } => return None,
            Self::Requested { .. } => {
                // Asked for by a control of this frame: the next one covers it.
                ctx.request_repaint();
                None
            }
            Self::Asking { focus } => focus,
        };
        let mut answer = None;
        egui::Window::new("Unsaved changes")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("You have unsaved changes in Settings.");
                ui.add_space(6.0);
                ui.label("Save before closing?");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    for (label, chosen) in [
                        ("Save", Answer::Save),
                        ("Discard", Answer::Discard),
                        ("Cancel", Answer::Cancel),
                    ] {
                        if ui.button(label).clicked() {
                            answer = Some(chosen);
                        }
                    }
                });
            });
        if answer.is_some() {
            // The button that was pressed.
            Focus::take(ctx);
            *self = Self::Answered { focus };
            ctx.request_repaint();
        }
        answer
    }
}
