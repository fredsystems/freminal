// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What is pressed behind the prompt about unsaved changes, judged by what the
//! prompt's Save leaves in the file.

use egui::accesskit::{Action, ActionRequest, NodeId, Role, TreeId};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use freminal_common::config_reference::SettingsTab;
use freminal_common::layout::LayoutSummary;

use super::{ChromeIcon, SettingsAction};
use crate::gui::settings_theme::tests::{Painted, Window};

/// What a user does to a control.
#[derive(Debug, Clone, Copy)]
enum Deed {
    Click,
    /// Press it and move right.
    Drag,
    /// With the focus on it.
    Key(Key),
    /// With the focus on it, replace its text, which an empty one removes.
    Type(&'static str),
    /// Open its list and take the entry of this name.
    Pick(&'static str),
}

/// When it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Never,
    BehindThePrompt,
    BeforeThePrompt,
}

#[derive(Debug, Clone, Copy)]
struct Case<'a> {
    tab: SettingsTab,
    /// What assistive technology calls the control. The topmost is meant where
    /// several are called that.
    control: &'a str,
    deed: Deed,
}

/// What is left once the prompt's Save was chosen.
#[derive(Debug, PartialEq)]
struct Left {
    file: String,
    deleted_layouts: Vec<SettingsAction>,
}

/// Two themes in use nowhere, `mine` with a cursor colour of its own, a preset,
/// a pattern and a shortcut.
fn config() -> String {
    let ansi = ["\"#808080\""; 16].join(", ");
    let theme = |name: &str| {
        format!(
            "[custom_themes.{name}]\nforeground = \"#eeeeee\"\nbackground = \"#204060\"\n\
             ansi = [{ansi}]\ncursor = \"#306090\"\n"
        )
    };
    format!(
        "{}{}[presets.work]\nshell = \"/bin/b\"\ncommand = \"run me\"\n\
         dark_theme = \"nord\"\nlight_theme = \"nord\"\nbell = \"audio\"\nligatures = true\n\
         [presets.work.env]\nEDITOR = \"vi\"\n\
         [paste_guard]\npattern_list = [\"sudo\", \"curl\"]\n",
        theme("mine"),
        theme("other"),
    )
}

/// The control called `name`, the topmost if there are several.
fn control(window: &Window, name: &str) -> NodeId {
    let tree = window.tree.as_ref().expect("an accessibility tree");
    // A box has no name of its own, but a text beside it that names it.
    let naming: Vec<NodeId> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Label && node.value() == Some(name))
        .map(|(id, _)| *id)
        .collect();
    tree.nodes
        .iter()
        .filter(|(_, node)| {
            node.label() == Some(name) || node.labelled_by().iter().any(|id| naming.contains(id))
        })
        .filter(|(_, node)| node.bounds().is_some())
        .map(|(id, _)| *id)
        .min_by(|a, b| window.bounds(*a).top().total_cmp(&window.bounds(*b).top()))
        .unwrap_or_else(|| panic!("nothing is called {name:?}"))
}

fn focus_on(window: &mut Window, id: NodeId) {
    window.frame(vec![Event::AccessKitActionRequest(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: id,
        data: None,
    })]);
    window.settle();
    assert_eq!(window.focus(), id, "it takes the focus");
}

fn drag(window: &mut Window, from: Pos2) {
    let to = from + vec2(30.0, 0.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    window.frame(vec![Event::PointerMoved(from)]);
    window.frame(vec![button(from, true)]);
    window.frame(vec![Event::PointerMoved(from + vec2(15.0, 0.0))]);
    window.frame(vec![Event::PointerMoved(to)]);
    window.frame(vec![button(to, false)]);
    window.settle();
}

fn act(window: &mut Window, id: NodeId, deed: Deed) {
    match deed {
        Deed::Click => window.click(window.bounds(id).center()),
        Deed::Drag => drag(window, window.bounds(id).center()),
        Deed::Key(key) => window.key(key),
        Deed::Type(text) => {
            window.key_with(Key::A, Modifiers::COMMAND);
            if text.is_empty() {
                window.key(Key::Backspace);
            } else {
                window.frame(vec![Event::Text(text.to_owned())]);
                window.settle();
            }
        }
        Deed::Pick(entry) => {
            window.click(window.bounds(id).center());
            let entry = control(window, entry);
            window.click(window.bounds(entry).center());
        }
    }
}

/// Settings on the tab of `case`, with a change that is not saved and the focus
/// where `case` needs it.
fn open(case: Case<'_>) -> (Window, NodeId) {
    let mut window = Window::open(&config());
    // Room for every control of a tab, with none under the prompt.
    window.size = vec2(2400.0, 5000.0);
    window.modal.set_active_tab(case.tab);
    window.modal.discovered_layouts = vec![LayoutSummary {
        path: std::path::PathBuf::from("/layouts/work.toml"),
        name: "work".to_owned(),
        description: None,
    }];
    window.modal.draft.bell.mode = freminal_common::config::BellMode::None;
    window.settle();
    if case.tab == SettingsTab::Theme {
        let row = control(&window, "Cursor, #306090");
        window.click(window.bounds(row).center());
    }
    let id = control(&window, case.control);
    if matches!(case.deed, Deed::Key(_) | Deed::Type(_)) {
        focus_on(&mut window, id);
    }
    (window, id)
}

/// The texts of `before` that are not painted in the same place any more.
fn gone(before: &[Painted], window: &Window) -> Vec<String> {
    before
        .iter()
        // An empty text has no place to compare.
        .filter(|old| !old.text.is_empty() && !window.painted.contains(old))
        .map(|old| old.text.clone())
        .collect()
}

/// Do the deed of `case`, save through the prompt, and say what is left, and
/// which texts the deed changed.
fn left(case: Case<'_>, when: When) -> (Left, Vec<String>) {
    let (mut window, id) = open(case);
    if when == When::BeforeThePrompt {
        act(&mut window, id, case.deed);
    }
    assert!(!window.modal.request_close(), "{case:?}: closing asks");
    window.settle();
    assert!(window.is_asking(), "{case:?}: the prompt is up");
    let changed = if when == When::BehindThePrompt {
        let before = window.painted.clone();
        act(&mut window, id, case.deed);
        assert!(window.is_asking(), "{case:?}: the prompt is still up");
        if matches!(case.deed, Deed::Key(_) | Deed::Type(_)) {
            assert_eq!(window.focus(), id, "{case:?}: it keeps the focus");
        }
        gone(&before, &window)
    } else {
        Vec::new()
    };
    window.answer("Save");
    assert!(!window.modal.is_open, "{case:?}: it was saved");
    let deleted_layouts = window
        .actions
        .iter()
        .filter(|action| matches!(action, SettingsAction::DeleteLayout(_)))
        .cloned()
        .collect();
    let file = window.saved();
    (
        Left {
            file,
            deleted_layouts,
        },
        changed,
    )
}

/// What `case` did wrong, if anything.
fn fault(case: Case<'_>) -> Option<String> {
    let (untouched, _) = left(case, When::Never);
    assert!(untouched.file.contains("[custom_themes.mine]"), "{case:?}");
    assert!(untouched.file.contains("[presets.work]"), "{case:?}");
    let (free, _) = left(case, When::BeforeThePrompt);
    assert_ne!(free, untouched, "{case:?}: it does something by itself");

    let (behind, changed) = left(case, When::BehindThePrompt);
    if behind != untouched {
        return Some(format!("{case:?}: saved"));
    }
    (!changed.is_empty()).then(|| format!("{case:?}: changed {changed:?}"))
}

fn assert_nothing_is_done(cases: &[Case<'_>]) {
    let faults: Vec<String> = cases.iter().copied().filter_map(fault).collect();
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

fn by_pointer_and_key(tab: SettingsTab, control: &str) -> [Case<'_>; 2] {
    [Deed::Click, Deed::Key(Key::Enter)].map(|deed| Case { tab, control, deed })
}

/// The buttons of the custom themes. Delete would lose a theme.
#[test]
fn no_theme_button_pressed_behind_the_prompt_is_in_what_its_save_writes() {
    let cases: Vec<Case<'_>> = [
        "Delete",
        "Duplicate",
        "Copy the light theme",
        "Copy the dark theme",
    ]
    .into_iter()
    .flat_map(|name| by_pointer_and_key(SettingsTab::Theme, name))
    .collect();
    assert_nothing_is_done(&cases);
}

/// Every control that changes the theme being edited.
#[test]
fn no_theme_edited_behind_the_prompt_is_in_what_its_save_writes() {
    let automatic = "Cursor, choose automatically";
    let cases = [
        ("Theme name", Deed::Type("renamed")),
        (automatic, Deed::Click),
        (automatic, Deed::Key(Key::Space)),
        ("Cursor, hex colour", Deed::Type("#112233")),
        ("Cursor, hue slider", Deed::Drag),
        ("Cursor, hue slider", Deed::Key(Key::ArrowRight)),
        ("Cursor, saturation slider", Deed::Drag),
        ("Cursor, value slider", Deed::Drag),
        ("Cursor, hue", Deed::Drag),
        ("Cursor, hue", Deed::Key(Key::ArrowUp)),
    ]
    .map(|(control, deed)| Case {
        tab: SettingsTab::Theme,
        control,
        deed,
    });
    assert_nothing_is_done(&cases);
}

/// Every control that changes the preset being edited, and its buttons.
#[test]
fn no_preset_edited_behind_the_prompt_is_in_what_its_save_writes() {
    let global = "Use the global setting";
    let cases = [
        ("Name:", Deed::Type("renamed")),
        ("Shell:", Deed::Type("")),
        ("Command:", Deed::Type("")),
        ("Command:", Deed::Type("s")),
        ("Variable", Deed::Type("s")),
        ("Value", Deed::Type("")),
        ("Dark theme:", Deed::Pick(global)),
        ("Light theme:", Deed::Pick(global)),
        ("Bell:", Deed::Pick(global)),
        ("Ligatures:", Deed::Pick(global)),
        ("Delete", Deed::Key(Key::Enter)),
        ("Duplicate", Deed::Key(Key::Enter)),
        ("Add", Deed::Key(Key::Enter)),
        ("Remove", Deed::Key(Key::Enter)),
    ]
    .map(|(control, deed)| Case {
        tab: SettingsTab::Presets,
        control,
        deed,
    });
    assert_nothing_is_done(&cases);
}

/// Typing behind the prompt leaves a box as it was, with what was selected.
#[test]
fn a_box_typed_in_behind_the_prompt_keeps_its_selection() {
    for (tab, name) in [
        (SettingsTab::Theme, "Theme name"),
        (SettingsTab::Presets, "Name:"),
    ] {
        let (mut window, id) = open(Case {
            tab,
            control: name,
            deed: Deed::Type(""),
        });
        window.key_with(Key::A, Modifiers::COMMAND);
        assert!(!window.modal.request_close(), "closing asks");
        window.settle();
        window.frame(vec![Event::Text("z".to_owned())]);
        window.settle();
        window.answer("Cancel");
        assert_eq!(window.focus(), id, "{name}: it keeps the focus");

        window.frame(vec![Event::Text("Q".to_owned())]);
        window.settle();

        let draft = &window.modal.draft;
        let named = match tab {
            SettingsTab::Theme => draft.custom_themes.get("Q").is_some(),
            _ => draft.presets.get("Q").is_some(),
        };
        assert!(named, "{name}: all of the old name was still selected");
    }
}

/// Reset to Defaults takes every preset and custom theme with it, and is there
/// on every tab.
#[test]
fn a_reset_behind_the_prompt_is_not_in_what_its_save_writes() {
    let cases: Vec<Case<'_>> = [SettingsTab::Font, SettingsTab::Theme, SettingsTab::Presets]
        .into_iter()
        .flat_map(|tab| by_pointer_and_key(tab, "Reset to Defaults"))
        .collect();
    assert_nothing_is_done(&cases);
}

/// The buttons of other tabs that take something away.
#[test]
fn nothing_is_removed_behind_the_prompt_on_another_tab() {
    let remove = ChromeIcon::Minus.glyph();
    let cases: Vec<Case<'_>> = [
        (SettingsTab::Keybindings, "X"),
        (SettingsTab::Security, remove.as_str()),
        (SettingsTab::Startup, "Delete"),
    ]
    .into_iter()
    .flat_map(|(tab, name)| by_pointer_and_key(tab, name))
    .collect();
    assert_nothing_is_done(&cases);
}

/// Cancelling the prompt gives the buttons back.
#[test]
fn a_theme_can_be_deleted_again_once_the_prompt_is_gone() {
    let (mut window, _) = open(Case {
        tab: SettingsTab::Theme,
        control: "Delete",
        deed: Deed::Click,
    });
    assert!(!window.modal.request_close(), "closing asks");
    window.settle();
    window.answer("Cancel");

    window.activate("Delete");

    let themes = &window.modal.draft.custom_themes;
    assert_eq!(themes.names().collect::<Vec<_>>(), ["other"]);
}
