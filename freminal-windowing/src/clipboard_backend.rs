// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which clipboard backend egui-winit builds for a window.
//!
//! On Wayland, egui-winit starts one smithay-clipboard worker thread per
//! window. Each worker polls the display connection it shares with winit, so it
//! wakes on every Wayland event the window receives, including the ones that
//! have nothing to do with the clipboard. A compositor that offers a
//! data-control global (`ext-data-control` or `zwlr-data-control`) does not need
//! that worker: arboard and wl-clipboard-rs reach the clipboard and PRIMARY
//! through connections of their own, with no keyboard focus or serial.
//!
//! egui-winit builds its smithay-clipboard only when the display target it is
//! given reports a Wayland display handle, and it uses that target for nothing
//! else (`State::new` reads it once, for the clipboard). Giving it a target that
//! reports no handle therefore turns the smithay worker off while arboard, which
//! egui-winit initialises independently, still serves copy, paste and PRIMARY.
//!
//! Compositors without data-control (GNOME) are left on the smithay path, which
//! is the only one that works there with focus-gated access. Anything else the
//! probe cannot settle also stays on the smithay path, so a failed or slow check
//! never changes behaviour.
//!
//! The choice is made once per process. The probe opens its own short-lived
//! Wayland connection, so it is run on a thread with a deadline.
//!
//! The module exists only on the targets where egui-winit has a smithay-clipboard
//! to turn off (Linux and the BSDs); elsewhere the window is passed through.
//!
//! The paste workaround in the event loop (`read_shared_clipboard`) is kept as
//! it is. On the smithay path it is still required: only the first window's
//! smithay instance receives the data-device events. On the data-control path
//! every window's arboard reads independently, so the workaround is no longer
//! needed there, but it reads through a working window's clipboard and so
//! remains correct.

use std::sync::OnceLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, RawDisplayHandle};

/// How long the data-control probe may take before it is given up on.
///
/// The probe is two Wayland round trips on a fresh connection, which take a few
/// milliseconds. The deadline only bounds a wedged compositor, and the cost is
/// paid once, while the first window is created.
const PROBE_DEADLINE: Duration = Duration::from_millis(500);

/// What the data-control probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataControlProbe {
    /// A data-control global is offered and the compositor signalled PRIMARY
    /// selection support.
    Offered,
    /// A data-control global is offered, but PRIMARY selection is not supported
    /// through it.
    OfferedWithoutPrimary,
    /// The compositor offers no data-control global.
    Absent,
    /// A data-control global is offered, but the compositor has no seat, so
    /// nothing more could be checked.
    NoSeat,
    /// The probe could not connect to or talk to the compositor, or it died.
    Failed,
    /// The probe did not finish within [`PROBE_DEADLINE`].
    TimedOut,
}

/// The display protocol a window runs on, as far as the clipboard choice cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayProtocol {
    Wayland,
    /// X11, macOS, Windows and anything else.
    Other,
}

impl DisplayProtocol {
    /// The protocol of the display `display` is connected to.
    fn of(display: &dyn HasDisplayHandle) -> Self {
        match display.display_handle().map(|handle| handle.as_raw()) {
            Ok(RawDisplayHandle::Wayland(_)) => Self::Wayland,
            _ => Self::Other,
        }
    }
}

/// The clipboard backend a window gets, with what decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardBackend {
    /// arboard and wl-clipboard-rs over data-control; no smithay worker.
    DataControl(DataControlProbe),
    /// egui-winit's smithay-clipboard on Wayland, as before.
    Smithay(DataControlProbe),
    /// Not Wayland: egui-winit's own choice, unchanged.
    Platform,
}

/// Choose the backend for a window on `protocol`, asking `probe` only on Wayland.
pub fn select_backend(
    protocol: DisplayProtocol,
    probe: impl FnOnce() -> DataControlProbe,
) -> ClipboardBackend {
    match protocol {
        DisplayProtocol::Other => ClipboardBackend::Platform,
        DisplayProtocol::Wayland => match probe() {
            outcome @ DataControlProbe::Offered => ClipboardBackend::DataControl(outcome),
            // Data-control without PRIMARY would lose egui-winit's own PRIMARY
            // support (a selection settled in a chrome text field, and its read on a
            // middle press), which smithay's primary-selection device provides, so it
            // stays on smithay.
            outcome @ (DataControlProbe::OfferedWithoutPrimary
            | DataControlProbe::Absent
            | DataControlProbe::NoSeat
            | DataControlProbe::Failed
            | DataControlProbe::TimedOut) => ClipboardBackend::Smithay(outcome),
        },
    }
}

/// The backend for this process, decided on the first call from `display` and
/// logged once. Later calls, for later windows, return the same answer.
///
/// On Wayland the first window waits up to [`PROBE_DEADLINE`] for the probe. On
/// a wedged compositor the abandoned probe thread can keep its own Wayland
/// connection for the life of the process; see [`probe_within`].
pub fn process_backend(display: &dyn HasDisplayHandle) -> ClipboardBackend {
    static BACKEND: OnceLock<ClipboardBackend> = OnceLock::new();
    *BACKEND.get_or_init(|| {
        let backend = select_backend(DisplayProtocol::of(display), || {
            probe_within(PROBE_DEADLINE, wayland_probe::probe)
        });
        tracing::info!(?backend, "clipboard backend chosen");
        backend
    })
}

/// Run `probe` on a thread of its own and wait at most `deadline` for it.
///
/// A probe that outlives the deadline is left to finish and discard its result.
/// A thread blocked on a wedged compositor may never finish, and it owns the
/// Wayland connection the probe opened, so that connection can stay open until
/// the process exits. The caller waits for the whole `deadline` in that case.
fn probe_within(
    deadline: Duration,
    probe: impl FnOnce() -> DataControlProbe + Send + 'static,
) -> DataControlProbe {
    let (sender, receiver) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("clipboard-probe".to_owned())
        .spawn(move || {
            // The receiver is gone once the deadline has passed, and the result
            // is then of no use.
            let _ = sender.send(probe());
        });
    if spawned.is_err() {
        return DataControlProbe::Failed;
    }
    match receiver.recv_timeout(deadline) {
        Ok(outcome) => outcome,
        Err(RecvTimeoutError::Timeout) => DataControlProbe::TimedOut,
        // The probe thread died without answering.
        Err(RecvTimeoutError::Disconnected) => DataControlProbe::Failed,
    }
}

/// The display target handed to `egui_winit::State::new`.
///
/// On the data-control path it reports no display handle, so egui-winit builds
/// no smithay-clipboard. Everywhere else it passes the real window through.
pub struct ClipboardDisplayTarget<'a> {
    backend: ClipboardBackend,
    real: &'a dyn HasDisplayHandle,
}

impl<'a> ClipboardDisplayTarget<'a> {
    pub fn new(backend: ClipboardBackend, real: &'a dyn HasDisplayHandle) -> Self {
        Self { backend, real }
    }
}

impl HasDisplayHandle for ClipboardDisplayTarget<'_> {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        match self.backend {
            ClipboardBackend::DataControl(_) => Err(HandleError::Unavailable),
            ClipboardBackend::Smithay(_) | ClipboardBackend::Platform => self.real.display_handle(),
        }
    }
}

mod wayland_probe {
    use wl_clipboard_rs::utils::{PrimarySelectionCheckError, is_primary_selection_supported};

    use super::DataControlProbe;

    /// Ask the compositor, over a connection of its own, for data-control.
    pub(super) fn probe() -> DataControlProbe {
        classify(&is_primary_selection_supported())
    }

    pub(super) const fn classify(
        result: &Result<bool, PrimarySelectionCheckError>,
    ) -> DataControlProbe {
        match *result {
            Ok(true) => DataControlProbe::Offered,
            Ok(false) => DataControlProbe::OfferedWithoutPrimary,
            Err(PrimarySelectionCheckError::MissingProtocol) => DataControlProbe::Absent,
            Err(PrimarySelectionCheckError::NoSeats) => DataControlProbe::NoSeat,
            Err(
                PrimarySelectionCheckError::SocketOpenError(_)
                | PrimarySelectionCheckError::WaylandConnection(_)
                | PrimarySelectionCheckError::WaylandCommunication(_),
            ) => DataControlProbe::Failed,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn classifies_every_probe_result() {
            assert_eq!(classify(&Ok(true)), DataControlProbe::Offered);
            assert_eq!(
                classify(&Ok(false)),
                DataControlProbe::OfferedWithoutPrimary
            );
            assert_eq!(
                classify(&Err(PrimarySelectionCheckError::MissingProtocol)),
                DataControlProbe::Absent
            );
            assert_eq!(
                classify(&Err(PrimarySelectionCheckError::NoSeats)),
                DataControlProbe::NoSeat
            );
            assert_eq!(
                classify(&Err(PrimarySelectionCheckError::SocketOpenError(
                    std::io::Error::other("no socket")
                ))),
                DataControlProbe::Failed
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc;

    use super::*;

    /// A display target with a real, pointer-free handle, standing in for a window.
    struct StubDisplay;

    impl HasDisplayHandle for StubDisplay {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }

    #[test]
    fn data_control_present_selects_data_control() {
        assert_eq!(
            select_backend(DisplayProtocol::Wayland, || DataControlProbe::Offered),
            ClipboardBackend::DataControl(DataControlProbe::Offered)
        );
    }

    #[test]
    fn data_control_without_primary_keeps_smithay() {
        assert_eq!(
            select_backend(DisplayProtocol::Wayland, || {
                DataControlProbe::OfferedWithoutPrimary
            }),
            ClipboardBackend::Smithay(DataControlProbe::OfferedWithoutPrimary)
        );
    }

    #[test]
    fn data_control_absent_selects_smithay() {
        assert_eq!(
            select_backend(DisplayProtocol::Wayland, || DataControlProbe::Absent),
            ClipboardBackend::Smithay(DataControlProbe::Absent)
        );
    }

    #[test]
    fn unsettled_probes_select_smithay() {
        for outcome in [
            DataControlProbe::NoSeat,
            DataControlProbe::Failed,
            DataControlProbe::TimedOut,
        ] {
            assert_eq!(
                select_backend(DisplayProtocol::Wayland, || outcome),
                ClipboardBackend::Smithay(outcome)
            );
        }
    }

    #[test]
    fn non_wayland_selects_platform_without_probing() {
        let probes = Cell::new(0_u32);
        let backend = select_backend(DisplayProtocol::Other, || {
            probes.set(probes.get() + 1);
            DataControlProbe::Offered
        });
        assert_eq!(backend, ClipboardBackend::Platform);
        assert_eq!(probes.get(), 0, "the probe must not run off Wayland");
    }

    #[test]
    fn protocol_of_a_non_wayland_handle_is_other() {
        assert_eq!(DisplayProtocol::of(&StubDisplay), DisplayProtocol::Other);
    }

    #[test]
    fn probe_within_returns_the_probe_result() {
        let outcome = probe_within(Duration::from_secs(5), || DataControlProbe::Offered);
        assert_eq!(outcome, DataControlProbe::Offered);
    }

    #[test]
    fn probe_within_gives_up_on_a_stuck_probe() {
        let (release, held) = mpsc::channel::<()>();
        let outcome = probe_within(Duration::from_millis(20), move || {
            // Blocks until the test drops `release`.
            let _ = held.recv();
            DataControlProbe::Offered
        });
        assert_eq!(outcome, DataControlProbe::TimedOut);
        drop(release);
    }

    #[test]
    fn probe_within_reports_a_dead_probe_as_failed() {
        let outcome = probe_within(Duration::from_secs(5), || {
            // The probe thread's panic is the case under test; the closure
            // must not return a result.
            std::panic::resume_unwind(Box::new("probe died"))
        });
        assert_eq!(outcome, DataControlProbe::Failed);
    }

    #[test]
    fn data_control_target_reports_no_display_handle() {
        let real = StubDisplay;
        let target = ClipboardDisplayTarget::new(
            ClipboardBackend::DataControl(DataControlProbe::Offered),
            &real,
        );
        assert!(matches!(
            target.display_handle(),
            Err(HandleError::Unavailable)
        ));
    }

    #[test]
    fn other_backends_pass_the_real_handle_through() {
        let real = StubDisplay;
        for backend in [
            ClipboardBackend::Smithay(DataControlProbe::Absent),
            ClipboardBackend::Platform,
        ] {
            let target = ClipboardDisplayTarget::new(backend, &real);
            let handle = target.display_handle().map(|handle| handle.as_raw()).ok();
            assert!(
                matches!(handle, Some(RawDisplayHandle::Windows(_))),
                "{backend:?} must hand egui-winit the real handle"
            );
        }
    }

    /// egui-winit builds its smithay-clipboard only from `display_handle().ok()`
    /// being a Wayland handle. The data-control target gives it `None`, so it
    /// builds none, and `State::new` still constructs.
    #[test]
    fn egui_winit_state_builds_on_the_data_control_target() {
        let real = StubDisplay;
        let target = ClipboardDisplayTarget::new(
            ClipboardBackend::DataControl(DataControlProbe::Offered),
            &real,
        );
        assert!(target.display_handle().ok().is_none());
        let _state = egui_winit::State::new(
            egui::Context::default(),
            egui::ViewportId::ROOT,
            &target,
            None,
            None,
            None,
        );
    }
}
