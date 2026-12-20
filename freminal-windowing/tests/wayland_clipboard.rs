// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Live clipboard test: a real winit event loop, run through
//! `freminal_windowing::run`, on a headless sway compositor.
//!
//! The test proves six things no unit test can:
//!
//! 1. **Idle serve.** After a copy, with the loop idle under the production
//!    control flow (no repaint deadline pending), another client's paste
//!    request is answered within [`PASTE_DEADLINE`]. winit's Wayland loop only
//!    runs `about_to_wait` for a wake that carries no winit event when a
//!    deadline is armed, so this fails if the loop's idle control flow ever
//!    stops arming one.
//! 2. **Foreign paste.** Text another client copied is delivered to
//!    `App::on_clipboard_read`.
//! 3. **PRIMARY.** Both of the above for the PRIMARY selection.
//! 4. **Serials.** Every focused copy is made after a real key press, sent
//!    by `wtype` to the focused window, so sway's selection-serial check is
//!    exercised and not bypassed.
//! 5. **Unfocused copy.** With a second client's window holding keyboard
//!    focus, a copy (as an OSC 52 write under `allow_clipboard_write = "all"`
//!    makes) cannot be made by the guest and goes through the data-control
//!    fallback; another client must read it. Focused copies and pastes are
//!    checked again afterwards. The second client is this binary, started
//!    again with `FREMINAL_WAYLAND_TEST_ROLE` set.
//! 6. **Other formats.** Content written with `image/png` (non-UTF-8 bytes), an
//!    alias of it and `text/plain` is listed by another client and read back
//!    byte for byte under both names, and `image/png` another client copied is
//!    listed and read byte for byte by the application, on both selections.
//!    Each answer reaches the application exactly once.
//!
//! # Why this file has no libtest harness
//!
//! winit refuses to create an event loop off the main thread, and libtest runs
//! each test on a worker thread. The binary therefore has its own `main`
//! (`harness = false`), which cargo and nextest both accept: with the gate
//! variable absent it prints why it skipped and exits successfully, and it
//! lists no tests.
//!
//! # How it runs
//!
//! Only `cargo xtask test-wayland` should run it. That command starts sway on a
//! private runtime directory, exports [`GATE`] (naming that directory) and
//! `WAYLAND_DISPLAY`, and always tears sway down. The test refuses to run
//! unless the environment it was given points at that private directory and
//! at no other session, and every child process it starts is given that
//! environment explicitly.
//!
//! The main thread runs the event loop. A driver thread plays the other
//! clients and the keyboard, and talks to the loop through [`Shared`]: it
//! queues an [`Action`], wakes the window with `RepaintProxy::request_repaint`,
//! and waits, bounded, for the application's `update` to carry it out.

/// Set by `cargo xtask test-wayland` to the path of the private runtime
/// directory that holds its sway socket. Absent means "skip".
#[cfg(all(unix, not(target_os = "macos")))]
const GATE: &str = "FREMINAL_WAYLAND_TEST";

#[cfg(all(unix, not(target_os = "macos")))]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    match std::env::var_os(GATE) {
        Some(value) if !value.is_empty() => {
            if std::env::var_os(live::ROLE).is_some_and(|role| role == live::FOCUS_THIEF) {
                live::run_focus_thief(&value)
            } else {
                live::run(&value)
            }
        }
        _ => {
            eprintln!(
                "skipping wayland_clipboard: {GATE} is not set; this test needs a headless \
                 sway and runs only through `nix develop .#wayland-test --command cargo xtask \
                 test-wayland`"
            );
            ExitCode::SUCCESS
        }
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn main() {
    eprintln!("skipping wayland_clipboard: it needs a Wayland compositor (Linux and BSD only)");
}

#[cfg(all(unix, not(target_os = "macos")))]
mod live {
    use std::collections::VecDeque;
    use std::ffi::OsStr;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant};

    use freminal_windowing::{
        App, ClipboardContent, ClipboardError, KeyOrigin, KeyRecord, KeyTransition, MimeSupport,
        MimeType, ReadOutcome, ReadToken, RepaintProxy, SelectionKind, WindowConfig,
        WindowFocusState, WindowHandle, WindowId, WriteToken,
    };

    /// Set on a copy of this binary that the test starts as a second client,
    /// to [`FOCUS_THIEF`], so that it opens a window that takes keyboard
    /// focus instead of running the test.
    pub const ROLE: &str = "FREMINAL_WAYLAND_TEST_ROLE";

    /// The [`ROLE`] of the focus-taking second client.
    pub const FOCUS_THIEF: &str = "focus-thief";

    /// `app_id` of the test window, so a failure message can name it.
    const APP_ID: &str = "freminal-wayland-test";

    /// How long the window may take to appear and receive keyboard focus.
    /// Generous: the first frame compiles shaders on a software rasteriser.
    const SETUP_TIMEOUT: Duration = Duration::from_secs(60);

    /// How long one step that only needs the loop to turn (a key reaching the
    /// window, an action being carried out, a read completing) may take.
    const STEP_TIMEOUT: Duration = Duration::from_secs(10);

    /// How long another client's paste may take against an idle freminal. This
    /// is the contract of the idle-serve regression test.
    const PASTE_DEADLINE: Duration = Duration::from_secs(2);

    /// How long no frame may arrive for the loop to count as idle. Longer than
    /// any compositor frame pacing or egui settle time, so a pending repaint
    /// deadline would show up as a frame inside it.
    const QUIET: Duration = Duration::from_millis(750);

    /// How long the loop may take to go quiet after an action.
    const IDLE_TIMEOUT: Duration = Duration::from_secs(15);

    /// How often a waiting driver wakes the window, so that a state change
    /// that does not itself cause a frame (keyboard focus) is noticed.
    const POKE_INTERVAL: Duration = Duration::from_millis(200);

    /// How long the loop may take to exit once told to close.
    const EXIT_GRACE: Duration = Duration::from_secs(10);

    /// Variables that could point a child at some other session. They are
    /// removed from every process the test starts.
    const FOREIGN_SESSION_VARS: [&str; 5] = [
        "DISPLAY",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "SWAYSOCK",
        "WAYLAND_SOCKET",
        "I3SOCK",
    ];

    /// The compositor session the test was given, checked to be the private one.
    struct Session {
        runtime_dir: PathBuf,
        display: String,
    }

    impl Session {
        /// Reads and verifies the environment, refusing anything that could
        /// reach a session other than the xtask's private one.
        fn from_env(gate_value: &OsStr) -> Result<Self, String> {
            let runtime_dir = PathBuf::from(gate_value);
            let xdg = std::env::var_os("XDG_RUNTIME_DIR")
                .ok_or_else(|| "XDG_RUNTIME_DIR is not set".to_owned())?;
            if Path::new(&xdg) != runtime_dir {
                return Err(format!(
                    "XDG_RUNTIME_DIR ({}) is not the private runtime directory the \
                     gate names ({}); refusing to touch another session",
                    Path::new(&xdg).display(),
                    runtime_dir.display()
                ));
            }
            for var in FOREIGN_SESSION_VARS {
                if std::env::var_os(var).is_some() {
                    return Err(format!(
                        "{var} is set; refusing to run where it could reach another session"
                    ));
                }
            }
            let display = std::env::var("WAYLAND_DISPLAY")
                .map_err(|_| "WAYLAND_DISPLAY is not set to a socket name".to_owned())?;
            if display.is_empty() || display.contains('/') {
                return Err(format!(
                    "WAYLAND_DISPLAY ({display:?}) must be a bare socket name inside the \
                     private runtime directory"
                ));
            }
            if !runtime_dir.join(&display).exists() {
                return Err(format!(
                    "{} does not exist; sway is not serving this session",
                    runtime_dir.join(&display).display()
                ));
            }
            Ok(Self {
                runtime_dir,
                display,
            })
        }

        /// A command that can reach only this session.
        fn client(&self, program: &str) -> Command {
            let mut command = Command::new(program);
            for var in FOREIGN_SESSION_VARS {
                command.env_remove(var);
            }
            command
                .env("XDG_RUNTIME_DIR", &self.runtime_dir)
                .env("WAYLAND_DISPLAY", &self.display)
                .stdin(Stdio::null());
            command
        }
    }

    /// Something the application is asked to do on the main thread.
    enum Action {
        /// Put text on a selection, as an in-app copy does.
        Copy(SelectionKind, String),
        /// Read a selection, as a paste does.
        Paste(SelectionKind),
        /// Put content in several formats on a selection.
        Write(SelectionKind, ClipboardContent),
        /// Read the formats a selection is offered in.
        ReadMimeList(SelectionKind),
        /// Read one format of a selection.
        ReadMime(SelectionKind, MimeType),
        /// Close the window, which ends the event loop.
        Close,
    }

    /// Whether the event loop is still running.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum LoopState {
        Running,
        Exited,
    }

    /// State shared between the event loop (main thread) and the driver.
    struct Inner {
        window: Option<WindowId>,
        proxy: Option<RepaintProxy>,
        focus: WindowFocusState,
        frames: u64,
        last_frame: Option<Instant>,
        key_presses: u64,
        actions: VecDeque<Action>,
        actions_done: u64,
        awaiting: Option<ReadToken>,
        completed: Option<ReadOutcome>,
        write_awaiting: Option<WriteToken>,
        write_done: Option<Result<(), ClipboardError>>,
        /// Answers that arrived for nothing the test was waiting for: a
        /// duplicate, or one under another request's token.
        unexpected_answers: u64,
        /// What the handle reported as the formats CLIPBOARD and PRIMARY can
        /// carry, as of the last frame.
        mime_support: Option<(MimeSupport, MimeSupport)>,
        loop_state: LoopState,
    }

    struct Shared {
        inner: Mutex<Inner>,
        changed: Condvar,
    }

    impl Shared {
        const fn new() -> Self {
            Self {
                inner: Mutex::new(Inner {
                    window: None,
                    proxy: None,
                    focus: WindowFocusState::Unknown,
                    frames: 0,
                    last_frame: None,
                    key_presses: 0,
                    actions: VecDeque::new(),
                    actions_done: 0,
                    awaiting: None,
                    completed: None,
                    write_awaiting: None,
                    write_done: None,
                    unexpected_answers: 0,
                    mime_support: None,
                    loop_state: LoopState::Running,
                }),
                changed: Condvar::new(),
            }
        }

        /// A poisoned lock still holds consistent data: every writer only
        /// assigns plain fields.
        fn lock(&self) -> MutexGuard<'_, Inner> {
            self.inner.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Wakes the window so the application's `update` runs.
        fn poke(inner: &Inner) {
            if let (Some(proxy), Some(window)) = (&inner.proxy, inner.window) {
                proxy.request_repaint(window);
            }
        }

        /// Blocks until `ready` returns a value, for at most `timeout`.
        /// With [`Poke::Window`] the window is woken every [`POKE_INTERVAL`].
        fn wait_for<T>(
            &self,
            what: &str,
            timeout: Duration,
            poke: Poke,
            mut ready: impl FnMut(&mut Inner) -> Option<T>,
        ) -> Result<T, String> {
            let deadline = Instant::now() + timeout;
            loop {
                let slice = deadline
                    .saturating_duration_since(Instant::now())
                    .min(POKE_INTERVAL);
                let mut found = None;
                let (guard, result) = self
                    .changed
                    .wait_timeout_while(self.lock(), slice, |inner| {
                        found = ready(inner);
                        found.is_none()
                    })
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(value) = found {
                    return Ok(value);
                }
                if result.timed_out() && poke == Poke::Window {
                    Self::poke(&guard);
                }
                drop(guard);
                if Instant::now() >= deadline {
                    return Err(format!("timed out after {timeout:?} waiting for {what}"));
                }
            }
        }

        /// Queues `action`, wakes the window and waits for `update` to carry
        /// it out.
        fn perform(&self, what: &str, action: Action) -> Result<(), String> {
            let target = {
                let mut inner = self.lock();
                inner.actions.push_back(action);
                Self::poke(&inner);
                inner.actions_done + 1
            };
            self.wait_for(what, STEP_TIMEOUT, Poke::Window, |inner| {
                (inner.actions_done >= target).then_some(())
            })
        }

        /// Blocks until no frame has been drawn for [`QUIET`].
        ///
        /// With the loop quiet there is no repaint deadline pending, so what
        /// follows runs under the production idle control flow.
        fn wait_idle(&self) -> Result<(), String> {
            let deadline = Instant::now() + IDLE_TIMEOUT;
            loop {
                let (quiet_for, frames) = {
                    let inner = self.lock();
                    (inner.last_frame.map(|at| at.elapsed()), inner.frames)
                };
                if quiet_for.is_some_and(|quiet| quiet >= QUIET) {
                    return Ok(());
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(format!(
                        "the event loop never went idle: frames kept arriving for \
                         {IDLE_TIMEOUT:?} ({frames} drawn so far), so the idle path was not tested"
                    ));
                }
                let wait = quiet_for.map_or(QUIET, |quiet| QUIET.saturating_sub(quiet));
                let _ = self.changed.wait_timeout(self.lock(), wait.min(remaining));
            }
        }
    }

    /// Whether a wait wakes the window while it waits.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Poke {
        Window,
        Passive,
    }

    /// The application under test: a window with a label and no animation,
    /// so that nothing in it asks for a repaint.
    struct TestApp {
        shared: Arc<Shared>,
    }

    impl App for TestApp {
        fn update(
            &mut self,
            window_id: WindowId,
            ctx: &egui::Context,
            _gl: &glow::Context,
            handle: &WindowHandle<'_>,
        ) {
            let mut root_ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("wayland_clipboard_root"),
                egui::UiBuilder::default(),
            );
            egui::CentralPanel::default().show(&mut root_ui, |ui| {
                ui.label("freminal wayland clipboard test");
            });

            let focus = handle
                .window_geometry(window_id)
                .map_or(WindowFocusState::Unknown, |geometry| geometry.focus);
            let mut inner = self.shared.lock();
            inner.frames += 1;
            inner.last_frame = Some(Instant::now());
            inner.focus = focus;
            inner.mime_support = Some((
                handle.clipboard_mime_support(SelectionKind::Clipboard),
                handle.clipboard_mime_support(SelectionKind::Primary),
            ));
            while let Some(action) = inner.actions.pop_front() {
                match action {
                    Action::Copy(kind, text) => handle.set_clipboard_text(kind, text),
                    Action::Paste(kind) => {
                        inner.completed = None;
                        inner.awaiting = Some(handle.request_clipboard_text(window_id, kind));
                    }
                    Action::Write(kind, content) => {
                        inner.write_done = None;
                        inner.write_awaiting =
                            Some(handle.set_clipboard_content(window_id, kind, content));
                    }
                    Action::ReadMimeList(kind) => {
                        inner.completed = None;
                        inner.awaiting = Some(handle.request_clipboard_mime_list(window_id, kind));
                    }
                    Action::ReadMime(kind, mime) => {
                        inner.completed = None;
                        inner.awaiting = Some(handle.request_clipboard_mime(window_id, kind, mime));
                    }
                    Action::Close => handle.request_close(window_id),
                }
                inner.actions_done += 1;
            }
            drop(inner);
            self.shared.changed.notify_all();
        }

        fn on_window_created(
            &mut self,
            window_id: WindowId,
            _ctx: &egui::Context,
            handle: &WindowHandle<'_>,
            _inner_size: (u32, u32),
        ) {
            let mut inner = self.shared.lock();
            inner.window = Some(window_id);
            inner.proxy = Some(handle.event_loop_proxy());
            drop(inner);
            self.shared.changed.notify_all();
        }

        fn on_close_requested(&mut self, _window_id: WindowId) -> bool {
            true
        }

        fn clear_color(&self, _window_id: WindowId) -> [f32; 4] {
            [0.1, 0.1, 0.1, 1.0]
        }

        fn on_key_record(&mut self, _window_id: WindowId, record: KeyRecord) {
            // A press winit synthesises at a focus change is not a key press
            // the compositor sent, and carries no serial.
            if record.transition == KeyTransition::Press && record.origin == KeyOrigin::Physical {
                self.shared.lock().key_presses += 1;
                self.shared.changed.notify_all();
            }
        }

        fn on_clipboard_read(
            &mut self,
            _window_id: WindowId,
            token: ReadToken,
            _kind: SelectionKind,
            outcome: ReadOutcome,
            _handle: &WindowHandle<'_>,
        ) {
            let mut inner = self.shared.lock();
            if inner.awaiting == Some(token) {
                inner.awaiting = None;
                inner.completed = Some(outcome);
            } else {
                inner.unexpected_answers += 1;
            }
            drop(inner);
            self.shared.changed.notify_all();
        }

        fn on_clipboard_write(
            &mut self,
            _window_id: WindowId,
            token: WriteToken,
            _kind: SelectionKind,
            result: Result<(), ClipboardError>,
            _handle: &WindowHandle<'_>,
        ) {
            let mut inner = self.shared.lock();
            if inner.write_awaiting == Some(token) {
                inner.write_awaiting = None;
                inner.write_done = Some(result);
            } else {
                inner.unexpected_answers += 1;
            }
            drop(inner);
            self.shared.changed.notify_all();
        }
    }

    /// A child that is killed when dropped.
    struct Guarded(Child);

    impl Drop for Guarded {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Whether a client's output is captured.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Capture {
        /// Read stdout and stderr once the client has exited.
        Output,
        /// Discard both: a client that forks into the background (`wl-copy`)
        /// keeps its pipes open for as long as it serves.
        Discard,
    }

    struct Finished {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: String,
        elapsed: Duration,
    }

    /// Runs `command` to completion, killing it if it exceeds `timeout`.
    fn run_client(
        mut command: Command,
        what: &str,
        timeout: Duration,
        capture: Capture,
    ) -> Result<Finished, String> {
        let stdio = || match capture {
            Capture::Output => Stdio::piped(),
            Capture::Discard => Stdio::null(),
        };
        command.stdout(stdio()).stderr(stdio());
        let started = Instant::now();
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start {what}: {error}"))?;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if started.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{what} did not finish within {timeout:?}"));
                }
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(format!("could not wait for {what}: {error}")),
            }
        };
        let elapsed = started.elapsed();
        let mut stdout = Vec::new();
        let mut stderr = String::new();
        if capture == Capture::Output {
            if let Some(mut pipe) = child.stdout.take() {
                let _ = pipe.read_to_end(&mut stdout);
            }
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
        }
        Ok(Finished {
            status,
            stdout,
            stderr,
            elapsed,
        })
    }

    /// Reads `kind` with `wl-paste`, as another client would.
    fn wl_paste(
        session: &Session,
        kind: SelectionKind,
        timeout: Duration,
    ) -> Result<Finished, String> {
        let mut command = session.client("wl-paste");
        command.arg("--no-newline");
        if kind == SelectionKind::Primary {
            command.arg("--primary");
        }
        let finished = run_client(command, "wl-paste", timeout, Capture::Output)?;
        if finished.status.success() {
            Ok(finished)
        } else {
            Err(format!(
                "wl-paste failed ({}): {}",
                finished.status,
                finished.stderr.trim()
            ))
        }
    }

    /// The MIME types `wl-paste` lists for `kind`, one per line.
    fn wl_paste_types(session: &Session, kind: SelectionKind) -> Result<Vec<String>, String> {
        let mut command = session.client("wl-paste");
        command.arg("--list-types");
        if kind == SelectionKind::Primary {
            command.arg("--primary");
        }
        let finished = run_client(
            command,
            "wl-paste --list-types",
            STEP_TIMEOUT,
            Capture::Output,
        )?;
        if finished.status.success() {
            Ok(String::from_utf8_lossy(&finished.stdout)
                .lines()
                .map(str::to_owned)
                .collect())
        } else {
            Err(format!(
                "wl-paste --list-types failed ({}): {}",
                finished.status,
                finished.stderr.trim()
            ))
        }
    }

    /// Copies `text` onto `kind` with `wl-copy`, as another client would.
    fn wl_copy(session: &Session, kind: SelectionKind, text: &str) -> Result<(), String> {
        let mut command = session.client("wl-copy");
        if kind == SelectionKind::Primary {
            command.arg("--primary");
        }
        command.arg("--").arg(text);
        let finished = run_client(command, "wl-copy", STEP_TIMEOUT, Capture::Discard)?;
        if finished.status.success() {
            Ok(())
        } else {
            Err(format!("wl-copy failed ({})", finished.status))
        }
    }

    /// Reads the format `mime` of `kind` with `wl-paste`, as another client
    /// would, and returns its bytes untouched.
    fn wl_paste_mime(
        session: &Session,
        kind: SelectionKind,
        mime: &str,
    ) -> Result<Vec<u8>, String> {
        let mut command = session.client("wl-paste");
        command.args(["--no-newline", "--type", mime]);
        if kind == SelectionKind::Primary {
            command.arg("--primary");
        }
        let finished = run_client(command, "wl-paste --type", STEP_TIMEOUT, Capture::Output)?;
        if finished.status.success() {
            Ok(finished.stdout)
        } else {
            Err(format!(
                "wl-paste --type {mime} failed ({}): {}",
                finished.status,
                finished.stderr.trim()
            ))
        }
    }

    /// Copies `bytes` onto `kind` as the format `mime` with `wl-copy`, as
    /// another client would. The bytes go through a file in the private
    /// runtime directory, which `wl-copy` reads as its standard input.
    fn wl_copy_mime(
        session: &Session,
        kind: SelectionKind,
        mime: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let path = session.runtime_dir.join("freminal-wl-copy-input.bin");
        std::fs::write(&path, bytes)
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
        let input = std::fs::File::open(&path)
            .map_err(|error| format!("could not open {}: {error}", path.display()))?;
        let mut command = session.client("wl-copy");
        command.stdin(Stdio::from(input));
        if kind == SelectionKind::Primary {
            command.arg("--primary");
        }
        command.args(["--type", mime]);
        let finished = run_client(command, "wl-copy --type", STEP_TIMEOUT, Capture::Discard);
        let _ = std::fs::remove_file(&path);
        let finished = finished?;
        if finished.status.success() {
            Ok(())
        } else {
            Err(format!(
                "wl-copy --type {mime} failed ({})",
                finished.status
            ))
        }
    }

    const fn label(kind: SelectionKind) -> &'static str {
        match kind {
            SelectionKind::Clipboard => "CLIPBOARD",
            SelectionKind::Primary => "PRIMARY",
        }
    }

    /// Types one key into the focused window and waits for it to arrive, so
    /// that the Wayland guest has a fresh input serial for a copy.
    fn press_key(shared: &Shared, session: &Session) -> Result<(), String> {
        let presses = shared.lock().key_presses;
        // One plain letter, which no binding of the test window uses.
        let mut command = session.client("wtype");
        command.arg("a");
        let typed = run_client(command, "wtype", STEP_TIMEOUT, Capture::Output)?;
        if !typed.status.success() {
            return Err(format!(
                "wtype failed ({}): {}",
                typed.status,
                typed.stderr.trim()
            ));
        }
        shared.wait_for(
            "the key press sent by wtype to reach the window (is it focused?)",
            STEP_TIMEOUT,
            Poke::Passive,
            |inner| (inner.key_presses > presses).then_some(()),
        )?;
        Ok(())
    }

    /// Copy from freminal after a real key press, with the loop idle, then read
    /// it from another client.
    fn copy_from_freminal(
        shared: &Shared,
        session: &Session,
        kind: SelectionKind,
        text: &str,
    ) -> Result<(), String> {
        press_key(shared, session)?;

        shared.perform(
            "the copy to be carried out",
            Action::Copy(kind, text.to_owned()),
        )?;
        shared.wait_idle()?;

        let pasted = wl_paste(session, kind, PASTE_DEADLINE).map_err(|error| {
            format!(
                "{} copy from freminal, then wl-paste from another client against the idle \
                 loop: {error}",
                label(kind)
            )
        })?;
        let got = String::from_utf8_lossy(&pasted.stdout);
        if got != text {
            return Err(format!(
                "{} copy from freminal: wl-paste returned {got:?}, expected {text:?}",
                label(kind)
            ));
        }
        // The other client's read above is the first check that the guest's
        // confirmation kept the copy: a wrongful release destroys the source,
        // and that read would have found nothing. This paste in freminal
        // additionally checks that the local copy survived. The compositor
        // handled the copy and the confirming sync before the other client's
        // paste, and freminal processes its queue in order, so the
        // confirmation was decided before either was served.
        match paste_outcome(shared, kind)? {
            ReadOutcome::Text(own) if own == text => {}
            other => {
                return Err(format!(
                    "{} copy from freminal was released after the compositor accepted it: a \
                     paste in freminal returned {other:?}, expected {text:?}",
                    label(kind)
                ));
            }
        }
        // The text is served as UTF-8, so no type that names another encoding
        // may be offered: STRING is Latin-1 and TEXT is the owner's choice.
        let offered_types = wl_paste_types(session, kind)?;
        if offered_types
            .iter()
            .any(|offered| offered == "STRING" || offered == "TEXT")
        {
            return Err(format!(
                "{} copy from freminal offers an X11 text atom whose encoding is not UTF-8: \
                 {offered_types:?}",
                label(kind)
            ));
        }
        if !offered_types
            .iter()
            .any(|offered| offered == "text/plain;charset=utf-8")
        {
            return Err(format!(
                "{} copy from freminal does not offer text/plain;charset=utf-8: {offered_types:?}",
                label(kind)
            ));
        }
        eprintln!(
            "  {} copy from freminal -> wl-paste: ok in {:?}",
            label(kind),
            pasted.elapsed
        );
        Ok(())
    }

    /// Reads the selection `kind` in freminal, as a paste does, and returns
    /// what the read completed with.
    fn paste_outcome(shared: &Shared, kind: SelectionKind) -> Result<ReadOutcome, String> {
        read_outcome(shared, Action::Paste(kind))
    }

    /// Issues the read `action` in freminal and returns what it completed with.
    fn read_outcome(shared: &Shared, action: Action) -> Result<ReadOutcome, String> {
        shared.perform("the read request to be issued", action)?;
        shared.wait_for(
            "freminal's read to complete",
            STEP_TIMEOUT,
            Poke::Passive,
            |inner| inner.completed.take(),
        )
    }

    /// Copy from another client, then paste in freminal.
    fn paste_in_freminal(
        shared: &Shared,
        session: &Session,
        kind: SelectionKind,
        text: &str,
    ) -> Result<(), String> {
        wl_copy(session, kind, text)?;
        // Another client's read finishes only after the compositor has handled
        // the copy, and the compositor sends the new selection to freminal as
        // part of handling it. So once this returns, the offer is already on
        // freminal's socket and does not race the request below.
        let seen = wl_paste(session, kind, STEP_TIMEOUT)?;
        if seen.stdout != text.as_bytes() {
            return Err(format!(
                "{}: wl-paste did not see what wl-copy copied",
                label(kind)
            ));
        }

        let started = Instant::now();
        let outcome = paste_outcome(shared, kind)?;
        match outcome {
            ReadOutcome::Text(got) if got == text => {
                eprintln!(
                    "  {} wl-copy -> freminal paste: ok in {:?}",
                    label(kind),
                    started.elapsed()
                );
                Ok(())
            }
            ReadOutcome::Text(got) => Err(format!(
                "{} paste in freminal returned {got:?}, expected {text:?}",
                label(kind)
            )),
            other => Err(format!(
                "{} paste in freminal did not return text: {other:?}",
                label(kind)
            )),
        }
    }

    /// The whole scenario, run on the driver thread.
    fn scenario(shared: &Shared, session: &Session) -> Result<(), String> {
        // A keyboard that outlives the test, so the seat has one before the
        // window exists and keeps one between the per-key `wtype` runs, each
        // of which creates and destroys a keyboard of its own. It never types:
        // it sleeps first and is killed long before.
        let mut keyboard = session.client("wtype");
        keyboard
            .args(["-s", "600000", "x"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _keyboard =
            Guarded(keyboard.spawn().map_err(|error| {
                format!("could not start the standing virtual keyboard: {error}")
            })?);
        scenario_with_keyboard(shared, session)
    }

    fn scenario_with_keyboard(shared: &Shared, session: &Session) -> Result<(), String> {
        shared.wait_for(
            "the window to be mapped and focused",
            SETUP_TIMEOUT,
            Poke::Window,
            |inner| (inner.frames > 0 && inner.focus == WindowFocusState::Focused).then_some(()),
        )?;
        eprintln!("window mapped and focused ({APP_ID})");

        focused_round_trips(shared, session, "")?;
        unfocused_copies(shared, session)?;
        // Copying and pasting with focus must still work after the fallback
        // has written the selections from outside the guest.
        focused_round_trips(shared, session, " again")?;
        mime_round_trips(shared, session)?;
        let unexpected = shared.lock().unexpected_answers;
        if unexpected != 0 {
            return Err(format!(
                "{unexpected} clipboard answers reached the application that it was not waiting                  for (a duplicate, or one under another request's token)"
            ));
        }
        Ok(())
    }

    /// A few KB that are not valid UTF-8 and hold every byte value, with a
    /// PNG signature in front.
    fn png_like_bytes() -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff];
        bytes.extend((0..4096_u16).map(|index| u8::try_from(index % 256).unwrap_or(0)));
        bytes
    }

    fn mime(name: &str) -> Result<MimeType, String> {
        MimeType::new(name).map_err(|error| format!("{name:?} is not a MIME type: {error}"))
    }

    /// Both selections: write several formats from freminal and read them from
    /// another client, then copy `image/png` from another client and read it
    /// in freminal.
    fn mime_round_trips(shared: &Shared, session: &Session) -> Result<(), String> {
        let support = shared.lock().mime_support;
        if support != Some((MimeSupport::AnyMime, MimeSupport::AnyMime)) {
            return Err(format!(
                "the Wayland guest should carry any format on both selections, the handle                  reported {support:?}"
            ));
        }
        for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
            let started = Instant::now();
            write_formats_from_freminal(shared, session, kind)?;
            read_foreign_png_in_freminal(shared, session, kind)?;
            eprintln!(
                "PASS {} other formats in {:?}",
                label(kind),
                started.elapsed()
            );
        }
        Ok(())
    }

    fn write_formats_from_freminal(
        shared: &Shared,
        session: &Session,
        kind: SelectionKind,
    ) -> Result<(), String> {
        let png = png_like_bytes();
        let content = ClipboardContent {
            entries: vec![
                (mime("image/png")?, Arc::from(png.as_slice())),
                (mime("text/plain")?, Arc::from(&b"a caption"[..])),
            ],
            aliases: vec![(mime("image/x-foo")?, mime("image/png")?)],
        };
        press_key(shared, session)?;
        shared.perform(
            "the content write to be carried out",
            Action::Write(kind, content),
        )?;
        let result = shared.wait_for(
            "the result of the content write",
            STEP_TIMEOUT,
            Poke::Passive,
            |inner| inner.write_done.take(),
        )?;
        if result != Ok(()) {
            return Err(format!(
                "{} content write from freminal was refused: {result:?}",
                label(kind)
            ));
        }
        shared.wait_idle()?;

        let offered = wl_paste_types(session, kind)?;
        for wanted in ["image/png", "image/x-foo", "text/plain"] {
            if !offered.iter().any(|name| name == wanted) {
                return Err(format!(
                    "{} content write from freminal does not offer {wanted}: {offered:?}",
                    label(kind)
                ));
            }
        }
        for name in ["image/png", "image/x-foo"] {
            let got = wl_paste_mime(session, kind, name)?;
            if got != png {
                return Err(format!(
                    "{} {name} read by another client has {} bytes that differ from the {}                      written",
                    label(kind),
                    got.len(),
                    png.len()
                ));
            }
        }
        let caption = wl_paste_mime(session, kind, "text/plain")?;
        if caption != b"a caption" {
            return Err(format!(
                "{} text/plain read by another client was {caption:?}",
                label(kind)
            ));
        }
        eprintln!(
            "  {} content write from freminal -> wl-paste: ok",
            label(kind)
        );
        Ok(())
    }

    fn read_foreign_png_in_freminal(
        shared: &Shared,
        session: &Session,
        kind: SelectionKind,
    ) -> Result<(), String> {
        let png = png_like_bytes();
        wl_copy_mime(session, kind, "image/png", &png)?;
        // As for text: another client's read ends only after the compositor
        // has sent the new selection to freminal, so the request below does
        // not race it.
        if wl_paste_mime(session, kind, "image/png")? != png {
            return Err(format!(
                "{}: wl-paste did not see the image wl-copy copied",
                label(kind)
            ));
        }

        match read_outcome(shared, Action::ReadMimeList(kind))? {
            ReadOutcome::MimeList(types)
                if types.iter().any(|name| name.as_str() == "image/png") => {}
            other => {
                return Err(format!(
                    "{} MIME list in freminal did not offer image/png: {other:?}",
                    label(kind)
                ));
            }
        }
        match read_outcome(shared, Action::ReadMime(kind, mime("image/png")?))? {
            ReadOutcome::Bytes(got) if *got == *png => {}
            ReadOutcome::Bytes(got) => {
                return Err(format!(
                    "{} image/png read in freminal has {} bytes that differ from the {} \
                     copied",
                    label(kind),
                    got.len(),
                    png.len()
                ));
            }
            other => {
                return Err(format!(
                    "{} image/png read in freminal did not return bytes: {other:?}",
                    label(kind)
                ));
            }
        }
        eprintln!("  {} wl-copy image/png -> freminal read: ok", label(kind));
        Ok(())
    }

    /// Both selections: copy from freminal and paste it elsewhere, then copy
    /// elsewhere and paste it in freminal.
    fn focused_round_trips(shared: &Shared, session: &Session, pass: &str) -> Result<(), String> {
        for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
            let started = Instant::now();
            let from = format!("héllo from freminal ✓ {}{pass}", label(kind));
            copy_from_freminal(shared, session, kind, &from)?;
            let to = format!("héllo from wl-copy ✓ {}{pass}", label(kind));
            paste_in_freminal(shared, session, kind, &to)?;
            eprintln!("PASS {}{pass} in {:?}", label(kind), started.elapsed());
        }
        Ok(())
    }

    /// Copies made while another client's window holds keyboard focus.
    ///
    /// The compositor refuses the guest's own selection without focus, so the
    /// copy must take the data-control fallback, and another client must read
    /// the new text. The window stays mapped beside the other one, so frames,
    /// and with them the copy, still run.
    fn unfocused_copies(shared: &Shared, session: &Session) -> Result<(), String> {
        let exe = std::env::current_exe()
            .map_err(|error| format!("could not find the test binary: {error}"))?;
        let mut command = session.client(&exe.to_string_lossy());
        command
            .env(ROLE, FOCUS_THIEF)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let thief =
            Guarded(command.spawn().map_err(|error| {
                format!("could not start the window that takes focus: {error}")
            })?);
        shared.wait_for(
            "another client's window to take keyboard focus",
            SETUP_TIMEOUT,
            Poke::Window,
            |inner| (inner.focus == WindowFocusState::Unfocused).then_some(()),
        )?;
        eprintln!("focus moved to another client");

        for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
            let text = format!("héllo while unfocused ✓ {}", label(kind));
            shared.perform(
                "the unfocused copy to be carried out",
                Action::Copy(kind, text.clone()),
            )?;
            // The copy is queued by `update` and written after the frame, so
            // a paste before the loop settles could read the old selection.
            shared.wait_idle()?;
            let pasted = wl_paste(session, kind, STEP_TIMEOUT).map_err(|error| {
                format!(
                    "{} copy from unfocused freminal, then wl-paste: {error}",
                    label(kind)
                )
            })?;
            let got = String::from_utf8_lossy(&pasted.stdout);
            if got != text {
                return Err(format!(
                    "{} copy from unfocused freminal: wl-paste returned {got:?}, expected \
                     {text:?}",
                    label(kind)
                ));
            }
            eprintln!("PASS {} unfocused copy -> wl-paste", label(kind));
        }

        drop(thief);
        shared.wait_for(
            "keyboard focus to return after the other window closed",
            SETUP_TIMEOUT,
            Poke::Window,
            |inner| (inner.focus == WindowFocusState::Focused).then_some(()),
        )?;
        eprintln!("focus returned");
        Ok(())
    }

    /// A second client's window that does nothing but take keyboard focus
    /// from the test window, until it is killed.
    struct FocusThief;

    impl App for FocusThief {
        fn update(
            &mut self,
            _window_id: WindowId,
            ctx: &egui::Context,
            _gl: &glow::Context,
            _handle: &WindowHandle<'_>,
        ) {
            let mut root_ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("wayland_clipboard_thief"),
                egui::UiBuilder::default(),
            );
            egui::CentralPanel::default().show(&mut root_ui, |ui| {
                ui.label("focus thief");
            });
        }

        fn on_window_created(
            &mut self,
            _window_id: WindowId,
            _ctx: &egui::Context,
            _handle: &WindowHandle<'_>,
            _inner_size: (u32, u32),
        ) {
        }

        fn on_close_requested(&mut self, _window_id: WindowId) -> bool {
            true
        }

        fn clear_color(&self, _window_id: WindowId) -> [f32; 4] {
            [0.2, 0.1, 0.1, 1.0]
        }
    }

    /// Runs the focus-taking window until the process is killed.
    pub fn run_focus_thief(gate_value: &OsStr) -> ExitCode {
        if let Err(reason) = Session::from_env(gate_value) {
            eprintln!("focus thief: {reason}");
            return ExitCode::FAILURE;
        }
        let config = WindowConfig {
            title: "freminal wayland clipboard focus thief".to_owned(),
            inner_size: Some((320, 200)),
            position: None,
            monitor: None,
            transparent: false,
            icon: None,
            app_id: Some(format!("{APP_ID}-thief")),
            option_as_alt: freminal_windowing::OptionAsAlt::None,
        };
        match freminal_windowing::run(config, FocusThief) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("focus thief: the event loop failed: {error}");
                ExitCode::FAILURE
            }
        }
    }

    /// Runs the whole test, returning the process exit code.
    pub fn run(gate_value: &OsStr) -> ExitCode {
        let session = match Session::from_env(gate_value) {
            Ok(session) => session,
            Err(reason) => {
                eprintln!("FAIL wayland_clipboard: {reason}");
                return ExitCode::FAILURE;
            }
        };
        eprintln!(
            "wayland_clipboard: runtime dir {}, display {}",
            session.runtime_dir.display(),
            session.display
        );

        let shared = Arc::new(Shared::new());
        let spawned = {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("wayland-clipboard-driver".to_owned())
                .spawn(move || {
                    let outcome = scenario(&shared, &session);
                    finish(&shared, &outcome);
                    outcome
                })
        };
        let driver_thread = match spawned {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("FAIL wayland_clipboard: could not start the driver thread: {error}");
                return ExitCode::FAILURE;
            }
        };

        let config = WindowConfig {
            title: "freminal wayland clipboard test".to_owned(),
            inner_size: Some((640, 360)),
            position: None,
            monitor: None,
            transparent: false,
            icon: None,
            app_id: Some(APP_ID.to_owned()),
            option_as_alt: freminal_windowing::OptionAsAlt::None,
        };
        let loop_result = freminal_windowing::run(
            config,
            TestApp {
                shared: Arc::clone(&shared),
            },
        );
        {
            shared.lock().loop_state = LoopState::Exited;
            shared.changed.notify_all();
        }

        let scenario_result = driver_thread
            .join()
            .unwrap_or_else(|_| Err("the driver thread panicked".to_owned()));
        match (loop_result, scenario_result) {
            (Ok(()), Ok(())) => {
                eprintln!("PASS wayland_clipboard");
                ExitCode::SUCCESS
            }
            (loop_result, scenario_result) => {
                if let Err(error) = loop_result {
                    eprintln!("FAIL wayland_clipboard: the event loop failed: {error}");
                }
                if let Err(reason) = scenario_result {
                    eprintln!("FAIL wayland_clipboard: {reason}");
                }
                ExitCode::FAILURE
            }
        }
    }

    /// Ends the run from the driver: asks the window to close and waits,
    /// bounded, for the loop to exit. A loop that does not exit is a failure
    /// that must not hang the test, so the process ends.
    fn finish(shared: &Shared, outcome: &Result<(), String>) {
        let (has_window, loop_state) = {
            let inner = shared.lock();
            (inner.window.is_some(), inner.loop_state)
        };
        if loop_state == LoopState::Exited {
            return;
        }
        if !has_window {
            // No window ever existed, so nothing can be asked to close.
            if let Err(reason) = outcome {
                eprintln!("FAIL wayland_clipboard: {reason}");
                std::process::exit(1);
            }
            return;
        }
        let closing = shared.perform("the window to close", Action::Close);
        let exited = shared.wait_for(
            "the event loop to exit",
            EXIT_GRACE,
            Poke::Window,
            |inner| (inner.loop_state == LoopState::Exited).then_some(()),
        );
        if closing.is_err() || exited.is_err() {
            eprintln!(
                "FAIL wayland_clipboard: the event loop did not exit after the window was \
                 closed (clipboard not released?)"
            );
            std::process::exit(1);
        }
    }
}
