// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Terminal widget module — split into focused sub-modules.
//!
//! The public surface of this module exports the main [`FreminalTerminalWidget`]
//! as well as pane-specific rendering types (`PaneRenderCache`, `RenderState`,
//! and `new_render_state`) required by the multi-pane GUI architecture.

mod alt_text;
pub(crate) mod coords;
pub mod cursor_appearance;
pub(crate) mod cursor_blink;
pub(crate) mod frame_dirty;
pub(crate) mod input;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "consumed by the key input path once it sends KeyEvent; TODO(137.17)"
    )
)]
mod key_event_builder;
pub mod key_identity;
pub(crate) mod pty_mouse_report;
pub(crate) mod search_damage;
pub(crate) mod widget;

#[cfg(test)]
mod key_vector_tests;
#[cfg(all(test, feature = "gl-recording"))]
mod render_state_retire_tests;

pub use widget::FreminalTerminalWidget;
pub use widget::SplitBorderHover;
#[doc(hidden)]
pub use widget::damage_bench;
pub use widget::{PaneRenderCache, RenderState, new_render_state};
