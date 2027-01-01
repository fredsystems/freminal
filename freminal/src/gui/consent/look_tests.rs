// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a prompt asks can be read: the colour each prompt's question is
//! painted in, against the window it is painted on, in every built-in theme.

use std::sync::Arc;

use egui::{Color32, Shape};
use freminal_common::buffer_states::consent::{
    ClaimedText, ClipboardLocation, ClipboardOperation, ConsentId, ConsentProtocol, SessionChoice,
};
use freminal_common::gui_theme::StyleProfile;
use freminal_common::themes::{all_themes, contrast_ratio};

use super::{
    BroadcastPrompt, ClosePrompt, ConsentArrival, ConsentOrigin, ConsentQueue, PromptNames,
    ProtocolPrompt, ReplyPath,
};
use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
use crate::gui::close_guard::{CloseScope, RunningCommandInfo};
use crate::gui::panes::PaneId;
use crate::gui::tabs::TabId;

/// The least contrast at which text of this size is legible.
const LEGIBLE: f32 = 4.5;

/// A text as it is painted: what it says, and the colour of its glyphs.
fn texts(shape: &Shape, out: &mut Vec<(String, Color32)>) {
    match shape {
        Shape::Text(text) => {
            let corner = text.galley.rows.iter().find_map(|row| {
                let visuals = &row.visuals;
                let glyphs = visuals.glyph_vertex_range.clone();
                visuals.mesh.vertices.get(glyphs)?.first()
            });
            let own = corner.map(|corner| corner.color);
            let ink = text
                .override_text_color
                .or_else(|| own.filter(|&color| color != Color32::PLACEHOLDER))
                .unwrap_or(text.fallback_color)
                .gamma_multiply(text.opacity_factor);
            out.push((text.galley.text().to_owned(), ink));
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
        _ => {}
    }
}

/// The colour the text that holds `question` is painted in once the
/// prompt is fully shown.
fn ink_of(queue: &mut ConsentQueue, ctx: &egui::Context, question: &str) -> Color32 {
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
        for clipped in &output.shapes {
            texts(&clipped.shape, &mut seen);
        }
        output.drop_without_applying_deltas();
    }
    seen.iter()
        .find(|(text, _)| text.contains(question))
        .unwrap_or_else(|| panic!("{question:?} is painted: {seen:?}"))
        .1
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

/// A prompt a program asked for. The sender keeps its pane alive.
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

#[test]
fn what_a_prompt_asks_is_legible_in_every_theme() {
    let clipboard = ConsentProtocol::Clipboard {
        operation: ClipboardOperation::Read,
        location: ClipboardLocation::Clipboard,
        name: None,
    };
    for profile in [StyleProfile::Modern, StyleProfile::Retro] {
        let gui_theme = profile.defaults();
        for theme in all_themes() {
            let visuals = build_visuals(&gui_theme, theme, 1.0);
            let window = visuals.window_fill;
            for (mut queue, question) in [
                (close(CloseScope::Window), "1 pane has a running command"),
                (close(CloseScope::WindowUnsavedSettings), "unsaved changes"),
                (broadcast(), "You are about to broadcast"),
                (protocol(clipboard.clone()), "A program in tab 1, pane 1"),
            ] {
                let ctx = egui::Context::default();
                ctx.global_style_mut(|style| {
                    style.visuals = visuals.clone();
                    apply_chrome_spacing(style, &gui_theme);
                });
                let ink = ink_of(&mut queue, &ctx, question);
                let contrast = contrast_ratio(
                    (ink.r(), ink.g(), ink.b()),
                    (window.r(), window.g(), window.b()),
                );
                assert!(
                    contrast >= LEGIBLE && ink.a() == 255,
                    "{} {profile:?} {question:?}: {contrast:.2}",
                    theme.slug
                );
            }
        }
    }
}
