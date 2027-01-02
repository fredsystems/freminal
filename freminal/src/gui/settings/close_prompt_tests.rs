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

/// Select all of a name, do `behind` while the prompt asks, cancel it and type
/// "Q". Says what the theme or the preset is called then.
fn renamed_after(tab: SettingsTab, behind: impl Fn(NodeId) -> Event) -> String {
    let (name, called) = match tab {
        SettingsTab::Theme => ("Theme name", "mine"),
        _ => ("Name:", "work"),
    };
    let (mut window, id) = open(Case {
        tab,
        control: name,
        deed: Deed::Type(""),
    });
    window.key_with(Key::A, Modifiers::COMMAND);
    assert!(!window.modal.request_close(), "closing asks");
    window.settle();
    let names = |window: &Window| -> Vec<String> {
        let draft = &window.modal.draft;
        match tab {
            SettingsTab::Theme => draft.custom_themes.names().map(str::to_owned).collect(),
            _ => draft
                .presets
                .iter()
                .map(|(name, _)| name.to_owned())
                .collect(),
        }
    };
    let before = names(&window);
    assert!(before.contains(&called.to_owned()), "setup: {before:?}");

    window.frame(vec![behind(id)]);
    window.settle();
    assert_eq!(names(&window), before, "{tab:?}: nothing is renamed");
    window.answer("Cancel");
    assert_eq!(window.focus(), id, "{tab:?}: it keeps the focus");
    assert_eq!(names(&window), before, "{tab:?}: nothing is renamed");

    window.frame(vec![Event::Text("Q".to_owned())]);
    window.settle();
    let now = names(&window);
    now.into_iter()
        .find(|name| !before.contains(name))
        .expect("it has a new name")
}

fn pressed(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

const NAMED: [(SettingsTab, &str); 2] =
    [(SettingsTab::Theme, "mine"), (SettingsTab::Presets, "work")];

/// Whatever is typed behind the prompt, what was selected still is, so that the
/// next letter replaces it. Putting in the very text that is there is such an
/// edit too, though the text is the same after it.
#[test]
fn an_edit_behind_the_prompt_ends_no_selection() {
    for (tab, same) in NAMED {
        let replace = |id: NodeId| {
            Event::AccessKitActionRequest(ActionRequest {
                action: Action::ReplaceSelectedText,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: Some(egui::accesskit::ActionData::Value(same.into())),
            })
        };
        let edits: [(&str, &dyn Fn(NodeId) -> Event); 8] = [
            ("the same typed", &|_| Event::Text(same.to_owned())),
            ("the same pasted", &|_| Event::Paste(same.to_owned())),
            ("the same by a screen reader", &replace),
            ("the same by an input method", &|_| {
                Event::Ime(egui::ImeEvent::Commit(same.to_owned()))
            }),
            ("another typed", &|_| Event::Text("z".to_owned())),
            ("cut", &|_| Event::Cut),
            ("Backspace", &|_| pressed(Key::Backspace, Modifiers::NONE)),
            ("Delete", &|_| pressed(Key::Delete, Modifiers::NONE)),
        ];
        for (what, edit) in edits {
            assert_eq!(renamed_after(tab, edit), "Q", "{tab:?}: {what}");
        }
    }
}

/// Select all of the hue, 210, do `behind` while the prompt asks, cancel it and
/// do `then`. Says what the hue is then.
fn hue_after(behind: Event, then: Event) -> f64 {
    let (mut window, id) = open(Case {
        tab: SettingsTab::Theme,
        control: "Cursor, hue",
        deed: Deed::Type(""),
    });
    window.key_with(Key::A, Modifiers::COMMAND);
    assert!(!window.modal.request_close(), "closing asks");
    window.settle();
    let hue = |window: &Window| window.node(id).numeric_value().expect("a number");
    assert!((hue(&window) - 210.0).abs() < 0.5, "setup");

    window.frame(vec![behind]);
    window.settle();
    window.answer("Cancel");
    assert_eq!(window.focus(), id, "it keeps the focus");
    assert!((hue(&window) - 210.0).abs() < 0.5, "it is not changed");

    window.frame(vec![then]);
    window.settle();
    hue(&window).round()
}

/// The number boxes of the theme editor are text boxes too while they are typed
/// in.
#[test]
fn an_edit_behind_the_prompt_ends_no_selection_in_a_number_box() {
    for edit in [
        Event::Text("210".to_owned()),
        Event::Paste("210".to_owned()),
        Event::Text("9".to_owned()),
        // Not a number, so the box would go on showing it.
        Event::Text("x".to_owned()),
        Event::Ime(egui::ImeEvent::Commit("x".to_owned())),
        Event::Cut,
        pressed(Key::Backspace, Modifiers::NONE),
        pressed(Key::Delete, Modifiers::NONE),
        pressed(Key::ArrowUp, Modifiers::NONE),
    ] {
        let what = format!("{edit:?}");
        let hue = hue_after(edit, Event::Text("5".to_owned()));
        assert_eq!(hue, 5.0, "{what}");
    }
}

#[test]
fn the_cursor_still_moves_in_a_number_box_behind_the_prompt() {
    let end = pressed(Key::End, Modifiers::NONE);
    assert_eq!(
        hue_after(end, pressed(Key::Backspace, Modifiers::NONE)),
        21.0
    );
    let home = pressed(Key::Home, Modifiers::NONE);
    assert_eq!(hue_after(home, pressed(Key::Delete, Modifiers::NONE)), 10.0);
}

/// Moving the cursor changes nothing that could be lost, and still works.
#[test]
fn the_cursor_still_moves_behind_the_prompt() {
    for (tab, name) in NAMED {
        let end = renamed_after(tab, |_| pressed(Key::End, Modifiers::NONE));
        assert_eq!(end, format!("{name}Q"), "{tab:?}");
        let home = renamed_after(tab, |_| pressed(Key::Home, Modifiers::NONE));
        assert_eq!(home, format!("Q{name}"), "{tab:?}");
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
