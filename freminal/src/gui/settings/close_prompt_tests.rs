// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What is pressed behind the prompt about unsaved changes, judged by what the
//! prompt's Save leaves in the file.

use egui::accesskit::{Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};
use freminal_common::config_reference::SettingsTab;
use freminal_common::layout::LayoutSummary;

use super::{ChromeIcon, KeyRecordingState, SettingsAction, SettingsModal};
use crate::gui::settings_theme::tests::{Painted, Window, prompt_button};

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
    find(window, name).unwrap_or_else(|| panic!("nothing is called {name:?}"))
}

fn find(window: &Window, name: &str) -> Option<NodeId> {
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
            // Behind the prompt the list does not open.
            let entry = find(window, entry);
            assert_eq!(entry.is_none(), window.is_asking(), "the list");
            if let Some(entry) = entry {
                window.click(window.bounds(entry).center());
            }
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
        assert_eq!(window.focus(), id, "{name}: it has the focus again");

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

// ── Every control of the window ──────────────────────────────────────

/// What a control can change: everything but the previews, which follow the
/// draft.
fn state(window: &Window) -> String {
    let modal = &window.modal;
    let asked: Vec<&SettingsAction> = window
        .actions
        .iter()
        .filter(|action| !matches!(action, SettingsAction::Preview(..)))
        .collect();
    let texts: Vec<&str> = window.painted.iter().map(|old| old.text.as_str()).collect();
    format!(
        "{}\n{:?} {:?} {asked:?} {} {texts:?}\n{}",
        SettingsModal::serialize_for_baseline(&modal.draft),
        modal.active_tab,
        modal.key_recording,
        egui::Popup::is_any_open(&window.ctx),
        window.saved(),
    )
}

/// Settings on `tab` with a change that is not saved, and no control disabled
/// by a setting.
fn open_tab(tab: SettingsTab) -> Window {
    let mut window = Window::open(&format!("{}[cursor]\ntrail = true\n", config()));
    // Room for every control of a tab, with none under the prompt.
    window.size = vec2(2400.0, 9000.0);
    window.modal.set_active_tab(tab);
    window.modal.discovered_layouts = vec![LayoutSummary {
        path: std::path::PathBuf::from("/layouts/work.toml"),
        name: "work".to_owned(),
        description: None,
    }];
    window.modal.draft.bell.mode = freminal_common::config::BellMode::None;
    window.settle();
    window
}

fn ask(window: &mut Window) {
    assert!(!window.modal.request_close(), "closing asks");
    window.settle();
    assert!(window.is_asking(), "the prompt is up");
}

fn prompt_button_of(window: &Window, label: &str) -> NodeId {
    let tree = window.tree.as_ref().expect("an accessibility tree");
    prompt_button(tree, label).expect("the prompt is up")
}

/// Every control of the window, with what to call it in a message.
fn controls(window: &Window) -> Vec<(NodeId, String)> {
    let tree = window.tree.as_ref().expect("an accessibility tree");
    tree.nodes
        .iter()
        .filter(|(_, node)| node.bounds().is_some() && node.role() != Role::Label)
        .filter(|(_, node)| {
            [Action::Click, Action::Focus, Action::SetValue]
                .into_iter()
                .any(|action| node.supports_action(action))
        })
        .map(|(id, node)| {
            let named_by: Vec<_> = node
                .labelled_by()
                .iter()
                .filter_map(|label| window.node(*label).value())
                .collect();
            let name = format!(
                "{:?} {:?} {:?} {named_by:?}",
                node.role(),
                node.label().unwrap_or_default(),
                node.value().unwrap_or_default(),
            );
            (*id, name)
        })
        .collect()
}

/// Everything a user, or assistive technology, can do to a control. Each is the
/// events of a few frames.
fn deeds(window: &Window, id: NodeId) -> Vec<Vec<Vec<Event>>> {
    let request = |action, data| {
        Event::AccessKitActionRequest(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: id,
            data,
        })
    };
    let key = |key, modifiers| {
        [true, false].map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        })
    };
    let at = window.bounds(id).center();
    let to = at + vec2(30.0, 0.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let focused = |keys: &[(Key, Modifiers)]| {
        let mut events = vec![request(Action::Focus, None)];
        events.extend(keys.iter().flat_map(|(name, held)| key(*name, *held)));
        events
    };
    let none = Modifiers::NONE;
    vec![
        vec![
            vec![Event::PointerMoved(at)],
            vec![button(at, true)],
            vec![button(at, false)],
        ],
        vec![
            vec![button(at, true)],
            vec![Event::PointerMoved(to)],
            vec![button(to, false)],
        ],
        vec![vec![request(Action::Click, None)]],
        vec![vec![
            request(Action::Increment, None),
            request(Action::SetValue, Some(ActionData::NumericValue(0.5))),
            request(Action::SetValue, Some(ActionData::Value("z".into()))),
        ]],
        vec![focused(&[(Key::Enter, none)])],
        vec![focused(&[(Key::ArrowUp, none)])],
        vec![focused(&[(Key::ArrowRight, none)])],
        vec![vec![
            request(Action::Focus, None),
            Event::Text("s".to_owned()),
        ]],
        vec![focused(&[
            (Key::A, Modifiers::COMMAND),
            (Key::Backspace, none),
        ])],
    ]
}

/// Do every deed to the control `id` until something changes, and say whether
/// it did.
fn acts(window: &mut Window, id: NodeId) -> bool {
    let before = state(window);
    deeds(window, id).into_iter().any(|deed| {
        for events in deed {
            window.frame(events);
        }
        state(window) != before
    })
}

/// What `control` is one of many of: the rows of a list that one piece of code
/// draws. Each has over fifty, so the first and the last stand for all.
fn kind(tab: SettingsTab, control: &str) -> Option<&'static str> {
    let kinds: &[&str] = match tab {
        SettingsTab::Theme => &[", dark theme\"", ", light theme\""],
        SettingsTab::Keybindings => &["Button \"X\"", "Button "],
        _ => &[],
    };
    kinds.iter().copied().find(|kind| control.contains(kind))
}

/// The controls of `tab` to go through. What is on every tab, which is the tab
/// bar and the bottom row, is gone through on the first.
fn controls_of(tab: SettingsTab, window: &Window) -> Vec<(NodeId, String)> {
    let mut all = controls(window);
    if tab != SettingsTab::Font {
        let shared = controls(&open_tab(SettingsTab::Font));
        all.retain(|control| !shared.contains(control));
    }
    all.sort_by(|a, b| {
        let top = |id| window.bounds(id).top();
        top(a.0).total_cmp(&top(b.0))
    });
    let kinds: Vec<_> = all.iter().map(|(_, name)| kind(tab, name)).collect();
    let mut at = 0;
    all.retain(|_| {
        let this = kinds[at];
        let only = !kinds[..at].contains(&this) || !kinds[at + 1..].contains(&this);
        at += 1;
        this.is_none() || only
    });
    all
}

/// Every control `tab` shows with [`config`] does something by itself, except `idle`, and none
/// does behind the prompt, whose Save then writes what was there.
fn assert_all_held(tab: SettingsTab, idle: &[&str]) {
    let mut window = open_tab(tab);
    let all = controls_of(tab, &window);

    let mut silent = Vec::new();
    for (id, name) in &all {
        if acts(&mut window, *id) {
            window = open_tab(tab);
        } else {
            silent.push(name.as_str());
        }
    }
    silent.sort_unstable();
    assert_eq!(silent, idle, "{tab:?}: what does nothing by itself");

    ask(&mut window);
    let save = window.bounds(prompt_button_of(&window, "Save"));
    let prompt = save
        .union(window.bounds(prompt_button_of(&window, "Cancel")))
        .expand2(vec2(150.0, 100.0));
    for (id, name) in &all {
        let under = prompt.contains(window.bounds(*id).center());
        assert!(!under, "{tab:?}, {name}: the pointer gets the prompt");
    }
    let mut faults = Vec::new();
    for (id, name) in &all {
        if acts(&mut window, *id) {
            faults.push(name.as_str());
            window = open_tab(tab);
            ask(&mut window);
        }
        assert!(window.is_asking(), "{tab:?}, {name}: the prompt is up");
    }
    assert!(
        faults.is_empty(),
        "{tab:?}: acts behind the prompt:\n{}",
        faults.join("\n")
    );
    window.answer("Save");
    assert!(!window.modal.is_open, "{tab:?}: it was saved");

    let mut untouched = open_tab(tab);
    ask(&mut untouched);
    untouched.answer("Save");
    assert_eq!(window.saved(), untouched.saved(), "{tab:?}");
}

#[test]
fn no_control_of_the_font_tab_acts_behind_the_prompt() {
    // The pill of the tab that is shown only passes the focus on, to a number
    // that is then shown as it is edited.
    assert_all_held(SettingsTab::Font, &[]);
}

#[test]
fn no_control_of_the_cursor_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Cursor, &[]);
}

#[test]
fn no_control_of_the_theme_tab_acts_behind_the_prompt() {
    // The mode, and what the editor edits.
    assert_all_held(
        SettingsTab::Theme,
        &[
            "Button \"Dark\" \"\" []",
            "Button \"Text, #eeeeee\" \"\" []",
            "Button \"mine, edit\" \"\" []",
        ],
    );
}

#[test]
fn no_control_of_the_shell_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Shell, &[]);
}

#[test]
fn no_control_of_the_presets_tab_acts_behind_the_prompt() {
    // The preset that is selected.
    assert_all_held(SettingsTab::Presets, &["Button \"work\" \"\" []"]);
}

#[test]
fn no_control_of_the_scrollback_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Scrollback, &[]);
}

#[test]
fn no_control_of_the_logging_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Logging, &[]);
}

#[test]
fn no_control_of_the_ui_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Ui, &[]);
}

#[test]
fn no_control_of_the_tabs_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Tabs, &[]);
}

#[test]
fn no_control_of_the_shell_integration_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::ShellIntegration, &[]);
}

#[test]
fn no_control_of_the_bell_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Bell, &[]);
}

#[test]
fn no_control_of_the_notifications_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Notifications, &[]);
}

#[test]
fn no_control_of_the_security_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Security, &[]);
}

#[test]
fn no_control_of_the_keybindings_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Keybindings, &[]);
}

#[test]
fn no_control_of_the_startup_tab_acts_behind_the_prompt() {
    assert_all_held(SettingsTab::Startup, &[]);
}

// ── What is over the window, or under way, when it begins to ask ─────

fn first(window: &Window, role: Role) -> NodeId {
    controls(window)
        .into_iter()
        .map(|(id, _)| id)
        .find(|id| window.node(*id).role() == role)
        .expect("a control of that kind")
}

/// The entries of an open list are drawn over the window, so the list closes.
#[test]
fn a_list_that_was_open_is_closed_by_the_prompt() {
    let mut window = open_tab(SettingsTab::Logging);
    let list = first(&window, Role::ComboBox);
    window.click(window.bounds(list).center());
    let entry = window.bounds(control(&window, "trace")).center();

    assert!(!window.modal.request_close(), "closing asks");
    // In the very frame the prompt appears.
    window.click(entry);

    assert!(window.is_asking());
    assert!(!window.shows("trace"), "the list is closed");
    assert_eq!(window.modal.draft.logging.level, None);
}

#[test]
fn a_slider_being_dragged_stops_at_the_prompt() {
    let mut window = open_tab(SettingsTab::Font);
    let at = window.bounds(first(&window, Role::Slider)).center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    window.frame(vec![Event::PointerMoved(at)]);
    window.frame(vec![button(true)]);
    window.frame(vec![Event::PointerMoved(at + vec2(10.0, 0.0))]);
    let before = state(&window);
    window.frame(vec![Event::PointerMoved(at + vec2(20.0, 0.0))]);
    assert_ne!(state(&window), before, "it is being dragged");
    let before = SettingsModal::serialize_for_baseline(&window.modal.draft);

    assert!(!window.modal.request_close(), "closing asks");
    window.frame(vec![Event::PointerMoved(at + vec2(40.0, 0.0))]);
    window.frame(vec![Event::PointerMoved(at + vec2(60.0, 0.0))]);
    window.frame(vec![button(false)]);

    let draft = SettingsModal::serialize_for_baseline(&window.modal.draft);
    assert_eq!(draft, before);
}

/// A shortcut is neither recorded nor accepted while the prompt asks, and both
/// go on once it is cancelled.
#[test]
fn a_shortcut_being_assigned_waits_for_the_prompt() {
    use freminal_common::keybindings::KeyAction;

    let mut window = open_tab(SettingsTab::Keybindings);
    window.modal.start_recording(KeyAction::NewTab);
    window.settle();
    let recording = format!("Recording: {}", KeyAction::NewTab.display_label());
    assert!(window.shows(&recording), "setup");

    ask(&mut window);
    assert!(!window.shows(&recording));
    window.key_with(Key::F7, Modifiers::CTRL);
    window.key(Key::Escape);
    assert!(window.modal.is_recording_shortcut(), "no key was taken");
    window.answer("Cancel");
    assert!(window.shows(&recording), "it goes on");

    window.key_with(Key::F7, Modifiers::CTRL);
    assert!(window.shows("Accept"), "it asks whether to assign");
    let before = SettingsModal::serialize_for_baseline(&window.modal.draft);
    ask(&mut window);
    assert!(!window.shows("Accept"));
    window.answer("Cancel");
    assert!(window.shows("Accept"), "it asks again");
    assert!(matches!(
        window.modal.key_recording,
        KeyRecordingState::Confirming { .. }
    ));

    ask(&mut window);
    window.answer("Save");
    assert!(!window.modal.is_open, "it was saved");
    let after = SettingsModal::serialize_for_baseline(&window.modal.draft);
    assert_eq!(after, before, "what was not accepted is not saved");
}

// ── The keyboard ─────────────────────────────────────────────────────

/// Keys meant for the box that had the focus neither reach it nor answer. Tab
/// goes to the prompt's buttons, and to nothing behind them.
#[test]
fn the_prompt_is_answered_by_tab_and_enter_and_by_no_other_key() {
    let mut window = open_tab(SettingsTab::Shell);
    ask(&mut window);
    for key in [Key::S, Key::Enter, Key::Space, Key::ArrowDown] {
        window.key(key);
        assert!(window.is_asking(), "{key:?}");
    }

    let buttons = ["Save", "Discard", "Cancel"].map(|label| prompt_button_of(&window, label));
    for button in buttons.into_iter().chain(buttons) {
        window.key(Key::Tab);
        assert_eq!(window.focus(), button);
    }
    window.key(Key::Enter);

    assert!(!window.is_asking(), "Cancel was pressed");
    assert!(window.modal.is_open);
}

/// The Enter that cancels the prompt goes on repeating, and its repeats must
/// not press the button that gets the focus back.
#[test]
fn the_focus_comes_back_once_the_key_that_answered_is_up() {
    let mut window = open_tab(SettingsTab::Presets);
    let delete = control(&window, "Delete");
    focus_on(&mut window, delete);
    ask(&mut window);
    // Asked for again, as by the window's own close button.
    ask(&mut window);
    for _ in 0..3 {
        window.key(Key::Tab);
    }
    let enter = |pressed, repeat| Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };
    window.frame(vec![enter(true, false)]);
    for _ in 0..5 {
        window.frame(vec![enter(true, true)]);
    }
    assert!(!window.is_asking(), "it was cancelled");
    assert_ne!(window.focus(), delete, "the key is still down");

    window.frame(vec![enter(false, false)]);
    window.settle();

    assert_eq!(window.focus(), delete);
    assert!(window.modal.draft.presets.get("work").is_some());
}

/// The prompt is cancelled with a key and asked for again before the key is up.
#[test]
fn the_focus_is_not_forgotten_when_the_prompt_comes_back_at_once() {
    let mut window = open_tab(SettingsTab::Shell);
    let boxed = first(&window, Role::TextInput);
    focus_on(&mut window, boxed);
    ask(&mut window);
    for _ in 0..3 {
        window.key(Key::Tab);
    }
    window.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    window.frame(Vec::new());
    assert!(!window.is_asking(), "it was cancelled");

    ask(&mut window);
    window.key(Key::Enter);
    window.answer("Cancel");

    assert_eq!(window.focus(), boxed);
}

/// A number box takes the rounded number it shows when it loses the focus.
#[test]
fn a_number_with_the_focus_is_not_rounded_by_the_prompt() {
    let exact = 4.123_45;
    for answer in ["Save", "Cancel"] {
        let mut window = open_tab(SettingsTab::ShellIntegration);
        window.modal.draft.command_blocks.duration_threshold_secs = exact;
        window.settle();
        let number = first(&window, Role::SpinButton);
        focus_on(&mut window, number);
        ask(&mut window);
        window.answer(answer);
        let left = window.modal.draft.command_blocks.duration_threshold_secs;
        assert!((left - exact).abs() < 1e-6, "{answer}: {left}");
    }
}
