// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::sync::Arc;

use crate::buffer_states::{cursor::StateColors, text_attributes::TextAttributes, url::Url};

/// A half-open character-index range `[start, end)` with its associated
/// text format.
///
/// The `start` and `end` fields index into the flat `Vec<TChar>` produced by
/// `Buffer::visible_as_tchars_and_tags` (or its scrollback counterpart).
/// Multiple non-overlapping `FormatTag` values cover the entire flat vector;
/// together they describe all color, weight, decoration, URL, and blink state
/// changes across the visible terminal content.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormatTag {
    /// Index of the first character covered by this tag (inclusive).
    pub start: usize,
    /// Index past the last character covered by this tag (exclusive).
    ///
    /// May be `usize::MAX` for an open-ended range that reaches the end of
    /// the flat character vector.
    pub end: usize,
    /// Foreground and background colors for this range.
    pub colors: StateColors,
    /// Font weight, decorations and blink state for this range.
    pub attributes: TextAttributes,
    /// OSC 8 hyperlink URL active for this range, if any.
    ///
    /// Wrapped in `Arc` so that cloning a `FormatTag` never allocates for
    /// the URL strings — it only bumps a reference count.
    pub url: Option<Arc<Url>>,
}

impl FormatTag {
    /// Returns `true` if this tag's visual attributes (colors, weight, decorations,
    /// URL, and blink) are all at their default values.
    ///
    /// The positional fields `start` and `end` are ignored because they are only
    /// meaningful in the flat `TChar` representation and have no bearing on the
    /// visual appearance of a cell.
    ///
    /// Used by BCE (Background Color Erase) to decide whether a row can remain
    /// sparse (empty `Vec<Cell>`) or must be explicitly filled with blank cells
    /// carrying the current SGR background color.
    #[must_use]
    pub fn is_visually_default(&self) -> bool {
        self.colors == StateColors::default()
            && self.attributes == TextAttributes::default()
            && self.url.is_none()
    }
}

impl Default for FormatTag {
    #[inline]
    fn default() -> Self {
        Self {
            start: 0,
            end: usize::MAX,
            colors: StateColors::default(),
            attributes: TextAttributes::default(),
            url: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::fonts::BlinkState;

    fn tag_with_blink(blink: BlinkState) -> FormatTag {
        let mut tag = FormatTag::default();
        tag.attributes.set_blink(blink);
        tag
    }

    #[test]
    fn default_format_tag_has_no_blink() {
        let tag = FormatTag::default();
        assert_eq!(tag.attributes.blink(), BlinkState::None);
    }

    #[test]
    fn format_tags_with_different_blink_are_not_equal() {
        let tag_slow = tag_with_blink(BlinkState::Slow);
        let tag_fast = tag_with_blink(BlinkState::Fast);

        let tag_none = FormatTag::default();

        assert_ne!(tag_none, tag_slow);
        assert_ne!(tag_none, tag_fast);
        assert_ne!(tag_slow, tag_fast);
    }

    #[test]
    fn format_tags_with_same_blink_are_equal() {
        let tag_a = tag_with_blink(BlinkState::Slow);
        let tag_b = tag_with_blink(BlinkState::Slow);

        assert_eq!(tag_a, tag_b);
    }

    #[test]
    fn blink_state_default_is_none() {
        assert_eq!(BlinkState::default(), BlinkState::None);
    }

    #[test]
    fn blink_state_is_copy() {
        let state = BlinkState::Slow;
        let copied = state;
        assert_eq!(state, copied);
    }
}
