// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether plain-text URLs in terminal output become links.

use crate::config::UiConfig;

/// Whether text that looks like a URL is made a link.
///
/// Links that a program declares itself (OSC 8) do not depend on this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UrlDetection {
    /// Text is searched for URLs, and those found are links.
    #[default]
    Enabled,
    /// Text is not searched.
    Disabled,
}

impl UrlDetection {
    /// The value `[ui] auto_detect_urls` asks for.
    #[must_use]
    pub const fn from_config(ui: &UiConfig) -> Self {
        if ui.auto_detect_urls {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

#[cfg(test)]
mod tests {
    use super::UrlDetection;
    use crate::config::UiConfig;

    #[test]
    fn the_config_toggle_selects_the_state() {
        for (auto_detect_urls, expected) in [
            (true, UrlDetection::Enabled),
            (false, UrlDetection::Disabled),
        ] {
            let ui = UiConfig {
                auto_detect_urls,
                ..UiConfig::default()
            };
            assert_eq!(UrlDetection::from_config(&ui), expected);
        }
    }

    #[test]
    fn the_default_is_the_one_an_empty_config_asks_for() {
        assert_eq!(
            UrlDetection::default(),
            UrlDetection::from_config(&UiConfig::default())
        );
    }
}
