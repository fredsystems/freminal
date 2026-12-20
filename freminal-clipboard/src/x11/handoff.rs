//! Handing the clipboard to a clipboard manager when the backend goes away.
//!
//! A selection belongs to the client that owns it, so a copy normally vanishes
//! when its owner exits. The freedesktop clipboard-manager protocol lets an
//! owner avoid that: when the `CLIPBOARD_MANAGER` selection has an owner, the
//! exiting client asks it to convert `SAVE_TARGETS`, and the manager then
//! requests `TARGETS` and the data from the client and keeps a copy. Only the
//! `CLIPBOARD` selection is handed over; PRIMARY is never saved.
//!
//! Whether to ask is a pure decision made here. The owner thread performs it,
//! serving the manager's requests until the manager answers or
//! [`HANDOFF_TIMEOUT`] passes.

use std::time::Duration;

use x11rb::protocol::xproto::Window;

use crate::ClipboardContent;

/// How long the exiting backend keeps serving a clipboard manager that has
/// been asked to save, before giving up. The manager needs a few round trips
/// (its `TARGETS` request, then the data, possibly in pieces), so this is
/// longer than a single round trip, and it is the longest the backend delays
/// its own shutdown for a manager that never answers.
pub const HANDOFF_TIMEOUT: Duration = Duration::from_millis(500);

/// The format a copy is offered under to say that it is sensitive and must not
/// be kept: a password manager sets it, and clipboard managers that know it
/// leave the copy alone.
pub const EXCLUSION_MIME: &str = "x-kde-passwordManagerHint";

/// What to do with the clipboard when the backend ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handoff {
    /// Ask the manager to save it.
    Request,
    /// The copy is marked sensitive: nothing is handed over, and ownership is
    /// released so a manager that treats a vanished owner as a crash does not
    /// save it either.
    Excluded,
    /// Nobody owns `CLIPBOARD_MANAGER`: there is no one to hand it to.
    NoManager,
    /// This backend holds no copy, or no longer owns the selection: there is
    /// nothing of ours to hand over.
    NotOwner,
}

/// Whether `content` is marked as not to be kept.
pub fn is_excluded(content: &ClipboardContent) -> bool {
    content
        .offered_types()
        .iter()
        .any(|mime| mime.as_str() == EXCLUSION_MIME)
}

/// Decides what to do on the way out.
///
/// `content` is what this backend holds for `CLIPBOARD`; `clipboard_owner` is
/// the server's current owner of `CLIPBOARD`; `manager_owner` is the owner of
/// `CLIPBOARD_MANAGER`; `ours` is this backend's window. Both owners are
/// `None` when the selection has none.
pub fn decide(
    content: Option<&ClipboardContent>,
    clipboard_owner: Option<Window>,
    ours: Window,
    manager_owner: Option<Window>,
) -> Handoff {
    let Some(content) = content else {
        return Handoff::NotOwner;
    };
    if clipboard_owner != Some(ours) {
        return Handoff::NotOwner;
    }
    if is_excluded(content) {
        return Handoff::Excluded;
    }
    if manager_owner.is_none() {
        return Handoff::NoManager;
    }
    Handoff::Request
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MimeType;

    const OURS: Window = 10;
    const MANAGER: Window = 20;

    fn text() -> ClipboardContent {
        ClipboardContent::from_text("copied")
    }

    fn sensitive() -> ClipboardContent {
        let mut content = text();
        content.entries.push((
            MimeType::new(EXCLUSION_MIME).expect("valid mime type"),
            std::sync::Arc::from(&b"secret"[..]),
        ));
        content
    }

    #[test]
    fn an_owned_copy_with_a_manager_is_handed_over() {
        assert_eq!(
            decide(Some(&text()), Some(OURS), OURS, Some(MANAGER)),
            Handoff::Request
        );
    }

    #[test]
    fn without_a_manager_nothing_is_handed_over() {
        assert_eq!(
            decide(Some(&text()), Some(OURS), OURS, None),
            Handoff::NoManager
        );
    }

    #[test]
    fn without_owning_the_selection_nothing_is_handed_over() {
        // Another client owns it, nobody does, or we hold no copy at all.
        assert_eq!(
            decide(Some(&text()), Some(99), OURS, Some(MANAGER)),
            Handoff::NotOwner
        );
        assert_eq!(
            decide(Some(&text()), None, OURS, Some(MANAGER)),
            Handoff::NotOwner
        );
        assert_eq!(
            decide(None, Some(OURS), OURS, Some(MANAGER)),
            Handoff::NotOwner
        );
    }

    #[test]
    fn not_owning_takes_precedence_over_the_missing_manager() {
        assert_eq!(decide(None, None, OURS, None), Handoff::NotOwner);
    }

    #[test]
    fn a_sensitive_copy_is_excluded_whether_or_not_a_manager_runs() {
        assert!(is_excluded(&sensitive()));
        assert!(!is_excluded(&text()));
        for manager in [Some(MANAGER), None] {
            assert_eq!(
                decide(Some(&sensitive()), Some(OURS), OURS, manager),
                Handoff::Excluded
            );
        }
    }

    #[test]
    fn the_handoff_is_bounded() {
        assert!(HANDOFF_TIMEOUT >= Duration::from_millis(100));
        assert!(HANDOFF_TIMEOUT <= Duration::from_secs(2));
    }
}
