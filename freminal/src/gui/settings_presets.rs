// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The Presets tab of the Settings window: the list of presets and the editor
//! for the selected one.
//!
//! The editor changes a [`PresetsConfig`] and knows nothing about saving it.
//! What is typed into a name box is kept apart from that config, because the
//! config cannot hold a name that is blank or used twice. While a box holds
//! such a name the config keeps the last name it accepted, and
//! [`PresetsEditor::block_save`] tells the owner not to save.
//!
//! An environment value may be a token or a password. Nothing here puts one in
//! a message, and none of the types holding one implements `Debug`.

use std::borrow::Cow;
use std::collections::BTreeMap;

use egui::{ComboBox, Id, Key, Response, TextEdit, TextStyle, TextWrapMode, Ui, WidgetText};
use freminal_common::config::BellMode;
use freminal_common::custom_theme::CustomThemesConfig;
use freminal_common::keybindings::{BindingMap, KeyAction, KeyCombo};
use freminal_common::preset::{EnvFault, Preset, PresetEnv, PresetsConfig};

use super::chrome_paint::prose::{help_text, section_heading};
use super::chrome_paint::row::{RowState, item_row_with_stop};
use super::chrome_paint::surface::ChromeShape;
use super::hover_cursor::HoverAffordance;
use super::listening::Listening;
use super::one_stop_list::{Use, list_inputs, one_stop_list};
use super::settings_scroll::{SCROLL_HINT, keep_in_view, scroll_by_keys};
use super::settings_theme::{theme_choices, theme_label};

/// The choice that leaves a key out of the preset.
const GLOBAL_CHOICE: &str = "Use the global setting";

/// Keeps what the list of presets remembers apart from other lists.
const LIST_SALT: &str = "presets_list";

/// What a value shows as where it cannot be revealed.
const MASKED_VALUE: &str = "••••••";

/// What a preset is for.
const PURPOSE: &str = "A preset is a named set of settings, such as a theme, a shell or \
                       environment variables, for the tabs and panes you choose. It does not \
                       change the global settings.";

/// Whether the presets may be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PresetsAccess {
    /// Every key can be edited.
    Editable,
    /// The config is managed or read-only: the presets are only listed.
    ReadOnly,
    /// A prompt is asking about the unsaved changes: the list is
    /// [`Listening::Held`], and nothing can be changed.
    BehindPrompt,
}

/// Whether the environment values of the selected preset can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnvValues {
    Hidden,
    Shown,
}

/// The name box that is to take the keyboard focus when it is next drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusRequest {
    Nothing,
    PresetName,
    /// The name box of the environment row with this id.
    EnvName(u64),
}

/// One environment variable as typed.
struct EnvRow {
    /// Keeps the row's text boxes apart from every other row's.
    id: u64,
    name: String,
    value: String,
    /// The name and value the row was filled from, if it came from the config.
    /// Text that still equals these is accepted whatever it holds, so that a
    /// file this editor would not write never blocks saving.
    loaded: Option<(String, String)>,
}

impl EnvRow {
    /// Whether the row stands for no variable: nothing is in either box.
    const fn is_blank(&self) -> bool {
        let loaded_blank = matches!(&self.loaded, Some((name, value))
            if name.is_empty() && value.is_empty());
        self.name.is_empty() && self.value.is_empty() && !loaded_blank
    }

    fn name_is_loaded(&self) -> bool {
        matches!(&self.loaded, Some((name, _)) if *name == self.name)
    }

    fn value_is_loaded(&self) -> bool {
        matches!(&self.loaded, Some((_, value)) if *value == self.value)
    }
}

/// Why an environment row is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowProblem {
    NoName,
    ForbiddenInName,
    RepeatedName,
    NulInValue,
}

impl RowProblem {
    const fn message(self) -> &'static str {
        match self {
            Self::NoName => "An environment variable needs a name.",
            Self::ForbiddenInName => "A name cannot contain '=' or a NUL character.",
            Self::RepeatedName => "Another row already has this name.",
            Self::NulInValue => "A value cannot contain a NUL character.",
        }
    }
}

impl From<EnvFault> for RowProblem {
    fn from(fault: EnvFault) -> Self {
        match fault {
            EnvFault::EmptyName => Self::NoName,
            EnvFault::ForbiddenInName => Self::ForbiddenInName,
            EnvFault::NulInValue => Self::NulInValue,
        }
    }
}

/// Why the row at `index` cannot be written to the config.
fn row_problem(rows: &[EnvRow], index: usize) -> Option<RowProblem> {
    let row = rows.get(index)?;
    if row.is_blank() {
        return None;
    }
    if !row.name_is_loaded() {
        if let Some(fault) = EnvFault::in_name(&row.name) {
            return Some(fault.into());
        }
        let repeated = rows.iter().enumerate().any(|(other_index, other)| {
            other_index != index && !other.is_blank() && other.name == row.name
        });
        if repeated {
            return Some(RowProblem::RepeatedName);
        }
    }
    if row.value_is_loaded() {
        None
    } else {
        EnvFault::in_value(&row.value).map(RowProblem::from)
    }
}

/// The text box of a key that is left out of the preset when the box is
/// emptied.
struct OptionalText {
    text: String,
    /// What the config held when the box was filled.
    loaded: Option<String>,
}

impl OptionalText {
    fn new(loaded: Option<&String>) -> Self {
        Self {
            text: loaded.cloned().unwrap_or_default(),
            loaded: loaded.cloned(),
        }
    }

    fn is_loaded(&self) -> bool {
        self.text == self.loaded.as_deref().unwrap_or_default()
    }

    /// Why the box cannot be written to the config. As with a variable, text
    /// that came from the config is accepted whatever it holds.
    fn problem(&self) -> Option<RowProblem> {
        (!self.is_loaded() && self.text.contains('\0')).then_some(RowProblem::NulInValue)
    }

    /// Write the box to `value`, unless what it holds is refused.
    fn settle(&self, value: &mut Option<String>) {
        if self.is_loaded() {
            value.clone_from(&self.loaded);
        } else if self.problem().is_none() {
            *value = (!self.text.is_empty()).then(|| self.text.clone());
        }
    }
}

/// Why a preset cannot be given the name typed for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameProblem {
    Blank,
    Taken,
}

impl NameProblem {
    /// Why `name`, typed for a preset that is not already called that, cannot
    /// be used.
    fn of(name: &str, presets: &PresetsConfig) -> Option<Self> {
        // A preset with nothing set can only fail for its name.
        if Preset::default()
            .validate(name, &CustomThemesConfig::default())
            .is_err()
        {
            Some(Self::Blank)
        } else {
            presets.get(name).is_some().then_some(Self::Taken)
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::Blank => "A name must not be empty or only spaces.",
            Self::Taken => "Another preset already has this name.",
        }
    }
}

/// The text boxes of one preset.
struct Boxes {
    /// Keeps these boxes apart from every other preset's, across renames.
    id: u64,
    name: String,
    shell: OptionalText,
    command: OptionalText,
    env: Vec<EnvRow>,
}

impl Boxes {
    fn env_is_acceptable(&self) -> bool {
        (0..self.env.len()).all(|index| row_problem(&self.env, index).is_none())
    }

    /// The variables the rows stand for.
    fn env_vars(&self) -> PresetEnv {
        PresetEnv::new(
            self.env
                .iter()
                .filter(|row| !row.is_blank())
                .map(|row| (row.name.clone(), row.value.clone()))
                .collect(),
        )
    }
}

/// The state of the Presets tab.
///
/// The boxes are filled from the config when a preset is first shown and are
/// authoritative from then on, so the owner must call [`Self::forget`]
/// whenever it replaces the config underneath the editor.
pub(super) struct PresetsEditor {
    /// The name of the preset being edited.
    selected: Option<String>,
    /// The boxes of every preset shown so far, by the name the config has.
    boxes: BTreeMap<String, Boxes>,
    env_values: EnvValues,
    focus: FocusRequest,
    /// The names in the order the list shows them: name order at rest, held
    /// while a name is being typed so that its row does not move.
    order: Vec<String>,
    /// The message [`Self::block_save`] last gave, while it may still be on
    /// the status line.
    reported: Option<String>,
    next_id: u64,
}

impl PresetsEditor {
    pub(super) const fn new() -> Self {
        Self {
            selected: None,
            boxes: BTreeMap::new(),
            env_values: EnvValues::Hidden,
            focus: FocusRequest::Nothing,
            order: Vec::new(),
            reported: None,
            next_id: 0,
        }
    }

    /// Drop the selection and every box, so that the next frame shows the
    /// config as it is. A message about a box that is gone leaves `status`.
    pub(super) fn forget(&mut self, status: &mut Option<String>) {
        if self.reported.is_some() && *status == self.reported {
            *status = None;
        }
        // The ids keep counting: egui remembers a box's undo history by id.
        *self = Self {
            next_id: self.next_id,
            ..Self::new()
        };
    }

    /// Whether any box holds text that `presets` could not take.
    pub(super) fn has_unresolved(&self, presets: &PresetsConfig) -> bool {
        self.first_unresolved(presets).is_some()
    }

    /// Apply what can be applied. If a box still cannot be, select its preset
    /// and return what to fix; the config must then not be saved.
    pub(super) fn block_save(&mut self, presets: &mut PresetsConfig) -> Option<String> {
        self.settle(presets);
        let unresolved = self.first_unresolved(presets);
        if let Some((name, _)) = &unresolved {
            self.select(name);
        }
        self.reported = unresolved.map(refusal);
        self.reported.clone()
    }

    /// Keep the message [`Self::block_save`] put on the status line true: it
    /// names what still blocks saving, and goes once nothing does. Any other
    /// message is left alone.
    pub(super) fn update_status(&mut self, presets: &PresetsConfig, status: &mut Option<String>) {
        if self.reported.is_none() {
            return;
        }
        if *status != self.reported {
            self.reported = None;
            return;
        }
        self.reported = self.first_unresolved(presets).map(refusal);
        status.clone_from(&self.reported);
    }

    /// Draw the tab. `bindings` are the shortcuts it names.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetsConfig,
        custom_themes: &CustomThemesConfig,
        shape: ChromeShape,
        access: PresetsAccess,
        bindings: &BindingMap,
    ) {
        help_text(ui, PURPOSE);
        ui.add_space(4.0);
        let listening = match access {
            PresetsAccess::Editable => Listening::Choosing,
            PresetsAccess::BehindPrompt => Listening::Held,
            PresetsAccess::ReadOnly => {
                show_read_only(ui, presets, custom_themes, bindings);
                return;
            }
        };
        self.show_editable(ui, presets, custom_themes, shape, listening, bindings);
    }

    fn first_unresolved(&self, presets: &PresetsConfig) -> Option<(String, String)> {
        self.boxes.iter().find_map(|(key, boxes)| {
            if boxes.name != *key {
                let problem = NameProblem::of(&boxes.name, presets).unwrap_or(NameProblem::Taken);
                return Some((key.clone(), problem.message().to_owned()));
            }
            let text = [("shell", &boxes.shell), ("command", &boxes.command)]
                .into_iter()
                .find_map(|(field, text)| {
                    let problem = text.problem()?;
                    Some((key.clone(), format!("{field}: {}", problem.message())))
                });
            text.or_else(|| {
                (0..boxes.env.len()).find_map(|index| {
                    row_problem(&boxes.env, index).map(|problem| {
                        let row = index + 1;
                        (
                            key.clone(),
                            format!("environment row {row}: {}", problem.message()),
                        )
                    })
                })
            })
        })
    }

    /// Write every box that is acceptable to `presets`.
    ///
    /// Runs after anything that could change what is acceptable: deleting a
    /// preset frees its name for a box that was refused it.
    fn settle(&mut self, presets: &mut PresetsConfig) {
        while self.rename_one(presets) {}
        for (key, boxes) in &self.boxes {
            let Some(preset) = presets.by_name.get_mut(key) else {
                continue;
            };
            boxes.shell.settle(&mut preset.shell);
            boxes.command.settle(&mut preset.command);
            // A preset's variables are written only when every row is
            // acceptable, so two rows can never collapse into one.
            if boxes.env_is_acceptable() {
                preset.env = boxes.env_vars();
            }
        }
    }

    /// Rename one preset whose name box holds a usable new name.
    fn rename_one(&mut self, presets: &mut PresetsConfig) -> bool {
        let Some((from, to)) = self.boxes.iter().find_map(|(key, boxes)| {
            (boxes.name != *key && NameProblem::of(&boxes.name, presets).is_none())
                .then(|| (key.clone(), boxes.name.clone()))
        }) else {
            return false;
        };
        if let Some(preset) = presets.by_name.remove(&from) {
            presets.by_name.insert(to.clone(), preset);
        }
        if let Some(boxes) = self.boxes.remove(&from) {
            self.boxes.insert(to.clone(), boxes);
        }
        if let Some(row) = self.order.iter_mut().find(|row| **row == from) {
            row.clone_from(&to);
        }
        if self.selected.as_ref() == Some(&from) {
            self.selected = Some(to);
        }
        true
    }

    fn select(&mut self, name: &str) {
        if self.selected.as_deref() != Some(name) {
            self.selected = Some(name.to_owned());
            self.env_values = EnvValues::Hidden;
        }
    }

    const fn new_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    fn show_editable(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetsConfig,
        custom_themes: &CustomThemesConfig,
        shape: ChromeShape,
        listening: Listening,
        bindings: &BindingMap,
    ) {
        show_notes(ui);
        ui.add_space(8.0);
        self.show_list(ui, presets, shape, listening);
        ui.add_space(8.0);
        // Just above the name box, which Add scrolls to, so that it is in view
        // for whoever has just added a preset.
        show_usage(ui, PresetsAccess::Editable, bindings);
        ui.add_space(8.0);
        if let Some(name) = self.selected.clone() {
            ui.separator();
            self.show_selected(ui, presets, custom_themes, &name, listening);
        }
        self.settle(presets);
    }

    /// The presets to pick from, and the buttons that add and remove them.
    ///
    /// Moving to a preset with the keyboard selects it: that only shows it.
    fn show_list(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetsConfig,
        shape: ChromeShape,
        listening: Listening,
    ) {
        let current = self
            .selected
            .clone()
            .filter(|name| presets.get(name).is_some());
        match current.or_else(|| presets.by_name.keys().next().cloned()) {
            Some(name) => self.select(&name),
            None => self.selected = None,
        }

        self.arrange(ui, presets);
        let row_id = |name: &str| Id::unique((LIST_SALT, name));
        let ([input], moved) = list_inputs(ui, [LIST_SALT], listening);
        // Before the list is drawn, or for one frame the row left would still
        // be the selected one.
        if moved == Use::Used
            && let Some(name) = self
                .order
                .iter()
                .find(|name| input.focused_row() == Some(row_id(name)))
                .cloned()
        {
            self.select(&name);
        }
        let rows: Vec<Id> = self.order.iter().map(|name| row_id(name)).collect();
        let selected = self
            .order
            .iter()
            .position(|name| self.selected.as_ref() == Some(name))
            .unwrap_or(0);
        let list = one_stop_list(
            ui,
            &self.order,
            &rows,
            selected,
            // A reload, or a name that stops a save, selects without the list.
            input.focus_follows_chosen(),
            |ui, at, name, stop| {
                let state = if at == selected {
                    RowState::Selected
                } else {
                    RowState::Idle
                };
                item_row_with_stop(ui, shape, state, stop, name, |_| {})
            },
        );
        if let Some(name) = list.picked().cloned() {
            self.select(&name);
        }
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            if is_pressed(ui, "Add", listening) {
                self.add(presets);
            }
            if let Some(name) = self.selected.clone() {
                if is_pressed(ui, "Duplicate", listening) {
                    self.duplicate(presets, &name);
                }
                if is_pressed(ui, "Delete", listening) {
                    self.delete(presets, &name);
                }
            }
        });
    }

    /// Bring [`Self::order`] up to date with `presets`.
    fn arrange(&mut self, ui: &Ui, presets: &PresetsConfig) {
        let naming = self
            .selected
            .as_ref()
            .and_then(|name| self.boxes.get(name))
            .is_some_and(|boxes| ui.memory(|memory| memory.has_focus(name_box_id(boxes.id))));
        if naming {
            self.order.retain(|name| presets.get(name).is_some());
            // A new row starts at the end, by the button that made it.
            for name in presets.by_name.keys() {
                if !self.order.contains(name) {
                    self.order.push(name.clone());
                }
            }
        } else {
            self.order = presets.by_name.keys().cloned().collect();
        }
    }

    fn add(&mut self, presets: &mut PresetsConfig) {
        let name = free_name(presets, "preset");
        presets.by_name.insert(name.clone(), Preset::default());
        self.select(&name);
        self.focus = FocusRequest::PresetName;
    }

    fn duplicate(&mut self, presets: &mut PresetsConfig, source: &str) {
        let Some(preset) = presets.get(source).cloned() else {
            return;
        };
        let name = free_name(presets, &format!("{source} copy"));
        presets.by_name.insert(name.clone(), preset);
        self.select(&name);
    }

    /// Remove `name` and select the preset after it, or else the one before.
    fn delete(&mut self, presets: &mut PresetsConfig, name: &str) {
        presets.by_name.remove(name);
        self.boxes.remove(name);
        let neighbour = presets
            .by_name
            .keys()
            .find(|other| other.as_str() > name)
            .or_else(|| presets.by_name.keys().next_back())
            .cloned();
        match neighbour {
            Some(neighbour) => self.select(&neighbour),
            None => self.selected = None,
        }
    }

    /// Fill the boxes of the preset `name` unless they are already filled.
    fn fill_boxes(&mut self, presets: &PresetsConfig, name: &str) {
        if self.boxes.contains_key(name) {
            return;
        }
        let Some(preset) = presets.get(name) else {
            return;
        };
        let env = preset
            .env
            .vars()
            .iter()
            .map(|(variable, value)| EnvRow {
                id: self.new_id(),
                name: variable.clone(),
                value: value.clone(),
                loaded: Some((variable.clone(), value.clone())),
            })
            .collect();
        let boxes = Boxes {
            id: self.new_id(),
            name: name.to_owned(),
            shell: OptionalText::new(preset.shell.as_ref()),
            command: OptionalText::new(preset.command.as_ref()),
            env,
        };
        self.boxes.insert(name.to_owned(), boxes);
    }

    /// The editor for the preset `name`.
    fn show_selected(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetsConfig,
        custom_themes: &CustomThemesConfig,
        name: &str,
        listening: Listening,
    ) {
        self.fill_boxes(presets, name);
        self.show_name(ui, presets, name, listening);
        // The name box may just have renamed the preset.
        let Some(name) = self.selected.clone() else {
            return;
        };
        let Some(preset) = presets.by_name.get_mut(&name) else {
            return;
        };
        let Some(boxes) = self.boxes.get_mut(&name) else {
            return;
        };
        let id = boxes.id;
        show_appearance(ui, preset, custom_themes, id, listening);
        let shell = ("preset_shell", id);
        show_optional_text(ui, "Shell:", shell, &mut boxes.shell, listening);
        let command = ("preset_command", id);
        show_optional_text(ui, "Command:", command, &mut boxes.command, listening);
        ui.add_space(8.0);
        self.show_env(ui, &name, listening);
    }

    fn show_name(
        &mut self,
        ui: &mut Ui,
        presets: &mut PresetsConfig,
        name: &str,
        listening: Listening,
    ) {
        let Some(boxes) = self.boxes.get_mut(name) else {
            return;
        };
        let label = ui.label("Name:");
        let id = name_box_id(boxes.id);
        let mut output = listening.text_box(ui, id, &mut boxes.name, |ui, text| {
            TextEdit::singleline(text).id(id).show(ui)
        });
        let response = keep_in_view(output.response.response.clone()).labelled_by(label.id);
        if self.focus == FocusRequest::PresetName {
            self.focus = FocusRequest::Nothing;
            // All of it selected, so that typing replaces the made-up name.
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(boxes.name.chars().count()),
            );
            output.state.cursor.set_char_range(Some(all));
            output.state.store(ui.ctx(), response.id);
            response.request_focus();
            response.scroll_to_me(None);
        }

        self.settle(presets);

        let Some(current) = self.selected.as_ref() else {
            return;
        };
        if let Some(boxes) = self.boxes.get(current)
            && boxes.name != *current
        {
            let problem = NameProblem::of(&boxes.name, presets).unwrap_or(NameProblem::Taken);
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{} It is still called \"{current}\".", problem.message()),
            );
        }
    }

    /// The environment variables of the preset `name`, one row each.
    fn show_env(&mut self, ui: &mut Ui, name: &str, listening: Listening) {
        ui.label("Environment variables:");
        let Some(boxes) = self.boxes.get_mut(name) else {
            return;
        };
        let mut removed = None;
        for index in 0..boxes.env.len() {
            let Some(row) = boxes.env.get_mut(index) else {
                continue;
            };
            ui.horizontal(|ui| {
                let label = ui.label("Variable");
                let id = egui::Id::unique(("preset_env_name", row.id));
                let response = listening.text_box(ui, id, &mut row.name, |ui, text| {
                    ui.add(TextEdit::singleline(text).id(id).desired_width(130.0))
                });
                let response = keep_in_view(response).labelled_by(label.id);
                if self.focus == FocusRequest::EnvName(row.id) {
                    self.focus = FocusRequest::Nothing;
                    response.request_focus();
                }
                let label = ui.label("Value");
                let id = egui::Id::unique(("preset_env_value", row.id));
                let response = listening.text_box(ui, id, &mut row.value, |ui, text| {
                    ui.add(
                        TextEdit::singleline(text)
                            .id(id)
                            .password(self.env_values == EnvValues::Hidden)
                            .desired_width(160.0),
                    )
                });
                keep_in_view(response).labelled_by(label.id);
                if is_pressed(ui, "Remove", listening) {
                    removed = Some(index);
                }
            });
            if let Some(problem) = row_problem(&boxes.env, index) {
                ui.colored_label(ui.visuals().warn_fg_color, problem.message());
            }
        }
        if let Some(index) = removed {
            boxes.env.remove(index);
        }

        let has_rows = !boxes.env.is_empty();
        let mut add = false;
        ui.horizontal(|ui| {
            add = is_pressed(ui, "Add variable", listening);
            if has_rows {
                let (label, next) = match self.env_values {
                    EnvValues::Hidden => ("Show values", EnvValues::Shown),
                    EnvValues::Shown => ("Hide values", EnvValues::Hidden),
                };
                if keep_in_view(ui.button(label)).clicked() {
                    self.env_values = next;
                }
            }
        });
        if add {
            let id = self.new_id();
            if let Some(boxes) = self.boxes.get_mut(name) {
                boxes.env.push(EnvRow {
                    id,
                    name: String::new(),
                    value: String::new(),
                    loaded: None,
                });
                self.focus = FocusRequest::EnvName(id);
            }
        }
    }
}

fn name_box_id(boxes: u64) -> egui::Id {
    egui::Id::unique(("preset_name", boxes))
}

/// Draw a button that adds or removes something, and say whether it is pressed.
fn is_pressed(ui: &mut Ui, label: &str, listening: Listening) -> bool {
    listening.clicked(&keep_in_view(ui.button(label)))
}

/// The status line for a box that stops the config being saved.
fn refusal((name, problem): (String, String)) -> String {
    format!("Not saved. Preset \"{name}\": {problem}")
}

/// `base`, or `base` with the first number that makes it a name no preset has.
fn free_name(presets: &PresetsConfig, base: &str) -> String {
    let mut name = base.to_owned();
    let mut number: usize = 1;
    while presets.get(&name).is_some() {
        number += 1;
        name = format!("{base} {number}");
    }
    name
}

/// The ways to use a preset, each with its shortcuts if it has any.
fn show_usage(ui: &mut Ui, access: PresetsAccess, bindings: &BindingMap) {
    let introduction = match access {
        PresetsAccess::Editable | PresetsAccess::BehindPrompt => {
            "To use a preset, click Apply to save it, then in a terminal window choose one of:"
        }
        PresetsAccess::ReadOnly => "To use a preset, in a terminal window choose one of:",
    };
    help_text(ui, introduction);
    for (menu, action, effect) in [
        (
            "Tab",
            KeyAction::NewTabWithPreset,
            "opens a new tab with everything the preset sets.",
        ),
        (
            "Pane",
            KeyAction::SwitchPreset,
            "gives the window's focused pane the preset's theme, bell and ligatures. Its program \
             keeps running.",
        ),
    ] {
        let combos: Vec<String> = bindings
            .all_combos_for(action)
            .iter()
            .map(KeyCombo::display_platform)
            .collect();
        let keys = if combos.is_empty() {
            String::new()
        } else {
            format!(" ({})", combos.join(", "))
        };
        let name = action.display_label();
        help_text(ui, format!("• {menu} menu, {name}{keys}: {effect}"));
    }
}

/// When a change is felt, and where values end up.
fn show_notes(ui: &mut Ui) {
    help_text(
        ui,
        "Apply saves your changes but does not put a preset on any pane. Only panes that already \
         use a preset take its changed theme, bell or ligatures setting at once; shell, command \
         and environment apply to panes opened with it afterwards. The command is typed into new \
         tabs and saved layouts, not into splits or a restored session.",
    );
    help_text(
        ui,
        "Renaming or deleting a preset: open panes that use it go back to the global theme, bell \
         and ligatures, and saved layouts that name it open without it.",
    );
    help_text(
        ui,
        "Environment values are stored as plain text in the config file.",
    );
}

const fn bell_name(mode: BellMode) -> &'static str {
    match mode {
        BellMode::Visual => "Visual",
        BellMode::None => "None",
        BellMode::Audio => "Audio",
        BellMode::Both => "Both",
    }
}

/// How a preset's `ligatures` key reads, set or not.
const fn ligatures_name(ligatures: Option<bool>) -> &'static str {
    match ligatures {
        Some(true) => "On",
        Some(false) => "Off",
        None => GLOBAL_CHOICE,
    }
}

/// The choices for how a pane looks and sounds: themes, bell and ligatures.
fn show_appearance(
    ui: &mut Ui,
    preset: &mut Preset,
    custom_themes: &CustomThemesConfig,
    id: u64,
    listening: Listening,
) {
    let choices = theme_choices(custom_themes);
    let themes = || {
        choices.iter().map(|choice| {
            (
                choice.theme.slug.to_string(),
                Cow::from(choice.label.as_str()),
            )
        })
    };
    for (label, salt, current) in [
        ("Dark theme:", "preset_dark_theme", &mut preset.dark_theme),
        (
            "Light theme:",
            "preset_light_theme",
            &mut preset.light_theme,
        ),
    ] {
        let shown = current.as_deref().map_or_else(
            || GLOBAL_CHOICE.to_owned(),
            |name| theme_label(name, custom_themes),
        );
        show_choice(ui, label, (salt, id), &shown, current, themes(), listening);
    }
    let shown = preset.bell.map_or(GLOBAL_CHOICE, bell_name);
    let modes = [
        BellMode::Visual,
        BellMode::Audio,
        BellMode::Both,
        BellMode::None,
    ];
    show_choice(
        ui,
        "Bell:",
        ("preset_bell", id),
        shown,
        &mut preset.bell,
        modes
            .into_iter()
            .map(|mode| (mode, Cow::from(bell_name(mode)))),
        listening,
    );
    let shown = ligatures_name(preset.ligatures);
    show_choice(
        ui,
        "Ligatures:",
        ("preset_ligatures", id),
        shown,
        &mut preset.ligatures,
        [true, false]
            .into_iter()
            .map(|value| (value, Cow::from(ligatures_name(Some(value))))),
        listening,
    );
}

/// Whether the keyboard focus was on a combo box or in its open list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListFocus {
    Inside,
    Outside,
}

/// A combo box over "use the global setting" and `options`, usable from the
/// keyboard: picking an entry or pressing Escape closes the list and returns
/// the focus to the box, and tabbing out of the list closes it.
fn show_choice<'a, T: PartialEq>(
    ui: &mut Ui,
    label: &str,
    salt: (&str, u64),
    shown: &str,
    current: &mut Option<T>,
    options: impl Iterator<Item = (T, Cow<'a, str>)>,
    listening: Listening,
) {
    let label = ui.label(label);
    let room = ui.available_width();
    let mut picked = false;
    let mut in_list = ListFocus::Outside;
    let combo = ComboBox::from_id_salt(salt)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            let options = options.map(|(value, name)| (Some(value), name));
            let global = (None, Cow::from(GLOBAL_CHOICE));
            for (value, name) in std::iter::once(global).chain(options) {
                // A click closes the list by itself; Enter and Space do not.
                let entry = keep_in_view(list_entry(
                    ui,
                    room,
                    current.as_ref(),
                    value.as_ref(),
                    &name,
                ))
                .clickable();
                // Asked now: Tab moves the focus on as the next entry is added.
                if entry.has_focus() {
                    in_list = ListFocus::Inside;
                }
                if listening.clicked(&entry) {
                    *current = value;
                }
                if entry.clicked() {
                    picked = true;
                    ui.close();
                }
            }
        });
    let response = keep_in_view(combo.response)
        .clickable()
        .labelled_by(label.id);
    let open = combo.inner.is_some();
    if open {
        let focus = if response.has_focus() {
            ListFocus::Inside
        } else {
            in_list
        };
        let before = ui.data_mut(|data| data.get_temp::<ListFocus>(response.id));
        ui.data_mut(|data| data.insert_temp(response.id, focus));
        // egui leaves the list open wherever the focus goes.
        let tabbed = ui.input(|input| input.key_pressed(Key::Tab));
        if focus == ListFocus::Outside && (tabbed || before == Some(ListFocus::Inside)) {
            egui::Popup::close_all(ui.ctx());
        }
    } else {
        ui.data_mut(|data| data.remove::<ListFocus>(response.id));
    }
    // Escape closes the list and takes the focus with it.
    if picked || (open && ui.input(|input| input.key_pressed(Key::Escape))) {
        response.request_focus();
    }
}

/// One entry of a combo box's open list, on one line no wider than `room`.
///
/// The list is as wide as its widest entry. A name of any length, or with a
/// line break in it, is cut with an ellipsis; assistive technology still reads
/// the whole of it.
fn list_entry<T: PartialEq>(
    ui: &mut Ui,
    room: f32,
    current: Option<&T>,
    value: Option<&T>,
    name: &str,
) -> Response {
    let whole = WidgetText::from(name).into_galley(
        ui,
        Some(TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Button,
    );
    let widest = 4.0_f32.mul_add(-ui.spacing().button_padding.x, room);
    if whole.rows.len() == 1 && whole.size().x <= widest {
        return ui.selectable_label(current == value, name);
    }
    ui.scope(|ui| {
        ui.set_max_width(widest);
        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
        ui.selectable_label(current == value, name)
    })
    .inner
}

/// The box of an [`OptionalText`], and under it why it is refused.
fn show_optional_text(
    ui: &mut Ui,
    label: &str,
    salt: (&str, u64),
    value: &mut OptionalText,
    listening: Listening,
) {
    let label = ui.label(label);
    let id = egui::Id::unique(salt);
    let response = listening.text_box(ui, id, &mut value.text, |ui, text| {
        ui.add(TextEdit::singleline(text).id(id))
    });
    keep_in_view(response).labelled_by(label.id);
    if let Some(problem) = value.problem() {
        ui.colored_label(ui.visuals().warn_fg_color, problem.message());
    }
}

/// Every preset and what it sets, for a config that cannot be changed.
fn show_read_only(
    ui: &mut Ui,
    presets: &PresetsConfig,
    custom_themes: &CustomThemesConfig,
    bindings: &BindingMap,
) {
    show_usage(ui, PresetsAccess::ReadOnly, bindings);
    ui.add_space(8.0);
    help_text(ui, SCROLL_HINT);
    scroll_by_keys(ui);
    for (name, preset) in presets.iter() {
        section_heading(ui, name);
        ui.indent(("preset_read_only", name), |ui| {
            let theme = |name: &Option<String>| {
                name.as_deref().map_or_else(
                    || GLOBAL_CHOICE.to_owned(),
                    |name| theme_label(name, custom_themes),
                )
            };
            ui.label(format!("Dark theme: {}", theme(&preset.dark_theme)));
            ui.label(format!("Light theme: {}", theme(&preset.light_theme)));
            let bell = preset.bell.map_or(GLOBAL_CHOICE, bell_name);
            ui.label(format!("Bell: {bell}"));
            let ligatures = ligatures_name(preset.ligatures);
            ui.label(format!("Ligatures: {ligatures}"));
            let shell = preset.shell.as_deref().unwrap_or(GLOBAL_CHOICE);
            ui.label(format!("Shell: {shell}"));
            let command = preset.command.as_deref().unwrap_or("None");
            ui.label(format!("Command: {command}"));
            for variable in preset.env.vars().keys() {
                ui.label(format!("Environment: {variable} = {MASKED_VALUE}"));
            }
        });
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    //! Every test drives the real Settings window with key events: Tab to a
    //! widget, then press or type. `AccessKit` says which widget has the focus.

    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use egui::accesskit::{Node, NodeId, TreeUpdate};
    use egui::{Event, Key, Modifiers};
    use freminal_common::config::{self, Config};
    use freminal_common::gui_theme::StyleProfile;

    use super::*;
    use crate::gui::chrome_paint::surface::SurfaceLook;
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
    use crate::gui::settings::{SettingsModal, SettingsTab};

    struct Window {
        ctx: egui::Context,
        modal: SettingsModal,
        path: PathBuf,
        tree: Option<TreeUpdate>,
        painted: Vec<String>,
        /// Where each of `painted` was drawn.
        places: Vec<egui::Rect>,
        /// What of each could be seen.
        clips: Vec<egui::Rect>,
        /// The rectangles painted, each with what of it could be seen.
        frames: Vec<(egui::epaint::RectShape, egui::Rect)>,
        /// The colour and font size of each of `painted`.
        inks: Vec<(egui::Color32, f32)>,
        size: egui::Vec2,
        _dir: tempfile::TempDir,
    }

    fn collect_text(shape: &egui::epaint::Shape, into: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                let place = text.visual_bounding_rect();
                into.push((text.galley.text().to_owned(), place));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_text(inner, into);
                }
            }
            _ => {}
        }
    }

    fn collect_inks(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Color32, f32)>) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                let format = text.galley.job.sections.first().map(|first| &first.format);
                let color = format
                    .map(|format| format.color)
                    .filter(|&color| color != egui::Color32::PLACEHOLDER);
                let size = format.map_or(0.0, |format| format.font_id.size);
                let color = text.override_text_color.or(color);
                into.push((color.unwrap_or(text.fallback_color), size));
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_inks(inner, into);
                }
            }
            _ => {}
        }
    }

    fn collect_frames(
        shape: &egui::epaint::Shape,
        clip: egui::Rect,
        into: &mut Vec<(egui::epaint::RectShape, egui::Rect)>,
    ) {
        match shape {
            egui::epaint::Shape::Rect(rect) => into.push((rect.clone(), clip)),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_frames(inner, clip, into);
                }
            }
            _ => {}
        }
    }

    impl Window {
        /// Settings opened on a config file holding `toml`, on the Presets tab.
        fn open(toml: &str) -> Self {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let path = dir.path().join("config.toml");
            std::fs::write(&path, toml).expect("write the config");
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut window = Self {
                ctx,
                modal: SettingsModal::new(Some(path.clone())),
                path,
                tree: None,
                painted: Vec::new(),
                places: Vec::new(),
                clips: Vec::new(),
                frames: Vec::new(),
                inks: Vec::new(),
                size: egui::vec2(900.0, 3000.0),
                _dir: dir,
            };
            window.reopen();
            window
        }

        /// Open Settings again on what the file now holds.
        fn reopen(&mut self) {
            let loaded = self.load();
            self.modal.open(&loaded, Vec::new());
            self.modal.set_active_tab(SettingsTab::Presets);
            self.settle();
        }

        fn load(&self) -> Config {
            config::load_config(Some(&self.path)).expect("the config loads")
        }

        fn file(&self) -> Vec<u8> {
            std::fs::read(&self.path).expect("read the config")
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                ..Default::default()
            };
            let modal = &mut self.modal;
            let mut output = self.ctx.run_ui(input, |ui| {
                let _ = modal.show_standalone(ui.ctx());
            });
            let mut texts = Vec::new();
            self.clips.clear();
            self.frames.clear();
            self.inks.clear();
            for clipped in &output.shapes {
                collect_text(&clipped.shape, &mut texts);
                self.clips.resize(texts.len(), clipped.clip_rect);
                collect_frames(&clipped.shape, clipped.clip_rect, &mut self.frames);
                collect_inks(&clipped.shape, &mut self.inks);
            }
            (self.painted, self.places) = texts.into_iter().unzip();
            if let Some(tree) = output.platform_output.accesskit_update.take() {
                self.tree = Some(tree);
            }
            output.drop_without_applying_deltas();
        }

        /// Let a popup or a change of focus finish.
        fn settle(&mut self) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
        }

        /// Let the longest scroll animation end: half a second of egui's clock.
        fn finish_scrolling(&mut self) {
            for _ in 0..30 {
                self.frame(Vec::new());
            }
        }

        fn key_with(&mut self, key: Key, modifiers: Modifiers) {
            let event = |pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event(true), event(false)]);
            self.settle();
        }

        fn key(&mut self, key: Key) {
            self.key_with(key, Modifiers::NONE);
        }

        fn node(&self, id: NodeId) -> Option<&Node> {
            let tree = self.tree.as_ref()?;
            tree.nodes
                .iter()
                .find_map(|(node_id, node)| (*node_id == id).then_some(node))
        }

        /// What the focused widget is called.
        fn focused_name(&self) -> String {
            let Some(node) = self.tree.as_ref().and_then(|tree| self.node(tree.focus)) else {
                return String::new();
            };
            if let Some(label) = node.label() {
                return label.to_owned();
            }
            node.labelled_by()
                .iter()
                .filter_map(|id| self.node(*id))
                .find_map(|label| label.label().or_else(|| label.value()))
                .unwrap_or_default()
                .to_owned()
        }

        /// Press Tab until the `nth` widget called `name`, counting from the
        /// widget that has the focus, has it.
        fn tab_to_nth(&mut self, name: &str, nth: usize) {
            let mut seen = 0;
            let mut visited = Vec::new();
            for _ in 0..400 {
                self.key(Key::Tab);
                let focused = self.focused_name();
                if focused == name {
                    if seen == nth {
                        return;
                    }
                    seen += 1;
                }
                visited.push(focused);
            }
            panic!("Tab never reached {name:?}; it visited {visited:?}");
        }

        fn tab_to(&mut self, name: &str) {
            self.tab_to_nth(name, 0);
        }

        fn press(&mut self, name: &str) {
            self.tab_to(name);
            self.key(Key::Enter);
        }

        fn type_text(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.to_owned())]);
            self.settle();
        }

        /// Replace what the focused box holds.
        fn retype(&mut self, text: &str) {
            let command = Modifiers {
                ctrl: true,
                command: true,
                ..Modifiers::NONE
            };
            self.key_with(Key::A, command);
            if text.is_empty() {
                self.key(Key::Backspace);
            } else {
                self.type_text(text);
            }
        }

        fn set(&mut self, name: &str, text: &str) {
            self.tab_to(name);
            self.retype(text);
        }

        /// Open the combo box called `name` and pick `choice`.
        fn choose(&mut self, name: &str, choice: &str) {
            self.tab_to(name);
            let closed = self.painted.len();
            self.key(Key::Space);
            assert!(self.painted.len() > closed, "Space opens the list");
            self.tab_to(choice);
            self.key(Key::Enter);
            assert_eq!(self.focused_name(), name, "the focus returns to the box");
            assert_eq!(self.painted.len(), closed, "Enter closes the list");
        }

        /// Every `text` painted is one line high and inside the window.
        fn assert_one_line(&self, text: &str) {
            let places: Vec<egui::Rect> = self
                .painted
                .iter()
                .zip(&self.places)
                .filter_map(|(painted, place)| (painted == text).then_some(*place))
                .collect();
            assert!(!places.is_empty(), "{text:?} is not painted");
            for place in places {
                // Two lines of this text are taller than this.
                assert!(place.height() < 18.0, "{place:?}");
                assert!(place.right() <= self.size.x, "{place:?}");
            }
        }

        /// What the focused widget holds.
        fn focused_value(&self) -> String {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            self.node(tree.focus)
                .and_then(|node| node.value())
                .unwrap_or_default()
                .to_owned()
        }

        fn shows(&self, text: &str) -> bool {
            self.painted.iter().any(|painted| painted.contains(text))
        }

        /// Whether a text holding `text` is drawn and no part of it is cut off.
        fn shows_in_full(&self, text: &str) -> bool {
            self.painted
                .iter()
                .zip(self.places.iter().zip(&self.clips))
                .any(|(painted, (place, clip))| {
                    painted.contains(text) && clip.contains_rect(*place)
                })
        }

        fn presets(&self) -> PresetsConfig {
            self.load().presets
        }

        fn names(&self) -> Vec<String> {
            self.presets().by_name.into_keys().collect()
        }

        fn apply(&mut self) {
            self.press("Apply");
        }

        /// Click the first painted `text` with the pointer.
        fn click(&mut self, text: &str) {
            let index = self.painted.iter().position(|painted| painted == text);
            let pos = self.places[index.expect("the text is painted")].center();
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            // A frame with the button held, as a real click has.
            self.frame(Vec::new());
            self.frame(vec![button(false)]);
            self.settle();
        }

        /// The rows of the preset list among `names`, top to bottom: what is
        /// painted above the list's buttons.
        fn rows(&self, names: &[&str]) -> Vec<String> {
            self.painted
                .iter()
                .take_while(|text| *text != "Add")
                .filter(|text| names.contains(&text.as_str()))
                .cloned()
                .collect()
        }

        /// Put the focus on the list's Tab stop: the one before the Add button.
        fn enter_list(&mut self) {
            self.tab_to("Add");
            self.key_with(Key::Tab, Modifiers::SHIFT);
        }

        /// The names the down arrow passes from the top of the list.
        fn rows_by_keys(&mut self, count: usize) -> Vec<String> {
            self.enter_list();
            self.key(Key::Home);
            (0..count)
                .map(|_| {
                    let name = self.focused_name();
                    self.key(Key::ArrowDown);
                    name
                })
                .collect()
        }

        /// Select the preset `name` by the arrow keys.
        fn pick(&mut self, name: &str) {
            self.enter_list();
            self.key(Key::Home);
            for _ in 0..100 {
                if self.focused_name() == name {
                    return;
                }
                self.key(Key::ArrowDown);
            }
            panic!("the arrows never reached {name:?}");
        }

        /// The rows `AccessKit` calls selected, of the presets `names`.
        fn selected(&self, names: &[&str]) -> Vec<String> {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            tree.nodes
                .iter()
                .filter(|(_, node)| node.toggled() == Some(egui::accesskit::Toggled::True))
                .filter_map(|(_, node)| node.label())
                .filter(|label| names.contains(label))
                .map(str::to_owned)
                .collect()
        }

        /// What the name box of the preset being edited holds.
        fn edited(&self) -> String {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            tree.nodes
                .iter()
                .find(|(_, node)| {
                    node.labelled_by()
                        .iter()
                        .filter_map(|id| self.node(*id))
                        .any(|label| label.value().or_else(|| label.label()) == Some("Name:"))
                })
                .and_then(|(_, node)| node.value())
                .unwrap_or_default()
                .to_owned()
        }

        /// What the row called `name` is painted on, and what of that could be
        /// seen: the last rectangle under its text.
        fn row_frame(&self, name: &str) -> &(egui::epaint::RectShape, egui::Rect) {
            let at = self.painted.iter().position(|painted| painted == name);
            let text = self.places[at.expect("the row is painted")].center();
            self.frames
                .iter()
                .rfind(|(frame, _)| frame.rect.contains(text))
                .expect("a row is painted on a frame")
        }

        /// Ask for the focus on the widget called `name` as assistive
        /// technology does.
        fn request_focus(&mut self, name: &str) {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            let widget = tree
                .nodes
                .iter()
                .find_map(|(id, node)| (node.label() == Some(name)).then_some(*id));
            let request = egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Focus,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: widget.expect("the widget is there"),
                data: None,
            };
            self.frame(vec![Event::AccessKitActionRequest(request)]);
            self.settle();
        }

        /// Whether the text `text` is painted whole and inside what its panel
        /// shows.
        fn in_view(&self, text: &str) -> bool {
            let at = self.painted.iter().position(|painted| painted == text);
            at.is_some_and(|at| self.clips[at].expand(0.5).contains_rect(self.places[at]))
        }
    }

    fn env(pairs: &[(&str, &str)]) -> PresetEnv {
        PresetEnv::new(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    const WORK: &str = concat!(
        "[presets.work]\n",
        "dark_theme = \"dracula\"\n",
        "light_theme = \"catppuccin-latte\"\n",
        "bell = \"none\"\n",
        "ligatures = false\n",
        "shell = \"/bin/zsh\"\n",
        "command = \"ssh build-host\"\n",
        "env = { TOKEN = \"SECRET-ENV\" }\n",
    );

    /// A combination as the tab writes it, from the config's spelling.
    fn keys(combo: &str) -> String {
        let combo: KeyCombo = combo.parse().expect("a combination");
        combo.display_platform()
    }

    /// The lines that name the two ways to use a preset, as drawn.
    fn ways(window: &Window) -> Vec<&str> {
        window
            .painted
            .iter()
            .filter(|text| text.starts_with('•'))
            .map(|text| text.split(':').next().unwrap_or_default())
            .collect()
    }

    #[test]
    fn how_to_use_a_preset_is_always_shown_with_the_default_shortcuts() {
        let expected = [
            format!(
                "• Tab menu, New Tab with Preset ({})",
                keys("Ctrl+Shift+Alt+T")
            ),
            format!("• Pane menu, Switch Preset ({})", keys("Ctrl+Shift+Alt+P")),
        ];
        for managed in ["", "managed_by = \"Home Manager\"\n"] {
            for presets in ["", TWO] {
                let window = Window::open(&format!("{managed}{presets}"));
                let what = format!("{managed:?} {presets:?}: {:?}", window.painted);
                assert!(window.shows(PURPOSE), "{what}");
                assert_eq!(ways(&window), expected, "{what}");
                assert_eq!(window.shows("click Apply"), managed.is_empty(), "{what}");
                assert!(window.shows("in a terminal window"), "{what}");
                assert_eq!(
                    window.shows("does not put a preset on any pane"),
                    managed.is_empty(),
                    "{what}"
                );
            }
        }
    }

    /// Settings opens at this size the first time.
    #[test]
    fn how_to_use_a_preset_is_in_view_right_after_adding_one() {
        for count in [0, 1, 30] {
            let presets = (0..count)
                .map(|number| format!("[presets.entry{number:02}]\n"))
                .collect::<Vec<_>>()
                .concat();
            let mut window = Window::open(&presets);
            window.size = egui::vec2(600.0, 500.0);
            window.settle();

            window.press("Add");
            // Scrolling to the name box is animated.
            for _ in 0..60 {
                window.frame(Vec::new());
            }

            assert_eq!(window.focused_name(), "Name:");
            for expected in ["Name:", "To use a preset", "• Tab menu", "• Pane menu"] {
                assert!(
                    window.shows_in_full(expected),
                    "{count}: {expected}: {:?}",
                    window.painted
                );
            }
        }
    }

    #[test]
    fn a_managed_config_without_presets_scrolls_by_keys_too() {
        let mut window = Window::open("managed_by = \"Home Manager\"\n");
        window.size = egui::vec2(400.0, 260.0);
        window.settle();
        assert!(
            !window.shows_in_full("• Pane menu"),
            "the window is too short"
        );

        for _ in 0..10 {
            window.key(Key::PageDown);
        }

        assert!(window.shows_in_full("• Pane menu"), "{:?}", window.painted);
    }

    #[test]
    fn the_shortcuts_shown_are_the_ones_the_window_would_apply() {
        let mut window = Window::open(
            "[keybindings]\nnew_tab_with_preset = \"none\"\n\
             switch_preset = [\"Ctrl+Shift+F9\", \"Ctrl+Shift+F8\"]\n",
        );
        assert_eq!(
            ways(&window),
            [
                "• Tab menu, New Tab with Preset".to_owned(),
                format!(
                    "• Pane menu, Switch Preset ({}, {})",
                    keys("Ctrl+Shift+F8"),
                    keys("Ctrl+Shift+F9")
                ),
            ]
        );

        window.press("Reset to Defaults");
        assert_eq!(
            ways(&window),
            [
                format!(
                    "• Tab menu, New Tab with Preset ({})",
                    keys("Ctrl+Shift+Alt+T")
                ),
                format!("• Pane menu, Switch Preset ({})", keys("Ctrl+Shift+Alt+P")),
            ],
            "drafted and not yet applied"
        );
    }

    const TWO: &str = "[presets.home]\n[presets.work]\nshell = \"/bin/sh\"\n";

    #[test]
    fn a_preset_is_added_named_given_a_theme_and_applied_by_keys_alone() {
        let mut window = Window::open("");
        window.modal.set_active_tab(SettingsTab::Font);
        window.settle();

        window.press("Presets");
        window.press("Add");
        assert_eq!(window.focused_name(), "Name:");
        window.type_text("build");
        window.choose("Dark theme:", "Dracula");
        window.apply();

        assert_eq!(window.names(), ["build"]);
        let preset = window.presets().by_name.remove("build").expect("build");
        assert_eq!(preset.dark_theme.as_deref(), Some("dracula"));
        assert_eq!(preset.light_theme, None);
    }

    const ABC: &str = "[presets.a]\nshell = \"/bin/a\"\n[presets.b]\n[presets.c]\n";
    const NAMES: &[&str] = &["a", "b", "c", "z", "ze", "zed"];

    /// Put the focus in the name box of "a" and type "zed" over it, checking
    /// that the row stays first.
    fn rename_a_to_zed(window: &mut Window) {
        window.tab_to("Name:");
        window.retype("z");
        for (typed, name) in [("", "z"), ("e", "ze"), ("d", "zed")] {
            if !typed.is_empty() {
                window.type_text(typed);
            }
            assert_eq!(window.focused_name(), "Name:");
            assert_eq!(window.rows(NAMES), [name, "b", "c"]);
        }
    }

    #[test]
    fn a_row_holds_its_place_until_its_name_is_finished() {
        for leave in [Key::Tab, Key::Enter] {
            let mut window = Window::open(ABC);
            rename_a_to_zed(&mut window);

            window.key(leave);

            assert_eq!(window.rows(NAMES), ["b", "c", "zed"], "{leave:?}");
            assert_eq!(window.rows_by_keys(3), ["b", "c", "zed"], "{leave:?}");
        }
    }

    #[test]
    fn clicking_another_preset_settles_the_order_and_selects_the_one_clicked() {
        let mut window = Window::open(ABC);
        rename_a_to_zed(&mut window);

        window.click("b");

        assert_eq!(window.rows(NAMES), ["b", "c", "zed"]);
        window.set("Shell:", "/bin/clicked");
        window.apply();
        let saved = window.presets();
        assert_eq!(
            saved.get("b").and_then(|p| p.shell.as_deref()),
            Some("/bin/clicked")
        );
    }

    #[test]
    fn apply_while_the_name_box_has_the_focus_settles_the_order() {
        let mut window = Window::open(ABC);
        rename_a_to_zed(&mut window);

        window.click("Apply");

        assert_eq!(window.rows(NAMES), ["b", "c", "zed"]);
        assert_eq!(window.names(), ["b", "c", "zed"]);
    }

    #[test]
    fn a_new_row_starts_last_and_stays_while_it_is_named() {
        let names = &["preset", "a", "b", "c"];
        let mut window = Window::open("[presets.b]\n[presets.c]\n");

        window.press("Add");
        assert_eq!(window.rows(names), ["b", "c", "preset"]);
        window.type_text("a");
        assert_eq!(window.rows(names), ["b", "c", "a"]);

        window.key(Key::Tab);
        assert_eq!(window.rows(names), ["a", "b", "c"]);
    }

    const LIST: &[&str] = &["a", "b", "c"];

    #[test]
    fn the_list_is_one_tab_stop_in_both_directions() {
        let mut window = Window::open(ABC);
        window.pick("b");

        window.key(Key::Tab);
        assert_eq!(window.focused_name(), "Add", "one Tab leaves it");
        window.key_with(Key::Tab, Modifiers::SHIFT);
        assert_eq!(window.focused_name(), "b", "it is entered at its choice");
        window.key_with(Key::Tab, Modifiers::SHIFT);
        let before = window.focused_name();
        assert!(!LIST.contains(&before.as_str()), "{before:?} is a row");
        window.key(Key::Tab);
        assert_eq!(window.focused_name(), "b");
    }

    /// In the very frame of the key: one row is selected, the focused one, and
    /// the editor below is that preset's.
    #[test]
    fn an_arrow_selects_the_preset_it_moves_to_and_stops_at_the_ends() {
        let mut window = Window::open(ABC);
        window.enter_list();
        for (key, expected) in [
            (Key::ArrowUp, "a"),
            (Key::ArrowDown, "b"),
            (Key::ArrowDown, "c"),
            (Key::ArrowDown, "c"),
            (Key::ArrowUp, "b"),
            (Key::End, "c"),
            (Key::Home, "a"),
        ] {
            window.frame(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            assert_eq!(window.selected(LIST), [expected], "{key:?}");
            assert_eq!(window.focused_name(), expected, "{key:?}");
            assert_eq!(window.edited(), expected, "{key:?}");
        }
        assert!(!window.modal.has_unsaved_changes(), "nothing was changed");
    }

    #[test]
    fn a_row_assistive_technology_focuses_is_selected() {
        let mut window = Window::open(ABC);
        window.request_focus("c");

        assert_eq!(window.focused_name(), "c");
        assert_eq!(window.selected(LIST), ["c"]);
        assert_eq!(window.edited(), "c");
    }

    #[test]
    fn behind_the_close_prompt_neither_keys_nor_clicks_change_the_selection() {
        let mut window = Window::open(ABC);
        window.set("Shell:", "/bin/changed");
        window.enter_list();
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        assert!(window.shows("Discard"), "the prompt is up");

        for key in [Key::ArrowDown, Key::End, Key::Enter, Key::Space] {
            window.key(key);
            assert_eq!(window.selected(LIST), ["a"], "{key:?}");
            assert_eq!(window.focused_name(), "a", "{key:?}");
        }
        window.click("c");
        window.request_focus("b");
        assert_eq!(window.selected(LIST), ["a"]);
        assert_eq!(window.focused_name(), "a");
        assert_eq!(window.edited(), "a");
    }

    /// What the prompt's Save writes is what was there when it began to ask,
    /// whatever was pressed behind it.
    #[test]
    fn nothing_pressed_behind_the_close_prompt_is_in_what_its_save_writes() {
        #[derive(Debug, Clone, Copy)]
        enum By {
            Pointer,
            Key,
        }
        let before = "[presets.a]\n[presets.b]\nshell = \"/bin/b\"\n\
                      [presets.b.env]\nEDITOR = \"vi\"\n[presets.c]\n";
        for button in ["Add", "Duplicate", "Delete", "Remove", "Add variable"] {
            for by in [By::Pointer, By::Key] {
                let case = format!("{button} by {by:?}");
                let mut window = Window::open(before);
                window.size = egui::vec2(1400.0, 1400.0);
                window.pick("b");
                window.set("Shell:", "/bin/changed");
                window.tab_to(button);
                assert!(!window.modal.request_close(), "closing asks");
                window.settle();
                assert!(window.shows("Discard"), "{case}: the prompt is up");

                let shown = window.painted.clone();
                match by {
                    By::Pointer => window.click(button),
                    By::Key => window.key(Key::Enter),
                }
                // A new row with no name yet is on the screen only.
                assert_eq!(window.painted, shown, "{case}: nothing changes");
                window.press("Save");

                assert!(!window.modal.is_open, "{case}: it was saved");
                assert_eq!(window.names(), ["a", "b", "c"], "{case}");
                let presets = window.presets();
                let preset = presets.get("b").expect("the preset is still there");
                assert_eq!(preset.shell.as_deref(), Some("/bin/changed"), "{case}");
                assert_eq!(preset.env, env(&[("EDITOR", "vi")]), "{case}");
            }
        }
    }

    /// The entry in use is the only one marked in an open list.
    #[test]
    fn an_open_list_marks_the_entry_the_preset_has() {
        for (set, marked) in [("", GLOBAL_CHOICE), ("bell = \"both\"\n", "Both")] {
            let mut window = Window::open(&format!("[presets.a]\n{set}"));
            window.press("Bell:");
            let tree = window.tree.as_ref().expect("an accessibility tree");
            let marks: Vec<&str> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.toggled() == Some(egui::accesskit::Toggled::True))
                .filter_map(|(_, node)| node.label())
                .filter(|label| *label != "a" && *label != "Presets")
                .collect();
            assert_eq!(marks, [marked], "{set:?}");
        }
    }

    /// Undo in one preset's box does not bring back what another's held.
    #[test]
    fn each_preset_has_shell_and_command_boxes_of_its_own() {
        for name in ["Shell:", "Command:"] {
            let mut window = Window::open("[presets.a]\n[presets.b]\n");
            window.pick("a");
            window.set(name, "only-in-a");
            // egui keeps a text to go back to once it has stood for a second.
            for _ in 0..90 {
                window.frame(Vec::new());
            }
            window.pick("b");
            window.tab_to(name);
            assert_eq!(window.focused_value(), "", "{name}: setup");

            window.key_with(Key::Z, Modifiers::COMMAND);
            window.settle();

            assert_eq!(window.focused_value(), "", "{name}");
        }
    }

    /// Cancelling the prompt gives the buttons back.
    #[test]
    fn the_buttons_act_again_once_the_close_prompt_is_gone() {
        let mut window = Window::open(ABC);
        window.set("Shell:", "/bin/changed");
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        window.press("Cancel");

        window.press("Delete");
        window.apply();
        assert_eq!(window.names(), ["b", "c"]);
    }

    #[test]
    fn a_preset_reached_by_keys_is_scrolled_into_view() {
        let names = (0..60).map(|n| format!("p{n:02}"));
        let toml = names.fold(String::new(), |toml, name| {
            toml + "[presets." + &name + "]\n"
        });
        let mut window = Window::open(&toml);
        window.size = egui::vec2(600.0, 500.0);
        window.settle();
        assert!(!window.in_view("p59"), "setup: the list is longer");
        window.enter_list();

        window.key(Key::End);
        window.finish_scrolling();
        assert_eq!(window.focused_name(), "p59");
        assert!(window.in_view("p59"));

        window.key(Key::Home);
        window.finish_scrolling();
        assert!(window.in_view("p00"));
    }

    #[test]
    fn a_name_too_long_for_its_row_is_cut_short_and_widens_nothing() {
        let long = "long ".repeat(60);
        let toml = format!("[presets.a]\n[presets.\"{long}\"]\n[presets.z]\n");
        let mut window = Window::open(&toml);
        window.size = egui::vec2(600.0, 1000.0);
        window.settle();

        let height = |name| window.row_frame(name).0.rect.height();
        assert!((height(&long) - height("a")).abs() < 0.5, "one line");
        for text in [long.as_str(), "a", "z", "Add", "Duplicate", "Delete"] {
            assert!(window.in_view(text), "{text:?}");
        }
    }

    /// Give `window` the look the app gives Settings with `profile`.
    fn dress(window: &Window, profile: StyleProfile) {
        let gui_theme = profile.defaults();
        let theme = &freminal_common::themes::CATPPUCCIN_MOCHA;
        window.ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, theme, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
    }

    /// The frame an item of `profile` has in `look`.
    fn item_frame(window: &Window, profile: StyleProfile, look: SurfaceLook) -> egui::Frame {
        let ctx = egui::Context::default();
        ctx.set_global_style(window.ctx.global_style());
        let mut frame = egui::Frame::NONE;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            frame = ChromeShape::of(profile).item_frame(ui, look);
        })
        .drop_without_applying_deltas();
        frame
    }

    /// The selected row, and no other, is painted as a selected item of
    /// `profile`. Every row's frame is whole and reaches the edge of what is
    /// shown, no row is on another, and the names are in the style's size and
    /// not in the colour of what they are on.
    ///
    /// This does not say that the colours are easy to tell apart or to read:
    /// that depends on the theme, and is for a person to see.
    fn assert_rows_look_like(window: &Window, profile: StyleProfile, selected: &str) {
        let style = window.ctx.global_style();
        let size = style.text_styles[&TextStyle::Button].size;
        let mut above = f32::NEG_INFINITY;
        for name in LIST {
            let (frame, clip) = window.row_frame(name);
            let what = format!("{profile:?}, {name}: {frame:?} in {clip:?}");
            let look = if *name == selected {
                SurfaceLook::Selected
            } else {
                SurfaceLook::Idle
            };
            let expected = item_frame(window, profile, look);
            assert_eq!(frame.fill, expected.fill, "{what}");
            assert_eq!(frame.stroke, expected.stroke, "{what}");
            assert_eq!(frame.corner_radius, expected.corner_radius, "{what}");

            assert!(clip.expand(0.5).contains_rect(frame.rect), "{what}");
            assert!((frame.rect.right() - clip.right()).abs() < 1.0, "{what}");
            assert!(frame.rect.top() >= above, "on the row above: {what}");
            above = frame.rect.bottom();

            let at = window.painted.iter().position(|painted| painted == name);
            let (ink, drawn_size) = window.inks[at.expect("the row is painted")];
            assert!((drawn_size - size).abs() < 0.1, "{drawn_size}: {what}");
            let paper = if frame.fill == egui::Color32::TRANSPARENT {
                style.visuals.panel_fill
            } else {
                frame.fill
            };
            assert_ne!(ink, paper, "{what}");
            assert_eq!(ink.a(), 255, "{what}");
        }
    }

    #[test]
    fn the_rows_are_painted_as_the_profile_has_them() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut window = Window::open(ABC);
            window.modal.set_active_tab(SettingsTab::Ui);
            window.settle();
            if profile == StyleProfile::Retro {
                // Drafted, not applied: the window shows the draft.
                window.click("Modern");
                window.click("Retro");
                // Or it rests on a row, which then looks hovered.
                window.frame(vec![Event::PointerGone]);
            }
            window.modal.set_active_tab(SettingsTab::Presets);
            dress(&window, profile);
            for width in [600.0, 900.0] {
                window.size = egui::vec2(width, 1000.0);
                window.pick("b");
                // Away from the list, so that no row has the focus's look.
                window.key(Key::Tab);
                assert_rows_look_like(&window, profile, "b");
            }
        }
    }

    /// Tab arriving at the list changes what is painted on the selected row.
    #[test]
    fn the_focus_can_be_seen_in_the_list() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut window = Window::open(ABC);
            dress(&window, profile);
            window.pick("b");
            let (focused, _) = window.row_frame("b").clone();
            window.key(Key::Tab);
            assert_eq!(window.focused_name(), "Add");
            let (rest, _) = window.row_frame("b").clone();
            assert_ne!(focused, rest, "{profile:?}");
        }
    }

    /// What selects a preset without the list takes a focus in the list along,
    /// so that the next arrow starts from the row that is highlighted.
    #[test]
    fn a_reload_takes_a_focus_in_the_list_to_the_selected_row() {
        let mut window = Window::open(ABC);
        window.pick("b");
        let reloaded = Config::from_toml_str(ABC).expect("the config loads");

        window.modal.sync_from_config(&reloaded);
        window.settle();

        assert_eq!(window.selected(LIST), ["a"]);
        assert_eq!(window.focused_name(), "a");
        window.key(Key::ArrowDown);
        assert_eq!(window.selected(LIST), ["b"]);
        assert_eq!(window.focused_name(), "b");
    }

    /// The refusal of `preset`'s name, as the status line words it.
    fn taken(preset: &str) -> String {
        refusal((preset.to_owned(), NameProblem::Taken.message().to_owned()))
    }

    fn has_status(window: &Window) -> bool {
        window.painted.iter().any(|t| t.starts_with("Not saved"))
    }

    #[test]
    fn the_refusal_leaves_the_status_line_once_it_is_fixed() {
        let mut window = Window::open(TWO);
        window.pick("work");
        window.set("Name:", "home");
        window.apply();
        assert!(window.shows(&taken("work")));

        window.set("Name:", "office");

        assert!(!has_status(&window), "{:?}", window.painted);
    }

    #[test]
    fn the_status_line_moves_on_to_what_still_blocks_saving() {
        let mut window = Window::open("[presets.a]\n[presets.b]\n[presets.c]\n");
        window.set("Name:", "c");
        window.pick("b");
        window.set("Name:", "c");
        window.apply();
        assert!(window.shows(&taken("a")));

        window.set("Name:", "first");

        assert!(window.shows(&taken("b")), "{:?}", window.painted);
    }

    #[test]
    fn another_status_message_is_left_alone() {
        let mut window = Window::open(TWO);
        window.apply();
        window.pick("work");
        window.set("Name:", "home");
        window.set("Name:", "office");
        assert!(window.shows("Settings applied."));

        window.set("Name:", "home");
        window.apply();
        window.modal.set_preview_status_message("Shader failed");
        window.set("Name:", "office2");

        assert!(window.shows("Shader failed"), "{:?}", window.painted);
    }

    #[test]
    fn a_reload_takes_the_refusal_with_it() {
        let mut window = Window::open(TWO);
        window.pick("work");
        window.set("Name:", "home");
        window.apply();
        assert!(has_status(&window));

        let reloaded = window.load();
        window.modal.sync_from_config(&reloaded);
        window.settle();

        assert!(!has_status(&window), "{:?}", window.painted);
    }

    fn list_is_open(window: &Window) -> bool {
        egui::Popup::is_any_open(&window.ctx)
    }

    #[test]
    fn escape_closes_a_list_and_nothing_else() {
        for name in ["Dark theme:", "Light theme:", "Bell:", "Ligatures:"] {
            // From the box itself, and from an entry in the list.
            for tabs in [0, 3] {
                let mut window = Window::open(WORK);
                window.tab_to(name);
                window.key(Key::Space);
                for _ in 0..tabs {
                    window.key(Key::Tab);
                }
                assert!(list_is_open(&window));

                window.key(Key::Escape);

                assert!(!list_is_open(&window), "{name} {tabs}");
                assert_eq!(window.focused_name(), name, "{tabs}");
                assert!(window.modal.is_open);
                assert!(!window.modal.has_unsaved_changes(), "the choice is kept");
                assert!(!window.shows("Save before closing?"));
            }
        }
    }

    #[test]
    fn tabbing_out_of_a_list_closes_it() {
        // Past the last entry, then back out through the box.
        for (name, next, previous) in [
            ("Dark theme:", "Light theme:", "Name:"),
            ("Bell:", "Ligatures:", "Light theme:"),
            ("Ligatures:", "Shell:", "Bell:"),
        ] {
            let mut window = Window::open(WORK);
            window.tab_to(name);
            window.key(Key::Space);
            for _ in 0..100 {
                window.key(Key::Tab);
                if window.focused_name() == next {
                    break;
                }
                assert!(list_is_open(&window), "open while the focus is in it");
            }
            assert_eq!(window.focused_name(), next);
            assert!(!list_is_open(&window), "{name}: Tab");

            for entries in [0, 1] {
                let mut window = Window::open(WORK);
                window.tab_to(name);
                window.key(Key::Space);
                for _ in 0..entries {
                    window.key(Key::Tab);
                }
                for _ in 0..=entries {
                    window.key_with(Key::Tab, Modifiers::SHIFT);
                }
                assert_eq!(window.focused_name(), previous, "{name} {entries}");
                assert!(!list_is_open(&window), "{name}: Shift+Tab {entries}");
            }
        }
    }

    #[test]
    fn tab_closes_a_list_opened_with_the_pointer() {
        let mut window = Window::open(WORK);
        window.click("Dracula");
        assert!(list_is_open(&window));

        window.key(Key::Tab);

        assert!(!list_is_open(&window));
    }

    /// Up and Down go round the entries, and Left goes back to the box.
    #[test]
    fn arrows_move_through_an_open_list() {
        let mut window = Window::open(WORK);
        window.tab_to("Bell:");
        window.key(Key::Space);

        for (key, focused) in [
            (Key::ArrowDown, GLOBAL_CHOICE),
            (Key::ArrowDown, "Visual"),
            (Key::ArrowUp, GLOBAL_CHOICE),
            (Key::ArrowUp, "None"),
            (Key::ArrowDown, GLOBAL_CHOICE),
            (Key::ArrowLeft, "Bell:"),
        ] {
            window.key(key);
            assert_eq!(window.focused_name(), focused, "{key:?}");
        }
    }

    #[test]
    fn a_long_managed_list_scrolls_by_keys() {
        let presets = (0..12)
            .map(|number| format!("[presets.entry{number:02}]\n"))
            .collect::<Vec<_>>()
            .concat();
        let toml = format!("managed_by = \"Home Manager\"\n{presets}");
        let mut window = Window::open(&toml);
        window.size = egui::vec2(900.0, 500.0);
        window.settle();
        let before = window.file();
        assert!(window.shows(SCROLL_HINT));
        assert!(window.shows("entry00"));
        assert!(!window.shows("entry11"), "the window is too short");

        for _ in 0..30 {
            window.key(Key::PageDown);
        }
        assert!(window.shows("entry11"), "{:?}", window.painted);
        assert!(!window.shows("entry00"));

        for _ in 0..30 {
            window.key(Key::PageUp);
        }
        assert!(window.shows("entry00"));
        assert_eq!(window.file(), before);
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn every_key_edited_is_saved() {
        let mut window = Window::open(WORK);

        window.set("Name:", "ops");
        window.choose("Dark theme:", "Nord");
        window.choose("Light theme:", GLOBAL_CHOICE);
        window.choose("Bell:", "Both");
        window.choose("Ligatures:", "On");
        window.set("Shell:", "/bin/fish");
        window.set("Command:", "htop");
        window.set("Variable", "KEY");
        window.set("Value", "v1");
        window.press("Add variable");
        assert_eq!(window.focused_name(), "Variable");
        window.type_text("SECOND");
        window.tab_to("Value");
        window.type_text("v2");
        window.apply();

        assert_eq!(window.names(), ["ops"]);
        let saved = window.presets().by_name.remove("ops").expect("ops");
        assert_eq!(saved.dark_theme.as_deref(), Some("nord"));
        assert_eq!(saved.light_theme, None);
        assert_eq!(saved.bell, Some(BellMode::Both));
        assert_eq!(saved.ligatures, Some(true));
        assert_eq!(saved.shell.as_deref(), Some("/bin/fish"));
        assert_eq!(saved.command.as_deref(), Some("htop"));
        assert_eq!(saved.env, env(&[("KEY", "v1"), ("SECOND", "v2")]));
    }

    #[test]
    fn emptied_boxes_and_removed_rows_leave_the_keys_out() {
        let mut window = Window::open(WORK);

        window.set("Shell:", "");
        window.set("Command:", "");
        window.press("Remove");
        window.choose("Bell:", GLOBAL_CHOICE);
        window.choose("Ligatures:", GLOBAL_CHOICE);
        window.apply();

        let saved = window.presets().by_name.remove("work").expect("work");
        assert_eq!(saved.shell, None);
        assert_eq!(saved.command, None);
        assert_eq!(saved.bell, None);
        assert_eq!(saved.ligatures, None);
        assert!(saved.env.is_empty());
    }

    #[test]
    fn unset_ligatures_can_be_turned_on_or_off() {
        for (choice, expected) in [("On", true), ("Off", false)] {
            let mut window = Window::open("[presets.work]\n");
            assert_eq!(window.presets().get("work").expect("work").ligatures, None);

            window.choose("Ligatures:", choice);
            window.apply();

            let work = window.presets().by_name.remove("work").expect("work");
            assert_eq!(work.ligatures, Some(expected), "{choice}");
        }
    }

    #[test]
    fn add_picks_a_free_name() {
        let mut window = Window::open("[presets.preset]\n");

        window.press("Add");
        window.press("Add");
        window.apply();

        assert_eq!(window.names(), ["preset", "preset 2", "preset 3"]);
    }

    #[test]
    fn a_duplicate_carries_every_key() {
        let mut window = Window::open(WORK);

        window.press("Duplicate");
        window.pick("work");
        window.press("Duplicate");
        window.apply();

        let saved = window.presets();
        assert_eq!(
            window.names(),
            ["work", "work copy", "work copy 2"],
            "each copy gets a free name"
        );
        assert_eq!(saved.get("work copy"), saved.get("work"));
        assert_eq!(saved.get("work copy 2"), saved.get("work"));
    }

    #[test]
    fn delete_removes_the_preset_and_selects_its_neighbour() {
        let mut window = Window::open("[presets.a]\n[presets.b]\n[presets.c]\n");

        window.pick("b");
        window.press("Delete");
        // "c" followed "b", so it is the one edited next.
        window.set("Shell:", "/bin/after");
        // With nothing after the last preset, the one before is taken.
        window.press("Delete");
        window.set("Shell:", "/bin/before");
        window.apply();

        assert_eq!(window.names(), ["a"]);
        assert_eq!(
            window.presets().get("a").and_then(|p| p.shell.as_deref()),
            Some("/bin/before")
        );
    }

    #[test]
    fn the_last_preset_can_be_deleted() {
        let mut window = Window::open(TWO);

        window.press("Delete");
        window.press("Delete");
        assert!(!window.shows("Delete"), "there is nothing left to delete");
        window.apply();

        assert!(window.presets().is_empty());
    }

    /// Apply, OK and the close prompt's Save must each leave the file alone
    /// and come back to the preset that needs fixing.
    fn assert_nothing_saves(window: &mut Window, preset: &str, problem: &str) {
        let before = window.file();
        let status = format!("Not saved. Preset \"{preset}\": {problem}");
        for button in ["Apply", "OK", "Save"] {
            window.modal.set_active_tab(SettingsTab::Font);
            window.settle();
            if button == "Save" {
                assert!(!window.modal.request_close(), "closing asks");
                window.settle();
            }
            window.press(button);

            assert!(window.modal.is_open, "{button} must not close Settings");
            assert_eq!(window.file(), before, "{button} must not save");
            assert!(window.shows(&status), "{button}: {:?}", window.painted);
            assert!(window.shows(PRESET_NOTE), "{button} shows the Presets tab");
        }
    }

    const PRESET_NOTE: &str = "Environment values are stored as plain text";

    #[test]
    fn a_name_another_preset_has_is_refused_until_it_is_fixed() {
        let mut window = Window::open(TWO);
        window.pick("work");
        window.set("Name:", "home");
        assert!(window.shows("It is still called \"work\"."));
        // Another preset is selected when the save is tried.
        window.pick("home");

        assert_nothing_saves(&mut window, "work", NameProblem::Taken.message());

        window.set("Name:", "office");
        window.apply();
        assert_eq!(window.names(), ["home", "office"]);
        assert_eq!(
            window
                .presets()
                .get("office")
                .and_then(|p| p.shell.as_deref()),
            Some("/bin/sh")
        );
    }

    #[test]
    fn a_blank_name_is_refused_until_it_is_fixed() {
        for blank in ["", "   "] {
            let mut window = Window::open("[presets.work]\n");
            window.set("Name:", blank);

            assert_nothing_saves(&mut window, "work", NameProblem::Blank.message());

            window.set("Name:", "office");
            window.apply();
            assert_eq!(window.names(), ["office"], "{blank:?}");
        }
    }

    #[test]
    fn deleting_the_holder_of_a_name_gives_it_to_the_box_waiting_for_it() {
        let mut window = Window::open(TWO);
        window.pick("work");
        window.set("Name:", "home");
        window.pick("home");

        window.press("Delete");
        window.apply();

        assert_eq!(window.names(), ["home"]);
        assert_eq!(
            window
                .presets()
                .get("home")
                .and_then(|p| p.shell.as_deref()),
            Some("/bin/sh")
        );
    }

    #[test]
    fn a_refused_name_counts_as_an_unsaved_change() {
        let mut window = Window::open(TWO);
        assert!(!window.modal.has_unsaved_changes());

        window.set("Name:", "work");

        assert!(
            window.modal.applied_config().presets == window.presets(),
            "the draft is unchanged"
        );
        assert!(window.modal.has_unsaved_changes());
        assert!(!window.modal.request_close());
    }

    #[test]
    fn a_refused_environment_row_is_not_saved() {
        let cases = [
            ("", "x", RowProblem::NoName),
            ("A=B", "x", RowProblem::ForbiddenInName),
            ("A\0B", "x", RowProblem::ForbiddenInName),
            ("TOKEN", "x", RowProblem::RepeatedName),
            ("OTHER", "x\0y", RowProblem::NulInValue),
        ];
        for (name, value, problem) in cases {
            let mut window = Window::open(WORK);
            window.press("Add variable");
            window.type_text(name);
            window.tab_to("Value");
            window.type_text(value);
            assert!(window.shows(problem.message()), "{name:?} {value:?}");

            assert_nothing_saves(
                &mut window,
                "work",
                &format!("environment row 2: {}", problem.message()),
            );
            // The draft holds only what was acceptable when it was typed.
            let work = window.modal.applied_config().presets.get("work");
            let drafted = work.expect("work").env.vars();
            assert_eq!(drafted["TOKEN"], "SECRET-ENV", "{name:?}");
            assert!(
                drafted
                    .iter()
                    .all(|(name, value)| !name.contains(['=', '\0']) && !value.contains('\0')),
                "{name:?} {value:?} reached the draft"
            );
        }
    }

    #[test]
    fn a_nul_typed_into_the_shell_or_command_box_is_not_saved() {
        for (field, label) in [("shell", "Shell:"), ("command", "Command:")] {
            let mut window = Window::open(WORK);
            let loaded = window.presets();
            let problem = RowProblem::NulInValue.message();

            window.set(label, "x\0y");

            assert!(window.shows(problem), "{field}: {:?}", window.painted);
            assert_eq!(
                window.modal.applied_config().presets,
                loaded,
                "{field} reached the draft"
            );
            assert!(window.modal.has_unsaved_changes(), "{field}");
            assert_nothing_saves(&mut window, "work", &format!("{field}: {problem}"));

            window.set(label, "fixed");
            window.apply();
            assert!(window.shows("Settings applied."), "{field}");
            let work = window.presets().by_name.remove("work").expect("work");
            let saved = if field == "shell" {
                work.shell
            } else {
                work.command
            };
            assert_eq!(saved.as_deref(), Some("fixed"), "{field}");
        }
    }

    #[test]
    fn an_untouched_nul_in_the_shell_or_command_does_not_block_saving() {
        let mut window =
            Window::open("[presets.odd]\nshell = \"a\\u0000b\"\ncommand = \"c\\u0000d\"\n");

        window.choose("Bell:", "Audio");
        window.apply();

        assert!(window.shows("Settings applied."));
        let odd = window.presets().by_name.remove("odd").expect("odd");
        assert_eq!(odd.shell.as_deref(), Some("a\0b"));
        assert_eq!(odd.command.as_deref(), Some("c\0d"));
        assert_eq!(odd.bell, Some(BellMode::Audio));
    }

    #[test]
    fn an_existing_variable_keeps_its_old_name_while_the_new_one_is_refused() {
        let mut window = Window::open(WORK);
        window.set("Variable", "BAD=NAME");

        assert_eq!(
            window.modal.applied_config().presets,
            window.presets(),
            "neither removed nor renamed"
        );
        assert!(window.modal.has_unsaved_changes());

        window.tab_to("Variable");
        window.retype("GOOD");
        window.apply();
        assert_eq!(
            window.presets().get("work").expect("work").env,
            env(&[("GOOD", "SECRET-ENV")])
        );
    }

    #[test]
    fn an_empty_environment_row_is_ignored() {
        let mut window = Window::open(WORK);
        window.press("Add variable");

        assert!(!window.modal.has_unsaved_changes());
        window.apply();

        assert_eq!(
            window.presets().get("work").expect("work").env,
            env(&[("TOKEN", "SECRET-ENV")])
        );
    }

    /// Values this editor would refuse, or could not have produced.
    const ODD: &str = concat!(
        "[presets.odd]\n",
        "shell = \"\"\n",
        "command = \"one\\ntwo\"\n",
        "env = { \"A=B\" = \"x\", \"\" = \"\", NUL = \"a\\u0000b\" }\n",
        "[presets.other]\n",
    );

    #[test]
    fn an_untouched_open_and_apply_leaves_the_presets_as_they_were() {
        for toml in [ODD, WORK, "[presets.\"  padded  \"]\ncommand = \"\"\n"] {
            let mut window = Window::open(toml);
            let before = window.presets();

            window.apply();

            assert!(window.shows("Settings applied."), "{toml:?}");
            assert_eq!(window.presets(), before, "{toml:?}");
        }
    }

    #[test]
    fn untouched_odd_values_do_not_block_other_changes() {
        let mut window = Window::open(ODD);
        let odd = window.presets().get("odd").cloned().expect("odd");

        window.pick("other");
        window.set("Shell:", "/bin/sh");
        window.apply();

        assert!(window.shows("Settings applied."));
        assert_eq!(window.presets().get("odd"), Some(&odd));
    }

    #[test]
    fn a_value_edited_beside_an_odd_name_keeps_the_name() {
        let mut window = Window::open("[presets.odd]\nenv = { \"A=B\" = \"x\" }\n");

        window.set("Value", "y");
        window.apply();

        assert_eq!(
            window.presets().get("odd").expect("odd").env,
            env(&[("A=B", "y")])
        );
    }

    #[test]
    fn reset_reopen_and_reload_drop_what_was_typed() {
        let refused = |window: &mut Window| {
            window.pick("work");
            window.set("Name:", "home");
            assert!(window.shows("It is still called"));
        };

        let mut window = Window::open(TWO);
        refused(&mut window);
        window.press("Add variable");
        window.type_text("BAD=NAME");
        window.press("Reset to Defaults");
        assert!(!window.shows("It is still called"));
        assert!(!window.shows("Delete"), "the defaults have no presets");
        // Nothing left over from the old presets stands in the way of saving.
        window.apply();
        assert!(window.shows("Settings applied."), "{:?}", window.painted);
        assert!(window.presets().is_empty());

        let mut window = Window::open(TWO);
        refused(&mut window);
        window.reopen();
        assert!(!window.shows("It is still called"));
        assert!(!window.modal.has_unsaved_changes());
        // The first preset is selected again, with its own name in the box.
        window.set("Shell:", "/bin/first");
        window.apply();
        assert_eq!(
            window
                .presets()
                .get("home")
                .and_then(|p| p.shell.as_deref()),
            Some("/bin/first")
        );

        let mut window = Window::open(TWO);
        refused(&mut window);
        let reloaded = window.load();
        window.modal.sync_from_config(&reloaded);
        window.settle();
        assert!(!window.shows("It is still called"));
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn a_reload_with_other_presets_shows_them() {
        let mut window = Window::open(TWO);
        window.pick("work");

        let reloaded = Config::from_toml_str("[presets.work]\nshell = \"/bin/new\"\n")
            .expect("the config loads");
        window.modal.sync_from_config(&reloaded);
        window.settle();

        assert!(window.shows("/bin/new"), "{:?}", window.painted);
    }

    const SECRET_AND_OTHER: &str = concat!(
        "[presets.a]\nenv = { TOKEN = \"SECRET-ENV\" }\n",
        "[presets.b]\n",
    );

    #[test]
    fn values_are_hidden_until_shown_and_hidden_again_afterwards() {
        let mut window = Window::open(SECRET_AND_OTHER);
        assert!(window.shows("TOKEN"));
        assert!(!window.shows("SECRET-ENV"));

        window.press("Show values");
        assert!(window.shows("SECRET-ENV"));
        window.press("Hide values");
        assert!(!window.shows("SECRET-ENV"));

        window.press("Show values");
        window.pick("b");
        window.pick("a");
        assert!(!window.shows("SECRET-ENV"), "selected another preset");

        window.press("Show values");
        window.reopen();
        assert!(window.shows("TOKEN"));
        assert!(!window.shows("SECRET-ENV"), "Settings reopened");
    }

    /// In the very frame of the key, before which the values were shown.
    #[test]
    fn an_arrow_never_shows_the_values_of_the_preset_it_moves_to() {
        let mut window = Window::open(concat!(
            "[presets.a]\nenv = { ONE = \"SECRET-A\" }\n",
            "[presets.b]\nenv = { TWO = \"SECRET-B\" }\n",
        ));
        window.press("Show values");
        window.enter_list();
        assert!(window.shows("SECRET-A"), "setup");

        window.frame(vec![Event::Key {
            key: Key::ArrowDown,
            physical_key: Some(Key::ArrowDown),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);

        assert_eq!(window.edited(), "b");
        assert!(!window.shows("SECRET"), "{:?}", window.painted);
    }

    #[test]
    fn a_value_is_in_no_status_error_or_debug_output() {
        let mut window = Window::open(SECRET_AND_OTHER);
        window.press("Add variable");
        window.type_text("BAD=SECRET-NAME");
        window.tab_to("Value");
        window.type_text("SECRET-TYPED\0");
        window.apply();

        assert!(window.shows("Not saved. Preset \"a\""));
        assert!(!window.shows("SECRET-ENV"), "{:?}", window.painted);
        assert!(!window.shows("SECRET-TYPED"), "{:?}", window.painted);
        let status: Vec<&String> = window
            .painted
            .iter()
            .filter(|text| text.starts_with("Not saved"))
            .collect();
        assert!(
            status.iter().all(|text| !text.contains("SECRET")),
            "{status:?}"
        );
        let debugged = format!("{:?}", window.modal.applied_config());
        assert!(!debugged.contains("SECRET-ENV"), "{debugged}");
    }

    #[test]
    fn a_managed_config_shows_every_preset_and_changes_nothing() {
        let toml = format!("managed_by = \"Home Manager\"\n{WORK}[presets.zed]\nbell = \"both\"\n");
        let mut window = Window::open(&toml);
        let before = window.file();

        for expected in [
            "work",
            "Dark theme: Dracula",
            "Light theme: Catppuccin Latte",
            "Bell: None",
            "Ligatures: Off",
            "Shell: /bin/zsh",
            "Command: ssh build-host",
            "Environment: TOKEN = ••••••",
            "zed",
            "Bell: Both",
            "Ligatures: Use the global setting",
        ] {
            assert!(window.shows(expected), "{expected}: {:?}", window.painted);
        }
        assert!(!window.shows("SECRET-ENV"));

        // Nothing in the tab takes the focus, and neither does Apply.
        let mut reached = Vec::new();
        for _ in 0..40 {
            window.key(Key::Tab);
            reached.push(window.focused_name());
        }
        for control in ["Add", "Delete", "Name:", "Apply", "OK"] {
            assert!(
                !reached.iter().any(|name| name == control),
                "{control} is reachable: {reached:?}"
            );
        }
        assert_eq!(window.file(), before);
        assert!(!window.modal.has_unsaved_changes());
    }

    #[test]
    fn a_preset_offers_and_saves_a_custom_theme() {
        let ansi = ["\"#808080\""; 16].join(", ");
        let toml = format!(
            "{WORK}[custom_themes.mine]\nforeground = \"#e0e0e0\"\n\
             background = \"#123456\"\nansi = [{ansi}]\n"
        );
        let mut window = Window::open(&toml);

        window.choose("Light theme:", "mine (custom)");

        assert!(window.shows("mine (custom)"));
        window.apply();
        assert_eq!(
            window
                .load()
                .presets
                .get("work")
                .and_then(|p| p.light_theme.as_deref()),
            Some("mine")
        );

        let managed = format!(
            "managed_by = \"Home Manager\"\n{}",
            toml.replace("\"dracula\"", "\"mine\"")
        );
        assert!(Window::open(&managed).shows("Dark theme: mine (custom)"));
    }

    #[test]
    fn a_long_theme_name_stays_on_one_line_inside_the_window() {
        let ansi = ["\"#808080\""; 16].join(", ");
        let long = "x".repeat(200);
        for (key, name) in [(long.as_str(), long.clone()), ("a\\nb", "a\nb".to_owned())] {
            let toml = format!(
                "{WORK}[custom_themes.\"{key}\"]\nforeground = \"#e0e0e0\"\n\
                 background = \"#123456\"\nansi = [{ansi}]\n"
            );
            let label = format!("{name} (custom)");
            let mut window = Window::open(&toml);

            // The open list.
            window.tab_to("Light theme:");
            window.key(Key::Space);
            window.assert_one_line(&label);
            window.tab_to(&label);
            window.key(Key::Enter);

            // The closed box, still called by the whole name.
            window.assert_one_line(&label);
            assert_eq!(window.focused_value(), label);
        }
    }
}
