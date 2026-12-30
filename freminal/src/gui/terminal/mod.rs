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
mod held_keys;
pub(crate) mod input;
mod key_event_builder;
pub(crate) mod key_identity;
mod key_input;
pub(in crate::gui) mod keyboard_handoff;
pub(crate) mod middle_click;
mod password_lock;
mod plain_overlay_paint;
pub(crate) mod primary_selection;
mod prompt_click;
pub(crate) mod pty_mouse_report;
pub(in crate::gui) mod reported_presses;
pub(crate) mod search_damage;
pub(crate) mod shift_override;
pub(crate) mod widget;

#[cfg(test)]
mod key_vector_tests;
#[cfg(all(test, feature = "gl-recording"))]
mod render_state_retire_tests;

#[doc(hidden)]
pub use frame_dirty::dirty_bench;
pub use widget::FreminalTerminalWidget;
pub use widget::SplitBorderHover;
#[doc(hidden)]
pub use widget::damage_bench;
pub use widget::{PaneRenderCache, RenderState, new_render_state};
