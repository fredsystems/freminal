// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Keyboard scrolling for a Settings tab that is taller than its window.

use egui::style::ScrollAnimation;
use egui::{Key, Response, Ui};

/// How to scroll a tab where nothing in it can take the focus.
pub(super) const SCROLL_HINT: &str = "PageUp and PageDown scroll this list.";

/// Scroll a widget into view when the keyboard reaches it: egui does not.
pub(super) fn keep_in_view(response: Response) -> Response {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response
}

/// Move the surrounding scroll area a page on `PageUp` or `PageDown`.
pub(super) fn scroll_by_keys(ui: &Ui) {
    let page = ui.clip_rect().height() * 0.8;
    let delta = ui.input(|input| {
        if input.key_pressed(Key::PageDown) {
            Some(-page)
        } else {
            input.key_pressed(Key::PageUp).then_some(page)
        }
    });
    if let Some(delta) = delta {
        ui.scroll_with_delta_animation(egui::vec2(0.0, delta), ScrollAnimation::none());
    }
}
