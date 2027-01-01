// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The painters the chrome's surfaces are drawn with.
//!
//! [`crate::gui::chrome_style`] maps a theme and a style profile onto egui's
//! `Visuals`, which stock widgets read. This module draws what stock widgets
//! do not: each painter takes its shape from the profile
//! ([`surface::ChromeShape`]) and its colours from the live `Visuals`, or from
//! its caller where it sits on a fill only the caller knows, so a surface built
//! from them follows the profile and the theme without holding either. The
//! pane borders and pane title bars are over the terminal, not the chrome, and
//! take their colours from the theme itself.
//!
//! What only one surface has stays with that surface: the tab strip's gaps,
//! dividers and group line are in `tab_geometry`.

pub(in crate::gui) mod badge;
pub(in crate::gui) mod card_label;
pub(in crate::gui) mod close_button;
pub(in crate::gui) mod drop_prompt;
pub(in crate::gui) mod pane_border;
pub(in crate::gui) mod pane_title_bar;
pub(in crate::gui) mod prose;
pub(in crate::gui) mod row;
pub(in crate::gui) mod size_readout;
pub(in crate::gui) mod surface;
pub(in crate::gui) mod tab;
