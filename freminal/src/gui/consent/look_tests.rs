// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a prompt says can be read: the colour each text is painted in, against
//! what it is painted on, in every built-in theme.

use std::sync::Arc;

use egui::{Color32, Shape};
use freminal_common::buffer_states::consent::{
    ClaimedText, ClipboardLocation, ClipboardOperation, ConsentId, ConsentProtocol,
    ImageFileMedium, RequestedKind, SessionChoice, ShownPath,
};
use freminal_common::gui_theme::StyleProfile;
use freminal_common::themes::{all_themes, contrast_ratio};

use super::{
    BroadcastPrompt, ClosePrompt, ConsentArrival, ConsentOrigin, ConsentQueue, PromptNames,
    ProtocolPrompt, ReplyPath,
};
use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
use crate::gui::close_guard::{CloseScope, RunningCommandInfo};
use crate::gui::layout_ops::RequestedLayout;
use crate::gui::panes::PaneId;
use crate::gui::tabs::TabId;

/// The least contrast at which text of this size is legible.
const LEGIBLE: f32 = 4.5;

/// A text as it is painted.
#[derive(Debug)]
struct Seen {
    text: String,
    /// The colour of its glyphs.
    ink: Color32,
    /// The last opaque fill painted under it, if any.
    ground: Option<Color32>,
}

fn look_at(shape: &Shape, fills: &mut Vec<(egui::Rect, Color32)>, seen: &mut Vec<Seen>) {
    match shape {
        Shape::Rect(rect) if rect.fill.a() == 255 => fills.push((rect.rect, rect.fill)),
        Shape::Text(text) => {
            let corner = text.galley.rows.iter().find_map(|row| {
                let visuals = &row.visuals;
                let glyphs = visuals.glyph_vertex_range.clone();
                visuals.mesh.vertices.get(glyphs)?.first()
            });
            let own = corner.map(|corner| corner.color);
            let middle = text.visual_bounding_rect().center();
            let under = fills.iter().rev().find(|(rect, _)| rect.contains(middle));
            seen.push(Seen {
                text: text.galley.text().to_owned(),
                ink: text
                    .override_text_color
                    .or_else(|| own.filter(|&color| color != Color32::PLACEHOLDER))
                    .unwrap_or(text.fallback_color)
                    .gamma_multiply(text.opacity_factor),
                ground: under.map(|(_, fill)| *fill),
            });
        }
        Shape::Vec(shapes) => {
            for shape in shapes {
                look_at(shape, fills, seen);
            }
        }
        _ => {}
    }
}

/// Every text of the prompt once it is fully shown and can be answered.
fn shown(queue: &mut ConsentQueue, ctx: &egui::Context) -> Vec<Seen> {
    let mut seen = Vec::new();
    for time in [0.0, 1.0, 2.0, 3.0] {
        let raw = egui::RawInput {
            time: Some(time),
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            let _ = queue.show(ui.ctx());
        });
        seen.clear();
        let mut fills = Vec::new();
        for clipped in &output.shapes {
            look_at(&clipped.shape, &mut fills, &mut seen);
        }
        output.drop_without_applying_deltas();
    }
    seen
}

fn close(scope: CloseScope) -> ConsentQueue {
    let mut queue = ConsentQueue::default();
    queue.open_close(ClosePrompt {
        scope,
        running: vec![RunningCommandInfo {
            pane_id: PaneId::first(),
            tab_id: TabId::first(),
            tab_name: "work".to_owned(),
            command: "make".to_owned(),
            elapsed: None,
        }],
    });
    queue
}

fn broadcast() -> ConsentQueue {
    let mut queue = ConsentQueue::default();
    queue.open_broadcast(BroadcastPrompt {
        tab_id: TabId::first(),
        pane_count: 2,
    });
    queue
}

/// A prompt a program asked for. Its pane is gone, which drawing does not ask.
fn protocol(protocol: ConsentProtocol) -> ConsentQueue {
    let (tx, _rx) = crossbeam_channel::unbounded();
    let arrival = ConsentArrival {
        origin: ConsentOrigin::first_for_test(),
        reply: ReplyPath::new(&Arc::new(tx)),
        id: ConsentId::new(1),
        protocol,
        session: SessionChoice::NotOffered,
    };
    let names = PromptNames {
        tab_position: 1,
        pane_position: 1,
        tab_title: ClaimedText::name("T"),
        pane_title: ClaimedText::name("P"),
    };
    let mut queue = ConsentQueue::default();
    queue.open_protocol(ProtocolPrompt::new(arrival, names));
    queue
}

/// Every text of a prompt is legible, apart from the notes in the fainter
/// colour and the warnings, which are not yet in every theme.
fn assert_what_a_prompt_says_is_legible(profile: StyleProfile) {
    let clipboard = ConsentProtocol::Clipboard {
        operation: ClipboardOperation::Read,
        location: ClipboardLocation::Clipboard,
        name: None,
    };
    let image = ConsentProtocol::ImageFile {
        medium: ImageFileMedium::File,
        shown: ShownPath::new("/tmp/image.png"),
    };
    let receive = ConsentProtocol::file_receive_kinds([("/home/me/notes", RequestedKind::File)]);
    let gui_theme = profile.defaults();
    for theme in all_themes() {
        let visuals = build_visuals(&gui_theme, theme, 1.0);
        let noted = [visuals.weak_text_color(), visuals.warn_fg_color];
        for (mut queue, says) in [
            (close(CloseScope::Window), ["has a running command", "make"]),
            (
                close(CloseScope::LoadLayout(RequestedLayout::for_test("Dev"))),
                ["closes every tab in this window", "make"],
            ),
            (
                close(CloseScope::WindowUnsavedSettings),
                ["unsaved changes"; 2],
            ),
            (broadcast(), ["You are about to broadcast"; 2]),
            (protocol(clipboard.clone()), ["A program in tab 1"; 2]),
            (
                protocol(image.clone()),
                ["A program in tab 1", "/tmp/image.png"],
            ),
            (
                protocol(receive.clone()),
                ["A program in tab 1", "/home/me/notes"],
            ),
        ] {
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| {
                style.visuals = visuals.clone();
                apply_chrome_spacing(style, &gui_theme);
            });
            let seen = shown(&mut queue, &ctx);
            for text in says {
                let said = seen.iter().find(|seen| seen.text.contains(text));
                let said = said.unwrap_or_else(|| panic!("{text:?} is in {seen:?}"));
                assert!(!noted.contains(&said.ink), "{}: {said:?}", theme.slug);
            }
            for seen in seen.iter().filter(|seen| !noted.contains(&seen.ink)) {
                let (ink, ground) = (seen.ink, seen.ground.unwrap_or(visuals.window_fill));
                let contrast = contrast_ratio(
                    (ink.r(), ink.g(), ink.b()),
                    (ground.r(), ground.g(), ground.b()),
                );
                assert!(
                    contrast >= LEGIBLE && ink.a() == 255,
                    "{} {profile:?} {contrast:.2}: {seen:?}",
                    theme.slug
                );
            }
        }
    }
}

#[test]
fn what_a_prompt_says_is_legible_in_every_theme_in_modern() {
    assert_what_a_prompt_says_is_legible(StyleProfile::Modern);
}

#[test]
fn what_a_prompt_says_is_legible_in_every_theme_in_retro() {
    assert_what_a_prompt_says_is_legible(StyleProfile::Retro);
}
