//! A minimal log-capture helper for tests that assert what a backend writes to
//! the log.
//!
//! Built on the `tracing` crate alone. One process-global subscriber is
//! installed once; it is interested in every callsite (so which thread hits a
//! callsite first cannot cache a "never" answer) and records an event only
//! while [`capture`] is active on the emitting thread.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};

thread_local! {
    /// The active capture sink for this thread, if any.
    static SINK: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

static INSTALL: Once = Once::new();

struct Collector {
    next_span: AtomicU64,
}

/// The event's message and fields, as one line.
struct FieldText(String);

impl Visit for FieldText {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value:?}", field.name());
    }
}

impl Subscriber for Collector {
    fn register_callsite(&self, _metadata: &'static Metadata<'static>) -> Interest {
        Interest::always()
    }

    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let _ = SINK.try_with(|sink| {
            if let Ok(mut sink) = sink.try_borrow_mut()
                && let Some(lines) = sink.as_mut()
            {
                let mut text = FieldText(String::new());
                event.record(&mut text);
                lines.push(text.0);
            }
        });
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// Run `f` with every event emitted on this thread captured, and return one
/// line per event, in emission order.
pub fn capture(f: impl FnOnce()) -> Vec<String> {
    INSTALL.call_once(|| {
        let collector = Collector {
            next_span: AtomicU64::new(0),
        };
        assert!(
            tracing::subscriber::set_global_default(collector).is_ok(),
            "log_capture: a global tracing subscriber was already installed in this test binary"
        );
    });
    let previous = SINK.with(|sink| sink.borrow_mut().replace(Vec::new()));
    f();
    SINK.with(|sink| std::mem::replace(&mut *sink.borrow_mut(), previous))
        .unwrap_or_default()
}
