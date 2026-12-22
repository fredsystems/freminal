// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! [`CursorColors`]: the colour settings that style the main cursor.

use super::ColorSetting;

/// The main cursor's colour (OSC 12 / OSC 21 `cursor`) and the colour of the
/// text under it (OSC 21 `cursor_text`), as settings.
///
/// See <https://sw.kovidgoyal.net/kitty/color-stack/>.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CursorColors {
    /// The cursor's own colour.
    pub cursor: ColorSetting,
    /// The colour of the text under the cursor.
    pub text: ColorSetting,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_both_default() {
        let c = CursorColors::default();
        assert_eq!(c.cursor, ColorSetting::Default);
        assert_eq!(c.text, ColorSetting::Default);
    }
}
