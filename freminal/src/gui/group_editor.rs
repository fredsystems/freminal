// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The tab group editor: the popup under a group's chip where the group is
//! named, coloured, given a new tab, dissolved or closed.

use freminal_common::tab_group::TabGroupColor;
use freminal_common::themes::ThemePalette;

use super::FreminalGui;
use super::TabBarAction;
use super::chrome_damage::TabBarPopup;
use super::colors::rgb_to_color32;
use super::hover_cursor::HoverAffordance;
use super::pane_preset::previewing;
use super::select_list::focus_before_field;
use super::tab_groups::TabGroupId;
use super::window::PerWindowState;
use super::window_overlay::{
    OverlayCover, WindowOverlay, take_held_repeats, take_presses_and_text_before, take_typed_text,
};

/// The side of a colour swatch, in points.
const SWATCH_SIDE: f32 = 18.0;

/// The width of the name field, in points.
const NAME_FIELD_WIDTH: f32 = 180.0;

/// The group editor while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupEditor {
    /// The group being edited.
    pub(super) group: TabGroupId,
    /// The name as typed so far.
    pub(super) name: String,
    /// The group's name when the editor opened, which Escape restores.
    pub(super) original_name: String,
}

impl GroupEditor {
    /// An editor for `group`, whose current name is `name` (empty when the
    /// group is unnamed).
    pub(super) fn open(group: TabGroupId, name: &str) -> Self {
        Self {
            group,
            name: name.to_owned(),
            original_name: name.to_owned(),
        }
    }

    /// The name to commit, if it differs from the one the editor opened with.
    fn changed_name(&self) -> Option<String> {
        (self.name != self.original_name).then(|| self.name.clone())
    }

    /// Write the typed name to the model, when it was changed and the group
    /// still exists. For an editor that closes without being drawn again: a
    /// name typed into it is kept.
    pub(super) fn commit_into(&self, win: &mut PerWindowState) {
        let Some(name) = self.changed_name() else {
            return;
        };
        if win.tabs.group(self.group).is_none() {
            return;
        }
        if let Err(e) = win.tabs.set_group_name(self.group, Some(name)) {
            tracing::debug!("group editor: set_group_name failed: {e}");
        }
    }
}

impl PerWindowState {
    /// Open the group editor on `group`, named `name`.
    ///
    /// An editor already open on that group stays as it is, so a repeated
    /// request does not reset what was typed. An editor open on another
    /// group is closed first, and its typed name is committed.
    pub(super) fn open_group_editor(&mut self, group: TabGroupId, name: &str) {
        match self.group_editor.take() {
            Some(open) if open.group == group => self.group_editor = Some(open),
            other => {
                if let Some(open) = other {
                    open.commit_into(self);
                }
                self.group_editor = Some(GroupEditor::open(group, name));
            }
        }
    }

    /// Close the group editor, committing the name typed into it.
    pub(super) fn close_group_editor(&mut self) {
        if let Some(open) = self.group_editor.take() {
            open.commit_into(self);
        }
    }
}

/// What the editor was asked to do this frame, apart from renaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorExit {
    /// The editor stays open.
    Stay,
    /// The editor closes and the name, if changed, is committed.
    CommitAndClose,
    /// The editor closes and the name is left as it was.
    Restore,
}

/// What drawing the editor came to this frame.
pub(super) struct EditorOutcome {
    /// The action the editor asks for, if any.
    pub(super) action: TabBarAction,
    /// The name to commit, when the editor closed with a changed name or a
    /// closing action was chosen while the name was changed.
    pub(super) rename: Option<(TabGroupId, String)>,
    /// Whether the editor was drawn this frame, the frame it closed included.
    pub(super) popup: TabBarPopup,
}

impl EditorOutcome {
    /// Fold what the editor did into `action`, the action the bar is about to
    /// return. An action the editor chose wins. A name is committed as
    /// `RenameGroup` when nothing else is asked for, and written to the model
    /// directly otherwise, so that it is not lost.
    pub(super) fn fold_into(self, win: &mut PerWindowState, action: &mut TabBarAction) {
        let chose = !matches!(self.action, TabBarAction::None);
        if let Some((group, name)) = self.rename {
            if matches!(action, TabBarAction::None) && !chose {
                *action = TabBarAction::RenameGroup(group, name);
            } else if let Err(e) = win.tabs.set_group_name(group, Some(name)) {
                tracing::debug!("group editor: set_group_name failed: {e}");
            }
        }
        if chose {
            *action = self.action;
        }
    }

    /// The editor was not drawn.
    const fn closed() -> Self {
        Self {
            action: TabBarAction::None,
            rename: None,
            popup: TabBarPopup::Closed,
        }
    }
}

/// What the editor shows about its group.
struct EditorFacts {
    /// The group's current colour.
    color: TabGroupColor,
    /// Whether the group holds every tab of the window, so closing it would
    /// close the window.
    holds_every_tab: HoldsEveryTab,
}

/// Whether a group holds every tab of its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldsEveryTab {
    /// It does.
    Yes,
    /// The window has a tab outside the group.
    No,
}

impl FreminalGui {
    /// Draw the group editor of `win`, if one is open, under `anchor`, the
    /// rect of its group's chip. Returns what the user did.
    ///
    /// The editor closes, without an action, when its group no longer exists
    /// or its chip is not drawn this frame (`anchor` is `None`). A covered
    /// editor is drawn disabled, and the user can do nothing with it.
    pub(super) fn show_group_editor(
        &self,
        ui: &egui::Ui,
        win: &mut PerWindowState,
        anchor: Option<egui::Rect>,
    ) -> EditorOutcome {
        let Some(mut editor) = win.group_editor.take() else {
            return EditorOutcome::closed();
        };
        let (Some(group), Some(anchor)) = (win.tabs.group(editor.group), anchor) else {
            // The group is gone, or its chip is not drawn (it left the shown
            // run): the editor closes, and a name typed into it is kept for
            // a group that still exists.
            editor.commit_into(win);
            return EditorOutcome::closed();
        };
        let facts = EditorFacts {
            color: group.color,
            holds_every_tab: if win
                .tabs
                .group_tab_indices(group.id)
                .is_some_and(|run| run.len() == win.tabs.tab_count())
            {
                HoldsEveryTab::Yes
            } else {
                HoldsEveryTab::No
            },
        };
        let palette = previewing(
            win.effective_theme(&self.config),
            self.preview_theme.as_ref(),
            win.os_color_scheme,
        )
        .palette;

        let cover = self.dialog_cover(win, WindowOverlay::TabGroupEditor);
        let mut action = TabBarAction::None;
        let layer = editor_layer(editor.group);
        let area = egui::Area::new(layer.id)
            .order(layer.order)
            .fixed_pos(anchor.left_bottom())
            .constrain(true)
            .show(ui.ctx(), |ui| {
                if cover == OverlayCover::Covered {
                    ui.disable();
                }
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    Self::show_editor_content(ui, &mut editor, &facts, cover, &palette, &mut action)
                })
            });
        let mut exit = area.inner.inner;
        let pressed_outside = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|pos| !area.response.rect.contains(pos))
        });
        if pressed_outside && cover == OverlayCover::Clear && exit == EditorExit::Stay {
            exit = EditorExit::CommitAndClose;
            ui.input_mut(take_typed_text);
        }

        // The typed name is committed only when the editor closes. An action
        // that leaves it open (a colour swatch) keeps the typed text in the
        // editor, so Escape still restores the original name.
        let rename = match exit {
            EditorExit::CommitAndClose => editor.changed_name(),
            EditorExit::Stay if closing_action(&action) => editor.changed_name(),
            EditorExit::Restore | EditorExit::Stay => None,
        }
        .map(|name| (editor.group, name));
        let closes = exit != EditorExit::Stay || closing_action(&action);
        if !closes {
            win.group_editor = Some(editor);
        }
        EditorOutcome {
            action,
            rename,
            popup: TabBarPopup::Open,
        }
    }

    /// The contents of the editor: the name field, the swatches and the
    /// buttons. Returns whether the editor was asked to close, and sets
    /// `action` to what a button chose.
    fn show_editor_content(
        ui: &mut egui::Ui,
        editor: &mut GroupEditor,
        facts: &EditorFacts,
        cover: OverlayCover,
        palette: &ThemePalette,
        action: &mut TabBarAction,
    ) -> EditorExit {
        let group = editor.group;
        let edit_id = egui::Id::unique(("group_editor_name", group));
        if cover == OverlayCover::Clear {
            // The field is focused every frame, so a held Escape needs nothing
            // more.
            let _ = ui.input_mut(take_held_repeats);
        }
        // Before the field is drawn: or it does not read what was typed in its
        // first frame, or reads it while covered.
        focus_before_field(ui, edit_id, cover.field_input());
        let response = ui.add(
            egui::TextEdit::singleline(&mut editor.name)
                .id(edit_id)
                .hint_text("Group name")
                .desired_width(NAME_FIELD_WIDTH)
                .lock_focus(true),
        );
        let pressed = |key| cover == OverlayCover::Clear && ui.input(|i| i.key_pressed(key));
        if cover == OverlayCover::Clear {
            // Focus is requested on every frame, or the terminal takes it back.
            response.request_focus();
        }
        let enter = pressed(egui::Key::Enter);
        let escape = pressed(egui::Key::Escape);

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for color in TabGroupColor::ALL {
                if let Some(chosen) = Self::show_swatch(ui, palette, color, facts.color) {
                    *action = TabBarAction::SetGroupColor(group, chosen);
                }
            }
        });
        ui.add_space(4.0);

        if ui.button("New Tab in Group").clicked() {
            *action = TabBarAction::NewTabInGroup(group);
        }
        if ui.button("Ungroup").clicked() {
            *action = TabBarAction::Ungroup(group);
        }
        let can_close = facts.holds_every_tab == HoldsEveryTab::No;
        let close = ui.add_enabled(can_close, egui::Button::new("Close Group"));
        if close.clickable_when(can_close).clicked() {
            *action = TabBarAction::CloseGroup(group);
        }

        if escape {
            ui.input_mut(|input| take_presses_and_text_before(input, egui::Key::Escape));
            EditorExit::Restore
        } else if enter {
            ui.input_mut(|input| take_presses_and_text_before(input, egui::Key::Enter));
            EditorExit::CommitAndClose
        } else {
            EditorExit::Stay
        }
    }

    /// Draw one colour swatch, ringed when it is `current`. Returns the colour
    /// when it was clicked.
    fn show_swatch(
        ui: &mut egui::Ui,
        palette: &ThemePalette,
        color: TabGroupColor,
        current: TabGroupColor,
    ) -> Option<TabGroupColor> {
        let colors = palette.tab_group_colors(color);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(SWATCH_SIDE, SWATCH_SIDE), egui::Sense::click());
        let response = response.clickable().on_hover_text(color.label());
        ui.painter()
            .rect_filled(rect, 3.0, rgb_to_color32(colors.fill));
        if color == current {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                3.0,
                egui::Stroke::new(2.0, rgb_to_color32(colors.on_fill)),
                egui::StrokeKind::Inside,
            );
        }
        response.clicked().then_some(color)
    }
}

/// The egui layer the editor of `group` is drawn in.
pub(super) fn editor_layer(group: TabGroupId) -> egui::LayerId {
    egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique(("group_editor", group)),
    )
}

/// Whether choosing `action` ends the editor: the three buttons do, a colour
/// does not.
const fn closing_action(action: &TabBarAction) -> bool {
    matches!(
        action,
        TabBarAction::NewTabInGroup(_) | TabBarAction::Ungroup(_) | TabBarAction::CloseGroup(_)
    )
}
