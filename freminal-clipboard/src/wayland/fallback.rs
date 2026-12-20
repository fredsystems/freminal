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
//!
//! If arboard cannot be opened (a transient `XWayland` failure, say) the
//! attempt is not final: a later copy opens it again, but no more often than
//! once per [`FALLBACK_RETRY_INTERVAL`], so a failing arboard costs one open
//! per interval rather than one per copy.

use std::time::{Duration, Instant};

use super::source::OwnedSelections;
use crate::arboard_backend::{ArboardBackend, Availability};
use crate::{ClipboardContent, ClipboardError, SelectionKind};

/// The least time between two attempts to open an arboard clipboard that
/// failed to open. A copy that arrives sooner is answered
/// [`ClipboardError::Unavailable`] without trying.
pub const FALLBACK_RETRY_INTERVAL: Duration = Duration::from_secs(30);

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
        | ClipboardError::NotRepresentable
        | ClipboardError::TooLarge
        | ClipboardError::Backend(_) => FallbackPolicy::ReturnError,
    }
}

/// The text the fallback writes for `content`.
///
/// arboard carries text only, so a copy made through it keeps the content's
/// plain-text form and drops every other format.
///
/// # Errors
///
/// [`ClipboardError::NotRepresentable`] when the content has no plain-text
/// form, or that text is not valid UTF-8.
pub fn text_for_fallback(content: &ClipboardContent) -> Result<&str, ClipboardError> {
    content
        .text_plain_str()
        .ok_or(ClipboardError::NotRepresentable)
}

/// Settles a copy once the guest has tried it.
///
/// When `guest` failed in a way [`fallback_policy`] hands to arboard,
/// `fallback` writes the text. If that write succeeds, another writer now owns
/// the selection, so the guest's own sources and local copies for `kind` are
/// dropped on every seat at once, not only on the seat that would have made the
/// copy: arboard replaced the selection for the whole session, and a copy left
/// on any seat would answer a paste of our own selection with stale text until
/// the compositor's cancellation was dispatched. If the fallback fails, the
/// guest's state is left as it was and the fallback's error is returned.
pub fn resolve_copy<Seat: Copy + Ord, S>(
    owned: &mut OwnedSelections<Seat, S>,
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
            drop(owned.release_kind(kind));
            Ok(())
        }
    }
}

/// An arboard clipboard that is opened the first time a copy needs it.
///
/// A clipboard that did not open is not kept: the next copy after
/// [`FALLBACK_RETRY_INTERVAL`] opens it again. One that did open is kept for
/// good.
pub struct LazyFallback {
    open: Box<dyn Fn() -> ArboardBackend>,
    backend: Option<ArboardBackend>,
    /// The current time, injectable so the retry interval can be tested.
    clock: Box<dyn Fn() -> Instant>,
    /// When the latest open failed. `None` before any failure, and again once
    /// an open has succeeded, so a later outage is reported afresh.
    failed_at: Option<Instant>,
}

impl LazyFallback {
    /// A fallback over the real arboard clipboard. Nothing is opened yet.
    pub fn new() -> Self {
        Self::with_opener(Box::new(|| ArboardBackend::open_quiet(Box::new(|| {}))))
    }

    /// A fallback that builds its backend with `open`, on first use.
    pub fn with_opener(open: Box<dyn Fn() -> ArboardBackend>) -> Self {
        Self::with_opener_and_clock(open, Box::new(Instant::now))
    }

    /// [`LazyFallback::with_opener`] with an explicit clock.
    pub fn with_opener_and_clock(
        open: Box<dyn Fn() -> ArboardBackend>,
        clock: Box<dyn Fn() -> Instant>,
    ) -> Self {
        Self {
            open,
            backend: None,
            clock,
            failed_at: None,
        }
    }

    /// The open backend, opening one if none is held and the retry interval
    /// allows it. `None` when arboard is unavailable.
    ///
    /// The first failure after a success (or at the start) is logged at
    /// `warn`; the failures that follow, at `debug`.
    fn ready(&mut self) -> Option<&mut ArboardBackend> {
        if self.backend.is_none() {
            let now = (self.clock)();
            if let Some(failed_at) = self.failed_at
                && now.saturating_duration_since(failed_at) < FALLBACK_RETRY_INTERVAL
            {
                tracing::debug!("arboard fallback is unavailable; not retrying yet");
                return None;
            }
            let opened = (self.open)();
            match opened.availability() {
                Availability::Available => {
                    self.failed_at = None;
                    self.backend = Some(opened);
                }
                Availability::Unavailable => {
                    if self.failed_at.is_none() {
                        tracing::warn!(
                            "arboard fallback could not be opened; unfocused copies fail until it can"
                        );
                    } else {
                        tracing::debug!("arboard fallback still could not be opened");
                    }
                    self.failed_at = Some(now);
                    return None;
                }
            }
        }
        self.backend.as_mut()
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
    /// `XWayland`, or a recent attempt to open it failed) or
    /// [`ClipboardError::Backend`].
    pub fn set_text(&mut self, kind: SelectionKind, text: &str) -> Result<(), ClipboardError> {
        let result = self
            .ready()
            .map_or(Err(ClipboardError::Unavailable), |backend| {
                backend.set_text(kind, text.to_owned())
            });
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
    use crate::arboard_backend::{Platform, SystemClipboard};
    use crate::{BackendFailure, ClipboardContent};

    fn text(value: &str) -> Arc<str> {
        Arc::from(value)
    }

    fn content(value: &str) -> Arc<ClipboardContent> {
        Arc::new(ClipboardContent::from_text(value))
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
            ClipboardError::NotRepresentable,
            ClipboardError::TooLarge,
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

    // -- what the fallback carries -----------------------------------------

    fn mime(name: &str) -> crate::MimeType {
        crate::MimeType::new(name).expect("valid mime type")
    }

    #[test]
    fn the_fallback_carries_only_the_text_of_mixed_content() {
        let content = ClipboardContent {
            entries: vec![
                (mime("image/png"), Arc::from(&b"png"[..])),
                (mime("text/plain"), Arc::from(&b"words"[..])),
            ],
            aliases: Vec::new(),
        };
        assert_eq!(text_for_fallback(&content), Ok("words"));
    }

    #[test]
    fn the_fallback_cannot_carry_content_without_text_or_with_non_utf8_text() {
        let image = ClipboardContent {
            entries: vec![(mime("image/png"), Arc::from(&b"png"[..]))],
            aliases: Vec::new(),
        };
        assert_eq!(
            text_for_fallback(&image),
            Err(ClipboardError::NotRepresentable)
        );
        let bad = ClipboardContent {
            entries: vec![(mime("text/plain"), Arc::from(&[0xff_u8, 0xfe][..]))],
            aliases: Vec::new(),
        };
        assert_eq!(
            text_for_fallback(&bad),
            Err(ClipboardError::NotRepresentable)
        );
    }

    // -- settling a copy ---------------------------------------------------

    type Store = OwnedSelections<u8, u32>;

    /// Seat 1 and seat 2 each own both kinds.
    fn owning_both() -> Store {
        let mut owned = Store::default();
        owned.replace(1, SelectionKind::Clipboard, 1, content("clip one"));
        owned.replace(1, SelectionKind::Primary, 2, content("prim one"));
        owned.replace(2, SelectionKind::Clipboard, 3, content("clip two"));
        owned.replace(2, SelectionKind::Primary, 4, content("prim two"));
        owned
    }

    fn owns(owned: &Store, seat: u8, kind: SelectionKind) -> Option<String> {
        owned.own_text(seat, kind).map(|text| String::from(&*text))
    }

    #[test]
    fn a_copy_the_guest_made_never_reaches_the_fallback() {
        let mut owned = owning_both();
        let result = resolve_copy(&mut owned, SelectionKind::Clipboard, Ok(()), || {
            panic!("the fallback must not run")
        });
        assert_eq!(result, Ok(()));
        assert_eq!(
            owns(&owned, 1, SelectionKind::Clipboard).as_deref(),
            Some("clip one")
        );
        assert_eq!(
            owns(&owned, 2, SelectionKind::Clipboard).as_deref(),
            Some("clip two")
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
        assert_eq!(owns(&owned, 1, SelectionKind::Clipboard), None);
        assert_eq!(
            owns(&owned, 1, SelectionKind::Primary).as_deref(),
            Some("prim one")
        );
    }

    #[test]
    fn a_successful_fallback_drops_the_copy_on_every_seat() {
        let mut owned = owning_both();
        let result = resolve_copy(
            &mut owned,
            SelectionKind::Clipboard,
            Err(ClipboardError::NoSerial),
            || Ok(()),
        );
        assert_eq!(result, Ok(()));
        // The fallback replaced the selection for the whole session, so no
        // seat may go on answering from its older copy.
        assert_eq!(owns(&owned, 1, SelectionKind::Clipboard), None);
        assert_eq!(owns(&owned, 2, SelectionKind::Clipboard), None);
        assert_eq!(
            owns(&owned, 1, SelectionKind::Primary).as_deref(),
            Some("prim one")
        );
        assert_eq!(
            owns(&owned, 2, SelectionKind::Primary).as_deref(),
            Some("prim two")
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
        assert_eq!(owns(&owned, 1, SelectionKind::Primary), None);
        assert_eq!(owns(&owned, 2, SelectionKind::Primary), None);
        assert_eq!(
            owns(&owned, 1, SelectionKind::Clipboard).as_deref(),
            Some("clip one")
        );
        assert_eq!(
            owns(&owned, 2, SelectionKind::Clipboard).as_deref(),
            Some("clip two")
        );
    }

    #[test]
    fn a_failed_fallback_returns_its_error_and_keeps_every_seats_copy() {
        let mut owned = owning_both();
        let result = resolve_copy(
            &mut owned,
            SelectionKind::Primary,
            Err(ClipboardError::NoSerial),
            || Err(ClipboardError::Unsupported),
        );
        assert_eq!(result, Err(ClipboardError::Unsupported));
        assert_eq!(
            owns(&owned, 1, SelectionKind::Primary).as_deref(),
            Some("prim one")
        );
        assert_eq!(
            owns(&owned, 2, SelectionKind::Primary).as_deref(),
            Some("prim two")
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
                owns(&owned, 1, SelectionKind::Clipboard).as_deref(),
                Some("clip one")
            );
            assert_eq!(
                owns(&owned, 2, SelectionKind::Clipboard).as_deref(),
                Some("clip two")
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

    // -- retrying a clipboard that would not open ---------------------------

    /// What the fake opener produces.
    #[derive(Clone, Copy)]
    enum Opening {
        /// arboard cannot start.
        Fails,
        /// arboard opens.
        Works,
    }

    /// A fallback whose opener fails until `opening` is set to work, with a
    /// clock the test advances by hand.
    struct Flaky {
        fallback: LazyFallback,
        opened: Rc<Cell<usize>>,
        opening: Rc<Cell<Opening>>,
        elapsed: Rc<Cell<Duration>>,
        writes: Rc<RefCell<Vec<(SelectionKind, String)>>>,
    }

    fn flaky() -> Flaky {
        let opened = Rc::new(Cell::new(0));
        let opening = Rc::new(Cell::new(Opening::Fails));
        let elapsed = Rc::new(Cell::new(Duration::ZERO));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let (counter, failing, sink) =
            (Rc::clone(&opened), Rc::clone(&opening), Rc::clone(&writes));
        let base = Instant::now();
        let now = Rc::clone(&elapsed);
        let fallback = LazyFallback::with_opener_and_clock(
            Box::new(move || {
                counter.set(counter.get() + 1);
                let system: Option<Box<dyn SystemClipboard>> = match failing.get() {
                    Opening::Fails => None,
                    Opening::Works => Some(Box::new(FakeSystem {
                        writes: Rc::clone(&sink),
                        reply: || Ok(()),
                    })),
                };
                ArboardBackend::with_system(Platform::Linux, system, Box::new(|| {}))
            }),
            Box::new(move || base + now.get()),
        );
        Flaky {
            fallback,
            opened,
            opening,
            elapsed,
            writes,
        }
    }

    #[test]
    fn a_clipboard_that_failed_to_open_is_opened_again_later() {
        let mut f = flaky();
        assert_eq!(
            f.fallback.set_text(SelectionKind::Clipboard, "a"),
            Err(ClipboardError::Unavailable)
        );
        assert_eq!(f.opened.get(), 1);

        // The cause clears, and the interval passes.
        f.opening.set(Opening::Works);
        f.elapsed.set(FALLBACK_RETRY_INTERVAL);
        assert_eq!(f.fallback.set_text(SelectionKind::Clipboard, "b"), Ok(()));
        assert_eq!(f.opened.get(), 2);
        assert_eq!(
            *f.writes.borrow(),
            vec![(SelectionKind::Clipboard, "b".to_owned())]
        );

        // Once open it is kept, as before.
        assert_eq!(f.fallback.set_text(SelectionKind::Primary, "c"), Ok(()));
        assert_eq!(f.opened.get(), 2);
    }

    #[test]
    fn retries_are_rate_limited_to_one_per_interval() {
        let mut f = flaky();
        for _ in 0..5 {
            assert_eq!(
                f.fallback.set_text(SelectionKind::Clipboard, "x"),
                Err(ClipboardError::Unavailable)
            );
        }
        assert_eq!(f.opened.get(), 1, "copies inside the interval do not retry");

        // Just short of the interval: still no retry, though arboard would
        // now open.
        f.opening.set(Opening::Works);
        f.elapsed
            .set(FALLBACK_RETRY_INTERVAL.saturating_sub(Duration::from_millis(1)));
        assert_eq!(
            f.fallback.set_text(SelectionKind::Clipboard, "x"),
            Err(ClipboardError::Unavailable)
        );
        assert_eq!(f.opened.get(), 1);
        assert!(f.writes.borrow().is_empty());
    }

    #[test]
    fn a_failed_retry_waits_a_full_interval_again() {
        let mut f = flaky();
        assert!(f.fallback.set_text(SelectionKind::Clipboard, "x").is_err());
        f.elapsed.set(FALLBACK_RETRY_INTERVAL);
        assert!(f.fallback.set_text(SelectionKind::Clipboard, "x").is_err());
        assert_eq!(f.opened.get(), 2);

        // The second failure was at one interval, so the next try is at two.
        f.elapsed
            .set((FALLBACK_RETRY_INTERVAL * 2).saturating_sub(Duration::from_millis(1)));
        assert!(f.fallback.set_text(SelectionKind::Clipboard, "x").is_err());
        assert_eq!(f.opened.get(), 2);
        f.elapsed.set(FALLBACK_RETRY_INTERVAL * 2);
        assert!(f.fallback.set_text(SelectionKind::Clipboard, "x").is_err());
        assert_eq!(f.opened.get(), 3);
    }
}
