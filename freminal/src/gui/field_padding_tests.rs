// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The padding of the text fields a terminal window shows. Those of the
//! Settings window are looked at in `settings/look_tests.rs`.

use freminal_common::gui_theme::StyleProfile;
use freminal_common::keybindings::KeyAction;
use freminal_common::themes::CATPPUCCIN_MOCHA;

use super::chrome_style::apply_chrome;
use super::consent::PastePrompt;
use super::fonts::ChromeFonts;
use super::live_window::{Live, open_unsettled};
use super::paste_guard::{PasteAnalysis, PasteTarget};
use super::test_support::{fields_of, is_padded};

/// What the prompt for a paste does with the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteStage {
    /// It shows it.
    Preview,
    /// It lets it be edited.
    Editing,
}

/// What has a text field over the terminal.
#[derive(Debug, Clone, Copy)]
enum FieldSurface {
    /// What a key action opens.
    Action(KeyAction),
    /// The prompt for a paste.
    Paste(PasteStage),
}

const ALL: [FieldSurface; 10] = [
    FieldSurface::Action(KeyAction::OpenSearch),
    FieldSurface::Action(KeyAction::OpenCommandPalette),
    FieldSurface::Action(KeyAction::LoadLayout),
    FieldSurface::Action(KeyAction::NewTabWithPreset),
    FieldSurface::Action(KeyAction::SwitchPreset),
    FieldSurface::Action(KeyAction::ShowCommandHistory),
    FieldSurface::Action(KeyAction::SaveLayout),
    FieldSurface::Action(KeyAction::AddTabToNewGroup),
    FieldSurface::Paste(PasteStage::Preview),
    FieldSurface::Paste(PasteStage::Editing),
];

#[test]
fn every_field_over_the_terminal_has_the_profiles_padding() {
    for profile in [StyleProfile::Modern, StyleProfile::Retro] {
        for surface in ALL {
            let mut live = Live::new(2);
            let theme = profile.defaults();
            let _fonts = ChromeFonts::without_system_fonts(&live.ctx, None);
            apply_chrome(&live.ctx, &theme, &CATPPUCCIN_MOCHA, 1.0);
            live.gui.gui_theme = theme;
            live.ctx.enable_accesskit();
            match surface {
                FieldSurface::Action(action) => open_unsettled(&mut live, action),
                FieldSurface::Paste(stage) => {
                    let target = PasteTarget {
                        tab_id: live.win.tabs.active_tab().id,
                        pane_id: live.focused(),
                    };
                    let analysis = PasteAnalysis::Patterns {
                        matched: vec!["sudo".to_owned()],
                    };
                    live.win.consent.open_paste(PastePrompt::new(
                        "sudo ls".to_owned(),
                        analysis,
                        target,
                    ));
                    if stage == PasteStage::Editing {
                        let edit = live.settle().at("Edit and Paste");
                        live.click(edit);
                        assert!(
                            !live
                                .settle()
                                .texts
                                .iter()
                                .any(|(text, _)| text == "Edit and Paste"),
                            "setup: it is being edited"
                        );
                    }
                }
            }
            let shown = live.settle();
            let case = format!("{profile:?} {surface:?}");
            let fields = fields_of(shown.accessibility.as_ref().expect("a tree"));
            assert_eq!(fields.len(), 1, "{case}: {fields:?}");
            let padding = live.ctx.global_style().spacing.button_padding;
            let mut texts = shown.painted.iter();
            assert!(
                texts.any(|text| is_padded(fields[0], text.rect.min, padding)),
                "{case}: {fields:?} {:?}",
                shown.painted
            );
        }
    }
}

/// Retro's field grows by a point when it is focused, its border being of
/// another width then.
#[test]
fn a_field_of_modern_is_as_large_hovered_and_focused_as_at_rest() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum FieldInteraction {
        Resting,
        Hovered,
        Focused,
    }

    let ctx = egui::Context::default();
    let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
    apply_chrome(
        &ctx,
        &StyleProfile::Modern.defaults(),
        &CATPPUCCIN_MOCHA,
        1.0,
    );
    let mut text = "text".to_owned();
    let mut draw = |state| {
        let at = match state {
            FieldInteraction::Hovered => egui::pos2(30.0, 15.0),
            FieldInteraction::Resting | FieldInteraction::Focused => egui::pos2(500.0, 500.0),
        };
        let mut drawn = None;
        for _ in 0..3 {
            let input = egui::RawInput {
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let field = ui.text_edit_singleline(&mut text);
                if state == FieldInteraction::Focused {
                    field.request_focus();
                }
                let below = ui.label("below").rect;
                drawn = Some((field.hovered(), field.has_focus(), field.rect, below));
            })
            .drop_without_applying_deltas();
        }
        let (hovered, focused, field, below) = drawn.expect("it was drawn");
        assert_eq!(hovered, state == FieldInteraction::Hovered, "setup");
        assert_eq!(focused, state == FieldInteraction::Focused, "setup");
        (field, below)
    };
    let resting = draw(FieldInteraction::Resting);
    for state in [FieldInteraction::Hovered, FieldInteraction::Focused] {
        assert_eq!(draw(state), resting, "{state:?}");
    }
}
