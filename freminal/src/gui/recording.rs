// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Runtime recording toggle.
//!
//! The GUI-side entry point for starting and stopping FREC v2 session
//! recordings at runtime. The recording stream itself is owned by a
//! writer thread spawned by [`freminal_terminal_emulator::recording::start_recording`];
//! this module wires the toggle (`KeyAction::ToggleRecording` and the
//! Session menu entry) into the application state.
//!
//! # Why two fields on `FreminalGui`
//!
//! `recording_swap` is shared with every PTY thread via `RecordingSwap`
//! (an `ArcSwap`). Each pane checks the swap on every event it emits; a
//! non-`None` value means "record this event". The GUI flips recording
//! on or off by storing a new handle (or clearing it) into the swap —
//! no per-pane plumbing required.
//!
//! `recording_join` lives solely on the GUI side so that stopping a
//! recording can deterministically block until the writer thread has
//! finalized the output file. Without it the file would only be flushed
//! when the *last* `RecordingHandle` clone is dropped, which happens at
//! process shutdown — unsuitable for a runtime toggle.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use freminal_common::config::ShellConfig;
use freminal_common::term_name::{TermName, TermPlatform};

use freminal_terminal_emulator::recording::{
    EventPayload, RecordingError, RecordingHandle, RecordingHealth, RecordingMetadata,
    TopologySnapshot, start_recording,
};

use super::layout_recorder::{LayoutRecorder, LiveWindow, build_window_snapshot};

/// The `term` a recording's header records: the `TERM` panes get from `[shell] term`.
///
/// A recording has one header for every pane, so a `TERM` set in an individual
/// pane's (or layout's) `env` map cannot be represented here; such a pane still gets
/// that value for its child and for XTGETTCAP `TN`.
#[must_use]
pub fn recording_term(shell: &ShellConfig) -> TermName {
    TermName::resolve(shell, TermPlatform::current(), None)
}

/// Title of the toast raised when a recording's writer fails.
const RECORDING_FAILED_TITLE: &str = "Recording failed";

/// Detail line of the failure toast; the recording's file is named when known.
///
/// A `--recording-path` recording has no known path here, so it gets the shorter text.
fn recording_failure_detail(path: Option<&std::path::Path>) -> String {
    path.map_or_else(
        || "The file is incomplete.".to_owned(),
        |path| {
            format!(
                "Could not write {}; the file is incomplete.",
                path.display()
            )
        },
    )
}

/// A recording failure that has been noticed and not yet announced.
///
/// A failure noticed while no frame is shown waits here so that its toast's
/// lifetime starts when a window can show it: a toast's lifetime runs from the
/// moment it is pushed, so one pushed while every window's frames are withheld
/// could expire unseen. A second failure while one is pending replaces it; a
/// failure clears the recording first, so only one recording can fail at a time
/// and the newer notice is the one worth announcing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecordingFailureNotice {
    /// The failed recording's file, when it is known.
    pub(super) path: Option<std::path::PathBuf>,
}

/// Whether recording has been asked to be turned on or off and not yet been.
///
/// The request is made inside a frame, where the window being drawn is out of
/// the window map, and is carried out once it is back: a recording started
/// sooner would not describe that window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RecordingToggle {
    /// Leave recording as it is.
    #[default]
    NotRequested,
    /// Turn it on if it is off, and off if it is on.
    Requested,
}

/// The longest the GUI thread is held, in total, to get the last layout of
/// ending windows and recordings into a full queue. A writer that is merely
/// behind makes room in far less; one that has not after this long is stuck on
/// its disk, and closing a window must not hang on it.
#[cfg(not(test))]
pub(super) const FINAL_LAYOUT_WAIT: Duration = Duration::from_millis(500);
/// Tests that let the writer catch up must not depend on how fast it does. Those
/// about a writer that never does set a short wait themselves.
#[cfg(test)]
pub(super) const FINAL_LAYOUT_WAIT: Duration = Duration::from_secs(3600);

/// `win` as the layout recorder reads it.
const fn live_window(window_id: u32, win: &super::window::PerWindowState) -> LiveWindow<'_> {
    LiveWindow {
        window_id,
        tabs: &win.tabs,
        size: win.last_known_size,
        position: win.last_known_position,
    }
}

/// How many names one second offers before starting a recording is given up
/// on. Nobody starts this many in a second, so reaching it means something is
/// wrong with the directory, and the search must not go on for ever.
const MAX_NAMES_PER_SECOND: u32 = 100;

/// The name of the `attempt`th recording started `seconds` after the Unix
/// epoch.
fn recording_file_name(seconds: u64, attempt: u32) -> String {
    match attempt {
        0 => format!("freminal-{seconds}.frec"),
        n => format!("freminal-{seconds}-{n}.frec"),
    }
}

/// Create an empty file in `dir` under a name no other file has.
///
/// The writer truncates whatever it is given, so the name has to be taken by
/// creating it: that is what keeps an earlier recording from being written
/// over. On Unix the file is private from the start, so that nobody else can
/// open it before the writer does and read what is then written.
///
/// # Errors
///
/// Returns the path last tried along with why no file was created there.
fn reserve_recording_file(dir: &Path, seconds: u64) -> Result<PathBuf, (PathBuf, std::io::Error)> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let mut attempt = 0;
    loop {
        let path = dir.join(recording_file_name(seconds, attempt));
        match options.open(&path) {
            Ok(_) => return Ok(path),
            Err(e)
                if e.kind() == std::io::ErrorKind::AlreadyExists
                    && attempt + 1 < MAX_NAMES_PER_SECOND =>
            {
                attempt += 1;
            }
            Err(e) => return Err((path, e)),
        }
    }
}

/// Run `start` on a new file in `dir`, and remove the file again if it fails.
///
/// # Errors
///
/// Returns the path concerned along with the error, whether no file could be
/// created or `start` failed.
fn start_in_new_file<T>(
    dir: &Path,
    seconds: u64,
    start: impl FnOnce(&Path) -> Result<T, RecordingError>,
) -> Result<(PathBuf, T), (PathBuf, RecordingError)> {
    let path =
        reserve_recording_file(dir, seconds).map_err(|(path, e)| (path, RecordingError::Io(e)))?;
    match start(&path) {
        Ok(started) => Ok((path, started)),
        Err(e) => {
            if let Err(remove) = std::fs::remove_file(&path) {
                tracing::warn!("Failed to remove {}: {remove}", path.display());
            }
            Err((path, e))
        }
    }
}

impl super::FreminalGui {
    /// Ask for recording to be turned on or off at the end of this pass. A
    /// second request before then cancels the first.
    pub(super) const fn request_recording_toggle(&mut self) {
        self.recording_toggle = match self.recording_toggle {
            RecordingToggle::NotRequested => RecordingToggle::Requested,
            RecordingToggle::Requested => RecordingToggle::NotRequested,
        };
    }

    /// While a recording runs, write the layout of every window whose tabs or
    /// panes have changed since it was last written.
    ///
    /// Without a recording this is one branch: no tree is read. With one and
    /// nothing changed, nothing is allocated.
    pub(super) fn record_layouts(&mut self) {
        // A pass is running again, so whatever windows were ending are done.
        self.final_wait_left = FINAL_LAYOUT_WAIT;
        let Some(recorder) = self.layout_recorder.as_mut() else {
            return;
        };
        let Some(recording) = self.recording_swap.load_full() else {
            return;
        };
        for (&os_wid, win) in &self.windows {
            let window_id = super::assign_recording_window_id(
                &mut self.recording_window_ids,
                &mut self.next_recording_window_id,
                os_wid,
            );
            recorder.record_window(&recording, live_window(window_id, win));
        }
    }

    /// Run `write` with the deadline for an ending window's events.
    ///
    /// Several windows can end with no pass between them, at exit or on
    /// quitting all of them, so they share [`FINAL_LAYOUT_WAIT`]: what one
    /// uses is not there for the next.
    fn within_final_wait(&mut self, write: impl FnOnce(&mut Self, Instant)) {
        let began = Instant::now();
        write(self, began + self.final_wait_left);
        self.final_wait_left = self.final_wait_left.saturating_sub(began.elapsed());
    }

    /// Write `os_wid`'s layout, if it is not already written, while the window
    /// is still in the window map to be read.
    fn write_final_layout(
        &mut self,
        os_wid: super::WindowId,
        recording: &RecordingHandle,
        deadline: Instant,
    ) {
        let Some(recorder) = self.layout_recorder.as_mut() else {
            return;
        };
        let Some(win) = self.windows.get(&os_wid) else {
            return;
        };
        let window_id = super::assign_recording_window_id(
            &mut self.recording_window_ids,
            &mut self.next_recording_window_id,
            os_wid,
        );
        recorder.record_window_by(recording, live_window(window_id, win), deadline);
    }

    /// The window `os_wid` is about to leave the window map for good: write
    /// its last layout, forget it, and record that it closed.
    pub(super) fn record_window_closing(&mut self, os_wid: super::WindowId) {
        let recording = self.recording_swap.load_full();
        self.within_final_wait(|gui, deadline| {
            if let Some(recording) = &recording {
                gui.write_final_layout(os_wid, recording, deadline);
            }
            // A window the recording never knew of gets no event.
            let Some(window_id) = gui.recording_window_ids.remove(&os_wid) else {
                return;
            };
            if let Some(recorder) = gui.layout_recorder.as_mut() {
                recorder.forget_window(window_id);
            }
            if let Some(recording) = &recording {
                // Counted in the file's footer if it is dropped even so.
                let _ = recording.emit_by(EventPayload::WindowClose { window_id }, deadline);
            }
        });
    }

    /// The window `os_wid` is being destroyed while still in the window map,
    /// as at exit: write its last layout.
    pub(super) fn record_window_destroyed(&mut self, os_wid: super::WindowId) {
        let Some(recording) = self.recording_swap.load_full() else {
            return;
        };
        self.within_final_wait(|gui, deadline| {
            gui.write_final_layout(os_wid, &recording, deadline);
        });
    }

    /// The end of a pass, with every window back in the window map: write any
    /// changed layout, then turn recording on or off if that was asked for.
    ///
    /// Writing first means a recording being stopped gets the last change.
    /// `sink` is asked to repaint only after a toggle, whose toast and
    /// recording indicator appear after the frame was drawn; an idle pass must
    /// not cause another.
    pub(super) fn finish_recording_pass(
        &mut self,
        sink: &impl super::follow_up_frame::RepaintSink,
    ) {
        self.record_layouts();
        match std::mem::take(&mut self.recording_toggle) {
            RecordingToggle::NotRequested => {}
            RecordingToggle::Requested => {
                self.toggle_recording();
                for &window_id in self.windows.keys() {
                    sink.request_repaint(window_id);
                }
                self.wake_toast_displays(sink);
            }
        }
    }

    /// Build a full [`TopologySnapshot`] describing every open window,
    /// tab, and pane at this instant.
    ///
    /// Used when a recording is started mid-session so that the FREC
    /// header reflects the actual state of the application rather than
    /// an empty topology.
    ///
    /// - Window geometry is taken from each window's cached
    ///   `last_known_size` / `last_known_position`.
    /// - Per-pane CWDs are read best-effort via `/proc` on Linux (see
    ///   [`Self::read_cwd_for_pane_with_extra`]).
    /// - Shell commands are not tracked today and are always `None`.
    #[must_use]
    pub(super) fn build_topology_snapshot(&mut self) -> TopologySnapshot {
        // Collect window ids first so we can mutably assign recording ids
        // without holding an immutable borrow across the `recording_window_id`
        // call.
        let os_window_ids: Vec<super::WindowId> = self.windows.keys().copied().collect();

        let mut windows = Vec::with_capacity(os_window_ids.len());
        for os_wid in os_window_ids {
            let rec_wid = self.recording_window_id(os_wid);

            // Re-borrow after the mutable call above.
            let Some(win) = self.windows.get(&os_wid) else {
                continue;
            };

            windows.push(build_window_snapshot(live_window(rec_wid, win), |pid| {
                self.read_cwd_for_pane_with_extra(pid, None)
            }));
        }

        TopologySnapshot { windows }
    }

    /// Return `true` when a FREC v2 recording is currently being written.
    #[must_use]
    pub(super) fn is_recording(&self) -> bool {
        self.recording_swap.load().is_some()
    }

    /// Toggle the FREC v2 recording on or off.
    ///
    /// When starting, a new output file is created under the platform
    /// recording library directory (see
    /// [`freminal_common::config::recording_library_dir`]) with a
    /// timestamped filename. The current topology is snapshotted and
    /// embedded in the FREC header so the recording can be replayed
    /// without reconstructing the pre-existing layout from events.
    ///
    /// When stopping, the swap is cleared (so panes stop emitting
    /// events) and the writer thread is joined so callers can be
    /// confident the file is fully flushed before this returns.
    ///
    /// Errors are surfaced via toast notifications; the toggle is
    /// best-effort and never panics.
    fn toggle_recording(&mut self) {
        if self.is_recording() {
            self.stop_recording();
        } else {
            self.start_recording();
        }
    }

    fn start_recording(&mut self) {
        let dir = self
            .recording_dir_override
            .clone()
            .or_else(freminal_common::config::recording_library_dir);
        let Some(dir) = dir else {
            tracing::error!("Cannot start recording: no recording library directory available");
            self.push_error_toast(
                "Cannot start recording",
                Some("No recording library directory is available on this platform.".to_owned()),
            );
            return;
        };

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let metadata = RecordingMetadata {
            freminal_version: env!("CARGO_PKG_VERSION").to_string(),
            created_at: now,
            term: recording_term(&self.config.shell).to_string(),
            initial_topology: self.build_topology_snapshot(),
            scrollback_limit: self.config.scrollback.limit.try_into().unwrap_or(u32::MAX),
        };

        let started = start_in_new_file(&dir, now, |path| start_recording(path, metadata, 4096));
        match started {
            Ok((path, (handle, join))) => {
                tracing::info!("Started recording to {}", path.display());
                let handle = Arc::new(handle);
                handle.wake_on_failure(self.notify_wake.broadcast_waker());
                self.recording_swap.store(Some(handle));
                self.recording_join = Some(join);
                // The file begins with the layout of every window.
                self.layout_recorder = Some(LayoutRecorder::default());
                self.record_layouts();
                self.route_freminal_toast(
                    freminal_common::config::FreminalToastCategory::Recording,
                    crate::gui::toast::ToastKind::Info,
                    "Recording started",
                    Some(format!("Saving to {}", path.display())),
                    crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
                );
                self.recording_path = Some(path);
            }
            Err((path, e)) => {
                tracing::error!("Failed to start recording to {}: {e}", path.display());
                self.push_error_toast(
                    "Failed to start recording",
                    Some(format!("{}: {e}", path.display())),
                );
            }
        }
    }

    /// Notice a recording whose writer has failed and turn the toggle off,
    /// without telling the user.
    ///
    /// This needs no frame, so a window whose frames are withheld calls it
    /// too. The announcement waits in `recording_failure_notice` for
    /// [`Self::poll_recording_health`]. When no recording is active and
    /// nothing is pending it is a single swap load. Several windows may call
    /// it in one pass: the first clears the swap, so later calls find nothing
    /// to do.
    pub(super) fn notice_recording_failure(&mut self) {
        let Some(handle) = self.recording_swap.load_full() else {
            return;
        };
        if handle.health() == RecordingHealth::Failed {
            self.handle_recording_failure(handle);
        }
    }

    /// Notice a recording whose writer has failed, turn the toggle off, and
    /// raise the failure toast.
    ///
    /// Called once at the start of every `update()`. The failure is always
    /// noticed, but it is announced only when `window_id` is a terminal window,
    /// whose frame draws the toast stack, so the toast's lifetime starts when a
    /// window can display it. The Settings window has no terminal state and
    /// never draws the stack, so it leaves the notice pending for the next
    /// terminal window. A failure that [`Self::notice_recording_failure`] found
    /// earlier, while no frame was shown, is announced here too.
    pub(super) fn poll_recording_health(&mut self, window_id: super::WindowId) {
        self.notice_recording_failure();
        if !self.windows.contains_key(&window_id) {
            return;
        }
        if let Some(notice) = self.recording_failure_notice.take() {
            self.raise_recording_failure_toast(notice.path.as_deref());
        }
    }

    /// Raise the "Recording failed" toast; `path` is the recording's file when known.
    fn raise_recording_failure_toast(&self, path: Option<&std::path::Path>) {
        self.route_freminal_toast(
            freminal_common::config::FreminalToastCategory::Recording,
            crate::gui::toast::ToastKind::Error,
            RECORDING_FAILED_TITLE,
            Some(recording_failure_detail(path)),
            crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
        );
    }

    /// Turn recording off after `failed`'s writer failed, and leave a
    /// [`RecordingFailureNotice`] for [`Self::poll_recording_health`] to announce.
    ///
    /// The swap is cleared only if it still holds `failed`; if a newer
    /// recording has replaced it, that recording's join handle and path are
    /// left alone.
    fn handle_recording_failure(&mut self, failed: Arc<RecordingHandle>) {
        let current = Some(Arc::clone(&failed));
        let previous = self
            .recording_swap
            .compare_and_swap(&current, None::<Arc<RecordingHandle>>);
        let cleared = previous
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, &failed));
        // Release every clone of the handle held here.
        drop(previous);
        drop(current);
        drop(failed);
        if !cleared {
            return;
        }
        self.layout_recorder = None;

        // Detach the writer instead of joining it. A failed writer does no more
        // I/O and stays registered, so the quit finish waits for it; joining here
        // could block the GUI on any sender that is still alive.
        drop(self.recording_join.take());

        let path = self.recording_path.take();
        tracing::error!("Recording failed; the file is incomplete");
        self.recording_failure_notice = Some(RecordingFailureNotice { path });
    }

    /// Report a recording that failed during a stop, which is a user action on
    /// a real frame: the toast is raised at once.
    fn report_failed_stop(&mut self) {
        let path = self.recording_path.take();
        tracing::error!("Recording failed; the file is incomplete");
        self.raise_recording_failure_toast(path.as_deref());
    }

    fn stop_recording(&mut self) {
        // Take the handle out first so PTY threads immediately stop emitting
        // events. Dropping the handle(s) they may have cloned inside
        // `RecordingSwap` closes the sender side of the channel, which
        // causes the writer thread to exit its loop and finalize.
        let old = self.recording_swap.swap(None);
        // With the panes no longer adding to the queue, write what the last
        // pass could not.
        if let Some(recording) = &old {
            self.final_wait_left = FINAL_LAYOUT_WAIT;
            let open: Vec<super::WindowId> = self.windows.keys().copied().collect();
            self.within_final_wait(|gui, deadline| {
                for os_wid in open {
                    gui.write_final_layout(os_wid, recording, deadline);
                }
            });
        }
        self.layout_recorder = None;
        let failed = old
            .as_ref()
            .is_some_and(|handle| handle.health() == RecordingHealth::Failed);
        drop(old);

        if failed {
            // Same reasoning as `handle_recording_failure`: no join.
            drop(self.recording_join.take());
            self.report_failed_stop();
            return;
        }

        if let Some(mut join) = self.recording_join.take() {
            // Block until the writer has flushed and finalized the file.
            // The writer is I/O-bound but the file size is bounded by the
            // session length, so this returns quickly in practice.
            join.join();
            // The queued events, the last block and the footer are written
            // after the check above, so a failure there only shows now.
            if join.health() == RecordingHealth::Failed {
                self.report_failed_stop();
                return;
            }
        }
        // A `--recording-path` recording has no join handle here: it cannot be
        // waited for, so a failure in its final write is not seen and the stop
        // is reported as a plain stop.

        if let Some(path) = self.recording_path.take() {
            tracing::info!("Stopped recording; file saved to {}", path.display());
            self.route_freminal_toast(
                freminal_common::config::FreminalToastCategory::Recording,
                crate::gui::toast::ToastKind::Info,
                "Recording stopped",
                Some(format!("Saved to {}", path.display())),
                crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
            );
        } else {
            tracing::info!("Stopped recording");
            self.route_freminal_toast(
                freminal_common::config::FreminalToastCategory::Recording,
                crate::gui::toast::ToastKind::Info,
                "Recording stopped",
                None,
                crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{LayoutRecorder, recording_failure_detail, recording_term};
    use crate::gui::test_support::{RecordingSink, gui_with_windows};
    use crate::gui::toast::{ToastKind, ToastPlacement};
    use crate::recording_exit::recording_test_lock;
    use freminal_common::config::{Config, FreminalToastRouting, ShellConfig};
    use freminal_common::term_name::TermPlatform;
    use freminal_notify::PlainSink;
    use freminal_terminal_emulator::recording::{
        EventPayload, RecordingMetadata, TopologySnapshot, flush_active_recordings,
        parse_recording, start_failing_recording, start_recording,
        start_recording_failing_after_header, start_recording_failing_at_footer,
    };
    use freminal_windowing::WindowId;

    const LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

    fn recorded_term(shell: &ShellConfig) -> String {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("term.frec");
        let metadata = RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: recording_term(shell).to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: 10_000,
        };
        let (handle, mut join) = start_recording(&path, metadata, 64).unwrap();
        drop(handle);
        join.join();
        parse_recording(&path).unwrap().metadata.term
    }

    #[test]
    fn header_records_the_default_term() {
        assert_eq!(
            recorded_term(&ShellConfig::default()),
            TermPlatform::current().default_term()
        );
    }

    #[test]
    fn header_records_the_configured_term() {
        let shell = ShellConfig {
            term: Some("xterm-256color".to_owned()),
            ..ShellConfig::default()
        };
        assert_eq!(recorded_term(&shell), "xterm-256color");
    }

    fn metadata() -> RecordingMetadata {
        RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: TopologySnapshot { windows: vec![] },
            scrollback_limit: 10_000,
        }
    }

    /// A GUI holding a failed recording (join handle and path included), once
    /// the writer has reported the failure.
    fn gui_with_failed_recording(config: &Config) -> super::super::FreminalGui {
        let (mut gui, _) = gui_with_windows(config, &[1]);
        let (handle, join) = start_failing_recording(metadata(), 16).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        handle.wake_on_failure(Box::new(move || {
            let _ = tx.send(());
        }));
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("the writer reports its failure");
        gui.recording_swap.store(Some(Arc::new(handle)));
        gui.recording_join = Some(join);
        gui.recording_path = Some(std::path::PathBuf::from("/tmp/failed.frec"));
        gui
    }

    #[test]
    fn a_failed_recording_turns_the_toggle_off_and_raises_one_error_toast() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_failed_recording(&Config::default());
        gui.layout_recorder = Some(LayoutRecorder::default());
        assert!(gui.is_recording());

        gui.poll_recording_health(WindowId::for_test(1));

        assert!(!gui.is_recording());
        assert!(gui.layout_recorder.is_none());
        assert!(gui.recording_path.is_none());
        assert!(gui.recording_join.is_none());
        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(gui.toasts.borrow().last_kind(), Some(ToastKind::Error));
        assert_eq!(
            gui.toasts.borrow().last_placement(),
            Some(ToastPlacement::WINDOW_CENTERED)
        );
    }

    #[test]
    fn a_failure_noticed_by_a_withheld_frame_is_announced_by_the_next_real_frame() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_failed_recording(&Config::default());
        let host = RecordingSink::default();
        assert!(gui.is_recording());

        gui.withheld_frame_pass(
            WindowId::for_test(1),
            None,
            &host,
            std::time::Instant::now(),
            |_| PlainSink::nowhere(),
        );

        assert!(!gui.is_recording());
        assert!(gui.recording_path.is_none());
        assert!(gui.recording_join.is_none());
        assert_eq!(
            gui.toasts.borrow().len(),
            0,
            "no frame is shown, so the toast would expire unseen"
        );

        gui.poll_recording_health(WindowId::for_test(1));

        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(gui.toasts.borrow().last_kind(), Some(ToastKind::Error));
        assert_eq!(
            gui.toasts.borrow().last_placement(),
            Some(ToastPlacement::WINDOW_CENTERED)
        );

        gui.poll_recording_health(WindowId::for_test(1));
        assert_eq!(gui.toasts.borrow().len(), 1, "announced once");
    }

    #[test]
    fn the_settings_window_notices_a_failed_recording_on_a_withheld_frame() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_failed_recording(&Config::default());
        gui.settings_window_id = Some(WindowId::for_test(1));
        let host = RecordingSink::default();

        gui.withheld_frame_pass(
            WindowId::for_test(1),
            None,
            &host,
            std::time::Instant::now(),
            |_| PlainSink::nowhere(),
        );

        assert!(!gui.is_recording());
        assert_eq!(gui.toasts.borrow().len(), 0);
        assert!(
            gui.recording_failure_notice.is_some(),
            "the notice stays pending for a terminal window"
        );
    }

    #[test]
    fn the_settings_window_poll_leaves_the_notice_for_a_terminal_window() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_failed_recording(&Config::default());
        let settings = WindowId::for_test(99);
        gui.settings_window_id = Some(settings);

        gui.poll_recording_health(settings);

        assert!(!gui.is_recording());
        assert_eq!(
            gui.toasts.borrow().len(),
            0,
            "the Settings window draws no toasts"
        );
        assert!(gui.recording_failure_notice.is_some());

        gui.poll_recording_health(WindowId::for_test(1));

        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(gui.toasts.borrow().last_kind(), Some(ToastKind::Error));
        assert!(gui.recording_failure_notice.is_none());

        gui.poll_recording_health(WindowId::for_test(1));
        assert_eq!(gui.toasts.borrow().len(), 1, "announced once");
    }

    #[test]
    fn stopping_a_recording_whose_footer_write_fails_raises_the_failure_toast() {
        let _lock = recording_test_lock();
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let (handle, join) = start_recording_failing_at_footer(metadata(), 16).unwrap();
        handle.emit(EventPayload::WindowClose { window_id: 0 });
        gui.recording_swap.store(Some(Arc::new(handle)));
        gui.recording_join = Some(join);
        gui.recording_path = Some(std::path::PathBuf::from("/tmp/footer-failed.frec"));
        gui.layout_recorder = Some(LayoutRecorder::default());
        assert!(gui.is_recording());

        gui.toggle_recording();

        assert!(!gui.is_recording());
        assert!(gui.layout_recorder.is_none());
        assert!(gui.recording_join.is_none());
        assert!(gui.recording_path.is_none());
        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(
            gui.toasts.borrow().last_kind(),
            Some(ToastKind::Error),
            "not the Info \"Recording stopped\""
        );
    }

    #[test]
    fn the_failure_detail_names_the_file_when_it_is_known() {
        assert_eq!(
            recording_failure_detail(Some(std::path::Path::new("/tmp/a.frec"))),
            "Could not write /tmp/a.frec; the file is incomplete."
        );
    }

    #[test]
    fn the_failure_detail_without_a_path_is_the_short_text() {
        assert_eq!(recording_failure_detail(None), "The file is incomplete.");
    }

    /// A GUI holding a recording whose writer took the header and then failed its
    /// first block write, with the writer still running. The handle is in the swap
    /// and its join handle and a path are on the GUI.
    fn gui_with_block_failed_recording() -> super::super::FreminalGui {
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let (handle, join) = start_recording_failing_after_header(metadata(), 16).unwrap();
        handle.emit(EventPayload::WindowClose { window_id: 0 });
        let (tx, rx) = std::sync::mpsc::channel();
        handle.wake_on_failure(Box::new(move || {
            let _ = tx.send(());
        }));
        gui.recording_swap.store(Some(Arc::new(handle)));
        gui.recording_join = Some(join);
        gui.recording_path = Some(std::path::PathBuf::from("/tmp/block-failed.frec"));
        // The flush closes the open block, which the sink refuses.
        flush_active_recordings(LIMIT);
        rx.recv_timeout(LIMIT)
            .expect("the writer reports its block failure");
        gui
    }

    #[test]
    fn a_block_failure_with_the_writer_still_running_does_not_hang_the_poll() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_block_failed_recording();

        gui.poll_recording_health(WindowId::for_test(1));

        assert!(!gui.is_recording());
        assert!(gui.recording_join.is_none());
        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(gui.toasts.borrow().last_kind(), Some(ToastKind::Error));
    }

    #[test]
    fn stopping_a_recording_whose_block_write_failed_raises_the_failure_toast() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_block_failed_recording();

        gui.toggle_recording();

        assert!(!gui.is_recording());
        assert!(gui.recording_join.is_none());
        assert!(gui.recording_path.is_none());
        assert_eq!(gui.toasts.borrow().len(), 1);
        assert_eq!(gui.toasts.borrow().last_kind(), Some(ToastKind::Error));
    }

    #[test]
    fn a_second_poll_after_a_failure_pushes_nothing() {
        let _lock = recording_test_lock();
        let mut gui = gui_with_failed_recording(&Config::default());
        gui.poll_recording_health(WindowId::for_test(1));
        gui.poll_recording_health(WindowId::for_test(1));

        assert_eq!(gui.toasts.borrow().len(), 1);
    }

    #[test]
    fn disabled_recording_routing_still_turns_the_toggle_off_without_a_toast() {
        let mut config = Config::default();
        let _lock = recording_test_lock();
        config.notifications.routing_recording = FreminalToastRouting::Disabled;
        let mut gui = gui_with_failed_recording(&config);

        gui.poll_recording_health(WindowId::for_test(1));

        assert!(!gui.is_recording());
        assert!(gui.recording_path.is_none());
        assert_eq!(gui.toasts.borrow().len(), 0);
    }

    fn start_healthy(gui: &mut super::super::FreminalGui, dir: &std::path::Path) {
        let path = dir.join("healthy.frec");
        let (handle, join) = start_recording(&path, metadata(), 64).unwrap();
        gui.recording_swap.store(Some(Arc::new(handle)));
        gui.recording_join = Some(join);
        gui.recording_path = Some(path);
    }

    fn finish_healthy(gui: &mut super::super::FreminalGui) {
        gui.recording_swap.store(None);
        if let Some(mut join) = gui.recording_join.take() {
            join.join();
        }
    }

    #[test]
    fn a_healthy_recording_is_left_running() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        start_healthy(&mut gui, dir.path());

        gui.poll_recording_health(WindowId::for_test(1));

        assert!(gui.is_recording());
        assert!(gui.recording_path.is_some());
        assert!(gui.recording_join.is_some());
        assert_eq!(gui.toasts.borrow().len(), 0);
        finish_healthy(&mut gui);
    }

    #[test]
    fn a_failure_does_not_clear_a_newer_recording() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let (mut gui, _) = gui_with_windows(&Config::default(), &[1]);
        let (failed, mut failed_join) = start_failing_recording(metadata(), 16).unwrap();
        let failed = Arc::new(failed);
        start_healthy(&mut gui, dir.path());
        gui.layout_recorder = Some(LayoutRecorder::default());

        gui.handle_recording_failure(Arc::clone(&failed));

        assert!(gui.is_recording(), "the newer recording stays");
        assert!(gui.layout_recorder.is_some());
        assert!(gui.recording_path.is_some());
        assert!(gui.recording_join.is_some());
        assert_eq!(gui.toasts.borrow().len(), 0);
        finish_healthy(&mut gui);
        drop(failed);
        failed_join.join();
    }
}

/// Recording a running app's layout: what reaches the file as tabs and panes
/// change, and when recording is turned on and off.
#[cfg(test)]
mod layout_pass_tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use clap::Parser as _;
    use freminal_common::args::Args;
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_notify::PlainSink;
    use freminal_terminal_emulator::recording::{
        EventPayload, PaneNodeSnapshot, RecordingSplitDirection, WindowSnapshot, parse_recording,
        start_recording,
    };
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{App as _, WindowId};

    use crate::gui::app_impl::close_dead_panes_and_record_visibility;
    use crate::gui::pane_exit::{ChildInput, PaneDeath};
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::tabs::{Tab, TabId, TabManager};
    use crate::gui::test_support::{RecordingSink, pane_with_input_rx};
    use crate::gui::window::PerWindowState;
    use crate::gui::{FreminalGui, TabBarAction};
    use crate::recording_exit::recording_test_lock;

    const AREA: [f32; 4] = [0.0, 0.0, 1000.0, 800.0];

    fn window() -> WindowId {
        WindowId::for_test(1)
    }

    use fixture::{Fixture, with_fixture, with_three_panes};

    /// The fixture, apart from the tests so that they cannot build one
    /// without the recording lock: the constructors are private, and the
    /// functions that call them hold the lock around the whole test.
    mod fixture {
        use freminal_common::config::Config;

        use super::{A, B, C, pane_id, split};
        use crate::gui::FreminalGui;
        use crate::gui::panes::SplitDirection;
        use crate::gui::test_support::gui_with_windows;
        use crate::recording_exit::recording_test_lock;

        /// An app whose recordings go to a temporary directory.
        pub(super) struct Fixture {
            pub(super) gui: FreminalGui,
            pub(super) dir: freminal_common::test_temp::TempDir,
            /// Keeps the struct from being written out field by field.
            _sealed: (),
        }

        impl Fixture {
            fn new(windows: &[u64]) -> Self {
                let dir = freminal_common::test_temp::tempdir().unwrap();
                let (mut gui, _) = gui_with_windows(&Config::default(), windows);
                gui.recording_dir_override = Some(dir.path().to_path_buf());
                Self {
                    gui,
                    dir,
                    _sealed: (),
                }
            }

            /// Window 1 with two tabs. The first, which is shown, holds A
            /// beside B over C, with B focused; the second holds one pane.
            fn three_panes() -> Self {
                let mut fixture = Self::new(&[2]);
                let win = fixture.win();
                win.tabs.switch_to(0).unwrap();
                split(win, A, SplitDirection::Horizontal, B);
                split(win, B, SplitDirection::Vertical, C);
                win.tabs.active_tab_mut().active_pane = pane_id(B);
                fixture
            }
        }

        /// Run `test` on an app with `windows`, holding the recording lock.
        pub(super) fn with_fixture<R>(windows: &[u64], test: impl FnOnce(&mut Fixture) -> R) -> R {
            let _lock = recording_test_lock();
            test(&mut Fixture::new(windows))
        }

        /// [`with_fixture`] on the two tabs of [`Fixture::three_panes`].
        pub(super) fn with_three_panes<R>(test: impl FnOnce(&mut Fixture) -> R) -> R {
            let _lock = recording_test_lock();
            test(&mut Fixture::three_panes())
        }
    }

    impl Fixture {
        /// Toggle the way a frame does: ask, then end the pass.
        fn toggle(&mut self) {
            self.gui.request_recording_toggle();
            self.gui.finish_recording_pass(&RecordingSink::default());
        }

        /// Turn recording on and return the file's path.
        fn start(&mut self) -> PathBuf {
            self.toggle();
            let path = self.gui.recording_path.clone().unwrap();
            assert!(path.starts_with(self.dir.path()));
            path
        }

        /// Stop and read the file, with nothing in it that the code under test
        /// did not write: no pass is ended, and with no recorder left the stop
        /// cannot write a last layout that a pass should have written.
        fn stop(&mut self, path: &Path) -> Vec<EventPayload> {
            self.gui.layout_recorder = None;
            self.gui.toggle_recording();
            events(path)
        }

        /// What a frame does with window 1: take it out of the map, run
        /// `act`, put it back, end the pass.
        fn frame(&mut self, act: impl FnOnce(&mut FreminalGui, &mut PerWindowState)) {
            let mut win = self.gui.windows.remove(&window()).unwrap();
            act(&mut self.gui, &mut win);
            self.gui.windows.insert(window(), win);
            self.gui.finish_recording_pass(&RecordingSink::default());
        }

        fn win(&mut self) -> &mut PerWindowState {
            self.gui.windows.get_mut(&window()).unwrap()
        }
    }

    fn events(path: &Path) -> Vec<EventPayload> {
        parse_recording(path)
            .unwrap()
            .events
            .into_iter()
            .map(|event| event.payload)
            .collect()
    }

    fn layouts(events: &[EventPayload]) -> Vec<&WindowSnapshot> {
        events
            .iter()
            .filter_map(|event| match event {
                EventPayload::WindowLayout { window } => Some(window),
                _ => None,
            })
            .collect()
    }

    fn closed_panes(events: &[EventPayload]) -> Vec<u32> {
        events
            .iter()
            .filter_map(|event| match event {
                EventPayload::PaneClose { pane_id } => Some(*pane_id),
                _ => None,
            })
            .collect()
    }

    // ── A reader of its own ──────────────────────────────────────────
    //
    // What a recorded window and a live one each put on a screen of `AREA`.
    // None of it uses the code that decides whether a layout has changed.

    #[derive(Debug, PartialEq)]
    struct SeenTab {
        tab: u32,
        active: u32,
        zoomed: Option<u32>,
        panes: Vec<(u32, [f32; 4])>,
    }

    #[derive(Debug, PartialEq)]
    struct Seen {
        tabs: Vec<SeenTab>,
        active_tab: u32,
    }

    fn narrow(id: u64) -> u32 {
        u32::try_from(id).unwrap()
    }

    fn replay(node: &PaneNodeSnapshot, area: [f32; 4], out: &mut Vec<(u32, [f32; 4])>) {
        let [left, top, right, bottom] = area;
        match node {
            PaneNodeSnapshot::Leaf { pane_id, .. } => out.push((*pane_id, area)),
            PaneNodeSnapshot::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let (one, two) = match direction {
                    RecordingSplitDirection::Horizontal => {
                        let x = (right - left).mul_add(*ratio, left).round();
                        ([left, top, x, bottom], [x, top, right, bottom])
                    }
                    RecordingSplitDirection::Vertical => {
                        let y = (bottom - top).mul_add(*ratio, top).round();
                        ([left, top, right, y], [left, y, right, bottom])
                    }
                };
                replay(first, one, out);
                replay(second, two, out);
            }
        }
    }

    fn seen_recorded(window: &WindowSnapshot) -> Seen {
        Seen {
            tabs: window
                .tabs
                .iter()
                .map(|tab| {
                    let mut panes = Vec::new();
                    replay(&tab.pane_tree.node, AREA, &mut panes);
                    SeenTab {
                        tab: tab.tab_id,
                        active: tab.active_pane,
                        zoomed: tab.zoomed_pane,
                        panes,
                    }
                })
                .collect(),
            active_tab: window.active_tab,
        }
    }

    fn seen_live(tabs: &TabManager) -> Seen {
        let area = freminal_common::geometry::Rect::from_min_max(
            freminal_common::geometry::point(AREA[0], AREA[1]),
            freminal_common::geometry::point(AREA[2], AREA[3]),
        );
        Seen {
            tabs: tabs
                .iter()
                .map(|tab| SeenTab {
                    tab: narrow(tab.id.raw()),
                    active: narrow(tab.active_pane.raw()),
                    zoomed: tab.zoomed_pane.map(|id| narrow(id.raw())),
                    panes: tab
                        .pane_tree
                        .layout(area)
                        .unwrap()
                        .into_iter()
                        .map(|(id, r)| (narrow(id.raw()), [r.min.x, r.min.y, r.max.x, r.max.y]))
                        .collect(),
                })
                .collect(),
            active_tab: narrow(tabs.active_tab().id.raw()),
        }
    }

    // ── Setting up and acting ────────────────────────────────────────

    fn pane_id(n: u64) -> PaneId {
        PaneIdGenerator::new(n).next_id()
    }

    /// Panes A, B and C of the first tab of [`Fixture::three_panes`].
    const A: u64 = 0;
    const B: u64 = 100;
    const C: u64 = 101;

    /// What `spawn_split_pane` does to the tree, without the shell it starts.
    fn split(win: &mut PerWindowState, target: u64, direction: SplitDirection, new: u64) {
        let pane = pane_with_input_rx(pane_id(new), TerminalSnapshot::empty()).0;
        let tab = win.tabs.active_tab_mut();
        tab.pane_tree
            .split_with_id(pane_id(target), direction, pane)
            .unwrap();
        tab.active_pane = pane_id(new);
    }

    fn apply(gui: &mut FreminalGui, win: &mut PerWindowState, action: KeyAction) {
        gui.apply_deferred_action(action, win, window());
    }

    /// Run the parts of a frame that carry out a close or a directional focus
    /// an action left pending.
    fn run_pending(gui: &FreminalGui, win: &mut PerWindowState) {
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            if win.take_pending_close_pane() == crate::gui::actions::PendingClosePane::Pending {
                gui.guarded_close_pane(ui, win);
            }
            if let Some(direction) = win.take_pending_focus_direction() {
                let area =
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 800.0));
                FreminalGui::focus_pane_in_direction(direction, area, win);
            }
        })
        .drop_without_applying_deltas();
    }

    fn close_by_key(gui: &mut FreminalGui, win: &mut PerWindowState) {
        apply(gui, win, KeyAction::ClosePane);
        run_pending(gui, win);
    }

    fn close_by_menu(gui: &mut FreminalGui, win: &mut PerWindowState) {
        let mut deferred = Vec::new();
        FreminalGui::dispatch_menu_action(win, KeyAction::ClosePane, &mut deferred);
        for action in deferred {
            apply(gui, win, action);
        }
        run_pending(gui, win);
    }

    fn exit_child(gui: &mut FreminalGui, win: &mut PerWindowState) {
        let (dead_tx, dead_rx) = crossbeam_channel::bounded(1);
        dead_tx.send(PaneDeath::Closed(ChildInput::Never)).unwrap();
        win.tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(pane_id(B))
            .unwrap()
            .pty_dead_rx = dead_rx;
        let _ = close_dead_panes_and_record_visibility(win, &mut gui.restored_session);
    }

    /// Run `act` as a frame of a recorded window, then a split as another, and
    /// require the file to hold what the window showed at the start and after
    /// each frame, in that order and nothing else.
    fn assert_recorded(
        name: &str,
        prepare: impl FnOnce(&mut PerWindowState),
        act: impl FnOnce(&mut FreminalGui, &mut PerWindowState),
    ) {
        with_three_panes(|fixture| {
            prepare(fixture.win());
            let path = fixture.start();
            let before = seen_live(&fixture.win().tabs);

            fixture.frame(act);

            let after = seen_live(&fixture.win().tabs);
            assert_ne!(before, after, "{name}: the action changed nothing");
            fixture.frame(|_, win| {
                let target = win.tabs.active_tab().active_pane;
                let pane = pane_with_input_rx(pane_id(900), TerminalSnapshot::empty()).0;
                win.tabs
                    .active_tab_mut()
                    .pane_tree
                    .split_with_id(target, SplitDirection::Horizontal, pane)
                    .unwrap();
            });
            let later = seen_live(&fixture.win().tabs);

            let events = fixture.stop(&path);
            let recorded: Vec<Seen> = layouts(&events).into_iter().map(seen_recorded).collect();
            assert_eq!(recorded, vec![before, after, later], "{name}");
        });
    }

    fn act_on(action: KeyAction) -> impl FnOnce(&mut FreminalGui, &mut PerWindowState) {
        move |gui, win| {
            apply(gui, win, action);
            run_pending(gui, win);
        }
    }

    fn focus(pane: u64) -> impl FnOnce(&mut PerWindowState) {
        move |win| win.tabs.active_tab_mut().active_pane = pane_id(pane)
    }

    fn untouched(_: &mut PerWindowState) {}

    #[test]
    fn splits_and_closes_are_recorded() {
        for (name, direction) in [
            ("split side by side", SplitDirection::Horizontal),
            ("split one above the other", SplitDirection::Vertical),
        ] {
            assert_recorded(name, untouched, |_, win| split(win, B, direction, 500));
        }
        assert_recorded("close by key", untouched, close_by_key);
        assert_recorded("close by menu", untouched, close_by_menu);
        assert_recorded("child exit", untouched, exit_child);
    }

    #[test]
    fn focus_zoom_and_divider_changes_are_recorded() {
        assert_recorded("focus by key", untouched, act_on(KeyAction::FocusPaneLeft));
        assert_recorded("focus by click", untouched, |_, win| {
            win.focus_pane_in_active_tab(pane_id(C));
        });
        assert_recorded("zoom", untouched, act_on(KeyAction::ZoomPane));
        assert_recorded(
            "unzoom",
            |win| win.tabs.active_tab_mut().zoomed_pane = Some(pane_id(B)),
            act_on(KeyAction::ZoomPane),
        );
        assert_recorded(
            "resize by key",
            untouched,
            act_on(KeyAction::ResizePaneRight),
        );
        assert_recorded("divider drag", untouched, |_, win| {
            let area = freminal_common::geometry::Rect::from_min_max(
                freminal_common::geometry::point(0.0, 0.0),
                freminal_common::geometry::point(1000.0, 800.0),
            );
            let tree = &mut win.tabs.active_tab_mut().pane_tree;
            let border = tree.split_borders(area, pane_id(B)).unwrap().remove(0);
            let members = tree.split_members(border.split).unwrap();
            members.resize(tree, border.direction, 0.1).unwrap();
        });
    }

    #[test]
    fn pane_moves_are_recorded() {
        assert_recorded("move left", untouched, act_on(KeyAction::MovePaneLeft));
        assert_recorded("move right", focus(A), act_on(KeyAction::MovePaneRight));
        assert_recorded("move up", focus(C), act_on(KeyAction::MovePaneUp));
        assert_recorded("move down", untouched, act_on(KeyAction::MovePaneDown));
        assert_recorded("stack", focus(A), act_on(KeyAction::StackPaneWithNeighbor));
    }

    #[test]
    fn tab_changes_are_recorded() {
        // A new tab is what `spawn_new_tab` adds, without the shell it starts.
        assert_recorded("new tab", untouched, |_, win| {
            let pane = pane_with_input_rx(pane_id(500), TerminalSnapshot::empty()).0;
            win.tabs.add_tab(Tab::new(TabId::offset(7), pane));
        });
        assert_recorded("close tab", untouched, act_on(KeyAction::CloseTab));
        assert_recorded("switch tab", untouched, act_on(KeyAction::NextTab));
        assert_recorded(
            "move tab by key",
            untouched,
            act_on(KeyAction::MoveTabRight),
        );
        assert_recorded("drag a tab", untouched, |gui, win| {
            gui.dispatch_tab_bar_action(TabBarAction::Reorder { from: 1, to: 0 }, win);
        });
    }

    #[test]
    fn a_pane_close_is_written_exactly_once_however_the_pane_is_closed() {
        type Close = fn(&mut FreminalGui, &mut PerWindowState);
        let ways: [(&str, Close); 3] = [
            ("key", close_by_key),
            ("menu", close_by_menu),
            ("child exit", exit_child),
        ];
        for (name, close) in ways {
            with_three_panes(|fixture| {
                let path = fixture.start();
                fixture.frame(close);
                fixture.gui.finish_recording_pass(&RecordingSink::default());

                let events = fixture.stop(&path);

                assert_eq!(closed_panes(&events), vec![narrow(B)], "{name}");
            });
        }
    }

    #[test]
    fn closing_a_window_writes_no_pane_close_and_forgets_its_layout() {
        with_fixture(&[1, 1], |fixture| {
            let path = fixture.start();
            let rec_id = fixture.gui.recording_window_ids[&window()];
            assert!(fixture.gui.layout_recorder.as_ref().unwrap().holds(rec_id));

            assert!(fixture.gui.on_close_requested(window()));
            fixture.gui.finish_recording_pass(&RecordingSink::default());

            assert!(!fixture.gui.layout_recorder.as_ref().unwrap().holds(rec_id));
            let events = fixture.stop(&path);
            assert_eq!(closed_panes(&events), Vec::<u32>::new());
            assert_eq!(
                events.last(),
                Some(&EventPayload::WindowClose { window_id: rec_id })
            );
        });
    }

    #[test]
    fn without_a_recording_no_layout_is_looked_at() {
        with_three_panes(|fixture| {
            fixture.frame(close_by_key);
            fixture.frame(act_on(KeyAction::NextTab));
            fixture.gui.record_layouts();

            assert!(fixture.gui.layout_recorder.is_none());
            assert!(fixture.gui.recording_window_ids.is_empty());
        });
    }

    #[test]
    fn an_idle_pass_writes_nothing_and_asks_for_no_repaint() {
        with_fixture(&[1, 2], |fixture| {
            let path = fixture.start();
            let sink = RecordingSink::default();

            fixture.gui.finish_recording_pass(&sink);
            fixture.gui.finish_recording_pass(&sink);

            assert_eq!(sink.requests(), Vec::<WindowId>::new());
            assert_eq!(fixture.stop(&path).len(), 2);
        });
    }

    #[test]
    fn a_toggle_asks_every_terminal_window_to_repaint() {
        with_fixture(&[1, 1], |fixture| {
            for _ in 0..2 {
                let sink = RecordingSink::default();
                fixture.gui.request_recording_toggle();
                fixture.gui.finish_recording_pass(&sink);

                let requests = sink.requests();
                for id in [1, 2] {
                    assert!(requests.contains(&WindowId::for_test(id)), "{requests:?}");
                }
            }
            assert!(!fixture.gui.is_recording());
        });
    }

    #[test]
    fn a_new_recording_begins_with_the_layout_of_every_window() {
        with_fixture(&[1, 2], |fixture| {
            let path = fixture.start();

            let events = fixture.stop(&path);

            let mut windows: Vec<(u32, usize)> = layouts(&events)
                .iter()
                .map(|window| (window.window_id, window.tabs.len()))
                .collect();
            windows.sort_by_key(|&(_, tabs)| tabs);
            assert_eq!(events.len(), 2);
            assert_eq!(windows.iter().map(|w| w.1).collect::<Vec<_>>(), vec![1, 2]);
            assert_ne!(windows[0].0, windows[1].0);
        });
    }

    fn assert_header_has_the_window(path: &Path, live: &TabManager) {
        let header = parse_recording(path).unwrap().metadata.initial_topology;
        assert_eq!(header.windows.len(), 1);
        assert_eq!(seen_recorded(&header.windows[0]), seen_live(live));
    }

    #[test]
    fn a_recording_toggled_by_the_action_has_the_frames_window_in_its_header() {
        with_three_panes(|fixture| {
            fixture.frame(act_on(KeyAction::ToggleRecording));

            let path = fixture.gui.recording_path.clone().unwrap();
            fixture.gui.toggle_recording();
            assert_header_has_the_window(&path, &fixture.win().tabs);
        });
    }

    /// Where the menu entry labelled `wanted` was drawn.
    fn label_rect(shape: &egui::epaint::Shape, wanted: &str) -> Option<egui::Rect> {
        match shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == wanted => {
                Some(text.visual_bounding_rect())
            }
            egui::epaint::Shape::Vec(shapes) => {
                shapes.iter().find_map(|inner| label_rect(inner, wanted))
            }
            _ => None,
        }
    }

    #[test]
    fn a_recording_toggled_from_the_menu_has_the_frames_window_in_its_header() {
        with_three_panes(|fixture| {
            let ctx = egui::Context::default();

            fixture.frame(|gui, win| {
                let mut draw = |events| {
                    let input = egui::RawInput {
                        events,
                        ..Default::default()
                    };
                    let output = ctx.run_ui(input, |ui| gui.show_session_menu(ui, win));
                    let found = output
                        .shapes
                        .iter()
                        .find_map(|clipped| label_rect(&clipped.shape, "Start Recording"));
                    output.drop_without_applying_deltas();
                    found
                };
                draw(Vec::new());
                let at = draw(Vec::new()).expect("the entry is drawn").center();
                let button = |pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                draw(vec![egui::Event::PointerMoved(at), button(true)]);
                draw(vec![button(false)]);
            });

            let path = fixture
                .gui
                .recording_path
                .clone()
                .expect("the click started it");
            fixture.gui.toggle_recording();
            assert_header_has_the_window(&path, &fixture.win().tabs);
        });
    }

    #[test]
    fn stopping_writes_a_layout_changed_in_the_same_pass() {
        with_three_panes(|fixture| {
            let path = fixture.start();

            fixture.frame(|gui, win| {
                apply(gui, win, KeyAction::ToggleRecording);
                apply(gui, win, KeyAction::NextTab);
            });

            assert!(!fixture.gui.is_recording());
            assert!(fixture.gui.layout_recorder.is_none());
            let live = seen_live(&fixture.win().tabs);
            let events = events(&path);
            assert_eq!(seen_recorded(layouts(&events).last().unwrap()), live);
            assert_eq!(layouts(&events).len(), 2);
        });
    }

    #[test]
    fn starting_a_recording_leaves_earlier_files_alone() {
        with_fixture(&[1], |fixture| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            // The plain name of every second the recording could start in.
            let earlier: Vec<PathBuf> = (now..now + 120)
                .map(|second| fixture.dir.path().join(format!("freminal-{second}.frec")))
                .collect();
            for path in &earlier {
                std::fs::write(path, b"earlier").unwrap();
            }

            let path = fixture.start();
            fixture.gui.stop_recording();

            assert!(!earlier.contains(&path), "{}", path.display());
            for path in &earlier {
                assert_eq!(std::fs::read(path).unwrap(), b"earlier");
            }
        });
    }

    #[test]
    fn a_toggle_requested_twice_in_one_frame_does_nothing() {
        with_fixture(&[1], |fixture| {
            let sink = RecordingSink::default();

            fixture.gui.request_recording_toggle();
            fixture.gui.request_recording_toggle();
            fixture.gui.finish_recording_pass(&sink);

            assert!(!fixture.gui.is_recording());
            assert_eq!(sink.requests(), Vec::<WindowId>::new());
        });
    }

    #[test]
    fn a_pass_without_a_frame_records_a_layout_change() {
        for settings in [None, Some(WindowId::for_test(99))] {
            with_three_panes(|fixture| {
                fixture.gui.settings_window_id = settings;
                let path = fixture.start();
                fixture.win().tabs.switch_to(1).unwrap();
                let live = seen_live(&fixture.win().tabs);
                let host = RecordingSink::default();

                fixture.gui.withheld_frame_pass(
                    settings.unwrap_or_else(window),
                    None,
                    &host,
                    std::time::Instant::now(),
                    |_| PlainSink::nowhere(),
                );

                assert!(!host.requests().contains(&window()), "{settings:?}");
                let events = fixture.stop(&path);
                assert_eq!(layouts(&events).len(), 2, "{settings:?}");
                assert_eq!(seen_recorded(layouts(&events)[1]), live, "{settings:?}");
            });
        }
    }

    #[test]
    fn a_window_created_while_recording_is_followed_by_its_layout() {
        with_fixture(&[1, 1], |fixture| {
            let later = WindowId::for_test(2);
            let created = fixture.gui.windows.remove(&later).unwrap();
            let path = fixture.start();

            fixture.gui.insert_terminal_window(later, created);
            fixture.gui.emit_window_create_recording(later, (640, 480));

            let rec_id = fixture.gui.recording_window_ids[&later];
            let events = fixture.stop(&path);
            assert!(
                matches!(
                    events.as_slice(),
                    [
                        EventPayload::WindowLayout { .. },
                        EventPayload::WindowCreate { window_id, .. },
                        EventPayload::WindowLayout { window },
                    ] if *window_id == rec_id && window.window_id == rec_id
                ),
                "{events:?}"
            );
        });
    }

    // ── Endings after a layout the queue had no room for ────────────

    /// The writer here is a real one, stuck: it writes to a pipe that nobody
    /// reads until the test says so, and its header is larger than the pipe.
    /// It has taken nothing from its queue, which holds one event, so whether
    /// that is full never depends on timing.
    #[cfg(unix)]
    mod endings {
        use std::io::Read as _;
        use std::sync::Arc;

        use freminal_terminal_emulator::recording::{
            EventPayload, EventQueued, RecordingMetadata, TopologySnapshot, start_recording,
        };
        use freminal_windowing::{App as _, WindowId};

        use super::fixture::{Fixture, with_fixture};
        use super::{Seen, apply, events, layouts, seen_live, seen_recorded, window};
        use crate::gui::layout_recorder::LayoutRecorder;
        use crate::gui::recording::{FINAL_LAYOUT_WAIT, live_window};
        use freminal_common::keybindings::KeyAction;

        /// Larger than a pipe's buffer.
        const HEADER_PADDING: usize = 256 * 1024;

        struct HeldWriter {
            /// Dropping it lets the pipe be read.
            release: crossbeam_channel::Sender<()>,
            reader: std::thread::JoinHandle<Vec<u8>>,
        }

        /// Start recording with a stuck writer and a full queue, then change
        /// what window 1 shows and end a pass, which drops every layout.
        fn drop_every_layout(fixture: &mut Fixture) -> HeldWriter {
            let fifo = fixture.dir.path().join("held.fifo");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap();
            assert!(made.success());
            let (release, released) = crossbeam_channel::bounded::<()>(0);
            let pipe = fifo.clone();
            let reader = std::thread::spawn(move || {
                let mut pipe = std::fs::File::open(pipe).unwrap();
                // Returns, with an error, once the sender is dropped.
                let _ = released.recv();
                let mut bytes = Vec::new();
                pipe.read_to_end(&mut bytes).unwrap();
                bytes
            });
            let metadata = RecordingMetadata {
                freminal_version: "x".repeat(HEADER_PADDING),
                created_at: 0,
                term: "xterm-256color".to_string(),
                initial_topology: TopologySnapshot { windows: vec![] },
                scrollback_limit: 10_000,
            };
            let (handle, join) = start_recording(&fifo, metadata, 1).unwrap();
            assert_eq!(
                handle.try_emit(EventPayload::PaneClose { pane_id: 9999 }),
                EventQueued::Queued
            );
            fixture.gui.recording_swap.store(Some(Arc::new(handle)));
            fixture.gui.recording_join = Some(join);
            fixture.gui.layout_recorder = Some(LayoutRecorder::default());

            fixture.frame(|gui, win| apply(gui, win, KeyAction::NextTab));

            let recorder = fixture.gui.layout_recorder.as_ref().unwrap();
            assert_eq!(
                fixture.gui.recording_window_ids.len(),
                fixture.gui.windows.len()
            );
            for &id in fixture.gui.recording_window_ids.values() {
                assert!(!recorder.holds(id));
            }
            HeldWriter { release, reader }
        }

        impl HeldWriter {
            /// Let the writer go, run `ending`, finish the file and return its
            /// events.
            fn ending(
                self,
                fixture: &mut Fixture,
                ending: impl FnOnce(&mut Fixture),
            ) -> Vec<EventPayload> {
                drop(self.release);
                ending(fixture);
                fixture.gui.recording_swap.store(None);
                if let Some(mut join) = fixture.gui.recording_join.take() {
                    join.join();
                }
                let path = fixture.dir.path().join("held.frec");
                std::fs::write(&path, self.reader.join().unwrap()).unwrap();
                events(&path)
            }
        }

        /// What every window shows, under its id in the recording.
        fn live(fixture: &Fixture) -> Vec<(u32, Seen)> {
            fixture
                .gui
                .windows
                .iter()
                .map(|(wid, win)| (fixture.gui.recording_window_ids[wid], seen_live(&win.tabs)))
                .collect()
        }

        /// The last layout `events` holds for `window_id`.
        fn last_layout(events: &[EventPayload], window_id: u32) -> Seen {
            let last = layouts(events)
                .into_iter()
                .rfind(|window| window.window_id == window_id)
                .unwrap();
            seen_recorded(last)
        }

        #[test]
        fn exiting_after_a_dropped_layout_writes_the_last_one_of_every_window() {
            with_fixture(&[2, 2], |fixture| {
                let held = drop_every_layout(fixture);
                let live = live(fixture);

                let events = held.ending(fixture, |fixture| {
                    let windows: Vec<WindowId> = fixture.gui.windows.keys().copied().collect();
                    for window_id in windows {
                        let _ = fixture.gui.retire_destroyed_window(window_id);
                    }
                    fixture.gui.on_exiting();
                });

                for (window_id, live) in live {
                    assert_eq!(last_layout(&events, window_id), live);
                }
                // Destroying a window that was never asked to close records no close.
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e, EventPayload::WindowClose { .. }))
                );
            });
        }

        #[test]
        fn closing_a_window_after_a_dropped_layout_writes_it_before_the_close() {
            with_fixture(&[2, 1], |fixture| {
                let held = drop_every_layout(fixture);
                let live = seen_live(&fixture.win().tabs);
                let window_id = fixture.gui.recording_window_ids[&window()];

                let events = held.ending(fixture, |fixture| {
                    assert!(fixture.gui.on_close_requested(window()));
                });

                assert_eq!(last_layout(&events, window_id), live);
                assert_eq!(
                    events.last(),
                    Some(&EventPayload::WindowClose { window_id })
                );
            });
        }

        #[test]
        fn stopping_with_a_full_queue_writes_the_last_layout_of_every_window() {
            with_fixture(&[2, 2], |fixture| {
                let held = drop_every_layout(fixture);
                let live = live(fixture);

                let events = held.ending(fixture, |fixture| fixture.gui.stop_recording());

                assert!(!fixture.gui.is_recording());
                for (window_id, live) in live {
                    assert_eq!(last_layout(&events, window_id), live);
                }
            });
        }

        /// The stop cannot get past its last layout until the writer is let go,
        /// and the writer is let go once the panes have no recording. The limit
        /// is reached only if they still have it by then.
        #[test]
        fn stopping_takes_the_recording_from_the_panes_before_the_last_layout() {
            with_fixture(&[2, 1], |fixture| {
                let HeldWriter { release, reader } = drop_every_layout(fixture);
                let swap = Arc::clone(&fixture.gui.recording_swap);
                let panes = std::thread::spawn(move || {
                    let limit = std::time::Instant::now() + std::time::Duration::from_secs(60);
                    while swap.load().is_some() && std::time::Instant::now() < limit {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    let taken = swap.load().is_none();
                    drop(release);
                    taken
                });

                fixture.gui.stop_recording();

                assert!(panes.join().unwrap(), "the panes could still record");
                let _ = reader.join().unwrap();
            });
        }

        #[test]
        fn a_window_close_waits_for_room_even_with_its_layout_already_written() {
            with_fixture(&[2, 1], |fixture| {
                let held = drop_every_layout(fixture);
                // Give the recorder window 1's layout through another
                // recording, so that only the close is left for the stuck one.
                let path = fixture.dir.path().join("spare.frec");
                let metadata = RecordingMetadata {
                    freminal_version: "test".to_string(),
                    created_at: 0,
                    term: "xterm-256color".to_string(),
                    initial_topology: TopologySnapshot { windows: vec![] },
                    scrollback_limit: 10_000,
                };
                let (spare, mut spare_join) = start_recording(&path, metadata, 64).unwrap();
                let window_id = fixture.gui.recording_window_ids[&window()];
                let recorder = fixture.gui.layout_recorder.as_mut().unwrap();
                recorder.record_window(
                    &spare,
                    live_window(window_id, &fixture.gui.windows[&window()]),
                );
                assert!(recorder.holds(window_id));
                drop(spare);
                spare_join.join();
                fixture.gui.final_wait_left = std::time::Duration::from_millis(20);

                assert!(fixture.gui.on_close_requested(window()));

                assert_eq!(fixture.gui.final_wait_left, std::time::Duration::ZERO);
                let _ = held.ending(fixture, |_| {});
            });
        }

        #[test]
        fn a_writer_that_never_makes_room_is_waited_for_once_across_windows() {
            with_fixture(&[2, 2], |fixture| {
                let held = drop_every_layout(fixture);
                fixture.gui.final_wait_left = std::time::Duration::from_millis(20);

                let windows: Vec<WindowId> = fixture.gui.windows.keys().copied().collect();
                for window_id in windows {
                    let _ = fixture.gui.retire_destroyed_window(window_id);
                }

                assert_eq!(fixture.gui.final_wait_left, std::time::Duration::ZERO);
                fixture.gui.record_layouts();
                assert_eq!(fixture.gui.final_wait_left, FINAL_LAYOUT_WAIT);
                let _ = held.ending(fixture, |_| {});
            });
        }
    }

    #[test]
    fn an_app_started_with_a_running_recording_records_layouts() {
        let _lock = recording_test_lock();
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let path = dir.path().join("given.frec");
        let metadata = freminal_terminal_emulator::recording::RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: freminal_terminal_emulator::recording::TopologySnapshot {
                windows: vec![],
            },
            scrollback_limit: 10_000,
        };
        let (handle, mut join) = start_recording(&path, metadata, 64).unwrap();
        let swap = freminal_terminal_emulator::recording::empty_recording_swap();
        swap.store(Some(Arc::new(handle)));

        let gui = FreminalGui::with_startup_state(
            Config::default(),
            Args::parse_from(["freminal"]),
            Arc::default(),
            freminal_common::config::ConfigFiles::default(),
            Arc::new(std::sync::Mutex::new(
                crate::gui::renderer::WindowPostRenderer::new(),
            )),
            Arc::clone(&swap),
            crate::gui::StartupState::default(),
        );

        assert!(gui.layout_recorder.is_some());
        drop(gui);
        swap.store(None);
        join.join();
    }
}

/// Naming a new recording's file.
#[cfg(test)]
mod new_file_tests {
    use std::path::{Path, PathBuf};

    use freminal_terminal_emulator::recording::RecordingError;

    use super::{MAX_NAMES_PER_SECOND, start_in_new_file};

    fn write(path: &Path) -> Result<(), RecordingError> {
        std::fs::write(path, path.as_os_str().as_encoded_bytes()).map_err(RecordingError::Io)
    }

    fn start(dir: &Path) -> PathBuf {
        start_in_new_file(dir, 1234, write).unwrap().0
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn recordings_started_in_the_same_second_get_their_own_files() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let first = start(dir.path());
        let first_bytes = std::fs::read(&first).unwrap();

        let second = start(dir.path());
        let third = start(dir.path());

        assert_eq!(first, dir.path().join("freminal-1234.frec"));
        assert_eq!(second, dir.path().join("freminal-1234-1.frec"));
        assert_eq!(third, dir.path().join("freminal-1234-2.frec"));
        assert_eq!(std::fs::read(&first).unwrap(), first_bytes);
    }

    #[test]
    fn a_second_with_every_name_taken_is_an_error_that_changes_nothing() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        for _ in 0..MAX_NAMES_PER_SECOND {
            start(dir.path());
        }

        let (_, error) = start_in_new_file(dir.path(), 1234, write).unwrap_err();

        assert!(
            matches!(&error, RecordingError::Io(e) if e.kind() == std::io::ErrorKind::AlreadyExists),
            "{error}"
        );
        assert_eq!(
            u32::try_from(files(dir.path())).unwrap(),
            MAX_NAMES_PER_SECOND
        );
    }

    #[test]
    fn a_missing_directory_is_an_error_and_nothing_is_started() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let missing = dir.path().join("missing");

        let (path, error) = start_in_new_file(&missing, 1234, |_| -> Result<(), RecordingError> {
            panic!("nothing to start on")
        })
        .unwrap_err();

        assert_eq!(path, missing.join("freminal-1234.frec"));
        assert!(matches!(error, RecordingError::Io(_)), "{error}");
        assert_eq!(files(dir.path()), 0);
    }

    #[test]
    fn a_recording_that_does_not_start_leaves_no_file() {
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let earlier = start(dir.path());

        let (path, _) = start_in_new_file(dir.path(), 1234, |path| -> Result<(), _> {
            assert!(path.exists());
            Err(RecordingError::Io(std::io::Error::other("no writer")))
        })
        .unwrap_err();

        assert!(!path.exists());
        assert!(earlier.exists());
        assert_eq!(files(dir.path()), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_is_private_before_and_after_the_writer_opens_it() {
        use std::os::unix::fs::PermissionsExt as _;

        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = freminal_common::test_temp::tempdir().unwrap();
        let metadata = freminal_terminal_emulator::recording::RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-256color".to_string(),
            initial_topology: freminal_terminal_emulator::recording::TopologySnapshot {
                windows: vec![],
            },
            scrollback_limit: 10_000,
        };

        let _lock = crate::recording_exit::recording_test_lock();
        let (path, (handle, mut join)) = start_in_new_file(dir.path(), 1234, |path| {
            assert_eq!(mode(path), 0o600);
            freminal_terminal_emulator::recording::start_recording(path, metadata, 4)
        })
        .unwrap();
        drop(handle);
        join.join();

        assert_eq!(mode(&path), 0o600);
    }
}
