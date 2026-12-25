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

use std::sync::Arc;

use freminal_common::config::ShellConfig;
use freminal_common::term_name::{TermName, TermPlatform};

use freminal_terminal_emulator::recording::{
    PaneNodeSnapshot, RecordingHandle, RecordingHealth, RecordingMetadata, TabSnapshot,
    TopologySnapshot, WindowSnapshot, start_recording,
};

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

impl super::FreminalGui {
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

            let size = win.last_known_size.map_or((0, 0), <(u32, u32)>::from);
            let position = win.last_known_position.map(<(i32, i32)>::from);

            let active_tab_idx = win.tabs.active_index();
            let mut tabs = Vec::with_capacity(win.tabs.tab_count());
            let mut active_tab_rec_id: u32 = 0;

            for (idx, tab) in win.tabs.iter().enumerate() {
                let tab_rec_id = u32::try_from(tab.id.raw()).unwrap_or(u32::MAX);
                if idx == active_tab_idx {
                    active_tab_rec_id = tab_rec_id;
                }

                let active_pane_rec_id = u32::try_from(tab.active_pane.raw()).unwrap_or(u32::MAX);
                let zoomed_pane_rec_id = tab
                    .zoomed_pane
                    .map(|id| u32::try_from(id.raw()).unwrap_or(u32::MAX));

                // Build the pane tree snapshot. If the tree is empty
                // (should be impossible for an active tab), fall back to
                // a single empty leaf so the recording stays well-formed.
                let pane_tree = tab
                    .pane_tree
                    .to_recording_snapshot(
                        |pid| self.read_cwd_for_pane_with_extra(pid, None),
                        |_| None,
                    )
                    .unwrap_or_else(|| {
                        tracing::warn!(
                            "build_topology_snapshot: tab {tab_rec_id} has empty pane tree"
                        );
                        freminal_terminal_emulator::recording::PaneTreeSnapshot {
                            node: PaneNodeSnapshot::Leaf {
                                pane_id: 0,
                                cols: 0,
                                rows: 0,
                                cwd: None,
                                shell: None,
                                title: String::new(),
                            },
                        }
                    });

                tabs.push(TabSnapshot {
                    tab_id: tab_rec_id,
                    window_id: rec_wid,
                    pane_tree,
                    active_pane: active_pane_rec_id,
                    zoomed_pane: zoomed_pane_rec_id,
                });
            }

            windows.push(WindowSnapshot {
                window_id: rec_wid,
                position,
                size,
                tabs,
                active_tab: active_tab_rec_id,
            });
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
    pub(super) fn toggle_recording(&mut self) {
        if self.is_recording() {
            self.stop_recording();
        } else {
            self.start_recording();
        }
    }

    fn start_recording(&mut self) {
        let Some(dir) = freminal_common::config::recording_library_dir() else {
            tracing::error!("Cannot start recording: no recording library directory available");
            self.push_error_toast(
                "Cannot start recording",
                Some("No recording library directory is available on this platform.".to_owned()),
            );
            return;
        };

        // Timestamped filename: freminal-<seconds since the Unix epoch>.frec
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let filename = format!("freminal-{now}.frec");
        let path = dir.join(&filename);

        let metadata = RecordingMetadata {
            freminal_version: env!("CARGO_PKG_VERSION").to_string(),
            created_at: now,
            term: recording_term(&self.config.shell).to_string(),
            initial_topology: self.build_topology_snapshot(),
            scrollback_limit: self.config.scrollback.limit.try_into().unwrap_or(u32::MAX),
        };

        match start_recording(&path, metadata, 4096) {
            Ok((handle, join)) => {
                tracing::info!("Started recording to {}", path.display());
                let handle = Arc::new(handle);
                handle.wake_on_failure(self.notify_wake.broadcast_waker());
                self.recording_swap.store(Some(handle));
                self.recording_join = Some(join);
                self.route_freminal_toast(
                    freminal_common::config::FreminalToastCategory::Recording,
                    crate::gui::toast::ToastKind::Info,
                    "Recording started",
                    Some(format!("Saving to {}", path.display())),
                    crate::gui::toast::ToastPlacement::WINDOW_CENTERED,
                );
                self.recording_path = Some(path);
            }
            Err(e) => {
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

    use super::{recording_failure_detail, recording_term};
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
        assert!(gui.is_recording());

        gui.poll_recording_health(WindowId::for_test(1));

        assert!(!gui.is_recording());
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
        assert!(gui.is_recording());

        gui.toggle_recording();

        assert!(!gui.is_recording());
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

        gui.handle_recording_failure(Arc::clone(&failed));

        assert!(gui.is_recording(), "the newer recording stays");
        assert!(gui.recording_path.is_some());
        assert!(gui.recording_join.is_some());
        assert_eq!(gui.toasts.borrow().len(), 0);
        finish_healthy(&mut gui);
        drop(failed);
        failed_join.join();
    }
}
