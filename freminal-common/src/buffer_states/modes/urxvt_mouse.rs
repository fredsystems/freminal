// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::buffer_states::{mode::SetMode, modes::ReportMode};
use core::fmt;

/// urxvt mouse encoding (`?1015`).
///
/// Freminal recognises the mode but never implements the encoding: its
/// reports (`CSI Cb ; Cx ; Cy M`) clash with DL, SD and window manipulation,
/// and `?1006` (SGR) replaces it. Since the mode can never be set, DECRQM
/// answers "permanently reset" (Ps=4) whatever was requested, as it does for
/// DECSCLM.
#[derive(Debug, Eq, PartialEq, Default, Clone)]
pub enum UrxvtMouse {
    /// `CSI ? 1015 h`
    Set,
    /// `CSI ? 1015 l`
    #[default]
    Reset,
    /// `CSI ? 1015 $ p`
    Query,
}

impl ReportMode for UrxvtMouse {
    fn report(&self, _override_mode: Option<SetMode>) -> String {
        String::from("?1015;4$y")
    }
}

impl UrxvtMouse {
    #[must_use]
    pub const fn new(mode: &SetMode) -> Self {
        match mode {
            SetMode::DecSet => Self::Set,
            SetMode::DecRst => Self::Reset,
            SetMode::DecQuery => Self::Query,
        }
    }
}

impl fmt::Display for UrxvtMouse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Set => write!(f, "Set urxvt Mouse Encoding (?1015)"),
            Self::Reset => write!(f, "Reset urxvt Mouse Encoding (?1015)"),
            Self::Query => write!(f, "Query urxvt Mouse Encoding (?1015)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_reports_permanently_reset() {
        for mode in [UrxvtMouse::Set, UrxvtMouse::Reset, UrxvtMouse::Query] {
            assert_eq!(mode.report(None), "?1015;4$y");
            assert_eq!(mode.report(Some(SetMode::DecSet)), "?1015;4$y");
        }
    }

    #[test]
    fn new_maps_each_request() {
        assert_eq!(UrxvtMouse::new(&SetMode::DecSet), UrxvtMouse::Set);
        assert_eq!(UrxvtMouse::new(&SetMode::DecRst), UrxvtMouse::Reset);
        assert_eq!(UrxvtMouse::new(&SetMode::DecQuery), UrxvtMouse::Query);
    }
}
