//! A minimal log-capture helper for tests that assert what this crate does and
//! does not write to the log.
//!
//! The `log` crate allows one logger per process, so one is installed exactly
//! once and routes each record to a thread-local sink, but only while
//! [`capture`] is active on the emitting thread. Records from any other thread
//! are dropped, so tests running in parallel do not see each other's messages.

use std::cell::RefCell;
use std::sync::Once;

thread_local! {
    /// The active capture sink for this thread, if any.
    static SINK: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

static INSTALL: Once = Once::new();

struct Collector;

impl log::Log for Collector {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        // `try_with` / `try_borrow_mut`: a record emitted during thread-local
        // teardown or re-entrantly from a `Display` impl is dropped rather than
        // panicking.
        let _ = SINK.try_with(|sink| {
            if let Ok(mut sink) = sink.try_borrow_mut()
                && let Some(messages) = sink.as_mut()
            {
                messages.push(format!("{} {}", record.level(), record.args()));
            }
        });
    }

    fn flush(&self) {}
}

/// Install the process-global collector exactly once.
///
/// Panics (test-only code) if another logger was already set in this test
/// binary, since capture would then silently see nothing.
fn install() {
    INSTALL.call_once(|| {
        assert!(
            log::set_logger(&Collector).is_ok(),
            "log_capture: another logger was already installed in this test binary"
        );
        log::set_max_level(log::LevelFilter::Trace);
    });
}

/// Restores the previous thread-local sink when a [`capture`] scope ends,
/// including on unwind.
struct SinkGuard {
    previous: Option<Vec<String>>,
}

impl Drop for SinkGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = SINK.try_with(|sink| *sink.borrow_mut() = previous);
    }
}

/// Run `f` with every `log` record emitted on this thread captured, and return
/// the messages, each prefixed with its level, in emission order.
pub fn capture(f: impl FnOnce()) -> Vec<String> {
    install();
    let previous = SINK.with(|sink| sink.borrow_mut().replace(Vec::new()));
    let guard = SinkGuard { previous };
    f();
    let messages = SINK
        .with(|sink| sink.borrow_mut().take())
        .unwrap_or_default();
    drop(guard);
    messages
}

#[cfg(test)]
mod tests {
    use super::capture;

    #[test]
    fn a_record_emitted_inside_capture_is_returned() {
        let messages = capture(|| log::trace!("log capture probe"));
        assert_eq!(messages, ["TRACE log capture probe"]);
    }
}
