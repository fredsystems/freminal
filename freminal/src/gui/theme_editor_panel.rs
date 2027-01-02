// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The custom theme editor as the Theme tab draws it: the buttons that copy a
//! theme, the list of custom themes, and for the one being edited its name, a
//! sample of its colours, the list of them and the controls of one. It draws
//! and reports what was done; [`ThemeEditor`] does it.
//!
//! There is one set of controls, for the colour chosen in the list, because a
//! set for each colour would be some 150 Tab stops.

use egui::{
    Align2, Color32, DragValue, Id, Rect, Response, Sense, Slider, Stroke, StrokeKind, TextEdit,
    TextStyle, Ui, UiBuilder, pos2, vec2,
};
use freminal_common::custom_theme::ThemeColor;
use freminal_common::themes::ThemePalette;

use super::chrome_paint::prose::{help_text, section_heading};
use super::chrome_paint::row::{RowLabel, RowState, item_row_with_stop};
use super::chrome_paint::surface::ChromeShape;
use super::hover_cursor::HoverAffordance;
use super::listening::Listening;
use super::one_stop_list::{ListInput, one_stop_list};
use super::settings_scroll::keep_in_view;
use super::theme_editor::{
    AnsiColor, AnsiIntensity, Brightness, ColorSlot, ColorSource, EditorFocus, Hsv, Hue,
    Saturation, ThemeBox, ThemeDraft, ThemeEditor,
};

/// What keeps the rows of the editor's two lists apart from any other's: the
/// themes to edit, and the colours.
pub(super) const LIST_SALTS: [&str; 2] = ["custom_theme_edit", "custom_theme_colors"];

/// What the editor is for, shown under its heading.
const PURPOSE: &str = "Copy a theme to start one of your own. Open terminals show your changes \
                       while the theme is in use, and nothing is saved until you click Apply.";

/// The widest the sample is drawn.
const SAMPLE_WIDTH: f32 = 320.0;

/// Which theme list a copy is taken from and put in use in.
#[derive(Debug, Clone, Copy)]
enum CopyOf {
    Dark,
    Light,
}

/// One of the three numbers of a colour.
#[derive(Debug, Clone, Copy)]
enum Component {
    Hue,
    Saturation,
    Value,
}

impl Component {
    const fn label(self) -> &'static str {
        match self {
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Value => "Value",
        }
    }

    const fn max(self) -> f32 {
        match self {
            Self::Hue => Hue::MAX,
            Self::Saturation => Saturation::MAX,
            Self::Value => Brightness::MAX,
        }
    }

    const fn of(self, hsv: Hsv) -> f32 {
        match self {
            Self::Hue => hsv.hue.get(),
            Self::Saturation => hsv.saturation.get(),
            Self::Value => hsv.value.get(),
        }
    }

    /// `hsv` with this number changed to `to`.
    const fn set(self, mut hsv: Hsv, to: f32) -> Hsv {
        match self {
            Self::Hue => hsv.hue = Hue::new(to),
            Self::Saturation => hsv.saturation = Saturation::new(to),
            Self::Value => hsv.value = Brightness::new(to),
        }
        hsv
    }
}

/// Draw the editor. `lists` holds what the keys of the frame left for its two
/// lists, in the order of [`LIST_SALTS`].
pub(super) fn show(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    shape: ChromeShape,
    lists: [ListInput; 2],
    listening: Listening,
) {
    let [theme_list, color_list] = lists;
    ui.add_space(8.0);
    ui.separator();
    section_heading(ui, "Your themes");
    help_text(ui, PURPOSE);
    ui.add_space(4.0);
    let copy_dark = stable(ui, "custom_theme_copy", |ui| {
        show_copy_buttons(ui, draft, editor, listening)
    });

    let Some(selected) = editor.ensure_selected(draft.custom_themes) else {
        // A reload took the theme whose row had the focus.
        if theme_list.has_focus() || color_list.has_focus() {
            copy_dark.request_focus();
        }
        return;
    };
    ui.add_space(8.0);
    show_theme_list(ui, draft, editor, shape, theme_list, &selected);
    stable(ui, "custom_theme_buttons", |ui| {
        show_theme_buttons(ui, draft, editor, &copy_dark, listening);
    });
    ui.add_space(8.0);

    // Asked once, after the buttons that can ask for a box.
    let focus = editor.take_focus();
    show_name(ui, draft, editor, focus, listening);
    // The name box may just have renamed the theme.
    let Some(name) = editor.ensure_selected(draft.custom_themes) else {
        return;
    };
    let Some(palette) = draft.custom_themes.resolve(&name) else {
        return;
    };
    ui.add_space(8.0);
    show_sample(ui, &palette);
    ui.add_space(8.0);
    show_color_list(ui, draft, editor, shape, color_list, &name, &palette);
    ui.add_space(8.0);
    show_controls(ui, draft, editor, &name, focus, listening);
}

/// Draw `add` with ids that follow `salt` alone. egui otherwise numbers a
/// widget by what was drawn before it, so that a message coming or going would
/// hand the focus or a drag to another control.
fn stable<R>(ui: &mut Ui, salt: impl egui::AsIdSalt, add: impl FnOnce(&mut Ui) -> R) -> R {
    let scope = UiBuilder::new().scope_id(Id::unique(salt));
    ui.scope_builder(scope, add).inner
}

/// The buttons that copy a theme in use. Returns the one for the dark theme,
/// which is there whether or not there are custom themes.
fn show_copy_buttons(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    listening: Listening,
) -> Response {
    let (dark, light) = ui
        .horizontal_wrapped(|ui| {
            let mut button = |label| keep_in_view(ui.button(label)).clickable();
            (
                button("Copy the dark theme"),
                button("Copy the light theme"),
            )
        })
        .inner;
    if listening.clicked(&dark) {
        copy_in_use(draft, editor, CopyOf::Dark);
    } else if listening.clicked(&light) {
        copy_in_use(draft, editor, CopyOf::Light);
    }
    dark
}

/// Copy the theme of one list and use the copy there.
fn copy_in_use(draft: &mut ThemeDraft<'_>, editor: &mut ThemeEditor, copy: CopyOf) {
    let source = match copy {
        CopyOf::Dark => draft.theme.effective_dark_name(),
        CopyOf::Light => &draft.theme.light_name,
    }
    .to_owned();
    let Some(name) = editor.duplicate(draft, &source) else {
        return;
    };
    match copy {
        CopyOf::Dark => {
            draft.theme.dark_name = name;
            // Left set, `name` would override the copy.
            draft.theme.name = None;
        }
        CopyOf::Light => draft.theme.light_name = name,
    }
}

/// The custom themes, to choose which one to edit.
fn show_theme_list(
    ui: &mut Ui,
    draft: &ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    shape: ChromeShape,
    input: ListInput,
    selected: &str,
) {
    let names: Vec<String> = draft.custom_themes.names().map(str::to_owned).collect();
    let at = names.iter().position(|name| name == selected).unwrap_or(0);
    ui.label("Theme to edit:");
    let rows: Vec<Id> = names
        .iter()
        .map(|name| Id::unique((LIST_SALTS[0], editor.box_id(name))))
        .collect();
    let list = one_stop_list(ui, &names, &rows, at, input, |ui, row, name, stop| {
        let state = if row == at {
            RowState::Selected
        } else {
            RowState::Idle
        };
        let label = RowLabel::named(name.as_str(), format!("{name}, edit"));
        item_row_with_stop(ui, shape, state, stop, label, |_| {})
    });
    if let Some(name) = list.picked() {
        editor.select(name);
    }
}

/// The buttons that copy and delete the theme being edited. Deleting the last
/// one takes these buttons away, so the focus goes to `left_over`, which the
/// shorter tab then ends on.
fn show_theme_buttons(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    left_over: &Response,
    listening: Listening,
) {
    let Some(selected) = editor.ensure_selected(draft.custom_themes) else {
        return;
    };
    ui.horizontal(|ui| {
        if listening.clicked(&keep_in_view(ui.button("Duplicate")).clickable()) {
            editor.duplicate(draft, &selected);
        }
        if listening.clicked(&keep_in_view(ui.button("Delete")).clickable()) {
            // A refusal is kept by the editor, and shown below.
            if editor.delete(draft, &selected).is_ok() && draft.custom_themes.is_empty() {
                left_over.request_focus();
            }
        }
    });
    if let Some(message) = editor.refusal(draft.theme, draft.presets) {
        ui.colored_label(ui.visuals().warn_fg_color, message);
    }
}

/// Give `response` the name assistive technology calls it by.
fn set_name(ui: &Ui, response: &Response, name: String) {
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
}

/// A one-line text box holding `text`, which takes the focus, with all of it
/// selected, when `focus` asks for `place`.
fn text_box(
    ui: &mut Ui,
    id: Id,
    text: &mut dyn egui::TextBuffer,
    (place, focus): (ThemeBox, EditorFocus),
) -> Response {
    let mut output = TextEdit::singleline(text)
        .id(id)
        .desired_width(200.0)
        .show(ui);
    let response = keep_in_view(output.response.response.clone());
    if focus == EditorFocus::Box(place) {
        let all = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.as_str().chars().count()),
        );
        output.state.cursor.set_char_range(Some(all));
        output.state.store(ui.ctx(), response.id);
        response.request_focus();
        response.scroll_to_me(None);
    }
    response
}

/// The name box of the theme being edited, and what is wrong with it.
fn show_name(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    focus: EditorFocus,
    listening: Listening,
) {
    let Some(selected) = editor.ensure_selected(draft.custom_themes) else {
        return;
    };
    let id = Id::unique(("custom_theme_name", editor.box_id(&selected)));
    let mut text = editor.name_text(&selected).to_owned();
    ui.horizontal(|ui| {
        ui.label("Name:");
        let place = (ThemeBox::Name, focus);
        let response =
            listening.text_box(ui, id, &mut text, |ui, text| text_box(ui, id, text, place));
        set_name(ui, &response, "Theme name".to_owned());
        if text != editor.name_text(&selected) {
            editor.type_name(draft, &selected, &text);
        }
    });
    let Some(current) = editor.ensure_selected(draft.custom_themes) else {
        return;
    };
    if let Some(problem) = editor.name_problem(draft.custom_themes, &current) {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            format!("{} It is still called \"{current}\".", problem.message()),
        );
    }
}

const fn color32(color: ThemeColor) -> Color32 {
    let (red, green, blue) = color.rgb();
    Color32::from_rgb(red, green, blue)
}

/// The line around a picture of colours, which would otherwise not be seen
/// where its colour is that of what is behind it.
fn outline(ui: &Ui) -> Stroke {
    Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
}

/// Paint every colour of `palette` as a terminal would use it. It is a
/// picture: nothing in it can be pointed at or focused.
fn show_sample(ui: &mut Ui, palette: &ThemePalette) {
    let font = TextStyle::Monospace.resolve(ui.style());
    let line = ui.text_style_height(&TextStyle::Monospace) + 6.0;
    let swatch = 18.0;
    let size = vec2(
        SAMPLE_WIDTH.min(ui.available_width()),
        3.0f32.mul_add(line, 2.0 * swatch) + 12.0,
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let color = |slot: ColorSlot| color32(slot.color(palette));
    painter.rect(
        rect,
        4.0,
        color(ColorSlot::Background),
        outline(ui),
        StrokeKind::Inside,
    );

    let left = rect.left() + 6.0;
    let mut top = rect.top() + 6.0;
    painter.text(
        pos2(left, top),
        Align2::LEFT_TOP,
        "Text on the background",
        font.clone(),
        color(ColorSlot::Foreground),
    );
    top += line;

    let text_color = color(ColorSlot::SelectionText);
    let galley = painter.layout_no_wrap("Selected text".to_owned(), font.clone(), text_color);
    let at = pos2(left, top);
    painter.rect_filled(
        Rect::from_min_size(at, galley.size()),
        0.0,
        color(ColorSlot::SelectionBackground),
    );
    painter.galley(at, galley, text_color);
    top += line;

    let text_color = color(ColorSlot::CursorText);
    let galley = painter.layout_no_wrap("C".to_owned(), font.clone(), text_color);
    let cursor = Rect::from_min_size(pos2(left, top), galley.size());
    painter.rect_filled(cursor, 0.0, color(ColorSlot::Cursor));
    painter.galley(cursor.min, galley, text_color);
    painter.text(
        cursor.right_top(),
        Align2::LEFT_TOP,
        "ursor",
        font,
        color(ColorSlot::Foreground),
    );
    top += line;

    for intensity in [AnsiIntensity::Normal, AnsiIntensity::Bright] {
        let mut x = left;
        for ansi in [
            AnsiColor::Black,
            AnsiColor::Red,
            AnsiColor::Green,
            AnsiColor::Yellow,
            AnsiColor::Blue,
            AnsiColor::Magenta,
            AnsiColor::Cyan,
            AnsiColor::White,
        ] {
            painter.rect_filled(
                Rect::from_min_size(pos2(x, top), vec2(swatch - 2.0, swatch - 2.0)),
                2.0,
                color(ColorSlot::Ansi(intensity, ansi)),
            );
            x += swatch;
        }
        top += swatch;
    }
}

/// The colours of the theme `name`, to choose which one the controls change.
fn show_color_list(
    ui: &mut Ui,
    draft: &ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    shape: ChromeShape,
    input: ListInput,
    name: &str,
    palette: &ThemePalette,
) {
    const SLOTS: &[ColorSlot] = &ColorSlot::ALL;
    let Some(theme) = draft.custom_themes.get(name) else {
        return;
    };
    let chosen = SLOTS
        .iter()
        .position(|&slot| slot == editor.slot())
        .unwrap_or(0);
    ui.label("Colours:");
    let rows: Vec<Id> = SLOTS
        .iter()
        .map(|&slot| Id::unique((LIST_SALTS[1], slot)))
        .collect();
    let list = one_stop_list(ui, SLOTS, &rows, chosen, input, |ui, row, &slot, stop| {
        let state = if row == chosen {
            RowState::Selected
        } else {
            RowState::Idle
        };
        let color = slot.color(palette);
        let value = match slot.source(theme) {
            ColorSource::Automatic => "automatic".to_owned(),
            ColorSource::Required | ColorSource::Manual => color.to_string(),
        };
        let label = RowLabel::named(
            slot.display_name(),
            format!("{}, {value}", slot.display_name()),
        );
        item_row_with_stop(ui, shape, state, stop, label, |ui| {
            ui.label(value);
            let (swatch, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            let line = outline(ui);
            ui.painter()
                .rect(swatch, 2.0, color32(color), line, StrokeKind::Inside);
        })
    });
    if let Some(&slot) = list.picked() {
        editor.choose_slot(slot);
    }
}

/// The controls of the chosen colour of the theme `name`.
fn show_controls(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    name: &str,
    focus: EditorFocus,
    listening: Listening,
) {
    let slot = editor.slot();
    let color_name = slot.display_name();
    let Some(source) = draft
        .custom_themes
        .get(name)
        .map(|theme| slot.source(theme))
    else {
        return;
    };
    let id = editor.box_id(name);
    section_heading(ui, color_name);
    if source != ColorSource::Required {
        let mut automatic = source == ColorSource::Automatic;
        let response = stable(ui, ("custom_theme_automatic", id, slot), |ui| {
            keep_in_view(ui.checkbox(&mut automatic, "Choose automatically")).clickable()
        });
        set_name(ui, &response, format!("{color_name}, choose automatically"));
        if listening.changed(&response) {
            if automatic {
                editor.set_automatic(draft.custom_themes, name, slot);
            } else {
                editor.set_manual(draft.custom_themes, name, slot);
            }
        }
    }
    // As the checkbox has just left it.
    let automatic = draft
        .custom_themes
        .get(name)
        .is_some_and(|theme| slot.source(theme) == ColorSource::Automatic);
    ui.add_enabled_ui(!automatic, |ui| {
        let mut text = editor.color_text(draft.custom_themes, name, slot);
        ui.horizontal(|ui| {
            ui.label("Hex:");
            let hex_id = Id::unique(("custom_theme_hex", id, slot));
            let place = (ThemeBox::Color(slot), focus);
            let before = text.clone();
            let response = listening.text_box(ui, hex_id, &mut text, |ui, text| {
                text_box(ui, hex_id, text, place)
            });
            set_name(ui, &response, format!("{color_name}, hex colour"));
            if text != before {
                editor.type_color(draft.custom_themes, name, slot, &text);
            }
        });
        if let Some(problem) = editor.color_problem(name, slot) {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
        for component in [Component::Hue, Component::Saturation, Component::Value] {
            let row = ("custom_theme_number", id, slot, component.label());
            stable(ui, row, |ui| {
                show_component(ui, draft, editor, name, component, listening);
            });
        }
    });
}

/// The slider and number box of one of the chosen colour's numbers.
fn show_component(
    ui: &mut Ui,
    draft: &mut ThemeDraft<'_>,
    editor: &mut ThemeEditor,
    name: &str,
    component: Component,
    listening: Listening,
) {
    let slot = editor.slot();
    let Some(hsv) = editor.hsv(draft.custom_themes, name, slot) else {
        return;
    };
    // Both controls work in whole numbers. The number is written back only
    // when it changes, so that passing through them keeps the rest.
    let before = component.of(hsv).round();
    let mut shown = before;
    let called = format!(
        "{}, {}",
        slot.display_name(),
        component.label().to_lowercase()
    );
    ui.horizontal(|ui| {
        ui.label(component.label());
        let slider = Slider::new(&mut shown, 0.0..=component.max())
            .step_by(1.0)
            .show_value(false);
        let response = keep_in_view(ui.add(slider)).draggable();
        set_name(ui, &response, format!("{called} slider"));
        let number = DragValue::new(&mut shown)
            .range(0.0..=component.max())
            .max_decimals(0);
        let response = keep_in_view(listening.number_box(ui, |ui| ui.add(number)));
        set_name(ui, &response, called);
    });
    if listening == Listening::Choosing && shown.to_bits() != before.to_bits() {
        let changed = component.set(hsv, shown.round());
        editor.set_hsv(draft.custom_themes, name, slot, changed);
    }
}

#[cfg(test)]
mod tests {
    //! Most tests drive the real Settings window, by the harness of the Theme
    //! tab's tests, with key and pointer events.

    use std::collections::BTreeSet;

    use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
    use egui::{Event, Key, Modifiers};
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config;
    use freminal_common::custom_theme::{CustomTheme, CustomThemesConfig};
    use freminal_common::themes;

    use super::*;
    use crate::gui::settings::{SettingsAction, SettingsTab};
    use crate::gui::settings_theme::tests::Window;
    use crate::gui::visual_preview::PreviewTrigger;

    const DARK_COPY: &str = "Copy the dark theme";

    /// A custom theme `mine`, in use as the dark theme, with nothing optional
    /// set, and a second one.
    fn two_themes() -> String {
        let ansi = ["\"#808080\""; 16].join(", ");
        let theme = |name: &str| {
            format!(
                "[custom_themes.{name}]\nforeground = \"#eeeeee\"\n\
                 background = \"#204060\"\nansi = [{ansi}]\n"
            )
        };
        format!(
            "[theme]\nmode = \"dark\"\ndark_name = \"mine\"\n{}{}",
            theme("mine"),
            theme("other")
        )
    }

    /// What assistive technology calls the node with the focus.
    fn focused(window: &Window) -> String {
        window
            .tree
            .as_ref()
            .and_then(|tree| {
                tree.nodes
                    .iter()
                    .find_map(|(id, node)| (*id == tree.focus).then_some(node))
            })
            .and_then(Node::label)
            .unwrap_or_default()
            .to_owned()
    }

    /// The only text box that the text `name` names. Such a box has no label
    /// of its own, and the tree's order differs between toolchains.
    fn box_called(window: &Window, name: &str) -> NodeId {
        let tree = window.tree.as_ref().expect("an accessibility tree");
        let names: Vec<NodeId> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Label && node.value() == Some(name))
            .map(|(id, _)| *id)
            .collect();
        let boxes: Vec<NodeId> = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == Role::TextInput
                    && node.labelled_by().iter().any(|id| names.contains(id))
            })
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(boxes.len(), 1, "one text box called {name:?}");
        boxes[0]
    }

    /// Press Tab until the focus is on a control `wanted` accepts.
    fn tab_until(window: &mut Window, wanted: impl Fn(&str) -> bool) {
        for _ in 0..90 {
            if wanted(&focused(window)) {
                return;
            }
            window.key(Key::Tab);
        }
        panic!(
            "Tab never reached the control, last on {:?}",
            focused(window)
        );
    }

    fn tab_to(window: &mut Window, name: &str) {
        tab_until(window, |focused| focused == name);
    }

    /// Tab to the list whose rows `in_list` accepts, and arrow to `row`.
    fn arrow_to(window: &mut Window, in_list: impl Fn(&str) -> bool, row: &str) {
        tab_until(window, in_list);
        window.key(Key::Home);
        for _ in 0..40 {
            if focused(window) == row || focused(window).starts_with(row) {
                return;
            }
            window.key(Key::ArrowDown);
        }
        panic!("the arrows never reached {row:?}");
    }

    fn in_colors(name: &str) -> bool {
        name.ends_with(", automatic") || name.contains(", #")
    }

    /// Choose the colour called `color` in the colour list, by keys.
    fn choose_color(window: &mut Window, color: &str) {
        arrow_to(window, in_colors, &format!("{color}, "));
        window.key(Key::Enter);
    }

    fn type_text(window: &mut Window, text: &str) {
        window.frame(vec![Event::Text(text.to_owned())]);
        window.settle();
    }

    /// Replace everything in the text box with the focus.
    fn retype(window: &mut Window, text: &str) {
        window.key_with(Key::A, Modifiers::COMMAND);
        if text.is_empty() {
            window.key(Key::Backspace);
        } else {
            type_text(window, text);
        }
    }

    /// Ask for the focus on `name`, as assistive technology does.
    fn focus_on(window: &mut Window, name: &str) {
        let request = ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: window.control(name),
            data: None,
        };
        window.frame(vec![Event::AccessKitActionRequest(request)]);
        window.settle();
        assert_eq!(focused(window), name);
    }

    fn themes_of(window: &Window) -> &CustomThemesConfig {
        &window.modal.applied_config().custom_themes
    }

    fn theme<'a>(window: &'a Window, name: &str) -> &'a CustomTheme {
        themes_of(window).get(name).expect(name)
    }

    fn number(window: &Window, name: &str) -> f64 {
        window
            .node(window.control(name))
            .numeric_value()
            .expect("a number")
    }

    /// The background of the theme last previewed, and why it was.
    fn previewed(window: &Window) -> (ThemeColor, PreviewTrigger) {
        let (preview, trigger) = window.preview().expect("a preview");
        let palette = preview.theme.palette(ColorScheme::Dark);
        (ColorSlot::Background.color(palette), trigger)
    }

    fn hex(text: &str) -> ThemeColor {
        text.parse().expect(text)
    }

    // ── The whole flow ───────────────────────────────────────────────

    #[test]
    fn a_theme_is_copied_edited_saved_and_deleted_by_keys_alone() {
        let mut window = Window::open("");

        tab_to(&mut window, DARK_COPY);
        window.key(Key::Enter);
        assert_eq!(window.theme().dark_name, "Catppuccin Mocha copy");
        assert_eq!(focused(&window), "Theme name");
        assert!(window.shows("Text on the background"), "the sample");
        // The name is selected, so typing replaces it.
        type_text(&mut window, "mine");
        assert_eq!(window.theme().dark_name, "mine");
        assert_eq!(themes_of(&window).names().collect::<Vec<_>>(), ["mine"]);

        choose_color(&mut window, "Red");
        tab_to(&mut window, "Red, hex colour");
        retype(&mut window, "#804040");
        assert_eq!(theme(&window, "mine").ansi[1], hex("#804040"));

        window.key(Key::Tab);
        assert_eq!(focused(&window), "Red, hue slider");
        window.key(Key::ArrowRight);
        window.key(Key::ArrowRight);
        window.key(Key::ArrowRight);
        assert_eq!(number(&window, "Red, hue"), 3.0);
        assert_eq!(theme(&window, "mine").ansi[1], hex("#804340"));

        tab_to(&mut window, "Red, saturation");
        type_text(&mut window, "100");
        assert_eq!(theme(&window, "mine").ansi[1], hex("#800600"));
        // Out of range is brought into it.
        retype(&mut window, "999");
        assert_eq!(number(&window, "Red, saturation"), 100.0);
        window.key(Key::Tab);
        assert_eq!(focused(&window), "Red, value slider");

        choose_color(&mut window, "Cursor");
        tab_to(&mut window, "Cursor, choose automatically");
        assert!(theme(&window, "mine").cursor.is_some(), "a copy holds it");
        window.key(Key::Space);
        assert_eq!(theme(&window, "mine").cursor, None);
        window.key(Key::Space);
        assert!(theme(&window, "mine").cursor.is_some());
        window.key(Key::Space);
        assert_eq!(theme(&window, "mine").cursor, None);

        let expected = theme(&window, "mine").clone();
        tab_to(&mut window, "Apply");
        window.key(Key::Enter);
        let saved = config::load_config(Some(&window.path)).expect("loads");
        assert_eq!(saved.theme.dark_name, "mine");
        assert_eq!(saved.custom_themes.get("mine"), Some(&expected));
        assert_eq!(expected.ansi[1], hex("#800600"));
        assert_eq!(expected.cursor, None);
        let mocha = themes::by_slug("catppuccin-mocha").expect("built in");
        assert_eq!(expected.background, ColorSlot::Background.color(mocha));

        tab_to(&mut window, "Delete");
        window.key(Key::Enter);
        let refusal = "Not deleted. \"mine\" is used by the dark theme.";
        assert!(window.shows(refusal));
        assert_eq!(theme(&window, "mine"), &expected);

        arrow_to(
            &mut window,
            |name| name.ends_with(", dark theme"),
            "Dracula, dark theme",
        );
        window.key(Key::Enter);
        assert_eq!(window.theme().dark_name, "dracula");
        assert!(!window.shows(refusal), "no longer true");
        tab_to(&mut window, "Delete");
        window.key(Key::Enter);
        assert!(themes_of(&window).is_empty());
        assert!(!window.shows(refusal));
    }

    // ── The controls ─────────────────────────────────────────────────

    /// The names of every control in the window.
    fn control_names(window: &Window) -> Vec<String> {
        let tree = window.tree.as_ref().expect("an accessibility tree");
        tree.nodes
            .iter()
            // A label offers to be selected, which makes it no control.
            .filter(|(_, node)| !matches!(node.role(), Role::Label | Role::ScrollBar))
            .filter(|(_, node)| {
                node.supports_action(Action::Click)
                    || node.supports_action(Action::Focus)
                    || matches!(
                        node.role(),
                        Role::Button
                            | Role::CheckBox
                            | Role::Slider
                            | Role::SpinButton
                            | Role::TextInput
                    )
            })
            .map(|(id, node)| {
                node.label()
                    .unwrap_or_else(|| panic!("no name: {id:?} {node:?}"))
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn every_control_has_a_name_of_its_own() {
        let mut window = Window::open(&two_themes());
        for (color, extra) in [
            ("Red", None),
            ("Cursor", Some("Cursor, choose automatically")),
        ] {
            choose_color(&mut window, color);

            let names = control_names(&window);

            let distinct: BTreeSet<&String> = names.iter().collect();
            assert_eq!(distinct.len(), names.len(), "{names:?}");
            assert!(names.iter().all(|name| !name.is_empty()), "{names:?}");
            let mut wanted = vec![
                DARK_COPY.to_owned(),
                "Copy the light theme".to_owned(),
                "mine, edit".to_owned(),
                "other, edit".to_owned(),
                "Duplicate".to_owned(),
                "Delete".to_owned(),
                "Theme name".to_owned(),
                format!("{color}, hex colour"),
            ];
            for number in ["hue", "saturation", "value"] {
                wanted.push(format!("{color}, {number}"));
                wanted.push(format!("{color}, {number} slider"));
            }
            wanted.extend(extra.map(str::to_owned));
            for name in wanted {
                assert!(names.contains(&name), "{name}: {names:?}");
            }
        }
    }

    /// The controls Tab reaches from the first button of the editor, up to the
    /// first that is not in it.
    fn editor_stops(window: &mut Window) -> Vec<String> {
        focus_on(window, DARK_COPY);
        let mut stops = Vec::new();
        for _ in 0..30 {
            let name = focused(window);
            if name == "Reset to Defaults" || name.is_empty() {
                break;
            }
            stops.push(name);
            window.key(Key::Tab);
        }
        stops
    }

    #[test]
    fn each_list_and_control_of_the_editor_is_one_tab_stop() {
        let mut window = Window::open(&two_themes());
        let head = [
            DARK_COPY,
            "Copy the light theme",
            "mine, edit",
            "Duplicate",
            "Delete",
            "Theme name",
        ];
        let numbers = |color: &str| {
            let mut stops = vec![format!("{color}, hex colour")];
            for number in ["hue", "saturation", "value"] {
                stops.push(format!("{color}, {number} slider"));
                stops.push(format!("{color}, {number}"));
            }
            stops
        };
        let expected = |row: &str, rest: Vec<String>| {
            let mut stops: Vec<String> = head.map(str::to_owned).into();
            stops.push(row.to_owned());
            stops.extend(rest);
            stops
        };

        // A required colour.
        assert_eq!(
            editor_stops(&mut window),
            expected("Text, #eeeeee", numbers("Text"))
        );

        // An automatic one: only the checkbox can be used.
        choose_color(&mut window, "Cursor");
        assert_eq!(
            editor_stops(&mut window),
            expected(
                "Cursor, automatic",
                vec!["Cursor, choose automatically".to_owned()]
            )
        );

        focus_on(&mut window, "Cursor, choose automatically");
        window.key(Key::Space);
        let cursor = theme(&window, "mine").cursor.expect("set").to_string();
        let mut rest = vec!["Cursor, choose automatically".to_owned()];
        rest.extend(numbers("Cursor"));
        assert_eq!(
            editor_stops(&mut window),
            expected(&format!("Cursor, {cursor}"), rest)
        );
    }

    #[test]
    fn keys_in_a_slider_or_a_number_box_move_no_list_and_do_not_scroll() {
        let mut window = Window::open(&two_themes());
        window.size = egui::vec2(900.0, 500.0);
        window.settle();
        choose_color(&mut window, "Background");

        for (name, keys) in [
            (
                "Background, hue slider",
                &[Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End][..],
            ),
            (
                "Background, hue",
                &[Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End][..],
            ),
        ] {
            tab_to(&mut window, name);
            let place = window.bounds(window.focus());
            for &key in keys.iter().chain(&[Key::PageUp, Key::PageDown]) {
                window.key(key);
                assert_eq!(focused(&window), name, "{key:?}");
                assert_eq!(window.bounds(window.focus()), place, "{name} {key:?}");
            }
            assert_eq!(window.theme().dark_name, "mine");
        }
        assert_eq!(number(&window, "Background, hue"), 210.0);
        window.key(Key::ArrowUp);
        assert_eq!(number(&window, "Background, hue"), 211.0, "its own key");
    }

    #[test]
    fn passing_through_the_controls_changes_no_colour() {
        let mut window = Window::open(&two_themes());
        // A colour none of whose numbers is whole.
        focus_on(&mut window, "Text, hex colour");
        retype(&mut window, "#4a7b9d");
        let before = theme(&window, "mine").clone();

        editor_stops(&mut window);

        assert_eq!(theme(&window, "mine"), &before);
    }

    // ── Saving ───────────────────────────────────────────────────────

    /// Apply, OK and the close prompt's Save must each leave the file alone,
    /// say `status` and focus `control`.
    fn assert_blocked(window: &mut Window, status: &str, control: &str) {
        let file = window.saved();
        for button in ["Apply", "OK", "Save"] {
            window.modal.set_active_tab(SettingsTab::Font);
            window.settle();
            if button == "Save" {
                assert!(!window.modal.request_close(), "closing asks");
                window.settle();
            }
            window.activate(button);

            assert!(window.modal.is_open, "{button}");
            assert_eq!(window.saved(), file, "{button}");
            assert!(window.shows(status), "{button}");
            assert_eq!(focused(window), control, "{button}");
        }
    }

    #[test]
    fn a_colour_that_is_refused_blocks_saving_until_it_is_fixed() {
        let mut window = Window::open(&two_themes());
        choose_color(&mut window, "Red");
        tab_to(&mut window, "Red, hex colour");
        retype(&mut window, "red");
        assert!(window.shows("Write a colour as \"#rrggbb\"."));
        assert!(window.modal.has_unsaved_changes(), "the text would be lost");
        // Elsewhere in the editor, so that blocking has to come back.
        choose_color(&mut window, "Blue");
        arrow_to(&mut window, |name| name.ends_with(", edit"), "other, edit");
        window.key(Key::Enter);

        let status = "Not saved. Theme \"mine\": Red: Write a colour as \"#rrggbb\".";
        assert_blocked(&mut window, status, "Red, hex colour");

        retype(&mut window, "#ff0000");
        assert!(!window.shows(status));
        window.activate("Apply");
        let saved = config::load_config(Some(&window.path)).expect("loads");
        assert_eq!(
            saved.custom_themes.get("mine").expect("mine").ansi[1],
            hex("#ff0000")
        );
    }

    #[test]
    fn a_name_that_is_refused_blocks_saving_until_it_is_fixed() {
        let mut window = Window::open(&two_themes());
        focus_on(&mut window, "Theme name");
        retype(&mut window, "");
        assert!(
            window.shows("A name must not be empty or only spaces. It is still called \"mine\".")
        );

        let status = "Not saved. Theme \"mine\": A name must not be empty or only spaces.";
        assert_blocked(&mut window, status, "Theme name");

        type_text(&mut window, "new");
        assert!(!window.shows(status));
        window.activate("Apply");
        let saved = config::load_config(Some(&window.path)).expect("loads");
        assert_eq!(saved.theme.dark_name, "new");
        assert!(saved.custom_themes.get("new").is_some());
    }

    #[test]
    fn an_untouched_name_that_breaks_a_rule_does_not_block() {
        let toml = two_themes().replace("custom_themes.other]", "custom_themes.Nord]");
        let mut window = Window::open(&toml);
        arrow_to(&mut window, |name| name.ends_with(", edit"), "Nord, edit");
        window.key(Key::Enter);
        assert!(!window.modal.has_unsaved_changes());

        window.activate("Apply");

        assert!(window.shows("Settings applied."));
    }

    #[test]
    fn the_presets_and_theme_messages_do_not_clear_each_other() {
        let toml = format!("{}[presets.work]\n", two_themes());
        let mut window = Window::open(&toml);
        focus_on(&mut window, "Text, hex colour");
        retype(&mut window, "bad");
        window.modal.set_active_tab(SettingsTab::Presets);
        window.settle();
        let name_box = box_called(&window, "Name:");
        let request = ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: name_box,
            data: None,
        };
        window.frame(vec![Event::AccessKitActionRequest(request)]);
        window.settle();
        retype(&mut window, "");

        let preset = "Not saved. Preset \"work\": A name must not be empty or only spaces.";
        window.activate("Apply");
        assert!(window.shows(preset), "the first reported");

        type_text(&mut window, "work");
        window.activate("Apply");
        let theme = "Not saved. Theme \"mine\": Text: Write a colour as \"#rrggbb\".";
        assert!(window.shows(theme));
        assert!(window.shows("Your themes"), "on the Theme tab");
        window.modal.set_active_tab(SettingsTab::Presets);
        window.settle();
        assert!(window.shows(theme), "kept by the Presets tab");
    }

    #[test]
    fn reset_and_reload_drop_the_text_in_the_boxes() {
        for reload in [false, true] {
            let mut window = Window::open(&two_themes());
            focus_on(&mut window, "Text, hex colour");
            retype(&mut window, "bad");
            window.activate("Apply");
            assert!(window.shows("Write a colour as \"#rrggbb\"."));

            if reload {
                let loaded = config::load_config(Some(&window.path)).expect("loads");
                window.modal.sync_from_config(&loaded);
                window.settle();
                assert!(!window.modal.has_unsaved_changes());
            } else {
                window.activate("Reset to Defaults");
                assert!(themes_of(&window).is_empty());
            }

            window.activate("Apply");
            assert!(window.shows("Settings applied."), "{reload}");
            assert!(!window.shows("Write a colour as \"#rrggbb\"."), "{reload}");
            assert!(
                !window.shows("Not saved. Theme \"mine\": Text: Write a colour as \"#rrggbb\".")
            );
        }
    }

    // ── Preview ──────────────────────────────────────────────────────

    #[test]
    fn an_edit_of_the_theme_in_use_is_previewed_and_cancel_takes_it_back() {
        let mut window = Window::open(&two_themes());
        choose_color(&mut window, "Background");
        tab_to(&mut window, "Background, hex colour");
        retype(&mut window, "#abcdef");
        assert_eq!(previewed(&window), (hex("#abcdef"), PreviewTrigger::Edit));

        assert!(!window.modal.request_close());
        window.settle();
        window.activate("Discard");

        assert_eq!(previewed(&window), (hex("#204060"), PreviewTrigger::Revert));
        assert_eq!(window.saved(), two_themes());
    }

    #[test]
    fn a_slider_dragged_to_nothing_and_back_keeps_the_hue() {
        let mut window = Window::open(&two_themes());
        choose_color(&mut window, "Background");
        let slider = window.bounds(window.control("Background, saturation slider"));
        let hue = number(&window, "Background, hue");
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let start = slider.center();
        let left = egui::pos2(slider.left() - 50.0, start.y);
        window.frame(vec![Event::PointerMoved(start), button(start, true)]);
        window.frame(vec![Event::PointerMoved(left)]);
        window.settle();
        assert_eq!(number(&window, "Background, saturation"), 0.0);
        assert_eq!(number(&window, "Background, hue"), hue);
        let grey = theme(&window, "mine").background.rgb();
        assert!(grey.0 == grey.1 && grey.1 == grey.2, "{grey:?}");
        assert_eq!(
            previewed(&window).0,
            theme(&window, "mine").background,
            "shown as it is dragged"
        );

        window.frame(vec![Event::PointerMoved(start)]);
        window.frame(vec![button(start, false)]);
        window.settle();

        assert_eq!(number(&window, "Background, hue"), hue);
        assert!(number(&window, "Background, saturation") > 0.0);
        let (red, _, blue) = theme(&window, "mine").background.rgb();
        assert!(blue > red, "blue again");
    }

    #[test]
    fn the_editor_points_at_no_theme() {
        let mut window = Window::open(&two_themes());
        window.hover_row(0, "Dracula");
        let pointed = previewed(&window).0;
        assert_ne!(pointed, hex("#204060"), "setup: Dracula is previewed");

        window.hover(window.bounds(window.control("other, edit")).center());
        assert_eq!(previewed(&window).0, hex("#204060"));
        window.hover_row(0, "Dracula");
        focus_on(&mut window, "Theme name");
        window.hover(window.bounds(window.control("Delete")).center());
        assert_eq!(previewed(&window).0, hex("#204060"));
        focus_on(&mut window, "other, edit");
        window.key(Key::Enter);
        assert_eq!(previewed(&window).0, hex("#204060"), "editing is not using");
    }

    // ── The other buttons ────────────────────────────────────────────

    #[test]
    fn a_copy_is_put_in_the_list_it_was_taken_from() {
        let mut window = Window::open("[theme]\nname = \"nord\"\n");

        window.activate("Copy the light theme");
        assert_eq!(window.theme().light_name, "Catppuccin Latte copy");
        assert_eq!(
            window.theme().name.as_deref(),
            Some("nord"),
            "not the dark list"
        );

        window.activate(DARK_COPY);
        assert_eq!(window.theme().dark_name, "Nord copy");
        assert_eq!(window.theme().name, None);
        assert_eq!(window.theme().effective_dark_name(), "Nord copy");

        window.activate("Duplicate");
        assert!(themes_of(&window).get("Nord copy copy").is_some());
        assert_eq!(window.theme().dark_name, "Nord copy", "not put in use");
        assert_eq!(focused(&window), "Theme name");
        assert!(!window.actions.contains(&SettingsAction::Applied));
    }

    #[test]
    fn the_theme_chosen_in_the_edit_list_is_the_one_edited() {
        let mut window = Window::open(&two_themes());
        let before = theme(&window, "mine").clone();

        arrow_to(&mut window, |name| name.ends_with(", edit"), "other, edit");
        window.key(Key::Enter);
        focus_on(&mut window, "Text, hex colour");
        retype(&mut window, "#123456");

        assert_eq!(theme(&window, "other").foreground, hex("#123456"));
        assert_eq!(theme(&window, "mine"), &before);
        assert_eq!(window.theme().dark_name, "mine", "editing is not using");
    }

    #[test]
    fn deleting_one_of_several_themes_keeps_the_focus_on_delete() {
        let mut window = Window::open(&two_themes());
        arrow_to(&mut window, |name| name.ends_with(", edit"), "other, edit");
        window.key(Key::Enter);
        tab_to(&mut window, "Delete");

        window.key(Key::Enter);

        assert_eq!(themes_of(&window).names().collect::<Vec<_>>(), ["mine"]);
        assert_eq!(focused(&window), "Delete");
    }

    #[test]
    fn deleting_the_last_theme_gives_the_focus_to_the_first_copy_button() {
        let toml = two_themes()
            .replace("dark_name = \"mine\"", "dark_name = \"nord\"")
            .replace("custom_themes.other]", "custom_themes.mine2]");
        let mut window = Window::open(&toml);
        window.size = egui::vec2(900.0, 320.0);
        window.settle();
        let view = window.painted("Theme Mode:", 0).clip.y_range();
        tab_to(&mut window, "Delete");
        window.key(Key::Enter);
        assert_eq!(focused(&window), "Delete", "one is left");

        window.key(Key::Enter);

        assert!(themes_of(&window).is_empty());
        assert_eq!(focused(&window), DARK_COPY);
        let bounds = window.bounds(window.focus());
        assert!(
            bounds.top() >= view.min - 0.5 && bounds.bottom() <= view.max + 0.5,
            "{bounds:?} {view:?}"
        );
    }

    #[test]
    fn the_sample_and_each_colour_swatch_are_outlined() {
        let window = Window::open(&two_themes());
        let line = window
            .ctx
            .global_style()
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color;
        let outlined =
            |rect: &egui::epaint::RectShape| rect.stroke.color == line && rect.stroke.width > 0.0;

        let swatches: Vec<_> = window
            .rects
            .iter()
            .filter(|rect| rect.rect.size() == egui::vec2(14.0, 14.0))
            .collect();
        assert_eq!(swatches.len(), 22);
        assert!(swatches.iter().all(|swatch| outlined(swatch)));

        // The background of `mine`, on the sample alone at this width.
        let sample: Vec<_> = window
            .rects
            .iter()
            .filter(|rect| {
                rect.fill == Color32::from_rgb(0x20, 0x40, 0x60)
                    && (rect.rect.width() - SAMPLE_WIDTH).abs() < 0.5
            })
            .collect();
        assert_eq!(sample.len(), 1);
        assert!(outlined(sample[0]));
    }

    // ── Layout ───────────────────────────────────────────────────────

    #[test]
    fn each_focused_control_is_scrolled_into_view() {
        let mut window = Window::open(&two_themes());
        window.size = egui::vec2(900.0, 320.0);
        window.settle();
        let view = window.painted("Theme Mode:", 0).clip.y_range();
        choose_color(&mut window, "Cursor");
        tab_to(&mut window, "Cursor, choose automatically");
        window.key(Key::Space);

        tab_to(&mut window, DARK_COPY);
        let mut stops = 0;
        while focused(&window) != "Reset to Defaults" {
            stops += 1;
            let bounds = window.bounds(window.focus());
            assert!(
                bounds.top() >= view.min - 0.5 && bounds.bottom() <= view.max + 0.5,
                "{}: {bounds:?} {view:?}",
                focused(&window)
            );
            window.key(Key::Tab);
        }
        assert_eq!(stops, 15);

        // A box that blocks saving is brought into view too.
        focus_on(&mut window, "Cursor, hex colour");
        retype(&mut window, "bad");
        focus_on(&mut window, "Auto (follow OS)");
        window.activate("Apply");
        let bounds = window.bounds(window.focus());
        assert_eq!(focused(&window), "Cursor, hex colour");
        assert!(bounds.top() >= view.min - 0.5 && bounds.bottom() <= view.max + 0.5);
    }

    #[test]
    fn a_read_only_config_has_no_editor_and_still_lists_the_themes() {
        let toml = format!("managed_by = \"nix\"\n{}", two_themes());
        let window = Window::open(&toml);

        assert!(window.shows("mine (custom)"));
        assert!(!window.shows("Your themes"));
        assert!(!control_names(&window).contains(&DARK_COPY.to_owned()));
    }

    #[test]
    fn a_long_theme_name_stays_inside_the_window() {
        let long = "long".repeat(80);
        let toml = two_themes().replace("mine", &long);
        let mut window = Window::open(&toml);
        focus_on(&mut window, "Theme name");
        retype(&mut window, "nord");
        window.activate("Delete");

        let width = window.size.x;
        let tree = window.tree.as_ref().expect("an accessibility tree");
        let controls: Vec<NodeId> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.supports_action(Action::Focus))
            .map(|(id, _)| *id)
            .collect();
        // The tab bar scrolls sideways, so only what is below it is meant.
        let below = window.painted("Theme Mode:", 0).clip.top();
        for id in controls {
            let bounds = window.bounds(id);
            if bounds.top() < below {
                continue;
            }
            assert!(bounds.right() <= width, "{bounds:?}");
        }
        let messages: Vec<_> = window
            .painted
            .iter()
            .filter(|painted| {
                painted.text.starts_with("Not deleted.")
                    || painted.text.starts_with("A built-in theme")
            })
            .collect();
        assert_eq!(messages.len(), 2);
        for message in messages {
            assert!(message.place.right() <= width, "{:?}", message.place);
        }
    }

    // ── The sample ───────────────────────────────────────────────────

    #[test]
    fn the_sample_paints_all_22_colours() {
        let mut theme = CustomTheme {
            foreground: ThemeColor::new(1, 0, 0),
            background: ThemeColor::new(2, 0, 0),
            ansi: [ThemeColor::new(0, 0, 0); 16],
            cursor: Some(ThemeColor::new(3, 0, 0)),
            cursor_text: Some(ThemeColor::new(4, 0, 0)),
            selection_bg: Some(ThemeColor::new(5, 0, 0)),
            selection_fg: Some(ThemeColor::new(6, 0, 0)),
        };
        for (level, color) in (7_u8..).zip(theme.ansi.iter_mut()) {
            *color = ThemeColor::new(level, 0, 0);
        }
        let mut custom = CustomThemesConfig::default();
        custom.set("mine".to_owned(), theme);
        let palette = custom.resolve("mine").expect("mine");

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            show_sample(ui, &palette);
        });
        let mut painted = BTreeSet::new();
        for clipped in std::mem::take(&mut output.shapes) {
            colors_of(&clipped.shape, &mut painted);
        }
        output.drop_without_applying_deltas();

        for slot in ColorSlot::ALL {
            let (red, green, blue) = slot.color(&palette).rgb();
            assert!(
                painted.contains(&<[u8; 3]>::from((red, green, blue))),
                "{slot:?}"
            );
        }
    }

    fn colors_of(shape: &egui::Shape, painted: &mut BTreeSet<[u8; 3]>) {
        let mut add = |color: Color32| painted.insert([color.r(), color.g(), color.b()]);
        match shape {
            egui::Shape::Rect(rect) => {
                add(rect.fill);
            }
            egui::Shape::Text(text) => {
                for section in &text.galley.job.sections {
                    add(section.format.color);
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    colors_of(shape, painted);
                }
            }
            _ => {}
        }
    }

    // ── Ids that follow nothing drawn before ─────────────────────────

    /// The editor on the background of `mine`, its hex box refused.
    fn refused_background() -> Window {
        let mut window = Window::open(&two_themes());
        choose_color(&mut window, "Background");
        focus_on(&mut window, "Background, hex colour");
        retype(&mut window, "bad");
        assert!(window.shows("Write a colour as \"#rrggbb\"."), "setup");
        window
    }

    fn hex_text(window: &Window) -> String {
        window
            .node(window.control("Background, hex colour"))
            .value()
            .expect("a text")
            .to_owned()
    }

    /// The hex box shows the colour of the theme again, and nothing is wrong.
    fn assert_put_right(window: &Window) {
        assert_eq!(
            hex_text(window),
            theme(window, "mine").background.to_string()
        );
        assert!(!window.shows("Write a colour as \"#rrggbb\"."));
    }

    #[test]
    fn keys_on_a_slider_stay_on_it_as_a_refused_text_is_put_right() {
        let mut window = refused_background();
        focus_on(&mut window, "Background, hue slider");
        let saturation = number(&window, "Background, saturation");

        for _ in 0..6 {
            window.key(Key::ArrowRight);
            assert_eq!(focused(&window), "Background, hue slider");
        }

        assert_eq!(number(&window, "Background, hue"), 216.0);
        assert_eq!(number(&window, "Background, saturation"), saturation);
        assert_put_right(&window);
    }

    #[test]
    fn a_number_typed_after_a_refused_text_is_the_one_typed_into() {
        let mut window = refused_background();
        focus_on(&mut window, "Background, hue");
        let saturation = number(&window, "Background, saturation");

        retype(&mut window, "120");

        assert_eq!(focused(&window), "Background, hue");
        assert_eq!(number(&window, "Background, hue"), 120.0);
        assert_eq!(number(&window, "Background, saturation"), saturation);
        assert_put_right(&window);
    }

    #[test]
    fn a_drag_goes_on_with_its_slider_as_a_refused_text_is_put_right() {
        let mut window = refused_background();
        let slider = window.bounds(window.control("Background, hue slider"));
        let saturation = number(&window, "Background, saturation");
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let at = |part: f32| {
            egui::pos2(
                slider.width().mul_add(part, slider.left()),
                slider.center().y,
            )
        };
        window.frame(vec![Event::PointerMoved(at(0.1))]);
        window.frame(vec![button(at(0.1), true)]);

        let mut hues = Vec::new();
        for part in [0.3, 0.6, 0.9] {
            window.frame(vec![Event::PointerMoved(at(part))]);
            window.settle();
            hues.push(number(&window, "Background, hue"));
        }
        window.frame(vec![button(at(0.9), false)]);

        assert!(hues[0] < hues[1] && hues[1] < hues[2], "{hues:?}");
        assert_eq!(number(&window, "Background, saturation"), saturation);
        assert_put_right(&window);
    }

    #[test]
    fn a_message_coming_or_going_moves_no_control_to_a_new_id() {
        let mut window = Window::open(&two_themes());
        let watched = [
            DARK_COPY,
            "Duplicate",
            "Delete",
            "mine, edit",
            "other, edit",
            "Text, #eeeeee",
            "Background, #204060",
        ];
        let ids = |window: &Window| watched.map(|name| window.control(name));
        let first = ids(&window);

        // The delete refusal, under the buttons.
        window.activate("Delete");
        assert!(window.shows("Not deleted. \"mine\" is used by the dark theme."));
        assert_eq!(ids(&window), first);

        // The name problem, above the colours.
        focus_on(&mut window, "Theme name");
        retype(&mut window, "nord");
        assert!(window.shows("A built-in theme has this name. It is still called \"mine\"."));
        assert_eq!(ids(&window), first);

        // A colour with a checkbox of its own, and one without.
        for color in ["Cursor", "Text"] {
            choose_color(&mut window, color);
            assert_eq!(ids(&window), first, "{color}");
        }
    }

    #[test]
    fn losing_every_custom_theme_to_a_reload_leaves_the_focus_on_a_copy_button() {
        let mut window = Window::open(&two_themes());
        focus_on(&mut window, "mine, edit");

        window.modal.sync_from_config(&config::Config::default());
        window.settle();

        assert_eq!(focused(&window), DARK_COPY);
    }

    #[test]
    fn the_editors_lists_take_nothing_while_the_close_prompt_asks() {
        let mut window = Window::open(&two_themes());
        focus_on(&mut window, "Theme name");
        retype(&mut window, "renamed");
        focus_on(&mut window, "Text, #eeeeee");
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        let row = window.focus();

        window.key(Key::ArrowDown);
        window.key(Key::Enter);
        window.activate("other, edit");

        assert_eq!(window.focus(), row);
        assert_eq!(
            window.node(row).toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        assert_eq!(
            window.node(window.control("renamed, edit")).toggled(),
            Some(egui::accesskit::Toggled::True)
        );
    }

    #[test]
    fn a_preview_on_its_way_out_does_not_come_back_with_a_name() {
        let mut window = Window::open(&two_themes());
        let row = window.control("other (custom), dark theme");
        window.hover(window.bounds(row).center());
        assert_eq!(window.modal.theme_pointed(), Some("other"));
        arrow_to(&mut window, |name| name.ends_with(", edit"), "other, edit");
        window.key(Key::Enter);
        focus_on(&mut window, "Nord, dark theme");
        window.hover(window.bounds(row).center() + egui::vec2(1.0, 0.0));
        assert_eq!(window.modal.theme_pointed(), Some("other"), "setup");
        // The focus leaves the lists for the name box, so the preview is due
        // to end.
        let request = ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: window.control("Theme name"),
            data: None,
        };
        window.frame(vec![Event::AccessKitActionRequest(request)]);
        window.frame(Vec::new());
        assert_eq!(window.modal.theme_pointed(), Some("other"), "not yet");

        // Renamed, and back, before it has ended.
        window.frame(vec![Event::Text("x".to_owned())]);
        window.frame(Vec::new());

        assert_eq!(window.modal.theme_pointed(), None);
    }
}
