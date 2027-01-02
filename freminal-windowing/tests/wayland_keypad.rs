// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Live keypad test: real keypad key events, through a real winit event loop,
//! on a headless sway compositor.
//!
//! winit's `KeyEvent` cannot be built outside winit, so the interception of
//! keypad keys runs in no unit test. Here a second Wayland client plays a
//! keyboard with the standard evdev keymap and Num Lock on, and presses the
//! keys by their evdev codes, as a physical keyboard does. (`wtype`, which the
//! clipboard test uses, numbers its keys as it goes, so its keypad symbols do
//! not come from keypad keys.)
//!
//! It proves that:
//!
//! 1. with the terminal focused, a keypad key is raw and egui never sees it;
//! 2. with a text field focused, its text and Enter reach egui and none of it
//!    is raw;
//! 3. with no field but the application claiming the keypad, likewise;
//! 4. a key held as the field closes stays with egui to its release, repeats
//!    included, and egui ends with no key down;
//! 5. a key held as a field opens types nothing into it.
//!
//! It has no libtest harness and skips itself outside `cargo xtask
//! test-wayland`, for the reasons `wayland_clipboard.rs` gives.

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland_session;

#[cfg(all(unix, not(target_os = "macos")))]
fn main() -> std::process::ExitCode {
    use wayland_session::GATE;

    match std::env::var_os(GATE) {
        Some(value) if !value.is_empty() => live::run(&value),
        _ => {
            eprintln!(
                "skipping wayland_keypad: {GATE} is not set; this test needs a headless sway \
                 and runs only through `nix develop .#wayland-test --command cargo xtask \
                 test-wayland`"
            );
            std::process::ExitCode::SUCCESS
        }
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn main() {
    eprintln!("skipping wayland_keypad: it needs a Wayland compositor (Linux and BSD only)");
}

#[cfg(all(unix, not(target_os = "macos")))]
mod live {
    use std::ffi::OsStr;
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::process::ExitCode;
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::thread;
    use std::time::Duration;

    use freminal_windowing::{
        App, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, KeypadKeyUse, RawKeyEvent,
        RepaintProxy, WindowConfig, WindowFocusState, WindowHandle, WindowId,
    };
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    };
    use winit::keyboard::{KeyCode, KeyLocation, PhysicalKey};

    use crate::wayland_session::Session;

    /// How long the window may take to appear and receive keyboard focus.
    /// Generous: the first frame compiles shaders on a software rasteriser.
    const SETUP_TIMEOUT: Duration = Duration::from_mins(1);

    /// How long one step that only needs the loop to turn may take, an
    /// auto-repeat (600 ms after the press in sway) included.
    const STEP_TIMEOUT: Duration = Duration::from_secs(10);

    /// How often a waiting driver wakes the window.
    const POKE_INTERVAL: Duration = Duration::from_millis(100);

    /// The keymap of an ordinary PC keyboard, resolved by the compositor.
    const KEYMAP: &str = r#"xkb_keymap {
        xkb_keycodes { include "evdev+aliases(qwerty)" };
        xkb_types { include "complete" };
        xkb_compat { include "complete" };
        xkb_symbols { include "pc+us+inet(evdev)" };
    };"#;

    /// Num Lock is modifier 2 in that keymap.
    const NUM_LOCK: u32 = 1 << 4;

    /// A key by its evdev code (`linux/input-event-codes.h`) and the physical
    /// key winit must report for it.
    #[derive(Clone, Copy)]
    struct TestKey {
        evdev: u32,
        code: KeyCode,
    }

    const FIVE: TestKey = TestKey {
        evdev: 76,
        code: KeyCode::Numpad5,
    };
    const PLUS: TestKey = TestKey {
        evdev: 78,
        code: KeyCode::NumpadAdd,
    };
    const DECIMAL: TestKey = TestKey {
        evdev: 83,
        code: KeyCode::NumpadDecimal,
    };
    const ENTER: TestKey = TestKey {
        evdev: 96,
        code: KeyCode::NumpadEnter,
    };

    /// What has the keyboard in the test window.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Surface {
        /// Nothing of egui's.
        Terminal,
        /// A focused text field.
        Field,
        /// Something with no field, which the application claims keys for.
        List,
    }

    /// The hook a key event arrived through.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Route {
        Raw,
        Egui,
    }

    #[derive(Debug, Clone)]
    struct Arrival {
        route: Route,
        record: KeyRecord,
    }

    struct Inner {
        window: Option<WindowId>,
        proxy: Option<RepaintProxy>,
        focus: WindowFocusState,
        /// What should have the keyboard.
        wanted: Surface,
        /// What had it in the last completed frame.
        shown: Option<Surface>,
        /// The text of the field.
        typed: String,
        arrivals: Vec<Arrival>,
        /// The presses of Enter egui reported, repeats aside.
        enters: usize,
        /// How many keys egui holds as down.
        egui_keys_down: usize,
        closing: bool,
    }

    struct Shared {
        inner: Mutex<Inner>,
        changed: Condvar,
    }

    impl Shared {
        fn lock(&self) -> MutexGuard<'_, Inner> {
            self.inner.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Blocks until `ready` holds, waking the window while it waits.
        fn wait_for(
            &self,
            what: &str,
            timeout: Duration,
            mut ready: impl FnMut(&Inner) -> bool,
        ) -> Result<(), String> {
            let started = std::time::Instant::now();
            let mut inner = self.lock();
            while !ready(&inner) {
                if started.elapsed() >= timeout {
                    return Err(format!(
                        "timed out after {timeout:?} waiting for {what}; arrivals: {:?}",
                        inner.arrivals
                    ));
                }
                if let (Some(proxy), Some(window)) = (&inner.proxy, inner.window) {
                    proxy.request_repaint(window);
                }
                inner = self
                    .changed
                    .wait_timeout(inner, POKE_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            drop(inner);
            Ok(())
        }

        /// Gives `surface` the keyboard and waits until a frame has settled
        /// with it, without touching what was recorded.
        fn show(&self, surface: Surface) -> Result<(), String> {
            self.lock().wanted = surface;
            self.wait_for("the surface to change", STEP_TIMEOUT, |inner| {
                inner.shown == Some(surface)
            })
        }

        /// Starts a case: `surface` has the keyboard and nothing is recorded.
        fn start(&self, surface: Surface) -> Result<(), String> {
            self.show(surface)?;
            let mut inner = self.lock();
            inner.typed.clear();
            inner.arrivals.clear();
            inner.enters = 0;
            drop(inner);
            Ok(())
        }

        /// Waits for an event of `key` going `transition` with `repeat`.
        fn wait_for_key(
            &self,
            key: TestKey,
            transition: KeyTransition,
            repeat: KeyRepeat,
        ) -> Result<(), String> {
            self.wait_for(
                &format!("{:?} {transition:?} {repeat:?}", key.code),
                STEP_TIMEOUT,
                |inner| {
                    inner.arrivals.iter().any(|arrival| {
                        arrival.record.physical_key == PhysicalKey::Code(key.code)
                            && arrival.record.transition == transition
                            && arrival.record.repeat == repeat
                    })
                },
            )
        }
    }

    struct TestApp {
        shared: Arc<Shared>,
    }

    impl TestApp {
        fn arrived(&self, route: Route, record: KeyRecord) {
            if record.origin == KeyOrigin::Physical {
                self.shared.lock().arrivals.push(Arrival { route, record });
                self.shared.changed.notify_all();
            }
        }
    }

    impl App for TestApp {
        fn update(
            &mut self,
            window_id: WindowId,
            ctx: &egui::Context,
            _gl: &glow::Context,
            handle: &WindowHandle<'_>,
        ) {
            let mut inner = self.shared.lock();
            let wanted = inner.wanted;
            let mut settled = wanted != Surface::Field;
            let mut root_ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("wayland_keypad_root"),
                egui::UiBuilder::default(),
            );
            egui::CentralPanel::default().show(&mut root_ui, |ui| {
                ui.label("freminal wayland keypad test");
                if wanted == Surface::Field {
                    let field = ui.add(egui::TextEdit::singleline(&mut inner.typed));
                    settled = field.has_focus();
                    if !settled {
                        field.request_focus();
                    }
                }
            });
            // A field that is gone keeps egui's focus until the end of the
            // frame after its last.
            settled &= wanted == Surface::Field || ctx.memory(|memory| memory.focused().is_none());
            let (enters, keys_down) = ctx.input(|input| {
                (
                    input
                        .events
                        .iter()
                        .filter(|event| {
                            matches!(
                                event,
                                egui::Event::Key {
                                    key: egui::Key::Enter,
                                    pressed: true,
                                    repeat: false,
                                    ..
                                }
                            )
                        })
                        .count(),
                    input.keys_down.len(),
                )
            });
            inner.enters += enters;
            inner.egui_keys_down = keys_down;
            inner.shown = settled.then_some(wanted);
            inner.focus = handle
                .window_geometry(window_id)
                .map_or(WindowFocusState::Unknown, |geometry| geometry.focus);
            if inner.closing {
                handle.request_close(window_id);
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
        }

        fn on_close_requested(&mut self, _window_id: WindowId) -> bool {
            true
        }

        fn clear_color(&self, _window_id: WindowId) -> [f32; 4] {
            [0.1, 0.1, 0.1, 1.0]
        }

        fn on_raw_key_event(&mut self, _window_id: WindowId, event: RawKeyEvent) {
            self.arrived(Route::Raw, event.record);
        }

        fn on_key_record(&mut self, _window_id: WindowId, record: KeyRecord) {
            self.arrived(Route::Egui, record);
        }

        fn keypad_key_use(&self, _window_id: WindowId, _ctx: &egui::Context) -> KeypadKeyUse {
            let wanted = self.shared.lock().wanted;
            match wanted {
                Surface::List => KeypadKeyUse::Interface,
                Surface::Terminal | Surface::Field => KeypadKeyUse::Raw,
            }
        }
    }

    /// The Wayland client that plays the keyboard. It handles no event.
    struct KeyboardClient;

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for KeyboardClient {
        fn event(
            _state: &mut Self,
            _registry: &wl_registry::WlRegistry,
            _event: wl_registry::Event,
            _data: &GlobalListContents,
            _connection: &Connection,
            _queue: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(KeyboardClient: ignore wl_seat::WlSeat);
    delegate_noop!(KeyboardClient: ignore ZwpVirtualKeyboardManagerV1);
    delegate_noop!(KeyboardClient: ignore ZwpVirtualKeyboardV1);

    struct Keyboard {
        device: ZwpVirtualKeyboardV1,
        queue: EventQueue<KeyboardClient>,
        /// Event timestamps, in milliseconds.
        time: u32,
    }

    impl Keyboard {
        /// Plugs a keyboard into the session's seat, with Num Lock on.
        fn plug_in(session: &Session) -> Result<Self, String> {
            let fail = |what: &str, error: &dyn std::fmt::Display| format!("{what}: {error}");
            // `Session::from_env` checked that the environment names the
            // private session and no other.
            let connection = Connection::connect_to_env()
                .map_err(|error| fail("could not connect the keyboard", &error))?;
            let (globals, queue) = registry_queue_init::<KeyboardClient>(&connection)
                .map_err(|error| fail("could not read the globals", &error))?;
            let handle = queue.handle();
            let seat: wl_seat::WlSeat = globals
                .bind(&handle, 1..=1, ())
                .map_err(|error| fail("could not bind the seat", &error))?;
            let manager: ZwpVirtualKeyboardManagerV1 = globals
                .bind(&handle, 1..=1, ())
                .map_err(|error| fail("could not bind the virtual keyboard manager", &error))?;
            let device = manager.create_virtual_keyboard(&seat, &handle, ());

            let path = session.runtime_dir.join("freminal-keymap.xkb");
            let mut file = std::fs::File::create_new(&path)
                .map_err(|error| fail("could not create the keymap", &error))?;
            file.write_all(KEYMAP.as_bytes())
                .and_then(|()| file.write_all(&[0]))
                .map_err(|error| fail("could not write the keymap", &error))?;
            // The compositor maps the file read-only or private, so it needs a
            // descriptor of its own, not one shared for writing.
            let file = std::fs::File::open(&path)
                .map_err(|error| fail("could not open the keymap", &error))?;
            let size = u32::try_from(KEYMAP.len() + 1)
                .map_err(|error| fail("the keymap is too large", &error))?;
            device.keymap(wl_keyboard::KeymapFormat::XkbV1.into(), file.as_fd(), size);
            device.modifiers(0, 0, NUM_LOCK, 0);
            let mut keyboard = Self {
                device,
                queue,
                time: 0,
            };
            keyboard.sync()?;
            Ok(keyboard)
        }

        fn sync(&mut self) -> Result<(), String> {
            self.queue
                .roundtrip(&mut KeyboardClient)
                .map(drop)
                .map_err(|error| format!("the compositor refused the keyboard: {error}"))
        }

        fn send(&mut self, key: TestKey, state: wl_keyboard::KeyState) -> Result<(), String> {
            self.time += 1;
            self.device.key(self.time, key.evdev, state.into());
            self.sync()
        }

        fn press(&mut self, key: TestKey) -> Result<(), String> {
            self.send(key, wl_keyboard::KeyState::Pressed)
        }

        fn release(&mut self, key: TestKey) -> Result<(), String> {
            self.send(key, wl_keyboard::KeyState::Released)
        }

        /// Presses and releases `key`, and waits for both to arrive.
        fn tap(&mut self, shared: &Shared, key: TestKey) -> Result<(), String> {
            self.press(key)?;
            self.release(key)?;
            shared.wait_for_key(key, KeyTransition::Press, KeyRepeat::First)?;
            shared.wait_for_key(key, KeyTransition::Release, KeyRepeat::First)
        }
    }

    /// Checks the case that just ran: every event came by `route` from the
    /// keypad, and the field holds `typed`.
    fn check(shared: &Shared, case: &str, route: Route, typed: &str) -> Result<(), String> {
        // One more frame, so that the last key has been through egui.
        let wanted = shared.lock().wanted;
        shared.lock().shown = None;
        shared.show(wanted)?;
        let inner = shared.lock();
        let stray = inner.arrivals.iter().find(|arrival| {
            arrival.route != route || arrival.record.location != KeyLocation::Numpad
        });
        if let Some(stray) = stray {
            return Err(format!(
                "{case}: expected {route:?} keypad keys, got {stray:?}"
            ));
        }
        if inner.typed != typed {
            return Err(format!(
                "{case}: the field holds {:?}, expected {typed:?}",
                inner.typed
            ));
        }
        if inner.egui_keys_down != 0 {
            return Err(format!(
                "{case}: egui still holds {} keys as down",
                inner.egui_keys_down
            ));
        }
        eprintln!("PASS {case} ({} key events)", inner.arrivals.len());
        drop(inner);
        Ok(())
    }

    fn expect_enters(shared: &Shared, case: &str, expected: usize) -> Result<(), String> {
        let enters = shared.lock().enters;
        if enters == expected {
            Ok(())
        } else {
            Err(format!(
                "{case}: egui saw {enters} Enters, expected {expected}"
            ))
        }
    }

    fn scenario(shared: &Shared, session: &Session) -> Result<(), String> {
        let mut keyboard = Keyboard::plug_in(session)?;
        shared.wait_for(
            "the window to be mapped and focused",
            SETUP_TIMEOUT,
            |inner| inner.focus == WindowFocusState::Focused,
        )?;

        let case = "the terminal gets the keypad raw";
        shared.start(Surface::Terminal)?;
        keyboard.tap(shared, FIVE)?;
        keyboard.tap(shared, ENTER)?;
        check(shared, case, Route::Raw, "")?;
        expect_enters(shared, case, 0)?;

        let case = "a field gets the keypad's text";
        shared.start(Surface::Field)?;
        for key in [FIVE, DECIMAL, PLUS] {
            keyboard.tap(shared, key)?;
        }
        check(shared, case, Route::Egui, "5.+")?;

        let case = "a field gets the keypad's Enter";
        shared.start(Surface::Field)?;
        keyboard.tap(shared, ENTER)?;
        check(shared, case, Route::Egui, "")?;
        expect_enters(shared, case, 1)?;

        let case = "a list with no field gets the keypad's Enter";
        shared.start(Surface::List)?;
        keyboard.tap(shared, ENTER)?;
        check(shared, case, Route::Egui, "")?;
        expect_enters(shared, case, 1)?;

        let case = "a key held as the field closes stays with egui";
        shared.start(Surface::Field)?;
        keyboard.press(FIVE)?;
        shared.wait_for_key(FIVE, KeyTransition::Press, KeyRepeat::First)?;
        shared.show(Surface::Terminal)?;
        // A slow machine may have repeated the key into the field before it
        // went. What matters is a repeat that arrives with the field gone.
        let typed = {
            let mut inner = shared.lock();
            inner.arrivals.clear();
            inner.typed.clone()
        };
        if typed.is_empty() || typed.contains(|c| c != '5') {
            return Err(format!("{case}: the field took {typed:?} before it closed"));
        }
        shared.wait_for_key(FIVE, KeyTransition::Press, KeyRepeat::Repeat)?;
        keyboard.release(FIVE)?;
        shared.wait_for_key(FIVE, KeyTransition::Release, KeyRepeat::First)?;
        check(shared, case, Route::Egui, &typed)?;

        let case = "a key held as a field opens types nothing into it";
        shared.start(Surface::Terminal)?;
        keyboard.press(FIVE)?;
        shared.wait_for_key(FIVE, KeyTransition::Press, KeyRepeat::First)?;
        shared.show(Surface::Field)?;
        shared.wait_for_key(FIVE, KeyTransition::Press, KeyRepeat::Repeat)?;
        keyboard.release(FIVE)?;
        shared.wait_for_key(FIVE, KeyTransition::Release, KeyRepeat::First)?;
        check(shared, case, Route::Raw, "")
    }

    /// Runs the whole test, returning the process exit code.
    pub fn run(gate_value: &OsStr) -> ExitCode {
        let session = match Session::from_env(gate_value) {
            Ok(session) => session,
            Err(reason) => {
                eprintln!("FAIL wayland_keypad: {reason}");
                return ExitCode::FAILURE;
            }
        };
        eprintln!("wayland_keypad: display {}", session.display);
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                window: None,
                proxy: None,
                focus: WindowFocusState::Unknown,
                wanted: Surface::Terminal,
                shown: None,
                typed: String::new(),
                arrivals: Vec::new(),
                enters: 0,
                egui_keys_down: 0,
                closing: false,
            }),
            changed: Condvar::new(),
        });
        let driver = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let outcome = scenario(&shared, &session);
                let mut inner = shared.lock();
                inner.closing = true;
                let window_exists = inner.window.is_some();
                if let (Some(proxy), Some(window)) = (&inner.proxy, inner.window) {
                    proxy.request_repaint(window);
                }
                drop(inner);
                if let Err(reason) = &outcome {
                    eprintln!("FAIL wayland_keypad: {reason}");
                    if !window_exists {
                        // Nothing can be asked to close, so the loop would
                        // never end.
                        std::process::exit(1);
                    }
                }
                outcome
            })
        };
        let config = WindowConfig {
            title: "freminal wayland keypad test".to_owned(),
            inner_size: Some((640, 360)),
            position: None,
            monitor: None,
            transparent: false,
            icon: None,
            app_id: Some("freminal-wayland-keypad-test".to_owned()),
            option_as_alt: freminal_windowing::OptionAsAlt::None,
        };
        if let Err(error) = freminal_windowing::run(config, TestApp { shared }) {
            eprintln!("FAIL wayland_keypad: the event loop failed: {error}");
            return ExitCode::FAILURE;
        }
        if matches!(driver.join(), Ok(Ok(()))) {
            eprintln!("PASS wayland_keypad");
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}
