// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pasting: which key presses are paste shortcuts, and how a paste request is
//! carried from the key (or the application) to the window that receives the
//! text.
//!
//! egui-winit's clipboard is switched off, so freminal reads the system
//! clipboard itself and hands the text to egui as an `Event::Paste`. A read can
//! take a while (another Wayland client has to send the data), so it is
//! asynchronous: [`PendingPastes::request`] starts it and remembers which
//! window asked, and [`PendingPastes::serve_completed`] injects the text when
//! the read completes.
//!
//! The decisions are pure functions and generic seams ([`PasteWindow`],
//! [`ReadSource`]) so they are tested without a live event loop, window or
//! clipboard.

use std::collections::HashMap;
use std::hash::Hash;

use freminal_clipboard::{CompletedRead, ReadOutcome, ReadToken, SelectionKind};
use tracing::debug;
use winit::event::ElementState;
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

use crate::clipboard::ReadSource;

/// The most paste reads that may be waiting at once.
///
/// A foreign Wayland read costs a thread and a pipe, and an auto-repeated Paste
/// key requests a read per repeat, so without a bound a slow or stalled
/// selection owner lets the number of reads grow without limit. A person does
/// not have more than a handful of pastes in flight; past this a request is
/// answered as a failed read instead of being issued.
pub const MAX_PENDING_PASTES: usize = 16;

/// Who a paste is for, which decides what an empty result does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteTarget {
    /// The application asked for a paste (a menu entry or a key binding). It
    /// matches the request it made to the event it gets, so it receives
    /// exactly one paste event for each request, even an empty one.
    Application,
    /// A paste shortcut pressed while the terminal has focus. An empty
    /// clipboard pastes nothing.
    Terminal,
    /// A paste shortcut pressed while an egui text field has focus. An empty
    /// clipboard pastes nothing, as egui-winit's own paste shortcut behaves.
    TextField,
}

/// What an empty paste does for a [`PasteTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmptyPaste {
    /// One empty paste event is still delivered.
    Deliver,
    /// No event is delivered.
    Skip,
}

impl PasteTarget {
    const fn on_empty(self) -> EmptyPaste {
        match self {
            Self::Application => EmptyPaste::Deliver,
            Self::Terminal | Self::TextField => EmptyPaste::Skip,
        }
    }
}

/// What kind of widget has egui keyboard focus when a key is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusedWidget {
    /// A text field, which takes a paste as text.
    TextField,
    /// The terminal, or nothing that takes a paste.
    Other,
}

/// The platform whose paste shortcuts apply.
///
/// Passed in rather than read from `cfg!` inside the decision, so every
/// platform's rules are tested on every platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutPlatform {
    /// Cmd is the command modifier.
    Mac,
    /// Ctrl is the command modifier, and Shift + Insert pastes everywhere.
    Windows,
    /// Ctrl is the command modifier.
    Other,
}

impl ShortcutPlatform {
    /// The platform this build runs on.
    pub(crate) const HOST: Self = if cfg!(target_os = "macos") {
        Self::Mac
    } else if cfg!(target_os = "windows") {
        Self::Windows
    } else {
        Self::Other
    };
}

/// What a key press means to paste handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteAction {
    /// Not a paste shortcut: egui-winit sees the event as usual.
    Ignore,
    /// A paste shortcut: take the key (egui-winit never sees it), read the
    /// clipboard and deliver the text to `PasteTarget`.
    Paste(PasteTarget),
    /// A lone Ctrl + V with the terminal focused. The key is the application's
    /// (vim's visual-block mode, readline's quoted-insert), so it is forwarded
    /// to egui-winit as an ordinary key with egui-winit's clipboard shortcuts
    /// off for that one event; nothing is pasted.
    ForwardAsKey,
}

/// Whether `logical` / `physical` identify the V key.
///
/// An ASCII character key is compared with `v` as typed (so a Dvorak layout,
/// whose physical `KeyV` produces `k`, is not V). Any other logical key (a
/// non-Latin layout, a dead key) falls back to the physical position, the same
/// base-layout rule the keyboard encoder uses.
fn is_v_key(logical: &Key, physical: PhysicalKey) -> bool {
    match logical {
        Key::Character(c) if c.as_str().is_ascii() => c.as_str().eq_ignore_ascii_case("v"),
        _ => physical == PhysicalKey::Code(KeyCode::KeyV),
    }
}

/// Whether `logical` / `physical` identify the Insert key.
///
/// A named logical key decides on its own; only a key with no name (an
/// unidentified or dead key) falls back to the physical position.
fn is_insert_key(logical: &Key, physical: PhysicalKey) -> bool {
    match logical {
        Key::Named(named) => *named == NamedKey::Insert,
        Key::Character(_) => false,
        Key::Unidentified(_) | Key::Dead(_) => physical == PhysicalKey::Code(KeyCode::Insert),
    }
}

/// Ctrl held, and none of Shift, Alt or Cmd.
const fn ctrl_only(mods: egui::Modifiers) -> bool {
    mods.ctrl && !mods.shift && !mods.alt && !mods.mac_cmd
}

/// Shift held, and none of Ctrl, Alt or Cmd.
const fn shift_only(mods: egui::Modifiers) -> bool {
    mods.shift && !mods.ctrl && !mods.alt && !mods.mac_cmd
}

/// Classify a key event as a paste shortcut. Only presses qualify.
///
/// - The keyboard's Paste key pastes whatever modifiers are held.
/// - Cmd + V pastes on macOS, with any other modifiers held (Cmd + Alt + V
///   skips the paste guard).
/// - Ctrl + V off macOS pastes into a focused text field. With the terminal
///   focused it is not taken (see [`PasteAction::ForwardAsKey`]). Ctrl + V with
///   Shift or Alt also held is never a paste shortcut here: it reaches
///   egui-winit as an ordinary key and the application's key bindings decide
///   what it means.
/// - Shift + Insert pastes into a focused text field everywhere, and into the
///   terminal on Windows, where egui-winit used to take it for the terminal.
///   Elsewhere it reaches the application as a key.
///
/// Copy and Cut shortcuts are never classified here, so egui-winit keeps
/// producing `Event::Copy` and `Event::Cut` for them.
pub fn paste_action(
    platform: ShortcutPlatform,
    focus: FocusedWidget,
    logical: &Key,
    physical: PhysicalKey,
    mods: egui::Modifiers,
    key_state: ElementState,
) -> PasteAction {
    if key_state != ElementState::Pressed {
        return PasteAction::Ignore;
    }
    let by_focus = match focus {
        FocusedWidget::TextField => PasteTarget::TextField,
        FocusedWidget::Other => PasteTarget::Terminal,
    };
    if matches!(logical, Key::Named(NamedKey::Paste)) {
        return PasteAction::Paste(by_focus);
    }
    if is_v_key(logical, physical) {
        return match platform {
            ShortcutPlatform::Mac if mods.mac_cmd => PasteAction::Paste(by_focus),
            ShortcutPlatform::Windows | ShortcutPlatform::Other if ctrl_only(mods) => match focus {
                FocusedWidget::TextField => PasteAction::Paste(PasteTarget::TextField),
                FocusedWidget::Other => PasteAction::ForwardAsKey,
            },
            ShortcutPlatform::Mac | ShortcutPlatform::Windows | ShortcutPlatform::Other => {
                PasteAction::Ignore
            }
        };
    }
    if is_insert_key(logical, physical) && shift_only(mods) {
        return match (focus, platform) {
            (FocusedWidget::TextField, _) => PasteAction::Paste(PasteTarget::TextField),
            (FocusedWidget::Other, ShortcutPlatform::Windows) => {
                PasteAction::Paste(PasteTarget::Terminal)
            }
            (FocusedWidget::Other, ShortcutPlatform::Mac | ShortcutPlatform::Other) => {
                PasteAction::Ignore
            }
        };
    }
    PasteAction::Ignore
}

/// Clipboard text as pasted: Windows line endings become `\n`.
pub fn normalize_clipboard_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The text a finished read pastes.
///
/// An empty selection, a selection kind this platform lacks and a failed read
/// all paste the empty string. The failure kind is logged at `debug`; the text
/// never is.
fn pasted_text(outcome: ReadOutcome) -> String {
    match outcome {
        ReadOutcome::Text(text) => normalize_clipboard_newlines(&text),
        ReadOutcome::Empty => String::new(),
        ReadOutcome::Unsupported => {
            debug!("paste read: the selection is not supported here");
            String::new()
        }
        ReadOutcome::Failed(error) => {
            debug!(%error, "paste read failed");
            String::new()
        }
    }
}

/// The part of a window that paste handling touches, so which window receives
/// a paste is testable without a live winit `Window`.
pub trait PasteWindow {
    /// Queue `text` as an `Event::Paste` in this window's egui input.
    fn inject_paste(&mut self, text: String);

    /// Schedule an immediate frame for the input just injected.
    fn schedule_input_repaint(&mut self);
}

/// The reads started for a paste and not yet answered, each with the window it
/// is for.
///
/// `K` is the window key (`winit::window::WindowId` in production). The map
/// holds an entry from the request until its read completes, and the
/// completion removes it whether or not the window still exists.
pub struct PendingPastes<K> {
    entries: HashMap<ReadToken, (K, PasteTarget)>,
}

impl<K> Default for PendingPastes<K> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Copy> PendingPastes<K> {
    /// Starts a clipboard read for a paste into `window`, then serves every
    /// paste whose read has completed, which includes this one when the
    /// backend answered at once. Returns how many pastes were delivered.
    ///
    /// With [`MAX_PENDING_PASTES`] reads already waiting, the clipboard is not
    /// asked: the request is answered at once as a failed read, so an
    /// [`PasteTarget::Application`] request still gets its one empty paste
    /// and the other targets get nothing.
    pub fn request<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
        window: K,
        target: PasteTarget,
    ) -> usize {
        if self.entries.len() >= MAX_PENDING_PASTES {
            debug!(
                pending = self.entries.len(),
                "too many paste reads waiting, request answered as failed"
            );
            let delivered = Self::deliver(windows, window, target, String::new());
            return delivered + self.serve_completed(source, windows);
        }
        let token = source.request_text(SelectionKind::Clipboard);
        self.entries.insert(token, (window, target));
        self.serve_completed(source, windows)
    }

    /// Injects `text` into `window` and schedules its repaint. Returns the
    /// number of pastes delivered: none for empty text where `target` skips
    /// it, and none when the window is gone.
    fn deliver<W: PasteWindow>(
        windows: &mut HashMap<K, W>,
        window: K,
        target: PasteTarget,
        text: String,
    ) -> usize {
        if text.is_empty() && target.on_empty() == EmptyPaste::Skip {
            return 0;
        }
        let Some(window) = windows.get_mut(&window) else {
            debug!("paste read finished after its window closed");
            return 0;
        };
        window.inject_paste(text);
        window.schedule_input_repaint();
        1
    }

    /// Delivers the text of every completed read this map is waiting for, each
    /// to the window it was requested for and no other, and schedules that
    /// window's repaint. Returns how many pastes were delivered.
    ///
    /// A request yields one paste event, empty or not, for
    /// [`PasteTarget::Application`], and one for the other targets unless the
    /// text is empty. A window that was closed since the request gets
    /// nothing.
    pub(crate) fn serve_completed<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
    ) -> usize {
        if self.entries.is_empty() {
            return 0;
        }
        let entries = &self.entries;
        let reads: Vec<CompletedRead> =
            source.take_reads_where(|read| entries.contains_key(&read.token));
        let mut delivered = 0;
        for read in reads {
            let Some((window, target)) = self.entries.remove(&read.token) else {
                continue;
            };
            delivered += Self::deliver(windows, window, target, pasted_text(read.outcome));
        }
        delivered
    }

    /// The number of reads still waiting.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use freminal_clipboard::ClipboardError;
    use winit::keyboard::SmolStr;

    use super::*;
    use crate::clipboard::{ReadBackend, Reads};

    // ── shortcut classification ──────────────────────────────────────────

    fn ch(c: &str) -> Key {
        Key::Character(SmolStr::new(c))
    }

    fn code(code: KeyCode) -> PhysicalKey {
        PhysicalKey::Code(code)
    }

    fn ctrl() -> egui::Modifiers {
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        }
    }

    fn cmd() -> egui::Modifiers {
        egui::Modifiers {
            mac_cmd: true,
            command: true,
            ..egui::Modifiers::NONE
        }
    }

    fn shift() -> egui::Modifiers {
        egui::Modifiers {
            shift: true,
            ..egui::Modifiers::NONE
        }
    }

    const NON_MAC: [ShortcutPlatform; 2] = [ShortcutPlatform::Windows, ShortcutPlatform::Other];
    const ALL: [ShortcutPlatform; 3] = [
        ShortcutPlatform::Mac,
        ShortcutPlatform::Windows,
        ShortcutPlatform::Other,
    ];

    fn press(
        platform: ShortcutPlatform,
        focus: FocusedWidget,
        logical: &Key,
        physical: KeyCode,
        mods: egui::Modifiers,
    ) -> PasteAction {
        paste_action(
            platform,
            focus,
            logical,
            code(physical),
            mods,
            ElementState::Pressed,
        )
    }

    fn ctrl_v(platform: ShortcutPlatform, focus: FocusedWidget) -> PasteAction {
        press(platform, focus, &ch("v"), KeyCode::KeyV, ctrl())
    }

    #[test]
    fn a_lone_ctrl_v_in_the_terminal_is_forwarded_as_a_key_off_macos() {
        for platform in NON_MAC {
            assert_eq!(
                ctrl_v(platform, FocusedWidget::Other),
                PasteAction::ForwardAsKey,
                "{platform:?}"
            );
        }
    }

    #[test]
    fn a_lone_ctrl_v_in_a_text_field_pastes_off_macos() {
        for platform in NON_MAC {
            assert_eq!(
                ctrl_v(platform, FocusedWidget::TextField),
                PasteAction::Paste(PasteTarget::TextField),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn an_upper_case_v_is_still_v() {
        assert_eq!(
            press(
                ShortcutPlatform::Other,
                FocusedWidget::TextField,
                &ch("V"),
                KeyCode::KeyV,
                ctrl()
            ),
            PasteAction::Paste(PasteTarget::TextField)
        );
    }

    #[test]
    fn ctrl_v_with_any_other_modifier_is_not_a_paste_shortcut() {
        let with_shift = egui::Modifiers {
            shift: true,
            ..ctrl()
        };
        let with_alt = egui::Modifiers {
            alt: true,
            ..ctrl()
        };
        let with_both = egui::Modifiers {
            shift: true,
            alt: true,
            ..ctrl()
        };
        for platform in NON_MAC {
            for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
                for mods in [with_shift, with_alt, with_both] {
                    assert_eq!(
                        press(platform, focus, &ch("V"), KeyCode::KeyV, mods),
                        PasteAction::Ignore,
                        "{platform:?} {focus:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn v_without_a_command_modifier_is_not_a_paste_shortcut() {
        for platform in ALL {
            assert_eq!(
                press(
                    platform,
                    FocusedWidget::TextField,
                    &ch("v"),
                    KeyCode::KeyV,
                    egui::Modifiers::NONE
                ),
                PasteAction::Ignore,
                "{platform:?}"
            );
        }
    }

    #[test]
    fn ctrl_v_on_macos_is_not_the_command_modifier() {
        for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
            assert_eq!(ctrl_v(ShortcutPlatform::Mac, focus), PasteAction::Ignore);
        }
    }

    #[test]
    fn cmd_v_pastes_on_macos_by_focus_with_any_extra_modifiers() {
        let with_alt = egui::Modifiers { alt: true, ..cmd() };
        let with_shift = egui::Modifiers {
            shift: true,
            ..cmd()
        };
        for mods in [cmd(), with_alt, with_shift] {
            assert_eq!(
                press(
                    ShortcutPlatform::Mac,
                    FocusedWidget::Other,
                    &ch("v"),
                    KeyCode::KeyV,
                    mods
                ),
                PasteAction::Paste(PasteTarget::Terminal)
            );
            assert_eq!(
                press(
                    ShortcutPlatform::Mac,
                    FocusedWidget::TextField,
                    &ch("v"),
                    KeyCode::KeyV,
                    mods
                ),
                PasteAction::Paste(PasteTarget::TextField)
            );
        }
    }

    #[test]
    fn cmd_v_is_not_a_paste_shortcut_off_macos() {
        // A Cmd that is held but is not the command modifier here.
        for platform in NON_MAC {
            assert_eq!(
                press(
                    platform,
                    FocusedWidget::TextField,
                    &ch("v"),
                    KeyCode::KeyV,
                    cmd()
                ),
                PasteAction::Ignore,
                "{platform:?}"
            );
        }
    }

    #[test]
    fn the_paste_key_pastes_whatever_is_held_on_every_platform() {
        let key = Key::Named(NamedKey::Paste);
        for platform in ALL {
            for mods in [egui::Modifiers::NONE, ctrl(), cmd(), shift()] {
                assert_eq!(
                    paste_action(
                        platform,
                        FocusedWidget::Other,
                        &key,
                        code(KeyCode::KeyP),
                        mods,
                        ElementState::Pressed
                    ),
                    PasteAction::Paste(PasteTarget::Terminal)
                );
                assert_eq!(
                    paste_action(
                        platform,
                        FocusedWidget::TextField,
                        &key,
                        code(KeyCode::KeyP),
                        mods,
                        ElementState::Pressed
                    ),
                    PasteAction::Paste(PasteTarget::TextField)
                );
            }
        }
    }

    #[test]
    fn shift_insert_pastes_into_a_text_field_on_every_platform() {
        for platform in ALL {
            assert_eq!(
                press(
                    platform,
                    FocusedWidget::TextField,
                    &Key::Named(NamedKey::Insert),
                    KeyCode::Insert,
                    shift()
                ),
                PasteAction::Paste(PasteTarget::TextField),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn shift_insert_pastes_into_the_terminal_on_windows_only() {
        let insert = Key::Named(NamedKey::Insert);
        assert_eq!(
            press(
                ShortcutPlatform::Windows,
                FocusedWidget::Other,
                &insert,
                KeyCode::Insert,
                shift()
            ),
            PasteAction::Paste(PasteTarget::Terminal)
        );
        for platform in [ShortcutPlatform::Mac, ShortcutPlatform::Other] {
            assert_eq!(
                press(
                    platform,
                    FocusedWidget::Other,
                    &insert,
                    KeyCode::Insert,
                    shift()
                ),
                PasteAction::Ignore,
                "{platform:?}: the application gets the key"
            );
        }
    }

    #[test]
    fn insert_with_other_modifiers_is_not_a_paste_shortcut() {
        let insert = Key::Named(NamedKey::Insert);
        let shift_ctrl = egui::Modifiers {
            shift: true,
            ..ctrl()
        };
        for mods in [egui::Modifiers::NONE, ctrl(), shift_ctrl] {
            for platform in ALL {
                assert_eq!(
                    press(
                        platform,
                        FocusedWidget::TextField,
                        &insert,
                        KeyCode::Insert,
                        mods
                    ),
                    PasteAction::Ignore,
                    "{platform:?}"
                );
            }
        }
    }

    #[test]
    fn copy_and_cut_shortcuts_are_left_to_egui_winit() {
        // Each of these is a clipboard shortcut egui-winit turns into
        // `Event::Copy` / `Event::Cut` while its shortcuts are on. They must
        // classify as `Ignore`, so the event is forwarded unchanged and the
        // shortcuts are never switched off for them.
        let delete = Key::Named(NamedKey::Delete);
        let insert = Key::Named(NamedKey::Insert);
        for platform in ALL {
            for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
                let mods = if platform == ShortcutPlatform::Mac {
                    cmd()
                } else {
                    ctrl()
                };
                for (logical, physical) in [
                    (ch("c"), KeyCode::KeyC),
                    (ch("x"), KeyCode::KeyX),
                    (Key::Named(NamedKey::Copy), KeyCode::KeyC),
                    (Key::Named(NamedKey::Cut), KeyCode::KeyX),
                ] {
                    assert_eq!(
                        press(platform, focus, &logical, physical, mods),
                        PasteAction::Ignore,
                        "{platform:?} {focus:?} {logical:?}"
                    );
                }
                // Windows: Ctrl + Insert copies and Shift + Delete cuts.
                assert_eq!(
                    press(platform, focus, &insert, KeyCode::Insert, ctrl()),
                    PasteAction::Ignore
                );
                assert_eq!(
                    press(platform, focus, &delete, KeyCode::Delete, shift()),
                    PasteAction::Ignore
                );
            }
        }
    }

    #[test]
    fn a_release_is_never_a_paste_shortcut() {
        for platform in ALL {
            assert_eq!(
                paste_action(
                    platform,
                    FocusedWidget::TextField,
                    &ch("v"),
                    code(KeyCode::KeyV),
                    ctrl(),
                    ElementState::Released
                ),
                PasteAction::Ignore
            );
            assert_eq!(
                paste_action(
                    platform,
                    FocusedWidget::TextField,
                    &Key::Named(NamedKey::Paste),
                    code(KeyCode::KeyV),
                    egui::Modifiers::NONE,
                    ElementState::Released
                ),
                PasteAction::Ignore
            );
        }
    }

    #[test]
    fn a_non_latin_layout_uses_the_physical_v_key() {
        // A Cyrillic layout types `м` at the V position.
        assert_eq!(
            press(
                ShortcutPlatform::Other,
                FocusedWidget::Other,
                &ch("м"),
                KeyCode::KeyV,
                ctrl()
            ),
            PasteAction::ForwardAsKey
        );
        // A non-Latin character at some other position is not V.
        assert_eq!(
            press(
                ShortcutPlatform::Other,
                FocusedWidget::Other,
                &ch("м"),
                KeyCode::KeyM,
                ctrl()
            ),
            PasteAction::Ignore
        );
    }

    #[test]
    fn a_latin_layout_that_moves_v_does_not_use_the_physical_key() {
        // Dvorak types `k` at the physical V position: Ctrl+K, not paste.
        assert_eq!(
            press(
                ShortcutPlatform::Other,
                FocusedWidget::Other,
                &ch("k"),
                KeyCode::KeyV,
                ctrl()
            ),
            PasteAction::Ignore
        );
        // ...and types `v` at another position: that is Ctrl+V.
        assert_eq!(
            press(
                ShortcutPlatform::Other,
                FocusedWidget::Other,
                &ch("v"),
                KeyCode::Period,
                ctrl()
            ),
            PasteAction::ForwardAsKey
        );
    }

    // ── text and requests ────────────────────────────────────────────────

    #[test]
    fn clipboard_text_has_unix_line_endings() {
        assert_eq!(normalize_clipboard_newlines("a\r\nb\r\n"), "a\nb\n");
        assert_eq!(normalize_clipboard_newlines("a\nb\rc"), "a\nb\rc");
        assert_eq!(normalize_clipboard_newlines(""), "");
    }

    #[test]
    fn a_read_that_found_no_text_pastes_the_empty_string() {
        assert_eq!(pasted_text(ReadOutcome::Text("x".to_owned())), "x");
        assert_eq!(pasted_text(ReadOutcome::Empty), "");
        assert_eq!(pasted_text(ReadOutcome::Unsupported), "");
        assert_eq!(
            pasted_text(ReadOutcome::Failed(ClipboardError::TimedOut)),
            ""
        );
    }

    /// A window that records what it was asked to do.
    #[derive(Default)]
    struct FakeWindow {
        pastes: Vec<String>,
        repaints: usize,
    }

    impl PasteWindow for FakeWindow {
        fn inject_paste(&mut self, text: String) {
            self.pastes.push(text);
        }

        fn schedule_input_repaint(&mut self) {
            self.repaints += 1;
        }
    }

    fn two_windows() -> HashMap<u32, FakeWindow> {
        HashMap::from([(1, FakeWindow::default()), (2, FakeWindow::default())])
    }

    /// A clipboard whose reads are answered by the test, or at once.
    #[derive(Default)]
    struct FakeBackend {
        /// Answers every request as soon as it is made (arboard's shape).
        immediate: Option<ReadOutcome>,
        requested: Vec<(SelectionKind, ReadToken)>,
        done: Vec<CompletedRead>,
        dispatches: usize,
    }

    impl ReadBackend for FakeBackend {
        fn dispatch(&mut self) {
            self.dispatches += 1;
        }

        fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
            self.requested.push((kind, token));
            if let Some(outcome) = self.immediate.clone() {
                self.done.push(CompletedRead {
                    token,
                    kind,
                    outcome,
                });
            }
        }

        fn take_completed(&mut self) -> Vec<CompletedRead> {
            std::mem::take(&mut self.done)
        }
    }

    /// A `ReadSource` over the real token and hold bookkeeping and a fake
    /// backend, with no wake: only what `request` and `serve_completed` do
    /// themselves can consume a completion.
    struct FakeSource {
        reads: Reads,
        backend: Option<FakeBackend>,
    }

    impl FakeSource {
        fn new(backend: FakeBackend) -> Self {
            Self {
                reads: Reads::new(),
                backend: Some(backend),
            }
        }

        fn backend(&mut self) -> &mut FakeBackend {
            self.backend.as_mut().expect("the test keeps its backend")
        }

        /// What the event loop does on a wake: dispatch and hold what is done.
        fn wake(&mut self) -> usize {
            self.reads.pump(self.backend.as_mut())
        }

        fn complete(&mut self, token: ReadToken, outcome: ReadOutcome) {
            self.backend().done.push(CompletedRead {
                token,
                kind: SelectionKind::Clipboard,
                outcome,
            });
        }
    }

    impl ReadSource for FakeSource {
        fn request_text(&mut self, kind: SelectionKind) -> ReadToken {
            self.reads.request(self.backend.as_mut(), kind)
        }

        fn take_reads_where(
            &mut self,
            wanted: impl FnMut(&CompletedRead) -> bool,
        ) -> Vec<CompletedRead> {
            self.reads.take_where(wanted)
        }
    }

    fn deferred_source() -> FakeSource {
        FakeSource::new(FakeBackend::default())
    }

    fn immediate_source(outcome: ReadOutcome) -> FakeSource {
        FakeSource::new(FakeBackend {
            immediate: Some(outcome),
            ..FakeBackend::default()
        })
    }

    fn text(text: &str) -> ReadOutcome {
        ReadOutcome::Text(text.to_owned())
    }

    #[test]
    fn a_request_pastes_nothing_until_its_read_completes() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request(&mut source, &mut windows, 2, PasteTarget::Terminal);

        assert_eq!(delivered, 0);
        assert!(windows.values().all(|w| w.pastes.is_empty()));
        assert_eq!(pending.len(), 1, "the request is remembered");
        assert_eq!(
            source.backend().requested,
            [(SelectionKind::Clipboard, ReadToken(0))],
            "the clipboard, not PRIMARY, is read"
        );
    }

    #[test]
    fn a_completion_reaches_the_window_and_target_that_asked() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);
        pending.request(&mut source, &mut windows, 2, PasteTarget::TextField);
        // Completed in the opposite order to the requests.
        source.complete(ReadToken(1), text("for two"));
        source.complete(ReadToken(0), text("for one"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 2);
        assert_eq!(windows[&1].pastes, ["for one"]);
        assert_eq!(windows[&2].pastes, ["for two"]);
        assert_eq!(windows[&1].repaints, 1);
        assert_eq!(windows[&2].repaints, 1);
        assert_eq!(pending.len(), 0, "answered requests are forgotten");
    }

    #[test]
    fn a_request_still_waiting_is_left_alone_by_another_completion() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);
        pending.request(&mut source, &mut windows, 2, PasteTarget::Terminal);
        source.complete(ReadToken(1), text("two"));
        source.wake();

        pending.serve_completed(&mut source, &mut windows);

        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        assert_eq!(windows[&2].pastes, ["two"]);
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn reads_that_are_not_pastes_stay_held_for_their_own_requester() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        // Another requester's token, completed.
        let other = source.request_text(SelectionKind::Clipboard);
        source.complete(other, text("not a paste"));
        source.wake();

        pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);
        pending.serve_completed(&mut source, &mut windows);

        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        let kept = source.take_reads_where(|read| read.token == other);
        assert_eq!(kept.len(), 1, "the other requester's read was not taken");
    }

    #[test]
    fn a_window_closed_before_completion_gets_nothing_and_the_entry_goes() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 2, PasteTarget::Terminal);
        windows.remove(&2);
        source.complete(ReadToken(0), text("late"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 0);
        assert!(windows.values().all(|w| w.pastes.is_empty()));
        assert!(windows.values().all(|w| w.repaints == 0));
        assert_eq!(pending.len(), 0, "the entry must not linger");
    }

    #[test]
    fn an_application_request_gets_one_empty_paste_for_every_unproductive_read() {
        for outcome in [
            ReadOutcome::Empty,
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::Unavailable),
            text(""),
        ] {
            let mut source = immediate_source(outcome.clone());
            let mut windows = two_windows();
            let mut pending = PendingPastes::default();

            pending.request(&mut source, &mut windows, 2, PasteTarget::Application);

            assert_eq!(windows[&2].pastes, [""], "{outcome:?}");
            assert_eq!(windows[&2].repaints, 1, "{outcome:?}");
            assert_eq!(windows[&1].pastes, Vec::<String>::new());
        }
    }

    #[test]
    fn a_shortcut_with_nothing_to_paste_delivers_no_event() {
        for target in [PasteTarget::Terminal, PasteTarget::TextField] {
            for outcome in [
                ReadOutcome::Empty,
                ReadOutcome::Unsupported,
                ReadOutcome::Failed(ClipboardError::TimedOut),
                text(""),
            ] {
                let mut source = immediate_source(outcome.clone());
                let mut windows = two_windows();
                let mut pending = PendingPastes::default();

                let delivered = pending.request(&mut source, &mut windows, 1, target);

                assert_eq!(delivered, 0, "{target:?} {outcome:?}");
                assert_eq!(windows[&1].pastes, Vec::<String>::new());
                assert_eq!(windows[&1].repaints, 0);
                assert_eq!(pending.len(), 0);
            }
        }
    }

    #[test]
    fn pasted_text_is_normalised() {
        let mut source = immediate_source(text("a\r\nb"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        pending.request(&mut source, &mut windows, 1, PasteTarget::TextField);

        assert_eq!(windows[&1].pastes, ["a\nb"]);
    }

    #[test]
    fn an_immediate_completion_is_delivered_without_a_wake() {
        // arboard answers inside `request_text`. Nothing here calls `wake`, so
        // the paste can only arrive if the request itself collects the answer.
        let mut source = immediate_source(text("now"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, ["now"]);
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn the_backend_is_dispatched_before_the_read_is_requested() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);

        assert_eq!(source.backend().dispatches, 1);
        assert_eq!(source.backend().requested.len(), 1);
    }

    #[test]
    fn a_request_with_no_clipboard_running_still_yields_its_one_paste() {
        let mut source = FakeSource {
            reads: Reads::new(),
            backend: None,
        };
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request(&mut source, &mut windows, 1, PasteTarget::Application);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, [""]);
    }

    #[test]
    fn serving_with_nothing_pending_takes_nothing() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending: PendingPastes<u32> = PendingPastes::default();
        let other = source.request_text(SelectionKind::Clipboard);
        source.complete(other, text("held"));
        source.wake();

        assert_eq!(pending.serve_completed(&mut source, &mut windows), 0);
        assert_eq!(source.take_reads_where(|_| true).len(), 1);
    }

    /// Fills `pending` to the cap with reads that never complete.
    fn fill_to_the_cap(
        pending: &mut PendingPastes<u32>,
        source: &mut FakeSource,
        windows: &mut HashMap<u32, FakeWindow>,
    ) {
        for _ in 0..MAX_PENDING_PASTES {
            pending.request(source, windows, 1, PasteTarget::Terminal);
        }
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn at_the_cap_the_clipboard_is_not_asked() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        for target in [
            PasteTarget::Application,
            PasteTarget::Terminal,
            PasteTarget::TextField,
        ] {
            pending.request(&mut source, &mut windows, 1, target);
        }

        assert_eq!(source.backend().requested.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn at_the_cap_an_application_request_still_gets_one_empty_paste() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        let delivered = pending.request(&mut source, &mut windows, 2, PasteTarget::Application);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&2].pastes, [""]);
        assert_eq!(windows[&2].repaints, 1);
    }

    #[test]
    fn at_the_cap_shortcut_requests_get_nothing() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        for target in [PasteTarget::Terminal, PasteTarget::TextField] {
            let delivered = pending.request(&mut source, &mut windows, 2, target);
            assert_eq!(delivered, 0, "{target:?}");
        }

        assert_eq!(windows[&2].pastes, Vec::<String>::new());
        assert_eq!(windows[&2].repaints, 0);
    }

    #[test]
    fn the_pending_count_stays_bounded_however_many_requests_arrive() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        for _ in 0..(MAX_PENDING_PASTES * 4) {
            pending.request(&mut source, &mut windows, 1, PasteTarget::Terminal);
            assert!(pending.len() <= MAX_PENDING_PASTES);
        }

        assert_eq!(pending.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn a_completed_read_frees_room_for_a_new_request() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);
        source.complete(ReadToken(0), text("first"));
        source.wake();
        pending.serve_completed(&mut source, &mut windows);
        assert_eq!(pending.len(), MAX_PENDING_PASTES - 1);

        pending.request(&mut source, &mut windows, 2, PasteTarget::TextField);

        assert_eq!(
            source.backend().requested.len(),
            MAX_PENDING_PASTES + 1,
            "the clipboard is asked again"
        );
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
        assert_eq!(windows[&1].pastes, ["first"]);
    }
}
