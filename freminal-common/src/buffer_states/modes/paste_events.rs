// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Paste events (`?5522`): the mode that asks the terminal to hand a paste to
//! the application as a kitty clipboard packet instead of typing it.
//!
//! See the paste events ancillary specification:
//! <https://rockorager.dev/misc/bracketed-paste-mime/>.

use core::fmt;

use crate::buffer_states::{mode::SetMode, modes::ReportMode};

/// Paste events (`?5522`).
///
/// - `DECSET ?5522` turns paste events on.
/// - `DECRST ?5522` turns them off.
/// - `DECRQM ?5522` reports `1` while set and `2` while reset; an application
///   reads any other answer (`0`, `4`) as "the terminal does not have the
///   protocol".
#[derive(Debug, Default, Eq, PartialEq, Clone, Copy)]
pub enum PasteEvents {
    #[default]
    /// Pastes are typed as before — DECRST `?5522` (default).
    Disabled,
    /// Pastes are reported as clipboard packets — DECSET `?5522`.
    Enabled,
    /// DECRQM query.
    Query,
}

impl PasteEvents {
    #[must_use]
    pub const fn new(mode: &SetMode) -> Self {
        match mode {
            SetMode::DecSet => Self::Enabled,
            SetMode::DecRst => Self::Disabled,
            SetMode::DecQuery => Self::Query,
        }
    }
}

impl ReportMode for PasteEvents {
    fn report(&self, override_mode: Option<SetMode>) -> String {
        override_mode.map_or_else(
            || match self {
                Self::Enabled => String::from("?5522;1$y"),
                Self::Disabled => String::from("?5522;2$y"),
                Self::Query => String::from("?5522;0$y"),
            },
            |override_mode| match override_mode {
                SetMode::DecSet => String::from("?5522;1$y"),
                SetMode::DecRst => String::from("?5522;2$y"),
                SetMode::DecQuery => String::from("?5522;0$y"),
            },
        )
    }
}

impl fmt::Display for PasteEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enabled => write!(f, "Paste Events (DEC 5522) Enabled"),
            Self::Disabled => write!(f, "Paste Events (DEC 5522) Disabled"),
            Self::Query => write!(f, "Paste Events (DEC 5522) Query"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PasteEvents;
    use crate::buffer_states::{mode::SetMode, modes::ReportMode};

    #[test]
    fn defaults_to_disabled() {
        assert_eq!(PasteEvents::default(), PasteEvents::Disabled);
    }

    #[test]
    fn new_follows_the_set_mode() {
        assert_eq!(PasteEvents::new(&SetMode::DecSet), PasteEvents::Enabled);
        assert_eq!(PasteEvents::new(&SetMode::DecRst), PasteEvents::Disabled);
        assert_eq!(PasteEvents::new(&SetMode::DecQuery), PasteEvents::Query);
    }

    /// kitty answers 1 when set and 2 when reset; neither is 0 or 4, which an
    /// application reads as "unsupported".
    #[test]
    fn decrpm_reports_one_when_set_and_two_when_reset() {
        assert_eq!(PasteEvents::Enabled.report(None), "?5522;1$y");
        assert_eq!(PasteEvents::Disabled.report(None), "?5522;2$y");
        assert_eq!(
            PasteEvents::Enabled.report(Some(SetMode::DecRst)),
            "?5522;2$y"
        );
        assert_eq!(
            PasteEvents::Disabled.report(Some(SetMode::DecSet)),
            "?5522;1$y"
        );
    }

    #[test]
    fn display_names_the_mode() {
        for variant in [
            PasteEvents::Enabled,
            PasteEvents::Disabled,
            PasteEvents::Query,
        ] {
            assert!(format!("{variant}").contains("5522"), "{variant:?}");
        }
    }
}
