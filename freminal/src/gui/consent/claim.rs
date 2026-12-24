//! How the image-file prompt shows the path or object name a program claimed.
//!
//! A long claim can bury where it really points: a path padded with `./`
//! pairs and ended with `../.ssh/id_rsa` would push the real target to the end
//! of a tall block and the buttons off screen. A claim over
//! [`WHOLE_CLAIM_MAX_BYTES`] is therefore shown as its end, which is where the
//! target is, with its full length; and a `..` component is called out in a
//! line of its own.
//!
//! The text handled here is the escaped text of a [`ShownPath`]: every control
//! or format character is already written as `\u{XXXX}` and every literal
//! backslash as `\\`. A cut must never fall inside either, or the remainder
//! could read as a different escape (a cut between the two backslashes of
//! `\\u{202E}` would leave a real-looking `\u{202E}`).
//!
//! A claim whose escaped form passes the shared display cap never reaches the
//! prompt: the terminal refuses it first, because the user could not see where
//! its end points.

use freminal_common::buffer_states::consent::ShownPath;
use freminal_common::buffer_states::unicode_cells::graphemes;

/// The longest claim, in bytes of its escaped text, shown whole.
pub(super) const WHOLE_CLAIM_MAX_BYTES: usize = 256;

/// How many bytes of the end of a longer claim are shown, before the cut is
/// moved forward to the next boundary.
pub(super) const CLAIM_TAIL_BYTES: usize = 200;

/// The line shown when a claim has a `..` component.
pub(super) const PARENT_COMPONENT_WARNING: &str =
    "This path contains \"..\", so it may point outside the folder it starts with.";

/// Whether a claim has a `..` component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParentComponent {
    /// A component of the path is exactly `..`.
    Present,
    /// No component is exactly `..`.
    Absent,
}

/// What the prompt shows for a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClaimView {
    /// The claim line: the escaped claim, or `…`, its end and its length.
    pub line: String,
    /// Whether the warning about `..` follows.
    pub parent: ParentComponent,
}

/// The byte ranges of the units of escaped `text`: an escape (`\\` or
/// `\u{...}`) is one unit, anything else is one grapheme.
fn units(text: &str) -> Vec<(usize, usize)> {
    let mut units = Vec::new();
    let mut start = 0_usize;
    while let Some(rest) = text.get(start..).filter(|rest| !rest.is_empty()) {
        let len = if rest.starts_with("\\\\") {
            2
        } else if rest.starts_with("\\u{") {
            rest.find('}').map_or(1, |close| close.saturating_add(1))
        } else {
            graphemes(rest).next().map_or(1, str::len)
        };
        let end = start.saturating_add(len.max(1));
        units.push((start, end));
        start = end;
    }
    units
}

/// Whether escaped `text` has a component that is exactly `..`, splitting at
/// `/` and at a literal backslash (a separator on Windows).
fn has_parent_component(text: &str, units: &[(usize, usize)]) -> ParentComponent {
    let mut component_start = 0_usize;
    let is_parent = |from: usize, to: usize| text.get(from..to) == Some("..");
    for &(start, end) in units {
        if matches!(text.get(start..end), Some("/" | "\\\\")) {
            if is_parent(component_start, start) {
                return ParentComponent::Present;
            }
            component_start = end;
        }
    }
    if is_parent(component_start, text.len()) {
        ParentComponent::Present
    } else {
        ParentComponent::Absent
    }
}

/// What to show for `shown`.
///
/// The length in the line counts the bytes of the escaped text, because that
/// is all a [`ShownPath`] keeps; the raw claim is at most as long.
pub(super) fn view(shown: &ShownPath) -> ClaimView {
    let text = shown.as_str();
    let units = units(text);
    let line = if text.len() <= WHOLE_CLAIM_MAX_BYTES {
        text.to_owned()
    } else {
        let wanted = text.len().saturating_sub(CLAIM_TAIL_BYTES);
        let cut = units
            .iter()
            .map(|&(start, _)| start)
            .find(|&start| start >= wanted)
            // The last unit is longer than the tail budget, so no unit starts
            // at or after the wanted cut: show that unit whole rather than
            // nothing after the ellipsis.
            .or_else(|| units.last().map(|&(start, _)| start))
            .unwrap_or(text.len());
        format!(
            "…{} ({} bytes)",
            text.get(cut..).unwrap_or_default(),
            text.len()
        )
    };
    ClaimView {
        line,
        parent: has_parent_component(text, &units),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_of(raw: &str) -> ClaimView {
        view(&ShownPath::new(raw))
    }

    #[test]
    fn a_padded_path_shows_its_end_its_length_and_the_warning() {
        let raw = format!("/home/u/Pictures/{}../.ssh/id_rsa", "./".repeat(2000));
        assert_eq!(raw.len(), 4031);
        let claim = view_of(&raw);
        let expected_tail = raw.get(4031 - CLAIM_TAIL_BYTES..).expect("boundary");
        assert_eq!(claim.line, format!("…{expected_tail} (4031 bytes)"));
        assert!(claim.line.ends_with("../.ssh/id_rsa (4031 bytes)"));
        assert_eq!(claim.parent, ParentComponent::Present);
    }

    #[test]
    fn the_edge_is_256_bytes_whole_and_257_cut() {
        let at = "a".repeat(WHOLE_CLAIM_MAX_BYTES);
        assert_eq!(view_of(&at).line, at);
        let over = "a".repeat(WHOLE_CLAIM_MAX_BYTES + 1);
        assert_eq!(
            view_of(&over).line,
            format!("…{} (257 bytes)", "a".repeat(CLAIM_TAIL_BYTES))
        );
    }

    #[test]
    fn a_cut_lands_on_a_grapheme_boundary() {
        // 100 clusters of `e` + combining acute: 300 bytes, three per cluster.
        // The wanted cut (byte 100) is inside the 34th cluster.
        let raw = "e\u{301}".repeat(100);
        assert_eq!(raw.len(), 300);
        let claim = view_of(&raw);
        let tail = claim
            .line
            .strip_prefix('…')
            .and_then(|rest| rest.strip_suffix(" (300 bytes)"))
            .expect("a cut claim has the ellipsis and the length");
        assert!(tail.starts_with("e\u{301}"), "{tail:?}");
        assert!(tail.len() >= CLAIM_TAIL_BYTES - 3 && tail.len() <= CLAIM_TAIL_BYTES);
        assert_eq!(tail.len() % 3, 0, "only whole clusters are shown");
    }

    #[test]
    fn a_final_grapheme_longer_than_the_tail_budget_is_shown_whole() {
        // The last grapheme (`a` and 100 combining acutes, 201 bytes) starts at
        // byte 205, before the wanted cut at 206, so no unit starts after it.
        let raw = format!("/tmp/{}a{}", "./".repeat(100), "\u{301}".repeat(100));
        assert_eq!(raw.len(), 406);
        let claim = view_of(&raw);
        let tail = claim
            .line
            .strip_prefix('…')
            .and_then(|rest| rest.strip_suffix(" (406 bytes)"))
            .expect("a cut claim has the ellipsis and the length");
        assert_eq!(tail, format!("a{}", "\u{301}".repeat(100)));
    }

    #[test]
    fn a_multibyte_path_is_cut_into_valid_text() {
        // Three-byte characters: the wanted cut falls inside one.
        let raw = "日".repeat(120);
        let claim = view_of(&raw);
        assert!(claim.line.starts_with("…日"));
        assert!(claim.line.ends_with(" (360 bytes)"));
    }

    #[test]
    fn a_cut_never_lands_inside_an_escape() {
        // The escape `\u{202E}` covers bytes 95..103; the wanted cut is 98.
        let raw = format!("{}\u{202E}{}", "a".repeat(95), "b".repeat(195));
        let claim = view_of(&raw);
        assert_eq!(claim.line, format!("…{} (298 bytes)", "b".repeat(195)));
    }

    #[test]
    fn a_cut_between_the_backslashes_of_an_escaped_backslash_moves_past_both() {
        // A literal `\u{202E}` shows as `\\u{202E}`. Cutting between the two
        // backslashes would leave text that reads as a real U+202E.
        let raw = format!("{}\\u{{202E}}{}", "a".repeat(99), "b".repeat(192));
        let claim = view_of(&raw);
        let tail = claim.line.strip_prefix('…').expect("cut");
        assert!(tail.starts_with("u{202E}"), "{tail:?}");
        assert!(!tail.starts_with('\\'), "{tail:?}");
    }

    #[test]
    fn a_long_path_without_a_parent_component_has_no_warning() {
        let raw = format!("/{}/file.png", "dir/".repeat(100));
        assert_eq!(view_of(&raw).parent, ParentComponent::Absent);
    }

    #[test]
    fn only_a_component_that_is_exactly_two_dots_counts() {
        for present in ["/a/../b", "..", "../x", "/x/..", "a\\..\\b", "/a/..//b"] {
            assert_eq!(
                view_of(present).parent,
                ParentComponent::Present,
                "{present}"
            );
        }
        for absent in [
            "a..b", "/a/.../b", "..hidden", "/x/y..", "./a", "/a/./b", "",
        ] {
            assert_eq!(view_of(absent).parent, ParentComponent::Absent, "{absent}");
        }
    }

    #[test]
    fn a_short_path_with_a_parent_component_is_shown_whole_with_the_warning() {
        let claim = view_of("/a/../b");
        assert_eq!(claim.line, "/a/../b");
        assert_eq!(claim.parent, ParentComponent::Present);
    }

    #[test]
    fn dots_with_an_escape_between_them_are_not_a_parent_component() {
        // The bell shows as `\u{0007}`, so the component is `.\u{0007}.`.
        assert_eq!(view_of("/a/.\u{7}./b").parent, ParentComponent::Absent);
    }
}
