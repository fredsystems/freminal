// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A log filter that keeps notification text out of freminal's logs.
//!
//! The desktop-notification libraries freminal links on macOS record whole
//! notifications (title, body, action labels) and the system's responses at
//! trace and debug level. Notification text comes from programs running in the
//! terminal, so it is untrusted and must not reach a log at any level.
//!
//! The cap is a separate per-layer filter combined with each layer's
//! `EnvFilter`, not another `EnvFilter` directive: a `RUST_LOG` directive with a
//! more specific target (`notify_rust::macos=trace`) would otherwise override a
//! broader `notify_rust=warn` directive, and `--show-all-debug` would lift it.
//!
//! `log` records forwarded by `tracing-log` are checked against the real
//! `log` target (for example `notify_rust::macos::nsusernotifications`) before
//! they are dispatched, so a filter over the metadata target sees it.

use tracing::Level;
use tracing_subscriber::filter::{FilterFn, filter_fn};

/// Targets of the notification libraries whose trace and debug records carry
/// notification text.
///
/// `notify_rust` logs the whole notification (title, body, actions) before
/// sending it and the system's response afterwards. `mac_notification_sys`
/// logs the response, which can carry an action button's label.
pub const NOTIFICATION_LIBRARY_TARGETS: [&str; 2] = ["notify_rust", "mac_notification_sys"];

/// The most verbose level these libraries may log at. Their records at warn
/// and above are fixed text and carry no notification content.
pub const NOTIFICATION_LIBRARY_MAX_LEVEL: Level = Level::WARN;

/// Whether a record with this target and level may be logged.
///
/// `false` only for a notification library's target (or a submodule of it)
/// when `level` is more verbose than [`NOTIFICATION_LIBRARY_MAX_LEVEL`]. A
/// target that merely shares a prefix, such as `notify_rustic`, is not capped.
#[must_use]
pub fn is_allowed(target: &str, level: Level) -> bool {
    // In tracing's ordering TRACE is the greatest level (most verbose).
    if level <= NOTIFICATION_LIBRARY_MAX_LEVEL {
        return true;
    }
    !NOTIFICATION_LIBRARY_TARGETS.iter().any(|library| {
        target == *library
            || target
                .strip_prefix(library)
                .is_some_and(|rest| rest.starts_with("::"))
    })
}

fn metadata_allowed(meta: &tracing::Metadata<'_>) -> bool {
    is_allowed(meta.target(), *meta.level())
}

/// The cap as a per-layer filter. Combine it with a layer's own filter using
/// `tracing_subscriber::filter::FilterExt::and`.
#[must_use]
pub fn notification_library_cap() -> FilterFn<fn(&tracing::Metadata<'_>) -> bool> {
    filter_fn(metadata_allowed as fn(&tracing::Metadata<'_>) -> bool)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};

    use tracing::Level;
    use tracing_subscriber::{
        EnvFilter, Layer, filter::FilterExt, fmt, layer::SubscriberExt, registry,
    };

    use super::{is_allowed, notification_library_cap};

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedBuffer {
        fn contents(&self) -> String {
            self.0
                .lock()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default()
        }
    }

    impl io::Write for SharedBuffer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if let Ok(mut b) = self.0.lock() {
                b.extend_from_slice(buf);
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> fmt::MakeWriter<'a> for SharedBuffer {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    const MARKER: &str = "SECRET-NOTIFICATION-BODY";

    fn log_with_env_filter(env_filter: EnvFilter) -> String {
        let buffer = SharedBuffer::default();
        let subscriber = registry().with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone())
                .with_filter(env_filter.and(notification_library_cap())),
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "notify_rust::macos::nsusernotifications", "{MARKER}");
            tracing::warn!(target: "notify_rust::macos", "fixed warning");
            tracing::trace!(target: "freminal::test", "kept");
        });
        buffer.contents()
    }

    /// Forward real `log` records through `tracing-log` (no global
    /// `LogTracer`) into a layer filtered as `main` filters its layers, and
    /// return what was written. `format_trace` asks the dispatcher whether the
    /// record is enabled, with the record's own target, before it dispatches
    /// it, so the cap sees `notify_rust::...` and not the `log` target the
    /// forwarded event carries.
    fn forward_log_records_with_env_filter(env_filter: EnvFilter) -> String {
        let buffer = SharedBuffer::default();
        let subscriber = registry().with(
            fmt::layer()
                .with_ansi(false)
                .with_writer(buffer.clone())
                .with_filter(env_filter.and(notification_library_cap())),
        );
        let secret_args = format_args!("{MARKER}");
        let warning_args = format_args!("fixed warning");
        let kept_args = format_args!("kept");
        let record = |target, level, args| {
            log::Record::builder()
                .target(target)
                .level(level)
                .args(args)
                .build()
        };
        tracing::subscriber::with_default(subscriber, || {
            for log_record in [
                record(
                    "notify_rust::macos::nsusernotifications",
                    log::Level::Trace,
                    secret_args,
                ),
                record("notify_rust::macos", log::Level::Warn, warning_args),
                record("freminal::test", log::Level::Trace, kept_args),
            ] {
                assert!(tracing_log::format_trace(&log_record).is_ok());
            }
        });
        buffer.contents()
    }

    #[test]
    fn log_records_of_a_notification_library_are_dropped_under_a_permissive_env_filter() {
        let out = forward_log_records_with_env_filter(EnvFilter::new("trace"));
        assert!(!out.contains(MARKER), "{out}");
        assert!(out.contains("fixed warning"), "{out}");
        assert!(out.contains("kept"), "{out}");
    }

    #[test]
    fn specific_env_filter_directive_cannot_lift_the_cap_on_log_records() {
        let out =
            forward_log_records_with_env_filter(EnvFilter::new("trace,notify_rust::macos=trace"));
        assert!(!out.contains(MARKER), "{out}");
        assert!(out.contains("fixed warning"), "{out}");
        assert!(out.contains("kept"), "{out}");
    }

    #[test]
    fn notification_libraries_are_rejected_below_warn() {
        for target in [
            "notify_rust",
            "notify_rust::macos",
            "mac_notification_sys",
            "mac_notification_sys::bridge",
        ] {
            for level in [Level::TRACE, Level::DEBUG, Level::INFO] {
                assert!(!is_allowed(target, level), "{target} at {level}");
            }
        }
    }

    #[test]
    fn notification_libraries_are_allowed_at_warn_and_error() {
        for target in [
            "notify_rust",
            "notify_rust::macos",
            "mac_notification_sys",
            "mac_notification_sys::bridge",
        ] {
            for level in [Level::WARN, Level::ERROR] {
                assert!(is_allowed(target, level), "{target} at {level}");
            }
        }
    }

    #[test]
    fn other_targets_are_allowed_at_every_level() {
        for target in ["notify_rustic", "freminal", "zbus"] {
            assert!(is_allowed(target, Level::TRACE), "{target}");
        }
    }

    #[test]
    fn notification_text_is_dropped_under_a_permissive_env_filter() {
        let out = log_with_env_filter(EnvFilter::new("trace"));
        assert!(!out.contains(MARKER), "{out}");
        assert!(out.contains("fixed warning"), "{out}");
        assert!(out.contains("kept"), "{out}");
    }

    #[test]
    fn specific_env_filter_directive_cannot_lift_the_cap() {
        let out = log_with_env_filter(EnvFilter::new("trace,notify_rust::macos=trace"));
        assert!(!out.contains(MARKER), "{out}");
        assert!(out.contains("fixed warning"), "{out}");
        assert!(out.contains("kept"), "{out}");
    }
}
