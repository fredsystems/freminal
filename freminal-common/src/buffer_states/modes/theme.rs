// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The terminal's colour scheme (dark or light) and the `?2031` mode that asks
//! for an unsolicited report when it changes.
//!
//! See the contour "Dark and Light Mode detection" extension:
//! <https://contour-terminal.org/vt-extensions/color-palette-update-notifications/>.

use core::fmt;

use crate::buffer_states::{mode::SetMode, modes::ReportMode};

/// The terminal's effective colour scheme.
///
/// This is the scheme the user sees: the configured `[theme] mode` when it is
/// `dark` or `light`, and the operating system's preference when it is `auto`.
/// It is what `CSI ? 996 n` answers and what the `?2031` notification reports.
///
/// The same type also names the scheme the operating system asks for, which is
/// the preference that `[theme] mode = "auto"` follows.
#[derive(Debug, Default, Eq, PartialEq, Clone, Copy)]
pub enum ColorScheme {
    /// A dark background with light text. Matches the default `[theme] mode`.
    #[default]
    Dark,
    /// A light background with dark text.
    Light,
}

impl ColorScheme {
    /// The body of the colour-scheme report, `? 997 ; Ps n` without the CSI
    /// introducer: `Ps = 1` for dark and `Ps = 2` for light.
    #[must_use]
    pub const fn report_body(self) -> &'static str {
        match self {
            Self::Dark => "?997;1n",
            Self::Light => "?997;2n",
        }
    }
}

/// Colour Palette Update Notifications (`?2031`).
///
/// When enabled, the terminal sends `CSI ? 997 ; Ps n` unprompted each time
/// its effective [`ColorScheme`] changes.
#[derive(Debug, Default, Eq, PartialEq, Clone, Copy)]
pub enum ColorSchemeReporting {
    #[default]
    /// No unsolicited report — DECRST `?2031` (default).
    Disabled,
    /// Report every colour-scheme change — DECSET `?2031`.
    Enabled,
    /// DECRQM query.
    Query,
}

impl ColorSchemeReporting {
    #[must_use]
    pub const fn new(mode: &SetMode) -> Self {
        match mode {
            SetMode::DecSet => Self::Enabled,
            SetMode::DecRst => Self::Disabled,
            SetMode::DecQuery => Self::Query,
        }
    }
}

impl ReportMode for ColorSchemeReporting {
    fn report(&self, override_mode: Option<SetMode>) -> String {
        override_mode.map_or_else(
            || match self {
                Self::Enabled => String::from("?2031;1$y"),
                Self::Disabled => String::from("?2031;2$y"),
                Self::Query => String::from("?2031;0$y"),
            },
            |override_mode| match override_mode {
                SetMode::DecSet => String::from("?2031;1$y"),
                SetMode::DecRst => String::from("?2031;2$y"),
                SetMode::DecQuery => String::from("?2031;0$y"),
            },
        )
    }
}

impl fmt::Display for ColorSchemeReporting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enabled => write!(f, "Colour Scheme Reporting (DEC 2031) Enabled"),
            Self::Disabled => write!(f, "Colour Scheme Reporting (DEC 2031) Disabled"),
            Self::Query => write!(f, "Colour Scheme Reporting (DEC 2031) Query"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ColorScheme, ColorSchemeReporting};
    use crate::buffer_states::{mode::SetMode, modes::ReportMode};

    #[test]
    fn report_body_follows_the_contour_values() {
        assert_eq!(ColorScheme::Dark.report_body(), "?997;1n");
        assert_eq!(ColorScheme::Light.report_body(), "?997;2n");
    }

    #[test]
    fn reporting_defaults_to_disabled() {
        assert_eq!(
            ColorSchemeReporting::default(),
            ColorSchemeReporting::Disabled
        );
        assert_eq!(ColorScheme::default(), ColorScheme::Dark);
    }

    #[test]
    fn decrpm_reports_set_and_reset() {
        assert_eq!(ColorSchemeReporting::Enabled.report(None), "?2031;1$y");
        assert_eq!(ColorSchemeReporting::Disabled.report(None), "?2031;2$y");
        assert_eq!(
            ColorSchemeReporting::Enabled.report(Some(SetMode::DecQuery)),
            "?2031;0$y"
        );
    }
}
