// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! An address as it is shown to the user who is asked to open it.
//!
//! The address is text that a program chose. Every character that is not
//! printable ASCII is percent-encoded, as RFC 3987 maps an IRI to a URI, so
//! that a character that reverses the text cannot disguise it and a letter
//! that only looks Latin does not pass for one.

use std::fmt::Write as _;

/// The most bytes of an address that are shown. The part that says where the
/// address goes is never cut, so a link for which that part alone is longer is
/// not opened.
pub(super) const MAX_CONFIRM_TARGET_BYTES: usize = 512;

/// An address made safe to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownAddress {
    /// The percent-encoded address, or as much of it as is shown.
    pub(super) text: String,
    /// How many characters of the address were cut from its end.
    pub(super) cut: usize,
}

/// `address` as it is shown, or `None` if the part that says where it goes
/// does not fit in [`MAX_CONFIRM_TARGET_BYTES`].
pub(super) fn show_address(address: &str) -> Option<ShownAddress> {
    let (destination, rest) = address.split_at(destination_len(address));
    let mut text = String::new();
    for c in destination.chars() {
        encode(c, &mut text);
        if text.len() > MAX_CONFIRM_TARGET_BYTES {
            return None;
        }
    }
    let mut rest = rest.chars();
    let mut cut = 0;
    for c in rest.by_ref() {
        let kept = text.len();
        encode(c, &mut text);
        if text.len() > MAX_CONFIRM_TARGET_BYTES {
            text.truncate(kept);
            cut = 1;
            break;
        }
    }
    cut += rest.count();
    Some(ShownAddress { text, cut })
}

/// How many bytes at the start of `address` say where it goes: the scheme and
/// authority of `http`, `https` and `ftp`, and everything before the query or
/// fragment of anything else.
///
/// Openers skip any number of slashes and backslashes before the authority of
/// the first three, so it starts after all of them.
fn destination_len(address: &str) -> usize {
    let Some((scheme, rest)) = address.split_once(':') else {
        return address.len();
    };
    let hierarchical = ["http", "https", "ftp"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known));
    let after_scheme = scheme.len() + 1;
    if hierarchical {
        let authority = rest.trim_start_matches(['/', '\\']);
        let end = authority.find(['/', '?', '#']).unwrap_or(authority.len());
        after_scheme + (rest.len() - authority.len()) + end
    } else {
        after_scheme + rest.find(['?', '#']).unwrap_or(rest.len())
    }
}

/// Append `c` to `text`, percent-encoding its bytes unless it is printable
/// ASCII.
fn encode(c: char, text: &mut String) {
    if c == ' ' || c.is_ascii_graphic() {
        text.push(c);
        return;
    }
    let mut bytes = [0; 4];
    for byte in c.encode_utf8(&mut bytes).bytes() {
        // Writing to a `String` cannot fail.
        let _ = write!(text, "%{byte:02X}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(address: &str) -> String {
        show_address(address).expect("short enough to show").text
    }

    #[test]
    fn a_reversing_character_and_a_look_alike_letter_are_percent_encoded() {
        assert_eq!(
            shown("https://example.com/\u{202e}txt.exe"),
            "https://example.com/%E2%80%AEtxt.exe"
        );
        // The second letter is Cyrillic.
        assert_eq!(
            shown("https://p\u{430}ypal.example/"),
            "https://p%D0%B0ypal.example/"
        );
        assert_eq!(shown("https://a.example/%20~!"), "https://a.example/%20~!");
    }

    #[test]
    fn a_long_user_name_does_not_cut_off_the_host() {
        let address = format!("https://bank.example:{}@evil.example/x", "a".repeat(400));
        let shown = show_address(&address).expect("the authority fits");
        assert!(shown.text.contains("@evil.example"), "{}", shown.text);
        assert_eq!(shown.cut, 0);
    }

    #[test]
    fn extra_slashes_and_backslashes_do_not_cut_off_the_host() {
        for run in [
            "////".to_owned(),
            "/".repeat(300),
            format!("//{}", "\\".repeat(300)),
            format!("//{}", "/\\".repeat(150)),
        ] {
            let address = format!("https:{run}evil.example/{}", "b".repeat(600));
            let shown = show_address(&address).expect("the authority fits");
            assert!(
                shown.text.contains("evil.example/"),
                "{run}: {}",
                shown.text
            );
            assert!(shown.cut > 0, "setup: the path is cut: {run}");
        }
    }

    #[test]
    fn a_run_of_slashes_too_long_for_the_host_is_not_cut() {
        for run in [
            "/".repeat(600),
            format!("//{}", "\\".repeat(600)),
            format!("//{}", "\\/".repeat(300)),
        ] {
            let address = format!("https:{run}evil.example/x");
            assert_eq!(show_address(&address), None, "{}", run.len());
        }
    }

    #[test]
    fn what_follows_the_destination_is_cut_at_the_limit_and_counted() {
        for (prefix, separator) in [
            ("https://a.example", "/"),
            ("ftp://a.example", "?"),
            ("HTTP://a.example", "#"),
            ("mailto:a@a.example", "?"),
            ("file:///tmp/x", "#"),
        ] {
            let address = format!("{prefix}{separator}{}", "b".repeat(600));
            let shown = show_address(&address).expect("the destination is short");
            assert_eq!(shown.text.len(), MAX_CONFIRM_TARGET_BYTES, "{prefix}");
            assert_eq!(shown.text.len() + shown.cut, address.len(), "{prefix}");
        }
    }

    #[test]
    fn an_escape_is_not_cut_in_two() {
        // One byte short of the limit, then a character that takes six.
        let head = format!("https://a.example/{}", "b".repeat(493));
        assert_eq!(head.len(), MAX_CONFIRM_TARGET_BYTES - 1, "setup");
        let shown = show_address(&format!("{head}\u{e9}z")).expect("shown");
        assert_eq!(shown.text, head);
        assert_eq!(shown.cut, 2);
    }

    #[test]
    fn a_destination_at_the_limit_is_shown_and_one_over_is_not() {
        for (prefix, suffix) in [
            ("https://", "/path"),
            ("ftp://", "?q"),
            ("mailto:", "?subject=x"),
            ("file:///", "#frag"),
        ] {
            let fill = MAX_CONFIRM_TARGET_BYTES - prefix.len();
            let at = format!("{prefix}{}{suffix}", "a".repeat(fill));
            let over = format!("{prefix}{}{suffix}", "a".repeat(fill + 1));
            let shown = show_address(&at).expect("at the limit");
            assert_eq!(shown.text.len(), MAX_CONFIRM_TARGET_BYTES, "{prefix}");
            assert_eq!(shown.cut, suffix.len(), "{prefix}");
            assert_eq!(show_address(&over), None, "{prefix}");
        }
    }

    #[test]
    fn the_limit_counts_what_is_shown() {
        // Each of these letters is shown as six bytes.
        let address = format!("https://{}", "\u{e9}".repeat(85));
        assert_eq!(show_address(&address), None);
        let address = format!("https://{}", "\u{e9}".repeat(84));
        assert!(show_address(&address).is_some());
    }
}
