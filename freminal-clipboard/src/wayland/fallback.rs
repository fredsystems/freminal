//! The write path for a copy the guest cannot make itself.
//!
//! A compositor accepts a selection from a client only when it carries a
//! recent input serial and the client holds keyboard focus. When no window of
//! the application is focused (an OSC 52 write from a background job, say) the
//! guest therefore answers [`ClipboardError::NoSerial`]. Compositors that offer
//! a data-control protocol (Hyprland, Sway, `KWin`) let any client set a
//! selection without focus, and arboard uses it, so a copy the guest refuses
//! is handed to arboard instead.
//!
//! On a compositor without data-control (GNOME) arboard goes through
//! `XWayland`'s X11 clipboard, or fails; the failure is returned as it is, and
//! nothing is retried.
//!
//! arboard's Wayland path serves a selection from a thread of its own, which
//! outlives the `arboard::Clipboard` value, but its X11 path hands the data
//! over only while the value is alive. The arboard clipboard is therefore
//! created on the first fallback and then kept, rather than made per write.
//! Nothing is created at startup: most sessions never need it.

use super::source::OwnedSelections;
use crate::arboard_backend::ArboardBackend;
use crate::{ClipboardError, SelectionKind};

/// What to do with a copy the guest failed to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackPolicy {
    /// Write the text through arboard.
    UseFallback,
    /// Report the guest's error as it is.
    ReturnError,
}

/// Decides whether the guest's `error` is one arboard can make good.
///
/// Only the absence of a serial or focus is: arboard needs neither. Every
/// other error says the selection kind or the connection is unusable, and a
/// second writer would only hide that.
pub const fn fallback_policy(error: ClipboardError) -> FallbackPolicy {
    match error {
        ClipboardError::NoSerial => FallbackPolicy::UseFallback,
        ClipboardError::Unsupported
        | ClipboardError::Unavailable
        | ClipboardError::TimedOut
        | ClipboardError::Backend(_) => FallbackPolicy::ReturnError,
    }
}

/// Settles a copy once the guest has tried it.
///
/// When `guest` failed in a way [`fallback_policy`] hands to arboard,
/// `fallback` writes the text. If that write succeeds, another writer now owns
/// the selection, so the guest's own source and local copy for `kind` are
/// dropped at once: left alone they would answer a paste of our own selection
/// with stale text until the compositor's cancellation was dispatched. If the
/// fallback fails, the guest's state is left as it was and the fallback's
/// error is returned.
pub fn resolve_copy<S>(
    owned: &mut OwnedSelections<S>,
    kind: SelectionKind,
    guest: Result<(), ClipboardError>,
    fallback: impl FnOnce() -> Result<(), ClipboardError>,
) -> Result<(), ClipboardError> {
    let error = match guest {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    match fallback_policy(error) {
        FallbackPolicy::ReturnError => Err(error),
        FallbackPolicy::UseFallback => {
            fallback()?;
            drop(owned.release(kind));
            Ok(())
        }
    }
}

/// An arboard clipboard that is opened the first time a copy needs it.
pub struct LazyFallback {
    open: Box<dyn Fn() -> ArboardBackend>,
    backend: Option<ArboardBackend>,
}

impl LazyFallback {
    /// A fallback over the real arboard clipboard. Nothing is opened yet.
    pub fn new() -> Self {
        Self::with_opener(Box::new(|| ArboardBackend::new(Box::new(|| {}))))
    }

    /// A fallback that builds its backend with `open`, on first use.
    pub fn with_opener(open: Box<dyn Fn() -> ArboardBackend>) -> Self {
        Self {
            open,
            backend: None,
        }
    }

    /// Writes `text` to the selection `kind` through arboard.
    ///
    /// The outcome is logged with the kind and the error only, never the text.
    ///
    /// # Errors
    ///
    /// Whatever arboard reports: [`ClipboardError::Unsupported`] (PRIMARY
    /// without a protocol for it), [`ClipboardError::Unavailable`] (arboard
    /// could not start, as on a compositor with neither data-control nor
    /// `XWayland`) or [`ClipboardError::Backend`].
    pub fn set_text(&mut self, kind: SelectionKind, text: &str) -> Result<(), ClipboardError> {
        let open = &self.open;
        let backend = self.backend.get_or_insert_with(open);
        let result = backend.set_text(kind, text.to_owned());
        match &result {
            Ok(()) => tracing::debug!(?kind, "unfocused copy written through arboard"),
            Err(error) => {
                tracing::debug!(?kind, %error, "unfocused copy through arboard failed");
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use super::*;
    use crate::BackendFailure;
    use crate::arboard_backend::{Platform, SystemClipboard};

    fn text(value: &str) -> Arc<str> {
        Arc::from(value)
    }

    // -- the decision ------------------------------------------------------

    #[test]
    fn only_a_missing_serial_falls_back() {
        assert_eq!(
            fallback_policy(ClipboardError::NoSerial),
            FallbackPolicy::UseFallback
        );
        for error in [
            ClipboardError::Unsupported,
            ClipboardError::Unavailable,
            ClipboardError::TimedOut,
            ClipboardError::Backend(BackendFailure::Occupied),
            ClipboardError::Backend(BackendFailure::ConversionFailure),
            ClipboardError::Backend(BackendFailure::ContentNotAvailable),
            ClipboardError::Backend(BackendFailure::Other),
        ] {
            assert_eq!(
                fallback_policy(error),
                FallbackPolicy::ReturnError,
                "{error}"
            );
        }
    }

    // -- settling a copy ---------------------------------------------------

    fn owning_both() -> OwnedSelections<u32> {
        let mut owned = OwnedSelections::default();
        owned.replace(SelectionKind::Clipboard, 1, text("clip"));
        owned.replace(SelectionKind::Primary, 2, text("prim"));
        owned
    }

    #[test]
    fn a_copy_the_guest_made_never_reaches_the_fallback() {
        let mut owned = owning_both();
        let result = resolve_copy(&mut owned, SelectionKind::Clipboard, Ok(()), || {
            panic!("the fallback must not run")
        });
        assert_eq!(result, Ok(()));
        assert_eq!(
            owned.own_text(SelectionKind::Clipboard).as_deref(),
            Some("clip")
        );
    }

    #[test]
    fn a_successful_fallback_drops_the_guests_copy_of_that_kind_only() {
        let mut owned = owning_both();
        let ran = Cell::new(false);
        let result = resolve_copy(
            &mut owned,
            SelectionKind::Clipboard,
            Err(ClipboardError::NoSerial),
            || {
                ran.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert!(ran.get());
        assert_eq!(owned.own_text(SelectionKind::Clipboard), None);
        assert_eq!(
            owned.own_text(SelectionKind::Primary).as_deref(),
            Some("prim")
        );
    }

    #[test]
    fn a_successful_primary_fallback_drops_the_primary_copy() {
        let mut owned = owning_both();
        let result = resolve_copy(
            &mut owned,
            SelectionKind::Primary,
            Err(ClipboardError::NoSerial),
            || Ok(()),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(owned.own_text(SelectionKind::Primary), None);
        assert_eq!(
            owned.own_text(SelectionKind::Clipboard).as_deref(),
            Some("clip")
        );
    }

    #[test]
    fn a_failed_fallback_returns_its_error_and_keeps_the_guests_copy() {
        let mut owned = owning_both();
        let result = resolve_copy(
            &mut owned,
            SelectionKind::Primary,
            Err(ClipboardError::NoSerial),
            || Err(ClipboardError::Unsupported),
        );
        assert_eq!(result, Err(ClipboardError::Unsupported));
        assert_eq!(
            owned.own_text(SelectionKind::Primary).as_deref(),
            Some("prim")
        );
    }

    #[test]
    fn other_guest_errors_are_returned_without_a_fallback() {
        for error in [
            ClipboardError::Unsupported,
            ClipboardError::Unavailable,
            ClipboardError::TimedOut,
            ClipboardError::Backend(BackendFailure::Other),
        ] {
            let mut owned = owning_both();
            let result = resolve_copy(&mut owned, SelectionKind::Clipboard, Err(error), || {
                panic!("the fallback must not run")
            });
            assert_eq!(result, Err(error));
            assert_eq!(
                owned.own_text(SelectionKind::Clipboard).as_deref(),
                Some("clip")
            );
        }
    }

    // -- the lazy arboard clipboard ----------------------------------------

    struct FakeSystem {
        writes: Rc<RefCell<Vec<(SelectionKind, String)>>>,
        reply: fn() -> Result<(), arboard::Error>,
    }

    impl SystemClipboard for FakeSystem {
        fn get_text(&mut self, _: SelectionKind) -> Result<String, arboard::Error> {
            Err(arboard::Error::ContentNotAvailable)
        }

        fn set_text(&mut self, kind: SelectionKind, text: String) -> Result<(), arboard::Error> {
            self.writes.borrow_mut().push((kind, text));
            (self.reply)()
        }
    }

    struct Harness {
        fallback: LazyFallback,
        opened: Rc<Cell<usize>>,
        writes: Rc<RefCell<Vec<(SelectionKind, String)>>>,
    }

    fn harness(reply: fn() -> Result<(), arboard::Error>) -> Harness {
        let opened = Rc::new(Cell::new(0));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let (counter, sink) = (Rc::clone(&opened), Rc::clone(&writes));
        let fallback = LazyFallback::with_opener(Box::new(move || {
            counter.set(counter.get() + 1);
            ArboardBackend::with_system(
                Platform::Linux,
                Some(Box::new(FakeSystem {
                    writes: Rc::clone(&sink),
                    reply,
                })),
                Box::new(|| {}),
            )
        }));
        Harness {
            fallback,
            opened,
            writes,
        }
    }

    #[test]
    fn nothing_is_opened_until_the_first_copy() {
        let h = harness(|| Ok(()));
        assert_eq!(h.opened.get(), 0);
        assert!(h.writes.borrow().is_empty());
    }

    #[test]
    fn the_clipboard_is_opened_once_and_reused() {
        let mut h = harness(|| Ok(()));
        assert_eq!(h.fallback.set_text(SelectionKind::Clipboard, "a"), Ok(()));
        assert_eq!(
            h.fallback.set_text(SelectionKind::Primary, &text("b")),
            Ok(())
        );
        assert_eq!(h.opened.get(), 1);
        assert_eq!(
            *h.writes.borrow(),
            vec![
                (SelectionKind::Clipboard, "a".to_owned()),
                (SelectionKind::Primary, "b".to_owned()),
            ]
        );
    }

    #[test]
    fn an_unsupported_selection_is_reported_as_unsupported() {
        let mut h = harness(|| Err(arboard::Error::ClipboardNotSupported));
        assert_eq!(
            h.fallback.set_text(SelectionKind::Primary, "x"),
            Err(ClipboardError::Unsupported)
        );
    }

    #[test]
    fn a_backend_failure_maps_to_a_typed_error_without_its_text() {
        let mut h = harness(|| {
            Err(arboard::Error::Unknown {
                description: "secret text".to_owned(),
            })
        });
        let error = h
            .fallback
            .set_text(SelectionKind::Clipboard, "x")
            .expect_err("the write fails");
        assert_eq!(error, ClipboardError::Backend(BackendFailure::Other));
        assert!(!format!("{error} {error:?}").contains("secret"));
    }

    #[test]
    fn an_arboard_that_could_not_start_reports_unavailable() {
        let mut fallback = LazyFallback::with_opener(Box::new(|| {
            ArboardBackend::with_system(Platform::Linux, None, Box::new(|| {}))
        }));
        assert_eq!(
            fallback.set_text(SelectionKind::Clipboard, "x"),
            Err(ClipboardError::Unavailable)
        );
    }
}
