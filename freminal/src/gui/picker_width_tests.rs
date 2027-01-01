// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How the pickers fit the window they are in, from wide to very narrow.

use std::sync::Arc;

use egui::accesskit::{NodeId, Role, TreeUpdate};
use egui::{Key, Pos2, Rect, vec2};
use freminal_common::gui_theme::StyleProfile;
use freminal_common::keybindings::KeyAction;
use freminal_common::layout::LayoutSummary;
use freminal_common::preset::Preset;
use freminal_common::themes::CATPPUCCIN_MOCHA;

use super::chrome_style::{apply_chrome_spacing, build_visuals};
use super::command_palette::listed_actions;
use super::fonts::ChromeFonts;
use super::live_window::{Live, PaintedText, Queued, Ran, open_unsettled, text, text_and_enter};
use super::shell_history::SeededHistory;
use super::test_support::tap;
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
    live.ctx.global_style_mut(|style| {
        style.visuals = build_visuals(&theme, &CATPPUCCIN_MOCHA, 1.0);
        apply_chrome_spacing(style, &theme);
    });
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

/// The narrowest window, in points, in which all of a picker can be read
/// without scrolling, apart from the palette's shortcuts.
const fn readable_from(picker: Picker) -> f32 {
    match picker {
        Picker::Palette => 260.0,
        Picker::Layouts => 150.0,
        Picker::NewTabPreset => 230.0,
        Picker::SwitchPreset => 270.0,
        Picker::History => 170.0,
    }
}

/// The narrowest window in which the palette's shortcuts are whole too.
const SHORTCUTS_FROM: f32 = 350.0;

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
                for text in texts {
                    let may_be_cut = picker == Picker::Palette && width < SHORTCUTS_FROM;
                    assert!(
                        text.in_full_view() || may_be_cut && is_shortcut(&live, &text.text),
                        "{picker:?} {profile:?} at {width} cuts {text:?}"
                    );
                }
            }
        }
    }
}

fn is_shortcut(live: &Live, text: &str) -> bool {
    KeyAction::ALL
        .iter()
        .filter_map(|action| live.gui.binding_map.combo_for(*action))
        .any(|combo| combo.display_platform() == text)
}

/// Every row, by walking the list from top to bottom.
#[test]
fn every_palette_row_can_be_read_in_a_narrow_window() {
    for profile in PROFILES {
        for width in [readable_from(Picker::Palette), SHORTCUTS_FROM] {
            // With one pane the keys skip a run of greyed rows longer than the
            // list is tall.
            let mut live = dressed(Live::split(), profile, width);
            open_unsettled(&mut live, KeyAction::OpenCommandPalette);
            live.settle();
            let mut labels = std::collections::BTreeSet::new();
            for _ in KeyAction::ALL {
                live.frame(tap(Key::ArrowDown));
                let shown = live.settle();
                for text in texts_of(Picker::Palette, &live, &shown) {
                    // The rows at the top and bottom of the list may be half
                    // out of it.
                    let whole = !text.elided
                        && text.clip.x_range().expand(0.5).contains(text.rect.left())
                        && text.clip.x_range().expand(0.5).contains(text.rect.right());
                    let may_be_cut = width < SHORTCUTS_FROM && is_shortcut(&live, &text.text);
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
#[test]
fn an_open_picker_comes_to_rest_at_every_scale() {
    for picker in Picker::ALL {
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
}

/// A palette in the widest window that cuts `shortcut` short, and where the
/// shortcut is. How wide that is depends on the platform's way to write it.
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
            .find(|text| text.text == shortcut && !text.elided)
            .unwrap_or_else(|| panic!("{profile:?}: no tooltip"));
        let selected = live.ctx.global_style().visuals.selection.stroke.color;
        assert_ne!(whole.color, selected, "{profile:?}");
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

/// The names of the nodes under `node`, in the order assistive technology
/// reads them. The runs of glyphs inside a label are not names of their own.
fn read_out(tree: &TreeUpdate, node: NodeId) -> Vec<String> {
    let found = tree.nodes.iter().find(|(id, _)| *id == node);
    let (_, node) = found.expect("the node is in the tree");
    let name = (node.role() != Role::TextRun)
        .then(|| node.label().or_else(|| node.value()))
        .flatten()
        .map(str::to_owned);
    let below = node.children().iter().flat_map(|id| read_out(tree, *id));
    name.into_iter().chain(below).collect()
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
            let heading: Vec<&str> = read.iter().map(String::as_str).take(2).collect();
            assert_eq!(heading, ["Command history", "X"], "{profile:?}: {read:?}");

            let place = |label: &str| {
                let text = shown.painted.iter().find(|text| text.text == label);
                text.expect("it is drawn").rect
            };
            assert!(place("Command history").right() < place("X").left());
        }
    }
}
