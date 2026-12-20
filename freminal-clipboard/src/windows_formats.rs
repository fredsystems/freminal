//! The platform-neutral half of the Windows clipboard backend.
//!
//! Windows names a clipboard format by a number: a standard id such as
//! `CF_UNICODETEXT`, or an id handed out for a registered name such as `PNG`.
//! This module holds the rules that connect MIME types to those formats, with
//! ids and names as plain values, so every rule is tested on every platform.
//! The operating-system calls live in the `windows` module, which is compiled
//! on Windows only.
//!
//! | MIME type                   | Windows format                        |
//! | --------------------------- | ------------------------------------- |
//! | any spelling of text/plain  | `CF_UNICODETEXT`                      |
//! | `image/png`                 | the registered format `PNG`           |
//! | `text/html`                 | the registered format `HTML Format`   |
//! | any other name              | a format registered under that name   |

use std::sync::Arc;

use crate::formats::fold_for_listing;
use crate::{ClipboardContent, ClipboardError, MAX_WRITE_TYPES, MimeType};

/// The standard format for ANSI text.
pub const CF_TEXT: u32 = 1;
/// The standard format for OEM-codepage text.
pub const CF_OEMTEXT: u32 = 7;
/// The standard format for UTF-16 text.
pub const CF_UNICODETEXT: u32 = 13;

/// The first id Windows hands out for a registered format name.
pub const REGISTERED_FORMAT_FIRST: u32 = 0xC000;
/// The last id Windows hands out for a registered format name.
pub const REGISTERED_FORMAT_LAST: u32 = 0xFFFF;

/// The registered name of the PNG format.
pub const PNG_FORMAT_NAME: &str = "PNG";
/// The registered name of the HTML format, which carries a header (see
/// [`strip_cf_html`]).
pub const HTML_FORMAT_NAME: &str = "HTML Format";

/// The longest registered format name Windows accepts, in UTF-16 units. A
/// MIME type name is ASCII, so this is also its length in bytes.
pub const MAX_FORMAT_NAME_CHARS: usize = 255;

/// The most bytes one format read returns, the same bound the Linux backends
/// read under. A format larger than this fails the read with
/// [`ClipboardError::TooLarge`]: a prefix of a binary format is not a smaller
/// copy of it. Plain-text reads for a paste are not held to it, which is how
/// arboard has always behaved on Windows.
pub const MAX_WINDOWS_READ_BYTES: usize = 64 * 1024 * 1024;

/// The most formats a listing reads. The clipboard's owner decides how many
/// formats it offers; the listing stops after this many.
pub const MAX_LISTED_FORMATS: usize = 1024;

/// The most distinct non-standard format names the process ever registers.
/// Windows hands out registered-format ids from one session-wide range of
/// roughly 16 thousand and never releases one, and the names come from
/// programs running in the terminal, so a flood of distinct names would use
/// the ids up for every application in the login session. Past this, a write
/// skips any name it has not registered before. `PNG` and `HTML Format` are
/// well known and exempt.
pub const MAX_REGISTERED_FORMAT_NAMES: usize = 256;

/// How many bytes of a `CF_HTML` payload are searched for its header. The
/// header is a few lines; the rest is the document.
const HTML_HEADER_SCAN_BYTES: usize = 4096;

/// A Windows clipboard format a MIME type maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowsFormat {
    /// `CF_UNICODETEXT`.
    UnicodeText,
    /// The registered `HTML Format`, whose payload has a `CF_HTML` header.
    Html,
    /// A format registered under this name (`PNG` included).
    Registered(String),
}

/// The Windows format for `mime`, or `None` when its name is too long to
/// register.
#[must_use]
pub fn format_for_mime(mime: &MimeType) -> Option<WindowsFormat> {
    if mime.is_text_plain_spelling() {
        return Some(WindowsFormat::UnicodeText);
    }
    let name = mime.as_str();
    if name.eq_ignore_ascii_case("text/html") {
        return Some(WindowsFormat::Html);
    }
    if name.eq_ignore_ascii_case("image/png") {
        return Some(WindowsFormat::Registered(PNG_FORMAT_NAME.to_owned()));
    }
    if name.len() > MAX_FORMAT_NAME_CHARS {
        return None;
    }
    Some(WindowsFormat::Registered(name.to_owned()))
}

/// The MIME name the clipboard format `id` is listed under, or `None` when it
/// is not listed.
///
/// `registered_name` is the name Windows reports for `id`; it is consulted
/// only for ids in the registered range. A registered name is listed when it
/// is `PNG`, `HTML Format`, or already a MIME type (a valid name with a `/`).
#[must_use]
pub fn mime_for_listed_format(id: u32, registered_name: Option<&str>) -> Option<String> {
    if matches!(id, CF_TEXT | CF_OEMTEXT | CF_UNICODETEXT) {
        return Some("text/plain".to_owned());
    }
    if !(REGISTERED_FORMAT_FIRST..=REGISTERED_FORMAT_LAST).contains(&id) {
        return None;
    }
    let name = registered_name?;
    if name.eq_ignore_ascii_case(PNG_FORMAT_NAME) {
        return Some("image/png".to_owned());
    }
    if name.eq_ignore_ascii_case(HTML_FORMAT_NAME) {
        return Some("text/html".to_owned());
    }
    (name.contains('/') && MimeType::new(name).is_ok()).then(|| name.to_owned())
}

/// The formats to list for the clipboard formats `(id, registered name)`:
/// every spelling of text folded to `text/plain`, every unlisted format
/// skipped, each name once in first-seen order. Only the first
/// [`MAX_LISTED_FORMATS`] formats are looked at.
#[must_use]
pub fn list_formats(formats: impl IntoIterator<Item = (u32, Option<String>)>) -> Vec<MimeType> {
    let names: Vec<String> = formats
        .into_iter()
        .take(MAX_LISTED_FORMATS)
        .filter_map(|(id, name)| mime_for_listed_format(id, name.as_deref()))
        .collect();
    fold_for_listing(names.iter().map(String::as_str))
}

/// Whether a format of `size` bytes may be read.
///
/// # Errors
///
/// [`ClipboardError::TooLarge`] when `size` is over [`MAX_WINDOWS_READ_BYTES`].
pub const fn check_read_size(size: usize) -> Result<(), ClipboardError> {
    if size > MAX_WINDOWS_READ_BYTES {
        Err(ClipboardError::TooLarge)
    } else {
        Ok(())
    }
}

/// One format of a write, ready to place on the clipboard.
#[derive(Clone, PartialEq, Eq)]
pub enum WritePart {
    /// Text for `CF_UNICODETEXT`.
    UnicodeText(String),
    /// An HTML document; the backend adds the `CF_HTML` header.
    Html(String),
    /// Bytes for the format registered as `name`.
    Registered {
        /// The name to register.
        name: String,
        /// The format's bytes.
        data: Arc<[u8]>,
    },
}

// Hand-written so that logging a part never prints clipboard content.
impl std::fmt::Debug for WritePart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnicodeText(text) => write!(f, "UnicodeText(<{} bytes>)", text.len()),
            Self::Html(html) => write!(f, "Html(<{} bytes>)", html.len()),
            Self::Registered { data, .. } => write!(f, "Registered(<{} bytes>)", data.len()),
        }
    }
}

impl WritePart {
    /// Whether this part goes to the same Windows format as `format`.
    fn is_for(&self, format: &WindowsFormat) -> bool {
        match (self, format) {
            (Self::UnicodeText(_), WindowsFormat::UnicodeText)
            | (Self::Html(_), WindowsFormat::Html) => true,
            (Self::Registered { name, .. }, WindowsFormat::Registered(wanted)) => {
                name.eq_ignore_ascii_case(wanted)
            }
            _ => false,
        }
    }
}

/// What a write places on the clipboard: one part per Windows format, in the
/// order `content` offers them.
///
/// Names that map to the same format (every text spelling, an alias of an
/// entry) place it once. A part that cannot be placed is skipped: text or
/// HTML that is not UTF-8, a format with no bytes, a name too long to
/// register, and anything past [`MAX_WRITE_TYPES`].
///
/// # Errors
///
/// [`ClipboardError::NotRepresentable`] when nothing in `content` can be
/// placed.
pub fn plan_write(content: &ClipboardContent) -> Result<Vec<WritePart>, ClipboardError> {
    let mut parts: Vec<WritePart> = Vec::new();
    let mut skipped = 0usize;
    for name in content.offered_types() {
        let Some(format) = format_for_mime(&name) else {
            skipped += 1;
            continue;
        };
        if parts.iter().any(|part| part.is_for(&format)) {
            continue;
        }
        let Some(bytes) = content.bytes_for(&name) else {
            continue;
        };
        if parts.len() >= MAX_WRITE_TYPES {
            skipped += 1;
            continue;
        }
        let part = match format {
            WindowsFormat::UnicodeText => std::str::from_utf8(bytes)
                .ok()
                .map(|text| WritePart::UnicodeText(text.to_owned())),
            WindowsFormat::Html => std::str::from_utf8(bytes)
                .ok()
                .map(|html| WritePart::Html(html.to_owned())),
            WindowsFormat::Registered(name) => (!bytes.is_empty()).then(|| WritePart::Registered {
                name,
                data: Arc::clone(bytes),
            }),
        };
        match part {
            Some(part) => parts.push(part),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        tracing::debug!(
            skipped,
            placed = parts.len(),
            "clipboard write skipped formats"
        );
    }
    if parts.is_empty() {
        Err(ClipboardError::NotRepresentable)
    } else {
        Ok(parts)
    }
}

/// The names this process has registered with Windows, counted against
/// [`MAX_REGISTERED_FORMAT_NAMES`].
#[derive(Debug, Default)]
pub struct RegistrationBudget {
    spent: Vec<String>,
}

impl RegistrationBudget {
    /// An empty budget.
    #[must_use]
    pub const fn new() -> Self {
        Self { spent: Vec::new() }
    }

    /// Whether a write may use the format `name`, spending budget when it
    /// registers a name for the first time. A name already spent, a name
    /// `already_registered` with Windows (reuse costs nothing, so it is not
    /// recorded), and the well-known `PNG` are always allowed.
    pub fn admit(&mut self, name: &str, already_registered: bool) -> bool {
        if name.eq_ignore_ascii_case(PNG_FORMAT_NAME)
            || already_registered
            || self
                .spent
                .iter()
                .any(|spent| spent.eq_ignore_ascii_case(name))
        {
            return true;
        }
        if self.spent.len() >= MAX_REGISTERED_FORMAT_NAMES {
            return false;
        }
        self.spent.push(name.to_owned());
        true
    }

    /// `parts` without those that would register a name over the budget.
    /// `is_registered` says whether Windows already has a name registered.
    /// The skipped count is logged, never the names.
    pub fn filter(
        &mut self,
        parts: Vec<WritePart>,
        is_registered: impl Fn(&str) -> bool,
    ) -> Vec<WritePart> {
        let before = parts.len();
        let kept: Vec<WritePart> = parts
            .into_iter()
            .filter(|part| match part {
                WritePart::Registered { name, .. } => self.admit(name, is_registered(name)),
                WritePart::UnicodeText(_) | WritePart::Html(_) => true,
            })
            .collect();
        if kept.len() < before {
            tracing::debug!(
                skipped = before - kept.len(),
                "clipboard write skipped formats over the registration budget"
            );
        }
        kept
    }
}

/// The operating-system error for an open that the window station refuses.
pub const ERROR_ACCESS_DENIED: i32 = 5;

/// Whether a failed attempt to open the clipboard means this process cannot
/// use the clipboard at all.
///
/// Only an access-denied failure does: the window station does not let the
/// process at its clipboard. Anything else, such as another program holding
/// the clipboard for a moment, is a failure of one operation, and the backend
/// is still the right one. A session in which nothing has been copied yet has
/// a clipboard sequence number of zero, so that number says nothing about
/// whether the clipboard can be reached.
#[must_use]
pub const fn open_failure_means_unreachable(os_code: i32) -> bool {
    os_code == ERROR_ACCESS_DENIED
}

/// A write part and the Windows format id it is placed under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPart {
    /// The format id: standard, or the one Windows registered for the name.
    pub format: u32,
    /// What to place under it.
    pub part: WritePart,
}

/// The parts of a write that have a format id, each with it.
///
/// `register` gives the id of a registered format name (registering it when
/// Windows has not seen it), or `None` when it cannot. A write resolves every
/// part before it empties the clipboard, so a write in which no part can be
/// placed leaves the clipboard as it was. Text needs no registration. A part
/// whose name cannot be registered is left out.
pub fn resolve_write_parts(
    parts: Vec<WritePart>,
    mut register: impl FnMut(&str) -> Option<u32>,
) -> Vec<ResolvedPart> {
    parts
        .into_iter()
        .filter_map(|part| {
            let format = match &part {
                WritePart::UnicodeText(_) => Some(CF_UNICODETEXT),
                WritePart::Html(_) => register(HTML_FORMAT_NAME),
                WritePart::Registered { name, .. } => register(name),
            }?;
            Some(ResolvedPart { format, part })
        })
        .collect()
}

/// The header keys `CF_HTML` defines that [`strip_cf_html`] reads.
struct HtmlOffsets {
    start_html: Option<usize>,
    end_html: Option<usize>,
    start_fragment: Option<usize>,
    end_fragment: Option<usize>,
}

/// Parses the `Key:Value` header lines of a `CF_HTML` payload, or `None` when
/// the payload does not start with a `Version` line.
fn parse_html_header(data: &[u8]) -> Option<HtmlOffsets> {
    let head = data.get(..HTML_HEADER_SCAN_BYTES).unwrap_or(data);
    let mut offsets = HtmlOffsets {
        start_html: None,
        end_html: None,
        start_fragment: None,
        end_fragment: None,
    };
    for (index, line) in head.split(|byte| *byte == b'\n').enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            break;
        };
        let (key, rest) = line.split_at(colon);
        let value = rest.get(1..).unwrap_or_default();
        if key.is_empty() || !key.iter().all(u8::is_ascii_alphabetic) {
            break;
        }
        if index == 0 && key != b"Version" {
            return None;
        }
        // A negative or unparsable offset reads as absent.
        let number = std::str::from_utf8(value)
            .ok()
            .and_then(|text| text.trim().parse::<usize>().ok());
        match key {
            b"StartHTML" => offsets.start_html = number,
            b"EndHTML" => offsets.end_html = number,
            b"StartFragment" => offsets.start_fragment = number,
            b"EndFragment" => offsets.end_fragment = number,
            _ => {}
        }
    }
    Some(offsets)
}

/// The HTML inside a `CF_HTML` payload, with the header removed.
///
/// The result is the byte range `StartHTML..EndHTML` of the payload: the
/// whole document, which is what a browser hands a paste. A payload with no
/// usable `StartHTML`/`EndHTML` pair falls back to `StartFragment..EndFragment`.
/// `None` when the payload has no `Version` header or the offsets do not fit
/// the payload.
#[must_use]
pub fn strip_cf_html(data: &[u8]) -> Option<&[u8]> {
    let offsets = parse_html_header(data)?;
    let (start, end) = match (offsets.start_html, offsets.end_html) {
        (Some(start), Some(end)) => (start, end),
        _ => (offsets.start_fragment?, offsets.end_fragment?),
    };
    if start > end {
        return None;
    }
    data.get(start..end)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_an_access_denied_open_means_the_clipboard_is_unreachable() {
        assert!(open_failure_means_unreachable(ERROR_ACCESS_DENIED));
        // Failures that are not a refusal by the window station: another
        // program holding the clipboard, or no code at all.
        for contention in [0, 1, 1418, 1400, 170] {
            assert!(!open_failure_means_unreachable(contention), "{contention}");
        }
    }

    #[test]
    fn a_write_resolves_every_part_and_leaves_out_one_that_cannot_register() {
        let parts = vec![
            WritePart::UnicodeText("t".to_owned()),
            WritePart::Html("<b>h</b>".to_owned()),
            WritePart::Registered {
                name: "x/ok".to_owned(),
                data: Arc::from(&b"d"[..]),
            },
            WritePart::Registered {
                name: "x/refused".to_owned(),
                data: Arc::from(&b"d"[..]),
            },
        ];
        let mut asked = Vec::new();
        let resolved = resolve_write_parts(parts, |name| {
            asked.push(name.to_owned());
            (name != "x/refused").then_some(0xC100 + u32::try_from(asked.len()).unwrap_or(0))
        });
        assert_eq!(
            asked,
            [HTML_FORMAT_NAME, "x/ok", "x/refused"],
            "text needs none"
        );
        let formats: Vec<u32> = resolved.iter().map(|r| r.format).collect();
        assert_eq!(formats, [CF_UNICODETEXT, 0xC101, 0xC102]);
    }

    #[test]
    fn a_write_in_which_nothing_resolves_has_nothing_to_place() {
        let parts = vec![WritePart::Registered {
            name: "x/refused".to_owned(),
            data: Arc::from(&b"d"[..]),
        }];
        assert_eq!(resolve_write_parts(parts, |_| None).len(), 0);
    }

    use super::*;

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    fn content(entries: &[(&str, &[u8])], aliases: &[(&str, &str)]) -> ClipboardContent {
        ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(*data)))
                .collect(),
            aliases: aliases
                .iter()
                .map(|(alias, target)| (mime(alias), mime(target)))
                .collect(),
        }
    }

    #[test]
    fn every_text_spelling_maps_to_unicode_text() {
        for name in [
            "text/plain",
            "text/plain;charset=utf-8",
            "UTF8_STRING",
            "STRING",
            "TEXT",
        ] {
            assert_eq!(
                format_for_mime(&mime(name)),
                Some(WindowsFormat::UnicodeText),
                "{name}"
            );
        }
    }

    #[test]
    fn the_mime_to_format_table() {
        let cases = [
            ("image/png", WindowsFormat::Registered("PNG".to_owned())),
            ("IMAGE/PNG", WindowsFormat::Registered("PNG".to_owned())),
            ("text/html", WindowsFormat::Html),
            ("Text/HTML", WindowsFormat::Html),
            (
                "image/jpeg",
                WindowsFormat::Registered("image/jpeg".to_owned()),
            ),
            (
                "application/x-freminal",
                WindowsFormat::Registered("application/x-freminal".to_owned()),
            ),
        ];
        for (name, expected) in cases {
            assert_eq!(format_for_mime(&mime(name)), Some(expected), "{name}");
        }
    }

    #[test]
    fn a_format_name_of_255_is_registered_and_256_is_not() {
        let longest = "a".repeat(MAX_FORMAT_NAME_CHARS);
        assert_eq!(
            format_for_mime(&mime(&longest)),
            Some(WindowsFormat::Registered(longest))
        );
        let too_long = "a".repeat(MAX_FORMAT_NAME_CHARS + 1);
        assert_eq!(format_for_mime(&mime(&too_long)), None);
    }

    #[test]
    fn the_format_to_mime_listing_table() {
        let cases = [
            (CF_UNICODETEXT, None, Some("text/plain")),
            (CF_TEXT, None, Some("text/plain")),
            (CF_OEMTEXT, None, Some("text/plain")),
            (0xC001, Some("PNG"), Some("image/png")),
            (0xC001, Some("png"), Some("image/png")),
            (0xC002, Some("HTML Format"), Some("text/html")),
            (0xC003, Some("image/jpeg"), Some("image/jpeg")),
            (
                0xC004,
                Some("text/plain;charset=utf-8"),
                Some("text/plain;charset=utf-8"),
            ),
            // Skipped: no name, no slash, an invalid MIME name, a standard
            // id with no MIME, an id outside both ranges.
            (0xC005, None, None),
            (0xC006, Some("Rich Text Format"), None),
            (0xC007, Some("UTF8_STRING"), None),
            (0xC008, Some("a b/c"), None),
            (2, Some("CF_BITMAP"), None),
            (15, Some("CF_HDROP"), None),
            (0x0300, Some("image/png"), None),
            (0x1_0000, Some("image/png"), None),
        ];
        for (id, name, expected) in cases {
            assert_eq!(
                mime_for_listed_format(id, name).as_deref(),
                expected,
                "{id:#x} {name:?}"
            );
        }
    }

    #[test]
    fn a_registered_name_is_not_read_for_a_standard_id() {
        assert_eq!(
            mime_for_listed_format(CF_UNICODETEXT, Some("image/png")).as_deref(),
            Some("text/plain")
        );
    }

    #[test]
    fn listing_folds_text_and_keeps_first_seen_order() {
        let listed = list_formats([
            (CF_UNICODETEXT, None),
            (0xC001, Some("PNG".to_owned())),
            (CF_TEXT, None),
            (CF_OEMTEXT, None),
            (2, Some("CF_BITMAP".to_owned())),
            (0xC002, Some("HTML Format".to_owned())),
            (0xC003, Some("PNG".to_owned())),
            (0xC004, Some("Private Thing".to_owned())),
        ]);
        assert_eq!(
            listed,
            [mime("text/plain"), mime("image/png"), mime("text/html")]
        );
        assert_eq!(list_formats([]), Vec::<MimeType>::new());
    }

    #[test]
    fn a_listing_stops_after_the_format_cap() {
        let cap = u32::try_from(MAX_LISTED_FORMATS).expect("the cap fits");
        let beyond = (0..=cap).map(|n| {
            let name = if n == cap {
                "image/last".to_owned()
            } else {
                format!("x/{n}")
            };
            (REGISTERED_FORMAT_FIRST, Some(name))
        });
        let listed = list_formats(beyond);
        assert_eq!(listed.len(), MAX_LISTED_FORMATS);
        assert!(!listed.contains(&mime("image/last")));
        let exact = (0..cap).map(|n| (REGISTERED_FORMAT_FIRST, Some(format!("x/{n}"))));
        assert_eq!(list_formats(exact).len(), MAX_LISTED_FORMATS);
    }

    fn named_part(name: &str) -> WritePart {
        WritePart::Registered {
            name: name.to_owned(),
            data: Arc::from(&b"d"[..]),
        }
    }

    #[test]
    fn the_budget_admits_up_to_the_cap_and_refuses_one_past() {
        let mut budget = RegistrationBudget::new();
        for n in 0..MAX_REGISTERED_FORMAT_NAMES {
            assert!(budget.admit(&format!("x/{n}"), false), "{n}");
        }
        assert!(!budget.admit("x/new", false));
    }

    #[test]
    fn a_name_already_spent_keeps_working_when_the_budget_is_full() {
        let mut budget = RegistrationBudget::new();
        for n in 0..MAX_REGISTERED_FORMAT_NAMES {
            assert!(budget.admit(&format!("x/{n}"), false));
        }
        assert!(budget.admit("x/0", false));
        assert!(budget.admit("X/0", false), "names match without case");
        assert!(!budget.admit("x/new", false));
    }

    #[test]
    fn a_name_windows_already_has_costs_nothing() {
        let mut budget = RegistrationBudget::new();
        for n in 0..MAX_REGISTERED_FORMAT_NAMES {
            assert!(budget.admit(&format!("x/{n}"), false));
        }
        assert!(budget.admit("x/on-the-clipboard", true));
        assert!(budget.admit("PNG", false), "PNG is exempt");
        // Reusing one did not make room: a new name is still refused.
        assert!(!budget.admit("x/new", false));
        let mut fresh = RegistrationBudget::new();
        for _ in 0..=MAX_REGISTERED_FORMAT_NAMES {
            assert!(fresh.admit("x/shared", false));
        }
        assert!(fresh.admit("x/other", false), "repeats spent one slot");
    }

    #[test]
    fn filtering_drops_only_new_names_over_the_budget() {
        let mut budget = RegistrationBudget::new();
        for n in 0..MAX_REGISTERED_FORMAT_NAMES {
            assert!(budget.admit(&format!("x/{n}"), false));
        }
        let parts = vec![
            WritePart::UnicodeText("t".to_owned()),
            WritePart::Html("<b>".to_owned()),
            named_part("x/3"),
            named_part("x/new"),
            named_part("x/known"),
        ];
        let kept = budget.filter(parts, |name| name == "x/known");
        assert_eq!(
            kept,
            [
                WritePart::UnicodeText("t".to_owned()),
                WritePart::Html("<b>".to_owned()),
                named_part("x/3"),
                named_part("x/known"),
            ]
        );
    }

    #[test]
    fn the_read_size_cap_holds_at_the_cap_and_one_past() {
        assert_eq!(check_read_size(0), Ok(()));
        assert_eq!(check_read_size(MAX_WINDOWS_READ_BYTES), Ok(()));
        assert_eq!(
            check_read_size(MAX_WINDOWS_READ_BYTES + 1),
            Err(ClipboardError::TooLarge)
        );
        assert_eq!(MAX_WINDOWS_READ_BYTES, 64 * 1024 * 1024);
    }

    #[test]
    fn a_write_places_text_once_under_every_spelling() {
        let both = content(
            &[("UTF8_STRING", b"hello"), ("image/png", b"png")],
            &[("text/plain", "UTF8_STRING")],
        );
        let parts = plan_write(&both).expect("representable");
        assert_eq!(
            parts,
            [
                WritePart::UnicodeText("hello".to_owned()),
                WritePart::Registered {
                    name: "PNG".to_owned(),
                    data: Arc::from(&b"png"[..]),
                },
            ]
        );
    }

    #[test]
    fn an_alias_of_an_image_is_placed_once() {
        let aliased = content(&[("image/png", b"png")], &[("IMAGE/PNG", "image/png")]);
        assert_eq!(plan_write(&aliased).expect("representable").len(), 1);
    }

    #[test]
    fn a_write_maps_html_and_unknown_names() {
        let mixed = content(
            &[
                ("text/html", b"<b>x</b>"),
                ("application/x-thing", b"\x00\x01"),
            ],
            &[],
        );
        assert_eq!(
            plan_write(&mixed).expect("representable"),
            [
                WritePart::Html("<b>x</b>".to_owned()),
                WritePart::Registered {
                    name: "application/x-thing".to_owned(),
                    data: Arc::from(&b"\x00\x01"[..]),
                },
            ]
        );
    }

    #[test]
    fn unrepresentable_parts_are_skipped_and_nothing_left_is_an_error() {
        let bad_text = content(&[("text/plain", &[0xff, 0xfe]), ("image/png", b"png")], &[]);
        let parts = plan_write(&bad_text).expect("the image remains");
        assert_eq!(parts.len(), 1);

        let bad_html = content(&[("text/html", &[0xff])], &[]);
        assert_eq!(plan_write(&bad_html), Err(ClipboardError::NotRepresentable));

        let empty_format = content(&[("image/png", b"")], &[]);
        assert_eq!(
            plan_write(&empty_format),
            Err(ClipboardError::NotRepresentable)
        );

        let long = "a".repeat(MAX_FORMAT_NAME_CHARS + 1);
        let too_long = content(&[(long.as_str(), b"x")], &[]);
        assert_eq!(plan_write(&too_long), Err(ClipboardError::NotRepresentable));

        assert_eq!(
            plan_write(&ClipboardContent::default()),
            Err(ClipboardError::NotRepresentable)
        );
    }

    #[test]
    fn an_empty_text_is_still_a_text_write() {
        let empty = ClipboardContent::from_text("");
        assert_eq!(
            plan_write(&empty),
            Ok(vec![WritePart::UnicodeText(String::new())])
        );
    }

    #[test]
    fn a_later_valid_text_spelling_replaces_an_invalid_first_one() {
        let two = content(&[("STRING", &[0xff]), ("UTF8_STRING", b"ok")], &[]);
        assert_eq!(
            plan_write(&two),
            Ok(vec![WritePart::UnicodeText("ok".to_owned())])
        );
    }

    #[test]
    fn a_write_places_at_most_the_format_cap() {
        let names: Vec<String> = (0..=MAX_WRITE_TYPES).map(|n| format!("x/{n}")).collect();
        let many = ClipboardContent {
            entries: names
                .iter()
                .map(|name| (mime(name), Arc::from(&b"d"[..])))
                .collect(),
            aliases: Vec::new(),
        };
        assert_eq!(
            plan_write(&many).expect("representable").len(),
            MAX_WRITE_TYPES
        );
        let exact = ClipboardContent {
            entries: many.entries.iter().take(MAX_WRITE_TYPES).cloned().collect(),
            aliases: Vec::new(),
        };
        assert_eq!(
            plan_write(&exact).expect("representable").len(),
            MAX_WRITE_TYPES
        );
    }

    #[test]
    fn a_write_of_the_most_types_a_kitty_write_may_carry_is_placed_whole() {
        // Text and HTML each take one part like any other type, so no fixed
        // extra format is added on top of the types themselves.
        let mut entries: Vec<(String, Vec<u8>)> = vec![
            ("text/plain".to_owned(), b"t".to_vec()),
            ("text/html".to_owned(), b"<b>h</b>".to_vec()),
        ];
        entries.extend((0..MAX_WRITE_TYPES - 2).map(|n| (format!("x/{n}"), b"d".to_vec())));
        assert_eq!(entries.len(), MAX_WRITE_TYPES);
        let whole = ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(data.as_slice())))
                .collect(),
            aliases: Vec::new(),
        };
        assert_eq!(
            plan_write(&whole).expect("representable").len(),
            MAX_WRITE_TYPES
        );
    }

    #[test]
    fn debug_of_a_write_part_never_shows_content() {
        let shown = format!("{:?}", WritePart::UnicodeText("hunter2".to_owned()));
        assert_eq!(shown, "UnicodeText(<7 bytes>)");
        let shown = format!(
            "{:?}",
            WritePart::Registered {
                name: "x/y".to_owned(),
                data: Arc::from(&b"hunter2"[..]),
            }
        );
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// A `CF_HTML` payload laid out as the writer in `clipboard-win` lays it
    /// out: a header of fixed-width offsets, then the document, which wraps
    /// `fragment` in `StartFragment`/`EndFragment` comments.
    fn cf_html(fragment: &str) -> Vec<u8> {
        let body_header = "<html>\r\n<body>\r\n<!--StartFragment-->";
        let body_footer = "<!--EndFragment-->\r\n</body>\r\n</html>";
        let header_len = "Version:0.9\r\n".len()
            + ["StartHTML:", "EndHTML:", "StartFragment:", "EndFragment:"]
                .iter()
                .map(|key| key.len() + 10 + 2)
                .sum::<usize>();
        let start_fragment = header_len + body_header.len();
        let end_fragment = start_fragment + fragment.len();
        let total = end_fragment + body_footer.len();
        format!(
            "Version:0.9\r\nStartHTML:{header_len:0>10}\r\nEndHTML:{total:0>10}\r\n\
             StartFragment:{start_fragment:0>10}\r\nEndFragment:{end_fragment:0>10}\r\n\
             {body_header}{fragment}{body_footer}"
        )
        .into_bytes()
    }

    #[test]
    fn the_header_is_stripped_and_the_whole_document_returned() {
        let payload = cf_html("<b>hi</b>");
        assert_eq!(
            strip_cf_html(&payload),
            Some(
                &b"<html>\r\n<body>\r\n<!--StartFragment--><b>hi</b>\
                   <!--EndFragment-->\r\n</body>\r\n</html>"[..]
            )
        );
    }

    #[test]
    fn a_browser_style_header_with_a_source_url_is_stripped() {
        let html = "<html><body>x</body></html>";
        let header = |start: usize, end: usize| {
            format!(
                "Version:1.0\r\nStartHTML:{start:0>10}\r\nEndHTML:{end:0>10}\r\n\
                 StartFragment:0000000000\r\nEndFragment:0000000000\r\n\
                 SourceURL:https://example.com/a:b\r\n"
            )
        };
        let start = header(0, 0).len();
        let payload = format!("{}{html}", header(start, start + html.len()));
        assert_eq!(strip_cf_html(payload.as_bytes()), Some(html.as_bytes()));
    }

    #[test]
    fn without_html_offsets_the_fragment_range_is_used() {
        let header = "Version:0.9\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
        let start = header.len();
        let end = start + "<b>x</b>".len();
        let payload = format!(
            "Version:0.9\r\nStartFragment:{start:0>10}\r\nEndFragment:{end:0>10}\r\n<b>x</b>"
        );
        assert_eq!(strip_cf_html(payload.as_bytes()), Some(&b"<b>x</b>"[..]));
    }

    #[test]
    fn a_payload_without_a_usable_header_is_rejected() {
        let cases: [&[u8]; 7] = [
            b"",
            b"<html>no header</html>",
            b"StartHTML:0000000000\r\nEndHTML:0000000001\r\nx",
            b"Version:0.9\r\n<html>",
            b"Version:0.9\r\nStartHTML:-1\r\nEndHTML:-1\r\n",
            b"Version:0.9\r\nStartHTML:0000000030\r\nEndHTML:0000000020\r\n..............",
            b"Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:9999999999\r\n",
        ];
        for case in cases {
            assert_eq!(strip_cf_html(case), None, "{case:?}");
        }
    }

    #[test]
    fn an_empty_document_range_is_an_empty_slice() {
        let start = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\n".len();
        let text = format!("Version:0.9\r\nStartHTML:{start:0>10}\r\nEndHTML:{start:0>10}\r\n");
        assert_eq!(strip_cf_html(text.as_bytes()), Some(&b""[..]));
    }
}
