// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the service logs when the daemon or the bus fails a call.
//!
//! A daemon's error name and description are chosen by whoever runs it, and a
//! description can carry the notification it refused. These tests drive each
//! call site that logs such an error against the fake daemon (or against an
//! error built here) and read back the line it wrote: it must carry the
//! fixed message and the error's kind, and neither the daemon's name nor its
//! text.
//!
//! Capturing is per thread (`with_default`), so every call here runs on the
//! test thread: a log line written by the dispatcher or a pump thread would
//! not be seen. Only this crate's own targets are captured; zbus's own log
//! lines are outside what these tests assert.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::Receiver;
use tracing_subscriber::{Layer, filter::filter_fn, fmt, layer::SubscriberExt, registry};

use super::super::test_support::test_assets;
use super::state::{DispatcherState, OwnerTracking, SignalSender};
use super::test_helpers::*;
use super::test_rig::*;
use super::*;

/// An error name no allowlist knows, chosen to be recognisable if it leaks.
const SECRET_ERROR_NAME: &str = "org.example.Error.SECRETMARKER";
/// An error description chosen to be recognisable if it leaks.
pub(super) const SECRET_ERROR_TEXT: &str = "SECRET-NOTIFICATION-TEXT";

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

/// Run `work` on this thread and return what this crate logged during it, at
/// every level. The subscriber is installed for the closure only, never as the
/// global one.
pub(super) fn captured_log(work: impl FnOnce()) -> String {
    let buffer = SharedBuffer::default();
    let subscriber = registry().with(
        fmt::layer()
            .with_ansi(false)
            .with_writer(buffer.clone())
            .with_filter(filter_fn(|meta| {
                meta.target().starts_with("freminal_notify")
            })),
    );
    tracing::subscriber::with_default(subscriber, work);
    buffer.contents()
}

/// How a `MethodError` carrying the secret name and text is logged.
fn logged_secret_error() -> String {
    format!(
        "MethodError (unlisted error name, description {} bytes)",
        SECRET_ERROR_TEXT.len()
    )
}

/// Assert that `out` holds exactly one line, that it contains `expected`, and
/// that neither the secret name nor the secret text is anywhere in it.
pub(super) fn assert_logged_without_secrets(out: &str, expected: &str) {
    assert_eq!(out.lines().count(), 1, "one log line expected: {out}");
    assert!(out.contains(expected), "missing {expected:?} in {out}");
    assert!(!out.contains("SECRETMARKER"), "error name leaked: {out}");
    assert!(
        !out.contains(SECRET_ERROR_TEXT),
        "error description leaked: {out}"
    );
}

fn state() -> DispatcherState {
    DispatcherState::new(
        SignalSender::Unfiltered,
        Box::new(NoIconLookup),
        test_assets().app_icon_png,
    )
}

/// An event sink and the receiver that keeps it connected.
fn sink() -> (EventSink, Receiver<SystemNotifyEvent>) {
    let (events, received) = crossbeam_channel::unbounded();
    (
        EventSink {
            events,
            waker: Box::new(|| {}),
        },
        received,
    )
}

/// A rig whose daemon refuses `member` with the secret name and text.
fn rig_refusing(member: &str) -> Result<Rig, Box<dyn std::error::Error>> {
    let rig = rig(&["body"])?;
    rig.fail_calls(member, SECRET_ERROR_NAME, SECRET_ERROR_TEXT);
    Ok(rig)
}

/// The members the daemon was called with, in order.
fn called_members(rig: &Rig) -> Vec<String> {
    rig.calls().into_iter().map(|(member, _)| member).collect()
}

fn plain_notification() -> PlainNotification {
    PlainNotification {
        summary: "Title".to_owned(),
        body: "Body".to_owned(),
        urgency: freminal_common::buffer_states::osc99_notification::NotificationUrgency::Normal,
    }
}

#[test]
fn a_refused_plain_notification_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("Notify")?;
    let mut state = state();

    let out = captured_log(|| plain::show_plain(&rig.client, &mut state, &plain_notification()));

    assert_logged_without_secrets(
        &out,
        &format!(
            "failed to show desktop notification: {}",
            logged_secret_error()
        ),
    );
    Ok(())
}

#[test]
fn a_refused_osc_99_notification_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("Notify")?;
    let mut state = state();
    let (sink, _events) = sink();

    let out = captured_log(|| {
        show_notification(
            &rig.client,
            &mut state,
            &sink,
            instance(1),
            None,
            &notification(),
        );
    });

    assert_logged_without_secrets(
        &out,
        &format!("OSC 99: Notify failed: {}", logged_secret_error()),
    );
    Ok(())
}

#[test]
fn a_refused_close_of_a_replaced_notification_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("CloseNotification")?;
    let mut state = state();

    let out = captured_log(|| close_replaced(&rig.client, &mut state, 7));

    assert_logged_without_secrets(
        &out,
        &format!(
            "OSC 99: closing the replaced notification failed: {}",
            logged_secret_error()
        ),
    );
    assert_eq!(called_members(&rig), ["CloseNotification"]);
    Ok(())
}

#[test]
fn a_refused_close_of_a_shown_notification_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("CloseNotification")?;
    let mut state = state();
    let (sink, events) = sink();
    state.record_shown(instance(1), None, peer_reply(5));

    let out = captured_log(|| close_instance(&rig.client, &mut state, &sink, instance(1)));

    assert_logged_without_secrets(
        &out,
        &format!(
            "OSC 99: CloseNotification failed: {}",
            logged_secret_error()
        ),
    );
    assert_eq!(called_members(&rig), ["CloseNotification"]);
    assert_eq!(
        events.try_recv()?,
        SystemNotifyEvent::Closed {
            instance: instance(1)
        },
        "a refused close still reports the notification closed"
    );
    Ok(())
}

#[test]
fn a_failed_capabilities_call_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("GetCapabilities")?;
    let mut state = state();
    let (sink, _events) = sink();

    let out = captured_log(|| {
        assert_eq!(
            refresh_capabilities(&rig.client, &mut state, &sink),
            CapabilitiesReport::Withheld
        );
    });

    assert_logged_without_secrets(
        &out,
        &format!(
            "GetCapabilities failed; assuming defaults: {}",
            logged_secret_error()
        ),
    );
    Ok(())
}

#[test]
fn a_capabilities_call_to_a_missing_daemon_logs_the_error_kind_only() -> TestResult {
    let rig = rig(&["body"])?;
    rig.fail_calls("GetCapabilities", ERROR_SERVICE_UNKNOWN, SECRET_ERROR_TEXT);
    let mut state = state();
    let (sink, _events) = sink();

    let out = captured_log(|| {
        assert_eq!(
            refresh_capabilities(&rig.client, &mut state, &sink),
            CapabilitiesReport::Withheld
        );
    });

    assert_logged_without_secrets(
        &out,
        &format!(
            "no notification daemon to ask for its capabilities: FDO ({ERROR_SERVICE_UNKNOWN}, description {} bytes)",
            SECRET_ERROR_TEXT.len()
        ),
    );
    Ok(())
}

#[test]
fn a_failed_name_owner_lookup_logs_the_error_kind_only() -> TestResult {
    let rig = rig_refusing("GetNameOwner")?;

    let out = captured_log(|| {
        assert!(matches!(
            resolve_daemon_owner(&rig.client, OwnerTracking::Bus),
            SignalSender::NoOwner
        ));
    });

    assert_logged_without_secrets(
        &out,
        &format!(
            "GetNameOwner failed ({}); the next Notify reply names the daemon",
            logged_secret_error()
        ),
    );
    Ok(())
}

/// A connect that fails with a `Failure` carrying the secret text.
fn failing_connect() -> zbus::Result<Link> {
    Err(zbus::Error::Failure(SECRET_ERROR_TEXT.to_owned()))
}

#[test]
fn a_service_that_cannot_connect_logs_the_error_kind_only() {
    let (commands_tx, commands) = crossbeam_channel::bounded(1);
    // With the sender gone the dispatcher returns from its first wait for a
    // retry, so nothing here waits for a timer.
    drop(commands_tx);
    let (sink, events) = sink();

    let out = captured_log(|| {
        run_dispatcher(
            failing_connect,
            &commands,
            &sink,
            Box::new(NoIconLookup),
            test_assets().app_icon_png,
            Duration::from_secs(60),
        );
    });

    assert_logged_without_secrets(
        &out,
        &format!(
            "system notifications are unavailable: Failure (message {} bytes)",
            SECRET_ERROR_TEXT.len()
        ),
    );
    assert_eq!(events.try_recv(), Ok(SystemNotifyEvent::Unavailable));
}

#[test]
fn a_failed_reconnect_logs_the_error_kind_only() {
    let (commands_tx, commands) = crossbeam_channel::bounded(1);
    let (sink, _events) = sink();
    // The first attempt fails and drops the last command sender, which ends
    // the loop at its next wait.
    let sender = std::cell::Cell::new(Some(commands_tx));
    let mut connect = move || {
        drop(sender.take());
        failing_connect()
    };

    let out = captured_log(|| {
        assert!(reconnect(&mut connect, &commands, &sink, Duration::from_millis(1)).is_none());
    });

    assert_logged_without_secrets(
        &out,
        &format!(
            "reconnecting to the notification service failed: Failure (message {} bytes)",
            SECRET_ERROR_TEXT.len()
        ),
    );
}
