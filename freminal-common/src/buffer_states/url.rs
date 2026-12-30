// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::{
    fmt,
    hash::{BuildHasher, Hash, Hasher, RandomState},
    sync::LazyLock,
};

/// The longest URL that becomes a link, in bytes, whether it was detected in
/// the text or declared with OSC 8. One limit, so that a link does not work or
/// fail depending on how it reached the screen.
///
/// RFC 9110 (section 4.1) recommends that senders and recipients support URIs
/// of at least 8000 octets, and common web servers stop at about 8 KiB. The
/// OSC 8 specification reports 2083 for VTE and iTerm2, which a signed login
/// URL can exceed. A longer URL gets no link. It is never shortened to fit: a
/// shortened URL is a different address, which is worse to open than nothing.
pub const MAX_DETECTED_URL_BYTES: usize = 8192;

/// The most bytes the `id=` value of an OSC 8 hyperlink may have, as in VTE
/// (the OSC 8 specification, "Length limits"). A longer id is ignored and the
/// link is kept without one.
pub const MAX_DECLARED_URL_ID_BYTES: usize = 250;

/// The key of every [`Url`] digest in this process.
///
/// It is random on purpose. The links come from programs running in the
/// terminal, and with a fixed key a program could compute links that differ
/// but share a digest, which would bring back the full text comparison for
/// every pair of cells that the digest exists to avoid.
static DIGEST_KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// An OSC 8 hyperlink URL, optionally identified by an opaque string ID.
///
/// The OSC 8 spec (`\e]8;params;uri\e\\`) allows a `id=...` key/value pair in
/// the parameter field. Freminal stores only the `id` value (if present) and the
/// URI string.  Adjacent cells that share the same `id` and `url` are treated as
/// the same hyperlink region.
///
/// Every styled run on screen carries its link and is hashed and compared for
/// each redraw, so doing either over the text would cost the number of runs
/// times the length of the link, both chosen by the sender. [`Url::new`]
/// therefore digests the text once: hashing uses only the digest, and
/// comparing reads the text only when the digests are equal.
#[derive(Debug, Clone)]
pub struct Url {
    /// Optional opaque link identifier from the `id=` parameter.
    ///
    /// Per the spec, matching IDs across separate OSC 8 sequences marks the
    /// same logical hyperlink even if the URI differs.
    pub id: Option<String>,
    /// The URI string for this hyperlink.
    ///
    /// Neither this nor [`Self::id`] may be changed after construction: the
    /// digest would no longer describe them.
    pub url: String,
    /// Keyed digest of `id` and `url` (see [`DIGEST_KEY`]). Only meaningful
    /// within this process.
    digest: u64,
}

impl Url {
    /// A link to `url`, digesting its text once.
    #[must_use]
    pub fn new(id: Option<String>, url: String) -> Self {
        let digest = DIGEST_KEY.hash_one((&id, &url));
        Self { id, url, digest }
    }

    /// Compare the text itself, reading all of it when it is equal.
    fn same_text(&self, other: &Self) -> bool {
        #[cfg(any(test, feature = "test-utils"))]
        text_comparisons::record();
        self.id == other.id && self.url == other.url
    }
}

impl PartialEq for Url {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest && self.same_text(other)
    }
}

impl Eq for Url {}

impl Hash for Url {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.digest);
    }
}

/// A count of the times two links were compared by their text, for tests that
/// bound that work. Per thread, so tests running in parallel do not disturb
/// each other.
#[cfg(any(test, feature = "test-utils"))]
pub mod text_comparisons {
    use std::cell::Cell;

    thread_local! {
        static COUNT: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn record() {
        COUNT.with(|count| count.set(count.get().saturating_add(1)));
    }

    /// The comparisons on this thread since the last call.
    #[must_use]
    pub fn take() -> u64 {
        COUNT.with(Cell::take)
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Url {{ id: {}, url: {} }}",
            self.id.as_deref().unwrap_or("None"),
            self.url
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_url_with_id() {
        let url = Url::new(Some("foo".to_string()), "https://example.com".to_string());
        let s = url.to_string();
        assert!(s.contains("foo"), "got: {s}");
        assert!(s.contains("https://example.com"), "got: {s}");
    }

    /// Counts what is written to it and reads none of it.
    #[derive(Default)]
    struct CountingHasher(usize);

    impl Hasher for CountingHasher {
        fn finish(&self) -> u64 {
            0
        }
        fn write(&mut self, bytes: &[u8]) {
            self.0 += bytes.len();
        }
    }

    fn link(id: Option<&str>, url: &str) -> Url {
        Url::new(id.map(str::to_owned), url.to_owned())
    }

    #[test]
    fn hashing_a_link_does_not_depend_on_its_length() {
        for len in [1, MAX_DETECTED_URL_BYTES, 1_000_000] {
            let mut hasher = CountingHasher::default();
            link(None, &"a".repeat(len)).hash(&mut hasher);
            assert_eq!(hasher.0, 8, "a {len}-byte link");
        }
    }

    #[test]
    fn different_links_are_told_apart_without_reading_their_text() {
        let prefix = "a".repeat(MAX_DETECTED_URL_BYTES - 1);
        let x = link(None, &format!("{prefix}x"));
        let y = link(None, &format!("{prefix}y"));
        let _ = text_comparisons::take();
        for _ in 0..1000 {
            assert_ne!(x, y);
        }
        assert_eq!(text_comparisons::take(), 0);
        assert_eq!(x, link(None, &x.url));
        assert_eq!(text_comparisons::take(), 1, "the counter does count");
    }

    /// A program that knew the key could build links that share a digest.
    /// `DefaultHasher::new` is the one fixed key at hand; [`RandomState`] cannot
    /// be given one.
    #[test]
    fn the_digest_is_not_made_with_a_known_key() {
        let mut fixed = std::hash::DefaultHasher::new();
        let (id, url) = (None::<String>, "https://example.com".to_string());
        (&id, &url).hash(&mut fixed);
        assert_ne!(Url::new(id, url).digest, fixed.finish());
    }

    #[test]
    fn links_are_equal_exactly_when_id_and_uri_are() {
        let plain = link(None, "https://example.com");
        assert_eq!(plain, link(None, "https://example.com"));
        assert_eq!(plain, plain.clone());
        assert_ne!(plain, link(None, "https://example.org"));
        assert_ne!(plain, link(Some("a"), "https://example.com"));
        assert_ne!(link(Some("ab"), "c"), link(Some("a"), "bc"));
    }

    #[test]
    fn a_shared_digest_does_not_make_different_links_equal() {
        let x = link(None, "x");
        let forged = Url {
            digest: x.digest,
            ..link(None, "y")
        };
        assert_ne!(x, forged);
    }

    #[test]
    fn display_url_without_id() {
        let url = Url::new(None, "https://example.com".to_string());
        let s = url.to_string();
        assert!(s.contains("None"), "got: {s}");
        assert!(s.contains("https://example.com"), "got: {s}");
    }
}
