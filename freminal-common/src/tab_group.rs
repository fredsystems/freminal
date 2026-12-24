// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Colours a tab group can take.
//!
//! A tab group's colour is chosen from a small fixed set rather than being an
//! arbitrary RGB value, so that it can always be resolved from the active
//! terminal theme's palette and stay legible whatever theme is in use.

use serde::{Deserialize, Serialize};

/// The colour of a tab group.
///
/// Seven of the variants name an ANSI palette slot of the terminal theme in
/// use, so a group follows the theme.  [`TabGroupColor::Orange`] has no ANSI
/// slot and is derived from the palette instead.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabGroupColor {
    /// The theme's red.
    Red,
    /// The theme's green.
    Green,
    /// The theme's yellow.
    Yellow,
    /// The theme's blue.
    Blue,
    /// The theme's magenta.
    Magenta,
    /// The theme's cyan.
    Cyan,
    /// A neutral grey. The colour of a group the user has not coloured.
    #[default]
    Grey,
    /// Orange, which has no ANSI slot and is derived from the theme's palette.
    Orange,
}

/// Whether a group's tabs are shown or hidden behind its chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupCollapse {
    /// The group's tabs are shown in the tab bar.
    #[default]
    Expanded,
    /// The group's tabs are hidden; only its chip is shown.
    Collapsed,
}

impl TabGroupColor {
    /// Every colour, in the order a new group picks among equally used ones.
    pub const ALL: [Self; 8] = [
        Self::Red,
        Self::Green,
        Self::Yellow,
        Self::Blue,
        Self::Magenta,
        Self::Cyan,
        Self::Grey,
        Self::Orange,
    ];

    /// The colour's name, for tooltips and menu entries: "Red", "Green",
    /// "Yellow", "Blue", "Magenta", "Cyan", "Grey" or "Orange".
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
            Self::Blue => "Blue",
            Self::Magenta => "Magenta",
            Self::Cyan => "Cyan",
            Self::Grey => "Grey",
            Self::Orange => "Orange",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Wrapper {
        color: TabGroupColor,
    }

    #[test]
    fn collapse_defaults_to_expanded() {
        assert_eq!(GroupCollapse::default(), GroupCollapse::Expanded);
    }

    #[test]
    fn default_is_grey() {
        assert_eq!(TabGroupColor::default(), TabGroupColor::Grey);
    }

    #[test]
    fn all_is_distinct_and_in_order() {
        use TabGroupColor::{Blue, Cyan, Green, Grey, Magenta, Orange, Red, Yellow};
        assert_eq!(
            TabGroupColor::ALL,
            [Red, Green, Yellow, Blue, Magenta, Cyan, Grey, Orange]
        );
        let unique: std::collections::HashSet<_> = TabGroupColor::ALL.into_iter().collect();
        assert_eq!(unique.len(), 8);
    }

    #[test]
    fn every_label_is_distinct_and_non_empty() {
        let labels: std::collections::HashSet<_> = TabGroupColor::ALL
            .into_iter()
            .map(TabGroupColor::label)
            .collect();
        assert_eq!(labels.len(), 8);
        assert!(labels.iter().all(|label| !label.is_empty()));
    }

    #[test]
    fn serde_round_trips_every_colour_with_lowercase_spelling() {
        let names = [
            "red", "green", "yellow", "blue", "magenta", "cyan", "grey", "orange",
        ];
        for (color, name) in TabGroupColor::ALL.into_iter().zip(names) {
            let text = toml::to_string(&Wrapper { color }).expect("serialize");
            assert_eq!(text.trim(), format!("color = \"{name}\""));
            let back: Wrapper = toml::from_str(&text).expect("deserialize");
            assert_eq!(back, Wrapper { color });
        }
    }
}
