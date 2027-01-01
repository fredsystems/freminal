// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pasting: which key presses are paste shortcuts, and how a paste request is
//! carried from the key to the window that receives the
//! text.
//!
//! egui-winit's clipboard is switched off, so freminal reads the system
//! clipboard itself and hands the text to egui as an `Event::Paste`. A read can
//! take a while (another Wayland client has to send the data), so it is
//! asynchronous: [`PendingPastes::request`] starts it and remembers which
//! window asked, and [`PendingPastes::serve_completed`] injects the text when
//! the read completes.
//!
//! A paste into an egui text field is bound to that field: the request names
//! it ([`PendingPastes::request_text_field`]) and the text is dropped, not
//! redirected, if the field no longer has keyboard focus when the read
//! completes. Otherwise a slow read would insert text into whichever widget
//! happened to be focused by then. A terminal paste is not bound: it is
//! delivered to whatever the window routes `Event::Paste` to when the read
//! completes.
//!
//! A middle press while an egui text field has focus is the other paste: it
//! reads the PRIMARY selection and delivers it as an `Event::MiddleClickPaste`
//! at the press position ([`PendingPastes::request_middle_click`], decided by
//! [`middle_click_read`]). Requiring a focused text field means a middle press
//! anywhere else costs no read. The paste is bound to the text field under the
//! pointer at the press, which is the field egui's own handling of that event
//! inserts into. egui-winit's clipboard is off, so it never produces that
//! event itself. Every kind of read shares one map and one in-flight bound.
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

use crate::clipboard::{ReadSource, SelectionSupport};

/// The most paste reads that may be waiting at once.
///
/// A foreign Wayland read costs a thread and a pipe, and an auto-repeated Paste
/// key requests a read per repeat, so without a bound a slow or stalled
/// selection owner lets the number of reads grow without limit. A person does
/// not have more than a handful of pastes in flight; past this a request is
/// answered as a failed read instead of being issued.
pub const MAX_PENDING_PASTES: usize = 16;

/// What a paste shortcut is for: the widget that had keyboard focus when it was
/// pressed. Either way an empty clipboard pastes nothing, as egui-winit's own
/// paste shortcut behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteTarget {
    /// A paste shortcut pressed while the terminal has focus.
    Terminal,
    /// A paste shortcut pressed while an egui text field has focus.
    TextField,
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
    /// A paste shortcut of egui-winit's that is not a paste here: a lone
    /// Ctrl + V, or Cmd + Shift + V on macOS, with the terminal focused, or a
    /// terminal paste the application claims (see [`claim_terminal_paste`]).
    /// The key is forwarded to egui-winit as an ordinary key with egui-winit's
    /// clipboard shortcuts off for that one event; nothing is pasted.
    ForwardAsKey,
}

/// What the application wants done with a press that would paste into the
/// terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PasteKeyUse {
    /// Nothing: paste.
    #[default]
    Paste,
    /// It has a use for the key itself, which is handed on as a key press.
    Key,
}

/// Offer the application a press that would paste into the terminal, and hand
/// it on as a key if the application claims it.
///
/// `key_use` is asked only about such a press, and never about the keyboard's
/// Paste key, which no binding can name. A text field's paste is not offered.
pub fn claim_terminal_paste(
    action: PasteAction,
    logical: &Key,
    physical: PhysicalKey,
    mods: egui::Modifiers,
    key_use: impl FnOnce(egui::Key, egui::Modifiers) -> PasteKeyUse,
) -> PasteAction {
    if action != PasteAction::Paste(PasteTarget::Terminal) {
        return action;
    }
    let key = if is_v_key(logical, physical) {
        egui::Key::V
    } else if is_insert_key(logical, physical) {
        egui::Key::Insert
    } else {
        return action;
    };
    match key_use(key, mods) {
        PasteKeyUse::Paste => action,
        PasteKeyUse::Key => PasteAction::ForwardAsKey,
    }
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

/// Whether the modifiers held with Insert make it a paste on `platform`.
///
/// Windows follows egui-winit, which pastes on Shift + Insert with any other
/// modifiers except Ctrl (Ctrl + Insert is Copy there, and is checked first).
/// Matching it matters: a Shift + Insert press that is not classified here
/// reaches egui-winit, whose clipboard is switched off, and is swallowed. Other
/// platforms take Shift alone.
const fn insert_pastes(platform: ShortcutPlatform, mods: egui::Modifiers) -> bool {
    match platform {
        ShortcutPlatform::Windows => mods.shift && !mods.ctrl,
        ShortcutPlatform::Mac | ShortcutPlatform::Other => shift_only(mods),
    }
}

/// Classify a key event as a paste shortcut. Only presses qualify.
///
/// - The keyboard's Paste key pastes whatever modifiers are held.
/// - Cmd + V pastes on macOS, with any other modifiers held (Cmd + Alt + V
///   skips the paste guard). The exception is Shift with the terminal focused:
///   that press is left to the key bindings (see
///   [`PasteAction::ForwardAsKey`]).
/// - Ctrl + V off macOS pastes into a focused text field. With the terminal
///   focused it is not taken (see [`PasteAction::ForwardAsKey`]). Ctrl + V with
///   Shift or Alt also held is never a paste shortcut here: it reaches
///   egui-winit as an ordinary key and the application's key bindings decide
///   what it means.
/// - Shift + Insert pastes into a focused text field everywhere, and into the
///   terminal on Windows, where egui-winit used to take it for the terminal.
///   Elsewhere it reaches the application as a key. On Windows any extra
///   modifier but Ctrl still pastes (see [`insert_pastes`]); elsewhere Shift
///   must be alone.
///
/// [`claim_terminal_paste`] then lets the application take any other terminal
/// paste it has a binding for.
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
            ShortcutPlatform::Mac if mods.mac_cmd => match focus {
                FocusedWidget::Other if mods.shift => PasteAction::ForwardAsKey,
                FocusedWidget::Other | FocusedWidget::TextField => PasteAction::Paste(by_focus),
            },
            ShortcutPlatform::Windows | ShortcutPlatform::Other if ctrl_only(mods) => match focus {
                FocusedWidget::TextField => PasteAction::Paste(PasteTarget::TextField),
                FocusedWidget::Other => PasteAction::ForwardAsKey,
            },
            ShortcutPlatform::Mac | ShortcutPlatform::Windows | ShortcutPlatform::Other => {
                PasteAction::Ignore
            }
        };
    }
    if is_insert_key(logical, physical) && insert_pastes(platform, mods) {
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

/// Whether a mouse button event starts the PRIMARY read for a middle-click
/// paste into an egui text field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiddleClickRead {
    /// Read PRIMARY and deliver it at the press position to `field`, the text
    /// field under the pointer.
    Start {
        /// The text field the paste is bound to.
        field: egui::Id,
    },
    /// Not a text-field middle-click paste: egui sees the event as usual and
    /// nothing is read.
    Skip,
}

/// Decide whether a mouse button event is a middle-click paste into a text
/// field.
///
/// Only the press of the middle button, with an egui text field holding
/// keyboard focus (`focus`), an egui text field under the pointer
/// (`under_pointer`, from egui's last pass) and a clipboard that has a PRIMARY
/// selection, starts a read. The focus requirement keeps the cost down: a
/// middle press anywhere else (the terminal handles its own, in the
/// application) reads nothing, and a read costs a thread and a pipe on
/// Wayland. The cost is that the first middle click on an unfocused field
/// pastes nothing.
///
/// The paste is bound to the field under the pointer, not the focused one:
/// egui's text edit inserts a middle-click paste when it contains the pointer,
/// whichever field has focus. The press itself reaches egui whatever this
/// answers.
#[must_use]
pub const fn middle_click_read(
    focus: FocusedWidget,
    under_pointer: Option<egui::Id>,
    support: SelectionSupport,
    button: winit::event::MouseButton,
    state: ElementState,
) -> MiddleClickRead {
    match (focus, under_pointer, button, state) {
        (
            FocusedWidget::TextField,
            Some(field),
            winit::event::MouseButton::Middle,
            ElementState::Pressed,
        ) if support.supports(SelectionKind::Primary) => MiddleClickRead::Start { field },
        _ => MiddleClickRead::Skip,
    }
}

/// Clipboard text as pasted: Windows line endings become `\n`.
#[must_use]
pub fn normalize_clipboard_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// The text a finished read pastes, for the windowing layer's own pastes and
/// for the application's.
///
/// Windows line endings become `\n` (see [`normalize_clipboard_newlines`]). An
/// empty selection, a selection kind this platform lacks and a failed read all
/// paste the empty string. The failure kind is logged at `debug`; the text never
/// is.
#[must_use]
pub fn pasted_text(outcome: ReadOutcome) -> String {
    match outcome {
        ReadOutcome::Text(text) => normalize_clipboard_newlines(&text),
        ReadOutcome::Empty => String::new(),
        ReadOutcome::MimeList(_) | ReadOutcome::Bytes(_) => {
            debug!("paste read: the answer is not text");
            String::new()
        }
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

    /// Queue `text` as an `Event::MiddleClickPaste` at `pos` (egui points) in
    /// this window's egui input.
    fn inject_middle_click_paste(&mut self, pos: egui::Pos2, text: String);

    /// Schedule an immediate frame for the input just injected.
    fn schedule_input_repaint(&mut self);

    /// The egui text field that has keyboard focus, if the focused widget is
    /// one. Reflects egui's last completed pass.
    fn focused_text_edit(&self) -> Option<egui::Id>;

    /// The egui text field under the pointer, if exactly one is. Reflects
    /// egui's last completed pass.
    fn text_edit_under_pointer(&self) -> Option<egui::Id>;
}

/// What a finished read becomes in the window that asked for it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Delivery {
    /// An `Event::Paste`, for whichever widget has focus.
    Paste,
    /// An `Event::MiddleClickPaste` at the press position, for the text field
    /// under it.
    MiddleClick { pos: egui::Pos2 },
}

/// The widget a paste is bound to, checked when its read completes.
///
/// A read can outlive the moment it was requested in, and egui routes
/// `Event::Paste` to whichever widget has focus when the event is handled.
/// The guard keeps the text from landing in a different field than the one the
/// paste was started for.
///
/// The guard compares against egui's state as of its last pass, so a focus
/// change during the pass that handles the injected paste is not seen. It
/// narrows the window to one frame rather than closing it, which egui 0.38
/// offers no way to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteGuard {
    /// Not bound: delivered whatever has focus when the read completes. The
    /// terminal's pastes.
    Unbound,
    /// Bound to this text field, which must still have keyboard focus.
    TextField(egui::Id),
    /// Bound to this text field, which must still be the one under the
    /// pointer.
    UnderPointer(egui::Id),
}

impl PasteGuard {
    /// Whether `window` still shows the widget this guard was made for.
    fn admits<W: PasteWindow>(self, window: &W) -> bool {
        match self {
            Self::Unbound => true,
            Self::TextField(field) => window.focused_text_edit() == Some(field),
            Self::UnderPointer(field) => window.text_edit_under_pointer() == Some(field),
        }
    }
}

/// A read in flight: the window that asked, what its text becomes and the
/// widget it must still reach.
#[derive(Debug, Clone, Copy)]
struct Waiting<K> {
    window: K,
    delivery: Delivery,
    guard: PasteGuard,
}

/// The reads started for a paste and not yet answered, each with the window it
/// is for and how its text is delivered.
///
/// `K` is the window key (`winit::window::WindowId` in production). The map
/// holds an entry from the request until its read completes, and the
/// completion removes it whether or not the window still exists.
pub struct PendingPastes<K> {
    entries: HashMap<ReadToken, Waiting<K>>,
}

impl<K> Default for PendingPastes<K> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Copy> PendingPastes<K> {
    /// Starts a clipboard read for a terminal paste into `window`, then serves
    /// every paste whose read has completed, which includes this one when the
    /// backend answered at once. Returns how many pastes were delivered.
    ///
    /// The paste is not bound to a widget: it is delivered whatever has focus
    /// when the read completes.
    ///
    /// With [`MAX_PENDING_PASTES`] reads already waiting, the clipboard is not
    /// asked and the request pastes nothing.
    pub fn request<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
        window: K,
    ) -> usize {
        self.start(
            source,
            windows,
            window,
            SelectionKind::Clipboard,
            Delivery::Paste,
            PasteGuard::Unbound,
        )
    }

    /// Starts a clipboard read for a paste into the text field `field` of
    /// `window`, then serves every paste whose read has completed. Returns how
    /// many pastes were delivered.
    ///
    /// The text is dropped if `field` no longer has keyboard focus when the
    /// read completes. Counts against the same [`MAX_PENDING_PASTES`] bound as
    /// every other paste read.
    pub fn request_text_field<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
        window: K,
        field: egui::Id,
    ) -> usize {
        self.start(
            source,
            windows,
            window,
            SelectionKind::Clipboard,
            Delivery::Paste,
            PasteGuard::TextField(field),
        )
    }

    /// Starts a read of the PRIMARY selection for a middle-click paste into
    /// the text field `field` of `window`, at `pos` (egui points), then serves
    /// every paste whose read has completed. Returns how many pastes were
    /// delivered.
    ///
    /// The text is dropped if `field` is no longer the text field under the
    /// pointer when the read completes. Counts against the same
    /// [`MAX_PENDING_PASTES`] bound as every other paste read.
    pub fn request_middle_click<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
        window: K,
        field: egui::Id,
        pos: egui::Pos2,
    ) -> usize {
        self.start(
            source,
            windows,
            window,
            SelectionKind::Primary,
            Delivery::MiddleClick { pos },
            PasteGuard::UnderPointer(field),
        )
    }

    /// Starts a read of `kind` whose text is delivered to `window` as
    /// `delivery` if `guard` still holds, then serves the reads that have
    /// completed.
    fn start<W: PasteWindow>(
        &mut self,
        source: &mut impl ReadSource,
        windows: &mut HashMap<K, W>,
        window: K,
        kind: SelectionKind,
        delivery: Delivery,
        guard: PasteGuard,
    ) -> usize {
        if self.entries.len() >= MAX_PENDING_PASTES {
            debug!(
                pending = self.entries.len(),
                "too many paste reads waiting, request dropped"
            );
            return self.serve_completed(source, windows);
        }
        let token = source.request_text(kind);
        self.entries.insert(
            token,
            Waiting {
                window,
                delivery,
                guard,
            },
        );
        self.serve_completed(source, windows)
    }

    /// Injects `text` into the window `waiting` names, as its delivery says,
    /// and schedules its repaint. Returns the number of pastes delivered: none
    /// for empty text, none when the window is gone, and none when the widget
    /// the paste was bound to is no longer the one it was started for.
    fn deliver<W: PasteWindow>(
        windows: &mut HashMap<K, W>,
        waiting: Waiting<K>,
        text: String,
    ) -> usize {
        if text.is_empty() {
            return 0;
        }
        let Some(window) = windows.get_mut(&waiting.window) else {
            debug!("paste read finished after its window closed");
            return 0;
        };
        if !waiting.guard.admits(window) {
            // The text is not logged, and not redirected to the widget that
            // has focus now: it was meant for a different one.
            debug!("paste read finished after its target text field lost its place, dropped");
            return 0;
        }
        match waiting.delivery {
            Delivery::Paste => window.inject_paste(text),
            Delivery::MiddleClick { pos } => window.inject_middle_click_paste(pos, text),
        }
        window.schedule_input_repaint();
        1
    }

    /// Delivers the text of every completed read this map is waiting for, each
    /// to the window it was requested for and no other, and schedules that
    /// window's repaint. Returns how many pastes were delivered.
    ///
    /// A request yields one paste event unless the text is empty. A window
    /// that was closed since the request gets nothing, and neither does a
    /// paste whose target text field is no longer the focused (or
    /// under-pointer) one.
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
            let Some(waiting) = self.entries.remove(&read.token) else {
                continue;
            };
            delivered += Self::deliver(windows, waiting, pasted_text(read.outcome));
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

    /// What a press comes to once the application has been asked, and what
    /// it was asked.
    fn claimed(
        platform: ShortcutPlatform,
        focus: FocusedWidget,
        logical: &Key,
        physical: KeyCode,
        mods: egui::Modifiers,
        answer: PasteKeyUse,
    ) -> (PasteAction, Option<egui::Key>) {
        let mut asked = None;
        let action = claim_terminal_paste(
            press(platform, focus, logical, physical, mods),
            logical,
            code(physical),
            mods,
            |key, held| {
                assert_eq!(held, mods);
                asked = Some(key);
                answer
            },
        );
        (action, asked)
    }

    #[test]
    fn the_application_can_claim_a_terminal_paste_on_every_platform() {
        let paste = PasteAction::Paste(PasteTarget::Terminal);
        let insert = Key::Named(NamedKey::Insert);
        // A non-Latin layout: the key is V by position.
        let cyrillic = ch("м");
        let cases = [
            (
                ShortcutPlatform::Mac,
                ch("v"),
                KeyCode::KeyV,
                cmd(),
                egui::Key::V,
            ),
            (
                ShortcutPlatform::Mac,
                cyrillic,
                KeyCode::KeyV,
                cmd(),
                egui::Key::V,
            ),
            (
                ShortcutPlatform::Windows,
                insert,
                KeyCode::Insert,
                shift(),
                egui::Key::Insert,
            ),
        ];
        for (platform, logical, physical, mods, key) in cases {
            let ask = |answer| {
                claimed(
                    platform,
                    FocusedWidget::Other,
                    &logical,
                    physical,
                    mods,
                    answer,
                )
            };
            assert_eq!(ask(PasteKeyUse::Paste), (paste, Some(key)), "{platform:?}");
            assert_eq!(
                ask(PasteKeyUse::Key),
                (PasteAction::ForwardAsKey, Some(key)),
                "{platform:?}"
            );
        }
    }

    #[test]
    fn the_application_is_asked_about_nothing_else() {
        let paste_key = Key::Named(NamedKey::Paste);
        let insert = Key::Named(NamedKey::Insert);
        for platform in ALL {
            for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
                for (logical, physical) in [
                    (ch("v"), KeyCode::KeyV),
                    (insert.clone(), KeyCode::Insert),
                    (paste_key.clone(), KeyCode::KeyP),
                ] {
                    for mods in [egui::Modifiers::NONE, ctrl(), cmd(), shift()] {
                        let unclaimed = press(platform, focus, &logical, physical, mods);
                        let offered = unclaimed == PasteAction::Paste(PasteTarget::Terminal)
                            && logical != paste_key;
                        let (action, asked) =
                            claimed(platform, focus, &logical, physical, mods, PasteKeyUse::Key);
                        assert_eq!(asked.is_some(), offered, "{platform:?} {focus:?} {mods:?}");
                        if !offered {
                            assert_eq!(action, unclaimed, "{platform:?} {focus:?} {mods:?}");
                        }
                    }
                }
            }
        }
    }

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
    fn cmd_v_pastes_on_macos_and_with_shift_is_a_key_in_the_terminal() {
        let with_alt = egui::Modifiers { alt: true, ..cmd() };
        let with_shift = egui::Modifiers {
            shift: true,
            ..cmd()
        };
        let with_both = egui::Modifiers {
            alt: true,
            ..with_shift
        };
        let mac = |focus, mods| press(ShortcutPlatform::Mac, focus, &ch("v"), KeyCode::KeyV, mods);
        for (mods, in_terminal) in [
            (cmd(), PasteAction::Paste(PasteTarget::Terminal)),
            (with_alt, PasteAction::Paste(PasteTarget::Terminal)),
            (with_shift, PasteAction::ForwardAsKey),
            (with_both, PasteAction::ForwardAsKey),
        ] {
            assert_eq!(mac(FocusedWidget::Other, mods), in_terminal, "{mods:?}");
            assert_eq!(
                mac(FocusedWidget::TextField, mods),
                PasteAction::Paste(PasteTarget::TextField),
                "{mods:?}"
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
    fn shift_insert_with_alt_pastes_on_windows_as_egui_winit_does() {
        // egui-winit takes Shift + Insert on Windows whatever else is held but
        // Ctrl. Unclassified here it would be swallowed by its disabled
        // clipboard: no paste and no key.
        let insert = Key::Named(NamedKey::Insert);
        let shift_alt = egui::Modifiers {
            shift: true,
            alt: true,
            ..egui::Modifiers::NONE
        };
        assert_eq!(
            press(
                ShortcutPlatform::Windows,
                FocusedWidget::Other,
                &insert,
                KeyCode::Insert,
                shift_alt
            ),
            PasteAction::Paste(PasteTarget::Terminal)
        );
        assert_eq!(
            press(
                ShortcutPlatform::Windows,
                FocusedWidget::TextField,
                &insert,
                KeyCode::Insert,
                shift_alt
            ),
            PasteAction::Paste(PasteTarget::TextField)
        );
    }

    #[test]
    fn shift_insert_with_alt_is_not_a_paste_off_windows() {
        let insert = Key::Named(NamedKey::Insert);
        let shift_alt = egui::Modifiers {
            shift: true,
            alt: true,
            ..egui::Modifiers::NONE
        };
        for platform in [ShortcutPlatform::Mac, ShortcutPlatform::Other] {
            for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
                assert_eq!(
                    press(platform, focus, &insert, KeyCode::Insert, shift_alt),
                    PasteAction::Ignore,
                    "{platform:?} {focus:?}"
                );
            }
        }
    }

    #[test]
    fn ctrl_shift_insert_is_not_a_paste_on_windows() {
        // Ctrl + Insert is Copy in egui-winit and is checked before paste, so
        // adding Shift does not turn it into a paste.
        let insert = Key::Named(NamedKey::Insert);
        let ctrl_shift = egui::Modifiers {
            shift: true,
            ..ctrl()
        };
        for focus in [FocusedWidget::Other, FocusedWidget::TextField] {
            assert_eq!(
                press(
                    ShortcutPlatform::Windows,
                    focus,
                    &insert,
                    KeyCode::Insert,
                    ctrl_shift
                ),
                PasteAction::Ignore,
                "{focus:?}"
            );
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

    #[test]
    fn a_format_list_pastes_the_empty_string() {
        assert_eq!(pasted_text(ReadOutcome::MimeList(Vec::new())), "");
    }

    #[test]
    fn raw_bytes_paste_the_empty_string() {
        let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(&b"x"[..]);
        assert_eq!(pasted_text(ReadOutcome::Bytes(bytes)), "");
    }

    /// A window that records what it was asked to do.
    #[derive(Default)]
    struct FakeWindow {
        pastes: Vec<String>,
        middle_pastes: Vec<(egui::Pos2, String)>,
        repaints: usize,
        /// The text field with keyboard focus; `None` is the terminal.
        focused: Option<egui::Id>,
        /// The text field under the pointer, if exactly one.
        under_pointer: Option<egui::Id>,
    }

    impl PasteWindow for FakeWindow {
        fn inject_paste(&mut self, text: String) {
            self.pastes.push(text);
        }

        fn inject_middle_click_paste(&mut self, pos: egui::Pos2, text: String) {
            self.middle_pastes.push((pos, text));
        }

        fn schedule_input_repaint(&mut self) {
            self.repaints += 1;
        }

        fn focused_text_edit(&self) -> Option<egui::Id> {
            self.focused
        }

        fn text_edit_under_pointer(&self) -> Option<egui::Id> {
            self.under_pointer
        }
    }

    fn field_a() -> egui::Id {
        egui::Id::unique("field a")
    }

    fn field_b() -> egui::Id {
        egui::Id::unique("field b")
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

        /// Completes the read `token` names, for the selection it asked for,
        /// as a real backend does. A token nobody asked for (a stray
        /// completion) reports the clipboard.
        fn complete(&mut self, token: ReadToken, outcome: ReadOutcome) {
            let backend = self.backend();
            let kind = backend
                .requested
                .iter()
                .find_map(|(kind, requested)| (*requested == token).then_some(*kind))
                .unwrap_or(SelectionKind::Clipboard);
            backend.done.push(CompletedRead {
                token,
                kind,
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

        let delivered = pending.request(&mut source, &mut windows, 2);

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
    fn a_completion_reaches_the_window_that_asked() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 1);
        pending.request(&mut source, &mut windows, 2);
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
        pending.request(&mut source, &mut windows, 1);
        pending.request(&mut source, &mut windows, 2);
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

        pending.request(&mut source, &mut windows, 1);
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
        pending.request(&mut source, &mut windows, 2);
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
    fn a_shortcut_with_nothing_to_paste_delivers_no_event() {
        for outcome in [
            ReadOutcome::Empty,
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::TimedOut),
            text(""),
        ] {
            let mut source = immediate_source(outcome.clone());
            let mut windows = two_windows();
            let mut pending = PendingPastes::default();

            let delivered = pending.request(&mut source, &mut windows, 1);

            assert_eq!(delivered, 0, "{outcome:?}");
            assert_eq!(windows[&1].pastes, Vec::<String>::new());
            assert_eq!(windows[&1].repaints, 0);
            assert_eq!(pending.len(), 0);
        }
    }

    #[test]
    fn pasted_text_is_normalised() {
        let mut source = immediate_source(text("a\r\nb"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        pending.request(&mut source, &mut windows, 1);

        assert_eq!(windows[&1].pastes, ["a\nb"]);
    }

    #[test]
    fn an_immediate_completion_is_delivered_without_a_wake() {
        // arboard answers inside `request_text`. Nothing here calls `wake`, so
        // the paste can only arrive if the request itself collects the answer.
        let mut source = immediate_source(text("now"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request(&mut source, &mut windows, 1);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, ["now"]);
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn the_backend_is_dispatched_before_the_read_is_requested() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        pending.request(&mut source, &mut windows, 1);

        assert_eq!(source.backend().dispatches, 1);
        assert_eq!(source.backend().requested.len(), 1);
    }

    #[test]
    fn a_request_with_no_clipboard_running_pastes_nothing_and_is_forgotten() {
        let mut source = FakeSource {
            reads: Reads::new(),
            backend: None,
        };
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request(&mut source, &mut windows, 1);

        assert_eq!(delivered, 0);
        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        assert_eq!(pending.len(), 0);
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
            pending.request(source, windows, 1);
        }
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn at_the_cap_the_clipboard_is_not_asked() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        for _ in 0..3 {
            pending.request(&mut source, &mut windows, 1);
        }

        assert_eq!(source.backend().requested.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn at_the_cap_shortcut_requests_get_nothing() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        let delivered = pending.request(&mut source, &mut windows, 2);
        assert_eq!(delivered, 0);

        assert_eq!(windows[&2].pastes, Vec::<String>::new());
        assert_eq!(windows[&2].repaints, 0);
    }

    #[test]
    fn the_pending_count_stays_bounded_however_many_requests_arrive() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        for _ in 0..(MAX_PENDING_PASTES * 4) {
            pending.request(&mut source, &mut windows, 1);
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

        pending.request(&mut source, &mut windows, 2);

        assert_eq!(
            source.backend().requested.len(),
            MAX_PENDING_PASTES + 1,
            "the clipboard is asked again"
        );
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
        assert_eq!(windows[&1].pastes, ["first"]);
    }

    // ── middle-click paste into a text field ─────────────────────────────

    use winit::event::MouseButton;

    fn press_of(
        focus: FocusedWidget,
        under_pointer: Option<egui::Id>,
        support: SelectionSupport,
        button: MouseButton,
        state: ElementState,
    ) -> MiddleClickRead {
        middle_click_read(focus, under_pointer, support, button, state)
    }

    fn clipboard_and_primary() -> SelectionSupport {
        SelectionSupport::probe(|_| true)
    }

    fn clipboard_only() -> SelectionSupport {
        SelectionSupport::probe(|kind| kind == SelectionKind::Clipboard)
    }

    #[test]
    fn only_a_middle_press_with_a_focused_field_under_the_pointer_and_primary_reads() {
        assert_eq!(
            press_of(
                FocusedWidget::TextField,
                Some(field_a()),
                clipboard_and_primary(),
                MouseButton::Middle,
                ElementState::Pressed
            ),
            MiddleClickRead::Start { field: field_a() }
        );
    }

    #[test]
    fn exactly_one_combination_of_focus_pointer_support_button_and_state_reads() {
        let buttons = [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Back,
            MouseButton::Forward,
            MouseButton::Other(4),
        ];
        let states = [ElementState::Pressed, ElementState::Released];
        let supports = [
            ("clipboard and primary", clipboard_and_primary()),
            ("clipboard only", clipboard_only()),
            ("none", SelectionSupport::NONE),
        ];
        let mut starts = Vec::new();
        for focus in [FocusedWidget::TextField, FocusedWidget::Other] {
            for under_pointer in [Some(field_a()), None] {
                for (name, support) in supports {
                    for button in buttons {
                        for state in states {
                            if let MiddleClickRead::Start { field } =
                                press_of(focus, under_pointer, support, button, state)
                            {
                                starts.push((focus, field, name, button, state));
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(
            starts,
            [(
                FocusedWidget::TextField,
                field_a(),
                "clipboard and primary",
                MouseButton::Middle,
                ElementState::Pressed
            )]
        );
    }

    #[test]
    fn a_middle_press_over_a_text_field_with_the_terminal_focused_reads_nothing() {
        assert_eq!(
            press_of(
                FocusedWidget::Other,
                Some(field_a()),
                clipboard_and_primary(),
                MouseButton::Middle,
                ElementState::Pressed
            ),
            MiddleClickRead::Skip
        );
    }

    #[test]
    fn a_middle_press_with_a_focused_field_but_none_under_the_pointer_reads_nothing() {
        assert_eq!(
            press_of(
                FocusedWidget::TextField,
                None,
                clipboard_and_primary(),
                MouseButton::Middle,
                ElementState::Pressed
            ),
            MiddleClickRead::Skip
        );
    }

    #[test]
    fn a_middle_press_over_another_field_is_bound_to_that_field() {
        // Field A is focused (the focus argument carries no identity), field B
        // is under the pointer: the read starts, bound to B.
        assert_eq!(
            press_of(
                FocusedWidget::TextField,
                Some(field_b()),
                clipboard_and_primary(),
                MouseButton::Middle,
                ElementState::Pressed
            ),
            MiddleClickRead::Start { field: field_b() }
        );
    }

    #[test]
    fn a_middle_click_reads_primary_not_the_clipboard() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();

        let delivered = pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(10.0, 20.0),
        );

        assert_eq!(
            delivered, 0,
            "nothing is injected before the read completes"
        );
        assert_eq!(
            source.backend().requested,
            [(SelectionKind::Primary, ReadToken(0))]
        );
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn a_middle_click_completion_is_injected_at_the_press_position() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        windows.entry(2).or_default().under_pointer = Some(field_a());
        pending.request_middle_click(
            &mut source,
            &mut windows,
            2,
            field_a(),
            egui::pos2(10.0, 20.0),
        );
        source.complete(ReadToken(0), text("selected\r\ntext"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 1);
        assert_eq!(
            windows[&2].middle_pastes,
            [(egui::pos2(10.0, 20.0), "selected\ntext".to_owned())]
        );
        assert!(
            windows[&2].pastes.is_empty(),
            "a middle-click is not an ordinary paste"
        );
        assert_eq!(windows[&2].repaints, 1);
        assert_eq!(windows[&1].middle_pastes, []);
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn an_ordinary_paste_is_not_delivered_as_a_middle_click() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        windows.entry(1).or_default().under_pointer = Some(field_a());
        pending.request(&mut source, &mut windows, 1);
        pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(1.0, 2.0),
        );
        source.complete(ReadToken(1), text("primary"));
        source.complete(ReadToken(0), text("clipboard"));
        source.wake();

        pending.serve_completed(&mut source, &mut windows);

        assert_eq!(windows[&1].pastes, ["clipboard"]);
        assert_eq!(
            windows[&1].middle_pastes,
            [(egui::pos2(1.0, 2.0), "primary".to_owned())]
        );
    }

    #[test]
    fn a_middle_click_into_a_window_closed_meanwhile_injects_nothing() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request_middle_click(
            &mut source,
            &mut windows,
            2,
            field_a(),
            egui::pos2(3.0, 4.0),
        );
        windows.remove(&2);
        source.complete(ReadToken(0), text("late"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 0);
        assert!(windows.values().all(|w| w.middle_pastes.is_empty()));
        assert!(windows.values().all(|w| w.repaints == 0));
        assert_eq!(pending.len(), 0, "the entry must not linger");
    }

    #[test]
    fn an_empty_primary_injects_nothing() {
        for outcome in [
            ReadOutcome::Empty,
            ReadOutcome::Unsupported,
            ReadOutcome::Failed(ClipboardError::TimedOut),
            text(""),
        ] {
            let mut source = immediate_source(outcome.clone());
            let mut windows = two_windows();
            let mut pending = PendingPastes::default();

            let delivered = pending.request_middle_click(
                &mut source,
                &mut windows,
                1,
                field_a(),
                egui::pos2(0.0, 0.0),
            );

            assert_eq!(delivered, 0, "{outcome:?}");
            assert_eq!(windows[&1].middle_pastes, []);
            assert_eq!(windows[&1].repaints, 0);
            assert_eq!(pending.len(), 0);
        }
    }

    #[test]
    fn a_middle_click_counts_against_the_same_in_flight_bound() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        fill_to_the_cap(&mut pending, &mut source, &mut windows);

        let delivered = pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(5.0, 5.0),
        );

        assert_eq!(delivered, 0);
        assert_eq!(
            source.backend().requested.len(),
            MAX_PENDING_PASTES,
            "the clipboard is not asked past the cap"
        );
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
    }

    #[test]
    fn middle_click_reads_fill_the_bound_for_ordinary_pastes_too() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        for _ in 0..MAX_PENDING_PASTES {
            pending.request_middle_click(
                &mut source,
                &mut windows,
                1,
                field_a(),
                egui::pos2(0.0, 0.0),
            );
        }

        pending.request(&mut source, &mut windows, 1);

        assert_eq!(source.backend().requested.len(), MAX_PENDING_PASTES);
        assert_eq!(pending.len(), MAX_PENDING_PASTES);
    }

    // ── bound to the widget the paste was started for ────────────────────

    fn focus_text_field(windows: &mut HashMap<u32, FakeWindow>, key: u32, field: egui::Id) {
        windows.entry(key).or_default().focused = Some(field);
    }

    fn put_pointer_over(windows: &mut HashMap<u32, FakeWindow>, key: u32, field: egui::Id) {
        windows.entry(key).or_default().under_pointer = Some(field);
    }

    #[test]
    fn a_text_field_paste_is_delivered_while_the_same_field_has_focus() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        focus_text_field(&mut windows, 1, field_a());
        pending.request_text_field(&mut source, &mut windows, 1, field_a());
        source.complete(ReadToken(0), text("pasted"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, ["pasted"]);
        assert_eq!(windows[&1].repaints, 1);
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn a_text_field_paste_is_dropped_when_another_field_has_focus_by_completion() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        focus_text_field(&mut windows, 1, field_a());
        pending.request_text_field(&mut source, &mut windows, 1, field_a());
        focus_text_field(&mut windows, 1, field_b());
        source.complete(ReadToken(0), text("pasted"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 0);
        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        assert_eq!(
            windows[&1].repaints, 0,
            "nothing was injected to repaint for"
        );
        assert_eq!(pending.len(), 0, "the dropped paste's entry goes too");
    }

    #[test]
    fn a_text_field_paste_is_dropped_when_focus_moved_to_the_terminal() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        focus_text_field(&mut windows, 1, field_a());
        pending.request_text_field(&mut source, &mut windows, 1, field_a());
        windows.entry(1).or_default().focused = None;
        source.complete(ReadToken(0), text("pasted"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 0);
        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        assert_eq!(windows[&1].repaints, 0);
    }

    #[test]
    fn a_text_field_paste_is_judged_by_its_own_window() {
        // Window 2's focus is the right field, window 1's is not: the paste
        // for window 1 must not borrow window 2's focus.
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        focus_text_field(&mut windows, 2, field_a());
        pending.request_text_field(&mut source, &mut windows, 1, field_a());
        source.complete(ReadToken(0), text("pasted"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 0);
        assert!(windows.values().all(|w| w.pastes.is_empty()));
    }

    #[test]
    fn a_terminal_paste_is_still_deferred_and_unbound() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 1);
        // Focus moves to a text field before the read completes: the terminal
        // paste is not bound, and is delivered as before.
        focus_text_field(&mut windows, 1, field_b());
        source.complete(ReadToken(0), text("terminal"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, ["terminal"]);
    }

    #[test]
    fn a_terminal_paste_is_delivered_with_the_terminal_focused() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        pending.request(&mut source, &mut windows, 2);
        source.complete(ReadToken(0), text("terminal"));
        source.wake();

        assert_eq!(pending.serve_completed(&mut source, &mut windows), 1);
        assert_eq!(windows[&2].pastes, ["terminal"]);
    }

    #[test]
    fn an_immediately_completed_text_field_paste_obeys_the_guard() {
        // The backend answers inside `request_text_field`: the guard is
        // checked then too.
        let mut source = immediate_source(text("now"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        focus_text_field(&mut windows, 1, field_b());

        let dropped = pending.request_text_field(&mut source, &mut windows, 1, field_a());
        assert_eq!(dropped, 0);
        assert_eq!(windows[&1].pastes, Vec::<String>::new());
        assert_eq!(pending.len(), 0);

        let delivered = pending.request_text_field(&mut source, &mut windows, 1, field_b());
        assert_eq!(delivered, 1);
        assert_eq!(windows[&1].pastes, ["now"]);
    }

    #[test]
    fn a_middle_click_paste_is_delivered_while_the_same_field_is_under_the_pointer() {
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        put_pointer_over(&mut windows, 1, field_a());
        pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(4.0, 5.0),
        );
        source.complete(ReadToken(0), text("primary"));
        source.wake();

        let delivered = pending.serve_completed(&mut source, &mut windows);

        assert_eq!(delivered, 1);
        assert_eq!(
            windows[&1].middle_pastes,
            [(egui::pos2(4.0, 5.0), "primary".to_owned())]
        );
    }

    #[test]
    fn a_middle_click_paste_is_dropped_when_another_field_or_none_is_under_the_pointer() {
        for under_pointer in [Some(field_b()), None] {
            let mut source = deferred_source();
            let mut windows = two_windows();
            let mut pending = PendingPastes::default();
            put_pointer_over(&mut windows, 1, field_a());
            pending.request_middle_click(
                &mut source,
                &mut windows,
                1,
                field_a(),
                egui::pos2(4.0, 5.0),
            );
            windows.entry(1).or_default().under_pointer = under_pointer;
            source.complete(ReadToken(0), text("primary"));
            source.wake();

            let delivered = pending.serve_completed(&mut source, &mut windows);

            assert_eq!(delivered, 0, "{under_pointer:?}");
            assert_eq!(windows[&1].middle_pastes, []);
            assert_eq!(windows[&1].repaints, 0);
            assert_eq!(pending.len(), 0);
        }
    }

    #[test]
    fn a_middle_click_paste_ignores_which_field_has_focus() {
        // The guard is the pointer, not focus: egui inserts a middle-click
        // paste into the field under the pointer even when another has focus.
        let mut source = deferred_source();
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        put_pointer_over(&mut windows, 1, field_a());
        focus_text_field(&mut windows, 1, field_b());
        pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(1.0, 1.0),
        );
        source.complete(ReadToken(0), text("primary"));
        source.wake();

        assert_eq!(pending.serve_completed(&mut source, &mut windows), 1);
    }

    #[test]
    fn an_immediately_completed_middle_click_paste_obeys_the_guard() {
        let mut source = immediate_source(text("now"));
        let mut windows = two_windows();
        let mut pending = PendingPastes::default();
        put_pointer_over(&mut windows, 1, field_b());

        let dropped = pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_a(),
            egui::pos2(0.0, 0.0),
        );
        assert_eq!(dropped, 0);
        assert_eq!(windows[&1].middle_pastes, []);

        let delivered = pending.request_middle_click(
            &mut source,
            &mut windows,
            1,
            field_b(),
            egui::pos2(0.0, 0.0),
        );
        assert_eq!(delivered, 1);
    }
}
