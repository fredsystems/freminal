// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What each pane of a window draws as its ligature mode is configured,
//! previewed, reloaded and toggled.

use super::*;
use crate::gui::live_window::{Sent, open_unsettled, text};
use crate::gui::pane_ligatures::LigatureToggle;
use crate::gui::pane_preset::PanePreset;
use crate::gui::panes::PaneId;
use crate::gui::preset_picker::{PresetPickerOutcome, PresetSelection};
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::test_support::tap;
use egui::{Event, Key, Modifiers};
use freminal_common::keybindings::{BindingKey, BindingModifiers, KeyAction, KeyCombo};

const ON: LigatureShaping = LigatureShaping::Enabled;
const OFF: LigatureShaping = LigatureShaping::Disabled;

/// Text the bundled font ligates, above the cursor's row.
pub(super) fn arrow() -> Arc<TerminalSnapshot> {
    Arc::new(ShowHarness::new().feed(b"->\r\n"))
}

/// The glyphs of [`arrow`] as a pane of its own draws them in `mode`.
pub(super) fn drawn_alone(mode: LigatureShaping) -> Vec<[f32; 4]> {
    let mut harness = ShowHarness::new();
    harness.ligatures = mode;
    let snapshot = arrow();
    harness.show_frame(&snapshot, Vec::new());
    let quads = harness
        .render_state
        .lock()
        .expect("no frame panicked")
        .glyph_quads();
    assert!(!quads.is_empty(), "setup: the text is drawn");
    quads
}

/// A config whose presets `ligated` and `plain` set ligatures on and
/// off.
fn config() -> Config {
    let preset = |ligatures| Preset {
        ligatures: Some(ligatures),
        ..Preset::default()
    };
    with_presets(
        Config::default(),
        &[("ligated", preset(true)), ("plain", preset(false))],
    )
}

fn give(live: &mut Live, pane: PaneId, name: &str) {
    let preset = PanePreset::named(name, &live.gui.config);
    live.pane_mut(pane).preset = preset;
}

/// A split window showing [`arrow`] in both panes, under [`config`].
fn split() -> (Live, PaneId, PaneId) {
    let mut live = Live::split();
    live.gui.config = config();
    let (first, second) = (live.panes[0].0, live.panes[1].0);
    let arrow = arrow();
    for id in [first, second] {
        live.pane_mut(id).arc_swap.store(Arc::clone(&arrow));
    }
    live.settle();
    (live, first, second)
}

fn damage(live: &Live, pane: PaneId) -> &PaneFrameDamage {
    &live.pane(pane).render_cache.last_frame_cursor_damage
}

/// Preview `mode` as the global setting, as an edit in Settings does.
fn preview(live: &mut Live, mode: LigatureShaping) {
    let mut next = live.gui.applied_preview.clone();
    next.ligatures = mode;
    live.gui.apply_visual_preview(
        &next,
        PreviewTrigger::Edit,
        &RecordingSink::default(),
        Some(&mut live.win),
    );
}

fn reload(live: &mut Live, config: Config) {
    live.gui.apply_config_state(config, Some(&mut live.win));
}

#[test]
fn the_two_modes_draw_the_arrow_differently() {
    assert_ne!(drawn_alone(ON), drawn_alone(OFF));
}

#[test]
fn two_panes_of_a_window_are_each_drawn_in_their_own_mode() {
    let (mut live, first, second) = split();

    give(&mut live, second, "plain");
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));
    assert_ne!(live.glyph_quads(first), live.glyph_quads(second));
}

#[test]
fn a_changed_mode_rebuilds_that_pane_alone_and_once() {
    let (mut live, first, second) = split();
    assert_eq!(live.glyph_quads(second), drawn_alone(ON), "setup");

    give(&mut live, second, "plain");
    live.frame(Vec::new());
    // Every row changed, which is reported as the pane's own area.
    assert!(
        matches!(
            damage(&live, second),
            PaneFrameDamage::Region(_) | PaneFrameDamage::Full
        ),
        "{:?}",
        damage(&live, second)
    );
    assert_eq!(damage(&live, first), &PaneFrameDamage::Unchanged);
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));

    live.frame(Vec::new());
    assert_eq!(damage(&live, second), &PaneFrameDamage::Unchanged);
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));
}

#[test]
fn a_pane_in_a_hidden_tab_takes_a_global_change_when_next_shown() {
    let mut live = Live::new(2);
    let arrow = arrow();
    let ids: Vec<_> = live.panes.iter().map(|(id, _)| *id).collect();
    for &id in &ids {
        live.pane_mut(id).arc_swap.store(Arc::clone(&arrow));
    }
    assert_eq!(draw_every_tab(&mut live), vec![drawn_alone(ON); 2], "setup");
    live.win.tabs.switch_to(0).expect("the first tab");
    live.settle();

    preview(&mut live, OFF);
    live.settle();
    assert_eq!(live.glyph_quads(ids[0]), drawn_alone(OFF));
    assert_eq!(
        live.glyph_quads(ids[1]),
        drawn_alone(ON),
        "setup: the hidden pane has not been drawn"
    );

    live.win.tabs.switch_to(1).expect("the second tab");
    live.frame(Vec::new());
    assert_eq!(live.glyph_quads(ids[1]), drawn_alone(OFF));
}

#[test]
fn a_global_preview_leaves_a_preset_pane_alone_and_cancel_reverts_the_other() {
    let (mut live, first, second) = split();
    give(&mut live, second, "ligated");
    let committed = live.gui.applied_preview.clone();

    preview(&mut live, OFF);
    live.frame(Vec::new());
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));

    live.gui.apply_visual_preview(
        &committed,
        PreviewTrigger::Revert,
        &RecordingSink::default(),
        Some(&mut live.win),
    );
    live.frame(Vec::new());
    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
}

#[test]
fn a_ligature_preview_asks_every_window_for_a_frame() {
    let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1, 1]);
    let mut next = gui.applied_preview.clone();
    next.ligatures = OFF;
    let sink = RecordingSink::default();

    gui.apply_visual_preview(&next, PreviewTrigger::Edit, &sink, None);

    let mut asked = sink.requests();
    asked.sort_by_key(|id| *id != WindowId::for_test(1));
    assert_eq!(asked, [WindowId::for_test(1), WindowId::for_test(2)]);

    let sink = RecordingSink::default();
    gui.apply_visual_preview(&next, PreviewTrigger::Edit, &sink, None);
    assert_eq!(sink.requests(), [], "nothing changed");
}

#[test]
fn a_reload_that_changes_a_presets_ligatures_reaches_its_pane() {
    let (mut live, first, second) = split();
    give(&mut live, second, "plain");
    live.frame(Vec::new());
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF), "setup");

    let mut edited = config();
    if let Some(preset) = edited.presets.by_name.get_mut("plain") {
        preset.ligatures = Some(true);
    }
    reload(&mut live, edited);
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
}

#[test]
fn a_reload_that_changes_the_global_setting_reaches_a_pane_without_a_preset() {
    let (mut live, first, second) = split();
    give(&mut live, second, "ligated");

    let mut edited = config();
    edited.font.ligatures = false;
    reload(&mut live, edited);
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
}

/// What was chosen by hand for `pane`.
fn toggled(live: &Live, pane: PaneId) -> LigatureToggle {
    live.pane(pane).ligature_toggle
}

/// Run Toggle Ligatures on the focused pane, without a key.
fn toggle_focused(live: &mut Live) {
    open_unsettled(live, KeyAction::ToggleLigatures);
}

/// Run Toggle Ligatures on `pane`, leaving it focused.
fn toggle(live: &mut Live, pane: PaneId) {
    live.win.tabs.active_tab_mut().active_pane = pane;
    toggle_focused(live);
}

/// Press and release `key` with `modifiers`, in one frame.
fn press(live: &mut Live, key: Key, modifiers: Modifiers) {
    let event = |pressed| Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    live.frame(vec![event(true), event(false)]);
}

/// Press and release a shortcut bound to Toggle Ligatures.
fn press_the_shortcut(live: &mut Live) {
    let modifiers = BindingModifiers::CTRL_SHIFT;
    let combo = KeyCombo::new(BindingKey::J, modifiers);
    let _ = live.gui.binding_map.bind(combo, KeyAction::ToggleLigatures);
    press(live, Key::J, Modifiers::CTRL | Modifiers::SHIFT);
}

/// The config freminal loads from a file holding `toml`.
fn loaded(toml: &str) -> Config {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml).expect("the file is written");
    let (config, warnings) =
        freminal_common::config::load_config_layers(&[path]).expect("the config loads");
    assert_eq!(warnings, Vec::<String>::new());
    config
}

#[test]
fn a_shortcut_bound_in_the_config_file_toggles_the_focused_pane() {
    let (mut live, first, second) = split();
    let shortcut = Modifiers::CTRL | Modifiers::ALT;
    press(&mut live, Key::F, shortcut);
    live.frame(Vec::new());
    assert_eq!(
        live.glyph_quads(first),
        drawn_alone(ON),
        "setup: not bound by default"
    );

    let edited = loaded("[keybindings]\ntoggle_ligatures = \"Ctrl+Alt+F\"\n");
    reload(&mut live, edited);
    live.settle();
    live.keys_sent();
    press(&mut live, Key::F, shortcut);
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
    assert_eq!(live.keys_sent(), [], "the program is sent nothing");
}

#[test]
fn the_command_palette_toggles_the_focused_pane_from_the_keyboard() {
    let (mut live, first, second) = split();
    assert_eq!(
        live.gui.binding_map.combo_for(KeyAction::ToggleLigatures),
        None,
        "setup: nothing is bound to the action"
    );
    live.win.tabs.active_tab_mut().active_pane = second;
    live.settle();
    live.keys_sent();

    press(&mut live, Key::P, Modifiers::CTRL | Modifiers::SHIFT);
    assert!(live.win.command_palette.is_open());
    live.settle();
    live.frame(vec![text("toggle lig")]);
    let shown = live.settle();
    assert!(shown.shows("Toggle Ligatures"), "{:?}", shown.texts);
    assert!(!shown.shows("New Tab"), "{:?}", shown.texts);

    live.frame(tap(Key::Enter));
    assert!(!live.win.command_palette.is_open());
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
    assert_eq!(live.keys_sent(), [], "the program is sent nothing");
    live.settle();
    live.frame(vec![text("x")]);
    assert_eq!(
        live.keys_sent(),
        [Sent::Typed(b"x".to_vec())],
        "the terminal has the keyboard back"
    );
}

#[test]
fn the_shortcut_toggles_what_the_focused_pane_draws_and_back() {
    let (mut live, first, second) = split();
    assert_eq!(live.focused(), first, "setup");
    live.keys_sent();

    for mode in [OFF, ON] {
        press_the_shortcut(&mut live);
        live.frame(Vec::new());

        assert_eq!(live.glyph_quads(first), drawn_alone(mode), "{mode:?}");
        assert_eq!(live.glyph_quads(second), drawn_alone(ON), "{mode:?}");
        assert_eq!(toggled(&live, second), LigatureToggle::FollowConfig);
    }
    assert_eq!(toggled(&live, first), LigatureToggle::FollowConfig);
    assert_eq!(live.keys_sent(), [], "the program is sent nothing");
}

#[test]
fn a_toggle_during_a_preview_changes_what_the_pane_is_showing() {
    let (mut live, first, _second) = split();
    preview(&mut live, OFF);
    live.frame(Vec::new());
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF), "setup");

    toggle_focused(&mut live);
    live.frame(Vec::new());

    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
}

#[cfg(unix)]
#[test]
fn a_pane_split_from_a_toggled_pane_is_not_toggled() {
    let mut live = Live::new(1);
    live.gui.args.shell = Some("/bin/sh".to_owned());
    let first = live.focused();
    toggle_focused(&mut live);

    open_unsettled(&mut live, KeyAction::SplitVertical);

    let new = live.focused();
    assert_ne!(new, first, "setup: the split opened a pane");
    assert_eq!(toggled(&live, new), LigatureToggle::FollowConfig);
    assert_eq!(live.gui.pane_ligatures(live.pane(new)), ON);
    assert_eq!(live.gui.pane_ligatures(live.pane(first)), OFF);
}

#[test]
fn a_reload_of_an_unrelated_setting_keeps_every_toggle() {
    let (mut live, first, second) = split();
    give(&mut live, second, "plain");
    toggle(&mut live, first);
    toggle(&mut live, second);

    let mut edited = config();
    edited.ui.background_opacity = 0.5;
    reload(&mut live, edited);
    live.frame(Vec::new());

    assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF));
    assert_eq!(toggled(&live, second), LigatureToggle::Set(ON));
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
}

#[test]
fn a_reload_of_the_global_setting_drops_only_the_toggles_it_reaches() {
    let (mut live, first, second) = split();
    give(&mut live, second, "ligated");
    toggle(&mut live, first);
    toggle(&mut live, second);

    let mut edited = config();
    edited.font.ligatures = false;
    reload(&mut live, edited);
    live.frame(Vec::new());

    assert_eq!(toggled(&live, first), LigatureToggle::FollowConfig);
    assert_eq!(toggled(&live, second), LigatureToggle::Set(OFF));
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));
}

#[test]
fn a_reload_of_a_presets_ligatures_drops_the_toggle_of_its_pane() {
    let (mut live, first, second) = split();
    give(&mut live, second, "plain");
    toggle(&mut live, first);
    toggle(&mut live, second);

    let mut edited = config();
    if let Some(preset) = edited.presets.by_name.get_mut("plain") {
        preset.ligatures = Some(true);
    }
    reload(&mut live, edited);
    live.frame(Vec::new());

    assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF));
    assert_eq!(toggled(&live, second), LigatureToggle::FollowConfig);
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(ON));
}

#[test]
fn a_preview_and_its_cancel_leave_a_toggle_alone() {
    let (mut live, first, _second) = split();
    toggle_focused(&mut live);
    let committed = live.gui.applied_preview.clone();

    preview(&mut live, OFF);
    live.frame(Vec::new());
    assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF));

    live.gui.apply_visual_preview(
        &committed,
        PreviewTrigger::Revert,
        &RecordingSink::default(),
        Some(&mut live.win),
    );
    live.frame(Vec::new());
    assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF));
    assert_eq!(live.glyph_quads(first), drawn_alone(OFF));
}

#[test]
fn applying_a_previewed_setting_drops_a_toggle() {
    let (mut live, first, _second) = split();
    toggle_focused(&mut live);
    preview(&mut live, OFF);

    let mut applied = config();
    applied.font.ligatures = false;
    reload(&mut live, applied);

    assert_eq!(toggled(&live, first), LigatureToggle::FollowConfig);
}

#[test]
fn switching_a_panes_preset_drops_its_toggle_even_for_the_same_mode() {
    let (mut live, first, second) = split();
    toggle(&mut live, first);

    for to in [
        PresetSelection::Named("ligated".to_owned()),
        PresetSelection::NoPreset,
    ] {
        toggle(&mut live, second);
        assert_eq!(toggled(&live, second), LigatureToggle::Set(OFF), "setup");

        let choice = PresetPickerOutcome::Switch {
            pane: second,
            to: to.clone(),
        };
        live.gui.apply_preset_choice(&mut live.win, choice);
        live.frame(Vec::new());

        assert_eq!(
            toggled(&live, second),
            LigatureToggle::FollowConfig,
            "{to:?}"
        );
        assert_eq!(live.glyph_quads(second), drawn_alone(ON), "{to:?}");
        assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF), "{to:?}");
    }
}

#[test]
fn a_saved_layout_says_nothing_of_a_toggle() {
    let mut live = Live::new(1);
    let saved = |live: &mut Live| {
        live.gui.save_layout_to_library("toggled", &mut live.win);
        std::fs::read_to_string(live.layout_library().join("toggled.toml"))
            .expect("the layout was saved")
    };
    let before = saved(&mut live);

    toggle_focused(&mut live);
    let after = saved(&mut live);

    assert_eq!(after, before);
    assert!(!after.contains("ligature"), "{after}");
}

#[test]
fn switching_a_panes_preset_changes_what_it_draws() {
    let (mut live, first, second) = split();

    for (to, mode) in [
        (PresetSelection::Named("plain".to_owned()), OFF),
        (PresetSelection::NoPreset, ON),
    ] {
        let choice = PresetPickerOutcome::Switch {
            pane: second,
            to: to.clone(),
        };
        live.gui.apply_preset_choice(&mut live.win, choice);
        live.frame(Vec::new());

        assert_eq!(live.glyph_quads(second), drawn_alone(mode), "{to:?}");
        assert_eq!(live.glyph_quads(first), drawn_alone(ON), "{to:?}");
    }
}

/// `config()` with the presets `ligated` and `plain` renamed or deleted.
fn without_the_presets() -> [(&'static str, Config); 2] {
    let mut renamed = config();
    for (name, preset) in std::mem::take(&mut renamed.presets.by_name) {
        renamed
            .presets
            .by_name
            .insert(format!("{name}-renamed"), preset);
    }
    let mut deleted = config();
    deleted.presets.by_name.clear();
    [("renamed", renamed), ("deleted", deleted)]
}

#[test]
fn a_toggle_outlives_its_preset_only_if_the_global_mode_is_the_presets() {
    for (what, edited) in without_the_presets() {
        let (mut live, first, second) = split();
        give(&mut live, first, "ligated");
        give(&mut live, second, "plain");
        toggle(&mut live, first);
        toggle(&mut live, second);

        reload(&mut live, edited);
        live.frame(Vec::new());

        // The global mode is on, as `ligated` set and `plain` did not.
        assert_eq!(toggled(&live, first), LigatureToggle::Set(OFF), "{what}");
        assert_eq!(
            toggled(&live, second),
            LigatureToggle::FollowConfig,
            "{what}"
        );
        assert_eq!(live.glyph_quads(first), drawn_alone(OFF), "{what}");
        assert_eq!(live.glyph_quads(second), drawn_alone(ON), "{what}");
    }
}

#[test]
fn toggling_in_a_zoomed_tab_leaves_the_hidden_pane_alone() {
    let (mut live, first, second) = split();
    live.win.tabs.active_tab_mut().active_pane = second;
    open_unsettled(&mut live, KeyAction::ZoomPane);
    assert_eq!(
        live.win.tabs.active_tab().zoomed_pane,
        Some(second),
        "setup"
    );
    live.settle();

    toggle_focused(&mut live);
    live.frame(Vec::new());
    assert_eq!(toggled(&live, second), LigatureToggle::Set(OFF));
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));

    open_unsettled(&mut live, KeyAction::ZoomPane);
    assert_eq!(live.win.tabs.active_tab().zoomed_pane, None, "setup");
    live.settle();

    assert_eq!(toggled(&live, first), LigatureToggle::FollowConfig);
    assert_eq!(live.glyph_quads(first), drawn_alone(ON));
    assert_eq!(live.glyph_quads(second), drawn_alone(OFF));
}
