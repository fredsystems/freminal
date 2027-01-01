// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether a pane is in hints mode.

use super::HintsState;

/// Hints mode, as one pane has it.
#[derive(Debug, Default)]
pub(in crate::gui) enum HintsMode {
    /// Not in the mode.
    #[default]
    Closed,
    /// The mode has the keyboard and has not searched the screen yet: that
    /// needs the snapshot and fold layout of the pane's next frame.
    Opening,
    /// The screen has been searched.
    Open(Box<HintsState>),
}

impl HintsMode {
    /// Ask for the mode. One that is open already keeps its tags.
    pub(in crate::gui) fn open(&mut self) {
        if matches!(self, Self::Closed) {
            *self = Self::Opening;
        }
    }

    /// Leave the mode.
    pub(in crate::gui) fn close(&mut self) {
        *self = Self::Closed;
    }

    /// Forget a mode that was asked for and has not been drawn yet.
    pub(in crate::gui) fn drop_request(&mut self) {
        if matches!(self, Self::Opening) {
            self.close();
        }
    }

    /// Whether the mode has the keyboard: it does as soon as it is asked for.
    pub(in crate::gui) const fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }
}
