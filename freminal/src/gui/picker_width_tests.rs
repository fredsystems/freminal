// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How the pickers fit the window they are in, from wide to very narrow.

use std::sync::Arc;

use egui::accesskit::{Action, Node, NodeId, Role, TreeUpdate};
use egui::epaint::RectShape;
use egui::{Key, Pos2, Rect, vec2};
use freminal_common::gui_theme::StyleProfile;
use freminal_common::keybindings::KeyAction;
use freminal_common::layout::LayoutSummary;
use freminal_common::preset::Preset;
use freminal_common::themes::CATPPUCCIN_MOCHA;

use super::chrome_paint::surface::SOFT_ITEM_RADIUS;
use super::chrome_style::apply_chrome;
use super::command_palette::listed_actions;
use super::fonts::ChromeFonts;
use super::live_window::{Live, PaintedText, Queued, Ran, open_unsettled, text, text_and_enter};
use super::shell_history::SeededHistory;
use super::test_support::{accessible_rect, tap};
use super::window_overlay::{PaneSurface, window_layer};

/// Text no window has room for.
const LONG: &str = "a-name-of-many-words-that-goes-on-and-on-well-past-the-edge-of-any-window-\
                    it-could-be-listed-in-however-wide-that-window-has-been-made-by-its-user";

const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picker {
    Palette,
    Layouts,
    NewTabPreset,
    SwitchPreset,
    History,
}

impl Picker {
    const ALL: [Self; 5] = [
        Self::Palette,
        Self::Layouts,
        Self::NewTabPreset,
        Self::SwitchPreset,
        Self::History,
    ];

    const fn title(self) -> &'static str {
        match self {
            Self::Palette => "Command Palette",
            Self::Layouts => "Load Layout",
            Self::NewTabPreset => "New Tab with Preset",
            Self::SwitchPreset => "Switch Preset",
            Self::History => "Command history",
        }
    }

    const fn action(self) -> KeyAction {
        match self {
            Self::Palette => KeyAction::OpenCommandPalette,
            Self::Layouts => KeyAction::LoadLayout,
            Self::NewTabPreset => KeyAction::NewTabWithPreset,
            Self::SwitchPreset => KeyAction::SwitchPreset,
            Self::History => KeyAction::ShowCommandHistory,
        }
    }

    fn rect(self, live: &Live) -> Rect {
        let id = match self {
            Self::History => PaneSurface::CommandHistory.area_id(live.focused()),
            _ => window_layer(self.title()).id,
        };
        live.ctx
            .memory(|memory| memory.area_rect(id))
            .expect("the picker is drawn")
    }
}

/// A window `width` points wide, dressed as the app dresses it.
fn dressed(mut live: Live, profile: StyleProfile, width: f32) -> Live {
    resize(&mut live, width);
    let _fonts = ChromeFonts::without_system_fonts(&live.ctx, None);
    let theme = profile.defaults();
    apply_chrome(&live.ctx, &theme, &CATPPUCCIN_MOCHA, 1.0);
    live.gui.gui_theme = theme;
    live
}

fn resize(live: &mut Live, width: f32) {
    live.screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0));
}

/// Give every picker an entry called `name`, which says `about` if it can.
fn list(live: &mut Live, name: &str, about: &str) {
    live.gui.discovered_layouts.push(LayoutSummary {
        name: name.to_owned(),
        description: Some(about.to_owned()),
        path: format!("/nonexistent/{name}.toml").into(),
    });
    let preset = Preset {
        shell: Some(format!("/bin/{about}")),
        dark_theme: Some("dracula".to_owned()),
        ..Preset::default()
    };
    live.gui
        .config
        .presets
        .by_name
        .insert(name.to_owned(), preset);
    let focused = live.focused();
    let history = &live.pane(focused).history_seed;
    let held = history.load();
    let entries = [held.entries.to_vec(), vec![name.to_owned()]].concat();
    history.store(Arc::new(SeededHistory {
        seq: held.seq,
        entries: Arc::new(entries),
    }));
}

/// A window `width` points wide with `picker` open.
fn opened(picker: Picker, profile: StyleProfile, width: f32) -> Live {
    let mut live = dressed(Live::new(1), profile, width);
    list(&mut live, "work", "zsh");
    open_unsettled(&mut live, picker.action());
    live.settle();
    live
}

/// What `picker` painted, apart from rows scrolled out of view.
fn texts_of<'a>(picker: Picker, live: &Live, shown: &'a Ran) -> Vec<&'a PaintedText> {
    let window = picker.rect(live).expand(1.0);
    shown
        .painted
        .iter()
        .filter(|text| {
            window.intersects(text.rect) && text.clip.y_range().contains(text.rect.center().y)
        })
        .collect()
}

/// Fail unless the picker is inside the window.
#[track_caller]
fn assert_inside(picker: Picker, live: &Live, shown: &Ran, case: &str) {
    let rect = picker.rect(live);
    let screen = live.screen.x_range().expand(0.5);
    assert!(
        screen.contains(rect.left()) && screen.contains(rect.right()),
        "{case}: {picker:?} is at {rect:?}"
    );
    // egui places a picker before it knows its size, and remembers a place
    // worked out afterwards, which is not always where it was painted.
    let frame = shown.rects.iter().find(|painted| {
        let apart = (painted.size() - rect.size()).abs();
        apart.max_elem() <= 2.5 && painted.expand(5.0).intersects(rect)
    });
    let frame = frame.unwrap_or_else(|| panic!("{case}: {picker:?} has no frame"));
    assert!(
        screen.contains(frame.left()) && screen.contains(frame.right()),
        "{case}: {picker:?} is painted at {frame:?}"
    );
}

/// Fail unless the picker is inside the window and every text in it is whole
/// or ends in an ellipsis.
#[track_caller]
fn assert_fits(picker: Picker, live: &Live, shown: &Ran, case: &str) {
    assert_inside(picker, live, shown, case);
    let texts = texts_of(picker, live, shown);
    assert!(!texts.is_empty(), "{case}: {picker:?} says nothing");
    for text in texts {
        let seen = text.clip.x_range().expand(0.5);
        assert!(
            seen.contains(text.rect.left()) && seen.contains(text.rect.right()),
            "{case}: {picker:?} slices {text:?}"
        );
    }
}

#[test]
fn a_picker_is_never_wider_than_its_window_and_slices_nothing() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            for width in [100.0, 140.0, 300.0, 500.0, 570.0, 720.0, 1200.0] {
                let mut live = dressed(Live::new(1), profile, width);
                list(&mut live, "work", "zsh");
                list(&mut live, LONG, LONG);
                open_unsettled(&mut live, picker.action());
                let shown = live.settle();
                assert_fits(picker, &live, &shown, &format!("{profile:?} at {width}"));
            }
        }
    }
}

#[test]
fn a_wide_window_leaves_a_picker_at_its_full_width() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let at = |width| picker.rect(&opened(picker, profile, width)).width();
            let full = at(1200.0);
            assert!(full > 560.0, "{picker:?} {profile:?}: {full}");
            assert!((at(800.0) - full).abs() < 1.0, "{picker:?} {profile:?}");
        }
    }
}

#[test]
fn a_picker_is_as_wide_as_its_window_until_it_has_its_full_width() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let mut live = opened(picker, profile, 1200.0);
            let full = picker.rect(&live).width();
            for step in 7_u16..=40 {
                let width = f32::from(step) * 20.0;
                resize(&mut live, width);
                live.settle();
                let (is, expected) = (picker.rect(&live).width(), width.min(full));
                assert!(
                    (is - expected).abs() <= 1.0,
                    "{picker:?} {profile:?} is {is} wide in {width}, not {expected}"
                );
            }
        }
    }
}

/// The narrowest window, in points, in which all of a picker can be read
/// without scrolling, apart from what stands at the right of a row's label.
const fn readable_from(picker: Picker) -> f32 {
    match picker {
        Picker::Palette => 260.0,
        Picker::Layouts => 150.0,
        Picker::NewTabPreset => 230.0,
        Picker::SwitchPreset => 270.0,
        Picker::History => 170.0,
    }
}

#[test]
fn a_picker_can_be_read_without_scrolling_down_to_a_narrow_window() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let from = readable_from(picker);
            for width in [from, from + 20.0, 400.0, 500.0, 550.0, 800.0] {
                let mut live = opened(picker, profile, width);
                let shown = live.settle();
                let texts = texts_of(picker, &live, &shown);
                let row = match picker {
                    Picker::Palette => "New Tab",
                    _ => "work",
                };
                for expected in [picker.title(), row, "navigate"] {
                    assert!(
                        texts.iter().any(|text| text.text.contains(expected)),
                        "{picker:?} {profile:?} at {width} has no {expected:?}"
                    );
                }
                for text in &texts {
                    assert!(
                        text.in_full_view() || is_cut_for_want_of_room(picker, &live, &texts, text),
                        "{picker:?} {profile:?} at {width} cuts {text:?}"
                    );
                }
            }
        }
    }
}

/// Whether `text` stands at the right of a row's label and is cut because the
/// row has no room for the whole of it. How long a shortcut is depends on the
/// platform, so no width is written down for it.
fn is_cut_for_want_of_room(
    picker: Picker,
    live: &Live,
    texts: &[&PaintedText],
    text: &PaintedText,
) -> bool {
    let label = texts.iter().find(|label| {
        label.rect.y_range().contains(text.rect.center().y) && label.rect.right() < text.rect.left()
    });
    let Some(label) = label.filter(|_| text.elided) else {
        return false;
    };
    let style = live.ctx.global_style();
    let font = egui::TextStyle::Body.resolve(&style);
    let whole = live
        .ctx
        .fonts_mut(|fonts| fonts.layout_no_wrap(text.text.clone(), font, egui::Color32::WHITE));
    // The row ends as far from the right edge as its label is from the left.
    let window = picker.rect(live);
    let row_end = window.right() - (label.rect.left() - window.left());
    let needed = label.rect.right() + style.spacing.item_spacing.x + whole.size().x;
    needed > row_end - 1.0
}

/// Every row, by walking the list from top to bottom.
#[test]
fn every_palette_row_can_be_read_in_a_narrow_window() {
    for profile in PROFILES {
        for width in [readable_from(Picker::Palette), 350.0] {
            // With one pane the keys skip a run of greyed rows longer than the
            // list is tall.
            let mut live = dressed(Live::split(), profile, width);
            open_unsettled(&mut live, KeyAction::OpenCommandPalette);
            live.settle();
            let mut labels = std::collections::BTreeSet::new();
            for _ in KeyAction::ALL {
                live.frame(tap(Key::ArrowDown));
                let shown = live.settle();
                let texts = texts_of(Picker::Palette, &live, &shown);
                for text in &texts {
                    // The rows at the top and bottom of the list may be half
                    // out of it.
                    let whole = !text.elided
                        && text.clip.x_range().expand(0.5).contains(text.rect.left())
                        && text.clip.x_range().expand(0.5).contains(text.rect.right());
                    let may_be_cut = is_cut_for_want_of_room(Picker::Palette, &live, &texts, text);
                    assert!(whole || may_be_cut, "{profile:?} at {width} cuts {text:?}");
                    labels.insert(text.text.clone());
                }
            }
            let missing: Vec<&str> = listed_actions()
                .map(KeyAction::display_label)
                .filter(|label| !labels.contains(*label))
                .collect();
            assert_eq!(missing, Vec::<&str>::new(), "{profile:?} at {width}");
        }
    }
}

#[test]
fn a_picker_stays_inside_a_window_that_is_resized_under_it() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            for [from, to] in [[1200.0, 300.0], [300.0, 1200.0]] {
                let mut live = opened(picker, profile, from);
                resize(&mut live, to);
                // Only the frames egui asks for, as in the app.
                let mut shown = live.frame(Vec::new());
                let mut frames = 1;
                while shown.next_frame_in.is_zero() {
                    shown = live.frame(Vec::new());
                    frames += 1;
                    assert!(frames < 20, "{picker:?} {profile:?} never stops drawing");
                }
                let case = format!("{profile:?} from {from} to {to}");
                assert_fits(picker, &live, &shown, &case);
                let off = picker.rect(&live).center().x - live.screen.center().x;
                assert!(off.abs() <= 1.0, "{case}: {picker:?} is {off} off centre");
            }
        }
    }
}

#[test]
fn a_pane_at_either_side_keeps_the_history_list_inside_the_window() {
    for profile in PROFILES {
        for width in [300.0, 500.0, 800.0] {
            for side in [KeyAction::FocusPaneLeft, KeyAction::FocusPaneRight] {
                let mut live = dressed(Live::split(), profile, width);
                live.win.pending_focus_direction = Some(side);
                live.settle();
                list(&mut live, LONG, LONG);
                open_unsettled(&mut live, KeyAction::ShowCommandHistory);
                let shown = live.settle();
                let case = format!("{profile:?} {side:?} at {width}");
                assert_fits(Picker::History, &live, &shown, &case);
            }
        }
    }
}

#[test]
fn the_palette_is_used_from_the_keyboard_where_its_rows_are_cut_short() {
    for profile in PROFILES {
        for width in [140.0, 200.0, 400.0] {
            let mut live = opened(Picker::Palette, profile, width);
            live.queued = Queued::Recorded;
            // The field has the focus with nothing clicked.
            let typed = live.frame(vec![text("copy command output")]);
            assert_eq!(typed.queued, []);
            live.frame(tap(Key::Escape));
            assert!(!live.win.command_palette.is_open());

            open_unsettled(&mut live, KeyAction::OpenCommandPalette);
            live.settle();
            live.frame(tap(Key::ArrowDown));
            live.frame(tap(Key::ArrowUp));
            let ran = live.frame(text_and_enter("new tab"));
            assert_eq!(ran.queued, [KeyAction::NewTab], "{profile:?} at {width}");
            assert!(!live.win.command_palette.is_open());
            assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
        }
    }
}

#[test]
fn an_action_whose_label_is_cut_short_can_still_be_chosen() {
    for profile in PROFILES {
        let mut live = opened(Picker::Palette, profile, 140.0);
        live.queued = Queued::Recorded;
        let action = KeyAction::PasteUnsafe;
        live.frame(vec![text("paste no confirmation")]);
        let shown = live.settle();
        let label = action.display_label();
        let row = shown.painted.iter().find(|text| text.text == label);
        assert!(row.expect("the row is drawn").elided, "{profile:?}");
        assert_eq!(live.frame(tap(Key::Enter)).queued, [action], "{profile:?}");
    }
}

#[test]
fn a_picker_stays_inside_a_window_while_it_is_resized() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let mut live = opened(picker, profile, 800.0);
            for step in (14_u16..80).rev().chain(14..80) {
                resize(&mut live, f32::from(step) * 10.0);
                let shown = live.frame(Vec::new());
                let case = format!("{profile:?} at step {step}");
                assert_inside(picker, &live, &shown, &case);
                // egui cuts a window's content to the size it had a frame ago,
                // so the strip a wider window gains is filled a frame later.
                let shown = live.frame(Vec::new());
                assert_fits(picker, &live, &shown, &case);
            }
        }
    }
}

/// At some scales rounding changes a list's width back and forth for ever.
fn assert_comes_to_rest_at_every_scale(picker: Picker) {
    for profile in PROFILES {
        for scale in [1.0, 1.25, 1.5, 2.5, 2.6, 3.0] {
            let mut live = dressed(Live::new(1), profile, 300.0);
            live.ctx.set_pixels_per_point(scale);
            list(&mut live, LONG, LONG);
            open_unsettled(&mut live, picker.action());
            live.settle();
            for pixels in 570_u16..585 {
                resize(&mut live, f32::from(pixels) / scale);
                live.settle();
                let moving = (0..6).all(|_| live.frame(Vec::new()).next_frame_in.is_zero());
                assert!(!moving, "{picker:?} {profile:?} {pixels} px at {scale}");
            }
        }
    }
}

#[test]
fn the_palette_comes_to_rest_at_every_scale() {
    assert_comes_to_rest_at_every_scale(Picker::Palette);
}

#[test]
fn the_layout_picker_comes_to_rest_at_every_scale() {
    assert_comes_to_rest_at_every_scale(Picker::Layouts);
}

#[test]
fn the_new_tab_preset_list_comes_to_rest_at_every_scale() {
    assert_comes_to_rest_at_every_scale(Picker::NewTabPreset);
}

#[test]
fn the_switch_preset_list_comes_to_rest_at_every_scale() {
    assert_comes_to_rest_at_every_scale(Picker::SwitchPreset);
}

#[test]
fn the_command_history_comes_to_rest_at_every_scale() {
    assert_comes_to_rest_at_every_scale(Picker::History);
}

/// A palette in the widest window under 400 points that cuts `shortcut`
/// short, and where the shortcut is. How wide that is depends on the
/// platform's way to write it.
fn palette_cutting(profile: StyleProfile, shortcut: &str) -> (Live, Rect) {
    let mut live = opened(Picker::Palette, profile, 400.0);
    for width in (100_u16..400).rev() {
        resize(&mut live, f32::from(width));
        let shown = live.settle();
        let cut = shown
            .painted
            .iter()
            .find(|text| text.text == shortcut && text.elided);
        if let Some(cut) = cut {
            return (live, cut.rect);
        }
    }
    panic!("{profile:?}: no window cuts {shortcut:?} short");
}

/// The tooltip of a cut shortcut is not in the selected row's text colour.
#[test]
fn a_cut_shortcut_says_all_of_itself_under_the_pointer() {
    for profile in PROFILES {
        let shortcut = Live::new(1)
            .gui
            .binding_map
            .combo_for(KeyAction::NewTab)
            .expect("bound by default")
            .display_platform();
        let (mut live, cut) = palette_cutting(profile, &shortcut);
        let over = vec![egui::Event::PointerMoved(cut.center())];
        live.frame(over);
        let shown = (0..20)
            .map(|_| live.frame(Vec::new()))
            .last()
            .expect("a frame");
        let whole = shown
            .painted
            .iter()
            .find(|text| {
                // Just beside what the pointer is on, as a tooltip is.
                text.text == shortcut
                    && text.in_full_view()
                    && text.rect.expand(40.0).intersects(cut)
            })
            .unwrap_or_else(|| panic!("{profile:?}: no tooltip"));
        let visuals = &live.ctx.global_style().visuals;
        for unreadable in [visuals.selection.stroke.color, visuals.window_fill] {
            assert_ne!(whole.color, unreadable, "{profile:?}");
        }
    }
}

#[test]
fn the_history_list_of_a_split_stays_inside_a_window_while_it_is_resized() {
    for side in [KeyAction::FocusPaneLeft, KeyAction::FocusPaneRight] {
        let mut live = dressed(Live::split(), StyleProfile::Modern, 800.0);
        live.win.pending_focus_direction = Some(side);
        live.settle();
        open_unsettled(&mut live, KeyAction::ShowCommandHistory);
        live.settle();
        for step in (14_u16..80).rev().chain(14..80) {
            resize(&mut live, f32::from(step) * 10.0);
            let shown = live.frame(Vec::new());
            assert_fits(Picker::History, &live, &shown, &format!("{side:?} drag"));
        }
    }
}

/// What assistive technology reads out: each node under `node` that has a name
/// or a description or can be acted on, in order.
///
/// The runs of glyphs inside a label are not read on their own, and a hidden
/// node is not read at all, nor is anything in it.
fn read_out(tree: &TreeUpdate, node: NodeId) -> Vec<&Node> {
    let found = tree.nodes.iter().find(|(id, _)| *id == node);
    let (_, node) = found.expect("the node is in the tree");
    if node.is_hidden() || node.role() == Role::TextRun {
        return Vec::new();
    }
    let acts = [Action::Click, Action::Focus]
        .iter()
        .any(|action| node.supports_action(*action));
    let below = node.children().iter().flat_map(|id| read_out(tree, *id));
    (acts || name_of(node).is_some() || node.description().is_some())
        .then_some(node)
        .into_iter()
        .chain(below)
        .collect()
}

fn name_of(node: &Node) -> Option<&str> {
    node.label().or_else(|| node.value())
}

/// The right edge of the history list.
fn picker_right(live: &Live) -> f32 {
    Picker::History.rect(live).right()
}

#[test]
fn the_history_lists_close_button_closes_it_and_is_at_its_right_edge() {
    for profile in PROFILES {
        let mut live = opened(Picker::History, profile, 800.0);
        live.ctx.enable_accesskit();
        let shown = live.settle();
        let tree = shown.accessibility.as_ref().expect("a tree");
        let button = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Close command history"));
        let place = button.and_then(|(_, node)| accessible_rect(node));
        let place = place.expect("a button");
        let right = picker_right(&live);
        assert!(
            (right - 12.0..right).contains(&place.right()),
            "{profile:?} {place:?}"
        );

        let at = place.center();
        let tip = tooltip(&mut live, at, "Close (Esc)");
        assert_eq!(tip.len(), 1, "{profile:?}: {tip:?}");
        live.click(at);
        let pane = live.focused();
        assert!(
            !live.pane(pane).view_state.command_history.is_open,
            "{profile:?}"
        );
    }
}

#[test]
fn the_history_lists_title_comes_before_its_close_button() {
    for profile in PROFILES {
        // Wide enough for the whole title, and too narrow for it.
        for width in [300.0, 100.0] {
            let mut live = opened(Picker::History, profile, width);
            live.ctx.enable_accesskit();
            let shown = live.settle();

            let tree = shown.accessibility.as_ref().expect("a tree");
            let list = PaneSurface::CommandHistory.area_id(live.focused());
            let read = read_out(tree, list.accesskit_id());
            let heading: Vec<_> = read
                .iter()
                .take(2)
                .map(|node| (node.role(), name_of(node)))
                .collect();
            let expected = [
                (Role::Label, Some("Command history")),
                (Role::Button, Some("Close command history")),
            ];
            assert_eq!(heading, expected, "{profile:?} at {width}");
            let close = read[1];
            assert!(close.supports_action(Action::Click) && !close.is_disabled());

            let title = label_of(&shown, "Command history").rect;
            let button = accessible_rect(close).expect("the button has a place");
            assert!(title.right() < button.left(), "{profile:?} at {width}");
            let window = picker_right(&live);
            assert!(button.right() < window, "{profile:?} at {width}");
        }
    }
}

/// The box a row's text stands in: the smallest one painted around it.
fn row_box<'a>(shown: &'a Ran, text: &PaintedText) -> &'a RectShape {
    shown
        .boxes
        .iter()
        .filter(|shape| shape.rect.contains(text.rect.center()))
        .min_by(|a, b| a.rect.height().total_cmp(&b.rect.height()))
        .expect("a row is a box")
}

/// The label `name` in a row, which is the leftmost text that says it.
fn label_of<'a>(shown: &'a Ran, name: &str) -> &'a PaintedText {
    shown
        .painted
        .iter()
        .filter(|text| text.text == name)
        .min_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
        .unwrap_or_else(|| panic!("{name:?} is not painted"))
}

/// The labels of the highlighted row and of one that is not.
const fn two_rows(picker: Picker) -> [&'static str; 2] {
    match picker {
        Picker::Palette => ["New Tab", "New Tab with Preset"],
        Picker::SwitchPreset => ["No preset", "work"],
        Picker::Layouts | Picker::NewTabPreset | Picker::History => ["play", "work"],
    }
}

#[test]
fn every_pickers_rows_are_items_of_the_chrome() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let case = format!("{picker:?} {profile:?}");
            let mut live = dressed(Live::new(1), profile, 1200.0);
            // The history shows the newest first, the others go by order.
            let mut names = ["play", "work"];
            if picker == Picker::History {
                names.reverse();
            }
            for name in names {
                list(&mut live, name, "zsh");
            }
            open_unsettled(&mut live, picker.action());
            let shown = live.settle();
            let visuals = live.ctx.global_style().visuals.clone();
            let [chosen, other] = two_rows(picker).map(|name| label_of(&shown, name).clone());

            let chosen_box = row_box(&shown, &chosen);
            assert_eq!(chosen_box.fill, visuals.selection.bg_fill, "{case}");
            assert_eq!(chosen.color, visuals.selection.stroke.color, "{case}");
            // Whatever is beside the label is as easy to read as it is.
            for beside in &shown.painted {
                let row = chosen_box.rect;
                if row.contains(beside.rect.center()) && beside.text != chosen.text {
                    assert_eq!(beside.color, chosen.color, "{case}: {beside:?}");
                }
            }
            let corners = match profile {
                StyleProfile::Modern => egui::CornerRadius::same(SOFT_ITEM_RADIUS),
                StyleProfile::Retro => visuals.menu_corner_radius,
            };
            assert_eq!(chosen_box.corner_radius, corners, "{case}");
            let window = picker.rect(&live);
            assert!(chosen_box.rect.width() > window.width() - 40.0, "{case}");

            let under_pointer = vec![egui::Event::PointerMoved(other.rect.center())];
            live.frame(under_pointer);
            let shown = live.frame(Vec::new());
            let hovered = row_box(&shown, label_of(&shown, &other.text));
            assert_eq!(hovered.fill, visuals.widgets.hovered.bg_fill, "{case}");
            assert_ne!(hovered.fill, chosen_box.fill, "{case}");
        }
    }
}

/// A wide window with one entry in `picker` besides its own, called `name`.
fn listing(picker: Picker, profile: StyleProfile, name: &str, about: &str) -> (Live, Ran) {
    let mut live = dressed(Live::new(1), profile, 1200.0);
    list(&mut live, name, about);
    open_unsettled(&mut live, picker.action());
    let shown = live.settle();
    (live, shown)
}

const DESCRIBED: [Picker; 3] = [Picker::Layouts, Picker::NewTabPreset, Picker::SwitchPreset];

#[test]
fn a_long_name_is_cut_and_leaves_room_for_what_stands_beside_it() {
    for picker in DESCRIBED {
        for profile in PROFILES {
            let case = format!("{picker:?} {profile:?}");
            let (_, shown) = listing(picker, profile, LONG, LONG);
            let name = label_of(&shown, LONG);
            let row = row_box(&shown, name).rect;
            let beside = shown.painted.iter().find(|text| {
                row.contains(text.rect.center()) && text.rect.left() > name.rect.left()
            });
            let beside = beside.unwrap_or_else(|| panic!("{case}: nothing beside the name"));
            assert!(name.elided && beside.elided, "{case}");
            assert!(name.rect.right() <= beside.rect.left(), "{case}");
            assert!(beside.rect.right() <= row.right(), "{case}");
            assert!(
                beside.rect.width() > row.width() / 4.0,
                "{case}: {beside:?}"
            );
            assert!(name.rect.width() > row.width() / 2.0, "{case}: {name:?}");

            // A name is not cut to make room for what does not need it.
            let (_, shown) = listing(picker, profile, "work", LONG);
            assert!(label_of(&shown, "work").in_full_view(), "{case}");
        }
    }
}

#[test]
fn a_short_description_is_whole_beside_a_long_name() {
    for profile in PROFILES {
        let (_, shown) = listing(Picker::Layouts, profile, LONG, "zsh");
        assert!(label_of(&shown, "zsh").in_full_view(), "{profile:?}");
        let (name, row) = (
            label_of(&shown, LONG),
            row_box(&shown, label_of(&shown, LONG)),
        );
        // The name has the rest of the row.
        assert!(name.rect.width() > row.rect.width() * 0.85, "{profile:?}");
    }
}

/// The texts `whole` painted near the pointer once it has rested on `at`.
fn tooltip(live: &mut Live, at: Pos2, whole: &str) -> Vec<PaintedText> {
    live.frame(vec![egui::Event::PointerMoved(at)]);
    let shown = (0..20).map(|_| live.frame(Vec::new())).last();
    let painted = shown.expect("a frame").painted.into_iter();
    painted
        .filter(|text| text.text == whole && !text.elided)
        .collect()
}

#[test]
fn a_cut_label_says_all_of_itself_under_the_pointer() {
    for picker in Picker::ALL {
        for profile in PROFILES {
            let case = format!("{picker:?} {profile:?}");
            let (mut live, name) = if picker == Picker::Palette {
                // The widest window that cuts a label, whatever that is.
                let mut live = opened(picker, profile, 400.0);
                let name = (100_u16..400).rev().find_map(|width| {
                    resize(&mut live, f32::from(width));
                    let shown = live.settle();
                    let cut = texts_of(picker, &live, &shown).into_iter().find(|text| {
                        text.elided && listed_actions().any(|a| a.display_label() == text.text)
                    });
                    cut.map(|text| text.text.clone())
                });
                (live, name.expect("some window cuts a label"))
            } else {
                (listing(picker, profile, LONG, "zsh").0, LONG.to_owned())
            };
            let shown = live.settle();
            let at = label_of(&shown, &name).rect.center();
            let whole = tooltip(&mut live, at, &name);
            assert_eq!(whole.len(), 1, "{case}: {whole:?}");
            let visuals = &live.ctx.global_style().visuals;
            for unreadable in [visuals.selection.stroke.color, visuals.window_fill] {
                assert_ne!(whole[0].color, unreadable, "{case}");
            }
        }
    }
}

#[test]
fn the_pointer_on_a_cut_description_shows_the_description_and_not_the_name() {
    for profile in PROFILES {
        let about = LONG.to_uppercase();
        let (mut live, shown) = listing(Picker::Layouts, profile, LONG, &about);
        let at = label_of(&shown, &about).rect.center();
        assert_eq!(tooltip(&mut live, at, &about).len(), 1, "{profile:?}");
        assert!(tooltip(&mut live, at, LONG).is_empty(), "{profile:?}");
    }
}
